use super::{
    PackageCompatibilityWarning, PackageError, PackageFormat, malformed,
    push_compatibility_warning, unsupported,
};
use crate::limits::Limits;
use std::collections::BTreeSet;

pub(super) struct ZipPreflight {
    pub(super) entries: u64,
    pub(super) central_start: u64,
    pub(super) compatibility_warnings: Vec<PackageCompatibilityWarning>,
    pub(super) warning_bytes: u64,
}

fn u16_at(bytes: &[u8], offset: usize) -> Result<u16, PackageError> {
    let pair = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| malformed("truncated ZIP directory"))?;
    Ok(u16::from_le_bytes(pair.try_into().unwrap()))
}
fn u32_at(bytes: &[u8], offset: usize) -> Result<u32, PackageError> {
    let word = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| malformed("truncated ZIP directory"))?;
    Ok(u32::from_le_bytes(word.try_into().unwrap()))
}
fn u64_at(bytes: &[u8], offset: usize) -> Result<u64, PackageError> {
    let word = bytes
        .get(offset..offset + 8)
        .ok_or_else(|| malformed("truncated ZIP64 directory"))?;
    Ok(u64::from_le_bytes(word.try_into().unwrap()))
}

pub(super) fn preflight_zip(bytes: &[u8], limits: &Limits) -> Result<ZipPreflight, PackageError> {
    let search_start = bytes.len().saturating_sub(22 + u16::MAX as usize);
    let end = (search_start..bytes.len().saturating_sub(21))
        .rev()
        .find(|&index| {
            bytes.get(index..index + 4) == Some(b"PK\x05\x06")
                && u16_at(bytes, index + 20)
                    .is_ok_and(|comment| index + 22 + comment as usize == bytes.len())
        })
        .ok_or_else(|| malformed("missing or truncated ZIP end directory"))?;
    if u16_at(bytes, end + 4)? != 0 || u16_at(bytes, end + 6)? != 0 {
        return Err(unsupported(
            PackageFormat::Unknown,
            "multi-disk ZIP archives are unsupported",
        ));
    }
    let mut entries = u16_at(bytes, end + 10)? as u64;
    let mut central_bytes = u32_at(bytes, end + 12)? as u64;
    let mut central_start = u32_at(bytes, end + 16)? as u64;
    let mut directory_end = end as u64;
    if entries == u16::MAX as u64
        || central_bytes == u32::MAX as u64
        || central_start == u32::MAX as u64
    {
        let locator = end
            .checked_sub(20)
            .ok_or_else(|| malformed("missing ZIP64 locator"))?;
        if bytes.get(locator..locator + 4) != Some(b"PK\x06\x07") {
            return Err(malformed("missing ZIP64 locator"));
        }
        if u32_at(bytes, locator + 4)? != 0 || u32_at(bytes, locator + 16)? != 1 {
            return Err(unsupported(
                PackageFormat::Unknown,
                "multi-disk ZIP64 archive",
            ));
        }
        let record = usize::try_from(u64_at(bytes, locator + 8)?)
            .map_err(|_| malformed("ZIP64 offset overflow"))?;
        if bytes.get(record..record.saturating_add(4)) != Some(b"PK\x06\x06") {
            return Err(malformed("missing ZIP64 end record"));
        }
        let record_size = u64_at(bytes, record + 4)?;
        if record_size < 44
            || (record as u64)
                .checked_add(record_size)
                .and_then(|value| value.checked_add(12))
                .is_none_or(|value| value > locator as u64)
        {
            return Err(malformed("invalid ZIP64 end record size"));
        }
        if u32_at(bytes, record + 16)? != 0
            || u32_at(bytes, record + 20)? != 0
            || u64_at(bytes, record + 24)? != u64_at(bytes, record + 32)?
        {
            return Err(malformed("inconsistent ZIP64 disk fields"));
        }
        entries = u64_at(bytes, record + 32)?;
        central_bytes = u64_at(bytes, record + 40)?;
        central_start = u64_at(bytes, record + 48)?;
        directory_end = record as u64;
    } else if u16_at(bytes, end + 8)? as u64 != entries {
        return Err(malformed("inconsistent ZIP disk entry counts"));
    }
    Limits::check("ZIP entries", entries, limits.max_zip_entries)?;
    let central_end = central_start
        .checked_add(central_bytes)
        .filter(|end| *end <= directory_end)
        .ok_or_else(|| malformed("ZIP central directory bounds are invalid"))?;
    let mut offset =
        usize::try_from(central_start).map_err(|_| malformed("ZIP central offset overflow"))?;
    let central_end =
        usize::try_from(central_end).map_err(|_| malformed("ZIP central offset overflow"))?;
    let mut actual_entries = 0;
    let mut raw_names = BTreeSet::new();
    let mut compatibility_warnings = Vec::new();
    let mut warning_bytes = 0;
    while offset < central_end {
        if bytes.get(offset..offset.saturating_add(4)) != Some(b"PK\x01\x02") {
            return Err(malformed("invalid ZIP central member signature"));
        }
        actual_entries += 1;
        Limits::check("actual ZIP entries", actual_entries, limits.max_zip_entries)?;
        let name_len = u16_at(bytes, offset + 28)? as usize;
        let extra_len = u16_at(bytes, offset + 30)? as usize;
        let comment_len = u16_at(bytes, offset + 32)? as usize;
        let next = offset
            .checked_add(46)
            .and_then(|offset| offset.checked_add(name_len + extra_len + comment_len))
            .filter(|next| *next <= central_end)
            .ok_or_else(|| malformed("truncated ZIP central member"))?;
        let raw_name = &bytes[offset + 46..offset + 46 + name_len];
        if !raw_names.insert(raw_name) {
            return Err(malformed("duplicate ZIP member name"));
        }
        let flags = u16_at(bytes, offset + 8)?;
        if flags & 0x41 != 0 {
            return Err(unsupported(
                PackageFormat::Encrypted,
                "encrypted ZIP member",
            ));
        }
        if u16_at(bytes, offset + 34)? != 0 {
            return Err(malformed("nonzero ZIP member disk"));
        }
        let local_offset = central_local_offset(bytes, offset, name_len, extra_len)?;
        let local =
            usize::try_from(local_offset).map_err(|_| malformed("ZIP local offset overflow"))?;
        if bytes.get(local..local.saturating_add(4)) != Some(b"PK\x03\x04") {
            return Err(malformed("invalid ZIP local member signature"));
        }
        let local_name_len = u16_at(bytes, local + 26)? as usize;
        let local_extra_len = u16_at(bytes, local + 28)? as usize;
        let local_name_start = local
            .checked_add(30)
            .ok_or_else(|| malformed("ZIP local offset overflow"))?;
        let local_name_end = local_name_start
            .checked_add(local_name_len)
            .ok_or_else(|| malformed("ZIP local offset overflow"))?;
        let data_start = local_name_end
            .checked_add(local_extra_len)
            .filter(|end| *end <= central_start as usize)
            .ok_or_else(|| malformed("truncated ZIP local header"))?;
        if bytes.get(local_name_start..local_name_end) != Some(raw_name) {
            return Err(malformed("ZIP local and central member names disagree"));
        }
        let local_flags = u16_at(bytes, local + 6)?;
        let different_flags = local_flags ^ flags;
        // APPNOTE 4.4.4 bit 11 selects UTF-8 rather than CP437 names.
        // Identical ASCII name bytes have the same interpretation in both
        // encodings. No other differing flag, or non-ASCII name, is safe to
        // reconcile this way. Alternate Unicode-path extra fields could give
        // those same bytes another interpretation, so exclude them as well.
        // Local and central raw names still must match.
        if (different_flags != 0 && (different_flags != 0x800 || !raw_name.is_ascii()))
            || u16_at(bytes, local + 8)? != u16_at(bytes, offset + 10)?
        {
            return Err(malformed(
                "ZIP local and central flags or compression disagree",
            ));
        }
        if different_flags != 0 {
            if has_unicode_path_extra(bytes, local_name_end, local_extra_len)?
                || has_unicode_path_extra(bytes, offset + 46 + name_len, extra_len)?
            {
                return Err(malformed(
                    "ZIP encoding flags disagree in the presence of a Unicode path extra field",
                ));
            }
            let name = std::str::from_utf8(raw_name).unwrap().replace('\\', "/");
            push_compatibility_warning(
                &mut compatibility_warnings,
                &mut warning_bytes,
                PackageCompatibilityWarning {
                    code: "zip_ascii_encoding_flag_mismatch",
                    part: Some(name),
                    message: format!(
                        "ZIP local flags {local_flags:#06x} and central flags {flags:#06x} differ only in the UTF-8 flag for an identical ASCII member name"
                    ),
                },
                limits,
            )?;
        }
        if flags & 8 == 0 && u32_at(bytes, local + 14)? != u32_at(bytes, offset + 16)? {
            return Err(malformed("ZIP local and central CRC disagree"));
        }
        if data_start > central_start as usize {
            return Err(malformed("ZIP local header exceeds central directory"));
        }
        offset = next;
    }
    if actual_entries != entries {
        return Err(malformed("ZIP declared and actual member counts disagree"));
    }
    Ok(ZipPreflight {
        entries,
        central_start,
        compatibility_warnings,
        warning_bytes,
    })
}

