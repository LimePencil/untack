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
    run("read", input, args)
}

fn run(operation: &str, input: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg(operation)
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
fn escaped_sheet_names_use_the_visible_spelling_and_preserve_saved_evidence() {
    let directory = TestDirectory::new("untack-escaped-sheet-name");
    let raw_name = "Ops_x005F_x0041_";
    let name = "Ops_x0041_";
    let malformed_name = "Reserve_xD800__x0041_";
    let definition = "'Ops_x005F_x0041_'!$B$4:$B$5";
    let input = named_fixture(
        &directory,
        [raw_name, malformed_name],
        &format!(
            r#"<definedName name="Budget">{definition}</definedName>
<definedName name="Reserve">'{malformed_name}'!$B$2</definedName>"#
        ),
    );
    let inventory = success(&run("sheets", &input, &["--name-contains", name]), 2);
    let [sheet] = inventory["sheets"].as_array().unwrap().as_slice() else {
        panic!("expected one sheet named {name}: {inventory}");
    };
    assert_eq!(sheet["id"], "sheet:1");
    assert_eq!(sheet["name"], name);
    assert_eq!(sheet["name_raw"], raw_name);

    let explicit = read(&input, &["--sheet-id", "sheet:1", "--range", "B4:B5"]);
    let named = read(&input, &["--sheet", name, "--defined-name", "Budget"]);
    let response = success(&named, 2);
    assert_eq!(named.stdout, explicit.stdout);
    assert_eq!(response["items"][0]["source"]["range"], "B4");
    failure(
        &read(&input, &["--sheet", raw_name, "--range", "B4:B5"]),
        "unknown_sheet",
    );

    let extracted = success(&run("extract", &input, &["--format", "json"]), 2);
    assert_eq!(extracted["sheets"][0]["name"], name);
    assert_eq!(extracted["sheets"][0]["name_raw"], raw_name);
    assert_eq!(extracted["sheets"][1]["name"], malformed_name);
    assert!(extracted["sheets"][1].get("name_raw").is_none());
    assert_eq!(extracted["defined_names"][0]["definition"], definition);
    assert_eq!(
        success(
            &read(
                &input,
                &["--sheet", malformed_name, "--defined-name", "Reserve"],
            ),
            2,
        )["items"][0]["source"]["range"],
        "B2"
    );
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

#[test]
fn named_table_and_view_match_explicit_json_documents_receipts_and_budgets() {
    let directory = TestDirectory::new("untack-named-table-output");
    let input = fixture("agent-report");
    let hash = untack_core::images::sha256_hex(&fs::read(&input).unwrap());
    for (operation, format, options) in [
        ("read-table", "markdown", &["--sheet", "사업비"][..]),
        (
            "read-table",
            "html",
            &["--sheet-id", "sheet:1", "--format", "html"],
        ),
        ("view", "html", &["--sheet-id", "sheet:1"]),
    ] {
        let explicit = [options, &["--range", "B4:B5"]].concat();
        let named = [options, &["--defined-name", "BudgetRecords"]].concat();
        let expected = run(operation, &input, &explicit);
        let actual = run(operation, &input, &named);
        let rendered = success(&actual, 0);
        assert_eq!(actual.stdout, expected.stdout);
        assert_eq!(rendered["source"]["file_hash"], hash);
        assert_eq!(rendered["source"]["sheet_id"], "sheet:1");
        assert_eq!(rendered["source"]["range"], "B4:B5");
        let budget = actual.stdout.len();
        let with_budget = |bytes: usize| {
            run(
                operation,
                &input,
                &[
                    named.as_slice(),
                    &["--max-output-bytes", &bytes.to_string()],
                ]
                .concat(),
            )
        };
        assert_eq!(with_budget(budget).stdout, actual.stdout);
        failure(&with_budget(budget - 1), "table_request_failed");

        let path = directory.path.join(format!("{operation}.{format}"));
        let output = ["--output", path.to_str().unwrap()];
        let prior = run(operation, &input, &[explicit.as_slice(), &output].concat());
        let document = fs::read(&path).unwrap();
        let saved = run(operation, &input, &[named.as_slice(), &output].concat());
        let receipt = success(&saved, 0);
        assert_eq!(saved.stdout, prior.stdout);
        assert_eq!(fs::read(&path).unwrap(), document);
        assert_eq!(receipt["source"], rendered["source"]);
        assert_eq!(receipt["bytes"], document.len());
        assert_eq!(receipt["format"], format);
        if operation == "view" {
            assert_eq!(receipt["formula_view"], "saved_values");
        }
        let budget = saved.stdout.len().max(document.len());
        let save_with_budget = |bytes: usize| {
            run(
                operation,
                &input,
                &[
                    named.as_slice(),
                    &output,
                    &["--max-output-bytes", &bytes.to_string()],
                ]
                .concat(),
            )
        };
        assert_eq!(save_with_budget(budget).stdout, saved.stdout);
        fs::write(&path, b"previous report").unwrap();
        let error = if budget == document.len() {
            "table_request_failed"
        } else {
            "output_limit"
        };
        failure(&save_with_budget(budget - 1), error);
        assert_eq!(fs::read(&path).unwrap(), b"previous report");
    }
}

#[test]
fn invalid_named_tables_and_views_preserve_existing_and_absent_destinations() {
    let directory = TestDirectory::new("untack-named-table-invalid");
    let input = named_fixture(
        &directory,
        ["Budget", "Reserve"],
        r#"<definedName name="Ambiguous">Budget!$B$4</definedName>
<definedName name="Ambiguous" localSheetId="0">Budget!$B$5</definedName>
<definedName name="Formula">SUM(Budget!$B$4:$B$5)</definedName>
<definedName name="Mismatch">Reserve!$B$2</definedName>"#,
    );
    let existing = directory.path.join("existing.html");
    let absent = directory.path.join("absent.html");
    fs::write(&existing, b"previous report").unwrap();
    for operation in ["read-table", "view"] {
        for (name, error) in [
            ("Ambiguous", "ambiguous_defined_name"),
            ("Formula", "unsupported_defined_name"),
            ("Mismatch", "defined_name_sheet_mismatch"),
        ] {
            for target in [&existing, &absent] {
                failure(
                    &run(
                        operation,
                        &input,
                        &[
                            "--sheet-id",
                            "sheet:1",
                            "--defined-name",
                            name,
                            "--output",
                            target.to_str().unwrap(),
                        ],
                    ),
                    error,
                );
                assert_eq!(fs::read(&existing).unwrap(), b"previous report");
                assert!(!absent.exists());
            }
        }
    }
    assert_eq!(fs::read_dir(&directory.path).unwrap().count(), 2);
}

#[test]
fn named_table_arguments_require_one_selection_and_keep_explicit_error_order() {
    let input = fixture("agent-report");
    let native =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/ledger-native.cell");
    for operation in ["read-table", "view"] {
        for args in [
            &["--defined-name", "BudgetRecords"][..],
            &["--sheet-id", "sheet:1"],
            &[
                "--sheet-id",
                "sheet:1",
                "--range",
                "B4:B5",
                "--defined-name",
                "BudgetRecords",
            ],
        ] {
            failure(&run(operation, &input, args), "invalid_arguments");
        }
        failure(
            &run(
                operation,
                &input,
                &["--sheet-id", "missing", "--range", "bogus"],
            ),
            "unknown_sheet",
        );
        failure(
            &run(
                operation,
                &input,
                &["--sheet-id", "sheet:1", "--range", "bogus"],
            ),
            "invalid_range",
        );
        failure(
            &run(
                operation,
                &native,
                &["--sheet-id", "sheet2", "--defined-name", "BudgetRecords"],
            ),
            "unsupported_defined_name",
        );
    }
}

#[test]
fn named_table_views_cite_the_original_encrypted_workbook() {
    let directory = TestDirectory::new("untack-named-table-encrypted");
    let password = "authored table test password";
    let password_file = directory.path.join("password.txt");
    fs::write(&password_file, password).unwrap();
    let input = directory.path.join("named.xlsx");
    let clear = fs::read(fixture("agent-report")).unwrap();
    let encrypted = msoffice_crypto::encrypt_ooxml(&clear, password).unwrap();
    fs::write(&input, &encrypted).unwrap();
    let hash = untack_core::images::sha256_hex(&encrypted);
    let options = [
        "--sheet-id",
        "sheet:1",
        "--password-file",
        password_file.to_str().unwrap(),
    ];
    for operation in ["read-table", "view"] {
        let explicit = run(
            operation,
            &input,
            &[options.as_slice(), &["--range", "B4:B5"]].concat(),
        );
        let named = run(
            operation,
            &input,
            &[options.as_slice(), &["--defined-name", "BudgetRecords"]].concat(),
        );
        assert_eq!(success(&named, 0)["source"]["file_hash"], hash);
        assert_eq!(named.stdout, explicit.stdout);
    }
}
