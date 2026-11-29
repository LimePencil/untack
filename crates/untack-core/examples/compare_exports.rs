//! Measure the actual compact/canonical content pipeline, including rendering.
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{error::Error, time::Instant};
use untack_core::{content, export, extract, limits::Limits};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().collect();
    let mode = args.get(1).ok_or("expected canonical|content PATH")?;
    let path = args.get(2).ok_or("missing path")?;
    let limits = Limits::default();
    let started = Instant::now();
    if !matches!(mode.as_str(), "canonical" | "content") {
        return Err("expected canonical|content PATH".into());
    }
    let compact = (mode == "content")
        .then(|| content::extract_path(path, &limits))
        .transpose()?;
    let canonical = (mode == "canonical")
        .then(|| extract::extract_path(path, &limits))
        .transpose()?;
    let workbook = compact
        .as_ref()
        .map(|c| c.workbook())
        .or(canonical.as_ref())
        .unwrap();
    let read_seconds = started.elapsed().as_secs_f64();
    let render_started = Instant::now();
    let markdown = export::markdown(workbook, None, &limits)?;
    let render_seconds = render_started.elapsed().as_secs_f64();
    let total_seconds = started.elapsed().as_secs_f64();
    let rss = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|line| {
                line.strip_prefix("VmHWM:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
        });
    let mut result = json!({
        "mode": mode,
        "read_seconds": read_seconds,
        "render_seconds": render_seconds,
        "total_seconds": total_seconds,
        "peak_rss_kib": rss,
        "markdown_bytes": markdown.len(),
        "markdown_sha256": hex::encode(Sha256::digest(markdown.as_bytes())),
        "retained_cells": workbook.sheets.iter().map(|s| s.cells.len()).sum::<usize>(),
        "extraction_status": workbook.extraction_status,
    });
    if let Some(compact) = &compact {
        result["content_reader"] = serde_json::to_value(compact.report())?;
    }
    println!("{result}");
    Ok(())
}
