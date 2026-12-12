//! BIFF8 and HanCell Cell8 use different rich-string layouts.
use super::{
    Budget,
    record::{malformed, read_u16},
};
use crate::{
    limits::Limits,
    model::{
        CellStorageType, CellValue, PhoneticRun, RawValue, RichText, RichTextProperty, RichTextRun,
        StoredCell,
    },
    package::PackageError,
};
use std::{borrow::Cow, collections::BTreeMap};

pub(super) struct DecodedString {
    pub text: String,
    pub rich_text: Option<RichText>,
    pub unresolved_runs: bool,
}

#[derive(Default)]
pub(super) struct SharedStrings {
    text: Vec<String>,
    rich_text: BTreeMap<usize, RichText>,
    retained_bytes: u64,
}

impl SharedStrings {
    pub(super) fn append(
        &mut self,
        decoded: DecodedString,
        limits: &Limits,
    ) -> Result<(), PackageError> {
        let DecodedString {
            text, rich_text, ..
        } = decoded;
        let evidence_size = rich_text
            .as_ref()
            .map(rich_text_size)
            .transpose()?
            .unwrap_or(0);
        let retained_bytes = self
            .retained_bytes
            .checked_add(text.len() as u64)
            .and_then(|size| size.checked_add(evidence_size))
            .ok_or_else(|| malformed("shared-string byte overflow"))?;
        Limits::check(
            "shared string bytes",
            retained_bytes,
            limits.max_shared_string_bytes,
        )?;
        self.retained_bytes = retained_bytes;
        if let Some(rich_text) = rich_text {
            self.rich_text.insert(self.text.len(), rich_text);
        }
        self.text.push(text);
        Ok(())
    }

    fn charged_text(&self, index: usize, budget: &mut Budget<'_>) -> Result<&str, PackageError> {
        let shared_text = self
            .text
            .get(index)
            .ok_or_else(|| malformed("LABELSST index lies outside SST"))?;
        budget.text(shared_text)?;
        budget.text(shared_text)?;
        Ok(shared_text)
    }

    pub(super) fn charge_plain_cell(
        &self,
        index: usize,
        budget: &mut Budget<'_>,
    ) -> Result<bool, PackageError> {
        if self.rich_text.contains_key(&index) {
            return Ok(false);
        }
        self.charged_text(index, budget)?;
        Ok(true)
    }

    pub(super) fn stored_cell(
        &self,
        index: usize,
        budget: &mut Budget<'_>,
    ) -> Result<StoredCell, PackageError> {
        let shared_text = self.charged_text(index, budget)?;
        let rich_text = if let Some(rich_text) = self.rich_text.get(&index) {
            count_rich_text(rich_text, budget)?;
            Some(Box::new(rich_text.clone()))
        } else {
            None
        };
        Ok(StoredCell {
            storage_type: CellStorageType::SharedString,
            raw_value: RawValue::Text(index.to_string()),
            source_text: Some(shared_text.to_owned()),
            value: Some(CellValue::String(shared_text.to_owned())),
            rich_text,
            ..Default::default()
        })
    }
}

pub(super) struct Chunks<'a> {
    parts: Vec<&'a [u8]>,
    part: usize,
    at: usize,
    remaining: usize,
}
impl<'a> Chunks<'a> {
    pub fn new(parts: Vec<&'a [u8]>) -> Self {
        let remaining = parts.iter().map(|p| p.len()).sum();
        Self {
            parts,
            part: 0,
            at: 0,
            remaining,
        }
    }
    fn advance(&mut self) -> bool {
        while self.part < self.parts.len() && self.at == self.parts[self.part].len() {
            self.part += 1;
            self.at = 0;
        }
        self.part < self.parts.len()
    }
    pub fn remaining(&self) -> usize {
        self.remaining
    }
    pub fn take(&mut self, count: usize) -> Result<Cow<'a, [u8]>, PackageError> {
        if count > self.remaining() {
            return Err(malformed("string extends past its record chain"));
        }
        if count == 0 {
            return Ok(Cow::Borrowed(&[]));
        }
        if !self.advance() {
            return Err(malformed("string record chain ended"));
        }
        let part = self.parts[self.part];
        if let Some(bytes) = part[self.at..].get(..count) {
            self.at += count;
            self.remaining -= count;
            return Ok(Cow::Borrowed(bytes));
        }
        let mut out = Vec::with_capacity(count);
        while out.len() < count {
            if !self.advance() {
                return Err(malformed("string record chain ended"));
            }
            let part = self.parts[self.part];
            let size = (count - out.len()).min(part.len() - self.at);
            out.extend_from_slice(&part[self.at..self.at + size]);
            self.at += size;
        }
        self.remaining -= count;
        Ok(Cow::Owned(out))
    }
    pub fn byte(&mut self) -> Result<u8, PackageError> {
        Ok(self.take(1)?[0])
    }
    pub fn word(&mut self) -> Result<u16, PackageError> {
        read_u16(&self.take(2)?, 0)
    }
    pub fn dword(&mut self) -> Result<u32, PackageError> {
        super::record::read_u32(&self.take(4)?, 0)
    }
    fn biff_rich_header(&mut self, short: bool) -> Result<(), PackageError> {
        // MS-XLS 2.5.293 keeps every non-variable string field in one record.
        // A new string may start in the next CONTINUE without a character flag.
        if !self.advance() {
            return Err(malformed("string record chain ended"));
        }
        let bytes = &self.parts[self.part][self.at..];
        let base = if short { 2 } else { 3 };
        let flags = *bytes
            .get(base - 1)
            .ok_or_else(|| malformed("BIFF8 rich-string header splits a record boundary"))?;
        let size = base + if flags & 8 != 0 { 2 } else { 0 } + if flags & 4 != 0 { 4 } else { 0 };
        if bytes.len() < size {
            return Err(malformed(
                "BIFF8 rich-string header splits a record boundary",
            ));
        }
        Ok(())
    }
    fn chars(
        &mut self,
        count: usize,
        mut wide: bool,
        cell8: bool,
        budget: &Budget<'_>,
    ) -> Result<String, PackageError> {
        const TIME_CHECK_UNITS: usize = 256;
        if !wide
            && let Some(bytes) = self.parts[self.part].get(self.at..self.at + count)
            && bytes.is_ascii()
        {
            for _ in bytes.chunks(TIME_CHECK_UNITS) {
                budget.time()?;
            }
            self.at += count;
            self.remaining -= count;
            return Ok(std::str::from_utf8(bytes).unwrap().to_owned());
        }
        let mut units = Vec::with_capacity(count);
        while units.len() < count {
            let until_check = TIME_CHECK_UNITS - units.len() % TIME_CHECK_UNITS;
            if until_check == TIME_CHECK_UNITS {
                budget.time()?;
            }
            if self.part >= self.parts.len() {
                return Err(malformed("string character bytes missing"));
            }
            if self.at == self.parts[self.part].len() {
                if !self.advance() {
                    return Err(malformed("string character bytes missing"));
                }
                if !cell8 {
                    wide = self.byte()? & 1 != 0;
                }
            }
            let width = if wide { 2 } else { 1 };
            let available = &self.parts[self.part][self.at..];
            let batch = (available.len() / width)
                .min(count - units.len())
                .min(until_check);
            if batch == 0 {
                return Err(malformed("UTF-16 code unit splits a record boundary"));
            }
            let size = batch * width;
            let bytes = &available[..size];
            if wide {
                let (pairs, _) = bytes.as_chunks::<2>();
                units.extend(pairs.iter().copied().map(u16::from_le_bytes));
            } else {
                units.extend(bytes.iter().copied().map(u16::from));
            }
            self.at += size;
            self.remaining -= size;
        }
        String::from_utf16(&units).map_err(|_| malformed("invalid UTF-16 string"))
    }
    pub fn string(
        &mut self,
        cell8: bool,
        short: bool,
        rich: bool,
        budget: &mut Budget<'_>,
    ) -> Result<String, PackageError> {
        Ok(self.string_evidence(cell8, short, rich, None, budget)?.text)
    }

    pub fn string_evidence(
        &mut self,
        cell8: bool,
        short: bool,
        rich: bool,
        stream_name: Option<&str>,
        budget: &mut Budget<'_>,
    ) -> Result<DecodedString, PackageError> {
        if cell8 && self.parts.len() > 1 {
            return Err(super::unsupported(
                "Cell8 string CONTINUE layout has not been verified",
            ));
        }
        if !cell8 && rich {
            self.biff_rich_header(short)?;
        }
        let string_at = self.at;
        let count = if short {
            self.byte()? as usize
        } else {
            self.word()? as usize
        };
        // Check decoded upper bound before allocating the code-unit array.
        budget.string_bound(count)?;
        let flags = self.byte()?;
        let (runs, extension) = if !cell8 && rich {
            (
                if flags & 8 != 0 {
                    self.word()? as usize
                } else {
                    0
                },
                if flags & 4 != 0 {
                    self.dword()? as usize
                } else {
                    0
                },
            )
        } else {
            (0, 0)
        };
        let text = self.chars(count, cell8 || flags & 1 != 0, cell8, budget)?;
        let mut rich_text = None;
        let mut unresolved_runs = false;
        if cell8 && rich {
            if flags & 1 != 0 {
                let runs = self.word()? as usize;
                let formatting = self.take(
                    runs.checked_mul(4)
                        .ok_or_else(|| malformed("rich run size overflow"))?,
                )?;
                if let Some(source) = stream_name {
                    // Each Cell8 source pair has the same character-index and
                    // font-index meaning as a BIFF8 FormatRun.
                    rich_text = format_runs(
                        &text,
                        count,
                        &formatting,
                        4,
                        "cell8_format_run",
                        source,
                        budget,
                    )?;
                    unresolved_runs = runs != 0 && rich_text.is_none();
                    let rich = ensure_rich_text(&mut rich_text, &text, source, budget)?;
                    rich.binary_metadata.push(binary_metadata(
                        "cell8_format_runs",
                        &formatting,
                        [
                            ("entry_count", runs.to_string()),
                            ("entry_size", "4".into()),
                        ],
                        budget,
                    )?);
                }
            }
            if flags & 4 != 0 {
                let size = self.dword()? as usize;
                let extension_offset = self.at - string_at;
                unresolved_runs |= size != 0;
                let extension = self.take(size)?;
                if let Some(source) = stream_name {
                    let rich = ensure_rich_text(&mut rich_text, &text, source, budget)?;
                    rich.binary_metadata.push(binary_metadata(
                        "cell8_string_extension",
                        &extension,
                        [
                            ("size", size.to_string()),
                            ("decode_status", "opaque".into()),
                            ("string_flags", flags.to_string()),
                            ("string_code_units", count.to_string()),
                            ("string_offset", extension_offset.to_string()),
                            ("layout_source", "cell8_length_then_skip".into()),
                        ],
                        budget,
                    )?);
                }
            }
        } else {
            let formatting = self.take(
                runs.checked_mul(4)
                    .ok_or_else(|| malformed("rich run size overflow"))?,
            )?;
            let extension_bytes = self.take(extension)?;
            if let Some(stream_name) = stream_name {
                rich_text = format_runs(
                    &text,
                    count,
                    &formatting,
                    4,
                    "biff8_format_run",
                    stream_name,
                    budget,
                )?;
                unresolved_runs = runs != 0 && rich_text.is_none();
                if flags & 8 != 0 {
                    let rich = ensure_rich_text(&mut rich_text, &text, stream_name, budget)?;
                    rich.binary_metadata.push(binary_metadata(
                        "biff8_format_runs",
                        &formatting,
                        [
                            ("entry_count", runs.to_string()),
                            ("entry_size", "4".into()),
                        ],
                        budget,
                    )?);
                }
                if flags & 4 != 0 {
                    let rich = ensure_rich_text(&mut rich_text, &text, stream_name, budget)?;
                    unresolved_runs |=
                        !retain_ext_rst(rich, &text, count, &extension_bytes, budget)?;
                }
            }
        }
        budget.text(&text)?;
        Ok(DecodedString {
            text,
            rich_text,
            unresolved_runs,
        })
    }
}

