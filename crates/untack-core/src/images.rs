//! Picture bytes and picture metadata for sheet images.
//!
//! Extraction records [`SheetImage`] metadata in the model. [`ImageReader`]
//! reads embedded picture bytes from the workbook. Legacy OfficeArt decoding
//! decompresses stored metafiles and adds file headers to PICT and DIB images.

use crate::{
    legacy::PictureStore,
    limits::Limits,
    model::{CoverageStatus, FeatureCoverage, ImageFormat, ImageSource, SheetImage, Workbook},
    package::{Package, PackageError},
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// The format and pixel size that the picture bytes declare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sniffed {
    pub format: ImageFormat,
    pub width_px: Option<u32>,
    pub height_px: Option<u32>,
}

/// Identify a picture from its leading bytes. Unknown data gives
/// [`ImageFormat::Unknown`].
pub fn sniff(bytes: &[u8]) -> Sniffed {
    let (format, size) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        (ImageFormat::Png, png_size(bytes))
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        (ImageFormat::Jpeg, jpeg_size(bytes))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        (ImageFormat::Gif, gif_size(bytes))
    } else if bytes.starts_with(b"BM") && bytes.len() >= 26 {
        (ImageFormat::Bmp, bmp_size(bytes))
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        (ImageFormat::Tiff, tiff_size(bytes))
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        (ImageFormat::Webp, None)
    } else if bytes.len() >= 44 && bytes[0..4] == [1, 0, 0, 0] && &bytes[40..44] == b" EMF" {
        (ImageFormat::Emf, None)
    } else if bytes.starts_with(&[0xd7, 0xcd, 0xc6, 0x9a])
        || (bytes.len() >= 4
            && (bytes[0..2] == [1, 0] || bytes[0..2] == [2, 0])
            && bytes[2..4] == [9, 0])
    {
        (ImageFormat::Wmf, None)
    } else if looks_like_svg(bytes) {
        (ImageFormat::Svg, None)
    } else {
        (ImageFormat::Unknown, None)
    };
    Sniffed {
        format,
        width_px: size.map(|(w, _)| w),
        height_px: size.map(|(_, h)| h),
    }
}

/// Lowercase hexadecimal SHA-256 of the picture bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// A shape is hidden when it or a group that holds it is hidden.
pub(crate) fn inherit_hidden(parent: Option<bool>, own: Option<bool>) -> Option<bool> {
    match (parent, own) {
        (None, None) => None,
        (parent, own) => Some(parent == Some(true) || own == Some(true)),
    }
}

/// What extraction records about one stored picture's bytes.
#[derive(Clone)]
pub(crate) struct StoredPicture {
    format: ImageFormat,
    size_bytes: u64,
    sha256: String,
    width_px: Option<u32>,
    height_px: Option<u32>,
}

impl StoredPicture {
    /// Set the format, content type, size, hash and pixel size of `image`.
    pub(crate) fn record(&self, image: &mut SheetImage) {
        image.format = self.format;
        image.content_type = self.format.content_type().map(str::to_owned);
        image.size_bytes = Some(self.size_bytes);
        image.sha256 = Some(self.sha256.clone());
        image.width_px = self.width_px;
        image.height_px = self.height_px;
    }
}

/// Describe stored picture bytes. The bytes decide the format; `declared`, the
/// format that the workbook declares for them, applies only when the bytes are
/// not recognized.
pub(crate) fn describe(bytes: &[u8], declared: ImageFormat) -> StoredPicture {
    let sniffed = sniff(bytes);
    StoredPicture {
        format: match sniffed.format {
            ImageFormat::Unknown => declared,
            known => known,
        },
        size_bytes: bytes.len() as u64,
        sha256: sha256_hex(bytes),
        width_px: sniffed.width_px,
        height_px: sniffed.height_px,
    }
}

