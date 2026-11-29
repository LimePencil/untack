//! Benchmark adapters only; production extraction is unchanged.
use calamine::{DataRef, Reader, Xlsx};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{error::Error, time::Instant};
use untack_core::{extract::extract_path, limits::Limits, model::CellValue};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().collect();
    let mode = args
        .get(1)
        .ok_or("expected untack|calamine PATH [--values]")?;
    let path = args.get(2).ok_or("missing path")?;
    let values = args.iter().any(|s| s == "--values");
    let start = Instant::now();
    let mut sheets = Vec::new();
    if mode == "untack" {
        let workbook = extract_path(path, &Limits::default())?;
        for sheet in &workbook.sheets {
            let mut cells = Vec::new();
            for cell in &sheet.cells {
                let value = cell
                    .formula
                    .as_ref()
                    .map_or(cell.stored.value.as_ref(), |f| f.cache.value.as_ref());
                let value = match value {
                    Some(CellValue::String(s)) if !s.trim().is_empty() => Some(("text", json!(s))),
                    Some(CellValue::Number(n)) => Some(("number", json!(n))),
                    Some(CellValue::Boolean(b)) => Some(("bool", json!(b))),
                    Some(CellValue::Error(s)) => Some(("error", json!(s))),
                    Some(CellValue::Date(s)) => Some(("iso_date", json!(s))),
                    Some(CellValue::Unsupported { raw: Some(s), .. }) if !s.trim().is_empty() => {
                        Some(("unsupported", json!(s)))
                    }
                    _ => None,
                };
                if let Some((kind, value)) = value {
                    cells.push(json!([
                        cell.address.row(),
                        cell.address.column(),
                        kind,
                        value
                    ]));
                }
            }
            sheets.push(summary(&sheet.name, sheet.cells.len(), cells, values));
        }
    } else if mode == "calamine" {
        let mut workbook: Xlsx<_> = calamine::open_workbook(path)?;
        for name in workbook.sheet_names() {
            let mut reader = workbook.worksheet_cells_reader(&name)?;
            let mut cells = Vec::new();
            let mut visited = 0;
            while let Some(cell) = reader.next_cell()? {
                visited += 1;
                let value = match cell.get_value() {
                    DataRef::String(s) if !s.trim().is_empty() => Some(("text", json!(s))),
                    DataRef::SharedString(s) if !s.trim().is_empty() => Some(("text", json!(s))),
                    DataRef::Int(n) => Some(("number", json!(*n as f64))),
                    DataRef::Float(n) => Some(("number", json!(n))),
                    DataRef::DateTime(d) => Some(("number", json!(d.as_f64()))),
                    DataRef::Bool(b) => Some(("bool", json!(b))),
                    DataRef::Error(e) => Some(("error", json!(e.to_string()))),
                    DataRef::DateTimeIso(s) => Some(("iso_date", json!(s))),
                    DataRef::DurationIso(s) => Some(("iso_duration", json!(s))),
                    _ => None,
                };
                if let Some((kind, value)) = value {
                    cells.push(json!([
                        cell.get_position().0 + 1,
                        cell.get_position().1 + 1,
                        kind,
                        value
                    ]));
                }
            }
            sheets.push(summary(&name, visited, cells, values));
        }
    } else {
        return Err("unknown reader".into());
    }
    let elapsed = start.elapsed().as_secs_f64();
    let rss = std::fs::read_to_string("/proc/self/status")?
        .lines()
        .find_map(|line| {
            line.strip_prefix("VmHWM:")
                .and_then(|s| s.split_whitespace().next()?.parse::<u64>().ok())
        });
    println!(
        "{}",
        json!({"reader":mode,"parse_seconds":elapsed,"peak_rss_kib":rss,"sheets":sheets})
    );
    Ok(())
}

fn summary(name: &str, visited: usize, mut cells: Vec<Value>, include_values: bool) -> Value {
    cells.sort_by_key(|c| (c[0].as_u64().unwrap(), c[1].as_u64().unwrap()));
    let mut digest = Sha256::new();
    for cell in &cells {
        digest.update(format!("{},{}\n", cell[0], cell[1]));
    }
    let mut result = json!({"name":name,"visited_records":visited,"populated":cells.len(),"coordinate_sha256":hex::encode(digest.finalize())});
    if include_values {
        result["values"] = json!(cells);
    }
    result
}
