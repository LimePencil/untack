use super::super::{FormulaContext, decode_with_context};
use super::*;
use crate::address::CellAddress;

fn context() -> FormulaContext<'static> {
    FormulaContext {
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
    }
}

fn integer(value: u16) -> Vec<u8> {
    let [lo, hi] = value.to_le_bytes();
    vec![0x1e, lo, hi]
}

// Authored regions use saved token positions, independent of the production
// frame predicate. No native program or formula calculation is run.
fn region(id: u16, class: u8, condition: &[u8], branches: &[Vec<u8>]) -> Vec<u8> {
    assert!(
        (id == 1 && (1..=2).contains(&branches.len()))
            || (id == 100 && (1..=29).contains(&branches.len()))
    );
    let mut bytes = condition.to_vec();
    let start = bytes.len();
    let choose = id == 100;
    bytes.extend([0x19, if choose { 4 } else { 2 }, 0, 0]);
    if choose {
        bytes[start + 2..start + 4].copy_from_slice(&(branches.len() as u16).to_le_bytes());
        bytes.resize(bytes.len() + 2 * (branches.len() + 1), 0);
        bytes[start + 4..start + 6]
            .copy_from_slice(&(2 * (branches.len() as u16 + 1)).to_le_bytes());
    }
    let mut skips = Vec::new();
    for branch in branches {
        bytes.extend(branch);
        skips.push(bytes.len());
        bytes.extend([0x19, 8, 0, 0]);
    }
    let terminal = bytes.len();
    bytes.extend([class, branches.len() as u8 + 1]);
    bytes.extend(id.to_le_bytes());
    for (index, skip) in skips.into_iter().enumerate() {
        let offset_at = if choose {
            start + 6 + 2 * index
        } else {
            start + 2
        };
        if choose || index == 0 {
            bytes[offset_at..offset_at + 2]
                .copy_from_slice(&u16::try_from(skip - start).unwrap().to_le_bytes());
        }
        bytes[skip + 2..skip + 4]
            .copy_from_slice(&u16::try_from(terminal - skip - 1).unwrap().to_le_bytes());
    }
    bytes
}

fn check(bytes: &[u8], expression: &str, eligible: bool) {
    let decoded = decode_with_context(bytes, &[], &context()).unwrap();
    assert_eq!(decoded.expression, expression);
    assert_eq!(decoded.ordinary_repeat_text, eligible);
}

fn string(chars: usize, flags: u8, extension: usize) -> Vec<u8> {
    let mut bytes = vec![0x17];
    bytes.extend(u16::try_from(chars).unwrap().to_le_bytes());
    bytes.push(flags);
    if flags & 8 != 0 {
        bytes.extend(1u16.to_le_bytes());
    }
    if flags & 4 != 0 {
        bytes.extend(u32::try_from(extension).unwrap().to_le_bytes());
    }
    if flags & 1 != 0 {
        bytes.extend(std::iter::repeat_n([b'x', 0], chars).flatten());
    } else {
        bytes.resize(bytes.len() + chars, b'x');
    }
    // Payloads deliberately contain bytes that resemble control tokens.
    if flags & 8 != 0 {
        bytes.extend([0x19, 2, 0x19, 8]);
    }
    if flags & 4 != 0 {
        bytes.resize(bytes.len() + extension, 0x19);
    }
    bytes
}

#[test]
fn complete_regions_accept_all_variable_classes_branch_counts_and_nesting() {
    for class in [0x22, 0x42, 0x62] {
        check(
            &region(1, class, &integer(1), &[integer(2)]),
            "IF(1,2)",
            true,
        );
        check(
            &region(1, class, &[0x16], &[vec![0x16], vec![0x16]]),
            "IF(,,)",
            true,
        );
        for count in [1usize, 2, 29] {
            let branches: Vec<_> = (0..count).map(|_| integer(2)).collect();
            let expected = format!("CHOOSE(1,{})", vec!["2"; count].join(","));
            check(&region(100, class, &integer(1), &branches), &expected, true);
        }
        let inner = region(100, class, &integer(1), &[integer(2), integer(3)]);
        let condition = region(1, class, &integer(1), &[integer(2)]);
        let outer = region(1, class, &condition, &[inner, vec![0x22, 0, 8, 0]]);
        check(&outer, "IF(IF(1,2),CHOOSE(1,2,3),ROW())", true);
        let mut siblings = region(1, class, &integer(1), &[integer(2)]);
        siblings.extend(region(100, class, &integer(1), &[integer(3)]));
        siblings.push(3);
        check(&siblings, "IF(1,2)+CHOOSE(1,3)", true);
    }
}

