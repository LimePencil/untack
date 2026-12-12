//! Bounded reconstruction of legacy postfix formulas; this never evaluates them.
//!
//! BIFF8 token IDs, argument counts and reference flags follow [MS-XLS]
//! 2.5.198 (Ptg, Ftab, RgceLoc and RgceLocRel):
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/9310c3bb-d73f-4db0-8342-28e1e0fcb68f>
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/00b5dd7d-51ca-4938-b7b7-483fe0e5933b>
//! The Cell8 row and string-count widths are corroborated by retained genuine
//! samples. Cell8 is not treated as XLSB.
//!
//! Returned spelling is reconstructed evidence, not the original formula text.
//! Unrecognized tokens/functions deliberately fail so callers can retain their
//! original bytes and cache. Formula modes keep reference origins explicit.

mod functions;
mod names;
mod native_import;
mod references;
mod repeat_controls;
mod repeat_grammar;
pub(super) mod repeat_links;
pub(super) mod repeat_names;

use functions::{command_function, function};
pub(super) use names::{dde_reference, name_case_key, name_reference, workbook_name_reference};
use names::{valid_dde_reference, valid_name, valid_name_reference};

pub(super) use references::absolute_area3d;
use references::{
    area_mode, area_mode_dialect, elf_radical, reference, reference_fields, reference_older,
};

use crate::address::CellAddress;
use std::borrow::Cow;

const MAX_TOKEN_BYTES: usize = 65_535;
const MAX_STACK: usize = 1_024;
const MAX_EXPRESSION_BYTES: usize = 1_048_576;
const MAX_ARRAY_VALUES: usize = 65_536;
const ATOM: u8 = 110;

pub(super) const NATIVE_IMPORT_ASSUMPTION: &str = "Saved extended labels are shown after the verified native import conversion to ranges or #NAME?; this is not original authored syntax or a calculated result";
pub(super) const STRUCTURED_ERROR_ASSUMPTION: &str = "A saved structured-reference error flag is rendered as #REF! after verifying the self-workbook link; no table name, range or calculation ownership is resolved";

#[derive(Clone, Copy)]
pub(super) struct FormulaContext<'a> {
    pub cell8: bool,
    pub origin: CellAddress,
    pub sheet_names: &'a [String],
    pub extern_sheets: &'a [Option<usize>],
    pub defined_names: &'a [String],
    /// Physical native NAME provenance for initial NameX/repeated Name binding.
    pub repeat_names: Option<repeat_names::Catalog<'a>>,
    /// Physical native link prefix for NameX and local 3-D repeated text.
    pub repeat_links: Option<repeat_links::Catalog<'a>>,
    /// XTI-aligned, already quoted external or local sheet-span prefixes ending in !.
    pub external_sheet_prefixes: &'a [Option<String>],
    /// True only for independently identified missing-sheet XTI endpoints.
    pub deleted_sheets: &'a [bool],
    pub external_names: Option<&'a ExternalNames>,
}

/// SUPBOOK/EXTERNNAME identities are indexed without copying each book's names
/// for every XTI. A self-SUPBOOK selects the workbook's original NAME indices.
pub(super) struct ExternalNames {
    pub xti_books: Vec<Option<usize>>,
    pub local_books: Vec<bool>,
    pub names: Vec<Vec<Option<String>>>,
    pub older: Option<OlderNameDefinitions>,
}

/// BIFF2–4 hidden names can carry absolute references instead of a printable
/// formula name. These are decoded operands, never cached cell values.
#[derive(Default)]
pub(super) struct OlderNameDefinitions {
    pub local: Vec<Option<String>>,
    pub external: Vec<Vec<Option<String>>>,
    /// Explicit chSelf entries without an EXTERNNAME table select local NAMEs.
    pub self_links: Vec<bool>,
    /// Canonical workbook indices backed by saved older virtual-path records.
    pub indexed_links: Vec<bool>,
}

pub(super) struct DecodedExpression {
    pub expression: String,
    /// RgbExtra ends before optional NAME menu/description/help strings.
    pub extra_bytes_used: usize,
    /// Canonical workbook index zero identifies self; no filename is invented.
    pub qualified_self_names: bool,
    /// Successful ordinary Cell8 A1 text in the bounded repeated-row grammar.
    /// This does not establish calculation ownership or group membership.
    pub ordinary_repeat_text: bool,
    /// Selected extended labels were rewritten by load-time operand conversion.
    /// Their derived text must be distinguished from saved authored syntax.
    pub native_import: bool,
    pub native_structured_error: bool,
    native_memory: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FormulaMode {
    Cell,
    Name,
    Shared,
    Array,
    RuleConstants,
    TableTokens,
    Rule(RuleFormulaKind),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RuleFormulaKind {
    Validation { list_formula1: bool },
}

/// DVParsedFormula has a bounded token grammar. RefN/AreaN use the independently established first target
/// cell; ordinary Ref/Area retain their stored coordinates and dollar flags.
pub(super) fn decode_rule_with_context(
    tokens: &[u8],
    extra: &[u8],
    context: &FormulaContext<'_>,
    kind: RuleFormulaKind,
) -> Result<DecodedExpression, String> {
    decode_mode(tokens, extra, context, FormulaMode::Rule(kind))
}

/// Origin-independent subset of DVParsedFormula.
/// Read tokens normally, so bytes inside string constants are never mistaken
/// for reference tokens. Relative references/names require separate scope work.
pub(super) fn decode_rule_constants(tokens: &[u8]) -> Result<String, String> {
    decode_mode(
        tokens,
        &[],
        &FormulaContext {
            cell8: false,
            origin: CellAddress::new(1, 1).unwrap(),
            sheet_names: &[],
            extern_sheets: &[],
            defined_names: &[],
            repeat_names: None,
            repeat_links: None,
            external_sheet_prefixes: &[],
            deleted_sheets: &[],
            external_names: None,
        },
        FormulaMode::RuleConstants,
    )
    .map(|decoded| decoded.expression)
}

/// Render Cell8 table tokens without binding a worksheet or formula origin.
/// Ordinary Ref/Area operands retain their stored coordinates and dollar flags alongside the
/// reference-free subset. No name/link catalog or evaluation is supplied.
#[cfg(test)]
pub(super) fn decode_native_table_tokens(tokens: &[u8], extra: &[u8]) -> Result<String, String> {
    decode_native_table_tokens_with_context(tokens, extra, None, extra.len())
        .map(|decoded| decoded.expression)
}

/// Initial catalogs are independently assessed. The remaining-record count
/// includes subsequent wrappers, which affect the native u16 staging window.
pub(super) fn decode_native_table_tokens_with_context(
    tokens: &[u8],
    extra: &[u8],
    context: Option<&FormulaContext<'_>>,
    remaining_record_bytes: usize,
) -> Result<DecodedExpression, String> {
    let default_context = FormulaContext {
        cell8: true,
        origin: CellAddress::new(1, 1).unwrap(),
        sheet_names: &[],
        extern_sheets: &[],
        defined_names: &[],
        repeat_names: None,
        repeat_links: None,
        external_sheet_prefixes: &[],
        deleted_sheets: &[],
        external_names: None,
    };
    let decoded = decode_mode(
        tokens,
        extra,
        context.unwrap_or(&default_context),
        FormulaMode::TableTokens,
    )?;
    if decoded.extra_bytes_used != extra.len() {
        return Err("unconsumed native table formula auxiliary bytes".into());
    }
    if (decoded.native_memory || decoded.native_import || decoded.native_structured_error)
        && extra.len() > (remaining_record_bytes & usize::from(u16::MAX))
    {
        return Err("native table memory auxiliary bytes exceed the staged record window".into());
    }
    Ok(decoded)
}

/// Reconstruct origin-independent NAME expressions. A relative NAME reference
/// cannot be rendered without an independently established caller origin.
/// NameParsedFormula: MS-XLS 2.5.198.21.
#[cfg(test)]
fn decode_defined_name(
    tokens: &[u8],
    cell8: bool,
    sheet_names: &[String],
    extern_sheets: &[Option<usize>],
) -> Result<String, String> {
    decode_defined_name_with_context(
        tokens,
        &[],
        &FormulaContext {
            cell8,
            origin: CellAddress::new(1, 1).unwrap(),
            sheet_names,
            extern_sheets,
            defined_names: &[],
            repeat_names: None,
            repeat_links: None,
            external_sheet_prefixes: &[],
            deleted_sheets: &[],
            external_names: None,
        },
    )
    .map(|result| result.expression)
}

pub(super) fn decode_defined_name_with_context(
    tokens: &[u8],
    extra: &[u8],
    context: &FormulaContext<'_>,
) -> Result<DecodedExpression, String> {
    decode_mode(tokens, extra, context, FormulaMode::Name)
}

pub(super) fn decode_shared_with_context(
    tokens: &[u8],
    extra: &[u8],
    context: &FormulaContext<'_>,
) -> Result<DecodedExpression, String> {
    decode_mode(tokens, extra, context, FormulaMode::Shared)
}

/// Shared text patterns observed in HanCell at repeated destinations.
#[derive(Clone, Copy)]
pub(super) struct RepeatedSharedExpression<'a>(&'a [u8]);

impl<'a> RepeatedSharedExpression<'a> {
    pub(super) fn from_group(tokens: &'a [u8], extra: &[u8]) -> Option<Self> {
        if !extra.is_empty() {
            return None;
        }
        let supported = match tokens {
            [0x42, 0, 8 | 9, 0] | [0x4c, _, _, _, _, _, _] => true,
            [0x2d, fields @ .., 0x19, 0x10, 0, 0] if fields.len() == 12 => {
                fields[9] & 0xc0 == 0xc0 && fields[11] & 0xc0 == 0xc0
            }
            _ => false,
        };
        supported.then_some(Self(tokens))
    }