pub(super) fn simple(
    bytes: &[u8],
    cell8: bool,
    short: bool,
    budget: &mut Budget<'_>,
) -> Result<String, PackageError> {
    let mut chunks = Chunks::new(vec![bytes]);
    let text = chunks.string(cell8, short, false, budget)?;
    if chunks.remaining() != 0 {
        return Err(malformed("trailing bytes after string"));
    }
    Ok(text)
}

pub(super) fn ensure_rich_text<'a>(
    rich: &'a mut Option<RichText>,
    text: &str,
    source: &str,
    budget: &mut Budget<'_>,
) -> Result<&'a mut RichText, PackageError> {
    if rich.is_none() {
        budget.metadata_item()?;
        budget.text(source)?;
        let mut value = RichText {
            source_part: source.to_owned(),
            ..RichText::default()
        };
        if !text.is_empty() {
            budget.metadata_item()?;
            budget.text("binary_text")?;
            budget.text(text)?;
            budget.text(text)?;
            value.runs.push(RichTextRun {
                kind: "binary_text".into(),
                source_text: text.to_owned(),
                text: text.to_owned(),
                start_character: 0,
                end_character: text.chars().count() as u64,
                ..RichTextRun::default()
            });
        }
        *rich = Some(value);
    }
    Ok(rich.as_mut().expect("rich string initialized"))
}

pub(super) fn binary_metadata<const N: usize>(
    name: &str,
    bytes: &[u8],
    attributes: [(&str, String); N],
    budget: &mut Budget<'_>,
) -> Result<RichTextProperty, PackageError> {
    let raw = budget.hex(bytes)?;
    let mut attributes = attributes
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect::<BTreeMap<_, _>>();
    attributes.insert("raw_data_hex".into(), raw);
    let property = RichTextProperty {
        name: name.into(),
        namespace: None,
        attributes,
        text: String::new(),
        children: Vec::new(),
    };
    count_property(&property, Some("raw_data_hex"), budget)?;
    Ok(property)
}

pub(super) fn count_property(
    property: &RichTextProperty,
    already_counted: Option<&str>,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    budget.metadata_item()?;
    budget.text(&property.name)?;
    budget.text(&property.text)?;
    if let Some(namespace) = &property.namespace {
        budget.text(namespace)?;
    }
    for (key, value) in &property.attributes {
        budget.metadata_item()?;
        budget.text(key)?;
        if already_counted != Some(key.as_str()) {
            budget.text(value)?;
        }
    }
    for child in &property.children {
        count_property(child, None, budget)?;
    }
    Ok(())
}

