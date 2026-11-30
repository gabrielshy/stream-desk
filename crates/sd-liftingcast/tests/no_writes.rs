//! Read-only guard: fails if any write-capable HTTP call appears in the crate's source.
//! Scans `src/` and `examples/`; this file is excluded because it lists the patterns.

use std::path::{Path, PathBuf};

const BANNED: &[&str] = &[
    ".post(",
    ".put(",
    ".delete(",
    ".patch(",
    ".request(",
    "Method::POST",
    "Method::PUT",
    "Method::DELETE",
    "Method::PATCH",
    "Method::from_bytes",
    "\"POST\"",
    "\"PUT\"",
    "\"DELETE\"",
    "\"PATCH\"",
    "\"COPY\"",
    "_bulk_docs",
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
fn crate_source_has_no_write_methods() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let this = root.join("tests").join("no_writes.rs");
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    rust_files(&root.join("examples"), &mut files);
    files.retain(|f| *f != this);
    assert!(files.iter().any(|f| f.ends_with("http.rs")), "scan found the HTTP module: {files:?}");

    let mut hits = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        for (n, line) in text.lines().enumerate() {
            for pat in BANNED {
                if line.contains(pat) {
                    hits.push(format!("{}:{}: {pat}", f.display(), n + 1));
                }
            }
        }
    }
    assert!(hits.is_empty(), "write methods found:\n{}", hits.join("\n"));
}
