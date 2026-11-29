use untack_core::{
    export::{ExportError, markdown},
    limits::Limits,
    model::{
        CachedResult, Cell, CellValue, Comment, DetectedFormat, ExtractorInfo, FileHash, Formula,
        Hyperlink, MergedRange, RawValue, Sheet, SourceFile, StoredCell, UnattachedComment,
        Workbook,
    },
};

fn book(values: &[(&str, CellValue)]) -> Workbook {
    let mut book = Workbook::new(
        SourceFile {
            sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
            size_bytes: 0,
            file_name: None,
        },
        DetectedFormat::OoxmlSpreadsheet,
        ExtractorInfo {
            name: "test".into(),
            version: "1".into(),
            backend: "test".into(),
            backend_version: "1".into(),
        },
    );
    let mut sheet = Sheet::new("sheet:1", "Data", 0, "xl/worksheets/sheet1.xml");
    sheet.cells = values
        .iter()
        .map(|(address, value)| {
            Cell::new(
                address.parse().unwrap(),
                StoredCell {
                    value: Some(value.clone()),
                    ..Default::default()
                },
            )
        })
        .collect();
    sheet.cells.sort_by_key(|c| c.address);
    book.sheets.push(sheet);
    book
}
fn text(s: &str) -> CellValue {
    CellValue::String(s.into())
}
fn render(book: &Workbook) -> String {
    markdown(book, None, &Limits::default()).unwrap()
}

#[test]
fn clean_content_compacts_empty_axes_preserving_zero_false_and_precision() {
    let mut b = book(&[
        ("B2", text("Name")),
        ("F2", text("Value")),
        ("B5", text("Zero")),
        ("F5", CellValue::Number(0.0)),
        ("B8", text("Flag")),
        ("F8", CellValue::Boolean(false)),
        ("XFD1048576", CellValue::Blank),
    ]);
    b.sheets[0].cells[3].stored.raw_value = RawValue::Text("0.000000000000000000".into());
    let original = b.clone();
    let output = render(&b);
    assert_eq!(
        output,
        "## Data\n\nName|Value\n-|-\nZero|0.000000000000000000\nFlag|false\n\n"
    );
    assert_eq!(b, original);
    for forbidden in [
        "Source:",
        "Row",
        "B2",
        "F8",
        "explicit blank",
        "formula:",
        "sha256",
    ] {
        assert!(!output.contains(forbidden));
    }
}

#[test]
fn identifiers_need_no_intraword_escapes_but_markdown_delimiters_stay_literal() {
    for (value, escaped) in [
        ("customer_name_1", "customer_name_1"),
        ("한글_이름", "한글_이름"),
        ("é_2", "é_2"),
        ("C# and A#1", "C# and A#1"),
        ("C##", r"C#\#"),
        ("_name_", r"\_name\_"),
        ("two__words", r"two\_\_words"),
        ("a_!_b", r"a\_!\_b"),
        ("# heading", r"\# heading"),
        ("<script>x</script>", r"\<script\>x\</script\>"),
        ("> literal quote", r"\> literal quote"),
        (r"\<x>", r"\\\<x\>"),
        ("<http://a.test/x>", r"\<http\://a.test/x\>"),
        ("&lt;x&gt;", "&amp;lt;x&amp;gt;"),
        ("name #", r"name \#"),
        (r"a\_b", r"a\\\_b"),
        ("https://example.test/a_b#c", "https://example.test/a_b#c"),
        ("www.example.test/_name_", r"www\.example.test/\_name\_"),
        (
            "https://example.test/?a=1&b=2",
            r"https\://example.test/?a=1&b=2",
        ),
        (
            "http://a.test/plain https://b.test/_b_ http://c.test/plain",
            r"http://a.test/plain https\://b.test/\_b\_ http://c.test/plain",
        ),
        (
            "http://a.test/http://b.test/_b_",
            r"http\://a.test/http\://b.test/\_b\_",
        ),
    ] {
        let mut b = book(&[("A1", text(value))]);
        b.sheets[0].name = value.into();
        let expected = format!("## {escaped}\n\n{escaped}\n\n");
        assert_eq!(render(&b), expected, "{value}");
        let mut limits = Limits {
            max_output_bytes: expected.len() as u64,
            ..Limits::default()
        };
        assert_eq!(markdown(&b, None, &limits).unwrap(), expected);
        limits.max_output_bytes -= 1;
        assert!(matches!(
            markdown(&b, None, &limits),
            Err(ExportError::Limit(_))
        ));
    }
}

