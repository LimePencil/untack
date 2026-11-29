//! Password-to-open decryption before the ordinary, bounded spreadsheet readers.
//!
//! [MS-OFFCRYPTO] defines the RC4/AES schemes implemented by the pinned pure-Rust
//! `msoffice-crypto` dependency. The small XOR adapter also reads BIFF5's four-byte
//! FILEPASS, which that dependency does not accept. It follows [MS-OFFCRYPTO]
//! 2.3.7.1–3 and [MS-XLS] 2.2.10. Only an explicitly supplied password is tried.
//!
//! CFB allocations, all declared stream sizes, record counts and KDF iteration
//! counts are checked before cryptography. Streaming reads/writes check elapsed
//! time and output size. The dependency's KDF is atomic: time is checked before
//! and after it; `Limits::max_encryption_iterations` bounds its uninterrupted work.
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-offcrypto/>

use crate::{
    legacy::cfb,
    limits::{LimitError, Limits},
    package::{PackageError, PackageFormat},
};
use std::{
    io::{Cursor, Read, Seek, SeekFrom, Write},
    time::Instant,
};

const FILEPASS: u16 = 0x002f;
const NEVER_ENCRYPTED: [u16; 10] = [
    0x0009, 0x0209, 0x0409, 0x0809, FILEPASS, 0x0194, 0x0195, 0x00e1, 0x0196, 0x0138,
];

fn unsupported(reason: impl Into<String>) -> PackageError {
    PackageError::UnsupportedFormat {
        format: PackageFormat::Encrypted,
        reason: reason.into(),
    }
}

fn malformed(reason: impl Into<String>) -> PackageError {
    PackageError::MalformedPackage(format!("workbook encryption: {}", reason.into()))
}

