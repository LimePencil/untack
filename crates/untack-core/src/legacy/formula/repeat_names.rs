//! Initial-catalog provenance for canonical NameX and repeated Name text.
//!
//! This is the reviewed native definition-conversion *effects* profile, not an
//! expression decoder. It does not resolve aliases or interpret definition
//! values. Controls additionally require validated operand counts and regions;
//! noncontrol definitions remain independent of RPN validity. Failure withholds text
//! requiring the initial catalog. Every physical NAME keeps its slot.

use super::super::record::Record;

const MAX_CONVERTED_BYTES: usize = 12_288;
const MAX_CONVERTED_AUXILIARY: usize = 16_384;

#[derive(Clone, Copy)]
pub(in crate::legacy) struct Catalog<'a> {
    records: &'a [Record<'a>],
    sheet_count: usize,
    definitions_allowed: bool,
}

impl<'a> Catalog<'a> {
    pub(in crate::legacy) fn new(
        records: &'a [Record<'a>],
        sheet_count: usize,
        definitions_allowed: bool,
    ) -> Self {
        Self {
            records,
            sheet_count,
            definitions_allowed,
        }
    }

    pub(super) fn target_allowed(self, index: u32, canonical: &str) -> bool {
        if !self.definitions_allowed || !(1..=65_535).contains(&index) || canonical.is_empty() {
            return false;
        }
        let Some(record) = self.records.get(index as usize - 1) else {
            return false;
        };
        let Some(envelope) = Envelope::read(record.data) else {
            return false;
        };
        if record.id != 0x0018
            || envelope.name.is_empty()
            || envelope.flags & 0x0c == 0x08
            || usize::from(envelope.scope) > self.sheet_count
        {
            return false;
        }
        if envelope.flags & 0x20 == 0 {
            return true;
        }
        // Built-in identity comes from the original UTF-16 name code, never a
        // user-defined spelling resembling the canonical _xlnm. prefix.
        let [low, high] = envelope.name else {
            return false;
        };
        let expected = match u16::from_le_bytes([*low, *high]) {
            6 => "_xlnm.Print_Area",
            7 => "_xlnm.Print_Titles",
            13 => "_xlnm._FilterDatabase",
            _ => return false,
        };
        canonical.rsplit('!').next() == Some(expected)
    }

    pub(super) fn iferror_callee(self, index: u32, canonical: &str) -> bool {
        const NAME: &[u8] = b"_xlfn.IFERROR";
        if !self.definitions_allowed
            || !(1..=65_535).contains(&index)
            || canonical.as_bytes() != NAME
        {
            return false;
        }
        let Some(record) = self.records.get(index as usize - 1) else {
            return false;
        };
        let Some((header, spelling)) = record.data.split_at_checked(15) else {
            return false;
        };
        record.id == 0x0018
            && header[..4] == [0x0b, 0, 0, NAME.len() as u8]
            && header[4..].iter().all(|byte| *byte == 0)
            && spelling
                .iter()
                .copied()
                .eq(NAME.iter().flat_map(|byte| [*byte, 0]))
    }

    /// The selected native NameX branch uses the low word and always qualifies
    /// its literal label. U+0001 can expand a definition instead, so check the
    /// physical name even when an independently supplied spelling looks usable.
    pub(super) fn namex_reference(self, index: u16, canonical: &str) -> Option<String> {
        if !self.target_allowed(u32::from(index), canonical)
            || !super::valid_name_reference(canonical, true)
        {
            return None;
        }
        let envelope = Envelope::read(self.records[usize::from(index) - 1].data)?;
        if envelope.name.get(..2) == Some(&[1, 0]) {
            return None;
        }
        if envelope.scope != 0 {
            return canonical.starts_with('\'').then(|| canonical.to_owned());
        }
        let label = canonical.strip_prefix("[0]!").unwrap_or(canonical);
        if !super::valid_name(label) || label.len().checked_add(4)? > super::MAX_EXPRESSION_BYTES {
            return None;
        }
        Some(format!("[0]!{label}"))
    }
}

struct Envelope<'a> {
    flags: u16,
    scope: u16,
    name: &'a [u8],
    tokens: &'a [u8],
    extra: &'a [u8],
}

impl<'a> Envelope<'a> {
    fn read(data: &'a [u8]) -> Option<Self> {
        let header = data.get(..15)?;
        let name_end = 15usize.checked_add(usize::from(header[3]).checked_mul(2)?)?;
        let name = data.get(15..name_end)?;
        let count = usize::from(u16::from_le_bytes([header[4], header[5]]));
        if count != 0 && header[11] != 0 {
            // Native description placement depends on settings/version. The
            // post-name interval is only established by this zero-count gate.
            return None;
        }
        let token_end = name_end.checked_add(count)?;
        let tokens = data.get(name_end..token_end)?;
        if count == 0 && header[11] != 0 {
            let description_bytes = usize::from(header[11]).checked_mul(2)?.checked_add(1)?;
            data.get(name_end..name_end.checked_add(description_bytes)?)?;
        }
        // Other optional strings and opaque tails are not formula tokens.
        Some(Self {
            flags: u16::from_le_bytes([header[0], header[1]]),
            scope: u16::from_le_bytes([header[8], header[9]]),
            name,
            tokens,
            extra: data.get(token_end..)?,
        })
    }
}

pub(in crate::legacy) fn definition_allowed_with_links(
    data: &[u8],
    mut namex_loaded: impl FnMut(u16) -> bool,
) -> bool {
    Envelope::read(data).is_some_and(|envelope| {
        profile_with_namex(
            envelope.tokens,
            &mut Input::auxiliary(envelope.extra),
            &mut namex_loaded,
            ExtendedPolicy::Reject,
        )
        .is_some()
    })
}

#[cfg(test)]
pub(super) fn definition_allowed(data: &[u8]) -> bool {
    definition_allowed_with_links(data, |_| false)
}