#[test]
fn literal_ampersands_keep_entity_candidates_protected_in_markdown() {
    for (value, escaped) in [
        ("R&D & sales", "R&D & sales"),
        ("&copy &notit &123", "&copy &notit &123"),
        (
            "&copy; &unknown; &123;",
            "&amp;copy; &amp;unknown; &amp;123;",
        ),
        ("&#65; &#x41;", r"&amp;\#65; &amp;\#x41;"),
        ("&한글 &é &= && &", "&한글 &é &= && &"),
        ("&amp;copy;", "&amp;amp;copy;"),
        (r"\&copy;", r"\\&amp;copy;"),
        (
            "https://example.test/?a=1&b=2",
            r"https\://example.test/?a=1&b=2",
        ),
        ("www.example.test/?a=1&b=2", r"www\.example.test/?a=1&b=2"),
        ("a&b@example.com", "a&b@example.com"),
        ("&\ncopy;", "&<br>copy;"),
        ("&\0copy", r#""&\u0000copy""#),
    ] {
        let mut b = book(&[("A1", text(value))]);
        b.sheets[0].name = value.into();
        let original = b.clone();
        let expected = format!("## {escaped}\n\n{escaped}\n\n");
        assert_eq!(render(&b), expected, "{value}");
        assert_eq!(b, original);
        let limits = Limits {
            max_output_bytes: expected.len() as u64,
            ..Limits::default()
        };
        assert_eq!(markdown(&b, None, &limits).unwrap(), expected);
        assert!(matches!(
            markdown(
                &b,
                None,
                &Limits {
                    max_output_bytes: expected.len() as u64 - 1,
                    ..limits
                }
            ),
            Err(ExportError::Limit(_))
        ));
    }
}

#[test]
fn html_merges_guard_semicolonless_entities_and_keep_ampersand_boundaries() {
    let mut b = book(&[
        ("A1", text("&copy &notit &copy; &한글 &")),
        ("B1", text("copy;")),
        ("C1", text("& next")),
        ("C2", text("&end")),
    ]);
    b.sheets[0]
        .merges
        .push(MergedRange::new("A1:B2".parse().unwrap()));
    assert_eq!(
        render(&b),
        "## Data\n\n<table>\n<tr><td rowspan=2 colspan=2>&amp;copy &amp;notit &amp;copy; &한글 &<br>copy;<td>& next<tr><td>&amp;end</table>\n\n"
    );
    b.sheets[0].merges.clear();
    b.sheets[0]
        .merges
        .push(MergedRange::new("A1:C1".parse().unwrap()));
    assert!(
        render(&b).starts_with("## Data\n\n&copy &notit &amp;copy; &한글 &<br>copy;<br>& next\n\n")
    );
}

#[test]
fn formulas_use_saved_results_only_and_do_not_hide_missing_results() {
    let mut b = book(&[
        ("A1", text("stale stored content")),
        ("B1", CellValue::Blank),
        ("C1", CellValue::Blank),
        ("D1", CellValue::Blank),
        ("F1", CellValue::Blank),
    ]);
    for (cell, cache) in b.sheets[0].cells.iter_mut().zip([
        CachedResult {
            raw: RawValue::Text("7".into()),
            value: Some(CellValue::Number(7.0)),
            ..Default::default()
        },
        CachedResult::present_empty(Some(text(""))),
        CachedResult::missing(),
        CachedResult {
            raw: RawValue::Text("#REF!".into()),
            value: Some(CellValue::Error("#REF!".into())),
            ..Default::default()
        },
        CachedResult {
            raw: RawValue::Text(" \t\n".into()),
            value: Some(text(" \t\n")),
            ..Default::default()
        },
    ]) {
        cell.formula = Some(Box::new(Formula {
            text: "SECRET_FORMULA()".into(),
            cache,
            ..Default::default()
        }));
    }
    let output = render(&b);
    assert!(output.contains(r"7|\[Result unavailable]|\#REF!"));
    assert!(!output.contains("SECRET_FORMULA"));
    assert!(!output.contains("stale stored"));
    assert!(!output.contains("<td>"));
    assert!(!output.contains("<br>"));
}

#[test]
fn merged_cells_remap_spans_and_keep_values_under_the_anchor() {
    let mut b = book(&[
        ("B2", text("Title")),
        ("F2", text("Covered value")),
        ("B5", text("Name")),
        ("D5", text("Middle")),
        ("F5", text("Value")),
        ("B9", text("Last")),
    ]);
    b.sheets[0]
        .merges
        .push(MergedRange::new("B2:F4".parse().unwrap()));
    let output = render(&b);
    assert!(output.contains("Title<br>Covered value\n\n||||"));
    assert!(!output.contains("<table>"));
    assert!(!output.contains("rowspan"));
    assert_eq!(output.matches("Covered value").count(), 1);
    b.sheets[0]
        .merges
        .push(MergedRange::new("F2:F5".parse().unwrap()));
    assert!(matches!(
        markdown(&b, None, &Limits::default()),
        Err(ExportError::OverlappingMerges(_))
    ));
}

#[test]
fn empty_anchor_merges_keep_covered_content_and_remap_rowspan() {
    let mut b = book(&[
        ("B2", text("Outside")),
        ("F5", text("Covered")),
        ("B8", text("Last")),
    ]);
    b.sheets[0]
        .merges
        .push(MergedRange::new("D2:G8".parse().unwrap()));
    let output = render(&b);
    assert!(output.contains("<td rowspan=3>Covered"));
    assert_eq!(output.matches("Covered").count(), 1);
}

#[test]
fn content_escaping_keeps_newlines_delimiters_control_text_and_literal_markup() {
    let b = book(&[
        ("A1", text("<script>x</script> | [label] *bold* &\nnext")),
        ("A3", text("nul\0end")),
        ("A5", text("- literal list")),
        ("A7", text("1. literal number")),
        ("A9", text("2) literal number")),
    ]);
    let output = render(&b);
    assert!(!output.contains("<script>"));
    assert!(output.contains(r"\<script\>x\</script\> \| \[label] \*bold\* &<br>next"));
    assert!(output.contains(r#""nul\u0000end""#));
    assert!(output.contains(r"\- literal list"));
    assert!(output.contains(r"1\. literal number"));
    assert!(output.contains(r"2\) literal number"));
}

#[test]
fn bare_list_markers_remain_literal_in_prose_and_full_width_rows() {
    for (value, expected) in [
        ("-", r"\-"),
        ("+", r"\+"),
        ("1.", r"1\."),
        ("0)", r"0\)"),
        ("123456789.", r"123456789\."),
        ("1. ", r"1\. "),
        ("1234567890.", "1234567890."),
    ] {
        let mut b = book(&[("A1", text(value))]);
        assert_eq!(render(&b), format!("## Data\n\n{expected}\n\n"));
        b.sheets[0].cells.push(Cell::new(
            "B2".parse().unwrap(),
            StoredCell {
                value: Some(text("End")),
                ..Default::default()
            },
        ));
        b.sheets[0]
            .merges
            .push(MergedRange::new("A1:B1".parse().unwrap()));
        assert!(render(&b).starts_with(&format!("## Data\n\n{expected}\n\n")));
    }
}

#[test]
fn later_table_columns_keep_list_markers_literal_without_extra_escapes() {
    let b = book(&[
        ("A1", text("1. head")),
        ("B1", text("+")),
        ("C1", text("2) tail")),
        ("A2", text("1. first")),
        ("B2", text("- item")),
        ("C2", text("2) last")),
        ("A3", text("+ first")),
        ("B3", text(r"\- literal")),
        ("C3", text(r"1\. literal")),
        ("A4", text("-")),
        ("B4", text(" 3. padded ")),
        ("C4", text("4.\nnext")),
        ("A6", text("5. standalone")),
    ]);
    let original = b.clone();
    let expected = concat!(
        "## Data\n\n",
        "1\\. head|+|2) tail\n-|-|-\n",
        "1\\. first|- item|2) last\n",
        "\\+ first|\\\\- literal|1\\\\. literal\n",
        "\\-| 3. padded |4.<br>next\n\n",
        "5\\. standalone\n\n"
    );
    let limits = Limits {
        max_output_bytes: expected.len() as u64,
        ..Limits::default()
    };
    assert_eq!(markdown(&b, None, &limits).unwrap(), expected);
    assert!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: limits.max_output_bytes - 1,
                ..limits
            }
        )
        .is_err()
    );
    assert_eq!(b, original);
}

