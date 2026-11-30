//! Read-only probe of a real OBS at 127.0.0.1:4455 for the Source Record plugin. The password
//! comes from `OBS_WS_PASSWORD`. It only sends Get* requests (an allow-list is asserted) and
//! subscribes to no events. It reports: whether `source_record_filter` is a filter kind, that
//! kind's default settings (the encoder keys live there), whether "SD Camera" and its
//! "SD Clean Replay" filter exist and their settings, and the profile's recording settings.
//!
//!     OBS_WS_PASSWORD=... cargo run -p sd-obs --example probe_source_record

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::Message;

const READ_ONLY: [&str; 6] =
    ["GetVersion", "GetSourceFilterKindList", "GetSourceFilterDefaultSettings", "GetSourceFilterList", "GetProfileParameter", "GetRecordDirectory"];
const KIND: &str = "source_record_filter";

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("probe failed: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let password = std::env::var("OBS_WS_PASSWORD").unwrap_or_default();
    let (mut ws, _) = tokio_tungstenite::connect_async("ws://127.0.0.1:4455").await.map_err(|e| format!("cannot connect: {e}"))?;
    let hello = next(&mut ws).await?;
    let mut ident = json!({ "rpcVersion": 1, "eventSubscriptions": 0 });
    if let Some(a) = hello["d"]["authentication"].as_object() {
        if password.is_empty() {
            return Err("OBS wants a password: set OBS_WS_PASSWORD".into());
        }
        let salt = a["salt"].as_str().unwrap_or_default();
        let challenge = a["challenge"].as_str().unwrap_or_default();
        let secret = STANDARD.encode(Sha256::digest(format!("{password}{salt}")));
        ident["authentication"] = json!(STANDARD.encode(Sha256::digest(format!("{secret}{challenge}"))));
    }
    send(&mut ws, json!({ "op": 1, "d": ident })).await?;
    let identified = next(&mut ws).await.map_err(|_| "identify refused (wrong password?)".to_string())?;
    if identified["op"] != 2 {
        return Err("identify refused".into());
    }

    let v = request(&mut ws, "GetVersion", Value::Null).await?;
    println!("OBS {} / obs-websocket {}", v["obsVersion"], v["obsWebSocketVersion"]);

    let kinds = request(&mut ws, "GetSourceFilterKindList", Value::Null).await?;
    let present = kinds["sourceFilterKinds"].as_array().is_some_and(|a| a.iter().any(|k| k == KIND));
    println!("{KIND} in GetSourceFilterKindList: {present}");
    if present {
        match request(&mut ws, "GetSourceFilterDefaultSettings", json!({ "filterKind": KIND })).await {
            Ok(v) => println!("default settings of {KIND}:\n{}", pretty(&v["defaultFilterSettings"])),
            Err(e) => println!("default settings of {KIND}: {e}"),
        }
    }

    match request(&mut ws, "GetSourceFilterList", json!({ "sourceName": "SD Camera" })).await {
        Err(e) => println!("SD Camera: not readable ({e}); setup has not made it yet"),
        Ok(v) => {
            let list = v["filters"].as_array().cloned().unwrap_or_default();
            println!("SD Camera has {} filter(s)", list.len());
            for f in &list {
                println!("  filter {} (kind {}, enabled {}):\n{}", f["filterName"], f["filterKind"], f["filterEnabled"], pretty(&f["filterSettings"]));
            }
            if !list.iter().any(|f| f["filterName"] == "SD Clean Replay") {
                println!("  no filter named \"SD Clean Replay\"");
            }
        }
    }

    // The profile's recording settings, as the plugin's defaults read them (obs-websocket only
    // exposes single parameters; absent ones come back null).
    for (cat, name) in [
        ("Output", "Mode"),
        ("Output", "FilenameFormatting"),
        ("SimpleOutput", "FilePath"),
        ("SimpleOutput", "RecFormat2"),
        ("SimpleOutput", "RecQuality"),
        ("SimpleOutput", "RecEncoder"),
        ("AdvOut", "RecType"),
        ("AdvOut", "RecFilePath"),
        ("AdvOut", "RecFormat2"),
        ("AdvOut", "RecEncoder"),
        ("AdvOut", "Encoder"),
    ] {
        match request(&mut ws, "GetProfileParameter", json!({ "parameterCategory": cat, "parameterName": name })).await {
            Ok(v) => println!("profile {cat}/{name}: {} (default {})", v["parameterValue"], v["defaultParameterValue"]),
            Err(e) => println!("profile {cat}/{name}: {e}"),
        }
    }
    match request(&mut ws, "GetRecordDirectory", Value::Null).await {
        Ok(v) => println!("record directory: {}", v["recordDirectory"]),
        Err(e) => println!("record directory: {e}"),
    }
    Ok(())
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn send(ws: &mut Ws, v: Value) -> Result<(), String> {
    ws.send(Message::text(v.to_string())).await.map_err(|e| e.to_string())
}

async fn next(ws: &mut Ws) -> Result<Value, String> {
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(t))) => return serde_json::from_str(t.as_str()).map_err(|e| e.to_string()),
            Some(Ok(Message::Close(_))) | None => return Err("connection closed".into()),
            Some(Ok(_)) => {}
            Some(Err(e)) => return Err(e.to_string()),
        }
    }
}

/// One read-only request; anything outside the allow-list (or not a `Get*`) aborts the program.
async fn request(ws: &mut Ws, ty: &str, data: Value) -> Result<Value, String> {
    assert!(ty.starts_with("Get") && READ_ONLY.contains(&ty), "this tool only reads");
    let id = format!("{ty}-{}", data);
    let mut d = json!({ "requestType": ty, "requestId": id });
    if !data.is_null() {
        d["requestData"] = data;
    }
    send(ws, json!({ "op": 6, "d": d })).await?;
    loop {
        let m = next(ws).await?;
        if m["op"] == 7 && m["d"]["requestId"] == id.as_str() {
            let st = &m["d"]["requestStatus"];
            return if st["result"] == true { Ok(m["d"]["responseData"].clone()) } else { Err(format!("{}", st["comment"])) };
        }
    }
}
