//! Pages compared with what Excel, Word and PowerPoint show for the same parts.
use crate::{
    Cancellation, DocumentId, OfficeFormat, OfficeSession, OfficeSource, OfficeTarget, SheetId,
};
use std::{
    io::{self, Cursor, Write},
    sync::Arc,
};
use zip::{ZipWriter, write::SimpleFileOptions};

struct Source(Vec<u8>);
impl OfficeSource for Source {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn read_at(&self, offset: u64, output: &mut [u8], _: &Cancellation) -> io::Result<usize> {
        let bytes = self.0.get(offset as usize..).unwrap_or(&[]);
        let length = bytes.len().min(output.len());
        output[..length].copy_from_slice(&bytes[..length]);
        Ok(length)
    }
}

const TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const RELATION: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const SHEET: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

fn zip(parts: &[(&str, String)]) -> Arc<dyn OfficeSource> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, contents) in parts {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(contents.as_bytes()).unwrap();
    }
    Arc::new(Source(writer.finish().unwrap().into_inner()))
}

fn relationships(entries: &[(&str, &str, &str)]) -> String {
    let entries: String = entries
        .iter()
        .map(|(id, kind, target)| {
            format!(r#"<Relationship Id="{id}" Type="{RELATION}/{kind}" Target="{target}"/>"#)
        })
        .collect();
    format!(r#"<Relationships xmlns="{PACKAGE}">{entries}</Relationships>"#)
}

fn main_part(part: &str, content_type: &str) -> [(&'static str, String); 2] {
    [
        (
            "[Content_Types].xml",
            format!(
                r#"<Types xmlns="{TYPES}"><Override PartName="/{part}" ContentType="application/vnd.openxmlformats-officedocument.{content_type}.main+xml"/></Types>"#
            ),
        ),
        (
            "_rels/.rels",
            relationships(&[("r1", "officeDocument", part)]),
        ),
    ]
}

fn page(session: &mut OfficeSession, target: OfficeTarget) -> String {
    let page = session.render(target, &Cancellation::default()).unwrap();
    String::from_utf8(page.bytes.to_vec()).unwrap()
}

fn open(parts: &[(&str, String)], format: OfficeFormat) -> OfficeSession {
    OfficeSession::open(zip(parts), format, &Cancellation::default()).unwrap()
}

fn workbook(sheet_data: &str, styles: Option<&str>, workbook_properties: &str) -> OfficeSession {
    let mut parts = main_part("xl/workbook.xml", "spreadsheetml.sheet").to_vec();
    let mut links = vec![("w1", "worksheet", "worksheets/sheet1.xml")];
    if styles.is_some() {
        links.push(("s1", "styles", "styles.xml"));
    }
    parts.extend([
        ("xl/_rels/workbook.xml.rels", relationships(&links)),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{SHEET}" xmlns:r="{RELATION}">{workbook_properties}<sheets><sheet name="Sales" sheetId="1" r:id="w1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(r#"<worksheet xmlns="{SHEET}"><sheetData>{sheet_data}</sheetData></worksheet>"#),
        ),
    ]);
    if let Some(styles) = styles {
        parts.push(("xl/styles.xml", styles.to_owned()));
    }
    open(&parts, OfficeFormat::Xlsx)
}

/// Cell formats 0-7: General, the system date, 0.00%, #,##0, a Czech currency, a
/// time, scaled thousands and an ISO date-time.
fn styles() -> String {
    let formats = [0, 14, 10, 3, 164, 20, 165, 22]
        .map(|id| format!(r#"<xf numFmtId="{id}" fontId="0" fillId="0" borderId="0" xfId="0"/>"#))
        .concat();
    format!(
        r##"<styleSheet xmlns="{SHEET}"><numFmts count="2"><numFmt numFmtId="164" formatCode="#,##0.00\ &quot;Kč&quot;"/><numFmt numFmtId="165" formatCode="#,##0,&quot;k&quot;"/></numFmts><fonts count="1"><font><sz val="11"/></font></fonts><cellXfs count="8">{formats}</cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"##
    )
}

fn cells(values: &[(&str, u32, &str)]) -> String {
    let cells: String = values
        .iter()
        .map(|(reference, style, value)| {
            format!(r#"<c r="{reference}" s="{style}"><v>{value}</v></c>"#)
        })
        .collect();
    format!(r#"<row r="1">{cells}</row>"#)
}

#[test]
fn xlsx_numbers_show_their_cell_formats_as_excel_does() {
    let data = cells(&[
        ("A1", 1, "45292"),
        ("B1", 2, "0.23417777126958556"),
        ("C1", 3, "1200"),
        ("D1", 4, "19.99"),
        ("E1", 5, "0.5625"),
        ("F1", 6, "123456789"),
        ("G1", 0, "0.30000000000000004"),
        ("H1", 7, "45630.75"),
    ]);
    let mut session = workbook(&data, Some(&styles()), "");
    let html = page(&mut session, OfficeTarget::SheetFirst { sheet: SheetId(0) });
    for shown in [
        r#"<td class="n">2024-01-01</td>"#,
        r#"<td class="n">23.42%</td>"#,
        r#"<td class="n">1,200</td>"#,
        r#"<td class="n">19.99 Kč</td>"#,
        r#"<td class="n">13:30</td>"#,
        r#"<td class="n">123,457k</td>"#,
        r#"<td class="n">0.3</td>"#,
        r#"<td class="n">2024-12-04 18:00</td>"#,
    ] {
        assert!(html.contains(shown), "{shown} in {html}");
    }
    assert!(!html.contains("45292"), "{html}");
}

#[test]
fn xlsx_1904_dates_formulas_and_text_cells_keep_their_meaning() {
    let data = r#"<row r="1"><c r="A1" s="1"><v>43830</v></c><c r="B1" s="2"><f>A1/2</f><v>0.5</v></c><c r="C1" s="1" t="str"><f>"x"</f><v>45292</v></c><c r="D1" s="1" t="e"><v>#DIV/0!</v></c><c r="E1" s="1"><v>-5</v></c></row>"#;
    let mut session = workbook(data, Some(&styles()), r#"<workbookPr date1904="1"/>"#);
    let html = page(&mut session, OfficeTarget::SheetFirst { sheet: SheetId(0) });
    for shown in [
        r#"<td class="n">2024-01-01</td>"#,
        r#"<td class="n">50.00%</td>"#,
        "<td>45292</td>",
        "<td>#DIV/0!</td>",
        r#"<td class="n">-5</td>"#,
    ] {
        assert!(html.contains(shown), "{shown} in {html}");
    }
}

#[test]
fn xlsx_without_a_style_sheet_shows_general_numbers() {
    let data = cells(&[("A1", 3, "23987.999999999996"), ("B1", 0, "1E-3")]);
    let mut session = workbook(&data, None, "");
    let html = page(&mut session, OfficeTarget::SheetFirst { sheet: SheetId(0) });
    assert!(html.contains(r#"<td class="n">23988</td>"#), "{html}");
    assert!(html.contains(r#"<td class="n">0.001</td>"#), "{html}");
}

#[allow(dead_code)]
fn document_page(session: &mut OfficeSession) -> String {
    page(
        session,
        OfficeTarget::DocumentWindow {
            document: DocumentId(0),
            block: 0,
        },
    )
}