/// Table import uses the same converter with mode 0 and load direction 1.
/// Every global column must avoid the repair/AST path before its saved Name
/// ordinals can be projected on the initial physical NAME catalog. Locate both
/// wrappers independently of their role; unsupported auxiliary and unknown tails fail.
pub(in crate::legacy) fn table_import_allowed_with_links(
    data: &[u8],
    mut namex_loaded: impl FnMut(u16) -> bool,
) -> bool {
    let mut read = || {
        let mut input = Input {
            bytes: data,
            position: 0,
        };
        input.take(24)?;
        for _ in 0..6 {
            let units = input.dword()?;
            if units != u32::MAX {
                input.take(usize::try_from(units).ok()?.checked_mul(2)?)?;
            }
        }
        let flags = input.byte()?;
        if flags & !3 != 0 {
            return None;
        }
        for bit in [1, 2] {
            if flags & bit != 0 {
                input.byte()?; // Wrapper flags do not select converter mode.
                let count = usize::from(input.word()?);
                let tokens = input.take(count)?;
                let mut auxiliary = Input::auxiliary(&data[input.position..]);
                profile_with_namex(
                    tokens,
                    &mut auxiliary,
                    &mut namex_loaded,
                    ExtendedPolicy::StructuredErrors,
                )?;
                input.take(auxiliary.position)?;
            }
        }
        (input.position == data.len()).then_some(())
    };
    read().is_some()
}

#[cfg(test)]
fn table_import_allowed(data: &[u8]) -> bool {
    table_import_allowed_with_links(data, |_| false)
}

/// Count possible link-collection visitors without interpreting definitions.
/// This is deliberately independent of worksheet target scope/spelling rules:
/// native default sheets may exist beyond the physical saved sheet list.
/// The caller separately requires every definition to pass the profile above.
pub(in crate::legacy) fn potential_builtin_visitor(data: &[u8]) -> bool {
    Envelope::read(data).is_some_and(|envelope| {
        !envelope.tokens.is_empty()
            && envelope.flags & 0x20 != 0
            && envelope
                .name
                .get(..2)
                .is_some_and(|unit| matches!(u16::from_le_bytes([unit[0], unit[1]]), 6 | 7))
    })
}