#[test]
fn isolated_tildes_stay_literal_in_each_inline_context() {
    for (value, escaped) in [
        ("2020~2026", "2020~2026"),
        ("~", "~"),
        ("~start", "~start"),
        ("end~", "end~"),
        (r"\~", r"\\~"),
        ("a\r\n~b", "a<br>~b"),
        ("~a~", r"\~a\~"),
        ("~~a~~", r"\~\~a\~\~"),
        ("a~b~c", r"a\~b\~c"),
        ("~a\nb~", r"\~a<br>b\~"),
        ("~~~", r"\~\~\~"),
        ("https://example.test/~user", r"https\://example.test/~user"),
        ("www.example.test/~user", r"www\.example.test/~user"),
        ("x\0~", r#""x\u0000~""#),
    ] {
        let mut b = book(&[("A1", text(value))]);
        b.sheets[0].name = value.into();
        assert_eq!(render(&b), format!("## {escaped}\n\n{escaped}\n\n"));
        let b = book(&[
            ("A1", text(value)),
            ("B1", text(value)),
            ("A2", text(value)),
            ("B2", text(value)),
        ]);
        let expected = format!("## Data\n\n{escaped}|{escaped}\n-|-\n{escaped}|{escaped}\n\n");
        let original = b.clone();
        let limits = Limits {
            max_output_bytes: expected.len() as u64,
            ..Limits::default()
        };
        assert_eq!(markdown(&b, None, &limits).unwrap(), expected);
        assert!(
            markdown(
                &b,
                None,
                &Limits {
                    max_output_bytes: limits.max_output_bytes - 1,
                    ..limits
                }
            )
            .is_err()
        );
        assert_eq!(b, original);
    }
}

#[test]
fn merged_paragraphs_protect_tildes_across_covered_values() {
    for (left, right, expected) in [
        ("~left", "right~", r"\~left<br>right\~"),
        ("~left", "right", "~left<br>right"),
        ("left", "right~", "left<br>right~"),
        (" ~left", "\tright~", r"&#32;\~left<br>&#9;right\~"),
        (" ~left\0", "right~", r#"" \~left\u0000"<br>right\~"#),
    ] {
        let mut b = book(&[
            ("A1", text(left)),
            ("C1", text(right)),
            ("A2", text("Left")),
            ("C2", text("Right")),
        ]);
        b.sheets[0]
            .merges
            .push(MergedRange::new("A1:C1".parse().unwrap()));
        assert_eq!(
            render(&b),
            format!("## Data\n\n{expected}\n\n|||\n-|-\nLeft|Right\n\n")
        );
    }
}

#[test]
fn literal_brackets_and_backslashes_keep_only_required_escapes() {
    for (value, expected) in [
        (r"[text](destination)", r"\[text](destination)"),
        (r"![image][ref]", r"!\[image]\[ref]"),
        (r"C:\files\한글", r"C:\files\한글"),
        (r"\*", r"\\\*"),
        (r"\]", r"\\]"),
        ("\\", "\\\\"),
        ("\\\n", "\\\\<br>"),
        ("\\\r\n", "\\\\<br>"),
        (r"\[x]", r"\\\[x]"),
        (r"\\path", r"\\\path"),
        ("~range~", r"\~range\~"),
    ] {
        let b = book(&[("A1", text(value))]);
        assert_eq!(render(&b), format!("## Data\n\n{expected}\n\n"));
    }
}

#[test]
fn sheet_boundaries_use_one_blank_line_including_empty_sheets() {
    let mut b = book(&[("A1", text("Body"))]);
    b.sheets
        .push(Sheet::new("sheet:2", "Empty", 1, "empty.xml"));
    let mut last = b.sheets[0].clone();
    last.id = "sheet:3".into();
    last.name = "Last".into();
    b.sheets.push(last);
    assert_eq!(
        render(&b),
        "## Data\n\nBody\n\n## Empty\n\n## Last\n\nBody\n\n"
    );
}

#[test]
fn comments_and_hyperlinks_keep_content_even_without_stored_cells() {
    let mut b = book(&[("A1", text("Link"))]);
    b.sheets[0].unattached_comments.push(UnattachedComment {
        address: "D9".parse().unwrap(),
        comment: Comment {
            author: Some("Kim".into()),
            text: "Important note".into(),
            rich_text: None,
            source_part: "comments.xml".into(),
        },
    });
    b.sheets[0].hyperlinks.push(Hyperlink {
        range: "A1".parse().unwrap(),
        target: Some("https://example.test".into()),
        display: Some("Link".into()),
        location: None,
        tooltip: Some("Open document".into()),
        relationship_id: None,
    });
    let output = render(&b);
    assert!(output.contains("Comment (Kim): Important note"));
    assert!(output.contains("https://example.test"));
    assert!(output.contains("Open document"));
    assert_eq!(output.matches("Link").count(), 1);
    assert!(!output.contains("comments.xml"));
    assert!(!output.contains("D9"));
}

#[test]
fn hyperlink_details_are_unique_per_anchor_even_after_comments_and_other_links() {
    let mut b = book(&[("A1", text("Link")), ("B1", text("Other"))]);
    b.sheets[0].cells[0].comments.push(Comment {
        author: Some("Kim".into()),
        text: "Important note".into(),
        rich_text: None,
        source_part: "comments.xml".into(),
    });
    let link = Hyperlink {
        range: "A1".parse().unwrap(),
        target: Some("https://example.test".into()),
        display: Some("Link".into()),
        location: None,
        tooltip: Some("Useful".into()),
        relationship_id: None,
    };
    b.sheets[0].hyperlinks = vec![
        link.clone(),
        Hyperlink {
            range: "B1".parse().unwrap(),
            display: Some("Other".into()),
            ..link.clone()
        },
        link.clone(),
        Hyperlink {
            target: Some("https://other.test".into()),
            tooltip: Some(" Useful ".into()),
            ..link
        },
        Hyperlink {
            range: "Z30".parse().unwrap(),
            target: None,
            display: Some(" \n\t ".into()),
            location: Some(String::new()),
            tooltip: None,
            relationship_id: None,
        },
    ];
    let original = b.clone();
    let expected = concat!(
        "## Data\n\n",
        "Link<br>Comment (Kim): Important note<br>https://example.test<br>Useful<br>https://other.test<br> Useful |",
        "Other<br>https://example.test<br>Useful\n-|-\n\n"
    );
    assert_eq!(render(&b), expected);
    assert_eq!(b, original);
    for (bytes, succeeds) in [(expected.len(), true), (expected.len() - 1, false)] {
        let limits = Limits {
            max_output_bytes: bytes as u64,
            ..Limits::default()
        };
        assert_eq!(markdown(&b, None, &limits).is_ok(), succeeds);
    }
}

#[test]
fn repeated_links_without_cells_keep_multiline_details_and_input_order() {
    let mut b = book(&[]);
    let link = Hyperlink {
        range: "A1".parse().unwrap(),
        target: Some("line\nbreak".into()),
        display: Some("line\nbreak".into()),
        location: None,
        tooltip: Some("line".into()),
        relationship_id: None,
    };
    b.sheets[0].hyperlinks = vec![link.clone(); 1000];
    let expected = "## Data\n\nline<br>break<br>line\n\n";
    let limits = Limits {
        max_output_bytes: expected.len() as u64,
        ..Limits::default()
    };
    assert_eq!(markdown(&b, None, &limits).unwrap(), expected);
    assert_eq!(b.sheets[0].hyperlinks.len(), 1000);
}

#[test]
fn deferred_hyperlink_comparisons_use_saved_formula_text_after_comments() {
    let mut b = book(&[("A1", text("stale stored value"))]);
    b.sheets[0].cells[0].formula = Some(Box::new(Formula {
        text: "SECRET_FORMULA()".into(),
        cache: CachedResult {
            raw: RawValue::Text("7.000".into()),
            value: Some(CellValue::Number(7.0)),
            ..Default::default()
        },
        ..Default::default()
    }));
    b.sheets[0].cells[0].comments.push(Comment {
        author: None,
        text: "note".into(),
        rich_text: None,
        source_part: "comments.xml".into(),
    });
    let empty = Hyperlink {
        range: "A1".parse().unwrap(),
        target: None,
        display: None,
        location: None,
        tooltip: None,
        relationship_id: None,
    };
    b.sheets[0].hyperlinks = vec![
        empty.clone(),
        Hyperlink {
            display: Some("7.000\nComment: note".into()),
            ..empty.clone()
        },
    ];
    b.sheets[0].hyperlinks.extend(vec![
        Hyperlink {
            display: Some("7.000".into()),
            target: Some("https://example.test".into()),
            tooltip: Some("7.000".into()),
            ..empty
        };
        1000
    ]);
    let original = b.clone();
    let expected = "## Data\n\n7.000<br>Comment: note<br>https://example.test\n\n";
    let limits = Limits {
        max_output_bytes: expected.len() as u64,
        ..Limits::default()
    };
    assert_eq!(markdown(&b, None, &limits).unwrap(), expected);
    assert!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: limits.max_output_bytes - 1,
                ..limits
            }
        )
        .is_err()
    );
    assert_eq!(b, original);
}