/// The picture format that a package content type names.
pub(crate) fn declared_format(content_type: &str) -> ImageFormat {
    match media_type(content_type).to_ascii_lowercase().as_str() {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/bmp" => ImageFormat::Bmp,
        "image/tiff" => ImageFormat::Tiff,
        "image/webp" => ImageFormat::Webp,
        "image/svg+xml" => ImageFormat::Svg,
        "image/emf" | "image/x-emf" => ImageFormat::Emf,
        "image/wmf" | "image/x-wmf" => ImageFormat::Wmf,
        "image/x-pict" => ImageFormat::Pict,
        _ => ImageFormat::Unknown,
    }
}

fn media_type(content_type: &str) -> &str {
    content_type.split(';').next().unwrap_or_default().trim()
}

pub(crate) fn is_picture_part(package: &Package, path: &str) -> bool {
    package.contains(path)
        && package
            .content_type(path)
            .and_then(|content_type| media_type(content_type).split_once('/'))
            .is_some_and(|(kind, subtype)| {
                kind.eq_ignore_ascii_case("image") && !subtype.is_empty()
            })
}

/// Reads the bytes of extracted images from one workbook.
///
/// `workbook_bytes` are the bytes that extraction read. For an encrypted
/// workbook, give the decrypted bytes from [`crate::encryption::decrypt_bytes`].
/// Each result agrees with `image.sha256` when the workbook did not change.
/// The reader opens the package or the picture store on the first read and
/// keeps it for the later ones.
pub struct ImageReader<'a> {
    workbook_bytes: &'a [u8],
    limits: &'a Limits,
    package: Option<Package>,
    store: Option<PictureStore>,
}

impl<'a> ImageReader<'a> {
    pub fn new(workbook_bytes: &'a [u8], limits: &'a Limits) -> Self {
        Self {
            workbook_bytes,
            limits,
            package: None,
            store: None,
        }
    }

    pub fn read(&mut self, image: &SheetImage) -> Result<Vec<u8>, PackageError> {
        match &image.source {
            ImageSource::Part { path } => {
                let package = match &mut self.package {
                    Some(package) => package,
                    empty => empty.insert(Package::from_bytes(
                        self.workbook_bytes.to_vec(),
                        self.limits,
                    )?),
                };
                if !is_picture_part(package, path) {
                    if !package.contains(path) {
                        return Err(PackageError::MissingPart(path.clone()));
                    }
                    return Err(PackageError::MalformedPackage(format!(
                        "image {} refers to {path}, which has no image content type",
                        image.id
                    )));
                }
                package.read_part(path)
            }
            ImageSource::Store { index } => match &mut self.store {
                Some(store) => store,
                empty => empty.insert(PictureStore::open(self.workbook_bytes, self.limits)?),
            }
            .read(*index, self.limits),
            ImageSource::Linked { target } => Err(PackageError::MalformedPackage(format!(
                "image {} is linked to {target} and has no stored bytes",
                image.id
            ))),
            ImageSource::Missing => Err(PackageError::MalformedPackage(format!(
                "image {} has no stored bytes",
                image.id
            ))),
        }
    }
}

/// Give every picture its workbook-unique ID, in sheet then drawing order, and
/// record the `images` coverage over `parts`. `source` names the drawing kind
/// in the coverage detail. `charge` accounts for each string that this adds.
pub(crate) fn finish(
    workbook: &mut Workbook,
    source: &str,
    parts: BTreeSet<String>,
    mut charge: impl FnMut(&str) -> Result<(), PackageError>,
) -> Result<(), PackageError> {
    let mut count = 0usize;
    for image in workbook
        .sheets
        .iter_mut()
        .flat_map(|sheet| &mut sheet.images)
    {
        count += 1;
        image.id = format!("image{count}");
        charge(&image.id)?;
    }
    if count == 0 {
        return Ok(());
    }
    let mut coverage = FeatureCoverage::new("images", CoverageStatus::Extracted);
    coverage.parts = parts.into_iter().collect();
    coverage.sheet_ids = workbook
        .sheets
        .iter()
        .filter(|sheet| !sheet.images.is_empty())
        .map(|sheet| sheet.id.clone())
        .collect();
    let detail = format!(
        "Pictures in {source} drawings: name, alternative text, anchor cells and picture bytes. Geometry, crop and formatting are not read"
    );
    charge(&detail)?;
    coverage.detail = Some(detail);
    workbook.coverage.push(coverage);
    Ok(())
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let text = String::from_utf8_lossy(head).to_ascii_lowercase();
    let text = text.trim_start_matches('\u{feff}').trim_start();
    text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg"))
}

