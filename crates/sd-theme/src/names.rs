//! Path rules shared by the checker (manifest paths) and the importer (zip entry names).

const RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2",
    "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// A Windows device name such as `con` or `nul.txt`.
pub(crate) fn is_reserved(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or("").trim_end().to_ascii_lowercase();
    RESERVED.contains(&stem.as_str())
}

/// Splits a relative path written with `/` into components, or says why it is not allowed.
/// `.` and empty components are dropped; `..`, backslashes, drive letters, a leading `/`, NUL
/// and control characters, Windows-illegal characters and device names are refused.
pub(crate) fn components(raw: &str) -> Result<Vec<String>, &'static str> {
    if raw.is_empty() {
        return Err("the name is empty");
    }
    if raw.contains('\\') {
        return Err("the name contains a backslash");
    }
    if raw.starts_with('/') {
        return Err("the path is absolute");
    }
    if raw.contains(':') {
        return Err("the path has a drive letter or a colon");
    }
    let mut out = Vec::new();
    for part in raw.split('/') {
        match part {
            "" | "." => continue,
            ".." => return Err("the path climbs out of its folder with .."),
            _ => {}
        }
        if part.chars().any(|c| c.is_control() || "<>\"|?*".contains(c)) {
            return Err("the name has a control or reserved character");
        }
        if part.ends_with('.') || part.ends_with(' ') {
            return Err("a name ends with a dot or a space");
        }
        if is_reserved(part) {
            return Err("the name is a reserved Windows device name");
        }
        out.push(part.to_string());
    }
    Ok(out)
}

/// `[a-z0-9][a-z0-9-]{0,63}`
pub(crate) fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}
