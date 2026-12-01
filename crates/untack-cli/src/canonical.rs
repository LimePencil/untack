use std::io::{self, BufWriter, Write};
use untack_core::{extract::CanonicalSnapshot, model::Workbook, query};

type CliError = (String, String);

pub(crate) const MAX_BUFFERED_JSON_BYTES: usize = 8 * 1024 * 1024;
const STDOUT_BUFFER_BYTES: usize = 256 * 1024;

pub(crate) fn write_snapshot_stdout(
    snapshot: &mut CanonicalSnapshot,
    max_bytes: u64,
) -> Result<(), CliError> {
    if let Some(workbook) = snapshot.workbook() {
        return write_stdout(workbook, max_bytes);
    }
    let output = snapshot
        .prepare(max_bytes)
        .map_err(|error| (error.code, error.message))?;
    let mut stdout = BufWriter::with_capacity(STDOUT_BUFFER_BYTES, io::stdout().lock());
    output
        .write(&mut stdout)
        .and_then(|()| stdout.flush())
        .map_err(stdout_error)
}

pub(crate) fn write_stdout(workbook: &Workbook, max_bytes: u64) -> Result<(), CliError> {
    if max_bytes <= MAX_BUFFERED_JSON_BYTES as u64 {
        let bytes = query::bounded_json(workbook, max_bytes)
            .map_err(|error| (error.code, error.message))?;
        return io::stdout().lock().write_all(&bytes).map_err(stdout_error);
    }
    let buffered = check_budget_and_buffer(workbook, max_bytes)?;
    let mut stdout = io::stdout().lock();
    if let Some(bytes) = buffered {
        return stdout.write_all(&bytes).map_err(stdout_error);
    }
    let mut output = BufWriter::with_capacity(STDOUT_BUFFER_BYTES, stdout);
    serde_json::to_writer(&mut output, workbook).map_err(|error| stdout_error(error.into()))?;
    output.write_all(b"\n").map_err(stdout_error)?;
    output.flush().map_err(stdout_error)
}

fn stdout_error(error: io::Error) -> CliError {
    ("stdout_io".into(), error.to_string())
}

pub(crate) fn output_limit() -> CliError {
    (
        "output_limit".into(),
        "canonical JSON exceeds the output budget; use inspect, find, and read to recover bounded evidence, or raise the configured output limit".into(),
    )
}

fn check_budget_and_buffer(
    workbook: &Workbook,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, CliError> {
    let mut writer = Preflight {
        remaining: max_bytes.checked_sub(1).ok_or_else(output_limit)?,
        bytes: Some(Vec::new()),
    };
    serde_json::to_writer(&mut writer, workbook).map_err(|error| {
        if error.is_io() {
            output_limit()
        } else {
            ("serialization_error".into(), error.to_string())
        }
    })?;
    if let Some(bytes) = &mut writer.bytes {
        bytes.push(b'\n');
    }
    Ok(writer.bytes)
}

struct Preflight {
    remaining: u64,
    bytes: Option<Vec<u8>>,
}

impl Write for Preflight {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write_all(bytes)?;
        Ok(bytes.len())
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        let Some(remaining) = self.remaining.checked_sub(bytes.len() as u64) else {
            return Err(io::Error::other("encoded output byte limit exceeded"));
        };
        self.remaining = remaining;
        if let Some(buffered) = &mut self.bytes {
            if bytes.len() < MAX_BUFFERED_JSON_BYTES - buffered.len() {
                buffered.extend_from_slice(bytes);
            } else {
                self.bytes = None;
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
