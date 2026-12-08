mod support;

use serde_json::Value;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output},
};
use support::{TestDirectory, fixture};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn read(input: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("read")
        .arg(input)
        .args(args)
        .output()
        .unwrap()
}

fn success(output: &Output, status: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(status),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn failure(output: &Output, code: &str) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code, "{error}");
}

fn named_fixture(dir: &TestDirectory, sheet_names: [&str; 2], definitions: &str) -> PathBuf {
    let original = File::open(fixture("agent-report")).unwrap();
    let mut original = ZipArchive::new(original).unwrap();
    let path = dir.path.join("names.xlsx");
    let mut modified = ZipWriter::new(File::create(&path).unwrap());
    for index in 0..original.len() {
        let mut part = original.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        modified
            .start_file(&name, SimpleFileOptions::default())
            .unwrap();
        if name == "xl/workbook.xml" {
            let mut text = String::new();
            part.read_to_string(&mut text).unwrap();
            let (before, names) = text.split_once("<definedNames>").unwrap();
            let (_, after) = names.split_once("</definedNames>").unwrap();
            let before = before
                .replace("name=\"사업비\"", &format!("name=\"{}\"", sheet_names[0]))
                .replace("name=\"보관\"", &format!("name=\"{}\"", sheet_names[1]));
            write!(
                modified,
                "{before}<definedNames>{definitions}</definedNames>{after}"
            )
            .unwrap();
        } else {
            io::copy(&mut part, &mut modified).unwrap();
        }
    }
    modified.finish().unwrap();
    path
}

#[test]
fn saved_defined_names_use_the_same_items_and_cursors_as_explicit_ranges() {
    let input = fixture("agent-report");
    let args = ["--sheet-id", "sheet:1", "--cells-only", "--page-size", "1"];
    let named = ["--defined-name", "BudgetRecords"];
    let explicit = ["--range", "B4:B5"];
    let first = read(&input, &[args.as_slice(), &named].concat());
    let page = success(&first, 2);
    assert_eq!(page["read_scope"]["range"], "B4:B5");
    assert_eq!(page["items"][0]["source"]["range"], "B4");
    assert_eq!(
        first.stdout,
        read(&input, &[args.as_slice(), &explicit].concat()).stdout
    );
    let token = page["continuation"].as_str().unwrap();
    let resume = ["--continuation", token];
    let last = read(&input, &[args.as_slice(), &explicit, &resume].concat());
    let page = success(&last, 0);
    assert_eq!(page["start_index"], 1);
    assert_eq!(page["items"][0]["source"]["range"], "B5");
    assert_eq!(
        last.stdout,
        read(&input, &[args.as_slice(), &named, &resume].concat()).stdout
    );

    let metadata = ["--sheet", "사업비", "--page-size", "1000"];
    assert_eq!(
        read(&input, &[metadata.as_slice(), &named].concat()).stdout,
        read(&input, &[metadata.as_slice(), &explicit].concat()).stdout,
    );
    let local = read(
        &input,
        &[
            "--sheet-id",
            "sheet:1",
            "--defined-name",
            "LocalReserve",
            "--cells-only",
        ],
    );
    assert_eq!(success(&local, 0)["items"][0]["source"]["range"], "B6");
    let hidden = [
        "--sheet-id",
        "sheet:2",
        "--defined-name",
        "HiddenMarker",
        "--cells-only",
    ];
    assert_eq!(
        success(&read(&input, &hidden), 0)["items"][0]["source"]["range"],
        "B2"
    );
    failure(
        &read(&input, &[hidden.as_slice(), &["--exclude-hidden"]].concat()),
        "hidden_sheet_excluded",
    );
}

#[test]
fn named_reads_require_a_sheet_and_check_the_original_file_hash() {
    let input = fixture("agent-report");
    failure(
        &read(&input, &["--defined-name", "BudgetRecords"]),
        "invalid_arguments",
    );
    failure(
        &read(&input, &["--sheet-id", "sheet:1"]),
        "invalid_arguments",
    );
    failure(
        &read(
            &input,
            &[
                "--sheet-id",
                "sheet:1",
                "--range",
                "B4:B5",
                "--defined-name",
                "BudgetRecords",
            ],
        ),
        "invalid_arguments",
    );
    let file_hash = untack_core::images::sha256_hex(&fs::read(&input).unwrap());
    let pinned = read(
        &input,
        &[
            "--sheet-id",
            "sheet:1",
            "--defined-name",
            "BudgetRecords",
            "--cells-only",
            "--expected-file-hash",
            &file_hash,
        ],
    );
    assert_eq!(success(&pinned, 0)["file_hash"], file_hash);
    failure(
        &read(
            &fixture("cell-semantics"),
            &[
                "--sheet-id",
                "sheet:missing",
                "--defined-name",
                "MissingName",
                "--expected-file-hash",
                &file_hash,
            ],
        ),
        "changed_input",
    );
}