fn has_unicode_path_extra(bytes: &[u8], start: usize, len: usize) -> Result<bool, PackageError> {
    let end = start
        .checked_add(len)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| malformed("truncated ZIP extra field"))?;
    let mut cursor = start;
    while cursor < end {
        if end - cursor < 4 {
            return Err(malformed("truncated ZIP extra field"));
        }
        let tag = u16_at(bytes, cursor)?;
        let size = u16_at(bytes, cursor + 2)? as usize;
        cursor = cursor
            .checked_add(4 + size)
            .filter(|next| *next <= end)
            .ok_or_else(|| malformed("truncated ZIP extra field"))?;
        if tag == 0x7075 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn central_local_offset(
    bytes: &[u8],
    central: usize,
    name_len: usize,
    extra_len: usize,
) -> Result<u64, PackageError> {
    let offset = u32_at(bytes, central + 42)?;
    if offset != u32::MAX {
        return Ok(offset as u64);
    }
    let extra_start = central + 46 + name_len;
    let extra_end = extra_start + extra_len;
    let mut cursor = extra_start;
    while cursor < extra_end {
        let tag = u16_at(bytes, cursor)?;
        let len = u16_at(bytes, cursor + 2)? as usize;
        let end = cursor
            .checked_add(4 + len)
            .filter(|end| *end <= extra_end)
            .ok_or_else(|| malformed("truncated ZIP64 extra field"))?;
        if tag == 1 {
            let skip_expanded = usize::from(u32_at(bytes, central + 24)? == u32::MAX) * 8;
            let skip_compressed = usize::from(u32_at(bytes, central + 20)? == u32::MAX) * 8;
            let position = cursor + 4 + skip_expanded + skip_compressed;
            if position + 8 > end {
                return Err(malformed("missing ZIP64 local offset"));
            }
            return u64_at(bytes, position);
        }
        cursor = end;
    }
    Err(malformed("missing ZIP64 offset extra field"))
}
