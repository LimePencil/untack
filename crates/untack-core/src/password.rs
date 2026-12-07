//! Explicit-password extraction, retaining the identity of the encrypted input.

use crate::{
    extract::ExtractOptions,
    limits::Limits,
    model::{DerivedContent, Diagnostic, FileHash, Severity, SourceFile, Workbook},
    package::{PackageError, read_input_bytes},
    spreadsheet::OpenOptions,
};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Instant};

enum ExtractionMode {
    Evidence(ExtractOptions),
    SavedValues(OpenOptions),
}

const DECRYPTED_NOTICE: &str = "Extracted after explicit-password decryption in memory. Source identity and citations identify the original encrypted file; part contents and binary record offsets describe the decrypted workbook.";

/// Decrypt in memory and extract using the ordinary bounded readers.
/// The password is never stored in the resulting model.
pub fn extract_bytes(
    bytes: Vec<u8>,
    password: &str,
    limits: &Limits,
) -> Result<Workbook, PackageError> {
    extract(
        bytes,
        None,
        password,
        limits,
        Instant::now(),
        ExtractionMode::Evidence(ExtractOptions::default()),
    )
}

/// Read an encrypted workbook without writing a decrypted copy to disk.
pub fn extract_path(
    path: impl AsRef<Path>,
    password: &str,
    limits: &Limits,
) -> Result<Workbook, PackageError> {
    extract_path_with_options(path, password, limits, ExtractOptions::default())
}

/// Read an encrypted workbook with optional canonical evidence.
pub fn extract_path_with_options(
    path: impl AsRef<Path>,
    password: &str,
    limits: &Limits,
    options: ExtractOptions,
) -> Result<Workbook, PackageError> {
    extract_path_with_mode(
        path.as_ref(),
        password,
        limits,
        ExtractionMode::Evidence(options),
    )
}

/// Password-aware saved-value projection for content export. OOXML shared
/// formula derivations and simple blank cells can be omitted; original caches
/// and encrypted-source identity remain intact. This is not canonical evidence.
pub fn extract_saved_values_path(
    path: impl AsRef<Path>,
    password: &str,
    limits: &Limits,
) -> Result<Workbook, PackageError> {
    extract_saved_values_path_with_options(path, password, limits, OpenOptions::default())
}

/// Decrypt in memory and read saved values with explicit spreadsheet open options.
pub fn extract_saved_values_path_with_options(
    path: impl AsRef<Path>,
    password: &str,
    limits: &Limits,
    options: OpenOptions,
) -> Result<Workbook, PackageError> {
    extract_path_with_mode(
        path.as_ref(),
        password,
        limits,
        ExtractionMode::SavedValues(options),
    )
}

/// Byte-based counterpart of `extract_saved_values_path`.
pub fn extract_saved_values_bytes(
    bytes: Vec<u8>,
    password: &str,
    limits: &Limits,
) -> Result<Workbook, PackageError> {
    extract(
        bytes,
        None,
        password,
        limits,
        Instant::now(),
        ExtractionMode::SavedValues(OpenOptions::default()),
    )
}

fn extract_path_with_mode(
    path: &Path,
    password: &str,
    limits: &Limits,
    mode: ExtractionMode,
) -> Result<Workbook, PackageError> {
    let started = Instant::now();
    limits.validate()?;
    let bytes = read_input_bytes(path, limits.max_input_bytes)?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    extract(bytes, file_name, password, limits, started, mode)
}

fn elapsed(started: Instant, limits: &Limits) -> Result<u64, PackageError> {
    let millis = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    Limits::check(
        "processing milliseconds",
        millis.max(1),
        limits.max_processing_millis,
    )?;
    Ok(millis)
}

fn extract(
    bytes: Vec<u8>,
    file_name: Option<String>,
    password: &str,
    limits: &Limits,
    started: Instant,
    mode: ExtractionMode,
) -> Result<Workbook, PackageError> {
    limits.validate()?;
    Limits::check("input bytes", bytes.len() as u64, limits.max_input_bytes)?;
    let original = SourceFile {
        sha256: FileHash::parse(&hex::encode(Sha256::digest(&bytes)))
            .map_err(|_| PackageError::MalformedPackage("invalid source hash".into()))?,
        size_bytes: bytes.len() as u64,
        file_name,
    };
    let mut remaining = limits.clone();
    remaining.max_processing_millis = limits
        .max_processing_millis
        .saturating_sub(elapsed(started, limits)?);
    let decrypted = crate::encryption::decrypt_bytes(&bytes, password, &remaining)?;
    remaining.max_processing_millis = limits
        .max_processing_millis
        .saturating_sub(elapsed(started, limits)?);
    let notice_bytes = DECRYPTED_NOTICE.len() as u64;
    Limits::check("string bytes", notice_bytes, limits.max_string_bytes)?;
    Limits::check(
        "decoded text bytes",
        notice_bytes,
        limits.max_decoded_text_bytes,
    )?;
    remaining.max_decoded_text_bytes -= notice_bytes;
    let mut workbook = match mode {
        ExtractionMode::Evidence(options) => {
            crate::extract::extract_bytes_with_options(decrypted, &remaining, options)?
        }
        ExtractionMode::SavedValues(options) => {
            crate::content::extract_saved_values_bytes_with_options(decrypted, &remaining, options)?
                .workbook
        }
    };
    rebind_source(&mut workbook, original);
    workbook.diagnostics.push(Diagnostic::new(
        "decrypted_input",
        Severity::Info,
        DECRYPTED_NOTICE,
    ));
    elapsed(started, limits)?;
    Ok(workbook)
}

fn rebind_derived(value: &mut DerivedContent, hash: &FileHash) {
    for source in &mut value.provenance.sources {
        source.file_hash = hash.clone();
    }
}

fn rebind_diagnostic(value: &mut Diagnostic, hash: &FileHash) {
    if let Some(source) = &mut value.source {
        source.file_hash = hash.clone();
    }
}

fn rebind_source(workbook: &mut Workbook, source: SourceFile) {
    let hash = &source.sha256;
    for diagnostic in &mut workbook.diagnostics {
        rebind_diagnostic(diagnostic, hash);
    }
    for derived in &mut workbook.derived {
        rebind_derived(derived, hash);
    }
    for name in &mut workbook.defined_names {
        for reference in &mut name.resolved_ranges {
            reference.file_hash = hash.clone();
        }
    }
    for sheet in &mut workbook.sheets {
        for diagnostic in &mut sheet.diagnostics {
            rebind_diagnostic(diagnostic, hash);
        }
        for cell in &mut sheet.cells {
            for derived in &mut cell.derived {
                rebind_derived(derived, hash);
            }
            if let Some(derived) = cell
                .formula
                .as_mut()
                .and_then(|f| f.derived_expression.as_mut())
            {
                rebind_derived(derived, hash);
            }
        }
    }
    workbook.source = source;
}
