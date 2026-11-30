//! Read-only guard over the crate's source (`src/` and `examples/`): exactly one place builds an
//! MCP request, it is a POST of a JSON-RPC `tools/call`, and no other HTTP method or JSON-RPC
//! method appears. The only other request is `live.rs`'s POST of a meet's timestamp log. The runtime half of the guarantee (unknown tool names are never sent) is in
//! `tests/client.rs`.

use std::path::{Path, PathBuf};

const BANNED: &[&str] = &[
    ".put(",
    ".delete(",
    ".patch(",
    ".head(",
    ".request(",
    "Method::",
    "http.get(",
    "\"PUT\"",
    "\"DELETE\"",
    "\"PATCH\"",
    "\"initialize\"",
    "resources/",
    "prompts/",
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn only_tools_call_is_ever_posted() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    rust_files(&root.join("examples"), &mut files);
    assert!(files.len() >= 10);
    let mut posts = Vec::new();
    let mut methods = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        for (n, line) in text.lines().enumerate() {
            for b in BANNED {
                assert!(!line.contains(b), "{}:{}: {b}", f.display(), n + 1);
            }
            if line.contains(".post(") {
                posts.push(format!("{}:{}", f.file_name().unwrap().to_string_lossy(), n + 1));
            }
            if line.contains("\"method\":") {
                methods.push(line.trim().to_owned());
            }
        }
    }
    // The MCP client's read-only call, and the live-timings writer (`live.rs`, its own endpoint).
    assert_eq!(posts.len(), 2, "{posts:?}");
    assert!(posts[0].starts_with("client.rs:") || posts[1].starts_with("client.rs:"), "{posts:?}");
    assert!(posts[0].starts_with("live.rs:") || posts[1].starts_with("live.rs:"), "{posts:?}");
    assert_eq!(methods, ["\"method\": \"tools/call\","]);
}

#[test]
fn the_live_writer_never_touches_names_or_the_registration_list() {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("live.rs")).unwrap();
    for banned in ["registration", "birth", "Person", "rehearsal: true"] {
        let hits: Vec<&str> = text.lines().filter(|l| l.contains(banned)).collect();
        assert!(hits.is_empty(), "{banned}: {hits:?}");
    }
    // `lifter_name` appears only where it is removed.
    let names: Vec<&str> = text.lines().filter(|l| l.contains("lifter_name") && !l.trim_start().starts_with("//")).collect();
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(names[0].contains("remove(\"lifter_name\")"), "{names:?}");
}
