//! Optional local snapshots. Cache entries contain extracted workbook data.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};
use untack_core::{
    extract::{DelimitedFormat, ExtractOptions},
    limits::Limits,
    model::Workbook,
};

const MAGIC: &[u8; 8] = b"HCACHE01";
const HEADER: u64 = 80;
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn time_check(started: Instant, max_millis: u64) -> io::Result<()> {
    if started.elapsed().as_millis() >= max_millis as u128 {
        return Err(invalid("cache processing time limit exceeded"));
    }
    Ok(())
}

fn hash_reader(reader: &mut impl Read, started: Instant, max_millis: u64) -> io::Result<[u8; 32]> {
    let mut digest = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        time_check(started, max_millis)?;
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(digest.finalize().into())
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(crate) struct Cache {
    path: PathBuf,
    key: [u8; 32],
    source_hash: String,
    source_size: u64,
    source_name: Option<String>,
    max_bytes: u64,
    max_millis: u64,
    started: Instant,
}

impl Cache {
    pub(crate) fn prepare(
        directory: &Path,
        source: &Path,
        limits: &Limits,
        options: ExtractOptions,
        input_format: Option<DelimitedFormat>,
        max_bytes: u64,
    ) -> io::Result<Self> {
        let started = Instant::now();
        require_private_cache_support()?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(directory)?;
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(invalid(
                "cache path must be a directory, not a symbolic link",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(invalid(
                    "cache directory must permit access only to its owner",
                ));
            }
        }
        let mut input = File::open(source)?;
        let source_size = input.metadata()?.len();
        if source_size > limits.max_input_bytes {
            return Err(invalid("input exceeds the configured byte limit"));
        }
        let source_digest = hash_reader(
            &mut Read::by_ref(&mut input).take(limits.max_input_bytes.saturating_add(1)),
            started,
            limits.max_processing_millis,
        )?;
        if input.stream_position()? > limits.max_input_bytes {
            return Err(invalid("input exceeds the configured byte limit"));
        }
        let source_name = source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let mut key = Sha256::new();
        key.update(MAGIC);
        key.update(hash_reader(
            &mut File::open(std::env::current_exe()?)?,
            started,
            limits.max_processing_millis,
        )?);
        key.update(source_digest);
        key.update(serde_json::to_vec(&(source_size, &source_name, limits))?);
        if let Some(format) = input_format {
            key.update(serde_json::to_vec(&format)?);
        }
        if options.include_charts {
            key.update(b"\0include_charts");
        }
        let key: [u8; 32] = key.finalize().into();
        let hex = |bytes: &[u8]| {
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        Ok(Self {
            path: directory.join(format!("{}.snapshot", hex(&key))),
            key,
            source_hash: hex(&source_digest),
            source_size,
            source_name,
            max_bytes,
            max_millis: limits.max_processing_millis,
            started,
        })
    }

    fn source_matches(&self, workbook: &Workbook) -> bool {
        workbook.source.sha256.as_str() == self.source_hash
            && workbook.source.size_bytes == self.source_size
            && workbook.source.file_name == self.source_name
    }

    pub(crate) fn load(&self) -> Option<Workbook> {
        self.read().ok()
    }

    fn read(&self) -> io::Result<Workbook> {
        let started = self.started;
        let metadata = fs::symlink_metadata(&self.path)?;
        if !metadata.is_file() || metadata.len() > self.max_bytes {
            return Err(invalid("invalid cache entry type or size"));
        }
        let mut file = File::open(&self.path)?;
        let mut header = [0; HEADER as usize];
        file.read_exact(&mut header)?;
        let size = u64::from_le_bytes(header[72..80].try_into().unwrap());
        if &header[..8] != MAGIC
            || header[8..40] != self.key
            || size.checked_add(HEADER) != Some(metadata.len())
        {
            return Err(invalid("invalid cache header"));
        }
        // Verify the body before JSON allocation. Limit both passes even if
        // another process appends bytes after the metadata check.
        if hash_reader(
            &mut Read::by_ref(&mut file).take(size),
            started,
            self.max_millis,
        )? != header[40..72]
        {
            return Err(invalid("cache checksum mismatch"));
        }
        file.seek(SeekFrom::Start(HEADER))?;
        let reader = CheckedReader {
            inner: file.take(size),
            hash: Sha256::new(),
            started,
            max_millis: self.max_millis,
        };
        let mut reader = BufReader::new(reader);
        let workbook: Workbook = serde_json::from_reader(&mut reader)?;
        if reader.into_inner().hash.finalize().as_slice() != &header[40..72]
            || !self.source_matches(&workbook)
        {
            return Err(invalid("cache content changed or source differs"));
        }
        Ok(workbook)
    }

    pub(crate) fn save(&self, workbook: &Workbook) -> io::Result<()> {
        if !self.source_matches(workbook) {
            return Err(invalid("source changed before extraction"));
        }
        let temporary = self.path.with_extension(format!(
            "{}-{}.tmp",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&temporary)?;
        let result = (|| {
            let mut output = BufWriter::new(file);
            output.write_all(&[0; HEADER as usize])?;
            let mut writer = CheckedWriter {
                inner: output,
                hash: Sha256::new(),
                bytes: 0,
                max_bytes: self.max_bytes.saturating_sub(HEADER),
                started: self.started,
                max_millis: self.max_millis,
            };
            serde_json::to_writer(&mut writer, workbook)?;
            writer.flush()?;
            let hash = writer.hash.finalize();
            let mut output = writer.inner;
            output.seek(SeekFrom::Start(0))?;
            output.write_all(MAGIC)?;
            output.write_all(&self.key)?;
            output.write_all(&hash)?;
            output.write_all(&writer.bytes.to_le_bytes())?;
            output.flush()?;
            output.get_ref().sync_all()?;
            drop(output);
            fs::rename(&temporary, &self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    pub(crate) fn remaining_limits(&self, limits: &Limits) -> Limits {
        let mut remaining = limits.clone();
        remaining.max_processing_millis = limits
            .max_processing_millis
            .saturating_sub(self.started.elapsed().as_millis().min(u64::MAX as u128) as u64);
        remaining
    }
}

#[cfg(unix)]
fn require_private_cache_support() -> io::Result<()> {
    Ok(())
}

#[cfg(not(unix))]
fn require_private_cache_support() -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "private session caching is supported only on Unix",
    ))
}

struct CheckedReader<R> {
    inner: R,
    hash: Sha256,
    started: Instant,
    max_millis: u64,
}

impl<R: Read> Read for CheckedReader<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        time_check(self.started, self.max_millis)?;
        let count = self.inner.read(bytes)?;
        self.hash.update(&bytes[..count]);
        Ok(count)
    }
}

struct CheckedWriter<W> {
    inner: W,
    hash: Sha256,
    bytes: u64,
    max_bytes: u64,
    started: Instant,
    max_millis: u64,
}

impl<W: Write> Write for CheckedWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        time_check(self.started, self.max_millis)?;
        if bytes.len() as u64 > self.max_bytes.saturating_sub(self.bytes) {
            return Err(invalid("cache write limit exceeded"));
        }
        let count = self.inner.write(bytes)?;
        self.hash.update(&bytes[..count]);
        self.bytes += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(unix))]
    #[test]
    fn platforms_without_private_cache_access_controls_reject_caching() {
        assert_eq!(
            require_private_cache_support().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }

    #[test]
    fn expired_hash_budget_stops_before_reading_any_bytes() {
        struct MustNotRead;
        impl Read for MustNotRead {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                panic!("expired budget must prevent the read");
            }
        }
        assert!(hash_reader(&mut MustNotRead, Instant::now(), 0).is_err());
    }
}