#[test]
fn explicit_selection_and_output_limits_never_return_truncated_content() {
    let mut b = book(&[("A1", text("Complete text"))]);
    b.sheets
        .push(Sheet::new("sheet:2", "Empty", 1, "sheet2.xml"));
    assert_eq!(
        markdown(&b, Some("sheet:2"), &Limits::default()).unwrap(),
        "## Empty\n\n"
    );
    assert!(matches!(
        markdown(&b, Some("no-sheet"), &Limits::default()),
        Err(ExportError::UnknownSheet(_))
    ));
    let output = render(&b);
    assert_eq!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: output.len() as u64,
                ..Limits::default()
            }
        )
        .unwrap(),
        output
    );
    assert!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: output.len() as u64 - 1,
                ..Limits::default()
            }
        )
        .is_err()
    );
}

#[test]
fn literal_utf8_runs_preserve_the_first_exceeded_character_in_limit_errors() {
    let b = book(&[("A1", text("abé😀終"))]);
    let expected = "## Data\n\nabé😀終\n\n";
    for (limit, actual) in [
        (11, 13),
        (12, 13),
        (13, 17),
        (16, 17),
        (17, 20),
        (19, 20),
        (20, 22),
        (21, 22),
    ] {
        let error = markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: limit,
                ..Limits::default()
            },
        )
        .unwrap_err();
        let ExportError::Limit(error) = error else {
            panic!("expected an output limit");
        };
        assert_eq!(error.resource, "export output bytes");
        assert_eq!(error.limit, limit);
        assert_eq!(error.actual, actual);
    }
    assert_eq!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: expected.len() as u64,
                ..Limits::default()
            },
        )
        .unwrap(),
        expected
    );
}

