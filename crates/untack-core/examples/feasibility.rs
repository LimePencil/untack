//! Independent, bounded Calamine feasibility probe. This is not the production reader.
use calamine::{DataRef, Reader, Xlsx, XlsxFormulaMetadata};
use quick_xml::{Reader as XmlReader, events::Event};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, error::Error, fs::File, io::Read, path::Path, time::Instant};
use zip::ZipArchive;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_PART: u64 = 16 * 1024 * 1024;
const FIXTURES: [&str; 7] = [
    "983cd9b1479bbf31577a3ef1132657a63c129b8441662b9cb5d96c26b86d102c",
    "542caa9a46b94a34f78f9cbf2522b43dfa12dc0e1b9a25188af5f39eadd27da0",
    "d1f772447c259665bbc45f8ed0ee1e82f0e60de7661deeaed7ab8a16fa73e34d",
    "01f95dd4c12bd0eb8c892b99b84178661cf8c561ff827014c5ad3038896fb7ac",
    "14e61d5db091195d7c17ec94db0f4bd8347014461d33842a2d72ff69480f3d74",
    "3e91685e427633ff51ba369722031a38ec27a9306153e9cad080a3cbf746ea84",
    "cdc9f478dcf4876f29a02db6d800c97718ad3f7fc5e4c3cdb38a820287265a56",
];

fn main() -> Result<()> {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    let paths = if paths.is_empty() {
        FIXTURES
            .iter()
            .map(|hash| format!("data/corpus/files/{hash}.cell"))
            .collect()
    } else {
        paths
    };
    for path in paths {
        println!("{}", serde_json::to_string(&probe(Path::new(&path))?)?);
    }
    Ok(())
}

