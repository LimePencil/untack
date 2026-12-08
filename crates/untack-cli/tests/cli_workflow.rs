//! CLI/library parity and independently specified agent workflows.

mod support;

use serde_json::Value;
use std::{
    path::Path,
    process::{Command, Output},
};
use support::{TestDirectory, fixture};
use untack_core::tables::{self, MarkdownLimits, TableOptions};
use untack_core::{
    extract::extract_path,
    limits::Limits,
    model::{CellValue, ExtractionStatus},
    query::{self, FindRequest, InspectRequest, QueryOptions, QueryResponse, ReadRequest},
};

fn cli(operation: &str, input: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg(operation)
        .arg(input)
        .args(arguments)
        .output()
        .unwrap()
}

fn decoded(output: &Output) -> Value {
    assert!(
        matches!(output.status.code(), Some(0 | 2)),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn assert_parity(output: &Output, response: &QueryResponse) {
    assert_eq!(decoded(output), serde_json::to_value(response).unwrap());
    assert_eq!(
        output.stdout,
        query::bounded_json(response, 8 * 1024 * 1024).unwrap()
    );
}

#[test]
fn calendar_find_uses_the_saved_ooxml_date_system() {
    let input = fixture("date1904");
    let response = decoded(&cli(
        "find",
        &input,
        &[
            "--query",
            "1904-03-01",
            "--calendar-dates",
            "--context",
            "0",
        ],
    ));
    assert_eq!(response["total_items"], 1);
    let item = &response["items"][0];
    assert_eq!(item["source"]["range"], "A4");
    assert_eq!(item["data"]["calendar_date"], "1904-03-01");
    assert_eq!(item["data"]["cell"]["stored"]["raw_value"]["text"], "60");
}

#[test]
fn inspect_find_read_extract_share_the_public_library_and_real_source_hash() {
    let input = fixture("agent-report");
    let limits = Limits::default();
    let workbook = extract_path(&input, &limits).unwrap();
    assert_parity(
        &cli("inspect", &input, &[]),
        &query::inspect(&workbook, &InspectRequest::default(), &limits).unwrap(),
    );
    let find_request = FindRequest {
        options: QueryOptions::default(),
        query: "총사업비".into(),
        sheet: None,
        case_sensitive: true,
        include_formulas: false,
        context_radius: 1,
    };
    let found = query::find(&workbook, &find_request, &limits).unwrap();
    assert_parity(&cli("find", &input, &["--query", "총사업비"]), &found);
    assert_eq!(found.items.len(), 1);
    assert_eq!(found.items[0].source.file_hash, workbook.source.sha256);
    assert_eq!(found.items[0].source.range.unwrap().to_string(), "A8");
    let read_request = ReadRequest {
        cells_only: false,
        options: QueryOptions::default(),
        sheet: "사업비".into(),
        range: "A8:B8".parse().unwrap(),
    };
    let read = query::read(&workbook, &read_request, &limits).unwrap();
    assert_parity(
        &cli("read", &input, &["--sheet", "사업비", "--range", "A8:B8"]),
        &read,
    );
    let total = read
        .items
        .iter()
        .find(|item| item.kind == "cell" && item.source.range.unwrap().to_string() == "B8")
        .unwrap();
    assert_eq!(total.data["formula"]["text"], "SUM(B4:B5)");
    assert_eq!(total.data["formula"]["cache"]["value"]["value"], 3000.0);
    assert_eq!(total.data["formula"]["cache"]["freshness"], "unknown");
    let extracted = cli("extract", &input, &["--format", "json"]);
    assert_eq!(
        decoded(&extracted),
        serde_json::to_value(&workbook).unwrap()
    );
    assert_eq!(
        extracted.stdout,
        query::bounded_json(&workbook, limits.max_output_bytes).unwrap()
    );
}

#[test]
fn inspect_kind_filters_before_pagination_and_binds_the_set() {
    let input = fixture("agent-report");
    let full = decoded(&cli("inspect", &input, &["--preview-cells", "0"]));
    let expected: Vec<_> = full["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "defined_name" || item["kind"] == "hyperlink")
        .collect();
    assert_eq!(expected.len(), 5);

    let options = ["--preview-cells", "0", "--page-size", "3"];
    let flags = ["--kind", "defined_name", "--kind", "hyperlink"];
    let first = cli("inspect", &input, &[options.as_slice(), &flags].concat());
    assert_eq!(first.status.code(), Some(2));
    let first = decoded(&first);
    assert_eq!(first["total_items"], 5);
    assert_eq!(first["start_index"], 0);
    assert_eq!(first["items"], serde_json::json!(expected[..3]));
    assert_eq!(first["coverage"], full["coverage"]);
    let token = first["continuation"].as_str().unwrap();
    let reordered = [
        "--kind",
        "hyperlink",
        "--kind",
        "defined_name",
        "--kind",
        "hyperlink",
    ];
    assert_eq!(
        first,
        decoded(&cli(
            "inspect",
            &input,
            &[options.as_slice(), &reordered].concat()
        ))
    );

    let resume = ["--continuation", token];
    let last = cli(
        "inspect",
        &input,
        &[options.as_slice(), &reordered, &resume].concat(),
    );
    assert_eq!(last.status.code(), Some(0));
    let last = decoded(&last);
    assert_eq!(last["total_items"], 5);
    assert_eq!(last["start_index"], 3);
    assert_eq!(last["items"], serde_json::json!(expected[3..]));
    assert!(last["continuation"].is_null());

    for changed in [&[][..], &["--kind", "hyperlink"][..]] {
        let error = cli(
            "inspect",
            &input,
            &[options.as_slice(), changed, &resume].concat(),
        );
        assert_eq!(error.status.code(), Some(1));
        assert!(error.stdout.is_empty());
        let error: Value = serde_json::from_slice(&error.stderr).unwrap();
        assert_eq!(error["error"]["code"], "changed_request");
    }
    let empty = decoded(&cli("inspect", &input, &["--kind", "Defined_Name"]));
    assert_eq!(empty["total_items"], 0);
    assert_eq!(empty["items"], serde_json::json!([]));
    assert!(empty["continuation"].is_null());
    assert_eq!(empty["coverage"], full["coverage"]);
}

#[test]
fn inspect_kind_pages_preserve_extension_elements_and_attributes() {
    let input = fixture("hancell-styles");
    let full = decoded(&cli(
        "inspect",
        &input,
        &["--preview-cells", "0", "--page-size", "1000"],
    ));
    let expected: Vec<_> = full["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "extension_element" || item["kind"] == "extension_attribute")
        .cloned()
        .collect();
    assert_eq!(expected.len(), 43);
    assert!(
        expected
            .iter()
            .any(|item| item["data"]["node_path"] == "/0/0/0")
    );

    let flags = [
        "--preview-cells",
        "0",
        "--page-size",
        "10",
        "--kind",
        "extension_element",
        "--kind",
        "extension_attribute",
    ];
    let mut actual = Vec::new();
    let mut token: Option<String> = None;
    for expected_start in (0..expected.len()).step_by(10) {
        let mut arguments = flags.to_vec();
        if let Some(token) = &token {
            arguments.extend(["--continuation", token]);
        }
        let output = cli("inspect", &input, &arguments);
        assert_eq!(output.status.code(), Some(2));
        let page = decoded(&output);
        assert_eq!(page["total_items"], expected.len());
        assert_eq!(page["start_index"], expected_start);
        assert_eq!(page["coverage"], full["coverage"]);
        actual.extend_from_slice(page["items"].as_array().unwrap());
        token = page["continuation"].as_str().map(str::to_owned);
    }
    assert!(token.is_none());
    assert_eq!(actual, expected);
}

fn read_next_to_label(label: &str, sheet: &str, label_address: &str, range: &str) -> Value {
    let input = fixture("settlement");
    let hash = "80107c72cbdc4122dad9ecb63e15486456cdbb7cef40e67374bb619e503b79e1";
    let found = decoded(&cli("find", &input, &["--query", label, "--context", "0"]));
    let items = found["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let source = &items[0]["source"];
    assert_eq!(source["file_hash"], hash);
    assert_eq!(source["range"], label_address);
    assert_eq!(source["sheet_id"], sheet);

    let read = decoded(&cli(
        "read",
        &input,
        &[
            "--sheet",
            source["sheet_id"].as_str().unwrap(),
            "--range",
            range,
            "--cells-only",
        ],
    ));
    for cell in read["items"].as_array().unwrap() {
        assert_eq!(cell["source"]["sheet_id"], sheet);
        assert_eq!(cell["source"]["file_hash"], hash);
        assert_eq!(cell["data"]["formula"]["cache"]["freshness"], "unknown");
    }
    read
}

#[test]
fn formula_context_identifies_hidden_sheet_and_distinguishes_shared_formula_text() {
    let read = read_next_to_label("Travel allowance", "sheet:2", "A3", "B3:C3");
    assert_eq!(read["read_scope"]["sheet_visibility"], "hidden");
    let cells = read["items"].as_array().unwrap();
    assert_eq!(cells.len(), 2);
    assert_eq!(cells[0]["source"]["range"], "B3");
    let master = &cells[0]["data"]["formula"];
    assert_eq!(master["kind"], "shared");
    assert_eq!(master["range"], "B3:C3");
    assert_eq!(master["shared_index"], 0);
    assert_eq!(master["text"], "B4*2");
    assert_eq!(master["cache"]["value"]["value"], 12.0);

    assert_eq!(cells[1]["source"]["range"], "C3");
    let follower = &cells[1]["data"]["formula"];
    assert_eq!(follower["shared_index"], master["shared_index"]);
    assert_eq!(follower["text"], "");
    assert_eq!(follower["derived_expression"]["value"], "C4*2");
    assert_eq!(follower["cache"]["value"]["value"], 16.0);
}

#[test]
fn formula_context_preserves_original_array_expression_and_saved_error() {
    let read = read_next_to_label("Rate adjustment", "sheet:1", "A2", "B2");
    let cells = read["items"].as_array().unwrap();
    assert_eq!(cells.len(), 1);
    assert_eq!(cells[0]["source"]["range"], "B2");
    let formula = &cells[0]["data"]["formula"];
    assert_eq!(formula["kind"], "array");
    assert_eq!(formula["range"], "B2");
    assert_eq!(formula["text"], "SUM(AdjustmentRates)");
    assert_eq!(formula["cache"]["value"]["type"], "error");
    assert_eq!(formula["cache"]["value"]["value"], "#NAME?");
}

#[test]
fn agent_can_sum_selected_evidence_and_explicitly_choose_hidden_policy() {
    let input = fixture("agent-report");
    let with_hidden = decoded(&cli(
        "read",
        &input,
        &["--sheet", "사업비", "--range", "B4:B6"],
    ));
    let visible = decoded(&cli(
        "read",
        &input,
        &["--sheet", "사업비", "--range", "B4:B6", "--exclude-hidden"],
    ));
    fn numbers(value: &Value) -> Vec<f64> {
        value["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["kind"] == "cell")
            .map(|item| item["data"]["stored"]["value"]["value"].as_f64().unwrap())
            .collect()
    }
    assert_eq!(numbers(&with_hidden), [1200.0, 1800.0, 500.0]);
    assert_eq!(numbers(&with_hidden).into_iter().sum::<f64>(), 3500.0);
    assert_eq!(numbers(&visible).into_iter().sum::<f64>(), 3000.0);
    assert_eq!(with_hidden["include_hidden"], true);
    assert_eq!(visible["include_hidden"], false);
    let hidden = cli("read", &input, &["--sheet", "보관", "--range", "B2"]);
    assert!(
        decoded(&hidden)["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == "cell")
    );
    let rejected = cli(
        "read",
        &input,
        &["--sheet", "보관", "--range", "B2", "--exclude-hidden"],
    );
    assert_eq!(rejected.status.code(), Some(1));
    assert!(rejected.stdout.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&rejected.stderr).unwrap()["error"]["code"],
        "hidden_sheet_excluded"
    );
}

#[test]
fn long_cell_text_is_recoverable_and_missing_hash_or_changed_bytes_are_rejected() {
    let input = fixture("agent-report");
    let first = cli(
        "read",
        &input,
        &[
            "--sheet",
            "사업비",
            "--range",
            "B11",
            "--text-limit",
            "1024",
        ],
    );
    assert_eq!(first.status.code(), Some(2));
    let response = decoded(&first);
    let hash = response["file_hash"].as_str().unwrap();
    let mut recovered = String::new();
    let mut offset = 0;
    loop {
        let offset_text = offset.to_string();
        let result = cli(
            "read",
            &input,
            &[
                "--sheet",
                "사업비",
                "--range",
                "B11",
                "--text-limit",
                "1024",
                "--text-offset",
                &offset_text,
                "--expected-file-hash",
                hash,
            ],
        );
        let response = decoded(&result);
        let item = response["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["kind"] == "cell")
            .unwrap();
        recovered.push_str(item["data"]["stored"]["value"]["value"].as_str().unwrap());
        let window = item["text_windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|window| window["path"] == "/stored/value/value")
            .unwrap();
        if let Some(next) = window["next_offset"].as_u64() {
            offset = next;
        } else {
            break;
        }
    }
    assert_eq!(recovered, "한글😀".repeat(2000));
    let missing_hash = cli(
        "read",
        &input,
        &[
            "--sheet",
            "사업비",
            "--range",
            "B11",
            "--text-offset",
            "1024",
        ],
    );
    assert_eq!(missing_hash.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&missing_hash.stderr).unwrap()["error"]["code"],
        "missing_expected_hash"
    );
    let changed = cli(
        "read",
        &fixture("cell-semantics"),
        &[
            "--sheet",
            "의미",
            "--range",
            "A4",
            "--text-offset",
            "1",
            "--expected-file-hash",
            hash,
        ],
    );
    assert_eq!(changed.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&changed.stderr).unwrap()["error"]["code"],
        "changed_input"
    );
}

#[test]
fn text_pointer_offset_overrides_only_the_named_long_field() {
    let input = fixture("agent-report");
    let common = [
        "--sheet-id",
        "sheet:1",
        "--range",
        "B11",
        "--cells-only",
        "--text-limit",
        "20",
    ];
    let read = |options: &[&str]| cli("read", &input, &[&common[..], options].concat());
    let baseline = decoded(&read(&[]));
    let hash = baseline["file_hash"].as_str().unwrap();
    let missing_hash = read(&["--window-offset", "/stored/source_text=1001"]);
    assert_eq!(missing_hash.status.code(), Some(1));
    assert!(missing_hash.stdout.is_empty());
    let error: Value = serde_json::from_slice(&missing_hash.stderr).unwrap();
    assert_eq!(error["error"]["code"], "missing_expected_hash");

    let source = "한글😀".repeat(2000);
    for offset in [1001, 0] {
        let pointer = format!("/stored/source_text={offset}");
        let options = [
            "--expected-file-hash",
            hash,
            "--text-offset",
            "1",
            "--window-offset",
            &pointer,
            "--window-offset",
            "/stored/type_attribute=5",
        ];
        let output = read(&options);
        assert_eq!(output.status.code(), Some(2));
        let response = decoded(&output);
        let item = &response["items"][0];
        assert_eq!(item["source"], baseline["items"][0]["source"]);
        assert_eq!(item["data"]["stored"]["type_attribute"], "inlineStr");
        let windows = item["text_windows"].as_array().unwrap();
        assert_eq!(windows.len(), 2);
        for (path, start) in [("/stored/source_text", offset), ("/stored/value/value", 1)] {
            let expected: String = source.chars().skip(start).take(20).collect();
            assert_eq!(item["data"].pointer(path).unwrap(), &expected);
            let window = windows
                .iter()
                .find(|window| window["path"] == path)
                .unwrap();
            assert_eq!(window["original_path"], path);
            assert_eq!(window["offset"], start);
            assert_eq!(window["next_offset"], start + 20);
        }
        if offset == 1001 {
            let size = output.stdout.len();
            let exact = read(&[&options[..], &["--max-output-bytes", &size.to_string()]].concat());
            assert_eq!(exact.status, output.status);
            assert_eq!(exact.stdout, output.stdout);
            let smaller = read(
                &[
                    &options[..],
                    &["--max-output-bytes", &(size - 1).to_string()],
                ]
                .concat(),
            );
            assert_eq!(smaller.status.code(), Some(1));
            assert!(smaller.stdout.is_empty());
            let error: Value = serde_json::from_slice(&smaller.stderr).unwrap();
            assert_eq!(error["error"]["code"], "output_limit");
        }
    }
}

#[test]
fn queries_reject_changed_workbooks_and_cross_operation_tokens() {
    let directory = TestDirectory::new("untack-cli-query");
    let path = directory.path.join("workbook.cell");
    std::fs::copy(fixture("settlement"), &path).unwrap();
    let find_options = [
        "--sheet",
        "Summary",
        "--query",
        "a",
        "--ignore-case",
        "--context",
        "0",
        "--page-size",
        "1",
    ];
    let read_options = [
        "--sheet",
        "Summary",
        "--range",
        "A1:B4",
        "--cells-only",
        "--page-size",
        "1",
    ];
    let requests = [
        ("find", find_options.as_slice()),
        ("read", read_options.as_slice()),
    ];
    let first_pages = requests.map(|(operation, options)| decoded(&cli(operation, &path, options)));
    let token = first_pages[0]["continuation"].as_str().unwrap();
    let second = decoded(&cli(
        "find",
        &path,
        &[find_options.as_slice(), &["--continuation", token]].concat(),
    ));
    assert_eq!(second["start_index"], 1);
    let crossed = cli(
        "inspect",
        &path,
        &["--page-size", "1", "--continuation", token],
    );
    assert_eq!(crossed.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&crossed.stderr).unwrap()["error"]["code"],
        "changed_request"
    );
    std::fs::copy(fixture("cell-semantics"), &path).unwrap();
    for ((operation, options), first) in requests.into_iter().zip(first_pages) {
        for (flag, field) in [
            ("--continuation", "continuation"),
            ("--expected-file-hash", "file_hash"),
        ] {
            let value = first[field].as_str().unwrap();
            let rejected = cli(operation, &path, &[options, &[flag, value]].concat());
            assert_eq!(rejected.status.code(), Some(1), "{operation} {flag}");
            assert!(rejected.stdout.is_empty(), "{operation} {flag}");
            assert_eq!(
                serde_json::from_slice::<Value>(&rejected.stderr).unwrap()["error"]["code"],
                "changed_input",
                "{operation} {flag}"
            );
        }
    }
}

#[test]
fn canonical_budget_failure_keeps_stdout_empty_and_partial_exit_is_distinct() {
    let too_small = cli(
        "extract",
        &fixture("agent-report"),
        &["--max-output-bytes", "256"],
    );
    assert_eq!(too_small.status.code(), Some(1));
    assert!(too_small.stdout.is_empty());
    let error: Value = serde_json::from_slice(&too_small.stderr).unwrap();
    assert_eq!(error["error"]["code"], "output_limit");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("inspect")
    );
    let partial = cli("inspect", &fixture("unsupported-features"), &[]);
    assert_eq!(partial.status.code(), Some(2));
    assert_eq!(decoded(&partial)["extraction_status"], "partial");
    let invalid = cli(
        "read",
        &fixture("agent-report"),
        &["--sheet", "사업비", "--range", "A0"],
    );
    assert_eq!(invalid.status.code(), Some(1));
    assert!(invalid.stdout.is_empty());
    let invalid_arguments = Command::new(env!("CARGO_BIN_EXE_untack"))
        .args(["find", "--unknown"])
        .output()
        .unwrap();
    assert_eq!(invalid_arguments.status.code(), Some(1));
    assert!(invalid_arguments.stdout.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&invalid_arguments.stderr).unwrap()["error"]["code"],
        "invalid_arguments"
    );
    let workbook = extract_path(fixture("cell-semantics"), &Limits::default()).unwrap();
    assert!(matches!(
        workbook.extraction_status,
        ExtractionStatus::CompleteForSupportedScope | ExtractionStatus::Partial
    ));
    assert!(
        workbook
            .sheets
            .iter()
            .flat_map(|sheet| &sheet.cells)
            .any(|cell| matches!(cell.stored.value, Some(CellValue::Number(0.0))))
    );
}

#[test]
fn optional_tables_and_markdown_match_library_and_fail_with_read_recovery() {
    let input = fixture("agent-tables");
    let workbook = extract_path(&input, &Limits::default()).unwrap();
    let suggested = cli("tables", &input, &[]);
    assert_eq!(
        decoded(&suggested),
        serde_json::to_value(tables::suggest_tables(&workbook, &TableOptions::default()).unwrap())
            .unwrap()
    );
    let selected = cli("tables", &input, &["--sheet", "표문맥"]);
    assert_eq!(
        decoded(&selected)["candidates"],
        decoded(&suggested)["candidates"]
    );
    let read = cli(
        "read-table",
        &input,
        &["--sheet", "표문맥", "--range", "A1:C10"],
    );
    let rendered = tables::read_table(
        &workbook,
        &workbook.sheets[0].id,
        "A1:C10".parse().unwrap(),
        &MarkdownLimits::default(),
    )
    .unwrap();
    assert_eq!(decoded(&read), serde_json::to_value(&rendered).unwrap());
    assert_eq!(
        read.stdout,
        query::bounded_json(&rendered, 128 * 1024).unwrap()
    );
    let explicit_markdown = cli(
        "read-table",
        &input,
        &[
            "--sheet",
            "표문맥",
            "--range",
            "A1:C10",
            "--format",
            "markdown",
        ],
    );
    assert_eq!(explicit_markdown.status.code(), read.status.code());
    assert_eq!(explicit_markdown.stdout, read.stdout);
    assert!(explicit_markdown.stderr.is_empty());
    assert_eq!(rendered.cell_sources.len(), 30);
    assert!(rendered.markdown.contains("hidden"));
    let too_large = cli(
        "read-table",
        &input,
        &["--sheet", "표문맥", "--range", "A1:C10", "--max-rows", "1"],
    );
    assert_eq!(too_large.status.code(), Some(1));
    assert!(too_large.stdout.is_empty());
    let error: Value = serde_json::from_slice(&too_large.stderr).unwrap();
    assert_eq!(error["error"]["code"], "table_request_failed");
    assert!(error["error"]["message"].as_str().unwrap().contains("read"));
}

#[test]
fn table_header_support_includes_formulas_without_saved_results() {
    use std::{fs::File, io::Write};
    use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

    let directory = TestDirectory::new("untack-table-header-support");
    for (name, cache_xml, cache_state) in [
        ("uncached.xlsx", "", "missing"),
        ("cached-zero.xlsx", "<v>0.00</v>", "text"),
    ] {
        let source = directory.path.join(name);
        let mut template = ZipArchive::new(File::open(fixture("agent-tables")).unwrap()).unwrap();
        let mut workbook = ZipWriter::new(File::create(&source).unwrap());
        for index in 0..template.len() {
            let part = template.by_index(index).unwrap();
            let part_name = part.name().unwrap();
            if part_name == "xl/worksheets/sheet1.xml" {
                workbook
                    .start_file(part_name, SimpleFileOptions::default())
                    .unwrap();
                write!(
                    workbook,
                    r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<sheetData>
  <row r="1"><c r="A1" t="inlineStr"><is><t>Reserve budget</t></is></c></row>
  <row r="2"><c r="A2" t="inlineStr"><is><t>Item</t></is></c><c r="B2" t="inlineStr"><is><t>Amount</t></is></c></row>
  <row r="3" hidden="1"><c r="A3" t="inlineStr"><is><t>Contingency</t></is></c><c r="B3"><f>SUM(A3)</f>{cache_xml}</c></row>
</sheetData><mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells></worksheet>"#
                )
                .unwrap();
            } else {
                workbook.raw_copy_file(part).unwrap();
            }
        }
        workbook.finish().unwrap();

        let read = decoded(&cli(
            "read",
            &source,
            &["--sheet", "표문맥", "--range", "B3", "--cells-only"],
        ));
        let supporting_cell = &read["items"][0];
        let cache = &supporting_cell["data"]["formula"]["cache"];
        assert_eq!(cache["raw"]["state"], cache_state);
        if cache_state == "missing" {
            assert!(cache["value"].is_null());
        } else {
            assert_eq!(cache["raw"]["text"], "0.00");
        }
        let tables = decoded(&cli("tables", &source, &[]));
        let candidate = &tables["candidates"][0];
        assert_eq!(candidate["source"]["range"], "A1:B3");
        assert_eq!(candidate["contains_hidden_rows"], true);
        let header = &candidate["headers"][1];
        assert_eq!(header["sources"][0]["range"], "B2");
        assert_eq!(header["sources"][1], supporting_cell["source"]);
        let reason = header["uncertainty"][0].as_str().unwrap();
        assert!(
            reason.contains("stored formulas or typed saved values"),
            "{reason}"
        );
        let limitation = tables["limitations"][0].as_str().unwrap();
        assert!(
            limitation.contains("stored formulas or typed saved values"),
            "{limitation}"
        );
    }
}

#[test]
fn html_table_preserves_merge_structure_and_matches_library_json() {
    let input = fixture("agent-tables");
    let workbook = extract_path(&input, &Limits::default()).unwrap();
    let output = cli(
        "read-table",
        &input,
        &["--sheet", "표문맥", "--range", "A1:C10", "--format", "html"],
    );
    let response = decoded(&output);
    let rendered = tables::read_table_html(
        &workbook,
        &workbook.sheets[0].id,
        "A1:C10".parse().unwrap(),
        &MarkdownLimits::default(),
    )
    .unwrap();
    assert_eq!(response, serde_json::to_value(&rendered).unwrap());
    assert_eq!(
        output.stdout,
        query::bounded_json(&rendered, 128 * 1024).unwrap()
    );
    assert!(response.get("markdown").is_none());
    assert!(rendered.html.contains("colspan=\"3\""));
    assert_eq!(rendered.html.matches("개발 사업비").count(), 1);
    assert_eq!(rendered.cell_sources.len(), 30);
    assert_eq!(response["complete_for_requested_range"], true);
    assert_eq!(response["includes_hidden_sheets_rows_columns"], true);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(response["merges"][0]["rowspan"], 1);
    assert_eq!(response["merges"][0]["colspan"], 3);

    let partial_merge = cli(
        "read-table",
        &input,
        &["--sheet", "표문맥", "--range", "A1:B1", "--format", "html"],
    );
    assert_eq!(partial_merge.status.code(), Some(1));
    assert!(partial_merge.stdout.is_empty());
    let error: Value = serde_json::from_slice(&partial_merge.stderr).unwrap();
    assert_eq!(error["error"]["code"], "table_request_failed");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("merge")
    );

    let too_large = cli(
        "read-table",
        &input,
        &[
            "--sheet",
            "표문맥",
            "--range",
            "A1:C10",
            "--format",
            "html",
            "--max-rows",
            "1",
        ],
    );
    assert_eq!(too_large.status.code(), Some(1));
    assert!(too_large.stdout.is_empty());
    let error: Value = serde_json::from_slice(&too_large.stderr).unwrap();
    assert_eq!(error["error"]["code"], "table_request_failed");
    assert!(error["error"]["message"].as_str().unwrap().contains("read"));

    let partial_workbook = cli(
        "read-table",
        &fixture("unsupported-features"),
        &["--sheet", "기능", "--range", "A1", "--format", "html"],
    );
    assert_eq!(partial_workbook.status.code(), Some(2));
    let response = decoded(&partial_workbook);
    assert_eq!(response["extraction_status"], "partial");
    assert_eq!(response["complete_for_requested_range"], true);
    assert!(response["html"].as_str().unwrap().contains("저장된 값"));
}

#[test]
fn table_formats_are_validated_without_changing_extract_formats() {
    let input = fixture("agent-tables");
    for (operation, arguments) in [
        (
            "read-table",
            vec!["--sheet", "표문맥", "--range", "A1:C1", "--format", "json"],
        ),
        ("extract", vec!["--format", "html"]),
        ("extract", vec!["--format", "markdown"]),
    ] {
        let output = cli(operation, &input, &arguments);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["error"]["code"], "invalid_arguments");
    }
}

#[test]
fn base_style_records_are_recoverable_when_canonical_json_cannot_fit() {
    let input = fixture("hancell-styles");
    let limits = Limits::default();
    let workbook = extract_path(&input, &limits).unwrap();
    assert!(!workbook.styles.cell_style_formats.is_empty());
    let canonical = cli("extract", &input, &["--max-output-bytes", "256"]);
    assert_eq!(canonical.status.code(), Some(1));
    assert!(canonical.stdout.is_empty());
    let mut request = InspectRequest {
        options: QueryOptions {
            page_size: 1,
            max_output_bytes: 8192,
            ..QueryOptions::default()
        },
        preview_cells: 0,
    };
    let mut base_records = Vec::new();
    loop {
        let mut arguments = vec![
            "--page-size",
            "1",
            "--max-output-bytes",
            "8192",
            "--preview-cells",
            "0",
        ];
        if let Some(token) = &request.options.continuation {
            arguments.extend(["--continuation", token]);
        }
        let output = cli("inspect", &input, &arguments);
        let response = query::inspect(&workbook, &request, &limits).unwrap();
        assert_parity(&output, &response);
        assert!(output.stdout.len() <= 8192);
        for item in &response.items {
            if item.kind == "cell_style_format" {
                assert_eq!(item.source.file_hash, workbook.source.sha256);
                base_records.push(item.data.clone());
            }
        }
        if let Some(token) = response.continuation {
            request.options.continuation = Some(token);
        } else {
            break;
        }
    }
    assert_eq!(
        base_records,
        workbook
            .styles
            .cell_style_formats
            .iter()
            .map(|record| serde_json::to_value(record).unwrap())
            .collect::<Vec<_>>()
    );
}

#[test]
fn large_canonical_json_preserves_bytes_and_requires_room_for_the_newline() {
    use std::{fs::File, io::Write, process::Stdio};
    use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

    let directory = TestDirectory::new("untack-large-canonical-json");
    let input = directory.path.join("large.xlsx");
    let mut template = ZipArchive::new(File::open(fixture("settlement")).unwrap()).unwrap();
    let mut workbook = ZipWriter::new(File::create(&input).unwrap());
    for index in 0..template.len() {
        let part = template.by_index(index).unwrap();
        let name = part.name().unwrap();
        if name != "xl/worksheets/sheet1.xml" {
            workbook.raw_copy_file(part).unwrap();
            continue;
        }
        workbook
            .start_file(
                name,
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
            )
            .unwrap();
        workbook
            .write_all(br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#)
            .unwrap();
        let text = "저장 &quot;한\\셀&quot; &#10;".repeat(100);
        for row in 1..=2_500 {
            write!(
                workbook,
                r#"<row r="{row}"><c r="A{row}" t="inlineStr"><is><t>{text}</t></is></c></row>"#
            )
            .unwrap();
        }
        workbook.write_all(b"</sheetData></worksheet>").unwrap();
    }
    workbook.finish().unwrap();

    let limits = Limits {
        max_output_bytes: 32 * 1024 * 1024,
        ..Limits::default()
    };
    let limits_path = directory.path.join("limits.json");
    std::fs::write(&limits_path, serde_json::to_vec(&limits).unwrap()).unwrap();
    let workbook = extract_path(&input, &limits).unwrap();
    let expected = query::bounded_json(&workbook, limits.max_output_bytes).unwrap();
    assert!(expected.len() as u64 > Limits::default().max_output_bytes);
    assert!(expected.ends_with(b"\n"));

    let extract = |max_bytes: usize| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_untack"));
        command.arg("extract").arg(&input).args([
            "--limits",
            limits_path.to_str().unwrap(),
            "--max-output-bytes",
            &max_bytes.to_string(),
        ]);
        command
    };
    let accepted = extract(expected.len()).output().unwrap();
    assert_eq!(accepted.status.code(), Some(0));
    assert!(accepted.stderr.is_empty());
    assert_eq!(accepted.stdout, expected);

    let rejected = extract(expected.len() - 1).output().unwrap();
    assert_eq!(rejected.status.code(), Some(1));
    assert!(rejected.stdout.is_empty());
    let error: Value = serde_json::from_slice(&rejected.stderr).unwrap();
    assert_eq!(error["error"]["code"], "output_limit");

    let mut unwritable = extract(expected.len())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(unwritable.stdout.take());
    let failed = unwritable.wait_with_output().unwrap();
    assert_eq!(failed.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&failed.stderr).unwrap();
    assert_eq!(error["error"]["code"], "stdout_io");
}

#[test]
fn cells_only_read_matches_library_and_retains_formula_evidence() {
    let input = fixture("agent-report");
    let limits = Limits::default();
    let book = extract_path(&input, &limits).unwrap();
    let request = ReadRequest {
        cells_only: true,
        options: QueryOptions::default(),
        sheet: "사업비".into(),
        range: "A8:B8".parse().unwrap(),
    };
    let response = query::read(&book, &request, &limits).unwrap();
    assert_parity(
        &cli(
            "read",
            &input,
            &["--sheet", "사업비", "--range", "A8:B8", "--cells-only"],
        ),
        &response,
    );
    assert!(response.items.iter().all(|item| item.kind == "cell"));
    assert_eq!(response.items.len(), 2);
    assert_eq!(response.items[1].data["formula"]["text"], "SUM(B4:B5)");
    assert_eq!(
        response.items[1].data["formula"]["cache"]["freshness"],
        "unknown"
    );
    assert_eq!(response.read_scope.unwrap().sheet_id, "sheet:1");
}

#[test]
fn whole_axis_queries_share_sparse_pages_with_expanded_ranges() {
    let input = fixture("sparse-bounds");
    let full = "A1:XFD1048576";
    for operation in ["read", "chunks"] {
        let run = |range, continuation: Option<&str>| {
            let mut arguments = vec![
                "--sheet-id",
                "sheet:1",
                "--range",
                range,
                "--page-size",
                "1",
            ];
            if operation == "read" {
                arguments.push("--cells-only");
            } else {
                arguments.extend(["--chunk-bytes", "8"]);
            }
            if let Some(token) = continuation {
                arguments.extend(["--continuation", token]);
            }
            cli(operation, &input, &arguments)
        };
        let expanded = run(full, None);
        assert_eq!(expanded.status.code(), Some(2), "{operation}");
        let first = decoded(&expanded);
        let token = first["continuation"].as_str().unwrap();
        let last = run(full, Some(token));
        assert_eq!(last.status.code(), Some(0), "{operation}");
        for shorthand in ["$a:$XFD", "$1:$1048576"] {
            assert_eq!(run(shorthand, None).stdout, expanded.stdout);
            assert_eq!(run(shorthand, Some(token)).stdout, last.stdout);
        }
    }
    let hash = untack_core::images::sha256_hex(&std::fs::read(&input).unwrap());
    let citation = format!("sha256:{hash}!sheet:1!A1:A1048576");
    for operation in ["view", "read-table"] {
        let run = |range| {
            cli(
                operation,
                &input,
                &["--sheet-id", "sheet:1", "--range", range],
            )
        };
        let explicit = run("A1:A1048576");
        let shorthand = run("A:A");
        assert_eq!(shorthand.status.code(), Some(1));
        assert_eq!(shorthand.stdout, explicit.stdout);
        assert_eq!(shorthand.stderr, explicit.stderr);
        let error: Value = serde_json::from_slice(&shorthand.stderr).unwrap();
        assert_eq!(error["error"]["code"], "table_request_failed");
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains(&citation), "{message}");
        assert!(message.contains("read --cells-only"), "{message}");
        assert!(message.contains("1048576 > 100"), "{message}");
    }
}

