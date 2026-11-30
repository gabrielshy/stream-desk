//! Read-only check of a real OBS at 127.0.0.1:4455. The password comes from `OBS_WS_PASSWORD`.
//! It only sends Get* requests: version, scene list, inputs, stream status, replay buffer status.
//! (It does not use `sd_obs::connect`, because that starts the replay buffer.)
//!
//!     OBS_WS_PASSWORD=... cargo run -p sd-obs --example check

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::Message;

const READ_ONLY: [&str; 5] = ["GetVersion", "GetSceneList", "GetInputList", "GetStreamStatus", "GetReplayBufferStatus"];

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("check failed: {e}");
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

    let v = request(&mut ws, "GetVersion").await?;
    println!("OBS {} / obs-websocket {} on {}", v["obsVersion"], v["obsWebSocketVersion"], v["platform"]);
    let v = request(&mut ws, "GetSceneList").await?;
    println!("program scene: {}", v["currentProgramSceneName"]);
    for s in v["scenes"].as_array().into_iter().flatten() {
        println!("  scene: {}", s["sceneName"]);
    }
    let v = request(&mut ws, "GetInputList").await?;
    for i in v["inputs"].as_array().into_iter().flatten() {
        println!("  input: {} ({})", i["inputName"], i["inputKind"]);
    }
    let v = request(&mut ws, "GetStreamStatus").await?;
    println!("stream active: {} (duration {} ms)", v["outputActive"], v["outputDuration"]);
    match request(&mut ws, "GetReplayBufferStatus").await {
        Ok(v) => println!("replay buffer: enabled, active = {}", v["outputActive"]),
        Err(e) => println!("replay buffer: not available ({e})"),
    }
    Ok(())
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

async fn request(ws: &mut Ws, ty: &str) -> Result<Value, String> {
    assert!(READ_ONLY.contains(&ty), "this tool only reads");
    send(ws, json!({ "op": 6, "d": { "requestType": ty, "requestId": ty } })).await?;
    loop {
        let m = next(ws).await?;
        if m["op"] == 7 && m["d"]["requestId"] == ty {
            let st = &m["d"]["requestStatus"];
            return if st["result"] == true { Ok(m["d"]["responseData"].clone()) } else { Err(format!("{}", st["comment"])) };
        }
    }
}
