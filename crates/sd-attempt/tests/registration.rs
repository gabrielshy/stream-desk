//! A registration list read from CSV and from `.xlsx` (built here, with shared strings, an inline
//! string, numbers and an Excel date serial) gives the same rows. Invented people only.

use std::io::Write;

use sd_attempt::registration::{Order, Row, columns, order_of, read_rows};
use sd_attempt::{Date, table};

fn meet() -> Date {
    Date::from_ymd(2026, 12, 19).unwrap()
}

fn xlsx() -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let mut put = |name: &str, text: &str| {
            z.start_file(name, o).unwrap();
            z.write_all(text.as_bytes()).unwrap();
        };
        put("[Content_Types].xml", r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#);
        put("xl/workbook.xml", r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Entries" sheetId="1" r:id="rId1"/></sheets></workbook>"#);
        put("xl/_rels/workbook.xml.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="worksheet" Target="worksheets/entries.xml"/></Relationships>"#);
        put("xl/sharedStrings.xml", r#"<?xml version="1.0"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>Lifter</t></si><si><t>DOB</t></si><si><t>State</t></si><si><t>Wren Halvorsen</t></si><si><r><t>Odile </t></r><r><t>Fenwick</t></r></si><si><t>TX</t></si></sst>"#);
        put(
            "xl/worksheets/entries.xml",
            r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c></row>
<row r="2"><c r="A2" t="s"><v>3</v></c><c r="B2"><v>39519</v></c><c r="C2" t="s"><v>5</v></c></row>
<row r="3"><c r="A3" t="s"><v>4</v></c><c r="B3" t="str"><v>2001-07-04</v></c><c r="C3" t="s"><v>5</v></c></row>
<row r="4"><c r="A4" t="inlineStr"><is><t>Pell Draycott</t></is></c><c r="C4" t="s"><v>5</v></c></row>
</sheetData></worksheet>"#,
        );
        z.finish().unwrap();
    }
    buf.into_inner()
}

fn names_and_births(rows: &[Vec<String>]) -> Vec<(String, Option<i32>)> {
    let cols = columns(&rows[0]);
    let col = cols.birth;
    let (order, settled) = order_of(rows.iter().skip(1).filter_map(|r| col.and_then(|c| r.get(c))).map(String::as_str));
    read_rows(rows, &cols, order, settled, meet())
        .into_iter()
        .map(|r| match r {
            Row::Ok(g) => (g.name, g.birth.map(|b| b.age_on(meet()).0)),
            Row::Rejected(_, n, why) => (format!("{n}: {why}"), None),
        })
        .collect()
}

#[test]
fn xlsx_and_csv_give_the_same_rows() {
    let from_xlsx = table::read(&xlsx(), "entries.xlsx").unwrap();
    let csv = "\u{FEFF}Lifter,DOB,State\r\nWren Halvorsen,3/12/2008,TX\r\n\"Odile Fenwick\",2001-07-04,TX\r\nPell Draycott,,TX\r\n";
    let from_csv = table::read(csv.as_bytes(), "entries.csv").unwrap();
    assert_eq!(names_and_births(&from_xlsx), names_and_births(&from_csv));
    assert_eq!(names_and_births(&from_csv), [("Wren Halvorsen".to_string(), Some(18)), ("Odile Fenwick".to_string(), Some(25)), ("Pell Draycott".to_string(), None)]);
    assert_eq!(from_xlsx[1][2], "TX");
}

#[test]
fn an_ambiguous_order_defaults_to_month_first_and_a_settled_one_rejects_contradictions() {
    let rows = table::read("Name;DOB\nA B;3/4/2008\nC D;5/6/2009\n".as_bytes(), "x.csv").unwrap();
    let cols = columns(&rows[0]);
    let (order, settled) = order_of(rows.iter().skip(1).map(|r| r[1].as_str()));
    assert_eq!((order, settled), (Order::MonthFirst, false));
    let rows = table::read("Name\tDOB\nA B\t25/4/2008\nC D\t4/25/2009\n".as_bytes(), "x.tsv").unwrap();
    let (order, settled) = order_of(rows.iter().skip(1).map(|r| r[1].as_str()));
    assert_eq!((order, settled), (Order::DayFirst, true));
    let read = read_rows(&rows, &cols, order, settled, meet());
    assert!(matches!(&read[1], Row::Rejected(3, n, why) if n == "C D" && why.contains("does not fit the date order")), "{read:?}");
}

#[test]
fn unreadable_files_name_the_first_problem() {
    assert!(table::read(b"PK\x03\x04garbage", "x.xlsx").unwrap_err().contains(".xlsx file could not be read"));
    assert_eq!(table::read(b"\n\n", "x.csv").unwrap_err(), "The file has no rows.");
    assert!(table::read(&[0xff, 0xfe, 0x41], "x.csv").unwrap_err().contains("not text"));
}