struct Input<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Input<'a> {
    fn auxiliary(bytes: &'a [u8]) -> Self {
        // The selected read archive returns remaining record bytes. The
        // definition bridge stores that count in u16 before staging/rewinding;
        // its literal 8228 argument is not a cap on this read-mode branch.
        Self {
            bytes: &bytes[..bytes.len() & usize::from(u16::MAX)],
            position: 0,
        }
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.position.checked_add(count)?;
        let value = self.bytes.get(self.position..end)?;
        self.position = end;
        Some(value)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn word(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn dword(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn string(&mut self) -> Option<usize> {
        let characters = usize::from(self.word()?);
        let flags = self.byte()?;
        if flags & !0x0d != 0 {
            return None;
        }
        let runs = if flags & 8 != 0 {
            usize::from(self.word()?)
        } else {
            0
        };
        let extension = if flags & 4 != 0 {
            usize::try_from(self.dword()?).ok()?
        } else {
            0
        };
        let character_bytes = characters.checked_mul(if flags & 1 != 0 { 2 } else { 1 })?;
        let trailer_bytes = runs.checked_mul(4)?.checked_add(extension)?;
        self.take(character_bytes.checked_add(trailer_bytes)?)?;
        characters.checked_mul(2)?.checked_add(2)
    }

    fn memory(&mut self, converted: &mut usize) -> Option<()> {
        let count = usize::try_from(self.dword()?).ok()?;
        let bytes = count.checked_mul(16)?;
        self.take(bytes)?;
        // The load converter narrows the count to u16 and copies four u32
        // coordinates per rectangle. The auxiliary bound also prevents count
        // truncation and signed/multiplication overflow in the native path.
        *converted = converted.checked_add(bytes.checked_add(2)?)?;
        (*converted <= MAX_CONVERTED_AUXILIARY).then_some(())
    }

    fn array(&mut self, converted: &mut usize) -> Option<()> {
        let columns = u64::from(self.word()?) + 1;
        let rows = u64::from(self.dword()?) + 1;
        let values = columns.checked_mul(rows)?;
        if values > (self.bytes.len() - self.position) as u64 {
            return None;
        }
        *converted = converted.checked_add(8)?;
        for _ in 0..values {
            let width = match self.byte()? {
                kind @ (1 | 4 | 16) => {
                    self.take(8)?;
                    match kind {
                        1 => 9,
                        4 => 2,
                        _ => 5,
                    }
                }
                2 => self.string()?.checked_add(1)?,
                _ => return None,
            };
            *converted = converted.checked_add(width)?;
            if *converted > MAX_CONVERTED_AUXILIARY {
                return None;
            }
        }
        Some(())
    }
}

fn fixed_payload(opcode: u8) -> Option<usize> {
    match opcode {
        0x03..=0x16 => Some(0),
        0x1c | 0x1d => Some(1),
        0x1e => Some(2),
        0x1f => Some(8),
        0x20..=0x7f => match (opcode & 0x1f) | 0x20 {
            0x21 => Some(2),
            0x22 => Some(3),
            0x23 => Some(4),
            0x24 | 0x2a | 0x2c => Some(6),
            0x25 | 0x2b | 0x2d => Some(12),
            0x3a | 0x3c => Some(8),
            0x3b | 0x3d => Some(14),
            _ => None,
        },
        _ => None,
    }
}

/// Called only after successful text decoding and independent Name/NameX target
/// checks. NameX lookup is not re-established here; this checks conversion layout,
/// all auxiliary extents and combined memory/control fixup bounds.
pub(super) fn text_conversion_allowed(tokens: &[u8], extra: &[u8]) -> bool {
    profile_with_namex(
        tokens,
        &mut Input::auxiliary(extra),
        &mut |_| true,
        ExtendedPolicy::Reject,
    )
    .is_some()
}

/// Extended-text conversion checks layout only. Its caller independently checks
/// every name/link and text operand. NAME definitions still exclude all labels;
/// table effects admit only saved structured-reference errors, whose opaque
/// table identifier may be cleared without changing catalogs or auxiliary data.
pub(super) fn extended_text_conversion_allowed(tokens: &[u8], extra: &[u8]) -> bool {
    profile_with_namex(
        tokens,
        &mut Input::auxiliary(extra),
        &mut |_| true,
        ExtendedPolicy::ImportText,
    )
    .is_some()
}

#[cfg(test)]
fn profile(tokens: &[u8]) -> Option<usize> {
    profile_with_namex(
        tokens,
        &mut Input::auxiliary(&[]),
        &mut |_| false,
        ExtendedPolicy::Reject,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtendedPolicy {
    Reject,
    StructuredErrors,
    ImportText,
}

fn profile_with_namex(
    tokens: &[u8],
    auxiliary: &mut Input<'_>,
    namex_loaded: &mut impl FnMut(u16) -> bool,
    extended: ExtendedPolicy,
) -> Option<usize> {
    use super::repeat_controls::{Controls, Kind, Token};

    let mut input = Input {
        bytes: tokens,
        position: 0,
    };
    let mut converted = 0usize;
    let mut converted_auxiliary = 0usize;
    let mut controls = Controls::new(tokens.len());
    let mut control_allowed = true;
    let mut has_control = false;
    let mut depth = 0usize;
    let mut memory_targets = Vec::new();
    let mut reference_operators = Vec::new();
    let mut fixups = 0usize;
    while input.position < tokens.len() {
        let start = input.position;
        let opcode = input.byte()?;
        let kind = if opcode < 0x20 {
            opcode
        } else {
            (opcode & 0x1f) | 0x20
        };
        let mut control_kind = Kind::Ordinary;
        let (mut consumed, mut produced) = match kind {
            0x03..=0x11 => (2, 1),
            0x12..=0x15 => (1, 1),
            _ => (0, 1),
        };
        let width = if opcode == 0x17 {
            input.string()?.checked_add(1)?
        } else if opcode == 0x18 && extended != ExtendedPolicy::Reject {
            let mut primary = super::Reader {
                bytes: &input.bytes[input.position..],
                pos: 0,
            };
            let mut extra = super::Reader {
                bytes: &auxiliary.bytes[auxiliary.position..],
                pos: 0,
            };
            let width = if primary.bytes.first() == Some(&25) {
                super::native_import::read_structured_error(&mut primary).ok()?;
                14
            } else if extended == ExtendedPolicy::ImportText {
                super::native_import::read(&mut primary, &mut extra)
                    .ok()?
                    .converted_bytes()
            } else {
                return None;
            };
            input.take(primary.pos)?;
            auxiliary.take(extra.pos)?;
            width
        } else if matches!(opcode, 0x20 | 0x40 | 0x60) {
            input.take(7)?;
            auxiliary.array(&mut converted_auxiliary)?;
            13
        } else if opcode < 0x80 && matches!(kind, 0x26..=0x29) {
            if kind != 0x29 {
                input.take(4)?; // Cached prefix is copied, not interpreted.
            }
            let count = usize::from(input.word()?);
            let end = input.position.checked_add(count)?;
            let target = end.checked_sub(1)?;
            if count == 0 || !matches!(tokens.get(target), Some(0x0f..=0x11)) {
                return None;
            }
            // Native fixups inspect this byte. After the complete token walk,
            // require it to be an actual operator, not a matching payload byte.
            memory_targets.push(target);
            fixups = fixups.checked_add(1)?;
            if kind == 0x26 {
                auxiliary.memory(&mut converted_auxiliary)?;
            }
            produced = 0;
            input.position - start
        } else if opcode < 0x80 && matches!(kind, 0x2e | 0x2f) {
            input.take(2)?;
            // These copy unchanged with no fixup/auxiliary dispatch. The native
            // formatter skips their payload without changing the operand stack.
            produced = 0;
            3
        } else if opcode == 0x19 {
            let payload = input.take(3)?;
            let data = u16::from_le_bytes([payload[1], payload[2]]);
            produced = 0;
            let mut width = 4;
            match payload[0] {
                0x01 | 0x20 | 0x21 | 0x40 | 0x41 => {}
                0x10 => {
                    consumed = 1;
                    produced = 1;
                }
                0x02 => {
                    control_kind = Kind::If(data);
                    fixups = fixups.checked_add(1)?;
                }
                0x04 => {
                    let bytes = usize::from(data).checked_add(1)?.checked_mul(2)?;
                    control_kind = Kind::Choose {
                        count: data,
                        table: input.take(bytes)?,
                    };
                    width += bytes;
                    fixups = fixups.checked_add(usize::from(data).checked_add(1)?)?;
                }
                0x08 => {
                    control_kind = Kind::Skip(data);
                    fixups = fixups.checked_add(1)?;
                }
                _ => return None,
            }
            has_control |= matches!(payload[0], 0x02 | 0x04 | 0x08);
            // Exact markers copy unchanged. Controls additionally require the
            // shared boundary/floor/fixup proof before bypassing native repair.
            // Spacing data affects text, not catalog effects. Definitions use
            // the same converter and control fixups. Their built-in reference
            // visitor advances over the fixed payload or counted CHOOSE table
            // without following jumps or changing NAME identities.
            width
        } else if matches!(opcode, 0x39 | 0x59 | 0x79) {
            let payload = input.take(6)?;
            if !namex_loaded(u16::from_le_bytes([payload[0], payload[1]])) {
                return None;
            }
            // Successful load-side lookup copies all six bytes unchanged and
            // does not enter the repair path or inspect the NAME ordinal.
            7
        } else {
            let payload = input.take(fixed_payload(opcode)?)?;
            if matches!(kind, 0x21 | 0x22) {
                let at = usize::from(kind == 0x22);
                let id = u16::from_le_bytes([payload[at], payload[at + 1]]);
                if id > 1907 || id == 255 {
                    return None;
                }
                let arguments = if kind == 0x22 {
                    Some(usize::from(payload[0]))
                } else {
                    super::function(id)
                        .and_then(|(_, minimum, maximum)| (minimum == maximum).then_some(minimum))
                };
                if let Some(arguments) = arguments {
                    consumed = arguments;
                    control_kind = Kind::Function {
                        opcode,
                        id,
                        arguments,
                    };
                } else {
                    control_allowed = false;
                }
            }
            payload.len().checked_add(1)?
        };
        converted = converted.checked_add(width)?;
        if converted > MAX_CONVERTED_BYTES
            || fixups > 6_144
            || !memory_targets.is_empty()
                && tokens.len().checked_add(converted)? > usize::from(u16::MAX)
        {
            return None;
        }
        if matches!(opcode, 0x0f..=0x11) {
            reference_operators.push(start);
        }
        // This counts operands without rendering, resolving names, evaluating
        // values or constructing an AST. Invalid stack structure only matters
        // when controls occur; the established noncontrol effects profile is
        // deliberately independent of expression validity.
        if control_allowed {
            if let Some(after) = depth
                .checked_sub(consumed)
                .and_then(|remaining| remaining.checked_add(produced))
                .filter(|&after| after <= super::MAX_STACK)
            {
                control_allowed = controls.observe(Token {
                    start,
                    end: input.position,
                    before: depth,
                    after,
                    consumed,
                    converted_bytes: Some(width),
                    kind: control_kind,
                });
                depth = after;
            } else {
                control_allowed = false;
            }
        }
    }
    if memory_targets
        .iter()
        .any(|target| reference_operators.binary_search(target).is_err())
    {
        return None;
    }
    if has_control && (!control_allowed || depth != 1 || !controls.finish()) {
        return None;
    }
    Some(converted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table_column(flags: u8, sections: &[&[u8]]) -> Vec<u8> {
        let mut bytes = vec![0; 48];
        bytes.push(flags);
        for tokens in sections {
            bytes.push(0xa5);
            bytes.extend((tokens.len() as u16).to_le_bytes());
            bytes.extend(*tokens);
        }
        bytes
    }

    fn array_name(tokens: &[u8], extra: &[u8]) -> Vec<u8> {
        [name(tokens), extra.to_vec()].concat()
    }

    fn array_extra(values: &[Vec<u8>]) -> Vec<u8> {
        let mut extra = vec![0; 2];
        extra.extend(((values.len() - 1) as u32).to_le_bytes());
        for value in values {
            extra.extend(value);
        }
        extra
    }

    fn array_string(count: u16, flags: u8) -> Vec<u8> {
        let mut value = vec![2];
        value.extend(count.to_le_bytes());
        value.push(flags);
        if flags & 8 != 0 {
            value.extend(1u16.to_le_bytes());
        }
        if flags & 4 != 0 {
            value.extend(3u32.to_le_bytes());
        }
        value.extend(vec![
            b'x';
            usize::from(count) * if flags & 1 != 0 { 2 } else { 1 }
        ]);
        if flags & 8 != 0 {
            value.extend([0xff; 4]);
        }
        if flags & 4 != 0 {
            value.extend([0xff; 3]);
        }
        value
    }

    fn memory_tokens(class: u8, body: &[u8]) -> Vec<u8> {
        let mut tokens = vec![class];
        if class & 0x1f != 9 {
            tokens.extend([0xa5; 4]);
        }
        tokens.extend((body.len() as u16).to_le_bytes());
        tokens.extend(body);
        tokens
    }

    fn memory_extra(count: u32) -> Vec<u8> {
        [
            count.to_le_bytes().to_vec(),
            vec![0xff; count as usize * 16],
        ]
        .concat()
    }

    #[test]
    fn structured_error_table_effects_keep_fourteen_bytes_without_auxiliary_or_name_admission() {
        for flags in [0x1000u16, 0x3000, 0xffff] {
            let token = [
                vec![0x18, 25, 0xff, 0xff],
                flags.to_le_bytes().to_vec(),
                vec![0xff; 8],
            ]
            .concat();
            assert!(table_import_allowed(&table_column(3, &[&token, &token])));
            assert!(!definition_allowed(&name(&token)));
            for end in 1..token.len() {
                assert!(!table_import_allowed(&table_column(1, &[&token[..end]])));
            }
            let exact = token.repeat(877);
            assert!(table_import_allowed(&table_column(1, &[&exact])));
            let over = token.repeat(878);
            assert!(!table_import_allowed(&table_column(1, &[&over])));
        }
        for flags in [0u16, 0x2000, 0xefff] {
            let token = [
                vec![0x18, 25, 0, 0],
                flags.to_le_bytes().to_vec(),
                vec![0; 8],
            ]
            .concat();
            assert!(!table_import_allowed(&table_column(1, &[&token])));
        }
    }

    #[test]
    fn memory_catalog_effects_require_actual_reference_operator_endpoints() {
        let body = [0x24, 0, 0, 0, 0, 0, 0, 0x24, 1, 0, 0, 0, 0, 0, 0x11];
        for class in [
            0x26, 0x27, 0x28, 0x29, 0x46, 0x47, 0x48, 0x49, 0x66, 0x67, 0x68, 0x69,
        ] {
            let tokens = memory_tokens(class, &body);
            let extra = if class & 0x1f == 6 {
                memory_extra(1)
            } else {
                vec![]
            };
            assert!(definition_allowed(&array_name(&tokens, &extra)));
            for end in 1..tokens.len() {
                assert!(!definition_allowed(&array_name(&tokens[..end], &extra)));
            }
            let mut wrong = tokens.clone();
            *wrong.last_mut().unwrap() = 0x03;
            assert!(!definition_allowed(&array_name(&wrong, &extra)));
            // A matching byte inside an integer payload is not an operator.
            assert!(!definition_allowed(&array_name(
                &memory_tokens(class, &[0x1e, 0, 0x11]),
                &extra
            )));
            assert!(!definition_allowed(&array_name(
                &memory_tokens(class, &[]),
                &extra
            )));
            let mut high = tokens.clone();
            high[0] |= 0x80;
            assert!(!definition_allowed(&array_name(&high, &extra)));
            // This profile proves conversion effects, not RPN correctness.
            assert!(definition_allowed(&array_name(
                &memory_tokens(class, &[0x11]),
                &extra
            )));
        }
    }

    #[test]
    fn memory_cache_conversion_shares_auxiliary_capacity_with_arrays() {
        let tokens = memory_tokens(0x26, &[0x11]);
        let exact = memory_extra(1023); // 16370 converted bytes.
        assert!(definition_allowed(&array_name(&tokens, &exact)));
        assert!(!definition_allowed(&array_name(
            &tokens,
            &memory_extra(1024)
        )));
        for end in 0..20 {
            assert!(!definition_allowed(&array_name(
                &tokens,
                &memory_extra(1)[..end]
            )));
        }
        assert!(definition_allowed(&array_name(&tokens, &memory_extra(0))));
        assert!(!definition_allowed(&array_name(&tokens, &[0xff; 4])));
        let array = [0x20, 0, 0, 0, 0, 0, 0, 0];
        let mixed = [tokens.clone(), array.to_vec()].concat();
        // Dimensions + two empty strings add exactly fourteen converted bytes.
        let tail = array_extra(&[array_string(0, 0), array_string(0, 0)]);
        assert!(definition_allowed(&array_name(
            &mixed,
            &[exact.clone(), tail].concat()
        )));
        let over = array_extra(&[array_string(1, 0), array_string(0, 0)]);
        assert!(!definition_allowed(&array_name(
            &mixed,
            &[exact, over].concat()
        )));
    }

    #[test]
    fn memory_fixups_account_for_converted_strings_and_transient_size() {
        let mut tokens = memory_tokens(0x29, &[0x17, 0, 0, 4, 0, 0, 0, 0, 0x11]);
        // Converted size is 3 + 3 + 1 = 7. Saved must be <=65528.
        let trailer = 65528 - tokens.len();
        tokens = memory_tokens(
            0x29,
            &[
                vec![0x17, 0, 0, 4],
                (trailer as u32).to_le_bytes().to_vec(),
                vec![0; trailer],
                vec![0x11],
            ]
            .concat(),
        );
        assert_eq!(tokens.len(), 65528);
        assert!(definition_allowed(&name(&tokens)));
        tokens.insert(tokens.len() - 1, 0);
        let count = (tokens.len() - 3) as u16;
        tokens[1..3].copy_from_slice(&count.to_le_bytes());
        let trailer = (trailer + 1) as u32;
        tokens[7..11].copy_from_slice(&trailer.to_le_bytes());
        assert!(!definition_allowed(&name(&tokens)));
    }

    #[test]
    fn table_memory_imports_advance_caches_between_wrappers_and_accept_controls() {
        let body = [0x24, 0, 0, 0, 0, 0, 0, 0x24, 1, 0, 0, 0, 0, 0, 0x11];
        let tokens = memory_tokens(0x26, &body);
        let extra = memory_extra(2);
        let controlled = control_if(&[0x1e, 1, 0], &tokens);
        assert!(definition_allowed(&array_name(&controlled, &extra)));
        let mut column = table_column(1, &[&controlled]);
        column.extend(&extra);
        assert!(table_import_allowed(&column));
        column[48] = 3;
        column.extend([0xa5]);
        column.extend((tokens.len() as u16).to_le_bytes());
        column.extend(&tokens);
        column.extend(&extra);
        assert!(table_import_allowed(&column));
        column.pop();
        assert!(!table_import_allowed(&column));
    }

    #[test]
    fn copied_memory_n_tokens_are_zero_operand_controls_without_payload_interpretation() {
        for class in [0x2e, 0x2f, 0x4e, 0x4f, 0x6e, 0x6f] {
            let tokens = [class, 0xff, 0xff];
            assert!(definition_allowed(&name(&tokens)));
            assert!(!definition_allowed(&name(&control_if(
                &[0x1e, 1, 0],
                &tokens
            ))));
            let branch = [tokens.to_vec(), vec![0x1e, 7, 0]].concat();
            let controlled = control_if(&[0x1e, 1, 0], &branch);
            assert!(definition_allowed(&name(&controlled)));
            assert!(table_import_allowed(&table_column(
                3,
                &[&controlled, &controlled]
            )));
            for end in 1..3 {
                assert!(!definition_allowed(&name(&tokens[..end])));
            }
            assert!(!definition_allowed(&name(&[class | 0x80, 0xff, 0xff])));
        }
    }

    #[test]
    fn definition_arrays_require_complete_known_values_in_every_class() {
        for class in [0x20, 0x40, 0x60] {
            let token = [class, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
            for value in [vec![1; 9], vec![4; 9], vec![16; 9]]
                .into_iter()
                .chain([0, 1, 4, 5, 8, 9, 12, 13].map(|f| array_string(2, f)))
            {
                let extra = array_extra(&[value]);
                assert!(definition_allowed(&array_name(&token, &extra)));
                for end in 0..extra.len() {
                    assert!(!definition_allowed(&array_name(&token, &extra[..end])));
                }
            }
            for kind in [0, 3, 8, 0xff] {
                assert!(!definition_allowed(&array_name(
                    &token,
                    &array_extra(&[vec![kind; 9]])
                )));
            }
            assert!(!definition_allowed(&array_name(&token, &[0xff; 16])));
            assert!(!definition_allowed(&array_name(
                &token,
                &array_extra(&[array_string(0, 2)])
            )));
        }
    }

    #[test]
    fn array_conversion_checks_primary_and_auxiliary_limits_independently() {
        let token = [0x20, 0, 0, 0, 0, 0, 0, 0];
        let exact = array_extra(&[array_string(8185, 0), array_string(0, 0)]);
        assert!(definition_allowed(&array_name(&token, &exact)));
        let over = array_extra(&[array_string(8186, 0), array_string(0, 0)]);
        assert!(!definition_allowed(&array_name(&token, &over)));
        // Both arrays share the 16 KiB auxiliary buffer.
        assert!(!definition_allowed(&array_name(
            &token.repeat(2),
            &exact.repeat(2)
        )));
        let small = array_extra(&[array_string(0, 0)]);
        let mut primary = token.repeat(945);
        primary.extend([0x03; 3]); // 945 * 13 + 3 = 12288 converted bytes.
        assert!(definition_allowed(&array_name(
            &primary,
            &small.repeat(945)
        )));
        primary.push(0x03);
        assert!(!definition_allowed(&array_name(
            &primary,
            &small.repeat(945)
        )));
        // The read-side archive's literal 8228 is not an input cap.
        let large = array_extra(&vec![vec![1; 9]; 915]);
        assert!(large.len() > 8228);
        assert!(definition_allowed(&array_name(&token, &large)));
    }

    #[test]
    fn array_auxiliary_window_uses_low_word_of_remaining_record_bytes() {
        let token = [0x20, 0, 0, 0, 0, 0, 0, 0];
        let mut extra = array_extra(&[vec![1; 9]]);
        extra.resize(extra.len() + 65536, 0xff);
        assert!(definition_allowed(&array_name(&token, &extra)));
        extra.pop(); // Window now ends one byte before the complete value.
        assert!(!definition_allowed(&array_name(&token, &extra)));
        extra.resize(65536, 0xff);
        assert!(!definition_allowed(&array_name(&token, &extra)));
    }

    #[test]
    fn table_array_imports_consume_auxiliary_before_each_next_wrapper() {
        let token = [0x40, 0, 0, 0, 0, 0, 0, 0];
        let extra = array_extra(&[vec![4; 9], array_string(3, 13)]);
        let mut column = table_column(1, &[&token]);
        column.extend(&extra);
        assert!(table_import_allowed(&column));
        column[48] = 3;
        column.extend([0xa5, 8, 0]);
        column.extend(token);
        column.extend(&extra);
        assert!(table_import_allowed(&column));
        for end in 49..column.len() {
            assert!(!table_import_allowed(&column[..end]));
        }
        column.push(0);
        assert!(!table_import_allowed(&column));
    }

    #[test]
    fn definition_array_controls_keep_region_and_operand_checks() {
        let token = [0x60, 0, 0, 0, 0, 0, 0, 0];
        let extra = array_extra(&[vec![16; 9]]);
        let mut controlled = control_if(&[0x1e, 1, 0], &token);
        assert!(definition_allowed(&array_name(&controlled, &extra)));
        controlled[5] -= 1;
        assert!(!definition_allowed(&array_name(&controlled, &extra)));
    }

    #[test]
    fn table_import_profile_checks_both_wrappers_and_complete_record_extent() {
        for (flags, sections) in [
            (0, vec![]),
            (1, vec![&[0x23, 1, 0, 0, 0][..]]),
            (2, vec![&[0x1e, 1, 0][..]]),
            (3, vec![&[0x23, 1, 0, 0, 0][..], &[0x1e, 1, 0][..]]),
        ] {
            let bytes = table_column(flags, &sections);
            assert!(table_import_allowed(&bytes));
            for end in 0..bytes.len() {
                assert!(!table_import_allowed(&bytes[..end]));
            }
            let mut trailing = bytes.clone();
            trailing.push(0);
            assert!(!table_import_allowed(&trailing));
            for flag in [4, 0x80, 0xff] {
                let mut unknown = bytes.clone();
                unknown[48] |= flag;
                assert!(!table_import_allowed(&unknown));
            }
        }
        let mut null_strings = vec![0; 24];
        null_strings.extend([0xff; 24]);
        null_strings.push(0);
        assert!(table_import_allowed(&null_strings));
        assert!(table_import_allowed(&table_column(3, &[&[], &[]])));
        for bad in [
            &[0x19, 0x02, 0, 0][..],
            &[0x22, 1, 255, 0],
            &[0x21, 255, 0],
            &[0x39, 0, 0, 1, 0, 0, 0],
            &[0x20, 0, 0, 0, 0, 0, 0, 0],
            &[0x26, 0, 0, 0, 0, 0, 0],
        ] {
            for pair in [[bad, &[0x1e, 1, 0][..]], [&[0x1e, 1, 0][..], bad]] {
                assert!(!table_import_allowed(&table_column(3, &pair)));
            }
        }
    }

    #[test]
    fn table_namex_profile_checks_each_loaded_link_without_expanding_definition_support() {
        for class in [0x39, 0x59, 0x79] {
            let token = [class, 3, 0, 0, 0, 0xff, 0xff];
            let mut seen = Vec::new();
            assert!(table_import_allowed_with_links(
                &table_column(3, &[&token, &token]),
                |index| {
                    seen.push(index);
                    index == 3
                }
            ));
            assert_eq!(seen, [3, 3]);
            assert!(!table_import_allowed_with_links(
                &table_column(1, &[&token]),
                |_| false
            ));
            assert!(profile(&token).is_none());
            for end in 1..token.len() {
                assert!(!table_import_allowed_with_links(
                    &table_column(1, &[&token[..end]]),
                    |_| true
                ));
            }
        }
        let exact = [0x39, 0, 0, 1, 0, 0, 0].repeat(1755);
        assert!(table_import_allowed_with_links(
            &table_column(1, &[&exact]),
            |_| true
        ));
        let over = [0x39, 0, 0, 1, 0, 0, 0].repeat(1756);
        assert!(!table_import_allowed_with_links(
            &table_column(1, &[&over]),
            |_| true
        ));
    }

    #[test]
    fn definition_namex_checks_loaded_links_without_resolving_name_ordinals() {
        for class in [0x39, 0x59, 0x79] {
            for ordinal in [0u32, 1, 65535, u32::MAX] {
                let token = [vec![class, 7, 0], ordinal.to_le_bytes().to_vec()].concat();
                let mut seen = Vec::new();
                assert!(definition_allowed_with_links(&name(&token), |index| {
                    seen.push(index);
                    index == 7
                }));
                assert_eq!(seen, [7]);
                assert!(!definition_allowed_with_links(&name(&token), |_| false));
                let controlled = control_if(&[0x1e, 1, 0], &token);
                assert!(definition_allowed_with_links(&name(&controlled), |i| i == 7));
                for end in 1..token.len() {
                    assert!(!definition_allowed_with_links(&name(&token[..end]), |_| {
                        true
                    }));
                }
            }
        }
        for (count, allowed) in [(1755, true), (1756, false)] {
            let tokens = [0x39, 0, 0, 0xff, 0xff, 0xff, 0xff].repeat(count);
            assert_eq!(
                definition_allowed_with_links(&name(&tokens), |_| true),
                allowed
            );
        }
    }

    #[test]
    fn noncontrol_attributes_preserve_catalogs_in_tables_and_name_definitions() {
        for mask in 0..=255 {
            let allowed = matches!(mask, 0x01 | 0x10 | 0x20 | 0x21 | 0x40 | 0x41);
            for data in [0u16, 6, 7, 0xff06, 0xffff] {
                let token = [vec![0x19, mask], data.to_le_bytes().to_vec()].concat();
                assert_eq!(
                    table_import_allowed(&table_column(3, &[&token, &token])),
                    allowed
                );
                assert_eq!(definition_allowed(&name(&token)), allowed);
                for end in 1..token.len() {
                    assert!(!table_import_allowed(&table_column(1, &[&token[..end]])));
                    assert!(!definition_allowed(&name(&token[..end])));
                }
            }
        }
        let exact = [0x19, 0x10, 0, 0].repeat(3072);
        assert!(table_import_allowed(&table_column(3, &[&exact, &exact])));
        assert!(definition_allowed(&name(&exact)));
        let over = [exact, vec![0x19, 1, 0, 0]].concat();
        assert!(!table_import_allowed(&table_column(1, &[&over])));
        assert!(!definition_allowed(&name(&over)));
    }

    fn control_if(selector: &[u8], branch: &[u8]) -> Vec<u8> {
        [
            selector.to_vec(),
            vec![0x19, 2],
            ((branch.len() + 4) as u16).to_le_bytes().to_vec(),
            branch.to_vec(),
            vec![0x19, 8, 3, 0, 0x42, 2, 1, 0],
        ]
        .concat()
    }

    #[test]
    fn table_and_definition_controls_validate_floors_and_keep_namex_separate() {
        let valid = control_if(&[0x1e, 1, 0], &[0x23, 1, 0, 0, 0]);
        assert!(table_import_allowed(&table_column(3, &[&valid, &valid])));
        assert!(definition_allowed(&name(&valid)));
        for end in 4..valid.len() {
            assert!(!definition_allowed(&name(&valid[..end])));
            for pair in [[&valid[..end], &valid], [&valid, &valid[..end]]] {
                assert!(!table_import_allowed(&table_column(3, &pair)));
            }
        }
        let valid_sum = control_if(&[0x1e, 1, 0], &[0x1e, 2, 0, 0x19, 0x10, 0, 0]);
        let invalid_sum = control_if(&[0x1e, 1, 0], &[0x19, 0x10, 0, 0, 0x1e, 2, 0]);
        assert!(table_import_allowed(&table_column(1, &[&valid_sum])));
        assert!(!table_import_allowed(&table_column(1, &[&invalid_sum])));
        assert!(definition_allowed(&name(&valid_sum)));
        assert!(!definition_allowed(&name(&invalid_sum)));
        let namex = control_if(&[0x1e, 1, 0], &[0x39, 7, 0, 1, 0, 0, 0]);
        assert!(!definition_allowed(&name(&namex)));
        assert!(table_import_allowed_with_links(
            &table_column(1, &[&namex]),
            |index| index == 7
        ));
        assert!(!table_import_allowed_with_links(
            &table_column(1, &[&namex]),
            |_| false
        ));
        // Noncontrol imports remain an effects profile, not an RPN validator.
        let unknown_fixed_arity = [0x21, 1, 0];
        assert!(definition_allowed(&name(&unknown_fixed_arity)));
        assert!(!definition_allowed(&name(&control_if(
            &[0x1e, 1, 0],
            &unknown_fixed_arity,
        ))));
        assert!(table_import_allowed(&table_column(
            1,
            &[&unknown_fixed_arity]
        )));
        assert!(!table_import_allowed(&table_column(
            1,
            &[&control_if(&[0x1e, 1, 0], &unknown_fixed_arity)]
        )));
    }

    #[test]
    fn table_control_imports_bound_converted_and_transient_sizes_independently() {
        for (characters, expected) in [(6135, true), (6136, false)] {
            let tokens = control_if(&string(0, 0, 0, 0), &string(characters, 0, 0, 0));
            assert_eq!(table_import_allowed(&table_column(1, &[&tokens])), expected);
            assert_eq!(definition_allowed(&name(&tokens)), expected);
        }
        for (extension, expected) in [(65490, true), (65491, false)] {
            let tokens = control_if(&string(0, 0, 0, 0), &string(1, 4, 0, extension));
            assert_eq!(tokens.len() + 20, if expected { 65535 } else { 65536 });
            assert_eq!(table_import_allowed(&table_column(1, &[&tokens])), expected);
            assert_eq!(definition_allowed(&name(&tokens)), expected);
        }
    }

    #[test]
    fn table_import_profile_bounds_converted_bytes_per_wrapper() {
        let exact = [0x1e, 1, 0].repeat(4096);
        assert!(table_import_allowed(&table_column(3, &[&exact, &exact])));
        let over = [0x1e, 1, 0].repeat(4097);
        assert!(!table_import_allowed(&table_column(1, &[&over])));
        assert!(table_import_allowed(&table_column(
            1,
            &[&string(6142, 0, 0, 0)]
        )));
        assert!(!table_import_allowed(&table_column(
            1,
            &[&string(6143, 0, 0, 0)]
        )));
    }

    fn name(tokens: &[u8]) -> Vec<u8> {
        let mut data = vec![0; 15];
        data[3] = 1;
        data[4..6].copy_from_slice(&(tokens.len() as u16).to_le_bytes());
        data.extend_from_slice(&[b'N', 0]);
        data.extend_from_slice(tokens);
        data
    }

    fn string(characters: u16, flags: u8, runs: u16, extension: u32) -> Vec<u8> {
        let mut bytes = vec![0x17];
        bytes.extend(characters.to_le_bytes());
        bytes.push(flags);
        if flags & 8 != 0 {
            bytes.extend(runs.to_le_bytes());
        }
        if flags & 4 != 0 {
            bytes.extend(extension.to_le_bytes());
        }
        let width = if flags & 1 != 0 { 2 } else { 1 };
        bytes.extend(vec![0x19; usize::from(characters) * width]);
        if flags & 8 != 0 {
            bytes.extend(vec![0x20; usize::from(runs) * 4]);
        }
        if flags & 4 != 0 {
            bytes.extend(vec![0x39; extension as usize]);
        }
        bytes
    }

    #[test]
    fn exact_raw_classes_and_fixed_widths_are_structural_not_rpn() {
        let typed = [
            (0x21, 2),
            (0x22, 3),
            (0x23, 4),
            (0x24, 6),
            (0x25, 12),
            (0x2a, 6),
            (0x2b, 12),
            (0x2c, 6),
            (0x2d, 12),
            (0x3a, 8),
            (0x3b, 14),
            (0x3c, 8),
            (0x3d, 14),
        ];
        for (kind, width) in typed {
            for class in [0, 0x20, 0x40] {
                let mut token = vec![kind + class];
                token.extend(vec![0; width]);
                assert_eq!(profile(&token), Some(width + 1));
                token.pop();
                assert_eq!(profile(&token), None);
            }
        }
        // A forward/high/self alias is copied, not looked up by this profile.
        assert_eq!(profile(&[0x23, 0xff, 0xff, 0xff, 0xff]), Some(5));
        assert_eq!(profile(&[0x03, 0x16, 0x15]), Some(3));
        assert_eq!(profile(&[0x1d, 2]), Some(2));
        for opcode in [
            0, 1, 2, 0x18, 0x19, 0x20, 0x26, 0x27, 0x28, 0x29, 0x2e, 0x2f, 0x30, 0x31, 0x39, 0x40,
            0x60, 0x80, 0x83, 0xa3, 0xe3, 0xff,
        ] {
            assert_eq!(profile(&[opcode]), None, "{opcode:02x}");
        }
    }

    #[test]
    fn function_bounds_use_the_complete_id_without_descriptor_or_arity_checks() {
        for kind in [0x21, 0x22, 0x41, 0x42, 0x61, 0x62] {
            for id in [
                0u16, 254, 255, 256, 368, 369, 370, 1907, 1908, 0x8001, 0x80ff, 0xffff,
            ] {
                let mut token = vec![kind];
                if kind & 0x1f == 2 {
                    token.push(255);
                }
                token.extend(id.to_le_bytes());
                assert_eq!(profile(&token).is_some(), id <= 1907 && id != 255);
            }
        }
    }

    #[test]
    fn strings_consume_declared_headers_characters_and_trailers_only() {
        for flags in [0, 1, 4, 5, 8, 9, 12, 13] {
            let token = string(3, flags, 2, 5);
            assert_eq!(profile(&token), Some(9));
            for length in 0..token.len() {
                if length != 0 {
                    assert_eq!(profile(&token[..length]), None);
                }
            }
        }
        for flags in [2, 16, 0x80, 0xff] {
            assert_eq!(profile(&[0x17, 0, 0, flags]), None);
        }
        assert_eq!(profile(&[0x17, 1, 0, 4, 0xff, 0xff, 0xff, 0xff]), None);
        // 0x19/0x20/0x39 bytes in character/trailer storage are not opcodes.
        let mut valid = string(3, 13, 2, 5);
        valid.push(0x19);
        assert_eq!(profile(&valid), None);
    }

    #[test]
    fn converted_capacity_counts_expansion_not_saved_string_size() {
        assert_eq!(profile(&string(6142, 0, 0, 0)), Some(12_287));
        let mut exact = string(6142, 0, 0, 0);
        exact.push(0x03);
        assert_eq!(profile(&exact), Some(12_288));
        exact.push(0x03);
        assert_eq!(profile(&exact), None);
        assert_eq!(profile(&string(6143, 0, 0, 0)), None);
        assert_eq!(profile(&vec![0x03; 12_288]), Some(12_288));
        assert_eq!(profile(&vec![0x03; 12_289]), None);
    }

    #[test]
    fn physical_envelopes_allow_zero_definitions_and_opaque_optional_tails() {
        let mut empty = name(&[]);
        empty[11] = 2;
        assert!(!definition_allowed(&empty));
        empty.extend([0, 0x19, 0, 0x20, 0]);
        assert!(definition_allowed(&empty));
        empty.extend([0x19, 0x20, 0x39]);
        assert!(definition_allowed(&empty));
        let mut nonempty = name(&[0x1e, 1, 0]);
        nonempty[11] = 1;
        assert!(!definition_allowed(&nonempty));
        nonempty[11] = 0;
        nonempty[10] = 255;
        nonempty[12] = 255;
        nonempty[13] = 255;
        nonempty.extend([0x19, 0x20, 0x39]);
        assert!(definition_allowed(&nonempty));
        for length in 0..20 {
            let data = name(&[0x1e, 1, 0]);
            assert!(!definition_allowed(&data[..length]));
        }
    }

    #[test]
    fn target_metadata_is_separate_from_all_definition_stability() {
        let mut data = name(&[]);
        let check = |data: &[u8], index, label: &str, allowed| {
            let records = [Record {
                id: 0x18,
                offset: 0,
                header_size: 4,
                data,
            }];
            Catalog::new(&records, 1, allowed).target_allowed(index, label)
        };
        assert!(check(&data, 1, "N", true));
        assert!(!check(&data, 1, "N", false));
        let empty_label = vec![0; 15];
        assert!(definition_allowed(&empty_label));
        assert!(!check(&empty_label, 1, "N", true));
        for index in [0, 2, 65_536, 65_537, u32::MAX] {
            assert!(!check(&data, index, "N", true));
        }
        for flags in [0u16, 1, 4, 12, 0x8001, 8, 11, 907] {
            data[..2].copy_from_slice(&flags.to_le_bytes());
            assert_eq!(check(&data, 1, "N", true), flags & 0x0c != 8);
            assert!(definition_allowed(&data));
        }
        data[..2].copy_from_slice(&32u16.to_le_bytes());
        for (id, label) in [
            (6, "_xlnm.Print_Area"),
            (7, "_xlnm.Print_Titles"),
            (13, "_xlnm._FilterDatabase"),
        ] {
            data[15..17].copy_from_slice(&(id as u16).to_le_bytes());
            assert!(check(&data, 1, label, true));
            assert!(check(&data, 1, &format!("'O''Brien'!{label}"), true));
            assert!(!check(&data, 1, "_xlnm.Builtin_1", true));
        }
        data[15..17].copy_from_slice(&1u16.to_le_bytes());
        assert!(!check(&data, 1, "_xlnm.Builtin_1", true));
        data[15..17].copy_from_slice(&6u16.to_le_bytes());
        data[8..10].copy_from_slice(&2u16.to_le_bytes());
        assert!(!check(&data, 1, "_xlnm.Print_Area", true));
        assert!(definition_allowed(&data));
    }

    #[test]
    fn link_visitor_count_uses_raw_builtin_identity_and_ignores_scope() {
        let mut data = name(&[0x1e, 1, 0]);
        data[..2].copy_from_slice(&0x20u16.to_le_bytes());
        for id in [6u16, 7, 13, 1] {
            data[15..17].copy_from_slice(&id.to_le_bytes());
            for scope in [0u16, 1, 32767, 65535] {
                data[8..10].copy_from_slice(&scope.to_le_bytes());
                assert!(definition_allowed(&data));
                assert_eq!(potential_builtin_visitor(&data), matches!(id, 6 | 7));
            }
        }
        data[15..17].copy_from_slice(&6u16.to_le_bytes());
        data[..2].copy_from_slice(&0x2cu16.to_le_bytes());
        assert!(potential_builtin_visitor(&data));
        // The count concerns the first raw UTF-16 unit, not target rendering.
        data[3] = 2;
        data.splice(17..17, [0, 0]);
        assert!(potential_builtin_visitor(&data));
        data[..2].copy_from_slice(&0u16.to_le_bytes());
        assert!(!potential_builtin_visitor(&data));
        data[..2].copy_from_slice(&0x20u16.to_le_bytes());
        data[4..6].copy_from_slice(&0u16.to_le_bytes());
        assert!(!potential_builtin_visitor(&data));
        assert!(!potential_builtin_visitor(&[]));
    }
}