fn word(bytes: &[u8], at: usize) -> Result<u16, PackageError> {
    let b = bytes
        .get(at..at.saturating_add(2))
        .ok_or_else(|| malformed("truncated field"))?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn crypto_error(error: msoffice_crypto::Error) -> PackageError {
    use msoffice_crypto::Error as E;
    match error {
        E::WrongPassword => unsupported("supplied password does not match workbook encryption"),
        E::NotEncrypted => unsupported("input does not declare workbook encryption"),
        E::UnsupportedAlgorithm { .. }
        | E::UnsupportedEncryptionVersion(..)
        | E::UnsupportedEncryptedContent(..) => unsupported(error.to_string()),
        _ => malformed(error.to_string()),
    }
}

/// Decrypt an explicitly password-protected spreadsheet in memory.
///
/// Returns OOXML ZIP bytes or a CFB with its Workbook/Book stream decrypted.
/// XOR auxiliary streams are preserved; the spreadsheet reader reports them as
/// unsupported package parts. The caller must retain the original input's hash
/// and size for evidence; [`crate::password`] provides that extraction wrapper.
/// Plain inputs and incorrect passwords are errors; no default is tried.
pub fn decrypt_bytes(
    bytes: &[u8],
    password: &str,
    limits: &Limits,
) -> Result<Vec<u8>, PackageError> {
    let started = Instant::now();
    limits.validate()?;
    Limits::check("input bytes", bytes.len() as u64, limits.max_input_bytes)?;
    Limits::check(
        "password bytes",
        password.len() as u64,
        limits.max_string_bytes,
    )?;
    limits.check_processing_time(started)?;
    if !bytes.starts_with(cfb::MAGIC) {
        return Err(unsupported("input does not declare workbook encryption"));
    }
    // The native CFB reader validates every live stream, including streams it
    // does not copy. Its encrypted-wrapper classification occurs after checks.
    let container = match cfb::extract_workbook_stream(bytes, limits) {
        Ok(container) => Some(container),
        Err(PackageError::UnsupportedFormat {
            format: PackageFormat::Encrypted,
            ..
        }) => None,
        Err(error) => return Err(error),
    };
    limits.check_processing_time(started)?;
    let output = if let Some(container) = container {
        container.reject_native_encryption()?;
        let filepass = scan_biff(&container.bytes, started, limits)?
            .ok_or_else(|| unsupported("input does not declare workbook encryption"))?;
        let data = &container.bytes[filepass.0 + 4..filepass.1];
        let version = word(&container.bytes, 4)?;
        let xor = if version < 0x0600 {
            data.len() == 4
        } else {
            data.len() == 6 && word(data, 0)? == 0
        };
        if xor {
            let offset = usize::from(data.len() == 6) * 2;
            let array = xor_array(password, word(data, offset)?, word(data, offset + 2)?)?;
            let mut plain = container.bytes;
            transform_xor(&mut plain, &array, filepass, started, limits)?;
            let mut compound = ::cfb::CompoundFile::open(Cursor::new(bytes.to_vec()))
                .map_err(|error| malformed(error.to_string()))?;
            compound
                .open_stream(format!("/{}", container.name))
                .and_then(|mut stream| stream.write_all(&plain))
                .map_err(|error| malformed(error.to_string()))?;
            compound.into_inner().into_inner()
        } else {
            // Older Excel writers can put the empty WRITEPROTECT record before
            // FILEPASS (Apache POI bug 51832). The dependency mistakes even its
            // empty body for encrypted content preceding FILEPASS. Substitute an
            // exempt header ID only while it decrypts, then restore the original
            // header. RC4 counts every byte; lengths and cipher offsets stay exact.
            let has_prefix_write_protect = prefix_write_protect(&container.bytes, filepass.0)?;
            if has_prefix_write_protect {
                let adapted = rewrite_prefix_headers(
                    bytes.to_vec(),
                    &container.name,
                    &container.bytes,
                    filepass.0,
                    false,
                    started,
                    limits,
                )?;
                let plain = msoffice_crypto::decrypt_binary_office(&adapted, password)
                    .map_err(crypto_error)?;
                rewrite_prefix_headers(
                    plain,
                    &container.name,
                    &container.bytes,
                    filepass.0,
                    true,
                    started,
                    limits,
                )?
            } else {
                msoffice_crypto::decrypt_binary_office(bytes, password).map_err(crypto_error)?
            }
        }
    } else {
        decrypt_ooxml(bytes, password, started, limits)?
    };
    limits.check_processing_time(started)?;
    Limits::check(
        "decrypted input bytes",
        output.len() as u64,
        limits.max_input_bytes,
    )?;
    Limits::check(
        "decrypted expanded bytes",
        output.len() as u64,
        limits.max_expanded_bytes,
    )?;
    Ok(output)
}

/// Validate every physical record without retaining a per-record allocation.
fn scan_biff(
    stream: &[u8],
    started: Instant,
    limits: &Limits,
) -> Result<Option<(usize, usize)>, PackageError> {
    let mut offset = 0usize;
    let mut count = 0u64;
    let mut filepass = None;
    let mut prior_encrypted_record = false;
    while offset < stream.len() {
        count += 1;
        Limits::check("legacy records", count, limits.max_binary_records)?;
        limits.check_processing_time(started)?;
        let id = word(stream, offset)?;
        let size = word(stream, offset + 2)? as usize;
        let end = offset + 4 + size;
        if end > stream.len() {
            return Err(malformed("record extends past Workbook stream"));
        }
        if id == FILEPASS {
            if filepass.is_some() || prior_encrypted_record {
                return Err(malformed("duplicate or out-of-order FILEPASS record"));
            }
            filepass = Some((offset, end));
        } else if filepass.is_none() && id == 0x0086 {
            if size != 0 {
                return Err(malformed(
                    "WRITEPROTECT before FILEPASS has a nonempty body",
                ));
            }
        } else if filepass.is_none() && !NEVER_ENCRYPTED.contains(&id) {
            prior_encrypted_record = true;
        }
        offset = end;
    }
    Ok(filepass)
}

fn prefix_write_protect(stream: &[u8], end: usize) -> Result<bool, PackageError> {
    let mut offset = 0usize;
    while offset < end {
        if word(stream, offset)? == 0x0086 {
            return Ok(true);
        }
        offset += 4 + word(stream, offset + 2)? as usize;
    }
    Ok(false)
}

fn rewrite_prefix_headers(
    bytes: Vec<u8>,
    name: &str,
    original: &[u8],
    end: usize,
    restore: bool,
    started: Instant,
    limits: &Limits,
) -> Result<Vec<u8>, PackageError> {
    let mut compound = ::cfb::CompoundFile::open(Cursor::new(bytes))
        .map_err(|error| malformed(error.to_string()))?;
    let mut stream = compound
        .open_stream(format!("/{name}"))
        .map_err(|error| malformed(error.to_string()))?;
    let mut offset = 0usize;
    while offset < end {
        limits.check_processing_time(started)?;
        let id = word(original, offset)?;
        let size = word(original, offset + 2)? as usize;
        if id == 0x0086 {
            if size != 0 {
                return Err(malformed("nonempty WRITEPROTECT prefix"));
            }
            stream
                .seek(SeekFrom::Start(offset as u64))
                .and_then(|_| {
                    stream.write_all(&if restore { 0x0086u16 } else { 0x0194u16 }.to_le_bytes())
                })
                .map_err(|error| malformed(error.to_string()))?;
        }
        offset += 4 + size;
    }
    drop(stream);
    Ok(compound.into_inner().into_inner())
}

struct DeadlineReader<'a> {
    cursor: Cursor<&'a [u8]>,
    limits: &'a Limits,
    started: Instant,
    failure: Option<LimitError>,
}
impl DeadlineReader<'_> {
    fn check(&mut self) -> std::io::Result<()> {
        if let Err(error) = self.limits.check_processing_time(self.started) {
            self.failure = Some(error.clone());
            return Err(std::io::Error::other(error));
        }
        Ok(())
    }
}
impl Read for DeadlineReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.check()?;
        self.cursor.read(bytes)
    }
}
impl Seek for DeadlineReader<'_> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.check()?;
        self.cursor.seek(to)
    }
}