#[test]
fn password_read_uses_the_same_whole_axis_selection() {
    let directory = TestDirectory::new("untack-password-axis-read");
    let path = directory.path.join("encrypted.xlsx");
    let password = directory.path.join("password");
    let secret = "authored-axis-password";
    let bytes =
        msoffice_crypto::encrypt_ooxml(&std::fs::read(fixture("sparse-bounds")).unwrap(), secret)
            .unwrap();
    let expected_hash = untack_core::images::sha256_hex(&bytes);
    std::fs::write(&path, bytes).unwrap();
    std::fs::write(&password, secret).unwrap();
    let run = |range| {
        cli(
            "read",
            &path,
            &[
                "--password-file",
                password.to_str().unwrap(),
                "--sheet-id",
                "sheet:1",
                "--cells-only",
                "--range",
                range,
            ],
        )
    };
    let expanded = run("XFD1:XFD1048576");
    assert_eq!(expanded.status.code(), Some(0));
    let shorthand = run("$XFD:$XFD");
    assert_eq!(shorthand.stdout, expanded.stdout);
    let page = decoded(&shorthand);
    assert_eq!(page["file_hash"], expected_hash);
    assert_eq!(page["items"][0]["source"]["range"], "XFD1048576");
}

#[test]
fn cells_only_read_reports_extraction_failure_before_invalid_range() {
    let directory = TestDirectory::new("untack-cells-only-read");
    let malformed = directory.path.join("invalid.xlsx");
    std::fs::write(&malformed, b"invalid workbook").unwrap();
    for (input, code) in [
        (fixture("agent-report"), "invalid_range"),
        (malformed, "extraction_failed"),
    ] {
        for range in ["B1:A1", "B:A"] {
            let output = cli(
                "read",
                &input,
                &["--sheet-id", "sheet:1", "--range", range, "--cells-only"],
            );
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stdout.is_empty());
            let error: Value = serde_json::from_slice(&output.stderr).unwrap();
            assert_eq!(error["error"]["code"], code);
        }
    }
}