/// MS-XLS ExtRst, Phs, RPHSSub and PhRuns. Raw bytes survive even when
/// inconsistent headers, unmappable UTF-16 boundaries or unknown tails prevent
/// a complete interpretation. Phonetic text never enters the main string.
fn retain_ext_rst(
    rich: &mut RichText,
    main_text: &str,
    main_units: usize,
    bytes: &[u8],
    budget: &mut Budget<'_>,
) -> Result<bool, PackageError> {
    let parsed = parse_ext_rst(bytes, main_text, main_units, budget)?;
    let complete = bytes.is_empty() || parsed.as_ref().is_some_and(|(_, _, complete)| *complete);
    let mut metadata = binary_metadata(
        "biff8_ext_rst",
        bytes,
        [
            ("size", bytes.len().to_string()),
            (
                "decode_status",
                if complete {
                    "decoded"
                } else {
                    "partial_or_opaque"
                }
                .into(),
            ),
        ],
        budget,
    )?;
    // The field counts establish this boundary even when a mapping is invalid.
    // MS-XLS gives no meaning to bytes after rgphruns; POI retains extraData.
    if parsed.is_some() {
        let end = 14 + usize::from(read_u16(bytes, 10)?) * 2 + usize::from(read_u16(bytes, 8)?) * 6;
        if let Some(tail) = bytes.get(end..).filter(|tail| !tail.is_empty()) {
            metadata.children.push(binary_metadata(
                "biff8_ext_rst_extra_data",
                tail,
                [
                    ("offset", end.to_string()),
                    ("size", tail.len().to_string()),
                    ("decode_status", "opaque".into()),
                ],
                budget,
            )?);
        }
    }
    rich.binary_metadata.push(metadata);
    if let Some((properties, runs, _)) = parsed {
        count_property(&properties, None, budget)?;
        for run in &runs {
            budget.metadata_item()?;
            budget.text(&run.source_text)?;
            budget.text(&run.text)?;
            for (key, value) in &run.attributes {
                budget.metadata_item()?;
                budget.text(key)?;
                budget.text(value)?;
            }
        }
        rich.phonetic_properties = Some(properties);
        rich.phonetic_runs = runs;
    }
    Ok(complete)
}

fn utf16_boundaries(text: &str, units: usize) -> Option<Vec<usize>> {
    let mut positions = vec![usize::MAX; units + 1];
    let mut current = 0usize;
    for (byte, character) in text.char_indices() {
        *positions.get_mut(current)? = byte;
        current += character.len_utf16();
    }
    if current != units {
        return None;
    }
    positions[units] = text.len();
    Some(positions)
}

type PhoneticMetadata = (RichTextProperty, Vec<PhoneticRun>, bool);

fn parse_ext_rst(
    bytes: &[u8],
    main_text: &str,
    main_units: usize,
    budget: &Budget<'_>,
) -> Result<Option<PhoneticMetadata>, PackageError> {
    if bytes.len() < 14 || read_u16(bytes, 0)? != 1 {
        return Ok(None);
    }
    let declared = read_u16(bytes, 2)? as usize;
    let options = read_u16(bytes, 6)?;
    let count = read_u16(bytes, 8)? as usize;
    let units = read_u16(bytes, 10)? as usize;
    let string_units = read_u16(bytes, 12)? as usize;
    if count > 32767 || units > 32767 || units != string_units {
        return Ok(None);
    }
    let text_end = 14 + units * 2;
    let Some(raw_text) = bytes.get(14..text_end) else {
        return Ok(None);
    };
    let utf16 = raw_text
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
        .collect::<Vec<_>>();
    let Ok(text) = String::from_utf16(&utf16) else {
        return Ok(None);
    };
    let mut properties = RichTextProperty {
        name: "biff8_phonetic_properties".into(),
        namespace: None,
        text: text.clone(),
        ..RichTextProperty::default()
    };
    for (name, value) in [
        ("cb", declared),
        ("options", options as usize),
        ("phType", (options & 3) as usize),
        ("crun", count),
        ("cch", units),
    ] {
        properties.attributes.insert(name.into(), value.to_string());
    }
    let end = text_end + count * 6;
    let complete = declared + 4 == bytes.len() && end == bytes.len();
    let Some(raw_runs) = bytes.get(text_end..end) else {
        return Ok(Some((properties, Vec::new(), false)));
    };
    if count == 0 {
        return Ok(Some((
            properties,
            vec![PhoneticRun {
                source_text: text.clone(),
                text,
                attributes: BTreeMap::from([("implicit_run".into(), "true".into())]),
                text_spans: Vec::new(),
            }],
            complete,
        )));
    }
    let ph_boundaries = utf16_boundaries(&text, units).expect("valid UTF-16 phonetic text");
    let Some(base_boundaries) = utf16_boundaries(main_text, main_units) else {
        return Ok(Some((properties, Vec::new(), false)));
    };
    let mut mappings = Vec::with_capacity(count);
    let mut sum = 0usize;
    for raw in raw_runs.as_chunks::<6>().0 {
        budget.time()?;
        let first = read_u16(raw, 0)? as usize;
        let base = read_u16(raw, 2)? as usize;
        let length = read_u16(raw, 4)? as usize;
        if first > units
            || base > 32767
            || base > main_units
            || length > 32767
            || base + length > main_units
            || ph_boundaries[first] == usize::MAX
            || base_boundaries[base] == usize::MAX
            || base_boundaries[base + length] == usize::MAX
            || mappings
                .last()
                .is_some_and(|&(previous, previous_base, _)| {
                    first <= previous || base <= previous_base
                })
        {
            return Ok(Some((properties, Vec::new(), false)));
        }
        sum += length;
        if sum > main_units {
            return Ok(Some((properties, Vec::new(), false)));
        }
        mappings.push((first, base, length));
    }
    let mut runs = Vec::with_capacity(count);
    for (index, &(first, base, length)) in mappings.iter().enumerate() {
        let next = mappings.get(index + 1).map_or(units, |mapping| mapping.0);
        let value = &text[ph_boundaries[first]..ph_boundaries[next]];
        runs.push(PhoneticRun {
            source_text: value.into(),
            text: value.into(),
            attributes: BTreeMap::from([
                ("ichFirst".into(), first.to_string()),
                ("ichMom".into(), base.to_string()),
                ("cchMom".into(), length.to_string()),
            ]),
            text_spans: Vec::new(),
        });
    }
    Ok(Some((properties, runs, complete)))
}

/// LABEL has its own read-only compatibility layout. Its declared characters
/// are bounded independently of any remaining vendor bytes. Apache POI's
/// LabelRecord likewise reads the characters and retains/consumes the remainder;
/// those bytes are not another string or a verified formatting-run table.
/// The caller must preserve and disclose a nonempty remainder.
pub(super) fn label<'a>(
    bytes: &'a [u8],
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<(String, &'a [u8]), PackageError> {
    if cell8 {
        return Ok((simple(bytes, true, false, budget)?, &[]));
    }
    let count = read_u16(bytes, 0)? as usize;
    let flags = *bytes
        .get(2)
        .ok_or_else(|| malformed("short BIFF8 LABEL string header"))?;
    let text_end = 3 + count * if flags & 1 != 0 { 2 } else { 1 };
    let text = simple(
        bytes
            .get(..text_end)
            .ok_or_else(|| malformed("truncated BIFF8 LABEL characters"))?,
        false,
        false,
        budget,
    )?;
    Ok((text, &bytes[text_end..]))
}

pub(super) struct NumberFormatText {
    pub text: String,
    pub declared_units: usize,
    pub actual_units: usize,
}

