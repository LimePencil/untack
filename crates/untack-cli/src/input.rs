use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};
use untack_core::{limits::Limits, model::FileHash};

pub(crate) fn read_limited_file(path: &Path, max_bytes: u64) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= max_bytes).then_some(bytes))
}

pub(crate) fn load_limits(path: Option<&PathBuf>) -> Result<Limits, (String, String)> {
    let limits = if let Some(path) = path {
        // Limit the configuration read itself; a limits file does not need workbook-sized allocation.
        let bytes = read_limited_file(path, 64 * 1024)
            .map_err(|error| ("limits_io".into(), error.to_string()))?
            .ok_or_else(|| {
                (
                    "invalid_limits".into(),
                    "limits JSON file exceeds 64 KiB".into(),
                )
            })?;
        serde_json::from_slice(&bytes)
            .map_err(|error| ("invalid_limits".into(), error.to_string()))?
    } else {
        Limits::default()
    };
    limits
        .validate()
        .map_err(|error| ("invalid_limits".into(), error.to_string()))?;
    Ok(limits)
}

pub(crate) fn check_output_limit(
    max_output_bytes: u64,
    limits: &Limits,
) -> Result<(), (String, String)> {
    if max_output_bytes == 0 || max_output_bytes > limits.max_output_bytes {
        return Err((
            "invalid_limit".into(),
            format!(
                "max_output_bytes must be between 1 and {}",
                limits.max_output_bytes
            ),
        ));
    }
    Ok(())
}

pub(crate) fn check_expected_file_hash(
    actual: &FileHash,
    expected: Option<&FileHash>,
) -> Result<(), (String, String)> {
    if expected.is_some_and(|hash| hash != actual) {
        return Err((
            "changed_input".into(),
            "input SHA256 differs from expected_file_hash; restart against the new input".into(),
        ));
    }
    Ok(())
}

pub(crate) fn read_password(path: &Path) -> Result<String, (String, String)> {
    let bytes = read_limited_file(path, 4096)
        .map_err(|error| ("password_io".into(), error.to_string()))?
        .ok_or_else(|| {
            (
                "invalid_password".into(),
                "password file exceeds 4096 bytes".into(),
            )
        })?;
    let mut password = String::from_utf8(bytes).map_err(|_| {
        (
            "invalid_password".into(),
            "password file must contain UTF-8 text".into(),
        )
    })?;
    if password.ends_with('\n') {
        password.pop();
        if password.ends_with('\r') {
            password.pop();
        }
    }
    Ok(password)
}