    pub(super) fn render(self, destination: CellAddress) -> Option<String> {
        decode_shared_with_context(
            self.0,
            &[],
            &FormulaContext {
                cell8: true,
                origin: destination,
                sheet_names: &[],
                extern_sheets: &[],
                defined_names: &[],
                repeat_names: None,
                repeat_links: None,
                external_sheet_prefixes: &[],
                deleted_sheets: &[],
                external_names: None,
            },
        )
        .ok()
        .map(|decoded| decoded.expression)
    }
}

// Complete token shapes observed in repeated HanCell array members.
pub(super) fn repeated_array_text(tokens: &[u8], extra: &[u8]) -> bool {
    if !extra.is_empty() {
        return false;
    }
    let absolute_area =
        |fields: &[u8]| fields.len() == 12 && fields[9] & 0xc0 == 0 && fields[11] & 0xc0 == 0;
    match tokens {
        [0x25, fields @ .., 0x42, 1, 8, 0] => fields.len() == 12,
        [0x25, fields @ .., 0x19, 0x10, 0, 0]
        | [0x45, fields @ .., 0x1e, _, _, 0x05 | 0x0d]
        | [0x1e, _, _, 0x45, fields @ .., 0x06] => absolute_area(fields),
        [0x44, _, _, _, _, _, first, 0x44, _, _, _, _, _, last, 0x03] => {
            first & 0xc0 == 0 && last & 0xc0 == 0
        }
        _ => matches!(
            tokens.split_at_checked(13),
            Some(([0x65, fields @ ..], conditional))
                if absolute_area(fields) && repeated_array_if_text(conditional)
        ),
    }
}

fn repeated_array_if_text(tokens: &[u8]) -> bool {
    let [0x1e, _, _, 0x0d, 0x19, 0x02, if_low, if_high, arms @ ..] = tokens else {
        return false;
    };
    let skip_literal = |bytes: &[u8]| {
        let [0x17, low, high, 0, text @ ..] = bytes else {
            return None;
        };
        let length = usize::from(u16::from_le_bytes([*low, *high]));
        (length <= text.len()).then_some(4 + length)
    };
    let Some(first_end) = skip_literal(arms) else {
        return false;
    };
    let [0x19, 0x08, skip_low, skip_high, second @ ..] = &arms[first_end..] else {
        return false;
    };
    // AttrIf counts from its opcode to the first AttrSkip. Each AttrSkip
    // counts from the byte after its opcode to the final IF function token.
    let if_offset = usize::from(u16::from_le_bytes([*if_low, *if_high]));
    let skip_offset = usize::from(u16::from_le_bytes([*skip_low, *skip_high]));
    skip_literal(second).is_some_and(|end| {
        if_offset == 4 + first_end
            && skip_offset == 3 + end + 4
            && matches!(&second[end..], [0x19, 0x08, 3, 0, 0x42, 3, 1, 0])
    })
}

pub(super) fn decode_array_with_context(
    tokens: &[u8],
    extra: &[u8],
    context: &FormulaContext<'_>,
) -> Result<DecodedExpression, String> {
    decode_mode(tokens, extra, context, FormulaMode::Array)
}

pub(super) fn decode_with_context(
    tokens: &[u8],
    extra: &[u8],
    context: &FormulaContext<'_>,
) -> Result<DecodedExpression, String> {
    decode_mode(tokens, extra, context, FormulaMode::Cell)
}

#[cfg(test)]
pub(super) fn decode(
    tokens: &[u8],
    cell8: bool,
    origin: CellAddress,
    sheet_names: &[String],
    extern_sheets: &[Option<usize>],
    defined_names: &[String],
) -> Result<String, String> {
    decode_with_context(
        tokens,
        &[],
        &FormulaContext {
            cell8,
            origin,
            sheet_names,
            extern_sheets,
            defined_names,
            repeat_names: None,
            repeat_links: None,
            external_sheet_prefixes: &[],
            deleted_sheets: &[],
            external_names: None,
        },
    )
    .map(|result| result.expression)
}

fn decode_mode(
    tokens: &[u8],
    extra: &[u8],
    context: &FormulaContext<'_>,
    mode: FormulaMode,
) -> Result<DecodedExpression, String> {
    decode_mode_dialect(tokens, extra, context, mode, None)
}

/// BIFF2/3/4/5 have different reference, string, name and function widths.
/// Read those fields directly from the original slice; no input is rewritten.
/// OpenOffice Excel File Format §§3.3.3, 3.7–3.10.
pub(super) fn decode_older(
    tokens: &[u8],
    extra: &[u8],
    context: &FormulaContext<'_>,
    version: u8,
    defined_name: bool,
    decode_string: &mut dyn FnMut(&[u8]) -> Result<String, String>,
) -> Result<DecodedExpression, String> {
    decode_older_mode(
        tokens,
        extra,
        context,
        version,
        if defined_name {
            OlderFormulaMode::Name
        } else {
            OlderFormulaMode::Cell
        },
        decode_string,
    )
}

#[derive(Clone, Copy)]
pub(super) enum OlderFormulaMode {
    Cell,
    Name,
    Shared,
    Array,
}

pub(super) fn decode_older_mode(
    tokens: &[u8],
    extra: &[u8],
    context: &FormulaContext<'_>,
    version: u8,
    mode: OlderFormulaMode,
    decode_string: &mut dyn FnMut(&[u8]) -> Result<String, String>,
) -> Result<DecodedExpression, String> {
    if !(2..=5).contains(&version) || context.cell8 {
        return Err("invalid older formula dialect".into());
    }
    decode_mode_dialect(
        tokens,
        extra,
        context,
        match mode {
            OlderFormulaMode::Cell => FormulaMode::Cell,
            OlderFormulaMode::Name => FormulaMode::Name,
            OlderFormulaMode::Shared => FormulaMode::Shared,
            OlderFormulaMode::Array => FormulaMode::Array,
        },
        Some(OlderDialect {
            version,
            decode_string,
        }),
    )
}

struct OlderDialect<'a> {
    version: u8,
    decode_string: &'a mut dyn FnMut(&[u8]) -> Result<String, String>,
}

