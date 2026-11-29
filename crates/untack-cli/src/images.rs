//! List the pictures of a workbook and optionally save their bytes.

use crate::{
    input::read_limited_file,
    output::{StagedDocument, stage_document},
};
use serde::Serialize;
use std::path::{Path, PathBuf};
use untack_core::{
    images::{self, ImageReader},
    limits::Limits,
    model::{ExtractionStatus, FileHash, Sheet, SheetImage, Workbook},
    query,
};

type Error = (String, String);

#[derive(Serialize)]
struct Item<'a> {
    sheet_id: &'a str,
    sheet_name: &'a str,
    #[serde(flatten)]
    image: &'a SheetImage,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
struct Envelope<'a> {
    schema_version: &'static str,
    operation: &'static str,
    file_hash: &'a FileHash,
    extraction_status: ExtractionStatus,
    include_hidden: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_dir: Option<&'a Path>,
    images: Vec<Item<'a>>,
}

impl Envelope<'_> {
    fn encode(&self, max_output_bytes: u64) -> Result<Vec<u8>, Error> {
        query::bounded_json(self, max_output_bytes).map_err(|error| (error.code, error.message))
    }
}

/// Where to save the selected pictures.
pub(crate) struct Save<'a> {
    /// The workbook file. It is read again, and must not have changed.
    pub file: &'a Path,
    pub password: Option<&'a str>,
    pub directory: &'a Path,
    pub limits: &'a Limits,
}

impl Save<'_> {
    /// The workbook bytes that extraction read, decrypted when a password is given.
    /// Fails when the file no longer has the hash that extraction recorded.
    fn workbook_bytes(&self, workbook: &Workbook) -> Result<Vec<u8>, Error> {
        let bytes = read_limited_file(self.file, self.limits.max_input_bytes)
            .map_err(|error| ("input_io".into(), error.to_string()))?
            .ok_or_else(|| {
                (
                    "input_limit".into(),
                    format!(
                        "the file exceeds the {} byte input limit",
                        self.limits.max_input_bytes
                    ),
                )
            })?;
        if images::sha256_hex(&bytes) != workbook.source.sha256.as_str() {
            return Err((
                "changed_input".into(),
                "the file changed after the pictures were listed".into(),
            ));
        }
        match self.password {
            Some(password) => untack_core::encryption::decrypt_bytes(&bytes, password, self.limits)
                .map_err(|error| ("extraction_failed".into(), error.to_string())),
            None => Ok(bytes),
        }
    }

    fn stage_pictures(
        &self,
        workbook: &Workbook,
        items: &mut [Item<'_>],
    ) -> Result<Vec<(usize, StagedDocument)>, Error> {
        let bytes = self.workbook_bytes(workbook)?;
        std::fs::create_dir_all(self.directory).map_err(|error| {
            (
                "output_io".into(),
                format!("could not create {:?}: {error}", self.directory),
            )
        })?;
        let mut reader = ImageReader::new(&bytes, self.limits);
        let mut staged = Vec::new();
        let mut written = 0u64;
        let limit = self.limits.max_expanded_bytes;
        for (index, item) in items.iter_mut().enumerate() {
            let path = self.directory.join(format!(
                "{}.{}",
                item.image.id,
                item.image.format.extension()
            ));
            let size = item.image.size_bytes.unwrap_or(0);
            let too_large =
                || format!("saved pictures would exceed the {limit} byte expanded limit");
            let result = if size > limit - written {
                Err(too_large())
            } else {
                reader
                    .read(item.image)
                    .map_err(|error| error.to_string())
                    .and_then(|picture| {
                        let size = picture.len() as u64;
                        if size > limit - written {
                            return Err(too_large());
                        }
                        let document = stage_document(self.file, &path, &picture)
                            .map_err(|(_, message)| message)?;
                        written += size;
                        Ok(document)
                    })
            };
            match result {
                Ok(document) => {
                    item.saved_path = Some(path);
                    staged.push((index, document));
                }
                Err(message) => item.error = Some(message),
            }
        }
        Ok(staged)
    }
}

/// Run `untack images` for the selected pictures. The flag is true when a
/// selected picture could not be saved.
pub(crate) fn run(
    workbook: &Workbook,
    selected: Vec<(&Sheet, &SheetImage)>,
    include_hidden: bool,
    save: Option<Save<'_>>,
    max_output_bytes: u64,
) -> Result<(Vec<u8>, bool), Error> {
    let items = selected
        .into_iter()
        .map(|(sheet, image)| Item {
            sheet_id: &sheet.id,
            sheet_name: &sheet.name,
            image,
            saved_path: None,
            error: None,
        })
        .collect();
    let mut envelope = Envelope {
        schema_version: "untack.images.v1",
        operation: "images",
        file_hash: &workbook.source.sha256,
        extraction_status: workbook.extraction_status,
        include_hidden,
        output_dir: save.as_ref().map(|save| save.directory),
        images: items,
    };
    let mut bytes = envelope.encode(max_output_bytes)?;
    let Some(save) = save.filter(|_| !envelope.images.is_empty()) else {
        return Ok((bytes, false));
    };
    let staged = save.stage_pictures(workbook, &mut envelope.images)?;
    bytes = envelope.encode(max_output_bytes)?;
    let mut publish_failed = false;
    for (index, document) in staged {
        let item = &mut envelope.images[index];
        let path = item
            .saved_path
            .as_deref()
            .expect("staged picture has a path");
        if document.persist(save.file, path).is_err() {
            item.saved_path = None;
            // This field encodes to fewer bytes than any generated saved_path.
            item.error = Some("save failed".into());
            publish_failed = true;
        }
    }
    if publish_failed {
        bytes = envelope.encode(max_output_bytes)?;
    }
    let failed = envelope.images.iter().any(|item| item.error.is_some());
    Ok((bytes, failed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_requires_the_file_extraction_read() {
        let path = std::env::temp_dir().join(format!("untack-images-unit-{}", std::process::id()));
        let original = include_bytes!("../../../fixtures/synthetic/agent-report.cell");
        std::fs::write(&path, original).unwrap();
        let limits = Limits::default();
        let workbook = untack_core::extract::extract_path(&path, &limits).unwrap();
        let save = Save {
            file: &path,
            password: None,
            directory: &path,
            limits: &limits,
        };
        assert_eq!(save.workbook_bytes(&workbook).unwrap(), original);
        std::fs::write(&path, [original.as_slice(), b"x"].concat()).unwrap();
        let error = save.workbook_bytes(&workbook).unwrap_err();
        let too_large = Save {
            limits: &Limits {
                max_input_bytes: 8,
                ..Limits::default()
            },
            ..save
        };
        let oversized = too_large.workbook_bytes(&workbook).unwrap_err();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(error.0, "changed_input");
        assert_eq!(oversized.0, "input_limit");
    }
}