#[test]
fn authored_names_accept_literal_qualified_ranges_and_reject_ambiguous_or_complex_names() {
    let dir = TestDirectory::new("untack-named-range");
    let input = named_fixture(
        &dir,
        ["Ops' 점검!", "Plain_2"],
        r#"
<definedName name="Quoted">'Ops'' 점검!'!$B$4:$B$5</definedName>
<definedName name="Plain" localSheetId="1">Plain_2!$B$2</definedName>
<definedName name="Ambiguous">'Ops'' 점검!'!$B$4</definedName>
<definedName name="Ambiguous" localSheetId="0">'Ops'' 점검!'!$B$5</definedName>
<definedName name="UnknownScope">'Ops'' 점검!'!$B$4</definedName>
<definedName name="UnknownScope" localSheetId="99">'Ops'' 점검!'!$B$5</definedName>
<definedName name="MixedScope">'Ops'' 점검!'!$B$4</definedName>
<definedName name="MixedScope" localSheetId="0">'Ops'' 점검!'!$B$5</definedName>
<definedName name="MixedScope" localSheetId="99">'Ops'' 점검!'!$B$5</definedName>
<definedName name="OtherSheet">Plain_2!$B$2</definedName>
<definedName name="IdSpelling">'sheet:1'!$B$4</definedName>
<definedName name="Relative">'Ops'' 점검!'!B$4</definedName>
<definedName name="Formula">SUM('Ops'' 점검!'!$B$4)</definedName>
<definedName name="External">'[Remote.xlsx]Ops'' 점검!'!$B$4</definedName>
<definedName name="Union">'Ops'' 점검!'!$B$4,'Ops'' 점검!'!$B$5</definedName>
<definedName name="ThreeD">'Ops'' 점검!:Plain_2'!$B$4</definedName>
<definedName name="Reversed">'Ops'' 점검!'!$B$5:$B$4</definedName>
<definedName name="WholeColumns">'Ops'' 점검!'!$B:$B</definedName>
<definedName name="Unqualified">$B$4</definedName>
<definedName name="UnescapedQuote">'Ops' 점검!'!$B$4</definedName>
<definedName name="LeadingZero">'Ops'' 점검!'!$B$04</definedName>
"#,
    );
    for (sheet_id, name, range) in [("sheet:1", "Quoted", "B4:B5"), ("sheet:2", "Plain", "B2")] {
        let named = read(
            &input,
            &[
                "--sheet-id",
                sheet_id,
                "--defined-name",
                name,
                "--cells-only",
            ],
        );
        let explicit = read(
            &input,
            &["--sheet-id", sheet_id, "--range", range, "--cells-only"],
        );
        assert_eq!(success(&named, 2)["read_scope"]["range"], range);
        assert_eq!(named.stdout, explicit.stdout);
    }
    for (name, code) in [
        ("quoted", "unknown_defined_name"),
        ("Plain", "unknown_defined_name"),
        ("Ambiguous", "ambiguous_defined_name"),
        ("UnknownScope", "unresolved_defined_name_scope"),
        ("MixedScope", "unresolved_defined_name_scope"),
        ("OtherSheet", "defined_name_sheet_mismatch"),
        ("IdSpelling", "unsupported_defined_name"),
        ("Relative", "unsupported_defined_name"),
        ("Formula", "unsupported_defined_name"),
        ("External", "unsupported_defined_name"),
        ("Union", "unsupported_defined_name"),
        ("ThreeD", "unsupported_defined_name"),
        ("Reversed", "unsupported_defined_name"),
        ("WholeColumns", "unsupported_defined_name"),
        ("Unqualified", "unsupported_defined_name"),
        ("UnescapedQuote", "unsupported_defined_name"),
        ("LeadingZero", "unsupported_defined_name"),
    ] {
        failure(
            &read(&input, &["--sheet-id", "sheet:1", "--defined-name", name]),
            code,
        );
    }
}