#[test]
fn sparse_diagonal_cannot_allocate_an_unbounded_dense_grid() {
    let mut b = book(&[]);
    for n in 1..=1000 {
        b.sheets[0].cells.push(Cell::new(
            untack_core::address::CellAddress::new(n, n).unwrap(),
            StoredCell {
                value: Some(text("x")),
                ..Default::default()
            },
        ));
    }
    assert!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: 100_000,
                ..Limits::default()
            }
        )
        .is_err()
    );
}

#[test]
fn compact_empty_slots_fit_the_actual_output_limit() {
    let b = diagonal_book(100);
    let expected = render(&b);
    // Each empty slot needs only its delimiter; source values keep their spaces.
    assert!(expected.starts_with(&format!("## Data\n\n|{}\n", "|".repeat(100))));
    assert!(expected.ends_with(&format!("|{}x\n\n", "|".repeat(99))));
    assert_eq!(expected.len(), 5_562);
    assert_eq!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: expected.len() as u64,
                ..Limits::default()
            }
        )
        .unwrap(),
        expected
    );
    assert!(matches!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: expected.len() as u64 - 1,
                ..Limits::default()
            }
        ),
        Err(ExportError::Limit(_))
    ));
}

#[test]
fn compact_table_delimiters_keep_source_spaces_tabs_and_escaped_pipes() {
    let b = book(&[
        ("A1", text("Head|one")),
        ("B1", text("Other")),
        ("A2", text("  left  ")),
        ("B2", text("right\\")),
        ("A3", text("\ttab\t")),
        ("B3", text("|edge|")),
        ("A4", CellValue::Number(0.0)),
        ("B4", CellValue::Boolean(false)),
    ]);
    let original = b.clone();
    let expected = concat!(
        "## Data\n\n",
        "Head\\|one|Other\n-|-\n",
        "|  left  |right\\\\ \n",
        "|\ttab\t|\\|edge\\|\n",
        "0|false\n\n"
    );
    assert_eq!(render(&b), expected);
    assert_eq!(b, original);
    let mut limits = Limits {
        max_output_bytes: expected.len() as u64,
        ..Limits::default()
    };
    assert_eq!(markdown(&b, None, &limits).unwrap(), expected);
    limits.max_output_bytes -= 1;
    assert!(matches!(
        markdown(&b, None, &limits),
        Err(ExportError::Limit(_))
    ));
}

#[test]
fn headerless_tables_keep_first_row_as_data_and_preserve_empty_slots() {
    let b = book(&[
        ("B2", CellValue::Number(0.0)),
        ("F2", CellValue::Boolean(false)),
        ("B3", text("Left")),
        ("D3", text("Middle")),
        ("F4", text("Right")),
    ]);
    assert_eq!(
        render(&b),
        "## Data\n\n||||\n-|-|-\n0||false\nLeft|Middle\n|||Right\n\n"
    );
}

#[test]
fn partial_title_is_not_promoted_to_a_header() {
    let b = book(&[
        ("A1", text("Title")),
        ("A2", text("Name")),
        ("B2", text("Value")),
    ]);
    assert_eq!(render(&b), "## Data\n\n|||\n-|-\n|Title\nName|Value\n\n");
}

