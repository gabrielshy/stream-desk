//! A spreadsheet as rows of text: a CSV (comma, semicolon or tab, a UTF-8 BOM, quoted fields with
//! `""` and line breaks inside, CRLF or LF) or the first sheet of an Excel `.xlsx` (read with the
//! `zip` and `roxmltree` crates already in the build: shared strings, inline strings, numbers as
//! written, booleans). Empty rows are dropped. Excel dates stay numbers (serial days); the caller
//! knows which column holds dates. Nothing here names a person or keeps the file.

use std::io::{Cursor, Read};

/// The rows of a sheet, the first being the header row.
pub type Rows = Vec<Vec<String>>;

/// Largest file read.
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

/// Reads `bytes` as `.xlsx` when they are a zip file (or the name ends in `.xlsx`), else as CSV.
pub fn read(bytes: &[u8], file_name: &str) -> Result<Rows, String> {
    if bytes.len() > MAX_BYTES {
        return Err("The file is too large for a registration list.".into());
    }
    let rows = if bytes.starts_with(b"PK\x03\x04") || file_name.to_ascii_lowercase().ends_with(".xlsx") {
        xlsx(bytes)?
    } else {
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        let text = std::str::from_utf8(bytes).map_err(|_| "The file is not text in UTF-8. Save it from Excel as \"CSV UTF-8\" or as an .xlsx workbook.".to_string())?;
        csv(text)?
    };
    let rows: Rows = rows.into_iter().filter(|r| r.iter().any(|f| !f.trim().is_empty())).collect();
    if rows.is_empty() {
        return Err("The file has no rows.".into());
    }
    Ok(rows)
}

/// The separator: whichever of tab, semicolon and comma the first line has most of.
fn separator(text: &str) -> char {
    let first = text.lines().next().unwrap_or("");
    let count = |c: char| first.matches(c).count();
    [('\t', count('\t')), (';', count(';')), (',', count(','))].into_iter().max_by_key(|(_, n)| *n).map_or(',', |(c, _)| c)
}

pub fn csv(text: &str) -> Result<Rows, String> {
    let sep = separator(text);
    let mut out = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.trim().is_empty() => {
                field.clear();
                quoted = true;
            }
            c if c == sep => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                out.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if quoted {
        return Err(format!("A quoted field is not closed (row {}).", out.len() + 1));
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        out.push(row);
    }
    Ok(out)
}

fn entry(zip: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<String> {
    let mut f = zip.by_name(name).ok()?;
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    Some(s)
}

/// "BC12" to the 0-based column 54.
fn column_of(cell_ref: &str) -> Option<usize> {
    let letters: String = cell_ref.chars().take_while(char::is_ascii_alphabetic).collect();
    if letters.is_empty() {
        return None;
    }
    letters.chars().try_fold(0usize, |n, c| Some(n * 26 + (c.to_ascii_uppercase() as usize - 'A' as usize + 1))).map(|n| n - 1)
}

/// All the text under a node (`<t>` runs of rich text joined).
fn text_of(n: roxmltree::Node<'_, '_>) -> String {
    n.descendants().filter(|d| d.has_tag_name("t")).filter_map(|d| d.text()).collect()
}

fn xlsx(bytes: &[u8]) -> Result<Rows, String> {
    let bad = || "This .xlsx file could not be read. Save it again from Excel, or as CSV.".to_string();
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| bad())?;
    let shared: Vec<String> = match entry(&mut zip, "xl/sharedStrings.xml") {
        Some(x) => {
            let doc = roxmltree::Document::parse(&x).map_err(|_| bad())?;
            doc.root_element().children().filter(|n| n.has_tag_name("si")).map(text_of).collect()
        }
        None => Vec::new(),
    };
    let sheet = first_sheet(&mut zip).ok_or_else(|| "This workbook has no sheet.".to_string())?;
    let xml = entry(&mut zip, &sheet).ok_or_else(bad)?;
    let doc = roxmltree::Document::parse(&xml).map_err(|_| bad())?;
    let mut rows = Vec::new();
    for r in doc.descendants().filter(|n| n.has_tag_name("row")) {
        let mut row: Vec<String> = Vec::new();
        for (i, c) in r.children().filter(|n| n.has_tag_name("c")).enumerate() {
            let col = c.attribute("r").and_then(column_of).unwrap_or(i);
            let v = c.children().find(|n| n.has_tag_name("v")).and_then(|v| v.text()).unwrap_or("");
            let value = match c.attribute("t") {
                Some("s") => v.trim().parse::<usize>().ok().and_then(|k| shared.get(k).cloned()).unwrap_or_default(),
                Some("inlineStr") => c.children().find(|n| n.has_tag_name("is")).map(text_of).unwrap_or_default(),
                Some("b") => if v == "1" { "TRUE".into() } else { "FALSE".into() },
                _ => v.to_owned(),
            };
            if row.len() <= col {
                row.resize(col + 1, String::new());
            }
            row[col] = value;
        }
        rows.push(row);
    }
    Ok(rows)
}

/// The first sheet's part name, from the workbook and its relationships; else `sheet1.xml`.
fn first_sheet(zip: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Option<String> {
    let fallback = "xl/worksheets/sheet1.xml".to_string();
    let (Some(wb), Some(rels)) = (entry(zip, "xl/workbook.xml"), entry(zip, "xl/_rels/workbook.xml.rels")) else {
        return zip.by_name(&fallback).is_ok().then_some(fallback);
    };
    let wb = roxmltree::Document::parse(&wb).ok()?;
    let rid = wb.descendants().find(|n| n.has_tag_name("sheet"))?.attributes().find(|a| a.name() == "id")?.value().to_owned();
    let rels = roxmltree::Document::parse(&rels).ok()?;
    let target = rels.descendants().find(|n| n.has_tag_name("Relationship") && n.attribute("Id") == Some(rid.as_str()))?.attribute("Target")?;
    let t = target.trim_start_matches('/');
    Some(if t.starts_with("xl/") { t.to_owned() } else { format!("xl/{t}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separators_and_quotes() {
        let r = csv("a;b;c\r\n1;\"x;y\";\"say \"\"hi\"\"\"\r\n").unwrap();
        assert_eq!(r, [vec!["a", "b", "c"], vec!["1", "x;y", "say \"hi\""]]);
        let r = csv("a\tb\n1\t2").unwrap();
        assert_eq!(r[1], ["1", "2"]);
        assert!(csv("a,b\n\"open,2\n").is_err());
        assert_eq!(column_of("A1"), Some(0));
        assert_eq!(column_of("AA3"), Some(26));
    }
}
