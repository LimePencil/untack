//! Bounded producer projection from a root OLE SummaryInformation property set.
//! MS-OLEPS §§2.5, 2.7, 2.20–2.21 and PIDSI_APPNAME (18).
//! Native files store the producer version in property 254, separate from format version 255.
//! Malformed/ambiguous metadata remains uninterpreted; resource errors propagate.

use super::{Budget, older::CodePage};
use crate::{limits::Limits, model::ProducerInfo, package::PackageError};
use std::collections::{BTreeMap, BTreeSet};

const SUMMARY_FMTID: &[u8] = &[
    0xe0, 0x85, 0x9f, 0xf2, 0xf9, 0x4f, 0x68, 0x10, 0xab, 0x91, 0x08, 0x00, 0x2b, 0x27, 0xb3, 0xd9,
];

fn word(bytes: &[u8], offset: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?) as usize)
}

fn section(bytes: &[u8]) -> Option<(&[u8], usize, usize)> {
    if bytes.get(..2)? != [0xfe, 0xff]
        || !matches!(bytes.get(2..4)?, [0, 0] | [1, 0])
        || word(bytes, 24)? != 1
        || bytes.get(28..44)? != SUMMARY_FMTID
    {
        return None;
    }
    let offset = word(bytes, 44)?;
    if offset < 48 || offset % 4 != 0 {
        return None;
    }
    let size = word(bytes, offset)?;
    let section = bytes.get(offset..offset.checked_add(size)?)?;
    let count = word(section, 4)?;
    let table_end = 8usize.checked_add(count.checked_mul(8)?)?;
    section.get(..table_end)?;
    Some((section, count, table_end))
}

fn properties<'a>(
    bytes: &'a [u8],
    budget: &Budget<'_>,
) -> Result<Option<BTreeMap<usize, &'a [u8]>>, PackageError> {
    let Some((section, count, table_end)) = section(bytes) else {
        return Ok(None);
    };
    Limits::check(
        "summary property entries",
        count as u64,
        budget.limits.max_metadata_items,
    )?;
    let mut offsets = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for entry in section[8..table_end].as_chunks::<8>().0 {
        budget.time()?;
        let id = word(entry, 0).unwrap();
        let offset = word(entry, 4).unwrap();
        if offset < table_end
            || offset >= section.len()
            || !offset.is_multiple_of(4)
            || !ids.insert(id)
            || offsets.insert(offset, id).is_some()
        {
            return Ok(None);
        }
    }
    // Bound each property by its next physical neighbor, not the whole stream.
    let mut result = BTreeMap::new();
    let mut end = section.len();
    for (offset, id) in offsets.into_iter().rev() {
        budget.time()?;
        result.insert(id, &section[offset..end]);
        end = offset;
    }
    Ok(Some(result))
}

fn text(
    property: Option<&&[u8]>,
    codepage: Option<u16>,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    let Some(bytes) = property else {
        return Ok(None);
    };
    let (Some(kind), Some(count)) = (word(bytes, 0), word(bytes, 4)) else {
        return Ok(None);
    };
    let (encoding, size) = match kind {
        31 => (Some(1200), count.checked_mul(2)),
        30 => (codepage, Some(count)),
        _ => return Ok(None),
    };
    let Some(encoded) = size
        .and_then(|size| 8usize.checked_add(size))
        .and_then(|end| bytes.get(8..end))
    else {
        return Ok(None);
    };
    if encoded.is_empty() {
        return Ok(Some(String::new()));
    }
    let Some(encoding) = encoding else {
        return Ok(None);
    };
    // BIFF's missing-codepage default and its Mac/Windows aliases do not
    // establish an OLE property-set encoding.
    if matches!(encoding, 0 | 32768 | 32769) {
        return Ok(None);
    }
    let width = if matches!(encoding, 1200 | 1201) {
        2
    } else {
        1
    };
    if encoded.len() % width != 0 || !encoded.ends_with(&[0, 0][..width]) {
        return Ok(None);
    }
    let mut end = encoded.len();
    while end >= width && encoded[end - width..end].iter().all(|b| *b == 0) {
        end -= width;
    }
    match CodePage(encoding).decode(&encoded[..end], budget) {
        Ok(value) => Ok(Some(value)),
        Err(error @ PackageError::Limit(_)) => Err(error),
        Err(_) => Ok(None),
    }
}

pub(super) fn metadata(
    bytes: &[u8],
    path: &str,
    native: bool,
    budget: &mut Budget<'_>,
) -> Result<Option<ProducerInfo>, PackageError> {
    let Some(properties) = properties(bytes, budget)? else {
        return Ok(None);
    };
    let codepage = properties.get(&1).and_then(|bytes| {
        (word(bytes, 0) == Some(2)).then_some(())?;
        Some(u16::from_le_bytes(bytes.get(4..6)?.try_into().ok()?))
    });
    let application = text(properties.get(&18), codepage, budget)?;
    // Property 254 is vendor-specific. A generic BIFF file's same-numbered
    // property does not establish HanCell producer-version semantics.
    let version = if native {
        text(properties.get(&254), codepage, budget)?
    } else {
        None
    };
    if application.is_none() && version.is_none() {
        return Ok(None);
    }
    budget.metadata_item()?;
    budget.text(path)?;
    Ok(Some(ProducerInfo {
        application,
        version,
        source_part: path.into(),
    }))
}
