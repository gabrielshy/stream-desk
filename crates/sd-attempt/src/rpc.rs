//! Reading one MCP answer: plain JSON or an SSE-framed reply, then the JSON-RPC envelope, then the
//! tool result. Pure functions, no network.

use serde_json::Value;

use crate::client::Error;

/// How a failed answer should be handled by the retry loop.
#[derive(Debug)]
pub(crate) enum Failure {
    /// Worth another try: timeouts, dropped connections, cut-off answers, 5xx.
    Retry(Error),
    /// Not worth another try: 4xx, JSON-RPC errors, tool errors, unreadable answers.
    Fatal(Error),
}

/// Turns a 2xx body into the tool's structured result. `id` is the request's JSON-RPC id, used to
/// pick the right event out of an SSE stream.
pub(crate) fn read_answer(content_type: &str, body: &[u8], id: u64) -> Result<Value, Failure> {
    let text = std::str::from_utf8(body).map_err(|_| Failure::Fatal(Error::Unreadable("not UTF-8 text".into())))?;
    let envelope = if is_sse(content_type, text) { pick_sse_event(text, id)? } else { parse_json(text)? };
    read_envelope(envelope)
}

/// The JSON-RPC error inside a 4xx body, if there is one.
pub(crate) fn rpc_error_in(body: &[u8]) -> Option<Error> {
    let v: Value = serde_json::from_slice(body).ok()?;
    rpc_error(&v)
}

fn is_sse(content_type: &str, text: &str) -> bool {
    if content_type.to_ascii_lowercase().contains("text/event-stream") {
        return true;
    }
    let start = text.trim_start();
    start.starts_with("event:") || start.starts_with("data:") || start.starts_with("id:") || start.starts_with(':')
}

fn parse_json(text: &str) -> Result<Value, Failure> {
    serde_json::from_str(text).map_err(|e| {
        if e.is_eof() {
            Failure::Retry(Error::NoAnswer("the answer was cut off".into()))
        } else {
            Failure::Fatal(Error::Unreadable(format!("not JSON ({e})")))
        }
    })
}

/// SSE: events are separated by a blank line; an event's `data:` lines join with newlines. The
/// answer is the event whose JSON carries our id, else the first one with a `result` or `error`.
fn pick_sse_event(text: &str, id: u64) -> Result<Value, Failure> {
    let text = text.replace("\r\n", "\n");
    let mut fallback = None;
    let mut cut_off = false;
    for block in text.split("\n\n") {
        let data: Vec<&str> = block
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .map(|d| d.strip_prefix(' ').unwrap_or(d))
            .collect();
        if data.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(&data.join("\n")) {
            Ok(v) => {
                if v.get("id").and_then(Value::as_u64) == Some(id) {
                    return Ok(v);
                }
                if fallback.is_none() && (v.get("result").is_some() || v.get("error").is_some()) {
                    fallback = Some(v);
                }
            }
            Err(e) if e.is_eof() => cut_off = true,
            Err(_) => {}
        }
    }
    match fallback {
        Some(v) => Ok(v),
        None if cut_off => Err(Failure::Retry(Error::NoAnswer("the answer was cut off".into()))),
        None => Err(Failure::Fatal(Error::Unreadable("no answer in the event stream".into()))),
    }
}

fn rpc_error(v: &Value) -> Option<Error> {
    let e = v.get("error")?;
    let code = e.get("code").and_then(Value::as_i64).unwrap_or(0);
    let message = e.get("message").and_then(Value::as_str).unwrap_or("no message").to_owned();
    Some(Error::Rpc { code, message })
}

fn read_envelope(v: Value) -> Result<Value, Failure> {
    if let Some(e) = rpc_error(&v) {
        return Err(Failure::Fatal(e));
    }
    let Some(result) = v.get("result") else {
        return Err(Failure::Fatal(Error::Unreadable("no result in the answer".into())));
    };
    let text = result.pointer("/content/0/text").and_then(Value::as_str);
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return Err(Failure::Fatal(Error::Tool(tool_error_message(text))));
    }
    if let Some(sc) = result.get("structuredContent").filter(|s| s.is_object()) {
        return Ok(sc.clone());
    }
    match text.and_then(|t| serde_json::from_str::<Value>(t).ok()) {
        Some(v) if v.is_object() => Ok(v),
        _ => Err(Failure::Fatal(Error::Unreadable("the answer carried no structured result".into()))),
    }
}

/// A tool error's text is either JSON (`{"error":{"code","message"}}`) or a plain sentence.
fn tool_error_message(text: Option<&str>) -> String {
    let Some(text) = text else { return "no message".into() };
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ok_body(id: u64) -> String {
        json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"{\"dots\":1.5}"}],
            "structuredContent":{"dots":1.5}}})
        .to_string()
    }

    #[test]
    fn plain_and_sse_answers_read_the_same() {
        let plain = read_answer("application/json", ok_body(3).as_bytes(), 3).unwrap();
        let sse = format!("event: message\nid: x\ndata: {}\n\n", ok_body(3));
        let framed = read_answer("text/event-stream", sse.as_bytes(), 3).unwrap();
        assert_eq!(plain, json!({"dots": 1.5}));
        assert_eq!(framed, plain);
        // Content type missing but the body is framed; a notification before the answer.
        let two = format!("data: {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/x\"}}\r\n\r\ndata: {}\r\n\r\n", ok_body(9));
        assert_eq!(read_answer("", two.as_bytes(), 9).unwrap(), plain);
    }

    #[test]
    fn falls_back_to_the_text_copy() {
        let body = json!({"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"gl\":2}"}]}});
        assert_eq!(read_answer("application/json", body.to_string().as_bytes(), 1).unwrap(), json!({"gl": 2}));
    }

    #[test]
    fn errors_are_classified() {
        let rpc = json!({"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"bad params"}}).to_string();
        assert!(matches!(read_answer("application/json", rpc.as_bytes(), 1),
            Err(Failure::Fatal(Error::Rpc { code: -32602, .. }))));
        let tool = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"{\"error\":{\"code\":\"not_found\",\"message\":\"No lifter has that slug.\"}}"}],"isError":true}}"#;
        match read_answer("application/json", tool.as_bytes(), 1) {
            Err(Failure::Fatal(e @ Error::Tool(_))) => {
                assert_eq!(e.to_string(), "Attempt answered with an error: No lifter has that slug.");
            }
            other => panic!("{other:?}"),
        }
        let cut = &ok_body(1)[..40];
        assert!(matches!(read_answer("application/json", cut.as_bytes(), 1), Err(Failure::Retry(Error::NoAnswer(_)))));
        assert!(matches!(read_answer("application/json", b"<html>", 1), Err(Failure::Fatal(Error::Unreadable(_)))));
    }
}