#[test]
fn branch_reductions_cannot_consume_protected_prefix_even_if_depth_recovers() {
    let mut sum_condition = vec![0x19, 0x10, 0, 0];
    sum_condition.extend(integer(2));
    check(
        &region(1, 0x42, &integer(1), &[sum_condition]),
        "IF(SUM(1),2)",
        false,
    );
    let mut replacing_condition = integer(2);
    replacing_condition.push(3);
    replacing_condition.extend(integer(3));
    check(
        &region(1, 0x42, &integer(1), &[replacing_condition]),
        "IF(1+2,3)",
        false,
    );
    let mut valid = integer(2);
    valid.extend([0x19, 0x10, 0, 0]);
    check(
        &region(1, 0x42, &integer(1), &[valid]),
        "IF(1,SUM(2))",
        true,
    );
    let mut second = vec![0x21, 24, 0];
    second.extend(integer(3));
    check(
        &region(1, 0x42, &integer(1), &[integer(2), second]),
        "IF(1,ABS(2),3)",
        false,
    );
}

#[test]
fn saved_offsets_require_exact_owned_skip_and_terminal_boundaries() {
    let bytes = region(1, 0x42, &integer(1), &[integer(2), integer(3)]);
    check(&bytes, "IF(1,2,3)", true);
    // P=3, S1=10, S2=17, F=21. All variants still have readable RPN.
    for (at, value) in [(5, 1u16), (5, 8), (5, 10), (12, 3), (12, 9)] {
        let mut bad = bytes.clone();
        bad[at..at + 2].copy_from_slice(&value.to_le_bytes());
        check(&bad, "IF(1,2,3)", false);
    }
    let mut wrong_call = bytes.clone();
    wrong_call[23..25].copy_from_slice(&4u16.to_le_bytes());
    check(&wrong_call, "SUM(1,2,3)", false);
    let choose = region(100, 0x62, &integer(1), &[integer(2), integer(3)]);
    for (at, value) in [(7, 0u16), (7, 4), (9, 2), (9, 14), (11, 13)] {
        let mut bad = choose.clone();
        bad[at..at + 2].copy_from_slice(&value.to_le_bytes());
        check(&bad, "CHOOSE(1,2,3)", false);
    }
    let mut orphan = integer(1);
    orphan.extend([0x19, 8, 0, 0]);
    orphan.extend(integer(2));
    orphan.push(3);
    check(&orphan, "1+2", false);
}

#[test]
fn nested_regions_cannot_own_or_swallow_outer_targets() {
    let inner = region(1, 0x42, &integer(2), &[integer(3)]);
    let valid = region(1, 0x42, &integer(1), &[inner]);
    check(&valid, "IF(1,IF(2,3))", true);
    // Outer P=3; inner Skip=17, inner terminal=21, outer Skip=25.
    for target in [17u16, 18, 21, 22] {
        let mut bad = valid.clone();
        bad[5..7].copy_from_slice(&(target - 3).to_le_bytes());
        check(&bad, "IF(1,IF(2,3))", false);
    }
    let mut crossing = valid;
    // Inner Skip targets the outer terminal at29 rather than its own21.
    crossing[19..21].copy_from_slice(&11u16.to_le_bytes());
    check(&crossing, "IF(1,IF(2,3))", false);
}