#[test]
fn unquoted_sheet_qualifiers_allow_digit_dot_and_unicode_symbol_names() {
    for sheet in ["2026Q4", ".Ledger", "이름🧮", "AB_CD.2"] {
        let dir = TestDirectory::new("untack-named-range-unquoted");
        let input = named_fixture(
            &dir,
            [sheet, "Plain_2"],
            &format!(r#"<definedName name="Literal">{sheet}!$B$4</definedName>"#),
        );
        let named = read(
            &input,
            &[
                "--sheet",
                sheet,
                "--defined-name",
                "Literal",
                "--cells-only",
            ],
        );
        let explicit = read(&input, &["--sheet", sheet, "--range", "B4", "--cells-only"]);
        assert_eq!(success(&named, 0)["items"][0]["source"]["range"], "B4");
        assert_eq!(named.stdout, explicit.stdout, "{sheet}");
    }
}

#[test]
fn operators_whitespace_and_apostrophes_require_the_saved_qualifier_syntax() {
    let dir = TestDirectory::new("untack-named-range-delimiters");
    let input = named_fixture(
        &dir,
        ["East+West", "Ops 2026"],
        r#"
<definedName name="Operator">East+West!$B$4</definedName>
<definedName name="Space">Ops 2026!$B$2</definedName>
<definedName name="QuotedOperator">'East+West'!$B$4</definedName>
<definedName name="QuotedSpace">'Ops 2026'!$B$2</definedName>
"#,
    );
    for (sheet, plain, quoted, range) in [
        ("East+West", "Operator", "QuotedOperator", "B4"),
        ("Ops 2026", "Space", "QuotedSpace", "B2"),
    ] {
        failure(
            &read(&input, &["--sheet", sheet, "--defined-name", plain]),
            "unsupported_defined_name",
        );
        let named = read(
            &input,
            &["--sheet", sheet, "--defined-name", quoted, "--cells-only"],
        );
        let explicit = read(
            &input,
            &["--sheet", sheet, "--range", range, "--cells-only"],
        );
        assert_eq!(success(&named, 0)["read_scope"]["range"], range);
        assert_eq!(named.stdout, explicit.stdout, "{sheet}");
    }

    let input = named_fixture(
        &dir,
        ["Lead'", "'Tail"],
        r#"
<definedName name="TrailingQuote">'Lead'''!$B$4</definedName>
<definedName name="LeadingQuote">'''Tail'!$B$2</definedName>
"#,
    );
    for (sheet_id, name) in [("sheet:1", "TrailingQuote"), ("sheet:2", "LeadingQuote")] {
        failure(
            &read(&input, &["--sheet-id", sheet_id, "--defined-name", name]),
            "unsupported_defined_name",
        );
    }
}

#[test]
fn quoted_sheet_qualifiers_preserve_xml_whitespace_and_controls() {
    for ch in ['\t', '\n', '\r', '\u{7f}', '\u{85}'] {
        let dir = TestDirectory::new("untack-named-range-xml-characters");
        let sheet = format!("Q{ch}4");
        let encoded = format!("Q&#x{:X};4", ch as u32);
        let input = named_fixture(
            &dir,
            ["Plain", &encoded],
            &format!(
                r#"<definedName name="Quoted">'{encoded}'!$B$2</definedName>
<definedName name="Unquoted">{encoded}!$B$2</definedName>"#
            ),
        );
        let args = ["--sheet", &sheet, "--cells-only"];
        let named = read(
            &input,
            &[args.as_slice(), &["--defined-name", "Quoted"]].concat(),
        );
        let explicit = read(&input, &[args.as_slice(), &["--range", "B2"]].concat());
        let response = success(&named, 0);
        assert_eq!(response["read_scope"]["sheet_id"], "sheet:2");
        assert_eq!(response["items"][0]["source"]["range"], "B2");
        assert_eq!(named.stdout, explicit.stdout, "{sheet:?}");
        failure(
            &read(
                &input,
                &[args.as_slice(), &["--defined-name", "Unquoted"]].concat(),
            ),
            "unsupported_defined_name",
        );
    }
}

#[test]
fn a_quoted_qualifier_cannot_recover_a_malformed_xml_character() {
    for encoded in ["&#x3;", "&#x1F;", "&#xFFFE;"] {
        let dir = TestDirectory::new("untack-named-range-invalid-xml");
        let input = named_fixture(
            &dir,
            ["Plain", "Archive"],
            &format!(r#"<definedName name="Invalid">'Arch{encoded}ive'!$B$2</definedName>"#),
        );
        failure(
            &read(
                &input,
                &["--sheet-id", "sheet:2", "--defined-name", "Invalid"],
            ),
            "extraction_failed",
        );
    }
}

#[test]
fn a_named_continuation_checks_input_before_resolving_the_saved_name() {
    let dir = TestDirectory::new("untack-named-range-changed-input");
    let sheets = ["Budget", "Reserve"];
    let input = named_fixture(
        &dir,
        sheets,
        r#"<definedName name="OldName">Budget!$B$4:$B$5</definedName>"#,
    );
    let args = ["--sheet-id", "sheet:1", "--page-size", "1", "--cells-only"];
    let named = ["--defined-name", "OldName"];
    let first = read(&input, &[args.as_slice(), &named].concat());
    let page = success(&first, 2);
    let token = page["continuation"].as_str().unwrap();
    let resume = ["--continuation", token];
    let renamed = ["--defined-name", "NewName"];
    let invalid = ["--continuation", "invalid"];
    failure(
        &read(&input, &[args.as_slice(), &renamed, &invalid].concat()),
        "invalid_continuation",
    );

    let input = named_fixture(
        &dir,
        sheets,
        r#"<definedName name="NewName">Budget!$B$4:$B$5</definedName>"#,
    );
    failure(
        &read(&input, &[args.as_slice(), &named].concat()),
        "unknown_defined_name",
    );
    for selection in [named, renamed, ["--range", "B4:B5"]] {
        failure(
            &read(&input, &[args.as_slice(), &selection, &resume].concat()),
            "changed_input",
        );
    }
}

#[test]
fn a_defined_name_cannot_resolve_an_ambiguous_sheet_by_id() {
    let dir = TestDirectory::new("untack-named-range-ambiguous-sheet");
    let input = named_fixture(
        &dir,
        ["Repeated", "Repeated"],
        r#"<definedName name="Target">Repeated!$B$4</definedName>"#,
    );
    failure(
        &read(
            &input,
            &["--sheet-id", "sheet:1", "--defined-name", "Target"],
        ),
        "ambiguous_defined_name_target",
    );
}