fn bytes_at<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..)?.first_chunk().copied()
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    (bytes.get(12..16) == Some(b"IHDR")).then_some(())?;
    Some((
        u32::from_be_bytes(bytes_at(bytes, 16)?),
        u32::from_be_bytes(bytes_at(bytes, 20)?),
    ))
}

fn gif_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let word = |at| bytes_at(bytes, at).map(u16::from_le_bytes).map(u32::from);
    Some((word(6)?, word(8)?))
}

fn bmp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if u32::from_le_bytes(bytes_at(bytes, 14)?) == 12 {
        let word = |at| bytes_at(bytes, at).map(u16::from_le_bytes).map(u32::from);
        return Some((word(18)?, word(20)?));
    }
    let width = i32::from_le_bytes(bytes_at(bytes, 18)?);
    let height = i32::from_le_bytes(bytes_at(bytes, 22)?);
    Some((width.unsigned_abs(), height.unsigned_abs()))
}

fn tiff_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let little_endian = bytes.starts_with(b"II");
    let read_short = |bytes, at| {
        let value = bytes_at(bytes, at)?;
        Some(if little_endian {
            u16::from_le_bytes(value)
        } else {
            u16::from_be_bytes(value)
        })
    };
    let read_long = |bytes, at| {
        let value = bytes_at(bytes, at)?;
        Some(if little_endian {
            u32::from_le_bytes(value)
        } else {
            u32::from_be_bytes(value)
        })
    };
    let offset = usize::try_from(read_long(bytes, 4)?).ok()?;
    if offset < 8 || offset % 2 != 0 {
        return None;
    }
    let directory = bytes.get(offset..)?;
    let entries_len = usize::from(read_short(directory, 0)?) * 12;
    let entries_end = 2 + entries_len;
    // The first directory ends with a pointer to the next image. Dimensions
    // here describe only the first image, so the pointer is left unread.
    let entries = &directory.get(..entries_end + 4)?[2..entries_end];
    let mut dimensions = [None, None];
    for entry in entries.as_chunks::<12>().0 {
        let index = match read_short(entry, 0)? {
            256 => 0, // ImageWidth
            257 => 1, // ImageLength
            _ => continue,
        };
        if dimensions[index].is_some() || read_long(entry, 4)? != 1 {
            return None;
        }
        let value = match read_short(entry, 2)? {
            3 => u32::from(read_short(entry, 8)?),
            4 => read_long(entry, 8)?,
            _ => return None,
        };
        if value == 0 {
            return None;
        }
        dimensions[index] = Some(value);
    }
    Some((dimensions[0]?, dimensions[1]?))
}

fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    while at + 4 <= bytes.len() {
        if bytes[at] != 0xff {
            return None;
        }
        let marker = bytes[at + 1];
        if marker == 0xff {
            at += 1;
            continue;
        }
        if matches!(marker, 0x01 | 0xd0..=0xd7) {
            at += 2;
            continue;
        }
        let length = usize::from(u16::from_be_bytes(bytes_at(bytes, at + 2)?));
        if length < 2 {
            return None;
        }
        let start_of_frame = matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc);
        if start_of_frame {
            let height = u16::from_be_bytes(bytes_at(bytes, at + 5)?);
            let width = u16::from_be_bytes(bytes_at(bytes, at + 7)?);
            return Some((u32::from(width), u32::from(height)));
        }
        if marker == 0xda {
            return None;
        }
        at += 2 + length;
    }
    None
}
