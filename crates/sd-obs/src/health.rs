//! The `Update::Health` report: stream, render and encode frames, CPU, disk, recording, video
//! settings and whether a stream destination is set.
//!
//! The full sweep (connect and `TestConnection`) asks for everything; the poll every
//! `Tuning::poll` refreshes the cheap parts (`GetStats`, `GetRecordStatus`, the stream status it
//! already has) and repeats the video settings, destination and scene names from the last full sweep.
//!
//! `GetStreamServiceSettings` answers with the stream key in it. Only `server` is looked at, and
//! only whether it is set: the key is never read, kept, logged or emitted.

use serde_json::Value;

use crate::conn::Conn;
use crate::{Health, Update};

fn count(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_f64().filter(|f| f.is_finite() && *f >= 0.0).map(|f| f as u64))
}

fn size(v: &Value, w: &str, h: &str) -> Option<(u32, u32)> {
    Some((u32::try_from(count(&v[w])?).ok()?, u32::try_from(count(&v[h])?).ok()?))
}

/// The stream figures from a `GetStreamStatus` answer, while live.
fn stream_part(h: &mut Health, stream: Option<&Value>) {
    let live = stream.filter(|v| v["outputActive"].as_bool() == Some(true));
    h.stream_skipped_frames = live.and_then(|v| count(&v["outputSkippedFrames"]));
    h.stream_total_frames = live.and_then(|v| count(&v["outputTotalFrames"]));
    h.congestion = live.and_then(|v| v["outputCongestion"].as_f64()).filter(|c| c.is_finite());
}

/// `GetStats` and `GetRecordStatus`.
async fn cheap_part(conn: &Conn, h: &mut Health) {
    let stats = conn.rpc.start("GetStats", Value::Null, false);
    let record = conn.rpc.start("GetRecordStatus", Value::Null, false);
    match stats.wait().await {
        Ok(v) => {
            h.render_skipped_frames = count(&v["renderSkippedFrames"]);
            h.render_total_frames = count(&v["renderTotalFrames"]);
            h.encode_skipped_frames = count(&v["outputSkippedFrames"]);
            h.encode_total_frames = count(&v["outputTotalFrames"]);
            h.cpu_percent = v["cpuUsage"].as_f64().filter(|c| c.is_finite());
            h.disk_free_mb = v["availableDiskSpace"].as_f64().filter(|d| d.is_finite());
        }
        Err(_) => {
            (h.render_skipped_frames, h.render_total_frames, h.encode_skipped_frames, h.encode_total_frames) = (None, None, None, None);
            (h.cpu_percent, h.disk_free_mb) = (None, None);
        }
    }
    h.recording = record.wait().await.ok().and_then(|v| v["outputActive"].as_bool());
}

/// Whether a stream server is set. Reads `server` only.
fn destination(v: &Value) -> bool {
    v["streamServiceSettings"]["server"].as_str().is_some_and(|s| !s.trim().is_empty())
}

/// Everything, for the connect and `TestConnection` sweeps. `stream` is the sweep's stream status.
pub(crate) async fn full(conn: &Conn, stream: Option<&Value>, scenes: Option<Vec<String>>) {
    let video = conn.rpc.start("GetVideoSettings", Value::Null, false);
    let service = conn.rpc.start("GetStreamServiceSettings", Value::Null, false);
    let mut h = Health { scenes, ..Health::default() };
    if let Ok(v) = video.wait().await {
        h.canvas = size(&v, "baseWidth", "baseHeight");
        h.output = size(&v, "outputWidth", "outputHeight");
        h.fps = match (v["fpsNumerator"].as_f64(), v["fpsDenominator"].as_f64()) {
            (Some(n), Some(d)) if d > 0.0 => Some(n / d),
            _ => None,
        };
    }
    h.stream_destination = service.wait().await.ok().map(|v| destination(&v));
    stream_part(&mut h, stream);
    cheap_part(conn, &mut h).await;
    crate::record::seen(conn, h.recording, true);
    conn.sh.state().health = h.clone();
    conn.sh.emit(Update::Health(h));
}

/// The poll's refresh: the cheap parts, the rest as last swept.
pub(crate) async fn refresh(conn: &Conn, stream: Option<&Value>) {
    let mut h = conn.sh.state().health.clone();
    stream_part(&mut h, stream);
    cheap_part(conn, &mut h).await;
    crate::record::seen(conn, h.recording, false);
    conn.sh.state().health = h.clone();
    conn.sh.emit(Update::Health(h));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn destination_reads_the_server_only() {
        assert!(destination(&json!({ "streamServiceSettings": { "server": "rtmp://a/app", "key": "k" } })));
        assert!(!destination(&json!({ "streamServiceSettings": { "server": " ", "key": "k" } })));
        assert!(!destination(&json!({ "streamServiceSettings": { "key": "k" } })));
    }
}