#[test]
fn empty_source_rows_allow_local_columns_without_promoting_later_headers() {
    let b = book(&[
        ("A1", text("Name")),
        ("B1", text("Value")),
        ("A2", text("First")),
        ("B2", CellValue::Number(0.0)),
        ("D5", text("Later")),
        ("F5", text("Labels")),
        ("D6", text("Second")),
        ("E6", CellValue::Boolean(false)),
        ("F6", CellValue::Number(7.0)),
    ]);
    assert_eq!(
        render(&b),
        concat!(
            "## Data\n\nName|Value\n-|-\nFirst|0\n\n",
            "||||\n-|-|-\nLater||Labels\nSecond|false|7\n\n"
        )
    );
}

#[test]
fn merges_spanning_empty_source_rows_keep_block_columns_together() {
    let mut b = book(&[
        ("A1", text("Span")),
        ("C1", text("Top")),
        ("A5", text("Covered")),
        ("D5", text("Bottom")),
        ("F9", text("Separate")),
    ]);
    b.sheets[0]
        .merges
        .push(MergedRange::new("A1:B5".parse().unwrap()));
    let output = render(&b);
    assert_eq!(
        output,
        concat!(
            "## Data\n\n<table>\n",
            "<tr><td rowspan=2>Span<br>Covered<td>Top<td>",
            "<tr><td><td>Bottom</table>\n\n",
            "Separate\n\n"
        )
    );
}

#[test]
fn comment_only_rows_are_content_and_do_not_create_block_breaks() {
    let mut b = book(&[
        ("A1", text("First")),
        ("B1", text("Pair")),
        ("F3", text("Second")),
        ("G3", text("Pair")),
    ]);
    b.sheets[0].unattached_comments.push(UnattachedComment {
        address: "A2".parse().unwrap(),
        comment: Comment {
            author: None,
            text: "Between".into(),
            rich_text: None,
            source_part: "comments.xml".into(),
        },
    });
    assert_eq!(
        render(&b),
        concat!(
            "## Data\n\n|||||\n-|-|-|-\n",
            "First|Pair\n|Comment: Between\n",
            "|||Second|Pair\n\n"
        )
    );
}

#[test]
fn chained_vertical_merges_prevent_both_empty_row_breaks() {
    let mut b = book(&[
        ("A1", text("First span")),
        ("D1", text("Outside")),
        ("C5", text("Second span")),
        ("F9", text("Last")),
    ]);
    for range in ["A1:A5", "C5:C9"] {
        b.sheets[0]
            .merges
            .push(MergedRange::new(range.parse().unwrap()));
    }
    let output = render(&b);
    assert_eq!(output.matches("<table>").count(), 1);
    assert_eq!(output.matches("<tr>").count(), 3);
    assert!(output.contains("<td rowspan=2>First span"));
    assert!(output.contains("<td rowspan=2>Second span"));
    assert_eq!(output.matches("Last").count(), 1);
}

#[test]
fn block_local_full_width_merges_keep_covered_text_once() {
    let mut b = book(&[
        ("A1", text("Title")),
        ("C1", text("Covered")),
        ("A2", text("Left")),
        ("C2", text("Right")),
        ("F5", text("Other")),
        ("H5", text("Block")),
    ]);
    b.sheets[0]
        .merges
        .push(MergedRange::new("A1:C1".parse().unwrap()));
    assert_eq!(
        render(&b),
        concat!(
            "## Data\n\nTitle<br>Covered\n\n",
            "|||\n-|-\nLeft|Right\n\n",
            "|||\n-|-\nOther|Block\n\n"
        )
    );
}

#[test]
fn separated_sparse_blocks_fit_their_actual_output_budget() {
    let mut b = book(&[]);
    for n in 1..=1000 {
        b.sheets[0].cells.push(Cell::new(
            untack_core::address::CellAddress::new(n * 2, n).unwrap(),
            StoredCell {
                value: Some(text("x")),
                ..Default::default()
            },
        ));
    }
    let expected = format!("## Data\n\n{}", "x\n\n".repeat(1000));
    let limits = Limits {
        max_output_bytes: expected.len() as u64,
        ..Limits::default()
    };
    assert_eq!(markdown(&b, None, &limits).unwrap(), expected);
    assert!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: limits.max_output_bytes - 1,
                ..limits
            }
        )
        .is_err()
    );
}

#[test]
fn partial_width_merge_only_requires_html_for_its_own_row_group() {
    let mut b = book(&[
        ("A1", text("Name")),
        ("B1", text("Middle")),
        ("C1", text("Value")),
        ("A2", text("Merged")),
        ("B2", text("Covered")),
        ("C2", text("Outside")),
        ("A3", text("Last")),
        ("B3", text("Text")),
        ("C3", text("Row")),
    ]);
    b.sheets[0]
        .merges
        .push(MergedRange::new("A2:B2".parse().unwrap()));
    assert_eq!(
        render(&b),
        concat!(
            "## Data\n\nName|Middle|Value\n-|-|-\n\n",
            "<table>\n<tr><td colspan=2>Merged<br>Covered<td>Outside</table>\n\n",
            "||||\n-|-|-\nLast|Text|Row\n\n"
        )
    );
}

