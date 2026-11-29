use super::*;
use crate::legacy::record::Record;

fn token(link: u16, flags: u16, opaque: u8) -> Vec<u8> {
    [
        vec![0x18, 25],
        link.to_le_bytes().to_vec(),
        flags.to_le_bytes().to_vec(),
        vec![opaque; 8],
    ]
    .concat()
}

fn record(id: u16, data: &[u8]) -> Record<'_> {
    Record {
        id,
        offset: 0,
        header_size: 4,
        data,
    }
}

fn globals() -> repeat_links::Globals {
    let mut globals = repeat_links::Globals::new();
    globals.observe(record(0x1ae, &[1, 0, 1, 4]));
    globals.observe(record(0x17, &[1, 0, 0, 0, 0xff, 0xff, 0xfe, 0xff]));
    globals
}

#[test]
fn structured_error_uses_saved_flag_and_book_identity_without_sheet_endpoints() {
    let globals = globals();
    let links = [repeat_links::Link::new(0, 0xffff, 0xfffe, true)];
    let ctx = FormulaContext {
        repeat_links: Some(globals.catalog(&links, 1, true, true, Some(0))),
        ..context(true)
    };
    for flags in [0x1000, 0x3000, 0xffff] {
        for opaque in [0, 0xff, 0x18] {
            for mode in [FormulaMode::Cell, FormulaMode::TableTokens] {
                let decoded = decode_mode(&token(0, flags, opaque), &[], &ctx, mode).unwrap();
                assert_eq!(decoded.expression, "#REF!");
                assert!(decoded.native_structured_error && !decoded.native_import);
                assert_eq!(decoded.ordinary_repeat_text, mode == FormulaMode::Cell);
                assert_eq!(decoded.extra_bytes_used, 0);
            }
        }
    }
    for flags in [0, 0x2000, 0xefff] {
        assert!(decode_with_context(&token(0, flags, 0), &[], &ctx).is_err());
    }
    for mode in [
        FormulaMode::Name,
        FormulaMode::Shared,
        FormulaMode::Array,
        FormulaMode::RuleConstants,
    ] {
        assert!(decode_mode(&token(0, 0x1000, 0), &[], &ctx, mode).is_err());
    }
}

#[test]
fn structured_error_rejects_missing_external_unstable_and_out_of_range_links() {
    let globals = globals();
    let tokens = token(0, 0x1000, 0);
    assert!(decode_with_context(&tokens, &[], &context(true)).is_err());
    for (book, is_self, definitions) in [(0, false, true), (1, true, true), (0, true, false)] {
        let links = [repeat_links::Link::new(book, 0, 0, is_self)];
        let ctx = FormulaContext {
            repeat_links: Some(globals.catalog(&links, 1, true, definitions, Some(0))),
            ..context(true)
        };
        assert!(decode_with_context(&tokens, &[], &ctx).is_err());
    }
    let links = [repeat_links::Link::new(0, 0, 0, true)];
    let ctx = FormulaContext {
        repeat_links: Some(globals.catalog(&links, 1, true, true, Some(0))),
        ..context(true)
    };
    for index in [1, 0x7fff, 0x8000, 0xffff] {
        assert!(decode_with_context(&token(index, 0x1000, 0), &[], &ctx).is_err());
    }
}

#[test]
fn structured_error_requires_complete_payload_prefix_and_exact_auxiliary_consumption() {
    let globals = globals();
    let links = [repeat_links::Link::new(0, 0, 0, true)];
    let ctx = FormulaContext {
        repeat_links: Some(globals.catalog(&links, 1, true, true, Some(0))),
        ..context(true)
    };
    let tokens = token(0, 0x3000, 0xff);
    for end in 0..tokens.len() {
        assert!(decode_with_context(&tokens[..end], &[], &ctx).is_err());
    }
    assert!(decode_with_context(&tokens, &[0], &ctx).is_err());
    let mixed = [vec![0x18, 1, 0, 0, 0, 0], tokens.clone(), vec![3]].concat();
    let decoded = decode_with_context(&mixed, &[], &ctx).unwrap();
    assert_eq!(decoded.expression, "#NAME?+#REF!");
    assert!(decoded.native_import && decoded.native_structured_error);
    let invalid_prefix = [vec![0x1c, 0x2b], tokens, vec![3]].concat();
    assert!(decode_with_context(&invalid_prefix, &[], &ctx).is_err());
}

#[test]
fn structured_error_is_not_a_reference_operator_endpoint() {
    let globals = globals();
    let links = [repeat_links::Link::new(0, 0, 0, true)];
    let ctx = FormulaContext {
        repeat_links: Some(globals.catalog(&links, 1, true, true, Some(0))),
        ..context(true)
    };
    for operator in [0x0f, 0x10, 0x11] {
        let tokens = [token(0, 0x1000, 0), token(0, 0x1000, 0), vec![operator]].concat();
        assert!(decode_with_context(&tokens, &[], &ctx).is_err());
    }
}

#[test]
fn structured_error_controls_charge_the_full_fourteen_byte_operand() {
    let globals = globals();
    let links = [repeat_links::Link::new(0, 0, 0, true)];
    let ctx = FormulaContext {
        repeat_links: Some(globals.catalog(&links, 1, true, true, Some(0))),
        ..context(true)
    };
    let mut tokens = [
        vec![0x1e, 1, 0, 0x19, 2, 18, 0],
        token(0, 0x1000, 0),
        vec![0x19, 8, 3, 0, 0x42, 2, 1, 0],
    ]
    .concat();
    assert_eq!(
        decode_with_context(&tokens, &[], &ctx).unwrap().expression,
        "IF(1,#REF!)"
    );
    tokens[5] = 6; // A two-byte error width would put the wrong target here.
    assert!(decode_with_context(&tokens, &[], &ctx).is_err());
}