struct BoundedOutput<'a> {
    bytes: Vec<u8>,
    limits: &'a Limits,
    started: Instant,
    failure: Option<LimitError>,
}
impl Write for BoundedOutput<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let result = self
            .limits
            .check_processing_time(self.started)
            .and_then(|()| {
                Limits::check(
                    "decrypted input bytes",
                    (self.bytes.len() as u64).saturating_add(bytes.len() as u64),
                    self.limits
                        .max_input_bytes
                        .min(self.limits.max_expanded_bytes),
                )
            });
        if let Err(error) = result {
            self.failure = Some(error.clone());
            return Err(std::io::Error::other(error));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn decrypt_ooxml(
    bytes: &[u8],
    password: &str,
    started: Instant,
    limits: &Limits,
) -> Result<Vec<u8>, PackageError> {
    let mut compound = ::cfb::CompoundFile::open(Cursor::new(bytes))
        .map_err(|error| malformed(error.to_string()))?;
    let mut package = compound
        .open_stream("/EncryptedPackage")
        .map_err(|error| malformed(error.to_string()))?;
    let mut prefix = [0u8; 8];
    package
        .read_exact(&mut prefix)
        .map_err(|_| malformed("EncryptedPackage has no plaintext size"))?;
    let declared = u64::from_le_bytes(prefix);
    Limits::check("decrypted input bytes", declared, limits.max_input_bytes)?;
    Limits::check(
        "decrypted expanded bytes",
        declared,
        limits.max_expanded_bytes,
    )?;
    if declared > package.len().saturating_sub(8) {
        return Err(malformed(
            "declared plaintext exceeds encrypted payload size",
        ));
    }
    drop(package);
    let mut info = compound
        .open_stream("/EncryptionInfo")
        .map_err(|error| malformed(error.to_string()))?;
    // Match the dependency's 1 MiB header cap before allocating or parsing it.
    Limits::check("encryption header bytes", info.len(), 1024 * 1024)?;
    let mut header = Vec::new();
    info.read_to_end(&mut header)
        .map_err(|error| malformed(error.to_string()))?;
    preflight_kdf(&header, started, limits)?;
    drop(info);
    drop(compound);
    limits.check_processing_time(started)?;
    let mut reader = DeadlineReader {
        cursor: Cursor::new(bytes),
        limits,
        started,
        failure: None,
    };
    let mut output = BoundedOutput {
        bytes: Vec::new(),
        limits,
        started,
        failure: None,
    };
    let result = msoffice_crypto::decrypt_ooxml_to(
        &mut reader,
        &mut output,
        password,
        msoffice_crypto::IntegrityPolicy::RequireWhereDefined,
    );
    if let Some(error) = reader.failure.or(output.failure) {
        return Err(error.into());
    }
    result.map_err(crypto_error)?;
    limits.check_processing_time(started)?;
    if output.bytes.len() as u64 != declared {
        return Err(malformed(
            "decrypted length differs from declared plaintext size",
        ));
    }
    Ok(output.bytes)
}

fn preflight_kdf(header: &[u8], started: Instant, limits: &Limits) -> Result<(), PackageError> {
    let version = (word(header, 0)?, word(header, 2)?);
    if matches!(version, (2..=4, 2)) {
        Limits::check(
            "encryption iterations",
            50_000,
            limits.max_encryption_iterations,
        )?;
    } else if version == (4, 4) {
        let xml = header
            .get(8..)
            .ok_or_else(|| malformed("truncated Agile header"))?;
        Limits::check(
            "XML part bytes",
            xml.len() as u64,
            limits.max_xml_part_bytes,
        )?;
        let mut reader = quick_xml::Reader::from_reader(xml);
        let mut nodes = 0u64;
        let mut depth = 0u64;
        // Bound every declared spinCount, including certificate encryptors and
        // ignored branches. A permissive classifier and an operational parser can
        // otherwise disagree about which encryptedKey supplies the password KDF.
        loop {
            use quick_xml::events::Event;
            limits.check_processing_time(started)?;
            let event = reader
                .read_event()
                .map_err(|error| malformed(error.to_string()))?;
            match event {
                Event::Start(ref element) | Event::Empty(ref element) => {
                    nodes += 1;
                    Limits::check("XML nodes", nodes, limits.max_xml_nodes)?;
                    Limits::check("XML depth", depth + 1, limits.max_xml_depth)?;
                    Limits::check(
                        "XML name bytes",
                        element.name().as_ref().len() as u64,
                        limits.max_xml_name_bytes,
                    )?;
                    for attribute in element.attributes() {
                        let attribute = attribute.map_err(|error| malformed(error.to_string()))?;
                        Limits::check(
                            "XML name bytes",
                            attribute.key.as_ref().len() as u64,
                            limits.max_xml_name_bytes,
                        )?;
                        if attribute.key.local_name().as_ref() == "spinCount" {
                            let value = attribute
                                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .map_err(|error| malformed(error.to_string()))?;
                            let iterations = value
                                .parse::<u64>()
                                .map_err(|_| malformed("invalid Agile spinCount"))?;
                            Limits::check(
                                "encryption iterations",
                                iterations,
                                limits.max_encryption_iterations,
                            )?;
                        }
                    }
                    if matches!(event, Event::Start(_)) {
                        depth += 1;
                    }
                }
                Event::End(_) => depth = depth.saturating_sub(1),
                Event::DocType(_) => return Err(malformed("DTD in encryption header")),
                Event::Eof => break,
                _ => {}
            }
        }
    }
    Ok(())
}

// The following constants and transformation are the algorithm published in
// [MS-OFFCRYPTO] 2.3.7.2, not a password list or an implicit default password.
const XOR_PAD: [u8; 15] = [
    0xbb, 0xff, 0xff, 0xba, 0xff, 0xff, 0xb9, 0x80, 0x00, 0xbe, 0x0f, 0x00, 0xbf, 0x0f, 0x00,
];
const XOR_INITIAL: [u16; 15] = [
    0xe1f0, 0x1d0f, 0xcc9c, 0x84c0, 0x110c, 0x0e10, 0xf1ce, 0x313e, 0x1872, 0xe139, 0xd40f, 0x84f9,
    0x280c, 0xa96a, 0x4ec3,
];
const XOR_MATRIX: [u16; 105] = [
    0xaefc, 0x4dd9, 0x9bb2, 0x2745, 0x4e8a, 0x9d14, 0x2a09, 0x7b61, 0xf6c2, 0xfda5, 0xeb6b, 0xc6f7,
    0x9dcf, 0x2bbf, 0x4563, 0x8ac6, 0x05ad, 0x0b5a, 0x16b4, 0x2d68, 0x5ad0, 0x0375, 0x06ea, 0x0dd4,
    0x1ba8, 0x3750, 0x6ea0, 0xdd40, 0xd849, 0xa0b3, 0x5147, 0xa28e, 0x553d, 0xaa7a, 0x44d5, 0x6f45,
    0xde8a, 0xad35, 0x4a4b, 0x9496, 0x390d, 0x721a, 0xeb23, 0xc667, 0x9cef, 0x29ff, 0x53fe, 0xa7fc,
    0x5fd9, 0x47d3, 0x8fa6, 0x0f6d, 0x1eda, 0x3db4, 0x7b68, 0xf6d0, 0xb861, 0x60e3, 0xc1c6, 0x93ad,
    0x377b, 0x6ef6, 0xddec, 0x45a0, 0x8b40, 0x06a1, 0x0d42, 0x1a84, 0x3508, 0x6a10, 0xaa51, 0x4483,
    0x8906, 0x022d, 0x045a, 0x08b4, 0x1168, 0x76b4, 0xed68, 0xcaf1, 0x85c3, 0x1ba7, 0x374e, 0x6e9c,
    0x3730, 0x6e60, 0xdcc0, 0xa9a1, 0x4363, 0x86c6, 0x1dad, 0x3331, 0x6662, 0xccc4, 0x89a9, 0x0373,
    0x06e6, 0x0dcc, 0x1021, 0x2042, 0x4084, 0x8108, 0x1231, 0x2462, 0x48c4,
];

fn xor_array(
    password: &str,
    expected_key: u16,
    expected_verifier: u16,
) -> Result<[u8; 16], PackageError> {
    let password: Vec<u8> = password
        .chars()
        .map(|character| u8::try_from(u32::from(character)))
        .collect::<Result<_, _>>()
        .map_err(|_| unsupported("XOR password must use single-byte characters"))?;
    if !(1..=15).contains(&password.len()) {
        return Err(unsupported(
            "XOR password must contain 1 to 15 single-byte characters",
        ));
    }
    let mut verifier = 0u16;
    for byte in password.iter().rev().copied().chain([password.len() as u8]) {
        verifier = ((verifier << 1) & 0x7fff | (verifier >> 14) & 1) ^ u16::from(byte);
    }
    verifier ^= 0xce4b;
    let mut key = XOR_INITIAL[password.len() - 1];
    let mut index = 104usize;
    for mut byte in password.iter().rev().copied() {
        for _ in 0..7 {
            if byte & 0x40 != 0 {
                key ^= XOR_MATRIX[index];
            }
            byte = byte.wrapping_shl(1);
            index = index.saturating_sub(1);
        }
    }
    if key != expected_key || verifier != expected_verifier {
        return Err(unsupported(
            "supplied password does not match workbook encryption",
        ));
    }
    let mut array = [0u8; 16];
    let halves = key.to_le_bytes();
    for (index, byte) in password.iter().chain(XOR_PAD.iter()).take(16).enumerate() {
        array[index] = (*byte ^ halves[index % 2]).rotate_right(1);
    }
    Ok(array)
}

fn transform_xor(
    stream: &mut [u8],
    array: &[u8; 16],
    filepass: (usize, usize),
    started: Instant,
    limits: &Limits,
) -> Result<(), PackageError> {
    let mut at = 0usize;
    while at < stream.len() {
        limits.check_processing_time(started)?;
        let id = word(stream, at)?;
        let size = word(stream, at + 2)? as usize;
        let start = at + 4;
        let end = start + size;
        if at > filepass.0 && !NEVER_ENCRYPTED.contains(&id) {
            let skip = if id == 0x0085 { size.min(4) } else { 0 };
            for (index, byte) in stream[start + skip..end].iter_mut().enumerate() {
                *byte = (*byte ^ array[(end + skip + index) % 16]).rotate_right(5);
            }
        }
        at = end;
    }
    // Removing the record would invalidate every saved sheet stream offset.
    stream[filepass.0..filepass.0 + 2].fill(0);
    stream[filepass.0 + 4..filepass.1].fill(0);
    Ok(())
}