#[test]
fn intersecting_row_intervals_keep_vertical_spans_in_one_html_group() {
    let mut b = book(&[
        ("A1", text("Before")),
        ("C1", text("Before right")),
        ("A2", text("First span")),
        ("C2", text("Right 2")),
        ("C3", text("Right 3")),
        ("B4", text("Second span")),
        ("A5", text("Left 5")),
        ("C6", text("After")),
    ]);
    b.sheets[0]
        .merges
        .push(MergedRange::new("A2:A4".parse().unwrap()));
    b.sheets[0]
        .merges
        .push(MergedRange::new("B4:C5".parse().unwrap()));
    let output = render(&b);
    assert_eq!(output.matches("<table>").count(), 1);
    assert_eq!(output.matches("<tr>").count(), 4);
    assert!(output.contains("<td rowspan=3>First span"));
    assert!(output.contains("<td rowspan=2 colspan=2>Second span"));
    assert!(output.ends_with("||||\n-|-|-\n|||After\n\n"));
}

#[test]
fn merge_collapsed_to_one_retained_slot_does_not_force_html() {
    let mut b = book(&[
        ("A1", text("Name")),
        ("F1", text("Value")),
        ("A5", text("Left")),
        ("F5", text("Only")),
    ]);
    b.sheets[0]
        .merges
        .push(MergedRange::new("D5:H8".parse().unwrap()));
    assert_eq!(render(&b), "## Data\n\nName|Value\n-|-\nLeft|Only\n\n");
}

#[test]
fn full_width_titles_preserve_literal_markup_and_exact_output_limits() {
    let mut b = book(&[
        ("A1", text("---")),
        ("A2", text("    <tag>")),
        ("A3", text("-- --")),
        ("A4", text("- - -")),
        ("A5", text("Left")),
        ("C5", text("Right")),
    ]);
    for range in ["A1:C1", "A2:C2", "A3:C3", "A4:C4"] {
        b.sheets[0]
            .merges
            .push(MergedRange::new(range.parse().unwrap()));
    }
    let output = render(&b);
    assert!(output.starts_with("## Data\n\n\\---\n\n&#32;   \\<tag\\>\n\n\\-- --\n\n\\- - -\n\n"));
    assert!(!output.contains("<table>"));
    let limits = Limits {
        max_output_bytes: output.len() as u64,
        ..Limits::default()
    };
    assert_eq!(markdown(&b, None, &limits).unwrap(), output);
    assert!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: output.len() as u64 - 1,
                ..limits
            }
        )
        .is_err()
    );
}

#[test]
fn paragraph_indentation_stays_inside_literal_control_quoting() {
    for (value, expected) in [(" \0x", r#"" \u0000x""#), ("\t\0x", r#""\t\u0000x""#)] {
        let mut b = book(&[("A1", text(value))]);
        assert!(render(&b).contains(expected));
        b.sheets[0].cells.push(Cell::new(
            "B2".parse().unwrap(),
            StoredCell {
                value: Some(text("End")),
                ..Default::default()
            },
        ));
        b.sheets[0]
            .merges
            .push(MergedRange::new("A1:B1".parse().unwrap()));
        assert!(render(&b).contains(expected));
    }
}

fn diagonal_book(size: u32) -> Workbook {
    let mut b = book(&[]);
    for n in 1..=size {
        b.sheets[0].cells.push(Cell::new(
            untack_core::address::CellAddress::new(n, n).unwrap(),
            StoredCell {
                value: Some(text("x")),
                ..Default::default()
            },
        ));
    }
    b
}

#[test]
fn full_width_rows_obey_actual_output_limit_instead_of_dense_grid_size() {
    let mut b = diagonal_book(100);
    for row in 1..=100 {
        b.sheets[0]
            .merges
            .push(MergedRange::new(format!("A{row}:CV{row}").parse().unwrap()));
    }
    let expected = format!("## Data\n\n{}", "x\n\n".repeat(100));
    let limits = Limits {
        max_output_bytes: expected.len() as u64,
        ..Limits::default()
    };
    assert_eq!(markdown(&b, None, &limits).unwrap(), expected);
    assert!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: expected.len() as u64 - 1,
                ..limits
            }
        )
        .is_err()
    );
}

#[test]
fn content_export_checks_html_colspan_after_remapping_merges() {
    use untack_core::address::{CellAddress, CellRange};

    let mut book = book(&[("A1", text("Merged")), ("ALN1", text("Outside"))]);
    let sheet = &mut book.sheets[0];
    for column in 1..=1002 {
        sheet.cells.push(Cell::new(
            CellAddress::new(2, column).unwrap(),
            StoredCell {
                value: Some(text("data")),
                ..StoredCell::default()
            },
        ));
    }
    sheet.cells.push(Cell::new(
        "B3".parse().unwrap(),
        StoredCell {
            value: Some(text("last row")),
            ..StoredCell::default()
        },
    ));
    let horizontal = |width| {
        MergedRange::new(
            CellRange::new(
                CellAddress::new(1, 1).unwrap(),
                CellAddress::new(1, width).unwrap(),
            )
            .unwrap(),
        )
    };
    sheet.merges = vec![horizontal(1000), MergedRange::new("A2:A3".parse().unwrap())];
    let html = render(&book);
    assert!(html.contains("<td colspan=1000>Merged<td><td>Outside"));

    book.sheets[0].merges[0] = horizontal(1001);
    let error = markdown(&book, None, &Limits::default())
        .err()
        .expect("oversized non-full-width merge must fail");
    match error {
        ExportError::Limit(limit) => {
            assert_eq!(limit.resource, "HTML column span");
            assert_eq!((limit.limit, limit.actual), (1000, 1001));
        }
        error => panic!("unexpected export error {error}"),
    }

    book.sheets[0].merges[0] = horizontal(1002);
    let full_width = render(&book);
    assert!(full_width.contains("\n\nMerged<br>Outside\n\n"));
}