fn decode_mode_dialect(
    tokens: &[u8],
    extra: &[u8],
    context: &FormulaContext<'_>,
    mode: FormulaMode,
    mut older: Option<OlderDialect<'_>>,
) -> Result<DecodedExpression, String> {
    let FormulaContext {
        cell8,
        origin,
        sheet_names,
        extern_sheets,
        defined_names,
        repeat_names,
        repeat_links,
        external_sheet_prefixes,
        deleted_sheets,
        external_names,
    } = *context;
    let older_version = older.as_ref().map(|dialect| dialect.version);
    if tokens.is_empty() || tokens.len() > MAX_TOKEN_BYTES {
        return Err("formula token byte count is empty or exceeds the limit".into());
    }
    if extra.len() > MAX_TOKEN_BYTES {
        return Err("formula ancillary byte count exceeds the limit".into());
    }
    let mut reader = Reader {
        bytes: tokens,
        pos: 0,
    };
    let mut nodes = Vec::new();
    let mut stack = Vec::new();
    let mut memory_scopes = Vec::new();
    let mut sheet_scopes = Vec::new();
    let mut atom_bytes = 0;
    let mut qualified_self_names = false;
    let mut native_text = cell8
        && older_version.is_none()
        && matches!(
            mode,
            FormulaMode::Cell
                | FormulaMode::Name
                | FormulaMode::Shared
                | FormulaMode::Array
                | FormulaMode::TableTokens
        );
    let mut native_memory = false;
    let mut native_array = false;
    let mut native_import = false;
    let mut native_structured_error = false;
    let mut ordinary_repeat_only = false;
    let mut unconsumed_iferror_callees = 0usize;
    let mut controls = repeat_controls::Controls::new(tokens.len());
    let mut token_count = 0usize;
    let mut sole_area = false;
    let mut list_area3d = false;
    let mut ancillary = Reader {
        bytes: extra,
        pos: 0,
    };
    while reader.pos < tokens.len() {
        finish_memory_scopes(reader.pos, &mut memory_scopes, &stack, &mut nodes)?;
        let operand_floor = memory_scopes.last().map_or(0, |scope| scope.operand_floor);
        let offset = reader.pos;
        let stack_before = stack.len();
        let mut consumed = 0;
        let mut converted_bytes = None;
        let mut control_kind = repeat_controls::Kind::Ordinary;
        let token = reader.u8()?;
        // Operand classes change bits 5 and 6, not the underlying token layout.
        let kind = if (0x20..=0x7f).contains(&token) {
            (token & 0x1f) | 0x20
        } else {
            token
        };
        native_text &= repeat_grammar::token_allowed(kind);
        token_count += 1;
        if let Some(version @ 2..=4) = older_version
            && matches!(kind, 0x1a | 0x1b)
        {
            // Microsoft Excel 4 SDK, Binary File Format / ptgSheet and
            // ptgEndSheet. BIFF3/4 have six reserved bytes, a u16 ixals,
            // then two zero bytes. The published offsets overlap; the field
            // sizes and original records establish the sequential layout.
            let name = if kind == 0x1a { "tSheet" } else { "tEndSheet" };
            let width = match (kind, version) {
                (0x1a, 2) => 7,
                (0x1a, _) => 10,
                (_, 2) => 3,
                _ => 4,
            };
            let fields = reader
                .take(width)
                .map_err(|_| format!("truncated BIFF{version} {name} wrapper at byte {offset}"))?;
            if kind == 0x1a {
                let index_at = if version == 2 { 4 } else { 6 };
                if fields[index_at + 2..].iter().any(|byte| *byte != 0) {
                    return Err(format!("nonzero reserved BIFF{version} tSheet byte"));
                }
                let index = usize::from(
                    u16::from_le_bytes([fields[index_at], fields[index_at + 1]])
                        .checked_sub(1)
                        .ok_or_else(|| format!("zero BIFF{version} tSheet EXTERNSHEET index"))?,
                );
                if index >= external_sheet_prefixes.len() {
                    return Err(format!("unresolved BIFF{version} tSheet EXTERNSHEET index"));
                }
                if sheet_scopes.len() >= MAX_STACK {
                    return Err(format!(
                        "BIFF{version} sheet-context nesting limit exceeded"
                    ));
                }
                sheet_scopes.push(index);
            } else if sheet_scopes.pop().is_none() {
                return Err(format!("unmatched BIFF{version} tEndSheet wrapper"));
            }
            continue;
        }
        if let FormulaMode::Rule(rule) = mode {
            let list = matches!(
                rule,
                RuleFormulaKind::Validation {
                    list_formula1: true
                }
            );
            // MS-XLS 2.5.198 DVParsedFormula. A validation list alone permits a 3-D area.
            if matches!(
                kind,
                0x01 | 0x02 | 0x0f | 0x10 | 0x18 | 0x20 | 0x26 | 0x28 | 0x39 | 0x3a | 0x3c
            ) || !list && matches!(kind, 0x3b | 0x3d)
            {
                return Err("token is invalid in this rule formula grammar".into());
            }
            sole_area |= matches!(kind, 0x25 | 0x2d)
                || matches!(rule, RuleFormulaKind::Validation { .. }) && kind == 0x2b;
            list_area3d |= matches!(kind, 0x3b | 0x3d);
        }
        if mode == FormulaMode::RuleConstants
            && !matches!(kind, 0x03..=0x0e | 0x12..=0x17 | 0x19 | 0x1c..=0x1f | 0x21 | 0x22)
        {
            return Err("rule formula requires independently resolved references or scope".into());
        }
        if mode == FormulaMode::TableTokens
            && !matches!(kind, 0x03..=0x19 | 0x1c..=0x22 | 0x24..=0x2f)
            && !(kind == 0x23 && repeat_names.is_some())
            && !(matches!(kind, 0x3a..=0x3d) && repeat_links.is_some())
            && !(kind == 0x39 && repeat_names.is_some() && repeat_links.is_some())
        {
            return Err(format!(
                "token 0x{token:02x} is outside the unbound table expression subset"
            ));
        }
        if older_version.is_none()
            && mode == FormulaMode::Name
            && matches!(kind, 0x24 | 0x25 | 0x2a..=0x2d)
        {
            return Err("two-dimensional reference token is invalid in a defined name".into());
        }
        if mode == FormulaMode::Array && matches!(kind, 0x2c | 0x2d) {
            return Err("relative-offset token is invalid in an array formula".into());
        }
        // MS-XLS SharedParsedFormula 2.5.198.118 excludes these tokens. A
        // shared formula's ordinary Ref/Area operands must also be absolute.
        if mode == FormulaMode::Shared
            && matches!(kind, 0x0f..=0x11 | 0x20 | 0x26..=0x2b | 0x39..=0x3d)
        {
            return Err("token is invalid in a shared formula".into());
        }
        // Nonvariable mem expressions cannot contain names, functions, 3-D
        // references or another mem token (MS-XLS Rgce 2.5.198.104).
        if memory_scopes.last().is_some_and(|scope| !scope.variable)
            && matches!(kind, 0x21..=0x23 | 0x26..=0x29 | 0x39..=0x3d)
        {
            return Err("invalid token in a nonvariable formula memory expression".into());
        }
        let mut node = match kind {
            0x18 if cell8
                && older_version.is_none()
                && matches!(mode, FormulaMode::Cell | FormulaMode::TableTokens)
                && reader.bytes.get(reader.pos) == Some(&25)
                && reader
                    .bytes
                    .get(reader.pos + 3..reader.pos + 5)
                    .is_some_and(|flags| {
                        u16::from_le_bytes([flags[0], flags[1]]) & 0x1000 != 0
                    }) =>
            {
                let link = native_import::read_structured_error(&mut reader)?;
                // Like NameX, this branch selects a workbook, not a worksheet
                // endpoint. Missing or external links cannot imply no prefix.
                if !context
                    .repeat_links
                    .is_some_and(|catalog| catalog.name_target_allowed(link))
                {
                    return Err(
                        "native structured-reference error requires a verified self-workbook link"
                            .into(),
                    );
                }
                native_structured_error = true;
                converted_bytes = Some(14);
                atom("#REF!".into())
            }
            0x18 if cell8
                && older_version.is_none()
                && matches!(
                    mode,
                    FormulaMode::Cell
                        | FormulaMode::Name
                        | FormulaMode::Shared
                        | FormulaMode::Array
                        | FormulaMode::TableTokens
                ) =>
            {
                let operand = native_import::read(&mut reader, &mut ancillary)?;
                native_import = true;
                converted_bytes = Some(operand.converted_bytes());
                match operand {
                    native_import::Operand::NameError => atom("#NAME?".into()),
                    native_import::Operand::Area {
                        rows,
                        columns,
                        reference: is_reference,
                    } => {
                        if mode == FormulaMode::Name {
                            return Err("native imported area in a defined name has no established worksheet context".into());
                        }
                        if mode == FormulaMode::Shared && (columns[0] | columns[1]) & 0xc000 != 0 {
                            return Err(
                                "native imported area in a shared formula must be absolute".into(),
                            );
                        }
                        let mut node = typed_atom(
                            format!(
                                "{}:{}",
                                reference(rows[0], columns[0], false, true, origin)?,
                                reference(rows[1], columns[1], false, true, origin)?
                            ),
                            is_reference,
                        );
                        node.repeat_reference_operand = true;
                        node
                    }
                }
            }
            0x18 if !cell8 && older_version.is_none() => {
                if !matches!(mode, FormulaMode::Cell | FormulaMode::Array) {
                    return Err(
                        "natural-language operand is invalid in this formula context".into(),
                    );
                }
                // MS-XLS Rgce pairs PtgElfRadical with its following area as
                // one operand. Derive the saved range, never the label's value.
                elf_radical(&mut reader, origin)?
            }
            0x03..=0x11 => {
                consumed = 2;
                let right = pop_value(&mut stack, &nodes, operand_floor)?;
                let left = pop_value(&mut stack, &nodes, operand_floor)?;
                if !memory_scopes.is_empty()
                    && kind >= 0x0f
                    && !(nodes[left].reference && nodes[right].reference)
                {
                    return Err("formula memory operator requires reference operands".into());
                }
                if kind >= 0x0f
                    && let Some(scope) = memory_scopes.last_mut()
                {
                    scope.last_reference_end = reader.pos;
                }
                let (operator, precedence) = match kind {
                    0x03 => ("+", 30),
                    0x04 => ("-", 30),
                    0x05 => ("*", 40),
                    0x06 => ("/", 40),
                    0x07 => ("^", 50),
                    0x08 => ("&", 20),
                    0x09 => ("<", 10),
                    0x0a => ("<=", 10),
                    0x0b => ("=", 10),
                    0x0c => (">=", 10),
                    0x0d => (">", 10),
                    0x0e => ("<>", 10),
                    0x0f => (" ", 90),
                    0x10 => (",", 80),
                    0x11 => (":", 100),
                    _ => unreachable!(),
                };
                let repeat_reference_operand =
                    repeat_grammar::reference_operand(kind, &nodes, left, right, precedence);
                if matches!(kind, 0x0f..=0x11) {
                    if mode == FormulaMode::TableTokens && !repeat_reference_operand {
                        return Err(
                            "table reference operator requires supported reference syntax and saved grouping"
                                .into(),
                        );
                    }
                    // Ordinary decoding keeps its AST and errors. Failed
                    // repeated-text eligibility cannot be rescued later.
                    native_text &= repeat_reference_operand;
                }
                Node {
                    kind: Expr::Binary(operator, left, right),
                    precedence,
                    reference: kind >= 0x0f,
                    repeat_reference_operand,
                }
            }
            0x12..=0x15 => {
                consumed = 1;
                let child = pop_value(&mut stack, &nodes, operand_floor)?;
                let (expr, precedence) = match kind {
                    0x12 => (Expr::Prefix("+", child), 70),
                    0x13 => (Expr::Prefix("-", child), 70),
                    0x14 => (Expr::Postfix("%", child), 60),
                    0x15 => (Expr::Paren(child), ATOM),
                    _ => unreachable!(),
                };
                Node {
                    kind: expr,
                    precedence,
                    reference: kind == 0x15 && nodes[child].reference,
                    repeat_reference_operand: kind == 0x15 && nodes[child].repeat_reference_operand,
                }
            }
            0x16 => Node {
                kind: Expr::Missing,
                precedence: ATOM,
                reference: false,
                repeat_reference_operand: false,
            },
            0x17 => {
                if let Some(dialect) = &mut older {
                    let count = usize::from(reader.u8()?);
                    if dialect.version == 2 && count > 253 {
                        return Err("BIFF2 formula string exceeds 253 bytes".into());
                    }
                    let value = (dialect.decode_string)(reader.take(count)?)?;
                    let node = atom(format!("\"{}\"", value.replace('"', "\"\"")));
                    push(&mut nodes, &mut stack, &mut atom_bytes, node)?;
                    continue;
                }
                let count = if cell8 {
                    usize::from(reader.u16()?)
                } else {
                    usize::from(reader.u8()?)
                };
                let flags = reader.u8()?;
                // Cell8 formula strings may set rich/ext flags as well as
                // compressed Unicode. BIFF8 ShortXLUnicodeString accepts bit 0.
                let allowed = if cell8 { 0x0d } else { 0x01 };
                if flags & !allowed != 0 {
                    return Err(format!("unsupported formula string flags 0x{flags:02x}"));
                }
                let runs = if flags & 8 != 0 {
                    usize::from(reader.u16()?)
                } else {
                    0
                };
                let extension = if flags & 4 != 0 {
                    reader.u32()? as usize
                } else {
                    0
                };
                let text = if flags & 1 != 0 {
                    let bytes = reader.take(
                        count
                            .checked_mul(2)
                            .ok_or("formula string length overflow")?,
                    )?;
                    let utf16: Vec<u16> = bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| u16::from_le_bytes([b[0], b[1]]))
                        .collect();
                    String::from_utf16(&utf16).map_err(|_| "invalid UTF-16 formula string")?
                } else {
                    // Compressed Unicode means U+0000..U+00FF, not a code page.
                    reader
                        .take(count)?
                        .iter()
                        .map(|byte| char::from(*byte))
                        .collect()
                };
                reader.take(
                    runs.checked_mul(4)
                        .ok_or("formula rich-text length overflow")?,
                )?;
                reader.take(extension)?;
                converted_bytes = Some(
                    count
                        .checked_mul(2)
                        .and_then(|n| n.checked_add(3))
                        .ok_or("converted formula string length overflow")?,
                );
                // Native output is NUL-terminated; retain the ordinary raw
                // derivation but do not claim its full repeated display text.
                native_text &= !text.contains('\0');
                atom(format!("\"{}\"", text.replace('"', "\"\"")))
            }
            0x19 => {
                let attr = reader.u8()?;
                let data = if older_version == Some(2) {
                    u16::from(reader.u8()?)
                } else {
                    reader.u16()?
                };
                if mode == FormulaMode::TableTokens && !repeat_grammar::attribute_allowed(attr) {
                    return Err("unsupported native table attribute mask".into());
                }
                // Control masks additionally require complete, bounded regions
                // in the successful token walk; ordinary decoding stays unchanged.
                native_text &= repeat_grammar::attribute_allowed(attr);
                match attr {
                    // These are volatility, flow or display annotations. Reading
                    // every branch linearly reconstructs IF/CHOOSE argument RPN;
                    // no jump is followed and no branch or function is executed.
                    0x01 | 0x20 | 0x21 => {}
                    0x02 => {
                        control_kind = repeat_controls::Kind::If(data);
                        if usize::from(data) > reader.remaining() {
                            return Err("formula IF annotation points outside tokens".into());
                        }
                    }
                    // Genuine BIFF8/NXL also stores zero-flag skip annotations.
                    // They have the same field width and branch delimiter
                    // role as 0x08. Only the verified
                    // BIFF8 dialect accepts this spelling; no jump is followed.
                    0x00 | 0x08 if attr == 0x08 || !cell8 => {
                        control_kind = repeat_controls::Kind::Skip(data);
                        if usize::from(data) + 1 > reader.remaining() {
                            return Err("formula jump annotation points outside tokens".into());
                        }
                    }
                    0x04 => {
                        let table = reader.take(
                            (usize::from(data) + 1) * if older_version == Some(2) { 1 } else { 2 },
                        )?;
                        control_kind = repeat_controls::Kind::Choose { count: data, table };
                    }
                    0x10 => {
                        consumed = 1;
                        let child = pop_value(&mut stack, &nodes, operand_floor)?;
                        // The renderer adds grouping around a bare Union call
                        // argument; saved parentheses already supply their own.
                        let argument_allowed =
                            repeat_grammar::function_argument_allowed(&nodes[child]);
                        if mode == FormulaMode::TableTokens && !argument_allowed {
                            return Err(
                                "table union call argument requires saved parentheses".into()
                            );
                        }
                        native_text &= argument_allowed;
                        push(
                            &mut nodes,
                            &mut stack,
                            &mut atom_bytes,
                            Node {
                                kind: Expr::Function("SUM".into(), vec![child]),
                                precedence: ATOM,
                                reference: false,
                                repeat_reference_operand: false,
                            },
                        )?;
                    }
                    0x40 | 0x41 if data as u8 <= 6 => {}
                    _ => return Err(format!("unsupported formula attribute 0x{attr:02x}")),
                }
                if native_text || mode == FormulaMode::TableTokens {
                    let valid = controls.observe(repeat_controls::Token {
                        start: offset,
                        end: reader.pos,
                        before: stack_before,
                        after: stack.len(),
                        consumed,
                        converted_bytes,
                        kind: control_kind,
                    });
                    if mode == FormulaMode::TableTokens && !valid {
                        return Err(
                            "invalid native table control region or conversion bounds".into()
                        );
                    }
                    native_text &= valid;
                }
                continue;
            }
            0x1c => {
                let code = reader.u8()?;
                // The selected native mapper falls back to #N/A for 0x2b.
                native_text &= code != 0x2b;
                atom(error_text(code)?.into())
            }
            0x1d => atom(match reader.u8()? {
                0 => "FALSE".into(),
                1 => "TRUE".into(),
                _ => return Err("invalid formula Boolean constant".into()),
            }),
            0x1e => atom(reader.u16()?.to_string()),
            0x1f => {
                let value = f64::from_le_bytes(reader.take(8)?.try_into().unwrap());
                if !value.is_finite() {
                    return Err("non-finite formula numeric constant".into());
                }
                let mut node = atom(value.to_string());
                if value.is_sign_negative() {
                    node.precedence = 70;
                }
                node
            }
            0x20 => {
                if token & 0x60 == 0x20 {
                    return Err("formula array requires value or array operand class".into());
                }
                reader.take(if older_version == Some(2) { 6 } else { 7 })?;
                if cell8 {
                    converted_bytes = Some(13);
                }
                native_array |= cell8 && older_version.is_none();
                let mut array_text = true;
                let value =
                    array_constant_dialect(&mut ancillary, cell8, older.as_mut(), &mut array_text)?;
                native_text &= array_text;
                atom(value)
            }
            0x21 | 0x22 => {
                let variable_count = if kind == 0x22 {
                    Some(usize::from(reader.u8()?))
                } else {
                    None
                };
                let index = if older_version.is_some_and(|version| version <= 3) {
                    u16::from(reader.u8()?)
                } else {
                    reader.u16()?
                };
                if mode == FormulaMode::TableTokens && (index & 0x8000 != 0 || index == 0x00ff) {
                    return Err("named functions and macro commands are outside the table expression subset".into());
                }
                let fixed_iferror = mode == FormulaMode::Cell
                    && older_version.is_none()
                    && token == 0x41
                    && index == 0x01e0;
                let named_function = index == 0x00ff && kind == 0x22;
                ordinary_repeat_only |= fixed_iferror;
                native_text &=
                    fixed_iferror || named_function || repeat_grammar::function_allowed(index);
                if matches!(mode, FormulaMode::RuleConstants | FormulaMode::Rule(_))
                    && index & 0x8000 != 0
                {
                    return Err("macro commands are invalid in rule formulas".into());
                }
                // Ftab 0x00ff carries its function name as the first operand.
                // Only a directly resolved PtgName/PtgNameX is supported; never
                // reinterpret a string, reference or computed value as a name.
                // Preserve future-function prefixes such as _xlfn. verbatim.
                if named_function {
                    let count = variable_count.unwrap();
                    if !(1..=30).contains(&count) {
                        return Err("invalid named-function argument count".into());
                    }
                    if stack.len() - operand_floor < count {
                        return Err("formula operand stack underflow".into());
                    }
                    let mut arguments = stack.split_off(stack.len() - count);
                    let name_index = arguments.remove(0);
                    let (name, verified_callee) = match &nodes[name_index].kind {
                        Expr::Name(name) => (name, false),
                        Expr::IferrorCallee(name) => (name, true),
                        _ => return Err("named function requires a resolved name".into()),
                    };
                    let verified_call = verified_callee && token == 0x42 && count == 3;
                    if verified_call {
                        native_text &= arguments.iter().all(|argument| {
                            repeat_grammar::function_argument_allowed(&nodes[*argument])
                        });
                    }
                    let node = Node {
                        kind: Expr::Function(name.clone().into(), arguments),
                        precedence: ATOM,
                        reference: token & 0x60 == 0x20,
                        repeat_reference_operand: false,
                    };
                    if !verified_call {
                        native_text = false;
                        push(&mut nodes, &mut stack, &mut atom_bytes, node)?;
                        continue;
                    }
                    unconsumed_iferror_callees -= 1;
                    ordinary_repeat_only = true;
                    consumed = count;
                    control_kind = repeat_controls::Kind::Function {
                        opcode: token,
                        id: index,
                        arguments: count,
                    };
                    node
                } else {
                    // PtgFuncVar bit 15 selects Cetab (macro commands), not Ftab.
                    let entry = if kind == 0x22 && index & 0x8000 != 0 {
                        command_function(index & 0x7fff)
                    } else if fixed_iferror {
                        // HanCell writes this value-class PtgFunc in Cell8 and
                        // BIFF8. MS-XLSB 2.5.98.88 identifies its function ID.
                        Some(("IFERROR", 2, 2))
                    } else {
                        function(index)
                    };
                    let (name, minimum, maximum) = entry
                        .ok_or_else(|| format!("unsupported formula function 0x{index:04x}"))?;
                    let count = match variable_count {
                        Some(count) if (minimum..=maximum).contains(&count) => count,
                        Some(_) => return Err(format!("invalid argument count for {name}")),
                        None if minimum == maximum => minimum,
                        None => {
                            return Err(format!(
                                "variable function {name} uses a fixed-function token"
                            ));
                        }
                    };
                    // Four native descriptors have narrower minima than the reader.
                    native_text &= repeat_grammar::function_arity_allowed(index, count);
                    if mode == FormulaMode::TableTokens
                        && !repeat_grammar::function_arity_allowed(index, count)
                    {
                        return Err(format!("invalid native argument count for {name}"));
                    }
                    // Ftab GETPIVOTDATA permits two or three arguments, then
                    // complete field/item pairs through thirty (MS-XLS 2.5.198.17).
                    if index == 358 && count > 3 && count % 2 != 0 {
                        return Err(format!("invalid argument count for {name}"));
                    }
                    if stack.len() - operand_floor < count {
                        return Err("formula operand stack underflow".into());
                    }
                    consumed = count;
                    control_kind = repeat_controls::Kind::Function {
                        opcode: token,
                        id: index,
                        arguments: count,
                    };
                    let arguments = stack.split_off(stack.len() - count);
                    let arguments_allowed = arguments.iter().all(|argument| {
                        repeat_grammar::function_argument_allowed(&nodes[*argument])
                    });
                    if mode == FormulaMode::TableTokens && !arguments_allowed {
                        return Err("table union call argument requires saved parentheses".into());
                    }
                    native_text &= arguments_allowed;
                    Node {
                        kind: Expr::Function(name.into(), arguments),
                        precedence: ATOM,
                        reference: token & 0x60 == 0x20,
                        repeat_reference_operand: false,
                    }
                }
            }
            0x23 => {
                let raw_index = if let Some(version) = older_version {
                    let index = u32::from(reader.u16()?);
                    reader.take(if version == 2 {
                        5
                    } else if version < 5 {
                        8
                    } else {
                        12
                    })?;
                    index
                } else {
                    reader.u32()?
                };
                let index = raw_index.checked_sub(1).ok_or("zero formula name index")?;
                if matches!(older_version, Some(2..=4))
                    && let Some(links) = external_names
                    && let Some(definitions) = &links.older
                {
                    let sheet = sheet_scopes.last().copied();
                    let self_link = sheet.is_some_and(|s| {
                        definitions.self_links.get(s) == Some(&true)
                            && links.names.get(s).is_some_and(Vec::is_empty)
                    });
                    let definition = if let Some(sheet) = sheet.filter(|_| !self_link) {
                        definitions
                            .external
                            .get(sheet)
                            .and_then(|names| names.get(index as usize))
                    } else {
                        definitions.local.get(index as usize)
                    }
                    .and_then(Option::as_deref);
                    if let Some(definition) = definition {
                        let value = if self_link {
                            let prefix = external_sheet_prefixes[sheet.unwrap()]
                                .as_deref()
                                .ok_or("unresolved older self-name sheet")?;
                            format!("{prefix}{definition}")
                        } else {
                            definition.into()
                        };
                        push(
                            &mut nodes,
                            &mut stack,
                            &mut atom_bytes,
                            typed_atom(value, token & 0x60 == 0x20),
                        )?;
                        continue;
                    }
                    if self_link {
                        let name = defined_names
                            .get(index as usize)
                            .filter(|name| valid_name_reference(name, false))
                            .ok_or("unresolved older self-name definition")?;
                        let value = if valid_name(name) {
                            let prefix = external_sheet_prefixes[sheet.unwrap()]
                                .as_deref()
                                .ok_or("unresolved older self-name sheet")?;
                            format!("{prefix}{name}")
                        } else {
                            name.clone()
                        };
                        let node = external_name_node(&value, token, false, false)?;
                        push(&mut nodes, &mut stack, &mut atom_bytes, node)?;
                        continue;
                    }
                }
                if let Some(&sheet) = sheet_scopes.last() {
                    // The Excel 4 SDK ptgName definition selects EXTERNNAME order
                    // within the supporting document. Explicit chSelf is
                    // handled above; a missing external entry never selects
                    // an unrelated local NAME with the same ordinal.
                    let name = external_names
                        .and_then(|links| links.names.get(sheet))
                        .and_then(|names| names.get(index as usize))
                        .and_then(Option::as_deref)
                        .ok_or_else(|| {
                            format!(
                                "unresolved BIFF{} sheet-context external name",
                                older_version.unwrap()
                            )
                        })?;
                    let indexed = external_names
                        .and_then(|links| links.older.as_ref())
                        .is_some_and(|older| older.indexed_links.get(sheet) == Some(&true));
                    let node = external_name_node(name, token, false, indexed)?;
                    push(&mut nodes, &mut stack, &mut atom_bytes, node)?;
                    continue;
                }
                let name = defined_names
                    .get(index as usize)
                    .ok_or("unresolved formula defined name")?;
                if !valid_name_reference(name, cell8) {
                    return Err("unsupported formula defined-name spelling".into());
                }
                let target_allowed =
                    repeat_names.is_some_and(|catalog| catalog.target_allowed(raw_index, name));
                if mode == FormulaMode::TableTokens && !target_allowed {
                    return Err(
                        "table defined name lacks supported initial-catalog provenance".into(),
                    );
                }
                let verified_callee = native_text
                    && mode == FormulaMode::Cell
                    && token == 0x23
                    && repeat_names.is_some_and(|catalog| catalog.iferror_callee(raw_index, name));
                let kind = if verified_callee {
                    unconsumed_iferror_callees += 1;
                    Expr::IferrorCallee(name.clone())
                } else {
                    native_text &= target_allowed;
                    Expr::Name(name.clone())
                };
                qualified_self_names |= name.starts_with("[0]!");
                Node {
                    kind,
                    precedence: ATOM,
                    reference: token & 0x60 == 0x20,
                    repeat_reference_operand: false,
                }
            }
            0x24 | 0x2c => {
                if cell8
                    && kind == 0x2c
                    && !matches!(
                        mode,
                        FormulaMode::Cell
                            | FormulaMode::Shared
                            | FormulaMode::Rule(_)
                            | FormulaMode::TableTokens
                    )
                {
                    return Err("Cell8 relative-offset formula references are unsupported".into());
                }
                if older_version.is_some()
                    && kind == 0x2c
                    && !matches!(mode, FormulaMode::Shared | FormulaMode::Name)
                {
                    return Err("older relative-offset formula references require an established shared/name origin".into());
                }
                let (row, column) = reference_fields(&mut reader, cell8, older_version)?;
                // Absolute RefN carries no origin contribution. Ordinary native
                // cells still reject every relative offset axis.
                if cell8 && mode == FormulaMode::Cell && kind == 0x2c && column & 0xc000 != 0 {
                    return Err("Cell8 relative-offset formula references are unsupported".into());
                }
                if mode == FormulaMode::TableTokens && kind == 0x2c && column & 0xc000 != 0 {
                    return Err("relative table RefN requires an established formula origin".into());
                }
                if older_version.is_some() && mode == FormulaMode::Name && column & 0xc000 != 0 {
                    return Err("older defined-name relative reference has no caller origin".into());
                }
                if mode == FormulaMode::Shared && kind == 0x24 && column & 0xc000 != 0 {
                    return Err("ordinary reference in a shared formula must be absolute".into());
                }
                typed_atom(
                    if older_version.is_some() {
                        reference_older(row, column, kind == 0x2c, origin)?
                    } else {
                        reference(row, column, kind == 0x2c, cell8, origin)?
                    },
                    token & 0x60 == 0x20,
                )
            }
            0x25 | 0x2d => {
                if older_version.is_some()
                    && kind == 0x2d
                    && !matches!(mode, FormulaMode::Shared | FormulaMode::Name)
                {
                    return Err("older relative-offset formula areas require an established shared/name origin".into());
                }
                if cell8
                    && kind == 0x2d
                    && !matches!(
                        mode,
                        FormulaMode::Cell
                            | FormulaMode::Shared
                            | FormulaMode::Rule(_)
                            | FormulaMode::TableTokens
                    )
                {
                    return Err("Cell8 relative-offset formula areas are unsupported".into());
                }
                typed_atom(
                    area_mode_dialect(
                        &mut reader,
                        kind == 0x2d,
                        cell8,
                        origin,
                        mode == FormulaMode::Shared && kind == 0x25
                            || (mode == FormulaMode::TableTokens
                                || cell8 && mode == FormulaMode::Cell)
                                && kind == 0x2d
                            || older_version.is_some() && mode == FormulaMode::Name,
                        if mode == FormulaMode::TableTokens {
                            "relative table AreaN requires an established formula origin"
                        } else if cell8 && mode == FormulaMode::Cell && kind == 0x2d {
                            "Cell8 relative-offset formula areas are unsupported"
                        } else {
                            "ordinary area in a shared formula must be absolute"
                        },
                        older_version,
                    )?,
                    token & 0x60 == 0x20,
                )
            }
            0x2e | 0x2f
                if cell8
                    && older_version.is_none()
                    && matches!(
                        mode,
                        FormulaMode::Cell
                            | FormulaMode::Name
                            | FormulaMode::Shared
                            | FormulaMode::Array
                            | FormulaMode::TableTokens
                    ) =>
            {
                // These two bytes have no fixup or auxiliary data and produce
                // no operand in formula text. Do not interpret the payload as
                // a memory scope or coordinate.
                reader.take(2)?;
                native_memory = true;
                if native_text || mode == FormulaMode::TableTokens {
                    let valid = controls.observe(repeat_controls::Token {
                        start: offset,
                        end: reader.pos,
                        before: stack_before,
                        after: stack.len(),
                        consumed: 0,
                        converted_bytes: Some(3),
                        kind: repeat_controls::Kind::Ordinary,
                    });
                    if mode == FormulaMode::TableTokens && !valid {
                        return Err("invalid native table MemoryN/control boundary".into());
                    }
                    native_text &= valid;
                }
                continue;
            }
            0x26..=0x29 => {
                if older_version.is_some() && kind != 0x29 {
                    reader.take(if older_version == Some(2) { 3 } else { 4 })?;
                } else if kind == 0x27 && !cell8 {
                    error_text(reader.u8()?)?;
                    reader.take(3)?;
                } else if kind != 0x29 {
                    // This four-byte prefix is cached state carried unchanged;
                    // it is not an operand of the expression.
                    reader.take(4)?;
                }
                let count = if older_version == Some(2) {
                    usize::from(reader.u8()?)
                } else {
                    usize::from(reader.u16()?)
                };
                let end = reader.pos + count;
                let enclosing_end = memory_scopes.last().map_or(tokens.len(), |scope| scope.end);
                if count == 0 || end > enclosing_end {
                    return Err("formula memory expression points outside tokens".into());
                }
                if memory_scopes.len() >= MAX_STACK {
                    return Err("formula memory nesting limit exceeded".into());
                }
                if kind == 0x26 {
                    memory_areas_dialect(&mut ancillary, cell8, older_version.is_some())?;
                }
                memory_scopes.push(MemoryScope {
                    end,
                    operand_floor: stack.len(),
                    variable: kind == 0x29,
                    reference: token & 0x60 == 0x20,
                    last_reference_end: 0,
                });
                native_memory |= cell8 && older_version.is_none();
                if native_text || mode == FormulaMode::TableTokens {
                    let valid = controls.observe(repeat_controls::Token {
                        start: offset,
                        end: reader.pos,
                        before: stack_before,
                        after: stack.len(),
                        consumed: 0,
                        converted_bytes: None,
                        kind: repeat_controls::Kind::Ordinary,
                    });
                    if mode == FormulaMode::TableTokens && !valid {
                        return Err("invalid native table memory/control boundary".into());
                    }
                    native_text &= valid;
                }
                continue;
            }
            0x2a | 0x2b => {
                reader.take(if kind == 0x2a {
                    if cell8 {
                        6
                    } else if older_version.is_some() {
                        3
                    } else {
                        4
                    }
                } else if cell8 {
                    12
                } else if older_version.is_some() {
                    6
                } else {
                    8
                })?;
                // An invalid reference still has its saved operand class.
                // Scalar PtgErr remains distinct from reference-class RefErr.
                typed_atom("#REF!".into(), token & 0x60 == 0x20)
            }
            0x39 if cell8 => {
                if !matches!(mode, FormulaMode::Cell | FormulaMode::TableTokens) {
                    return Err("external-name token layout is unsupported for this dialect".into());
                }
                let xti = reader.u16()?;
                let ordinal = reader.u16()?;
                // The token stores six operand bytes; only the low NAME word
                // identifies a self-workbook name. Keep the upper word in raw
                // evidence without a reserved-zero rule.
                reader.take(2)?;
                let name = ordinal
                    .checked_sub(1)
                    .and_then(|index| defined_names.get(usize::from(index)))
                    .filter(|_| {
                        repeat_links.is_some_and(|catalog| catalog.name_target_allowed(xti))
                    })
                    .and_then(|name| {
                        repeat_names.and_then(|catalog| catalog.namex_reference(ordinal, name))
                    })
                    .ok_or("unresolved native self-name context or target")?;
                qualified_self_names |= name.starts_with("[0]!");
                // Literal binding does not establish Ftab255 callee semantics.
                // An Atom retains operand class and accounting but cannot pass
                // the named-function branch's Expr::Name requirement.
                typed_atom(name, token & 0x60 == 0x20)
            }
            0x39 => {
                if older_version == Some(5) {
                    let link = reader.u16()? as i16;
                    reader.take(8)?;
                    let index = usize::from(
                        reader
                            .u16()?
                            .checked_sub(1)
                            .ok_or("zero older external name index")?,
                    );
                    reader.take(12)?;
                    let book = usize::from(
                        link.unsigned_abs()
                            .checked_sub(1)
                            .ok_or("zero older EXTERNSHEET index")?,
                    );
                    let links = external_names.ok_or("unresolved older external-name table")?;
                    let name = if link < 0 && links.local_books.get(book) == Some(&true) {
                        defined_names.get(index)
                    } else if link > 0 {
                        links
                            .names
                            .get(book)
                            .and_then(|names| names.get(index))
                            .and_then(Option::as_ref)
                    } else {
                        None
                    }
                    .ok_or("unresolved older external name")?;
                    qualified_self_names |= name.starts_with("[0]!");
                    let node = external_name_node(name, token, false, false)?;
                    push(&mut nodes, &mut stack, &mut atom_bytes, node)?;
                    continue;
                }
                if older_version.is_some() {
                    return Err("external-name token layout is unsupported for this dialect".into());
                }
                let xti = usize::from(reader.u16()?);
                let name_index = reader
                    .u32()?
                    .checked_sub(1)
                    .ok_or("zero external name index")? as usize;
                let links = external_names.ok_or("unresolved formula external name")?;
                let book = links
                    .xti_books
                    .get(xti)
                    .and_then(|book| *book)
                    .ok_or("unresolved external-name supporting book")?;
                let name = if links.local_books.get(book) == Some(&true) {
                    defined_names.get(name_index)
                } else {
                    links
                        .names
                        .get(book)
                        .and_then(|names| names.get(name_index))
                        .and_then(Option::as_ref)
                }
                .ok_or("unresolved formula external name")?;
                qualified_self_names |= name.starts_with("[0]!");
                external_name_node(
                    name,
                    token,
                    cell8,
                    links.local_books.get(book) != Some(&true),
                )?
            }
            0x3a..=0x3d => {
                if let Some(version) = older_version {
                    if version != 5 {
                        return Err("3-D references require BIFF5 or later".into());
                    }
                    let link = reader.u16()? as i16;
                    reader.take(8)?;
                    let first = reader.u16()?;
                    let last = reader.u16()?;
                    let local = match kind {
                        0x3a => {
                            let (row, column) =
                                reference_fields(&mut reader, false, older_version)?;
                            if mode == FormulaMode::Name && column & 0xc000 != 0 {
                                return Err(
                                    "older defined-name relative reference has no caller origin"
                                        .into(),
                                );
                            }
                            reference(row, column, false, false, origin)?
                        }
                        0x3b => area_mode_dialect(
                            &mut reader,
                            false,
                            false,
                            origin,
                            mode == FormulaMode::Name,
                            "older defined-name relative area has no caller origin",
                            older_version,
                        )?,
                        _ => {
                            reader.take(if kind == 0x3c { 3 } else { 6 })?;
                            "#REF!".into()
                        }
                    };
                    let text = if link > 0 {
                        let prefix = external_sheet_prefixes
                            .get(link as usize - 1)
                            .and_then(Option::as_ref)
                            .ok_or("unresolved older external worksheet reference")?;
                        format!("{prefix}{local}")
                    } else if link == 0 {
                        return Err("zero older EXTERNSHEET reference".into());
                    } else if external_sheet_prefixes
                        .get(usize::from(link.unsigned_abs() - 1))
                        .and_then(Option::as_deref)
                        == Some("!")
                    {
                        format!("!{local}")
                    } else if first == 0xffff && last == 0xffff {
                        if local == "#REF!" {
                            local
                        } else {
                            format!("#REF!{local}")
                        }
                    } else {
                        if first > last {
                            return Err("invalid older 3-D sheet span".into());
                        }
                        let start = sheet_names
                            .get(usize::from(first))
                            .ok_or("unresolved older 3-D first sheet")?;
                        let end = sheet_names
                            .get(usize::from(last))
                            .ok_or("unresolved older 3-D last sheet")?;
                        let scope = if first == last {
                            start.clone()
                        } else {
                            format!("{start}:{end}")
                        };
                        format!("'{}'!{local}", scope.replace('\'', "''"))
                    };
                    let node = typed_atom(text, token & 0x60 == 0x20);
                    push(&mut nodes, &mut stack, &mut atom_bytes, node)?;
                    continue;
                }
                let saved_index = reader.u16()?;
                let index = usize::from(saved_index);
                let ordinary_sheet_reference =
                    cell8 && mode == FormulaMode::Cell && matches!(kind, 0x3a | 0x3b);
                let native_deleted_sheet = ordinary_sheet_reference
                    && repeat_links.is_some_and(|catalog| catalog.deleted_target(saved_index));
                let reverse_span = ordinary_sheet_reference
                    && repeat_links
                        .is_some_and(|catalog| catalog.reverse_span_allowed(saved_index));
                let target_allowed = reverse_span
                    || repeat_links.is_some_and(|catalog| {
                        if native_deleted_sheet {
                            catalog.deleted_target_allowed(saved_index)
                        } else {
                            catalog.target_allowed(saved_index)
                        }
                    });
                ordinary_repeat_only |= reverse_span;
                if mode == FormulaMode::TableTokens && !target_allowed {
                    return Err(
                        "native table local sheet reference lacks an eligible initial link target"
                            .into(),
                    );
                }
                native_text &= target_allowed;
                let local = match kind {
                    0x3a => {
                        let row = reader.row(cell8)?;
                        let column = reader.u16()?;
                        if mode == FormulaMode::Name && column & 0xc000 != 0 {
                            return Err(
                                "defined-name relative-coordinate references are unsupported"
                                    .into(),
                            );
                        }
                        reference(row, column, false, cell8, origin)?
                    }
                    0x3b => area_mode(
                        &mut reader,
                        false,
                        cell8,
                        origin,
                        mode == FormulaMode::Name,
                        "defined-name relative-coordinate references are unsupported",
                    )?,
                    _ => {
                        reader.take(if kind == 0x3c {
                            if cell8 { 6 } else { 4 }
                        } else if cell8 {
                            12
                        } else {
                            8
                        })?;
                        "#REF!".into()
                    }
                };
                if deleted_sheets.get(index) == Some(&true) || native_deleted_sheet {
                    typed_atom(
                        if local == "#REF!" {
                            local
                        } else {
                            format!("#REF!{local}")
                        },
                        token & 0x60 == 0x20,
                    )
                } else {
                    let prefix = if let Some(Some(prefix)) = external_sheet_prefixes.get(index) {
                        if prefix.len() > MAX_EXPRESSION_BYTES
                            || !prefix.starts_with('\'')
                            || !prefix.ends_with("'!")
                        {
                            return Err("invalid external formula sheet prefix".into());
                        }
                        prefix.clone()
                    } else {
                        let sheet = extern_sheets
                            .get(index)
                            .and_then(|index| *index)
                            .and_then(|index| sheet_names.get(index))
                            .ok_or("unresolved or external formula sheet reference")?;
                        if sheet.is_empty() || sheet.len() > MAX_EXPRESSION_BYTES {
                            return Err("invalid formula sheet name".into());
                        }
                        format!("'{}'!", sheet.replace('\'', "''"))
                    };
                    typed_atom(format!("{prefix}{local}"), token & 0x60 == 0x20)
                }
            }
            _ => {
                return Err(format!(
                    "unsupported formula token 0x{token:02x} at byte {offset}"
                ));
            }
        };
        // Ordinary 2-D leaves retain their successful coordinate checks and
        // syntax independently of saved operand class. Other typed atoms,
        // including names, errors and 3-D references, remain false.
        if matches!(kind, 0x24 | 0x25) {
            node.repeat_reference_operand = true;
        }
        let node = if let Some(&sheet) = sheet_scopes.last()
            && matches!(kind, 0x24 | 0x25 | 0x2a..=0x2d)
        {
            let prefix = external_sheet_prefixes[sheet].as_deref().ok_or_else(|| {
                format!(
                    "unresolved BIFF{} sheet-context reference",
                    older_version.unwrap()
                )
            })?;
            if prefix.len() > MAX_EXPRESSION_BYTES
                || prefix != "!" && !(prefix.starts_with('\'') && prefix.ends_with("'!"))
            {
                return Err(format!(
                    "invalid BIFF{} sheet-context prefix",
                    older_version.unwrap()
                ));
            }
            let Expr::Atom(local) = node.kind else {
                return Err(format!(
                    "invalid BIFF{} sheet-context reference operand",
                    older_version.unwrap()
                ));
            };
            typed_atom(format!("{prefix}{local}"), node.reference)
        } else {
            node
        };
        push(&mut nodes, &mut stack, &mut atom_bytes, node)?;
        if native_text || mode == FormulaMode::TableTokens {
            let valid = controls.observe(repeat_controls::Token {
                start: offset,
                end: reader.pos,
                before: stack_before,
                after: stack.len(),
                consumed,
                converted_bytes,
                kind: control_kind,
            });
            if mode == FormulaMode::TableTokens && !valid {
                return Err("invalid native table control region or conversion bounds".into());
            }
            native_text &= valid;
        }
    }
    if !sheet_scopes.is_empty() {
        return Err(format!(
            "unclosed BIFF{} tSheet wrapper",
            older_version.unwrap()
        ));
    }
    finish_memory_scopes(reader.pos, &mut memory_scopes, &stack, &mut nodes)?;
    if stack.len() != 1 || matches!(nodes[stack[0]].kind, Expr::Missing) {
        return Err(format!("formula ended with {} operands", stack.len()));
    }
    if let FormulaMode::Rule(rule) = mode {
        let list = matches!(
            rule,
            RuleFormulaKind::Validation {
                list_formula1: true
            }
        );
        if token_count == 1 && sole_area && !list {
            return Err("area cannot be the only token in this rule formula".into());
        }
        if list_area3d && token_count != 1 {
            return Err("3-D area must be the only validation-list formula token".into());
        }
    }
    let complete_controls = controls.finish();
    if mode == FormulaMode::TableTokens && !complete_controls {
        return Err("incomplete native table control region or conversion bounds".into());
    }
    let auxiliary_conversion = if native_import || native_structured_error {
        repeat_names::extended_text_conversion_allowed(tokens, extra)
    } else {
        !(native_memory || native_array && native_text && mode == FormulaMode::Cell)
            || repeat_names::text_conversion_allowed(tokens, extra)
    };
    if mode == FormulaMode::TableTokens && !auxiliary_conversion {
        return Err("native table memory conversion bounds or layout are unsupported".into());
    }
    native_text &= unconsumed_iferror_callees == 0
        && complete_controls
        && auxiliary_conversion
        && (ancillary.pos == extra.len() || mode == FormulaMode::Name);
    // HanCell reopens verify these IFERROR and reverse-span layouts in ordinary repeats.
    if (native_import || native_structured_error) && (!native_text || ordinary_repeat_only) {
        return Err("native import label requires a complete supported conversion prefix and auxiliary layout".into());
    }
    Ok(DecodedExpression {
        expression: render(&nodes, stack[0])?,
        extra_bytes_used: ancillary.pos,
        qualified_self_names,
        ordinary_repeat_text: native_text && mode == FormulaMode::Cell,
        native_import,
        native_structured_error,
        native_memory,
    })
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }
    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or("formula field length overflow")?;
        let bytes = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| format!("truncated formula field at byte {}", self.pos))?;
        self.pos = end;
        Ok(bytes)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn row(&mut self, cell8: bool) -> Result<u32, String> {
        if cell8 {
            self.u32()
        } else {
            self.u16().map(u32::from)
        }
    }
}