#[test]
fn find_normalizes_decomposed_hangul_only_when_requested() {
    let input = fixture("agent-report");
    let args = ["--query", "총사업비", "--context", "0"];
    assert_eq!(decoded(&cli("find", &input, &args))["total_items"], 0);

    let response = decoded(&cli(
        "find",
        &input,
        &[args.as_slice(), &["--normalize-nfc"]].concat(),
    ));
    assert_eq!(response["total_items"], 1);
    let item = &response["items"][0];
    assert_eq!(item["source"]["sheet_id"], "sheet:1");
    assert_eq!(item["source"]["range"], "A8");
    assert_eq!(item["source"]["file_hash"], response["file_hash"]);
    assert_eq!(item["data"]["cell"]["stored"]["value"]["value"], "총사업비");
}

#[test]
fn normalized_find_pages_through_composed_and_decomposed_accents() {
    let input =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/csv-import-native.cell");
    let legacy = decoded(&cli("find", &input, &["--query", "café", "--context", "0"]));
    assert_eq!(legacy["total_items"], 1);
    assert_eq!(legacy["items"][0]["source"]["range"], "B3");

    let query = [
        "--query",
        "CAFE\u{301}",
        "--ignore-case",
        "--sheet-id",
        "sheet1",
        "--context",
        "0",
        "--page-size",
        "1",
    ];
    let first = cli(
        "find",
        &input,
        &[query.as_slice(), &["--normalize-nfc"]].concat(),
    );
    assert_eq!(first.status.code(), Some(2));
    let first = decoded(&first);
    assert_eq!(first["total_items"], 2);
    let item = &first["items"][0];
    assert_eq!(item["source"]["range"], "B3");
    assert_eq!(item["data"]["cell"]["stored"]["value"]["value"], "café");

    let token = first["continuation"].as_str().unwrap();
    let second = decoded(&cli(
        "find",
        &input,
        &[
            query.as_slice(),
            &["--normalize-nfc", "--continuation", token],
        ]
        .concat(),
    ));
    assert_eq!(second["start_index"], 1);
    assert!(second["continuation"].is_null());
    let item = &second["items"][0];
    assert_eq!(item["source"]["range"], "B4");
    assert_eq!(
        item["data"]["cell"]["stored"]["value"]["value"],
        "cafe\u{301}"
    );

    let wrong_mode = cli(
        "find",
        &input,
        &[query.as_slice(), &["--continuation", token]].concat(),
    );
    assert_eq!(wrong_mode.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&wrong_mode.stderr).unwrap();
    assert_eq!(error["error"]["code"], "changed_request");
}