#[test]
fn many_tall_adjacent_merges_skip_covered_columns_and_keep_every_value() {
    let mut b = diagonal_book(1000);
    for column in 1..=1000 {
        let start = untack_core::address::CellAddress::new(1, column).unwrap();
        let end = untack_core::address::CellAddress::new(1000, column).unwrap();
        b.sheets[0]
            .merges
            .push(MergedRange::new(format!("{start}:{end}").parse().unwrap()));
    }
    let expected = format!(
        "## Data\n\n<table>\n<tr>{}{}</table>\n\n",
        "<td rowspan=1000>x".repeat(1000),
        "<tr>".repeat(999)
    );
    assert_eq!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: expected.len() as u64,
                ..Limits::default()
            }
        )
        .unwrap(),
        expected
    );
}

#[test]
fn export_merge_index_obeys_metadata_and_time_limits() {
    let mut b = book(&[("A1", text("A")), ("B2", text("B"))]);
    b.sheets[0]
        .merges
        .push(MergedRange::new("A1:B2".parse().unwrap()));
    for limits in [
        Limits {
            max_metadata_items: 0,
            ..Limits::default()
        },
        Limits {
            max_processing_millis: 0,
            ..Limits::default()
        },
    ] {
        assert!(matches!(
            markdown(&b, None, &limits),
            Err(ExportError::Limit(_))
        ));
    }
}

#[test]
fn compact_html_cell_boundaries_keep_literal_end_tags_and_exact_output_limits() {
    let mut workbook = book(&[
        ("A1", text("literal </td>\n</tr>\nend")),
        ("B1", text("Top \t")),
        ("B2", text("\tBottom  ")),
    ]);
    workbook.sheets[0]
        .merges
        .push(MergedRange::new("A1:A2".parse().unwrap()));
    let expected = concat!(
        "## Data\n\n<table>\n",
        "<tr><td rowspan=2>literal &lt;/td&gt;<br>&lt;/tr&gt;<br>end<td>Top \t",
        "<tr><td>\tBottom  </table>\n\n"
    );
    let limits = Limits {
        max_output_bytes: expected.len() as u64,
        ..Limits::default()
    };
    assert_eq!(markdown(&workbook, None, &limits).unwrap(), expected);
    assert!(
        markdown(
            &workbook,
            None,
            &Limits {
                max_output_bytes: expected.len() as u64 - 1,
                ..limits
            }
        )
        .is_err()
    );
}

#[test]
fn optional_table_boundaries_keep_indentation_controls_and_literal_edge_pipes() {
    let b = book(&[
        ("A1", text("First")),
        ("B1", text("Middle")),
        ("C1", text("Last")),
        ("A2", text("    indented")),
        ("C2", text("tail")),
        ("A3", text("|")),
        ("B3", text("\\")),
        ("C3", text("|")),
        ("A4", text("  \0")),
        ("C4", text("control")),
        ("A5", text("---")),
        ("C5", text("---")),
        ("A6", text("left")),
        ("B6", text("last empty")),
        ("B7", text("first empty")),
        ("C7", text("right")),
    ]);
    let output = render(&b);
    assert_eq!(
        output,
        concat!(
            "## Data\n\nFirst|Middle|Last\n-|-|-\n",
            "|    indented||tail\n",
            "\\||\\\\ |\\|\n",
            "\"  \\u0000\"||control\n",
            "---||---\n",
            "left|last empty\n",
            "||first empty|right\n\n",
        )
    );
    let limits = Limits {
        max_output_bytes: output.len() as u64,
        ..Limits::default()
    };
    assert_eq!(markdown(&b, None, &limits).unwrap(), output);
    assert!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: limits.max_output_bytes - 1,
                ..limits
            }
        )
        .is_err()
    );
}

#[test]
fn sparse_body_suffixes_fit_the_actual_budget_without_scanning_full_rows() {
    use untack_core::address::CellAddress;
    let mut b = book(&[]);
    for column in 1..=1000 {
        b.sheets[0].cells.push(Cell::new(
            CellAddress::new(1, column).unwrap(),
            StoredCell {
                value: Some(text(&format!("H{column}"))),
                ..Default::default()
            },
        ));
    }
    for row in 2..=1001 {
        b.sheets[0].cells.push(Cell::new(
            CellAddress::new(row, 1).unwrap(),
            StoredCell {
                value: Some(text("x")),
                ..Default::default()
            },
        ));
    }
    let expected = format!(
        "## Data\n\n{}\n{}\n{}\n",
        (1..=1000)
            .map(|c| format!("H{c}"))
            .collect::<Vec<_>>()
            .join("|"),
        vec!["-"; 1000].join("|"),
        "|x\n".repeat(1000)
    );
    let limits = Limits {
        max_output_bytes: expected.len() as u64,
        ..Limits::default()
    };
    assert_eq!(markdown(&b, None, &limits).unwrap(), expected);
    assert!(
        markdown(
            &b,
            None,
            &Limits {
                max_output_bytes: limits.max_output_bytes - 1,
                ..limits
            }
        )
        .is_err()
    );
}