/// FORMAT lengths in some Excel 97 files disagree with their complete record
/// payload. Match POI FormatRecord's record-bounded character interpretation,
/// reporting both counts so the caller can disclose the discrepancy. This
/// compatibility rule is deliberately unavailable to cell/SST/formula strings.
pub(super) fn number_format(
    bytes: &[u8],
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<NumberFormatText, PackageError> {
    let declared_units = read_u16(bytes, 0)? as usize;
    if cell8 {
        return Ok(NumberFormatText {
            text: simple(bytes, true, false, budget)?,
            declared_units,
            actual_units: declared_units,
        });
    }
    let flags = *bytes
        .get(2)
        .ok_or_else(|| malformed("short BIFF8 FORMAT string header"))?;
    let character_bytes = &bytes[3..];
    let width = if flags & 1 != 0 { 2 } else { 1 };
    if !character_bytes.len().is_multiple_of(width) {
        return Err(malformed("BIFF8 FORMAT is missing a UTF-16 high byte"));
    }
    let actual_units = character_bytes.len() / width;
    budget.string_bound(actual_units)?;
    let count = u16::try_from(actual_units)
        .map_err(|_| malformed("BIFF8 FORMAT has too many character units"))?;
    let mut physical = count.to_le_bytes().to_vec();
    physical.push(flags);
    physical.extend_from_slice(character_bytes);
    Ok(NumberFormatText {
        text: simple(&physical, false, false, budget)?,
        declared_units,
        actual_units,
    })
}

/// BIFF8 RSTRING stores a plain Unicode string and a separate run table,
/// or an integrated rich string, a variant LibreOffice also accepts.
/// `bytes` starts after the six-byte row/column/XF header, which the caller
/// validates. Stored run/font references can be modeled separately from text.
#[cfg(test)]
pub(super) fn rstring(bytes: &[u8], budget: &mut Budget<'_>) -> Result<String, PackageError> {
    Ok(rstring_evidence(bytes, None, budget)?.text)
}

pub(super) fn rstring_evidence(
    bytes: &[u8],
    stream_name: Option<&str>,
    budget: &mut Budget<'_>,
) -> Result<DecodedString, PackageError> {
    // OpenOffice Excel File Format 5.89 and xlrd's RSTRING reader agree on
    // the post-text u16 run count and four bytes per formatting run.
    let count = read_u16(bytes, 0)? as usize;
    let flags = *bytes
        .get(2)
        .ok_or_else(|| malformed("short BIFF8 RSTRING header"))?;
    if flags & !0x0d != 0 {
        return Err(malformed("unknown BIFF8 RSTRING string flags"));
    }
    // Nexcel's integrated reader treats fRichSt and fExtSt independently.
    // Original 7.0.0.1 templates also use extension-only strings (flags 4/5),
    // with no separate post-text run count. Require the complete extent.
    if flags & 0x0c != 0 {
        let mut chunks = Chunks::new(vec![bytes]);
        let text = chunks.string_evidence(false, false, true, stream_name, budget)?;
        if chunks.remaining() != 0 {
            return Err(malformed("trailing bytes after integrated BIFF8 RSTRING"));
        }
        return Ok(text);
    }
    let text_end = 3 + count * if flags & 1 != 0 { 2 } else { 1 };
    let runs = read_u16(bytes, text_end)? as usize;
    super::record::exact(bytes, text_end + 2 + runs * 4, "BIFF8 RSTRING")?;
    let text = simple(&bytes[..text_end], false, false, budget)?;
    let mut rich_text = stream_name
        .map(|source| {
            format_runs(
                &text,
                count,
                &bytes[text_end + 2..],
                4,
                "biff8_format_run",
                source,
                budget,
            )
        })
        .transpose()?
        .flatten();
    let unresolved_runs = stream_name.is_some() && runs != 0 && rich_text.is_none();
    if let Some(source) = stream_name {
        let rich = ensure_rich_text(&mut rich_text, &text, source, budget)?;
        rich.binary_metadata.push(binary_metadata(
            "biff8_format_runs",
            &bytes[text_end + 2..],
            [
                ("entry_count", runs.to_string()),
                ("entry_size", "4".into()),
            ],
            budget,
        )?);
    }
    Ok(DecodedString {
        text,
        unresolved_runs,
        rich_text,
    })
}

/// MS-XLS FormatRun entries contain UTF-16 indices and saved font indices.
/// Validate complete ordered boundaries before retaining any scalar projection.
/// TXO uses an eight-byte stride; SST/RSTRING uses a four-byte stride.
pub(super) fn format_runs(
    text: &str,
    count: usize,
    formatting: &[u8],
    stride: usize,
    run_kind: &str,
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<Option<RichText>, PackageError> {
    if !matches!(stride, 4 | 8) || !formatting.len().is_multiple_of(stride) {
        return Ok(None);
    }
    let mut starts = Vec::new();
    let mut previous = None;
    for run in formatting.chunks_exact(stride) {
        budget.time()?;
        let start = read_u16(run, 0)? as usize;
        if start > count || previous.is_some_and(|previous| start <= previous) {
            return Ok(None);
        }
        previous = Some(start);
        // A FormatRun at the text length is explicitly undefined in MS-XLS.
        if start == count {
            continue;
        }
        if starts.is_empty() && start != 0 {
            starts.push((0, false));
        }
        starts.push((start, true));
    }
    if starts.is_empty() {
        return Ok(None);
    }
    // BIFF indices count UTF-16 code units; the public model counts scalars.
    // Scan once, rejecting any source boundary inside a surrogate pair.
    let mut boundaries = Vec::with_capacity(starts.len() + 1);
    let mut characters = text.chars();
    let (mut units, mut byte, mut scalar) = (0usize, 0usize, 0u64);
    for target in starts.iter().map(|(start, _)| *start).chain([count]) {
        budget.time()?;
        while units < target {
            let Some(character) = characters.next() else {
                return Ok(None);
            };
            units += character.len_utf16();
            byte += character.len_utf8();
            scalar += 1;
        }
        if units != target {
            return Ok(None);
        }
        boundaries.push((byte, scalar));
    }
    budget.metadata_item()?;
    budget.text(stream_name)?;
    let mut rich = RichText {
        source_part: stream_name.to_owned(),
        ..RichText::default()
    };
    for (index, (start, explicit)) in starts.into_iter().enumerate() {
        let (start_byte, start_character) = boundaries[index];
        let (end_byte, end_character) = boundaries[index + 1];
        let value = &text[start_byte..end_byte];
        let kind = if explicit {
            run_kind
        } else if run_kind == "biff8_txo_run" {
            "biff8_txo_text"
        } else if run_kind == "cell8_format_run" {
            "cell8_text"
        } else if run_kind == "cell8_txo_run" {
            "cell8_txo_text"
        } else if run_kind == "biff5_format_run" {
            "biff5_text"
        } else {
            "biff8_text"
        };
        budget.metadata_item()?;
        budget.text(kind)?;
        budget.text(value)?;
        budget.text(value)?;
        let position = start.to_string();
        budget.metadata_item()?;
        budget.text("ich")?;
        budget.text(&position)?;
        let attributes = BTreeMap::from([("ich".into(), position)]);
        rich.runs.push(RichTextRun {
            kind: kind.to_owned(),
            source_text: value.to_owned(),
            text: value.to_owned(),
            start_character,
            end_character,
            attributes,
            ..RichTextRun::default()
        });
    }
    Ok(Some(rich))
}

fn count_rich_text(rich: &RichText, budget: &mut Budget<'_>) -> Result<(), PackageError> {
    rich.account_usage(|text, structure_bytes| {
        if structure_bytes != 0 {
            budget.metadata_item()?;
        }
        budget.text(text)
    })
}

fn rich_text_size(rich: &RichText) -> Result<u64, PackageError> {
    let mut size = 0u64;
    rich.account_usage(|text, structure_bytes| -> Result<(), PackageError> {
        size = size
            .checked_add(text.len() as u64)
            .and_then(|size| size.checked_add(structure_bytes as u64))
            .ok_or_else(|| malformed("rich-string cache size overflow"))?;
        Ok(())
    })?;
    Ok(size)
}

/// Preserve older string framing without interpreting decorative run indices.
pub(super) fn older_rich_text(
    text: &str,
    raw_text: &[u8],
    formatting: &[u8],
    source: &str,
    budget: &mut Budget<'_>,
) -> Result<(Option<RichText>, bool), PackageError> {
    let mut expanded = Vec::with_capacity(formatting.len() * 2);
    for run in formatting.as_chunks::<2>().0 {
        expanded.extend(u16::from(run[0]).to_le_bytes());
        expanded.extend(u16::from(run[1]).to_le_bytes());
    }
    let mut rich = if text.chars().count() == raw_text.len() {
        format_runs(
            text,
            text.encode_utf16().count(),
            &expanded,
            4,
            "biff5_format_run",
            source,
            budget,
        )?
    } else {
        None
    };
    let unresolved = !formatting.is_empty() && rich.is_none();
    let value = ensure_rich_text(&mut rich, text, source, budget)?;
    value.binary_metadata.push(binary_metadata(
        "biff5_format_runs",
        formatting,
        [
            ("entry_count", (formatting.len() / 2).to_string()),
            ("entry_size", "2".into()),
        ],
        budget,
    )?);
    Ok((rich, unresolved))
}

pub(super) fn rich_coverage(
    workbook: &crate::model::Workbook,
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<crate::model::FeatureCoverage, PackageError> {
    use crate::model::{CoverageStatus, FeatureCoverage};
    let unresolved_metadata = workbook
        .diagnostics
        .iter()
        .chain(workbook.sheets.iter().flat_map(|sheet| &sheet.diagnostics))
        .any(|diagnostic| {
            matches!(
                diagnostic.code.as_str(),
                "legacy_rich_string_formatting_unresolved" | "legacy_comment_formatting_unresolved"
            )
        });
    let (mut strings, mut runs, mut phonetics, mut raw_blocks) = (0usize, 0usize, 0usize, 0usize);
    for sheet in &workbook.sheets {
        for rich in sheet
            .cells
            .iter()
            .flat_map(|cell| {
                cell.stored.rich_text.as_deref().into_iter().chain(
                    cell.comments
                        .iter()
                        .filter_map(|comment| comment.rich_text.as_ref()),
                )
            })
            .chain(
                sheet
                    .unattached_comments
                    .iter()
                    .filter_map(|comment| comment.comment.rich_text.as_ref()),
            )
        {
            budget.time()?;
            strings += 1;
            runs += rich.runs.len();
            phonetics += rich.phonetic_runs.len();
            raw_blocks += rich.binary_metadata.len();
        }
    }
    let status = if unresolved_metadata {
        CoverageStatus::PresentButUnsupported
    } else if strings != 0 {
        CoverageStatus::Extracted
    } else {
        CoverageStatus::Unverified
    };
    let mut coverage = FeatureCoverage::new("rich_text_formatting", status);
    if strings != 0 || unresolved_metadata {
        budget.text(stream_name)?;
        coverage.parts.push(stream_name.to_owned());
    }
    let detail = format!(
        "Retained {strings} native rich strings, {runs} ordered runs, {phonetics} phonetic mappings, {raw_blocks} exact metadata blocks. Verified Unicode boundaries and original indices are preserved. Unknown extension layouts and tails remain explicit raw evidence; decorative formatting is omitted."
    );
    budget.text(&detail)?;
    coverage.detail = Some(detail);
    Ok(coverage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::Limits;
    use std::time::Instant;

    fn budget(limits: &Limits) -> Budget<'_> {
        Budget {
            limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        }
    }

    fn phonetic_extension(phonetic: &str, mappings: &[(u16, u16, u16)]) -> Vec<u8> {
        let units = phonetic.encode_utf16().collect::<Vec<_>>();
        let mut bytes = Vec::new();
        for value in [
            1,
            (10 + units.len() * 2 + mappings.len() * 6) as u16,
            5,
            5,
            mappings.len() as u16,
            units.len() as u16,
            units.len() as u16,
        ] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(units.into_iter().flat_map(u16::to_le_bytes));
        for &(first, base, length) in mappings {
            for value in [first, base, length] {
                bytes.extend(value.to_le_bytes());
            }
        }
        bytes
    }

    fn extended_string(main: &str, extension: &[u8]) -> Vec<u8> {
        let units = main.encode_utf16().collect::<Vec<_>>();
        let mut bytes = (units.len() as u16).to_le_bytes().to_vec();
        bytes.push(5);
        bytes.extend((extension.len() as u32).to_le_bytes());
        bytes.extend(units.into_iter().flat_map(u16::to_le_bytes));
        bytes.extend(extension);
        bytes
    }

    #[test]
    fn original_biff8_ext_rst_keeps_phonetic_text_mapping_properties_and_opaque_tail() {
        // Original POI12561-1.xls SST entry0, source SHA256
        //17db7f43fc978d4038a6cb1255d57fddcbb802e2c874199ba84cdf669ee35018.
        // Independent original-byte oracle: main 作業NO, phonetic サギョウ,
        // font5/type1/alignment1; the final two bytes are POI's extraData.
        let extension =
            hex::decode("01001a0005003500010004000400b530ae30e730a6300000000002000200").unwrap();
        let bytes = extended_string("作業NO", &extension);
        let limits = Limits::default();
        let decoded = Chunks::new(vec![&bytes])
            .string_evidence(false, false, true, Some("Workbook"), &mut budget(&limits))
            .unwrap();
        assert_eq!(decoded.text, "作業NO");
        assert!(decoded.unresolved_runs); // unknown tail, all bytes retained
        let rich = decoded.rich_text.unwrap();
        assert_eq!(rich.runs[0].text, "作業NO");
        assert_eq!(rich.phonetic_runs[0].text, "サギョウ");
        assert_eq!(rich.phonetic_runs[0].attributes["ichFirst"], "0");
        assert_eq!(rich.phonetic_runs[0].attributes["ichMom"], "0");
        assert_eq!(rich.phonetic_runs[0].attributes["cchMom"], "2");
        let properties = rich.phonetic_properties.unwrap();
        assert_eq!(properties.text, "サギョウ");
        assert!(!properties.attributes.contains_key("ifnt"));
        assert_eq!(properties.attributes["phType"], "1");
        assert!(!properties.attributes.contains_key("alcH"));
        assert_eq!(
            rich.binary_metadata[0].attributes["raw_data_hex"],
            hex::encode(extension)
        );
        let tail = &rich.binary_metadata[0].children[0];
        assert_eq!(tail.name, "biff8_ext_rst_extra_data");
        assert_eq!(tail.attributes["offset"], "28");
        assert_eq!(tail.attributes["size"], "2");
        assert_eq!(tail.attributes["raw_data_hex"], "0200");
        assert_eq!(tail.attributes["decode_status"], "opaque");
    }

    #[test]
    fn biff8_phonetic_runs_validate_unicode_boundaries_and_cross_raw_continue_records() {
        let extension = phonetic_extension("カン😀ジ", &[(0, 0, 1), (2, 2, 2), (4, 4, 1)]);
        let bytes = extended_string("漢A😀字", &extension);
        let extension_at = bytes.len() - extension.len();
        let limits = Limits::default();
        for split in extension_at..=bytes.len() {
            let decoded = Chunks::new(vec![&bytes[..split], &bytes[split..]])
                .string_evidence(false, false, true, Some("Workbook"), &mut budget(&limits))
                .unwrap();
            assert!(!decoded.unresolved_runs);
            assert_eq!(decoded.text, "漢A😀字");
            let rich = decoded.rich_text.unwrap();
            assert_eq!(
                rich.phonetic_runs
                    .iter()
                    .map(|run| run.text.as_str())
                    .collect::<Vec<_>>(),
                ["カン", "😀", "ジ"]
            );
            assert_eq!(rich.phonetic_runs[1].attributes["ichFirst"], "2");
            assert_eq!(rich.phonetic_runs[1].attributes["ichMom"], "2");
            assert_eq!(rich.phonetic_runs[1].attributes["cchMom"], "2");
        }
    }

    #[test]
    fn malformed_phonetics_preserve_raw_bytes_and_main_text_without_guessed_mappings() {
        let valid = phonetic_extension("😀かな", &[(0, 0, 1), (2, 1, 1)]);
        let limits = Limits::default();
        for extension in [
            vec![0x99, 0x88],
            {
                let mut bytes = valid.clone();
                bytes[12] = 99;
                bytes
            },
            {
                let mut bytes = valid.clone();
                bytes[16..18].copy_from_slice(&0xd800u16.to_le_bytes());
                bytes
            },
            phonetic_extension("😀かな", &[(0, 0, 1), (1, 1, 1)]),
            phonetic_extension("かな", &[(0, 0, 3)]),
            phonetic_extension("かな", &[(1, 1, 1), (0, 0, 1)]),
        ] {
            let bytes = extended_string("漢字", &extension);
            let decoded = Chunks::new(vec![&bytes])
                .string_evidence(false, false, true, Some("Workbook"), &mut budget(&limits))
                .unwrap();
            assert_eq!(decoded.text, "漢字");
            assert!(decoded.unresolved_runs);
            let rich = decoded.rich_text.unwrap();
            assert!(rich.phonetic_runs.is_empty());
            assert_eq!(
                rich.binary_metadata[0].attributes["raw_data_hex"],
                hex::encode(extension)
            );
        }
    }

    #[test]
    fn ext_rst_extra_data_never_becomes_extra_runs_or_phonetic_text() {
        let limits = Limits::default();
        let canonical = phonetic_extension("カナ", &[(0, 0, 1)]);
        for tail in [&[0xff][..], &[0, 0, 1, 0, 1, 0][..], &[0, 0, 0xd8][..]] {
            let mut extension = canonical.clone();
            extension.extend_from_slice(tail);
            let cb = (extension.len() as u16 - 4).to_le_bytes();
            extension[2..4].copy_from_slice(&cb);
            let bytes = extended_string("漢", &extension);
            for split in bytes.len() - tail.len()..=bytes.len() {
                let decoded = Chunks::new(vec![&bytes[..split], &bytes[split..]])
                    .string_evidence(false, false, true, Some("Workbook"), &mut budget(&limits))
                    .unwrap();
                assert_eq!(decoded.text, "漢");
                assert!(decoded.unresolved_runs);
                let rich = decoded.rich_text.unwrap();
                assert_eq!(rich.phonetic_runs.len(), 1);
                assert_eq!(rich.phonetic_runs[0].text, "カナ");
                let metadata = &rich.binary_metadata[0];
                assert_eq!(metadata.attributes["raw_data_hex"], hex::encode(&extension));
                assert_eq!(
                    metadata.children[0].attributes["offset"],
                    canonical.len().to_string()
                );
                assert_eq!(
                    metadata.children[0].attributes["raw_data_hex"],
                    hex::encode(tail)
                );
            }
        }
        // An incomplete declared table has no established trailing boundary.
        let mut truncated = canonical.clone();
        truncated.truncate(truncated.len() - 1);
        let bytes = extended_string("漢", &truncated);
        let rich = Chunks::new(vec![&bytes])
            .string_evidence(false, false, true, Some("Workbook"), &mut budget(&limits))
            .unwrap()
            .rich_text
            .unwrap();
        assert!(rich.phonetic_runs.is_empty());
        assert!(rich.binary_metadata[0].children.is_empty());
    }

    #[test]
    fn cell8_post_text_runs_keep_verified_indices_and_unknown_extension_bytes() {
        let mut bytes = vec![3, 0, 5]; // Cell8 flags rich and extension
        bytes.extend("A😀".encode_utf16().flat_map(u16::to_le_bytes));
        bytes.extend([2, 0, 0, 0, 7, 0, 1, 0, 8, 0]);
        bytes.extend([3, 0, 0, 0, 0xa1, 0xb2, 0xc3]);
        let limits = Limits::default();
        let decoded = Chunks::new(vec![&bytes])
            .string_evidence(true, false, true, Some("Workbook"), &mut budget(&limits))
            .unwrap();
        assert!(decoded.unresolved_runs);
        assert_eq!(decoded.text, "A😀");
        let rich = decoded.rich_text.unwrap();
        assert_eq!(rich.runs[1].kind, "cell8_format_run");
        assert!(!rich.runs[1].attributes.contains_key("ifnt"));
        assert_eq!(
            (rich.runs[1].start_character, rich.runs[1].end_character),
            (1, 2)
        );
        assert_eq!(
            rich.binary_metadata[0].attributes["raw_data_hex"],
            "0000070001000800"
        );
        assert_eq!(rich.binary_metadata[1].attributes["raw_data_hex"], "a1b2c3");
        assert!(rich.phonetic_properties.is_none());
        assert!(rich.phonetic_runs.is_empty());
    }

    #[test]
    fn phonetic_and_binary_metadata_cache_clones_charge_all_retained_copies() {
        let extension = phonetic_extension("カナ", &[(0, 0, 1)]);
        let bytes = extended_string("漢", &extension);
        let limits = Limits::default();
        let mut budget = budget(&limits);
        let decoded = Chunks::new(vec![&bytes])
            .string_evidence(false, false, true, Some("Workbook"), &mut budget)
            .unwrap();
        let rich = decoded.rich_text.unwrap();
        let before = budget.text_bytes;
        let items = budget.metadata_items;
        count_rich_text(&rich, &mut budget).unwrap();
        assert_eq!(budget.text_bytes - before, before - "漢".len() as u64);
        assert_eq!(budget.metadata_items, items * 2);
        let limited = Limits {
            max_metadata_items: items,
            ..Limits::default()
        };
        let mut budget = super::tests::budget(&limited);
        count_rich_text(&rich, &mut budget).unwrap();
        assert!(count_rich_text(&rich, &mut budget).is_err());
    }

    #[test]
    fn biff_sst_rich_evidence_keeps_text_boundaries_across_continuations() {
        let limits = Limits::default();
        let header = [4, 0, 9, 3, 0]; // four UTF-16 units, wide, three runs
        let characters = [1, b'A', 0, 0x3d, 0xd8, 0, 0xde, b'B', 0];
        let runs = [0, 0, 7, 0, 1, 0, 8, 0, 3, 0, 9, 0];
        for split in 0..=runs.len() {
            let mut chunks =
                Chunks::new(vec![&header, &characters, &runs[..split], &runs[split..]]);
            let decoded = chunks
                .string_evidence(false, false, true, Some("Workbook"), &mut budget(&limits))
                .unwrap();
            assert_eq!(decoded.text, "A😀B");
            assert!(!decoded.unresolved_runs);
            assert_eq!(chunks.remaining(), 0);
            let rich = decoded.rich_text.unwrap();
            assert_eq!(
                rich.runs
                    .iter()
                    .map(|r| (r.text.as_str(), r.start_character, r.end_character))
                    .collect::<Vec<_>>(),
                [("A", 0, 1), ("😀", 1, 2), ("B", 2, 3)]
            );
            assert_eq!(
                rich.runs
                    .iter()
                    .map(|r| r.attributes["ich"].as_str())
                    .collect::<Vec<_>>(),
                ["0", "1", "3"]
            );
            assert!(
                rich.runs
                    .iter()
                    .all(|r| r.kind == "biff8_format_run" && r.text_spans.is_empty())
            );
        }
    }

    #[test]
    fn biff_sst_invalid_run_boundaries_keep_text_and_disclose_unresolved_formatting() {
        let limits = Limits::default();
        let mut bytes = vec![4, 0, 9, 2, 0];
        bytes.extend("A😀B".encode_utf16().flat_map(u16::to_le_bytes));
        bytes.extend_from_slice(&[0, 0, 7, 0, 2, 0, 8, 0]); // surrogate interior
        let mut chunks = Chunks::new(vec![&bytes]);
        let decoded = chunks
            .string_evidence(false, false, true, Some("Workbook"), &mut budget(&limits))
            .unwrap();
        assert_eq!(decoded.text, "A😀B");
        assert!(decoded.unresolved_runs);
        let rich = decoded.rich_text.as_ref().unwrap();
        assert_eq!(rich.runs[0].kind, "binary_text");
        assert_eq!(
            rich.binary_metadata[0].attributes["raw_data_hex"],
            "0000070002000800"
        );
    }

    #[test]
    fn biff_rstring_separate_and_integrated_formats_have_identical_projections() {
        let limits = Limits::default();
        let separate = [3, 0, 0, b'A', 0xe9, b'Z', 2, 0, 0, 0, 1, 0, 2, 0, 9, 0];
        let integrated = [3, 0, 8, 2, 0, b'A', 0xe9, b'Z', 0, 0, 1, 0, 2, 0, 9, 0];
        let first = rstring_evidence(&separate, Some("Workbook"), &mut budget(&limits)).unwrap();
        let second = rstring_evidence(&integrated, Some("Workbook"), &mut budget(&limits)).unwrap();
        assert_eq!(first.text, "AéZ");
        assert_eq!(first.text, second.text);
        assert_eq!(first.rich_text, second.rich_text);
        assert!(
            !first.rich_text.unwrap().runs[1]
                .attributes
                .contains_key("ifnt")
        );
    }

    #[test]
    fn biff_rich_cache_copies_account_for_all_retained_text_and_metadata() {
        let limits = Limits::default();
        let mut budget = budget(&limits);
        let decoded = rstring_evidence(
            &[1, 0, 0, b'A', 1, 0, 0, 0, 7, 0],
            Some("Workbook"),
            &mut budget,
        )
        .unwrap();
        let rich = decoded.rich_text.unwrap();
        assert_eq!(budget.metadata_items, 7);
        let before = budget.text_bytes;
        count_rich_text(&rich, &mut budget).unwrap();
        assert_eq!(budget.metadata_items, 14);
        assert_eq!(budget.text_bytes - before, before - 1); // body counted once separately
        assert!(rich_text_size(&rich).unwrap() > budget.text_bytes - before);
    }

    #[test]
    fn biff_sst_rejects_split_non_variable_headers() {
        // cch/flags, cRun, cbExtRst, and both optional fields, respectively.
        let headers: &[&[u8]] = &[
            &[1, 0, 0],
            &[1, 0, 8, 0, 0],
            &[1, 0, 4, 0, 0, 0, 0],
            &[1, 0, 12, 0, 0, 0, 0, 0, 0],
        ];
        let limits = Limits::default();
        for header in headers {
            let mut record = header.to_vec();
            record.push(b'A');
            for split in 1..header.len() {
                let mut chunks = Chunks::new(vec![&record[..split], &record[split..]]);
                let error = chunks
                    .string(false, false, true, &mut budget(&limits))
                    .unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains("header splits a record boundary")
                );
            }
        }
    }

    #[test]
    fn biff_sst_next_string_can_start_at_next_record() {
        let limits = Limits::default();
        let mut budget = budget(&limits);
        let mut chunks = Chunks::new(vec![&[1, 0, 0, b'A'], &[1, 0, 1, 0, 0xac]]);
        assert_eq!(chunks.string(false, false, true, &mut budget).unwrap(), "A");
        assert_eq!(
            chunks.string(false, false, true, &mut budget).unwrap(),
            "가"
        );
        assert_eq!(chunks.remaining(), 0);
    }

    #[test]
    fn biff_sst_character_continuation_can_follow_complete_header() {
        let limits = Limits::default();
        let mut chunks = Chunks::new(vec![&[2, 0, 0], &[1, 0, 0xac, 0x98, 0xb0]]);
        assert_eq!(
            chunks
                .string(false, false, true, &mut budget(&limits))
                .unwrap(),
            "가나"
        );
        assert_eq!(chunks.remaining(), 0);
    }

    #[test]
    fn biff_sst_continuations_keep_latin1_and_split_surrogate_pairs() {
        let limits = Limits::default();
        let mut first = vec![2, 1, 0];
        first.extend([0xe9; 255]);
        let mut chunks = Chunks::new(vec![&first, &[1, 0x3d, 0xd8], &[1, 0, 0xde], &[0, b'Z']]);
        assert_eq!(
            chunks
                .string(false, false, true, &mut budget(&limits))
                .unwrap(),
            format!("{}😀Z", "é".repeat(255))
        );
        assert_eq!(chunks.remaining(), 0);
    }

    #[test]
    fn biff_sst_variable_rich_and_extension_data_can_cross_records() {
        let limits = Limits::default();
        for parts in [
            vec![&[1, 0, 8, 1, 0, b'A', 0][..], &[0, 1, 0][..]],
            vec![&[1, 0, 4, 2, 0, 0, 0, b'A', 0x99][..], &[0x88][..]],
        ] {
            let mut chunks = Chunks::new(parts);
            assert_eq!(
                chunks
                    .string(false, false, true, &mut budget(&limits))
                    .unwrap(),
                "A"
            );
            assert_eq!(chunks.remaining(), 0);
        }
    }

    #[test]
    fn biff_rstring_uses_separate_trailing_run_table() {
        let limits = Limits::default();
        // Compressed non-ASCII characters are low Unicode bytes, not UTF-8.
        let compressed = [3, 0, 0, b'A', 0xe9, b'Z', 2, 0, 0, 0, 1, 0, 2, 0, 9, 0];
        assert_eq!(rstring(&compressed, &mut budget(&limits)).unwrap(), "AéZ");
        // A supplementary character is counted as two UTF-16 code units.
        let wide = [4, 0, 1, 0, 0xac, 0x3d, 0xd8, 0x00, 0xde, 0x98, 0xb0, 0, 0];
        assert_eq!(rstring(&wide, &mut budget(&limits)).unwrap(), "가😀나");
        assert_eq!(rstring(&[0, 0, 0, 0, 0], &mut budget(&limits)).unwrap(), "");
    }

    #[test]
    fn biff_rstring_rejects_truncated_and_extra_formatting_bytes() {
        let limits = Limits::default();
        let bytes = [1, 0, 0, b'A', 1, 0, 0, 0, 2, 0];
        for length in 0..bytes.len() {
            assert!(rstring(&bytes[..length], &mut budget(&limits)).is_err());
        }
        let mut extra = bytes.to_vec();
        extra.push(0);
        assert!(rstring(&extra, &mut budget(&limits)).is_err());
        assert!(rstring(&[1, 0, 1, 0, 0xd8, 0, 0], &mut budget(&limits)).is_err());
    }

    #[test]
    fn biff_rstring_accepts_integrated_runs_and_extension() {
        let limits = Limits::default();
        let bytes = [
            2, 0, 0x0d, 1, 0, 2, 0, 0, 0, // cch, flags, cRun, cbExtRst
            0, 0xac, 0x98, 0xb0, // two wide characters
            0, 0, 1, 0, // formatting run
            0xaa, 0xbb, // extension bytes
        ];
        assert_eq!(rstring(&bytes, &mut budget(&limits)).unwrap(), "가나");
        for length in 0..bytes.len() {
            assert!(rstring(&bytes[..length], &mut budget(&limits)).is_err());
        }
        let mut extra = bytes.to_vec();
        extra.extend_from_slice(&[0, 0]); // no separate run count in this layout
        assert!(rstring(&extra, &mut budget(&limits)).is_err());
        assert_eq!(
            rstring(&[1, 0, 8, 0, 0, b'A'], &mut budget(&limits)).unwrap(),
            "A"
        );
    }

    #[test]
    fn biff_rstring_rejects_unknown_flags_and_extra_phonetic_layout_bytes() {
        let limits = Limits::default();
        for flags in [2, 0x10, 0x80, 0x0f] {
            assert!(rstring(&[0, 0, flags, 0, 0], &mut budget(&limits)).is_err());
        }
        assert!(rstring(&[0, 0, 4, 0, 0, 0, 0, 0, 0], &mut budget(&limits)).is_err());
    }

    #[test]
    fn biff_rstring_accepts_extension_without_formatting_runs() {
        let limits = Limits::default();
        for (text, bytes) in [
            (
                "漢字",
                extended_string("漢字", &phonetic_extension("カンジ", &[(0, 0, 2)])),
            ),
            ("A", vec![1, 0, 4, 2, 0, 0, 0, b'A', 0xaa, 0xbb]),
        ] {
            let decoded = rstring_evidence(&bytes, Some("Workbook"), &mut budget(&limits)).unwrap();
            assert_eq!(decoded.text, text);
            let rich = decoded.rich_text.unwrap();
            assert!(
                rich.binary_metadata
                    .iter()
                    .any(|item| item.name == "biff8_ext_rst")
            );
            if text == "漢字" {
                assert_eq!(rich.phonetic_runs[0].text, "カンジ");
            } else {
                assert!(decoded.unresolved_runs);
                assert_eq!(rich.binary_metadata[0].attributes["raw_data_hex"], "aabb");
            }
            for length in 0..bytes.len() {
                assert!(rstring(&bytes[..length], &mut budget(&limits)).is_err());
            }
            let mut extra = bytes.clone();
            extra.extend_from_slice(&[0, 0]);
            assert!(rstring(&extra, &mut budget(&limits)).is_err());
            let small = Limits {
                max_string_bytes: 0,
                ..Limits::default()
            };
            assert!(rstring(&bytes, &mut budget(&small)).is_err());
        }
    }

    #[test]
    fn biff_rstring_obeys_decoded_text_limits() {
        let limits = Limits {
            max_string_bytes: 1,
            ..Limits::default()
        };
        assert!(rstring(&[1, 0, 0, 0xe9, 0, 0], &mut budget(&limits)).is_err());
        let limits = Limits {
            max_decoded_text_bytes: 1,
            ..Limits::default()
        };
        assert!(rstring(&[1, 0, 0, 0xe9, 0, 0], &mut budget(&limits)).is_err());
    }

    #[test]
    fn biff_label_preserves_original_writer_suffix_without_guessing_its_layout() {
        let limits = Limits::default();
        // Apache POI 51670.xls, Workbook LABEL at byte 4282, after its six-byte
        // coordinate header. The original has two bytes after declared text.
        let bytes = hex::decode("190001440061007400650020005000720069006e0074006500640020003a002000300031002f00300038002f0032003000310031000000").unwrap();
        let (text, remainder) = label(&bytes, false, &mut budget(&limits)).unwrap();
        assert_eq!(text, "Date Printed : 01/08/2011");
        assert_eq!(remainder, [0, 0]);
        assert!(simple(&bytes, false, false, &mut budget(&limits)).is_err());
        // The text count remains authoritative; arbitrary suffix bytes are
        // exposed intact, never silently interpreted as text or formatting.
        let (text, remainder) =
            label(&[1, 0, 0, b'A', 0xff, 1], false, &mut budget(&limits)).unwrap();
        assert_eq!(text, "A");
        assert_eq!(remainder, [0xff, 1]);
        assert!(label(&[2, 0, 0, b'A'], false, &mut budget(&limits)).is_err());
        assert!(label(&[1, 0, 1, 0, 0xd8], false, &mut budget(&limits)).is_err());
        assert!(label(&[1, 0, 0, 0, 0xac, 0, 0], true, &mut budget(&limits)).is_err());
    }

    #[test]
    fn biff_format_uses_complete_physical_units_and_reports_mismatched_count() {
        let limits = Limits::default();
        // Original POI 61045_govdocs1_626534.xls FORMAT at Workbook byte323,
        // after its identifier: cch=51 but exactly50 compressed units exist.
        let mut bytes = vec![51, 0, 0];
        bytes.extend_from_slice(br#"_("$"* #,##0_);_("$"* \(#,##0\);_("$"* "-"_);_(@_)"#);
        let parsed = number_format(&bytes, false, &mut budget(&limits)).unwrap();
        assert_eq!((parsed.declared_units, parsed.actual_units), (51, 50));
        assert_eq!(parsed.text, std::str::from_utf8(&bytes[3..]).unwrap());
        assert!(simple(&bytes, false, false, &mut budget(&limits)).is_err());

        // Original file's byte432 FORMAT has cch=0 and reserved flag bits set,
        // yet complete compressed format characters. Reserved bits are ignored.
        let mut bytes = vec![0, 0, 0x3a];
        bytes.extend_from_slice(br#"_("$"* #,##0.00_);_("$"* \(#,##0.00\);_("$"* "-"??_);_(@_)"#);
        let parsed = number_format(&bytes, false, &mut budget(&limits)).unwrap();
        assert_eq!((parsed.declared_units, parsed.actual_units), (0, 58));
        assert_eq!(parsed.text, std::str::from_utf8(&bytes[3..]).unwrap());

        for bytes in [
            &[0][..],
            &[0, 0][..],
            &[1, 0, 1, 0][..],
            &[1, 0, 1, 0, 0xd8][..],
        ] {
            assert!(number_format(bytes, false, &mut budget(&limits)).is_err());
        }
        assert!(number_format(&[2, 0, 0, 0, 0xac], true, &mut budget(&limits)).is_err());
        let limits = Limits {
            max_string_bytes: 1,
            ..Limits::default()
        };
        assert!(number_format(&[0, 0, 0, b'A', b'B'], false, &mut budget(&limits)).is_err());
    }

    fn cell8_extended_record(id: u16, payload: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_le_bytes().to_vec();
        bytes.extend_from_slice(&((payload.len() as u16 & 0x7fff) | 0x8000).to_le_bytes());
        bytes.extend_from_slice(&((payload.len() >> 15) as u16).to_le_bytes());
        bytes.extend_from_slice(payload);
        bytes
    }

    #[test]
    fn cell8_extended_formula_string_uses_full_u16_count_without_continue() {
        let limits = Limits::default();
        // Cell8 character counts are u16; extended physical framing carries
        // long UTF-16 text directly, including text longer than 64 KiB.
        for count in [16_383u16, 16_384, 32_767, 32_768, u16::MAX] {
            let text = "가".repeat(count as usize);
            let mut payload = count.to_le_bytes().to_vec();
            payload.push(0);
            payload.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            let bytes = cell8_extended_record(0x0207, &payload);
            let records =
                super::super::record::frame(&bytes, true, &limits, Instant::now()).unwrap();
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].header_size(), 6);
            assert_eq!(
                simple(records[0].data, true, false, &mut budget(&limits)).unwrap(),
                text
            );
        }
    }

    #[test]
    fn cell8_extended_sst_keeps_multiple_entries_and_post_text_metadata() {
        let limits = Limits::default();
        let text = "가".repeat(20_000);
        let mut payload = 2u32.to_le_bytes().repeat(2);
        payload.extend_from_slice(&20_000u16.to_le_bytes());
        payload.push(5); // Cell8 post-text rich runs and extension data.
        payload.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        payload.extend_from_slice(&[1, 0, 0, 0, 2, 0]);
        payload.extend_from_slice(&[3, 0, 0, 0, 0xaa, 0xbb, 0xcc]);
        payload.extend_from_slice(&[1, 0, 0, 0x98, 0xb0]);
        let bytes = cell8_extended_record(0x00fc, &payload);
        let records = super::super::record::frame(&bytes, true, &limits, Instant::now()).unwrap();
        let mut chunks = Chunks::new(vec![&records[0].data[8..]]);
        let mut budget = budget(&limits);
        assert_eq!(chunks.string(true, false, true, &mut budget).unwrap(), text);
        assert_eq!(chunks.string(true, false, true, &mut budget).unwrap(), "나");
        assert_eq!(chunks.remaining(), 0);
    }

    #[test]
    fn cell8_strings_never_join_separate_physical_records() {
        let limits = Limits::default();
        for rich in [false, true] {
            // These bytes would form a complete two-character Cell8 string
            // after concatenation, but Cell8 strings never continue into the next record.
            let mut chunks = Chunks::new(vec![&[2, 0, 0, 0, 0xac], &[0x98, 0xb0]]);
            let error = chunks
                .string(true, false, rich, &mut budget(&limits))
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("CONTINUE layout has not been verified")
            );
        }
    }
}