struct Node {
    kind: Expr,
    precedence: u8,
    // Used to validate reference operands inside bounded memory expressions.
    // Operand-class bits are distinct from relative/absolute address flags.
    reference: bool,
    // Ref/Area, eligible reference operator, or saved Paren thereof. Syntax only:
    // this is not reference class or an evaluated reference result.
    repeat_reference_operand: bool,
}
enum Expr {
    Atom(String),
    Name(String),
    IferrorCallee(String),
    Missing,
    Binary(&'static str, usize, usize),
    Prefix(&'static str, usize),
    Postfix(&'static str, usize),
    Paren(usize),
    Function(Cow<'static, str>, Vec<usize>),
}

fn atom(text: String) -> Node {
    typed_atom(text, false)
}

fn typed_atom(text: String, reference: bool) -> Node {
    Node {
        kind: Expr::Atom(text),
        precedence: ATOM,
        reference,
        repeat_reference_operand: false,
    }
}

struct MemoryScope {
    end: usize,
    operand_floor: usize,
    variable: bool,
    reference: bool,
    last_reference_end: usize,
}

fn finish_memory_scopes(
    position: usize,
    scopes: &mut Vec<MemoryScope>,
    stack: &[usize],
    nodes: &mut [Node],
) -> Result<(), String> {
    while let Some(scope) = scopes.last() {
        if position < scope.end {
            break;
        }
        if position != scope.end {
            return Err("formula memory expression ends inside a token".into());
        }
        if stack.len() != scope.operand_floor + 1 {
            return Err("formula memory expression must produce one operand".into());
        }
        let node = &mut nodes[stack[scope.operand_floor]];
        if scope.last_reference_end != scope.end
            || !matches!(node.kind, Expr::Binary(" " | "," | ":", _, _))
        {
            return Err("formula memory expression must end with a reference operator".into());
        }
        // The outer mem token determines whether this reference expression is
        // consumed as a reference or coerced to a value by the calling formula.
        node.reference = scope.reference;
        scopes.pop();
    }
    Ok(())
}

/// BIFF8 PtgExtraMem: u16 count followed by Ref8U cache entries. Cell8 instead
/// stores a u32 count and sixteen-byte entries. Native cache
/// coordinate flags remain uninterpreted; neither dialect substitutes cached
/// rectangles for the reference operands in the original RPN.
/// MS-XLS 2.5.198.61 and 2.5.198.103 require token-order ancillary consumption.
fn memory_areas_dialect(reader: &mut Reader<'_>, cell8: bool, older: bool) -> Result<(), String> {
    if cell8 {
        let count = usize::try_from(reader.u32()?)
            .map_err(|_| "formula memory area count exceeds addressable bytes")?;
        if count > reader.remaining() / 16 {
            return Err("formula memory area count exceeds available ancillary bytes".into());
        }
        reader.take(count * 16)?;
        return Ok(());
    }
    let count = usize::from(reader.u16()?);
    if count > reader.remaining() / if older { 6 } else { 8 } {
        return Err("formula memory area count exceeds available ancillary bytes".into());
    }
    for _ in 0..count {
        let first_row = reader.u16()?;
        let last_row = reader.u16()?;
        let first_column = if older {
            u16::from(reader.u8()?)
        } else {
            reader.u16()?
        };
        let last_column = if older {
            u16::from(reader.u8()?)
        } else {
            reader.u16()?
        };
        if first_row > last_row
            || first_column > last_column
            || last_column >= 256
            || older && last_row >= 16384
        {
            return Err("invalid formula memory cached area".into());
        }
    }
    Ok(())
}

fn push(
    nodes: &mut Vec<Node>,
    stack: &mut Vec<usize>,
    atom_bytes: &mut usize,
    node: Node,
) -> Result<(), String> {
    if stack.len() >= MAX_STACK {
        return Err("formula operand stack limit exceeded".into());
    }
    if let Expr::Atom(text) | Expr::Name(text) | Expr::IferrorCallee(text) = &node.kind {
        *atom_bytes = atom_bytes
            .checked_add(text.len())
            .ok_or("formula expression size limit exceeded")?;
        if *atom_bytes > MAX_EXPRESSION_BYTES {
            return Err("formula expression size limit exceeded".into());
        }
    }
    if let Expr::Function(Cow::Owned(name), _) = &node.kind {
        *atom_bytes = atom_bytes
            .checked_add(name.len())
            .ok_or("formula expression size limit exceeded")?;
        if *atom_bytes > MAX_EXPRESSION_BYTES {
            return Err("formula expression size limit exceeded".into());
        }
    }
    stack.push(nodes.len());
    nodes.push(node);
    Ok(())
}

fn pop_value(
    stack: &mut Vec<usize>,
    nodes: &[Node],
    operand_floor: usize,
) -> Result<usize, String> {
    if stack.len() <= operand_floor {
        return Err("formula operand stack underflow".into());
    }
    let index = stack.pop().ok_or("formula operand stack underflow")?;
    if matches!(nodes[index].kind, Expr::Missing) {
        return Err("missing formula argument used as an operator operand".into());
    }
    Ok(index)
}

/// Array values occur in RgbExtra in the same order as their PtgArray tokens.
/// MS-XLS 2.5.198.59/112; Cell8 dimension widths are verified against four
/// original NAME records.
fn array_constant_dialect(
    reader: &mut Reader<'_>,
    cell8: bool,
    mut older: Option<&mut OlderDialect<'_>>,
    native_text: &mut bool,
) -> Result<String, String> {
    let raw_columns = if cell8 {
        usize::from(reader.u16()?)
    } else {
        usize::from(reader.u8()?)
    };
    let columns = if older.is_some() {
        if raw_columns == 0 { 256 } else { raw_columns }
    } else {
        raw_columns + 1
    };
    let rows = (reader.row(cell8)? as usize)
        .checked_add(usize::from(older.is_none()))
        .ok_or("formula array row count overflow")?;
    let count = columns
        .checked_mul(rows)
        .ok_or("formula array dimensions overflow")?;
    if count == 0 || count > MAX_ARRAY_VALUES || count > reader.remaining() {
        return Err("formula array value count exceeds available bytes or limit".into());
    }
    let mut text = String::from("{");
    for index in 0..count {
        if index != 0 {
            text.push(if index % columns == 0 { ';' } else { ',' });
        }
        let value = match reader.u8()? {
            // SerNil is a null value, not an empty string or numeric zero. No
            // faithful Excel array-literal spelling is established for it.
            0x00 => {
                return Err(
                    "null formula array values have no verified expression spelling".into(),
                );
            }
            0x01 => {
                let value = f64::from_le_bytes(reader.take(8)?.try_into().unwrap());
                if !value.is_finite() {
                    return Err("non-finite formula array numeric constant".into());
                }
                value.to_string()
            }
            0x02 => {
                if let Some(dialect) = &mut older {
                    let count = usize::from(reader.u8()?);
                    let value = (dialect.decode_string)(reader.take(count)?)?;
                    let value = format!("\"{}\"", value.replace('"', "\"\""));
                    if text
                        .len()
                        .checked_add(value.len())
                        .is_none_or(|len| len >= MAX_EXPRESSION_BYTES)
                    {
                        return Err("formula array expression size limit exceeded".into());
                    }
                    text.push_str(&value);
                    continue;
                }
                let count = usize::from(reader.u16()?);
                if count > 255 && !cell8 {
                    return Err("formula array string exceeds BIFF8 length limit".into());
                }
                let flags = reader.u8()?;
                if flags & !0x0d != 0 {
                    return Err("unsupported formula array string flags".into());
                }
                let runs = if flags & 8 != 0 {
                    usize::from(reader.u16()?)
                } else {
                    0
                };
                let extension = if flags & 4 != 0 {
                    reader.u32()? as usize
                } else {
                    0
                };
                let value = if flags & 1 != 0 {
                    let bytes = reader.take(
                        count
                            .checked_mul(2)
                            .ok_or("formula array string length overflow")?,
                    )?;
                    let units: Vec<u16> = bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| u16::from_le_bytes([b[0], b[1]]))
                        .collect();
                    String::from_utf16(&units).map_err(|_| "invalid UTF-16 formula array string")?
                } else {
                    reader
                        .take(count)?
                        .iter()
                        .map(|byte| char::from(*byte))
                        .collect()
                };
                reader.take(
                    runs.checked_mul(4)
                        .ok_or("formula array formatting length overflow")?,
                )?;
                reader.take(extension)?;
                if cell8 && value.contains('\0') {
                    *native_text = false;
                }
                format!("\"{}\"", value.replace('"', "\"\""))
            }
            kind @ (0x04 | 0x10) => {
                let value = reader.u8()?;
                reader.take(7)?;
                if kind == 0x10 {
                    if cell8 && value == 0x2b {
                        *native_text = false;
                    }
                    error_text(value)?.into()
                } else {
                    match value {
                        0 => "FALSE".into(),
                        1 => "TRUE".into(),
                        _ => return Err("invalid formula array Boolean constant".into()),
                    }
                }
            }
            kind => return Err(format!("unsupported formula array value type 0x{kind:02x}")),
        };
        if text
            .len()
            .checked_add(value.len())
            .is_none_or(|len| len >= MAX_EXPRESSION_BYTES)
        {
            return Err("formula array expression size limit exceeded".into());
        }
        text.push_str(&value);
    }
    text.push('}');
    Ok(text)
}

fn external_name_node(
    name: &str,
    token: u8,
    cell8: bool,
    indexed_book: bool,
) -> Result<Node, String> {
    // Nonzero canonical indexes require a bound external identity: BIFF8 or
    // verified older virtual paths. Local NAME and native rules are unchanged.
    let indexed = indexed_book
        && !cell8
        && name
            .strip_prefix('[')
            .and_then(|s| s.split_once("]!"))
            .is_some_and(|(index, name)| {
                !index.is_empty()
                    && !index.starts_with('0')
                    && index.bytes().all(|b| b.is_ascii_digit())
                    && index.parse::<usize>().is_ok()
                    && valid_name(name)
            });
    let kind = if indexed || valid_name_reference(name, cell8) {
        Expr::Name(name.into())
    } else if !cell8 && valid_dde_reference(name) {
        // A DDE item is an operand, not a UDF name. Keeping it out of
        // Expr::Name prevents PtgFuncVar 255 from calling a DDE identity.
        Expr::Atom(name.into())
    } else {
        return Err("unsupported formula external-name spelling".into());
    };
    Ok(Node {
        kind,
        precedence: ATOM,
        reference: token & 0x60 == 0x20,
        repeat_reference_operand: false,
    })
}

fn error_text(code: u8) -> Result<&'static str, String> {
    match code {
        0x00 => Ok("#NULL!"),
        0x07 => Ok("#DIV/0!"),
        0x0f => Ok("#VALUE!"),
        0x17 => Ok("#REF!"),
        0x1d => Ok("#NAME?"),
        0x24 => Ok("#NUM!"),
        0x2a => Ok("#N/A"),
        0x2b => Ok("#GETTING_DATA"),
        _ => Err(format!("unknown formula error constant 0x{code:02x}")),
    }
}

// Nodes live in an arena and render with an explicit work stack. Long postfix
// chains therefore do not recurse or repeatedly copy a growing expression.
fn render(nodes: &[Node], root: usize) -> Result<String, String> {
    enum Part<'a> {
        Node(usize, u8, bool),
        Text(&'a str),
    }
    let mut work = vec![Part::Node(root, 0, false)];
    let mut output = String::new();
    while let Some(part) = work.pop() {
        match part {
            Part::Text(text) => {
                if output
                    .len()
                    .checked_add(text.len())
                    .is_none_or(|length| length > MAX_EXPRESSION_BYTES)
                {
                    return Err("formula expression size limit exceeded".into());
                }
                output.push_str(text);
            }
            Part::Node(index, parent, equal) => {
                let node = &nodes[index];
                let parentheses = node.precedence < parent || (equal && node.precedence == parent);
                if parentheses {
                    output.push('(');
                    work.push(Part::Text(")"));
                }
                match &node.kind {
                    Expr::Atom(text) | Expr::Name(text) | Expr::IferrorCallee(text) => {
                        work.push(Part::Text(text));
                    }
                    Expr::Missing => {}
                    Expr::Binary(operator, left, right) => {
                        work.push(Part::Node(*right, node.precedence, true));
                        work.push(Part::Text(operator));
                        work.push(Part::Node(*left, node.precedence, false));
                    }
                    Expr::Prefix(operator, child) => {
                        work.push(Part::Node(*child, node.precedence, true));
                        work.push(Part::Text(operator));
                    }
                    Expr::Postfix(operator, child) => {
                        work.push(Part::Text(operator));
                        work.push(Part::Node(*child, node.precedence, false));
                    }
                    Expr::Paren(child) => {
                        work.push(Part::Text(")"));
                        work.push(Part::Node(*child, 0, false));
                        work.push(Part::Text("("));
                    }
                    Expr::Function(name, arguments) => {
                        work.push(Part::Text(")"));
                        for (position, argument) in arguments.iter().enumerate().rev() {
                            // A union inside one argument needs parentheses;
                            // otherwise its comma would change function arity.
                            let union = matches!(nodes[*argument].kind, Expr::Binary(",", _, _));
                            work.push(Part::Node(*argument, if union { 81 } else { 0 }, false));
                            if position != 0 {
                                work.push(Part::Text(","));
                            }
                        }
                        work.push(Part::Text("("));
                        work.push(Part::Text(name));
                    }
                }
            }
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod repeat_ranges;

#[cfg(test)]
mod repeat_reference_operators;
