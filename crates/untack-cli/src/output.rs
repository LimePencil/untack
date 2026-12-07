//! Validated table exports: no destination is changed until rendering and receipt encoding succeed.

use serde::Serialize;
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use untack_core::{
    model::{ExtractionStatus, FileHash, SourceRef},
    query,
    tables::{FormulaView, TableDocument, TablePresentation},
};

type CliError = (String, String);

#[derive(Serialize)]
struct TableReceipt<'a> {
    saved: bool,
    exit_status_reason: &'static str,
    presentation: &'a TablePresentation,
    source: &'a SourceRef,
    extraction_status: ExtractionStatus,
    complete_for_requested_range: bool,
    format: &'a str,
    output_path: &'a Path,
    bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    formula_view: Option<FormulaView>,
}

#[derive(Serialize)]
struct DocumentReceipt<'a> {
    bytes: usize,
    extraction_status: ExtractionStatus,
    file_hash: &'a FileHash,
    format: &'static str,
    output_path: &'a Path,
    saved: bool,
}

pub fn save_table(
    input: &Path,
    destination: &Path,
    table: &TableDocument,
    format: &str,
    formula_view: FormulaView,
    max_output_bytes: u64,
) -> Result<Vec<u8>, CliError> {
    let bytes = table.document.len();
    if bytes as u64 > max_output_bytes {
        return Err((
            "output_limit".into(),
            format!("document bytes {bytes} exceed limit {max_output_bytes}"),
        ));
    }
    let receipt = query::bounded_json(
        &TableReceipt {
            saved: true,
            exit_status_reason: if table.extraction_status == ExtractionStatus::Partial {
                "partial_workbook_extraction"
            } else {
                "complete"
            },
            presentation: &table.presentation,
            source: &table.source,
            extraction_status: table.extraction_status,
            complete_for_requested_range: table.complete_for_requested_range,
            format,
            output_path: destination,
            bytes,
            formula_view: (formula_view != FormulaView::Evidence).then_some(formula_view),
        },
        max_output_bytes,
    )
    .map_err(|error| (error.code, error.message))?;
    write_document(input, destination, table.document.as_bytes())?;
    Ok(receipt)
}

pub fn save_document(
    input: &Path,
    destination: &Path,
    rendered: &[u8],
    format: &'static str,
    extraction_status: ExtractionStatus,
    file_hash: &FileHash,
    max_output_bytes: u64,
) -> Result<Vec<u8>, CliError> {
    if rendered.len() as u64 > max_output_bytes {
        return Err((
            "output_limit".into(),
            format!("{format} document exceeds output limit"),
        ));
    }
    let receipt = query::bounded_json(
        &DocumentReceipt {
            bytes: rendered.len(),
            extraction_status,
            file_hash,
            format,
            output_path: destination,
            saved: true,
        },
        max_output_bytes,
    )
    .map_err(|error| (error.code, error.message))?;
    write_document(input, destination, rendered)?;
    Ok(receipt)
}

pub fn write_document(input: &Path, destination: &Path, rendered: &[u8]) -> Result<(), CliError> {
    stage_document(input, destination, rendered)?.persist(input, destination)
}

pub(crate) struct StagedDocument {
    target: PathBuf,
    temporary: TemporaryFile,
}

impl StagedDocument {
    pub(crate) fn persist(self, input: &Path, destination: &Path) -> Result<(), CliError> {
        let (target, _) = checked_destination(input, destination)?;
        if target != self.target {
            return Err(invalid_destination(
                destination,
                "output parent changed while saving",
            ));
        }
        self.temporary
            .persist(&target)
            .map_err(|error| output_io(destination, error))
    }
}

pub(crate) fn stage_document(
    input: &Path,
    destination: &Path,
    rendered: &[u8],
) -> Result<StagedDocument, CliError> {
    let (target, existing) = checked_destination(input, destination)?;
    let parent = target.parent().expect("checked destination has a parent");
    let mut temporary =
        TemporaryFile::create(parent).map_err(|error| output_io(destination, error))?;
    let file = temporary.file.as_mut().expect("temporary file is open");
    file.write_all(rendered)
        .map_err(|error| output_io(destination, error))?;
    if let Some(metadata) = existing {
        file.set_permissions(metadata.permissions())
            .map_err(|error| output_io(destination, error))?;
    }
    file.sync_all()
        .map_err(|error| output_io(destination, error))?;
    drop(temporary.file.take());
    Ok(StagedDocument { target, temporary })
}

fn output_io(path: &Path, error: io::Error) -> CliError {
    (
        "output_io".into(),
        format!("could not save document to {path:?}: {error}"),
    )
}

fn invalid_destination(path: &Path, reason: &str) -> CliError {
    (
        "invalid_output".into(),
        format!("cannot save to {path:?}: {reason}"),
    )
}

fn checked_destination(
    input: &Path,
    destination: &Path,
) -> Result<(PathBuf, Option<Metadata>), CliError> {
    let name = destination
        .file_name()
        .ok_or_else(|| invalid_destination(destination, "output must name a regular file"))?;
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = fs::canonicalize(parent).map_err(|error| output_io(destination, error))?;
    let target = parent.join(name);
    let existing = match fs::symlink_metadata(&target) {
        Ok(metadata) => {
            if !metadata.is_file() {
                return Err(invalid_destination(
                    destination,
                    "existing output must be a regular file; symlinks and directories are refused",
                ));
            }
            Some(metadata)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(output_io(destination, error)),
    };
    let canonical_input = fs::canonicalize(input).map_err(|error| output_io(destination, error))?;
    let input_metadata = fs::metadata(input).map_err(|error| output_io(destination, error))?;
    let aliases_input = match &existing {
        Some(_) if cfg!(windows) => {
            fs::canonicalize(&target).map_err(|error| output_io(destination, error))?
                == canonical_input
        }
        Some(metadata) => same_file(&input_metadata, metadata),
        None => false,
    };
    if target == canonical_input || aliases_input {
        return Err(invalid_destination(
            destination,
            "output refers to the input workbook; choose a different file",
        ));
    }
    if cfg!(target_os = "wasi") && existing.is_some() {
        return Err(invalid_destination(
            destination,
            "WASI output must name a new file",
        ));
    }
    Ok((target, existing))
}

#[cfg(unix)]
fn same_file(first: &Metadata, second: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    first.dev() == second.dev() && first.ino() == second.ino()
}

#[cfg(not(unix))]
fn same_file(_first: &Metadata, _second: &Metadata) -> bool {
    false
}

struct TemporaryFile {
    path: Option<PathBuf>,
    file: Option<File>,
}

impl TemporaryFile {
    fn create(parent: &Path) -> io::Result<Self> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        #[cfg(not(target_os = "wasi"))]
        let owner = std::process::id();
        #[cfg(target_os = "wasi")]
        let owner = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        for _ in 0..128 {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".untack-export-{owner}-{id}.tmp"));
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(file) => {
                    return Ok(Self {
                        path: Some(path),
                        file: Some(file),
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a unique temporary output file",
        ))
    }

    #[cfg(not(target_os = "wasi"))]
    fn persist(mut self, target: &Path) -> io::Result<()> {
        let path = self.path.as_deref().expect("temporary path is owned");
        fs::rename(path, target)?;
        self.path = None;
        Ok(())
    }

    #[cfg(target_os = "wasi")]
    fn persist(self, target: &Path) -> io::Result<()> {
        let path = self.path.as_deref().expect("temporary path is owned");
        fs::hard_link(path, target)
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        drop(self.file.take());
        if let Some(path) = &self.path {
            let _ = fs::remove_file(path);
        }
    }
}