#[test]
fn string_payloads_use_saved_boundaries_and_decoded_utf16_conversion_lengths() {
    for flags in [0u8, 1, 8, 9, 4, 5, 12, 13] {
        let bytes = region(1, 0x42, &string(2, flags, 7), &[string(3, flags, 11)]);
        check(&bytes, "IF(\"xx\",\"xxx\")", true);
        let start = string(2, flags, 7).len();
        let mut wrong = bytes;
        // Native converted branch string width9 is not its saved width.
        wrong[start + 2..start + 4].copy_from_slice(&13u16.to_le_bytes());
        if string(3, flags, 11).len() != 9 {
            check(&wrong, "IF(\"xx\",\"xxx\")", false);
        }
    }
}

#[test]
fn converted_cap_is_control_only_and_includes_prefix_and_suffix() {
    // One zero-char string (converted3), one control header4, branch string
    // converted3+2*n, Skip4 and function4: C=18+2*n.
    for (chars, eligible) in [(6135usize, true), (6136, false)] {
        let bytes = region(1, 0x42, &string(0, 0, 0), &[string(chars, 0, 0)]);
        assert_eq!(
            decode_with_context(&bytes, &[], &context())
                .unwrap()
                .ordinary_repeat_text,
            eligible
        );
    }
    // A two-byte Boolean condition gives C=12289, exactly one above.
    let one_above = region(1, 0x42, &[0x1d, 1], &[string(6136, 0, 0)]);
    assert!(
        !decode_with_context(&one_above, &[], &context())
            .unwrap()
            .ordinary_repeat_text
    );
    let plain = string(7000, 0, 0);
    assert!(
        decode_with_context(&plain, &[], &context())
            .unwrap()
            .ordinary_repeat_text
    );
    let mut with_prefix = plain;
    with_prefix.extend(region(1, 0x42, &integer(1), &[integer(2)]));
    with_prefix.push(8);
    assert!(
        !decode_with_context(&with_prefix, &[], &context())
            .unwrap()
            .ordinary_repeat_text
    );
    let mut with_suffix = region(1, 0x42, &integer(1), &[integer(2)]);
    with_suffix.extend(string(7000, 0, 0));
    with_suffix.push(8);
    assert!(
        !decode_with_context(&with_suffix, &[], &context())
            .unwrap()
            .ordinary_repeat_text
    );
}

#[test]
fn transient_saved_plus_converted_bound_keeps_long_saved_payloads_when_safe() {
    // Compressed condition grows; rich/ext branch shrinks. C=220. Saved
    // length=131+extension, so S+C=351+extension. The inequality is inclusive.
    for (extension, eligible) in [(65_184usize, true), (65_185, false), (20_000, true)] {
        let bytes = region(1, 0x42, &string(100, 0, 0), &[string(1, 12, extension)]);
        assert_eq!(bytes.len(), 131 + extension);
        assert!(bytes.len() > MAX_CONVERTED_BYTES);
        let decoded = decode_with_context(&bytes, &[], &context()).unwrap();
        assert_eq!(decoded.ordinary_repeat_text, eligible);
    }
}

#[test]
fn empty_extra_missing_and_padded_branch_delimiters_remain_ineligible() {
    let mut empty = integer(0);
    empty.extend(region(1, 0x42, &integer(1), &[vec![]]));
    check(&empty, "IF(0,1)", false);
    let complete = region(1, 0x42, &integer(1), &[integer(2), integer(3)]);
    let mut missing = complete.clone();
    missing.drain(10..14);
    check(&missing, "IF(1,2,3)", false);
    let mut extra = complete.clone();
    extra.splice(14..14, [0x19, 8, 3, 0]);
    check(&extra, "IF(1,2,3)", false);
    let mut wrong_count = complete;
    wrong_count[22] = 2;
    wrong_count.push(3);
    check(&wrong_count, "1+IF(2,3)", false);
    let mut padded = region(1, 0x42, &integer(1), &[integer(2)]);
    // Skip starts10, old terminal14. Extend its target to18, leaving an
    // otherwise accepted non-consuming marker between Skip and terminal.
    padded[12..14].copy_from_slice(&7u16.to_le_bytes());
    padded.splice(14..14, [0x19, 1, 0, 0]);
    check(&padded, "IF(1,2)", false);
}
