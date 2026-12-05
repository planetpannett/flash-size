//! Report export: an HTML page and an Excel workbook (.xlsx), written
//! without any extra libraries.

use crate::fmt;

pub struct Row {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub alloc: u64,
    pub files: u64,
    pub dirs: u64,
    pub modified: i64,
}

pub struct TypeRow {
    pub ext: String,
    pub kind: String,
    pub count: u64,
    pub size: u64,
}

pub struct Report {
    pub path: String,
    pub created: i64,
    pub size: u64,
    pub alloc: u64,
    pub files: u64,
    pub dirs: u64,
    pub free: Option<(u64, u64)>,
    pub rows: Vec<Row>,
    pub types: Vec<TypeRow>,
    pub largest: Vec<Row>,
}

// ---------- HTML ----------

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            _ => o.push(c),
        }
    }
    o
}

fn pct(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 * 100.0 / whole as f64
    }
}

pub fn html(r: &Report) -> String {
    use std::fmt::Write;
    let mut o = String::new();
    let _ = write!(
        o,
        r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Flash Size report · {title}</title>
<style>
:root{{--bg:#f6f7f9;--card:#fff;--text:#1d2330;--muted:#667085;--line:#e3e6eb;--bar:#4da3ff;--dir:#e0a526}}
@media (prefers-color-scheme:dark){{:root{{--bg:#16181d;--card:#1f232a;--text:#e8eaed;--muted:#9aa3b2;--line:#2e333c;--bar:#4da3ff;--dir:#e8b84a}}}}
*{{box-sizing:border-box}}body{{margin:0;padding:24px 16px;background:var(--bg);color:var(--text);font:14px/1.45 "Segoe UI",system-ui,sans-serif}}
main{{max-width:1100px;margin:0 auto}}h1{{font-size:22px;margin:0 0 2px}}h2{{font-size:16px;margin:28px 0 10px}}
.muted{{color:var(--muted)}}.path{{font-family:Consolas,monospace;word-break:break-all}}
.cards{{display:grid;grid-template-columns:repeat(auto-fit,minmax(150px,1fr));gap:10px;margin-top:16px}}
.card{{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:10px 12px}}.card b{{display:block;font-size:18px}}
.wrap{{overflow-x:auto;background:var(--card);border:1px solid var(--line);border-radius:8px}}
table{{border-collapse:collapse;width:100%;min-width:640px}}th,td{{padding:6px 10px;border-bottom:1px solid var(--line);text-align:left;white-space:nowrap}}
th{{font-weight:600;color:var(--muted);font-size:12px}}td.n{{text-align:right;font-variant-numeric:tabular-nums}}tr:last-child td{{border-bottom:0}}
.bar{{width:120px;height:8px;background:var(--line);border-radius:4px;overflow:hidden}}.bar i{{display:block;height:100%;background:var(--bar)}}
.dir{{color:var(--dir)}}td.name{{white-space:normal;word-break:break-word;min-width:220px}}
</style></head><body><main>
<h1>{title}</h1><div class="muted">Flash Size report · {date}</div><div class="path muted">{path}</div>
<div class="cards"><div class="card"><span class="muted">Size</span><b>{size}</b></div><div class="card"><span class="muted">Allocated</span><b>{alloc}</b></div><div class="card"><span class="muted">Files</span><b>{files}</b></div><div class="card"><span class="muted">Folders</span><b>{dirs}</b></div>"#,
        title = esc(&r.path),
        date = esc(&fmt::date(r.created)),
        path = esc(&r.path),
        size = esc(&fmt::size(r.size)),
        alloc = esc(&fmt::size(r.alloc)),
        files = fmt::count(r.files),
        dirs = fmt::count(r.dirs),
    );
    if let Some((total, free)) = r.free {
        let _ = write!(
            o,
            r#"<div class="card"><span class="muted">Free on drive</span><b>{}</b><span class="muted">of {}</span></div>"#,
            esc(&fmt::size(free)),
            esc(&fmt::size(total))
        );
    }
    o.push_str("</div>");

    let _ = write!(
        o,
        r#"<h2>Contents ({})</h2><div class="wrap"><table><tr><th>Name</th><th>Size</th><th>Allocated</th><th>% of folder</th><th>Files</th><th>Folders</th><th>Last modified</th></tr>"#,
        r.rows.len()
    );
    for x in &r.rows {
        let p = pct(x.size, r.size);
        let _ = write!(
            o,
            r#"<tr><td class="name{cls}">{icon}{name}</td><td class="n">{size}</td><td class="n">{alloc}</td><td><div class="bar"><i style="width:{p:.1}%"></i></div> <span class="muted">{p:.1}%</span></td><td class="n">{files}</td><td class="n">{dirs}</td><td>{date}</td></tr>"#,
            cls = if x.is_dir { " dir" } else { "" },
            icon = if x.is_dir { "&#128193; " } else { "" },
            name = esc(&x.name),
            size = esc(&fmt::size(x.size)),
            alloc = esc(&fmt::size(x.alloc)),
            files = if x.is_dir { fmt::count(x.files) } else { "1".into() },
            dirs = if x.is_dir { fmt::count(x.dirs) } else { "–".into() },
            date = esc(&fmt::date(x.modified)),
        );
    }
    o.push_str("</table></div>");

    if !r.types.is_empty() {
        let _ = write!(
            o,
            r#"<h2>File types ({})</h2><div class="wrap"><table><tr><th>Extension</th><th>Type</th><th>Files</th><th>Size</th><th>Share</th></tr>"#,
            r.types.len()
        );
        for t in &r.types {
            let p = pct(t.size, r.size);
            let _ = write!(
                o,
                r#"<tr><td>{}</td><td>{}</td><td class="n">{}</td><td class="n">{}</td><td><div class="bar"><i style="width:{p:.1}%"></i></div> <span class="muted">{p:.1}%</span></td></tr>"#,
                if t.ext.is_empty() { "(none)".to_string() } else { esc(&format!(".{}", t.ext)) },
                esc(&t.kind),
                fmt::count(t.count),
                esc(&fmt::size(t.size)),
            );
        }
        o.push_str("</table></div>");
    }

    if !r.largest.is_empty() {
        let _ = write!(
            o,
            r#"<h2>Largest files ({})</h2><div class="wrap"><table><tr><th>Size</th><th>Last modified</th><th>Path</th></tr>"#,
            r.largest.len()
        );
        for x in &r.largest {
            let _ = write!(
                o,
                r#"<tr><td class="n">{}</td><td>{}</td><td class="name path">{}</td></tr>"#,
                esc(&fmt::size(x.size)),
                esc(&fmt::date(x.modified)),
                esc(&x.path)
            );
        }
        o.push_str("</table></div>");
    }
    o.push_str("</main></body></html>\n");
    o
}

// ---------- Excel ----------

enum Cell {
    Text(String),
    Bytes(u64),
    Num(u64),
    Pct(f64),
}

fn col_name(mut i: usize) -> String {
    let mut s = Vec::new();
    i += 1;
    while i > 0 {
        let r = (i - 1) % 26;
        s.push(b'A' + r as u8);
        i = (i - 1) / 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

fn xml_text(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\t' | '\n' | '\r' => o.push(c),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => o.push(c),
        }
    }
    o
}

fn sheet(headers: &[(&str, f32)], rows: &[Vec<Cell>]) -> String {
    use std::fmt::Write;
    let mut o = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews><cols>"#,
    );
    for (i, (_, w)) in headers.iter().enumerate() {
        let _ = write!(o, r#"<col min="{n}" max="{n}" width="{w}" customWidth="1"/>"#, n = i + 1);
    }
    o.push_str("</cols><sheetData><row r=\"1\">");
    for (i, (h, _)) in headers.iter().enumerate() {
        let _ = write!(
            o,
            r#"<c r="{}1" t="inlineStr" s="1"><is><t>{}</t></is></c>"#,
            col_name(i),
            xml_text(h)
        );
    }
    o.push_str("</row>");
    for (ri, row) in rows.iter().enumerate() {
        let rn = ri + 2;
        let _ = write!(o, r#"<row r="{rn}">"#);
        for (ci, c) in row.iter().enumerate() {
            let at = format!("{}{rn}", col_name(ci));
            match c {
                Cell::Text(t) => {
                    let _ = write!(
                        o,
                        r#"<c r="{at}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
                        xml_text(t)
                    );
                }
                Cell::Bytes(v) | Cell::Num(v) => {
                    let _ = write!(o, r#"<c r="{at}" s="2"><v>{v}</v></c>"#);
                }
                Cell::Pct(v) => {
                    let _ = write!(o, r#"<c r="{at}" s="3"><v>{:.6}</v></c>"#, v / 100.0);
                }
            }
        }
        o.push_str("</row>");
    }
    let last = format!("{}{}", col_name(headers.len().saturating_sub(1)), rows.len() + 1);
    let _ = write!(o, r#"</sheetData><autoFilter ref="A1:{last}"/></worksheet>"#);
    o
}

pub fn xlsx(r: &Report) -> Vec<u8> {
    let contents: Vec<Vec<Cell>> = r
        .rows
        .iter()
        .map(|x| {
            vec![
                Cell::Text(x.name.clone()),
                Cell::Text(if x.is_dir { "Folder".into() } else { "File".into() }),
                Cell::Bytes(x.size),
                Cell::Text(fmt::size(x.size)),
                Cell::Bytes(x.alloc),
                Cell::Pct(pct(x.size, r.size)),
                Cell::Num(if x.is_dir { x.files } else { 1 }),
                Cell::Num(x.dirs),
                Cell::Text(fmt::date(x.modified)),
                Cell::Text(x.path.clone()),
            ]
        })
        .collect();
    let types: Vec<Vec<Cell>> = r
        .types
        .iter()
        .map(|t| {
            vec![
                Cell::Text(if t.ext.is_empty() { "(none)".into() } else { format!(".{}", t.ext) }),
                Cell::Text(t.kind.clone()),
                Cell::Num(t.count),
                Cell::Bytes(t.size),
                Cell::Text(fmt::size(t.size)),
                Cell::Pct(pct(t.size, r.size)),
            ]
        })
        .collect();
    let largest: Vec<Vec<Cell>> = r
        .largest
        .iter()
        .map(|x| {
            vec![
                Cell::Text(x.name.clone()),
                Cell::Bytes(x.size),
                Cell::Text(fmt::size(x.size)),
                Cell::Text(fmt::date(x.modified)),
                Cell::Text(x.path.clone()),
            ]
        })
        .collect();
    let summary: Vec<Vec<Cell>> = {
        let mut v = vec![
            vec![Cell::Text("Folder".into()), Cell::Text(r.path.clone())],
            vec![Cell::Text("Report made".into()), Cell::Text(fmt::date(r.created))],
            vec![Cell::Text("Size (bytes)".into()), Cell::Bytes(r.size)],
            vec![Cell::Text("Size".into()), Cell::Text(fmt::size(r.size))],
            vec![Cell::Text("Allocated (bytes)".into()), Cell::Bytes(r.alloc)],
            vec![Cell::Text("Files".into()), Cell::Num(r.files)],
            vec![Cell::Text("Folders".into()), Cell::Num(r.dirs)],
        ];
        if let Some((total, free)) = r.free {
            v.push(vec![Cell::Text("Drive size (bytes)".into()), Cell::Bytes(total)]);
            v.push(vec![Cell::Text("Free space (bytes)".into()), Cell::Bytes(free)]);
        }
        v
    };

    let sheets: Vec<(&str, String)> = vec![
        ("Summary", sheet(&[("Item", 22.0), ("Value", 60.0)], &summary)),
        (
            "Contents",
            sheet(
                &[
                    ("Name", 40.0),
                    ("Kind", 9.0),
                    ("Size (bytes)", 18.0),
                    ("Size", 12.0),
                    ("Allocated (bytes)", 18.0),
                    ("% of folder", 11.0),
                    ("Files", 11.0),
                    ("Folders", 10.0),
                    ("Last modified", 17.0),
                    ("Path", 70.0),
                ],
                &contents,
            ),
        ),
        (
            "File types",
            sheet(
                &[
                    ("Extension", 14.0),
                    ("Type", 16.0),
                    ("Files", 11.0),
                    ("Size (bytes)", 18.0),
                    ("Size", 12.0),
                    ("Share", 9.0),
                ],
                &types,
            ),
        ),
        (
            "Largest files",
            sheet(
                &[
                    ("Name", 36.0),
                    ("Size (bytes)", 18.0),
                    ("Size", 12.0),
                    ("Last modified", 17.0),
                    ("Path", 90.0),
                ],
                &largest,
            ),
        ),
    ];

    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    let mut ct = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>"#,
    );
    let mut wb = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>"#,
    );
    let mut rels = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    for (i, (name, xml)) in sheets.into_iter().enumerate() {
        let n = i + 1;
        ct.push_str(&format!(
            r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#
        ));
        wb.push_str(&format!(r#"<sheet name="{name}" sheetId="{n}" r:id="rId{n}"/>"#));
        rels.push_str(&format!(
            r#"<Relationship Id="rId{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{n}.xml"/>"#
        ));
        parts.push((format!("xl/worksheets/sheet{n}.xml"), xml.into_bytes()));
    }
    ct.push_str("</Types>");
    wb.push_str("</sheets></workbook>");
    rels.push_str(r#"<Relationship Id="rIdS" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#);
    let styles = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="4"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/><xf numFmtId="3" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="10" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#;
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;

    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".into(), ct.into_bytes()),
        ("_rels/.rels".into(), root_rels.as_bytes().to_vec()),
        ("xl/workbook.xml".into(), wb.into_bytes()),
        ("xl/_rels/workbook.xml.rels".into(), rels.into_bytes()),
        ("xl/styles.xml".into(), styles.as_bytes().to_vec()),
    ];
    files.extend(parts);
    zip_stored(&files)
}

// ---------- ZIP (stored, no compression) ----------

fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = t[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

fn zip_stored(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    let p16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
    let p32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    for (name, data) in files {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let size = data.len() as u32;
        // local header
        p32(&mut out, 0x0403_4b50);
        p16(&mut out, 20);
        p16(&mut out, 0x0800); // UTF-8 names
        p16(&mut out, 0); // stored
        p16(&mut out, 0); // time
        p16(&mut out, 0x21); // date 1980-01-01
        p32(&mut out, crc);
        p32(&mut out, size);
        p32(&mut out, size);
        p16(&mut out, name.len() as u16);
        p16(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        // central directory entry
        p32(&mut central, 0x0201_4b50);
        p16(&mut central, 20);
        p16(&mut central, 20);
        p16(&mut central, 0x0800);
        p16(&mut central, 0);
        p16(&mut central, 0);
        p16(&mut central, 0x21);
        p32(&mut central, crc);
        p32(&mut central, size);
        p32(&mut central, size);
        p16(&mut central, name.len() as u16);
        p16(&mut central, 0);
        p16(&mut central, 0);
        p16(&mut central, 0);
        p16(&mut central, 0);
        p32(&mut central, 0);
        p32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    p32(&mut out, 0x0605_4b50);
    p16(&mut out, 0);
    p16(&mut out, 0);
    p16(&mut out, files.len() as u16);
    p16(&mut out, files.len() as u16);
    p32(&mut out, cd_size);
    p32(&mut out, cd_offset);
    p16(&mut out, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Report {
        Report {
            path: "C:\\Data & <Stuff>".into(),
            created: 1_700_000_000,
            size: 3000,
            alloc: 4096,
            files: 2,
            dirs: 1,
            free: Some((10_000, 5_000)),
            rows: vec![
                Row { name: "Films".into(), path: "C:\\Data\\Films".into(), is_dir: true, size: 2000, alloc: 2048, files: 1, dirs: 0, modified: 5 },
                Row { name: "bad\u{1}name.txt".into(), path: "C:\\Data\\x".into(), is_dir: false, size: 1000, alloc: 2048, files: 0, dirs: 0, modified: 0 },
            ],
            types: vec![TypeRow { ext: "mkv".into(), kind: "Video".into(), count: 1, size: 2000 }],
            largest: vec![],
        }
    }

    #[test]
    fn writes_html_and_xlsx() {
        assert_eq!(col_name(0), "A");
        assert_eq!(col_name(25), "Z");
        assert_eq!(col_name(26), "AA");
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let r = sample();
        let h = html(&r);
        assert!(h.contains("C:\\Data &amp; &lt;Stuff&gt;"));
        assert!(h.contains("66.7%"));
        let x = xlsx(&r);
        assert_eq!(&x[0..4], b"PK\x03\x04");
        if let Ok(dir) = std::env::var("FS_EXPORT_OUT") {
            std::fs::write(std::path::Path::new(&dir).join("test.xlsx"), &x).unwrap();
            std::fs::write(std::path::Path::new(&dir).join("test.html"), &h).unwrap();
        }
    }
}