#[test]
fn find_annotations_cites_saved_drawing_and_cell_note() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    let native = directory.join("drawings-native.cell");
    assert_eq!(
        decoded(&cli("find", &native, &["--query", "Review note"]))["total_items"],
        0
    );
    let response = decoded(&cli(
        "find",
        &native,
        &[
            "--query",
            "review note",
            "--ignore-case",
            "--annotations",
            "--sheet-id",
            "sheet1",
        ],
    ));
    assert_eq!(response["operation"], "find");
    assert_eq!(response["total_items"], 1);
    let item = &response["items"][0];
    assert_eq!(item["kind"], "annotation_match");
    assert_eq!(item["source"]["file_hash"], response["file_hash"]);
    assert_eq!(item["source"]["sheet_id"], "sheet1");
    assert_eq!(item["source"]["range"], "D3:E5");
    assert_eq!(item["data"]["kind"], "drawing");
    assert_eq!(item["data"]["source_part"], "Workbook");
    assert_eq!(item["data"]["anchor"], "D3:E5");
    assert_eq!(item["data"]["drawing_index"], 0);
    assert_eq!(item["data"]["paragraph_index"], 0);
    assert_eq!(item["data"]["text"], "Review note");
    assert!(item["data"].get("cell").is_none());
    assert!(item["data"].get("context").is_none());

    let clipped = decoded(&cli(
        "find",
        &native,
        &[
            "--query",
            "Review note",
            "--annotations",
            "--text-limit",
            "1",
        ],
    ));
    let item = &clipped["items"][0];
    assert_eq!(item["data"]["text"], "R");
    assert_eq!(item["data"]["anchor"], "D3:E5");
    assert_eq!(item["source"]["range"], "D3:E5");

    let hidden_args = ["--query", "Hidden drawing content", "--annotations"];
    let hidden = decoded(&cli("find", &native, &hidden_args));
    assert_eq!(hidden["items"][0]["source"]["range"], "D14:E16");
    assert_eq!(hidden["items"][0]["data"]["hidden"], true);
    let visible = decoded(&cli(
        "find",
        &native,
        &[&hidden_args[..], &["--exclude-hidden"]].concat(),
    ));
    assert_eq!(visible["total_items"], 0);

    let note = decoded(&cli(
        "find",
        &directory.join("drawings-long-biff8.xls"),
        &[
            "--query",
            "Cell note separate from drawings",
            "--annotations",
        ],
    ));
    assert_eq!(note["total_items"], 1);
    assert_eq!(note["items"][0]["source"]["range"], "B2");
    assert_eq!(note["items"][0]["data"]["kind"], "comment");
    assert_eq!(note["items"][0]["data"]["source_part"], "Workbook");
    assert_eq!(note["items"][0]["data"]["author"], "Untack QA");
}

