//! Static file serving from the theme-pack root, with traversal refusal, and the sponsor logos
//! (only `<lowercase hex>.png` names, from one folder).

use std::path::{Component, Path, PathBuf};

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

pub fn content_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Map a request path to a relative path that stays inside the root, or None.
pub fn safe_relative(req_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode(req_path)?;
    if decoded.contains(['\\', ':', '\0']) {
        return None;
    }
    let mut rel = PathBuf::new();
    for seg in decoded.split('/') {
        match seg {
            "" | "." => {}
            ".." => return None,
            s => rel.push(s),
        }
    }
    // Belt and braces: only plain names may remain.
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(rel)
}

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CACHE_CONTROL, "no-store")],
        "not found",
    )
        .into_response()
}

pub async fn serve(root: PathBuf, req_path: &str, head_only: bool) -> Response {
    let Some(rel) = safe_relative(req_path) else {
        return not_found();
    };
    let Ok(root_real) = tokio::fs::canonicalize(&root).await else {
        return not_found();
    };
    let mut full = root_real.join(&rel);
    if let Ok(m) = tokio::fs::metadata(&full).await
        && m.is_dir()
    {
        full = full.join("index.html");
    }
    // Resolve symlinks and re-check containment.
    let Ok(real) = tokio::fs::canonicalize(&full).await else {
        return not_found();
    };
    if !real.starts_with(&root_real) {
        return not_found();
    }
    let Ok(bytes) = tokio::fs::read(&real).await else {
        return not_found();
    };
    let mut resp = if head_only {
        Vec::new().into_response()
    } else {
        bytes.into_response()
    };
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(&real)),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// Longest logo file name accepted (a SHA-256 in hex is 64 characters, plus `.png`).
const MAX_LOGO_NAME: usize = 132;

/// A stored sponsor logo's name: lowercase hex, then `.png`. Nothing else (no separators, dots
/// or escapes) can reach the file system.
pub fn logo_name_ok(name: &str) -> bool {
    name.len() <= MAX_LOGO_NAME
        && name
            .strip_suffix(".png")
            .is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// A sponsor logo from `dir` as `image/png`, or 404 for a bad name, no folder or no such file.
pub async fn serve_logo(dir: Option<PathBuf>, name: &str, head_only: bool) -> Response {
    let Some(dir) = dir.filter(|_| logo_name_ok(name)) else {
        return not_found();
    };
    let path = dir.join(name);
    // A plain file only (not a folder or anything else of that name).
    if !tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_file()) {
        return not_found();
    }
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return not_found();
    };
    let mut resp = if head_only { Vec::new().into_response() } else { bytes.into_response() };
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}