fn part(zip: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>> {
    let mut entry = zip.by_name(name)?;
    if entry.size() > MAX_PART {
        return Err(format!("part exceeds probe bound: {name}").into());
    }
    let mut bytes = Vec::new();
    (&mut entry).take(MAX_PART + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PART {
        return Err("expanded part exceeds probe bound".into());
    }
    Ok(bytes)
}

fn attrs(e: &quick_xml::events::BytesStart<'_>) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    for attr in e.attributes() {
        let attr = attr?;
        result.insert(
            attr.key.as_ref().to_owned(),
            quick_xml::escape::unescape(&attr.value)?.into_owned(),
        );
    }
    Ok(result)
}

fn worksheet_parts(zip: &mut ZipArchive<File>) -> Result<Vec<(String, String)>> {
    let rels = part(zip, "xl/_rels/workbook.xml.rels")?;
    let mut reader = XmlReader::from_reader(rels.as_slice());
    let mut targets = BTreeMap::new();
    loop {
        match reader.read_event()? {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == "Relationship" => {
                let a = attrs(&e)?;
                if a.get("Type").is_some_and(|t| t.ends_with("/worksheet")) {
                    let target = a.get("Target").ok_or("missing relationship target")?;
                    let path = if let Some(path) = target.strip_prefix('/') {
                        path.to_owned()
                    } else {
                        format!("xl/{target}")
                    };
                    targets.insert(a.get("Id").ok_or("missing relationship ID")?.clone(), path);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let workbook = part(zip, "xl/workbook.xml")?;
    let mut reader = XmlReader::from_reader(workbook.as_slice());
    let mut sheets = Vec::new();
    loop {
        match reader.read_event()? {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == "sheet" => {
                let a = attrs(&e)?;
                if let Some(path) = a.get("r:id").and_then(|id| targets.get(id)) {
                    sheets.push((
                        a.get("name").ok_or("missing sheet name")?.clone(),
                        path.clone(),
                    ));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(sheets)
}

#[derive(Default)]
struct RawSheet {
    records: u64,
    formula_count: u64,
    empty_v: u64,
    absent_v: u64,
    formula_kinds: BTreeMap<String, u64>,
    witnesses: BTreeMap<String, Value>,
}

fn raw_sheet(bytes: &[u8]) -> Result<RawSheet> {
    let mut result = RawSheet::default();
    let mut reader = XmlReader::from_reader(bytes);
    reader.config_mut().expand_empty_elements = true;
    let mut cell: Option<BTreeMap<String, String>> = None;
    let mut formula: Option<BTreeMap<String, String>> = None;
    let mut formula_text = String::new();
    let mut v = None::<String>;
    let mut context = String::new();
    loop {
        match reader.read_event()? {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == "c" => {
                cell = Some(attrs(&e)?);
                formula = None;
                formula_text.clear();
                v = None;
                // Empty <c/> records are expanded by quick-xml below.
            }
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == "f" => {
                formula = Some(attrs(&e)?);
                context = "f".to_owned();
            }
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == "v" => {
                v = Some(String::new());
                context = "v".to_owned();
            }
            Event::Text(e) => {
                let text = e.xml10_content();
                if context == "f" {
                    formula_text.push_str(&text);
                } else if context == "v" {
                    v.as_mut().ok_or("invalid v state")?.push_str(&text);
                }
            }
            Event::GeneralRef(e) => {
                let entity = format!("&{};", e.as_ref());
                let text = quick_xml::escape::unescape(&entity)?;
                if context == "f" {
                    formula_text.push_str(&text);
                } else if context == "v" {
                    v.as_mut().ok_or("invalid v state")?.push_str(&text);
                }
            }
            Event::End(e) if e.local_name().as_ref() == "c" => {
                let a = cell.take().ok_or("invalid c state")?;
                result.records += 1;
                if v.is_none() {
                    result.absent_v += 1;
                }
                if v.as_deref() == Some("") {
                    result.empty_v += 1;
                }
                let kind = formula
                    .as_ref()
                    .map(|f| f.get("t").map(String::as_str).unwrap_or("normal"));
                if let Some(kind) = kind {
                    result.formula_count += 1;
                    *result.formula_kinds.entry(kind.to_owned()).or_default() += 1;
                }
                let address = a
                    .get("r")
                    .ok_or("probe expects explicit addresses")?
                    .clone();
                let interesting = result.records <= 4
                    || [
                        "E5", "B3", "B10", "AA2", "AB2", "AF2", "E360", "D344", "F2", "T16",
                    ]
                    .contains(&address.as_str())
                    || (formula.is_some() && result.formula_count <= 4)
                    || (result.witnesses.len() < 24
                        && (v.is_none()
                            || v.as_deref() == Some("")
                            || a.get("t").is_some_and(|t| t == "e")));
                if interesting && result.witnesses.len() < 32 {
                    result.witnesses.insert(
                        address,
                        json!({"cell_attributes":a,
                        "formula_attributes":formula,"formula_text":formula_text,
                        "v_present":v.is_some(),"v_text":v}),
                    );
                }
                context.clear();
            }
            Event::End(e) if ["f", "v"].contains(&e.local_name().as_ref()) => context.clear(),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(result)
}

fn styles(bytes: &[u8]) -> Result<Value> {
    let mut reader = XmlReader::from_reader(bytes);
    reader.config_mut().expand_empty_elements = true;
    let mut stack = Vec::<String>::new();
    let mut counts = BTreeMap::<String, u64>::new();
    let mut formats = BTreeMap::<String, Vec<String>>::new();
    let mut document_order = Vec::new();
    let mut standard_fallback = Vec::new();
    loop {
        match reader.read_event()? {
            Event::Start(e) => {
                let name = e.local_name().as_ref().to_owned();
                if name == "xf" && stack.iter().any(|n| n == "cellXfs") {
                    let branch = if stack.iter().any(|n| n == "Choice") {
                        "choice"
                    } else if stack.iter().any(|n| n == "Fallback") {
                        "fallback"
                    } else {
                        "direct"
                    };
                    *counts.entry(branch.to_owned()).or_default() += 1;
                    let id = attrs(&e)?.get("numFmtId").cloned().unwrap_or_default();
                    document_order.push(id.clone());
                    if branch != "choice" {
                        standard_fallback.push(id.clone());
                    }
                    formats.entry(branch.to_owned()).or_default().push(id);
                }
                stack.push(name);
            }
            Event::End(_) => {
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(
        json!({"cell_xfs_by_branch":counts,"num_fmt_ids_by_branch":formats,
        "all_num_fmt_ids_in_document_order":document_order,"standard_fallback_num_fmt_ids":standard_fallback}),
    )
}

fn value(value: &DataRef<'_>) -> Value {
    match value {
        DataRef::Int(n) => json!({"kind":"int","value":n}),
        DataRef::Float(n) => json!({"kind":"float","value":n}),
        DataRef::String(s) => json!({"kind":"string","value":s}),
        DataRef::SharedString(s) => json!({"kind":"string","value":s}),
        DataRef::Bool(b) => json!({"kind":"bool","value":b}),
        DataRef::DateTime(d) => {
            json!({"kind":"date_time","raw_serial":d.as_f64(),"duration":d.is_duration()})
        }
        DataRef::DateTimeIso(s) => json!({"kind":"date_time_iso","value":s}),
        DataRef::DurationIso(s) => json!({"kind":"duration_iso","value":s}),
        DataRef::Error(e) => json!({"kind":"error","value":e.to_string()}),
        DataRef::Empty => json!({"kind":"empty"}),
    }
}

fn address(pos: (u32, u32)) -> String {
    let mut column = pos.1 + 1;
    let mut chars = Vec::new();
    while column > 0 {
        chars.push((b'A' + ((column - 1) % 26) as u8) as char);
        column = (column - 1) / 26;
    }
    format!("{}{}", chars.iter().rev().collect::<String>(), pos.0 + 1)
}

fn rss() -> Option<u64> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|line| {
            line.strip_prefix("VmHWM:")
                .and_then(|s| s.split_whitespace().next()?.parse().ok())
        })
}

fn probe(path: &Path) -> Result<Value> {
    let total = Instant::now();
    let size = path.metadata()?.len();
    if size > MAX_FILE {
        return Err("input exceeds probe bound".into());
    }
    let mut hash = Sha256::new();
    let mut file = File::open(path)?;
    let mut buffer = [0u8; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    let hash = hex::encode(hash.finalize());
    let mut zip = ZipArchive::new(File::open(path)?)?;
    let expanded: u64 = (0..zip.len())
        .map(|i| zip.by_index(i).map(|f| f.size()))
        .collect::<std::result::Result<Vec<_>, _>>()?
        .iter()
        .sum();
    let sheets = worksheet_parts(&mut zip)?;
    let style_report = match part(&mut zip, "xl/styles.xml") {
        Ok(b) => styles(&b)?,
        Err(_) => Value::Null,
    };
    let shared_string_xml_bytes = zip
        .by_name("xl/sharedStrings.xml")
        .ok()
        .map(|f| f.size())
        .unwrap_or(0);
    let init = Instant::now();
    let mut workbook = match calamine::open_workbook::<Xlsx<_>, _>(path) {
        Ok(w) => w,
        Err(e) => {
            return Ok(
                json!({"path":path,"sha256":hash,"file_bytes":size,"expanded_bytes":expanded,
            "calamine_version":"0.38.0","init_error":e.to_string(),"total_ms":total.elapsed().as_secs_f64()*1000.0,
            "peak_rss_kib":rss()}),
            );
        }
    };
    let init_ms = init.elapsed().as_secs_f64() * 1000.0;
    let sheet_metadata = format!("{:?}", workbook.sheets_metadata());
    let mut reports = Vec::new();
    for (name, part_name) in sheets {
        let raw = raw_sheet(&part(&mut zip, &part_name)?)?;
        let mut witnesses = raw.witnesses;
        let start = Instant::now();
        let mut count = 0u64;
        let mut formula_kinds = BTreeMap::<String, u64>::new();
        let mut value_kinds = BTreeMap::<String, u64>::new();
        let mut observed = None::<((u32, u32), (u32, u32))>;
        let mut error = None;
        let mut reader = workbook.worksheet_cells_reader(&name)?;
        let dimensions = reader.dimensions();
        loop {
            match reader.next_cell_with_formula_metadata() {
                Ok(Some(cell)) => {
                    count += 1;
                    observed = Some(match observed {
                        Some((start, end)) => (
                            (start.0.min(cell.pos.0), start.1.min(cell.pos.1)),
                            (end.0.max(cell.pos.0), end.1.max(cell.pos.1)),
                        ),
                        None => (cell.pos, cell.pos),
                    });
                    let v = value(&cell.value);
                    *value_kinds
                        .entry(v["kind"].as_str().unwrap_or("unknown").to_owned())
                        .or_default() += 1;
                    if let Some(f) = &cell.formula {
                        let kind = match f {
                            XlsxFormulaMetadata::Normal { .. } => "normal",
                            XlsxFormulaMetadata::Shared { .. } => "shared",
                            XlsxFormulaMetadata::SharedDerived { .. } => "shared_derived",
                            _ => "other",
                        };
                        *formula_kinds.entry(kind.to_owned()).or_default() += 1;
                    }
                    if let Some(w) = witnesses.get_mut(&address(cell.pos)) {
                        w["calamine"] =
                            json!({"value":v,"formula_metadata":format!("{:?}",cell.formula)});
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    error = Some(e.to_string());
                    break;
                }
            }
        }
        let observed_rectangle_cells = observed
            .map(|(start, end)| u64::from(end.0 - start.0 + 1) * u64::from(end.1 - start.1 + 1));
        reports.push(json!({"name":name,"part":part_name,"raw_records":raw.records,"raw_formula_count":raw.formula_count,
            "raw_formula_kinds":raw.formula_kinds,"raw_v_absent":raw.absent_v,"raw_v_empty":raw.empty_v,
            "streamed_records":count,"calamine_value_kinds":value_kinds,"calamine_formula_kinds":formula_kinds,
            "declared_rectangle_cells":dimensions.len(),"observed_rectangle_cells":observed_rectangle_cells,
            "stream_error":error,"stream_ms":start.elapsed().as_secs_f64()*1000.0,
            "witnesses":witnesses}));
    }
    Ok(
        json!({"path":path,"sha256":hash,"file_bytes":size,"expanded_bytes":expanded,"shared_strings_xml_bytes":shared_string_xml_bytes,
        "calamine_version":"0.38.0","init_ms":init_ms,"total_ms":total.elapsed().as_secs_f64()*1000.0,
        "peak_rss_kib":rss(),"sheet_metadata":sheet_metadata,"styles":style_report,"sheets":reports}),
    )
}