#[test]
fn find_annotations_pages_keep_cell_order_and_bind_annotation_mode() {
    let input =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/drawings-native.cell");
    let request = ["--query", "e", "--page-size", "1", "--sheet-id", "sheet1"];
    let cells = decoded(&cli("find", &input, &request));
    let enabled = [&request[..], &["--annotations"]].concat();
    let combined = decoded(&cli("find", &input, &enabled));
    assert_eq!(cells["items"], combined["items"]);
    assert_eq!(cells["total_items"], 2);
    assert_eq!(combined["total_items"], 6);

    for (args, previous) in [(&request[..], &combined), (&enabled, &cells)] {
        let token = previous["continuation"].as_str().unwrap();
        let result = cli("find", &input, &[args, &["--continuation", token]].concat());
        assert_eq!(result.status.code(), Some(1));
        let error: Value = serde_json::from_slice(&result.stderr).unwrap();
        assert_eq!(error["error"]["code"], "changed_request");
    }

    let mut page = combined;
    for (index, expected) in ["A1", "B2", "D3:E5", "F8:G10", "F8:G10", "D14:E16"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(page["start_index"], index);
        assert_eq!(page["items"][0]["source"]["range"], expected);
        if index == 5 {
            assert!(page["continuation"].is_null());
        } else {
            let token = page["continuation"].as_str().unwrap();
            page = decoded(&cli(
                "find",
                &input,
                &[&enabled[..], &["--continuation", token]].concat(),
            ));
        }
    }
}
