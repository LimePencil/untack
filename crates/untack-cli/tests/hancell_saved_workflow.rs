use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const NATIVE: (&str, &str, &str) = (
    "ledger-native.cell",
    "14a19d17da924abe2e47be16cdff3305e51b61045cd0367f1ed62e5f6b893951",
    "han_cell2010_binary",
);
const OOXML: (&str, &str, &str) = (
    "ledger-ooxml.cell",
    "9ce219274647702c97adbdf0d2de85736f6e3671d0e56da8cdbb2ba530894615",
    "ooxml_spreadsheet",
);

fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/hancell")
        .join(name)
}

fn checked(output: Output, operation: &str) -> Vec<u8> {
    assert!(
        matches!(output.status.code(), Some(0 | 2)),
        "{operation}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    output.stdout
}

fn cli(input: &Path, operation: &str, arguments: &[&str]) -> Vec<u8> {
    checked(
        Command::new(env!("CARGO_BIN_EXE_untack"))
            .arg(operation)
            .arg(input)
            .args(arguments)
            .output()
            .unwrap(),
        operation,
    )
}

fn decoded(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

fn cell<'a>(response: &'a Value, address: &str) -> &'a Value {
    response["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["data"]["address"] == address)
        .unwrap()
}

#[test]
fn hancell_exact_sheet_ids_distinguish_a_hidden_sheet_named_like_an_id() {
    let path = sample("sheet-identity-native.cell");
    let sheets = decoded(&cli(&path, "sheets", &[]));
    let hash = sheets["file_hash"].as_str().unwrap();
    let listed = sheets["sheets"].as_array().unwrap();
    assert_eq!(listed[0]["name"], "Renamed value 한글");
    assert_eq!(listed[0]["id"], "sheet1");
    assert_eq!(listed[3]["name"], "sheet1");
    assert_eq!(listed[3]["id"], "sheet4");
    assert_eq!(listed[3]["visibility"], "hidden");

    let ambiguous = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("read")
        .arg(&path)
        .args(["--sheet", "sheet1", "--range", "A1", "--cells-only"])
        .output()
        .unwrap();
    assert_eq!(ambiguous.status.code(), Some(1));
    assert!(ambiguous.stdout.is_empty());
    assert_eq!(
        decoded(&ambiguous.stderr)["error"]["code"],
        "ambiguous_sheet"
    );

    for (sheet, expected) in [("sheet1", 73.0), ("sheet4", 37.0)] {
        let read = decoded(&cli(
            &path,
            "read",
            &["--sheet-id", sheet, "--range", "A1", "--cells-only"],
        ));
        let item = cell(&read, "A1");
        assert_eq!(item["source"]["sheet_id"], sheet);
        assert_eq!(item["source"]["file_hash"], hash);
        assert_eq!(item["data"]["stored"]["value"]["value"], expected);
    }
}

#[test]
fn hancell_keeps_raw_escapes_and_searches_the_quoted_sheet_formula() {
    let path = sample("sheet-identity-ooxml.cell");
    let read = decoded(&cli(
        &path,
        "read",
        &["--sheet", "First ledger", "--range", "C1", "--cells-only"],
    ));
    let item = cell(&read, "C1");
    let formula = &item["data"]["formula"];
    assert_eq!(
        formula["text"],
        "SUM(sheet1!A1,'Renamed value 한글'!A1,'Rate''s _x005F_x0041_ 🚀'!A1)"
    );
    assert_eq!(
        formula["derived_expression"]["value"],
        "SUM(sheet1!A1,'Renamed value 한글'!A1,'Rate''s _x0041_ 🚀'!A1)"
    );
    assert_eq!(formula["cache"]["value"]["value"], 257.0);
    let found = decoded(&cli(
        &path,
        "find",
        &[
            "--query",
            "Rate''s _x0041_ 🚀",
            "--formulas",
            "--context",
            "0",
        ],
    ));
    assert_eq!(found["total_items"], 1);
    assert_eq!(found["items"][0]["source"], item["source"]);
}

#[test]
fn hancell_csv_import_saves_typed_values_and_literal_unicode() {
    let mut markdown = None;
    for (file, hash, sheet_id) in [
        (
            "csv-import-native.cell",
            "94932677d819263244ca0b8ae85f95d2424f82c25eb41e0b8b4a073fa8c18dfa",
            "sheet1",
        ),
        (
            "csv-import-ooxml.cell",
            "8f41577ab46d9b876ab0c57844139c4ed24ee0e0589be294a2d2c4dbb0fbd3fa",
            "sheet:1",
        ),
        (
            "csv-import-biff8.xls",
            "1dee6a58b6738059d6bc3b4a8eae8eeff480c804f4d643c1228953d29fb83006",
            "sheet1",
        ),
    ] {
        let path = sample(file);
        let read = decoded(&cli(
            &path,
            "read",
            &[
                "--sheet",
                "Imported Data",
                "--range",
                "A1:F8",
                "--cells-only",
            ],
        ));
        assert_eq!(read["total_items"], 22);
        for (address, kind, value) in [
            ("A2", "number", json!(42.0)),
            ("B2", "string", json!("한국, \"서울\"")),
            ("C2", "number", json!(17.125)),
            ("D2", "boolean", json!(true)),
            ("E2", "number", json!(45351.0)),
            ("F2", "string", json!("first line\n둘째 줄")),
            ("A3", "number", json!(7.0)),
            ("B3", "string", json!("café")),
            ("C3", "number", json!(-2.5)),
            ("D3", "boolean", json!(false)),
            ("E3", "number", json!(1463.0)),
            ("A4", "number", json!(0.0)),
            ("B4", "string", json!("cafe\u{301}")),
            ("C4", "number", json!(1200.0)),
            ("D4", "string", json!("pending")),
            ("F4", "string", json!("<Budget & draft>")),
        ] {
            let item = cell(&read, address);
            assert_eq!(
                item["source"],
                json!({"file_hash": hash, "sheet_id": sheet_id, "range": address})
            );
            assert_eq!(
                item["data"]["stored"]["value"],
                json!({"type": kind, "value": value})
            );
        }
        let tables = decoded(&cli(&path, "tables", &["--sheet", "Imported Data"]));
        let candidates = tables["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0]["source"]["range"], "A1:F4");
        assert_eq!(candidates[0]["headers"].as_array().unwrap().len(), 6);

        let export = String::from_utf8(cli(&path, "export", &[])).unwrap();
        assert!(export.contains("2024-02-29|first line<br>둘째 줄"));
        assert!(export.contains("1904-01-02"));
        assert!(export.contains(r"\<Budget & draft\>"));
        if let Some(expected) = &markdown {
            assert_eq!(&export, expected);
        } else {
            markdown = Some(export);
        }
    }
}

#[test]
fn hancell_linked_reports_keep_saved_values_and_external_source_identity() {
    for (file, source, hash, binary) in [
        (
            "linked-report-native.cell",
            "source-native.cell",
            "b9b6911cb4b7991a4baa7826d16ee40dd24f750c5cd0373e2ce87ebfb528d14d",
            true,
        ),
        (
            "linked-report-ooxml.cell",
            "source-ooxml.cell",
            "5a79fa2df0ba5b74b3bd16d26b8c7f046a3d635e4533698a30af7d237e6494e7",
            false,
        ),
        (
            "linked-report-biff8.xls",
            "source-biff8.xls",
            "108495aae195571a661bdf3257e8e8c54f20543073a79ecd6cccdf8b14a60f16",
            true,
        ),
    ] {
        let path = sample(file);
        assert!(!sample(source).exists());
        let model = decoded(&cli(&path, "extract", &[]));
        assert_eq!(model["source"]["sha256"], hash);
        assert!(
            model["external_references"]
                .as_array()
                .unwrap()
                .iter()
                .any(|reference| reference["target"] == source)
        );
        let name = &model["defined_names"][0];
        assert_eq!(name["name"], "LocalRate");
        let definition = if binary {
            &name["attributes"]["derived_expression"]
        } else {
            &name["definition"]
        };
        assert_eq!(definition, "'Local Data'!$D$1");

        let read = decoded(&cli(
            &path,
            "read",
            &[
                "--sheet",
                "Linked Report",
                "--range",
                "B2:B7",
                "--cells-only",
            ],
        ));
        assert_eq!(read["total_items"], 6);
        for (address, value) in [
            ("B2", 23.0),
            ("B3", 46.0),
            ("B4", 42.0),
            ("B5", 7.0),
            ("B6", 18.0),
            ("B7", 26.0),
        ] {
            let item = cell(&read, address);
            assert_eq!(item["source"]["file_hash"], hash);
            assert_eq!(item["source"]["range"], address);
            assert_eq!(item["data"]["formula"]["cache"]["value"]["value"], value);
        }
        let formula = &cell(&read, "B4")["data"]["formula"];
        if binary {
            assert_eq!(
                formula["derived_expression"]["value"],
                format!("SUM('[{source}]Source Data'!$B$2:$B$3)")
            );
        } else {
            assert_eq!(formula["text"], "SUM('[1]Source Data'!$B$2:$B$3)");
        }
    }
}

#[test]
fn hancell_nexcel_save_uses_biff8_and_preserves_mixed_values() {
    let path = sample("mixed-nexcel.nxl");
    let workbook = decoded(&cli(&path, "extract", &[]));
    assert_eq!(workbook["format"], "biff8_spreadsheet");
    assert_eq!(workbook["format_version"], "BIFF8 (0x0600)");
    assert_eq!(workbook["date_system"], "excel1904");
    assert_eq!(
        workbook["source"]["sha256"],
        "f7f52b2b252459b7f030ac03eab790c88f9cf24b5a0d461f300ab329b2295d32"
    );
    let sheets = workbook["sheets"].as_array().unwrap();
    assert_eq!(
        sheets
            .iter()
            .map(|sheet| &sheet["name"])
            .collect::<Vec<_>>(),
        ["Matrix 3", "Matrix 2", "Matrix 1", "Matrix 0"]
    );

    let read = decoded(&cli(
        &path,
        "read",
        &["--sheet", "Matrix 0", "--range", "A2:B24", "--cells-only"],
    ));
    for (address, value) in [
        ("A2", json!({"type":"number", "value":-2.75})),
        ("A8", json!({"type":"string", "value":"000120"})),
        ("A10", json!({"type":"string", "value":"자료 🚀"})),
    ] {
        assert_eq!(cell(&read, address)["data"]["stored"]["value"], value);
    }
    for (address, value) in [
        ("B2", json!({"type":"number", "value":2.75})),
        ("B16", json!({"type":"error", "value":"#N/A"})),
        ("B17", json!({"type":"error", "value":"#DIV/0!"})),
    ] {
        let item = cell(&read, address);
        assert_eq!(item["source"]["range"], address);
        assert_eq!(item["data"]["formula"]["cache"]["value"], value);
    }
}

#[test]
fn hancell_long_text_can_be_recovered_through_cited_unicode_windows() {
    let path = sample("long-text-native.cell");
    let sheet = ["--sheet", "Long Text", "--cells-only"];
    let read = decoded(&cli(
        &path,
        "read",
        &[&sheet[..], &["--range", "C4"]].concat(),
    ));
    let hash = read["file_hash"].as_str().unwrap();
    assert_eq!(
        cell(&read, "C4")["data"]["formula"]["cache"]["value"]["value"],
        32765.0
    );

    let mixed = decoded(&cli(
        &path,
        "read",
        &[
            &sheet[..],
            &[
                "--range",
                "B4",
                "--text-limit",
                "3",
                "--text-offset",
                "1",
                "--window-offset",
                "/stored/source_text=1001",
                "--expected-file-hash",
                hash,
            ],
        ]
        .concat(),
    ));
    let stored = &cell(&mixed, "B4")["data"]["stored"];
    assert_eq!(stored["source_text"], "이🚀데");
    assert_eq!(stored["value"]["value"], "데이🚀");
    assert_eq!(stored["raw_value"]["text"], "3");

    let mut value = String::new();
    let mut offset = 0;
    let mut complete = false;
    for _ in 0..100 {
        let page = cli(
            &path,
            "read",
            &[
                &sheet[..],
                &[
                    "--range",
                    "B4",
                    "--text-limit",
                    "257",
                    "--text-offset",
                    &offset.to_string(),
                    "--expected-file-hash",
                    hash,
                    "--max-output-bytes",
                    "8200",
                ],
            ]
            .concat(),
        );
        assert!(page.len() <= 8200);
        let page = decoded(&page);
        let item = cell(&page, "B4");
        assert_eq!(item["source"]["file_hash"], hash);
        assert_eq!(item["source"]["range"], "B4");
        let window = item["text_windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|window| window["path"] == "/stored/value/value")
            .unwrap();
        let segment = item["data"]["stored"]["value"]["value"].as_str().unwrap();
        assert_eq!(window["offset"], offset);
        assert_eq!(window["total_chars"], 24574);
        value.push_str(segment);
        let Some(next) = window["next_offset"].as_u64() else {
            complete = true;
            break;
        };
        assert_eq!(next, offset + segment.chars().count() as u64);
        offset = next;
    }
    assert!(complete);
    assert_eq!(value, "🚀데이".repeat(8191) + "터");
}

#[test]
fn han_cell_filters_keep_saved_parameters_separate_from_visible_rows() {
    for (file, parameters, visible) in [
        (
            "filter-top-native.cell",
            json!({"direction":"top", "unit":"items", "quantity":2}),
            &["B4", "B7", "B8"][..],
        ),
        (
            "filter-bottom-biff8.xls",
            json!({"direction":"bottom", "unit":"percent", "quantity":40}),
            &["B2", "B5"][..],
        ),
    ] {
        let path = sample(file);
        let top = ["--sheet", "Top Filter", "--range", "B2:B8"];
        let read = decoded(&cli(&path, "read", &top));
        let ranking = read["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| !item["data"]["native_top_n"].is_null())
            .unwrap();
        assert_eq!(ranking["kind"], "binary_auto_filter_record");
        assert_eq!(ranking["data"]["source"]["record_id"], 0x9e);
        assert_eq!(ranking["data"]["column_index"], 1);
        assert_eq!(ranking["data"]["native_top_n"], parameters);
        assert_eq!(ranking["data"]["operands"], json!([]));
        assert_eq!(ranking["source"]["range"], Value::Null);

        let read = decoded(&cli(
            &path,
            "read",
            &[&top[..], &["--cells-only", "--exclude-hidden"]].concat(),
        ));
        let addresses = read["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["source"]["range"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(addresses, visible);
    }
}

#[test]
fn han_cell_rich_text_and_comment_runs_preserve_unicode_positions() {
    for file in [
        "filter-top-native.cell",
        "filter-bottom-biff8.xls",
        "filter-notes-ooxml.cell",
    ] {
        let path = sample(file);
        let read = decoded(&cli(
            &path,
            "read",
            &["--sheet", "Rich Notes", "--range", "B2:B3", "--cells-only"],
        ));
        let formatted = &cell(&read, "B2")["data"];
        let plain = &cell(&read, "B3")["data"];
        let stored = &formatted["stored"];
        assert_eq!(stored["value"], plain["stored"]["value"]);
        assert_eq!(stored["value"]["value"], "Tag 한글 🚀 end");
        assert_eq!(plain["stored"]["rich_text"], Value::Null);
        let runs = stored["rich_text"]["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 5);
        for (run, (text, start, end)) in runs.iter().zip([
            ("Tag", 0, 3),
            (" ", 3, 4),
            ("한글", 4, 6),
            (" 🚀", 6, 8),
            (" end", 8, 12),
        ]) {
            assert_eq!(run["text"], text, "{file}");
            assert_eq!(run["start_character"], start, "{file}");
            assert_eq!(run["end_character"], end, "{file}");
        }
        let comment = &formatted["comments"][0];
        assert_eq!(comment["author"], "Untack QA");
        assert_eq!(comment["text"], "Untack QA:\nReview approved.\n한글 🚀");
        assert_eq!(
            comment["rich_text"]["runs"][1]["text"],
            "Review approved.\n한글 🚀"
        );
    }
}

#[test]
fn hancell_calendar_find_cites_saved_cells_and_formula_results() {
    let native = sample("dates-1900-native.cell");
    let query = ["--query", "1900-02-28", "--context", "0"];
    assert_eq!(decoded(&cli(&native, "find", &query))["items"], json!([]));
    let response = decoded(&cli(
        &native,
        "find",
        &[&query[..], &["--calendar-dates"]].concat(),
    ));
    let items = response["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    for (item, address, date, raw) in [
        (&items[0], "B6", "1900-02-28T00:00:00", "59"),
        (&items[1], "B7", "1900-02-28T12:00:00", "59.5"),
    ] {
        assert_eq!(
            item["source"],
            json!({
                "file_hash":"ba9a883d68170967eaf568906303cde04f572e9425e3e731f1e1102f9ae5cebf",
                "sheet_id":"sheet1", "range":address,
            })
        );
        assert_eq!(item["data"]["matched_fields"], json!(["calendar_date"]));
        assert_eq!(item["data"]["calendar_date"], date);
        assert_eq!(item["data"]["cell"]["stored"]["raw_value"]["text"], raw);
    }
    let formula = decoded(&cli(
        &native,
        "find",
        &[
            "--query",
            "1904-01-01",
            "--calendar-dates",
            "--context",
            "0",
        ],
    ));
    assert_eq!(formula["total_items"], 1);
    let cached = &formula["items"][0];
    assert_eq!(cached["source"]["range"], "E7");
    assert_eq!(cached["data"]["calendar_date"], "1904-01-01");
    assert_eq!(
        cached["data"]["cell"]["formula"]["cache"]["value"]["value"],
        1462.0
    );
    assert_eq!(
        cached["data"]["cell"]["formula"]["cache"]["freshness"],
        "unknown"
    );

    for text in ["1900-02-29", "fictitious leap day"] {
        assert_eq!(
            decoded(&cli(
                &native,
                "find",
                &["--query", text, "--calendar-dates"]
            ))["items"],
            json!([])
        );
    }
    let raw = ["--query", "45292.5", "--context", "0"];
    assert_eq!(
        cli(&native, "find", &raw),
        cli(&native, "find", &[&raw[..], &["--calendar-dates"]].concat())
    );
}

#[test]
fn hancell_calendar_and_clock_exports_keep_the_saved_epoch_and_serials() {
    for (file, epoch, expected_date, saved_year, january_1904) in [
        (
            "dates-1900-native.cell",
            "excel1900",
            "1900-03-01T00:00:00",
            1900.0,
            1462.0,
        ),
        (
            "dates-1904-native.cell",
            "excel1904",
            "1904-03-02T00:00:00",
            1904.0,
            0.0,
        ),
    ] {
        let path = sample(file);
        let read = decoded(&cli(
            &path,
            "read",
            &[
                "--sheet",
                "Dates and Times",
                "--range",
                "A2:E13",
                "--cells-only",
            ],
        ));
        assert_eq!(read["read_scope"]["date_system"], epoch);
        assert_eq!(cell(&read, "B9")["data"]["stored"]["value"]["value"], 60.5);
        assert_eq!(cell(&read, "B11")["data"]["stored"]["value"]["value"], -0.5);
        for (address, number) in [("E2", saved_year), ("E7", january_1904)] {
            let item = cell(&read, address);
            assert_eq!(item["source"]["range"], address);
            assert_eq!(item["data"]["formula"]["cache"]["value"]["value"], number);
        }

        let markdown = String::from_utf8(cli(&path, "export", &[])).unwrap();
        assert!(markdown.contains(expected_date));
        assert!(markdown.contains("|12:00:00|1452:00:00"));
        assert!(markdown.contains("-0.5|-0.5|-0.5|-0.5"));
        if epoch == "excel1900" {
            assert_eq!(
                markdown
                    .matches("Excel 1900 serial 60: fictitious leap day")
                    .count(),
                3
            );
        } else {
            assert!(markdown.contains("1904-02-29T00:00:00"));
        }
    }
}

#[test]
fn hancell_calendar_midnight_rounds_on_the_gregorian_calendar() {
    let path = sample("calendar-midnight-native.cell");
    let range = ["--sheet", "Dates and Times", "--range", "B6:B8"];
    let read = decoded(&cli(&path, "read", &range));
    let serial = &cell(&read, "B7")["data"]["stored"]["value"]["value"];
    assert_eq!(serial, 59.99999999652778);
    assert_eq!(cell(&read, "B7")["source"]["range"], "B7");

    let table = decoded(&cli(&path, "read-table", &range));
    let markdown = table["markdown"].as_str().unwrap();
    assert!(markdown.contains("| 6 | 1900-02-28T23:59:59.999"));
    assert!(markdown.contains("| 7 | 1900-03-01T00:00:00"));
    assert!(markdown.contains("| 8 | &#91;Excel 1900 serial 60: fictitious leap day&#93;"));
    assert!(markdown.contains("serial: 59.99999999652778; Excel 1900"));

    let export = String::from_utf8(cli(&path, "export", &[])).unwrap();
    assert!(export.contains("1900-02-28T23:59:59.999"));
    assert!(export.contains("1900-03-01T00:00:00"));
    assert_eq!(
        export
            .matches("Excel 1900 serial 60: fictitious leap day")
            .count(),
        2
    );
}

#[test]
fn hancell_time_exports_honor_the_saved_clock_and_elapsed_units() {
    for file in [
        "timings-native.cell",
        "timings-ooxml.cell",
        "timings-biff8.xls",
    ] {
        let path = sample(file);
        let markdown = String::from_utf8(cli(&path, "export", &[])).unwrap();
        let rows: Vec<_> = markdown
            .lines()
            .filter(|line| line.starts_with("Format "))
            .map(|line| {
                let mut fields = line.rsplit('|');
                (fields.next().unwrap(), fields.next().unwrap())
            })
            .collect();
        let expected = [
            "2160:00",
            "2160:00",
            "129600",
            "03",
            "129600.125",
            "2160:00.125",
            "36:00:00.125",
            "00:59.125",
            "00:00",
            "18:00:00.125",
            "2160",
            "36",
            "12:00 PM",
            "-1.5",
            "-1.5",
            "1:00",
            "60.000",
            "2024-01-01",
            "1.5",
        ];
        assert_eq!(rows.len(), expected.len(), "{file}");
        assert_eq!(rows[8], ("00:00", "00:00"), "{file} at row 10");
        for (row, (pair, display)) in rows.into_iter().zip(expected).enumerate() {
            assert_eq!(pair, (display, display), "{file} at row {}", row + 2);
        }

        let chunks = decoded(&cli(
            &path,
            "chunks",
            &["--sheet", "Timing", "--range", "C10:D10"],
        ));
        assert_eq!(chunks["text"], "00:00\t00:00");
        assert_eq!(chunks["cells"][0]["saved_number"], "2.75");
        assert_eq!(chunks["cells"][1]["saved_number"], "2.75");

        let read = decoded(&cli(
            &path,
            "read",
            &["--sheet", "Timing", "--range", "C10:D10", "--cells-only"],
        ));
        assert_eq!(cell(&read, "C10")["data"]["stored"]["value"]["value"], 2.75);
        assert_eq!(
            cell(&read, "D10")["data"]["formula"]["cache"]["value"]["value"],
            2.75
        );
    }
}

#[test]
fn hancell_meridiem_exports_accept_saved_space_escapes() {
    let expected = [
        "12:00:00 AM",
        "03:00:00 AM",
        "12:00:00 PM",
        "09:00:00 PM",
        "12:00 AM",
        "12:00 PM",
        "09:00 PM",
        "03:00 AM",
        "03:00:00.125 PM",
        "03:00:00.25 PM",
        "03:00:00.5 PM",
        "03:00:00 PM",
        "03:00 PM",
        "03:00:00 PM",
        "09:00:00 PM",
        "03:00:00PM",
        "0.625",
        "0.625",
        "0.625",
    ];
    for file in [
        "meridiem-native.cell",
        "meridiem-ooxml.cell",
        "meridiem-biff8.xls",
    ] {
        let path = sample(file);
        let markdown = String::from_utf8(cli(&path, "export", &[])).unwrap();
        let rows: Vec<_> = markdown
            .lines()
            .filter(|line| line.starts_with("Format "))
            .map(|line| {
                let mut fields = line.rsplit('|');
                (fields.next().unwrap(), fields.next().unwrap())
            })
            .collect();
        assert_eq!(rows.len(), expected.len(), "{file}");
        for (row, (pair, display)) in rows.into_iter().zip(expected).enumerate() {
            assert_eq!(pair, (display, display), "{file} at row {}", row + 2);
        }

        let chunks = decoded(&cli(
            &path,
            "chunks",
            &["--sheet", "Timing", "--range", "C13:D13"],
        ));
        assert_eq!(chunks["text"], "03:00:00 PM\t03:00:00 PM");
        assert_eq!(chunks["cells"][0]["saved_number"], "0.625");
        assert_eq!(chunks["cells"][1]["saved_number"], "0.625");

        let read = decoded(&cli(
            &path,
            "read",
            &["--sheet", "Timing", "--range", "C13:D13", "--cells-only"],
        ));
        let c13 = cell(&read, "C13");
        assert_eq!(
            c13["data"]["style"]["number_format_code"],
            r"hh:mm:ss\ AM/PM"
        );
        assert_eq!(c13["data"]["stored"]["value"]["value"], 0.625);
        assert_eq!(
            cell(&read, "D13")["data"]["formula"]["cache"]["value"]["value"],
            0.625
        );
    }
}

#[test]
fn hancell_ooxml_formula_escapes_keep_the_saved_spelling_and_decoded_expression() {
    let path = sample("escapes-ooxml.cell");
    let read = decoded(&cli(
        &path,
        "read",
        &["--sheet", "Escapes", "--range", "C1:C16", "--cells-only"],
    ));
    for (address, saved, expression, cache) in [
        ("C1", "\"_x005F_x0041_\"", "\"_x0041_\"", "_x0041_"),
        (
            "C3",
            "\"_x005F_x005F__x005F_x0041_\"",
            "\"_x005F__x0041_\"",
            "_x005F__x0041_",
        ),
        ("C5", "\"_x005F_xD800_\"", "\"_xD800_\"", "_xD800_"),
        ("C13", "\"_x005F_x005F_\"", "\"_x005F_\"", "_x005F_"),
        (
            "C14",
            "A14&\"_x005F_x0062_\"",
            "A14&\"_x0062_\"",
            "14_x0062_",
        ),
    ] {
        let item = cell(&read, address);
        let formula = &item["data"]["formula"];
        assert_eq!(formula["text"], saved, "{address}");
        assert_eq!(
            formula["derived_expression"]["value"], expression,
            "{address}"
        );
        assert_eq!(
            formula["derived_expression"]["provenance"]["sources"][0],
            item["source"]
        );
        assert_eq!(formula["cache"]["value"]["value"], cache, "{address}");
    }
    let unsupported = &cell(&read, "C6")["data"]["formula"];
    assert_eq!(unsupported["text"], "\"_X0041_\"");
    assert_eq!(unsupported["derived_expression"], Value::Null);
    assert_eq!(cell(&read, "C13")["data"]["formula"]["kind"], "array");
    let found = decoded(&cli(
        &path,
        "find",
        &["--query", "A14&\"_x0062_\"", "--formulas", "--context", "0"],
    ));
    let hits = found["items"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["source"]["range"], "C14");
}

#[test]
fn hancell_shared_ooxml_followers_translate_the_decoded_master() {
    let path = sample("formula-escapes-shared-control.xlsx");
    let read = decoded(&cli(
        &path,
        "read",
        &["--sheet", "Escapes", "--range", "C14:C16", "--cells-only"],
    ));
    let master = cell(&read, "C14");
    assert_eq!(master["data"]["formula"]["text"], "A14&\"_x005F_x0062_\"");
    for (address, expected, cache) in [
        ("C15", "A15&\"_x0062_\"", "15_x0062_"),
        ("C16", "A16&\"_x0062_\"", "16_x0062_"),
    ] {
        let item = cell(&read, address);
        let formula = &item["data"]["formula"];
        let derived = &formula["derived_expression"];
        assert_eq!(formula["text"], "", "{address}");
        assert_eq!(derived["value"], expected, "{address}");
        assert_eq!(derived["provenance"]["sources"][0], master["source"]);
        assert_eq!(derived["provenance"]["sources"][1], item["source"]);
        assert_eq!(formula["cache"]["value"]["value"], cache, "{address}");
    }
}

#[test]
fn hancell_filtered_ranges_follow_the_visible_rows_saved_by_the_app() {
    let expected: [(&str, &[&str]); 8] = [
        (
            "Unicode Either",
            &["D7", "D8", "D9", "D10", "D11", "D13", "D15", "D18"],
        ),
        ("Below Or Above", &["D6", "D8", "D12", "D13", "D14", "D18"]),
        (
            "Fraction Range",
            &["D4", "D5", "D7", "D8", "D11", "D15", "D18"],
        ),
        ("Blank Values", &["D5", "D6", "D18"]),
        (
            "Nonblank Values",
            &[
                "D4", "D7", "D8", "D9", "D10", "D11", "D12", "D13", "D14", "D15", "D18",
            ],
        ),
        ("Literal Asterisk", &["D18"]),
        ("Plain Wildcard", &["D7", "D9", "D10", "D11", "D15", "D18"]),
        ("Two Columns", &["D10", "D18"]),
    ];
    for file in [
        "filters-native.cell",
        "filters-ooxml.cell",
        "filters-biff8.xls",
    ] {
        let path = sample(file);
        for (sheet, addresses) in expected {
            let read = decoded(&cli(
                &path,
                "read",
                &[
                    "--sheet",
                    sheet,
                    "--range",
                    "D4:D19",
                    "--cells-only",
                    "--exclude-hidden",
                ],
            ));
            let found = decoded(&cli(
                &path,
                "find",
                &[
                    "--sheet",
                    sheet,
                    "--query",
                    "Ticket ",
                    "--context",
                    "0",
                    "--exclude-hidden",
                ],
            ));
            for response in [&read, &found] {
                let ranges: Vec<_> = response["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| item["source"]["range"].as_str().unwrap())
                    .collect();
                assert_eq!(ranges.as_slice(), addresses, "{file} {sheet}");
            }
        }

        if file == "filters-ooxml.cell" {
            continue;
        }
        let model = decoded(&cli(&path, "extract", &[]));
        let sheets = model["sheets"].as_array().unwrap();
        for (sheet, value_type, comparison) in [("Blank Values", 12, 2), ("Nonblank Values", 14, 5)]
        {
            let sheet = sheets
                .iter()
                .find(|candidate| candidate["name"] == sheet)
                .unwrap();
            let criteria = sheet["binary_auto_filter_records"]
                .as_array()
                .unwrap()
                .iter()
                .find(|record| record["kind"] == "criteria")
                .unwrap();
            assert_eq!(criteria["column_index"], 0);
            let first = &criteria["operands"][0];
            assert_eq!(first["value_type"], value_type);
            assert_eq!(first["comparison_code"], comparison);
            assert_eq!(first["value"], Value::Null);
        }
    }
}

#[test]
fn hancell_defined_names_match_the_decoded_formula_spelling() {
    let path = sample("escaped-defined-name-ooxml.cell");
    let inventory = decoded(&cli(&path, "sheets", &["--name-contains", "_x0041_"]));
    let sheets = inventory["sheets"].as_array().unwrap();
    assert_eq!(sheets.len(), 2);
    assert_eq!(sheets[0]["name"], "Ops' _x005F__x0041_");
    assert_eq!(sheets[1]["name"], "Review _x0041_");
    assert!(sheets.iter().all(|sheet| sheet.get("name_raw").is_none()));

    let inspect = decoded(&cli(
        &path,
        "inspect",
        &["--page-size", "200", "--preview-cells", "0"],
    ));
    let name = inspect["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "defined_name")
        .unwrap();
    assert_eq!(name["data"]["name"], "Rate_x0041_");
    assert_eq!(name["data"]["attributes"]["name"], "Rate_x005F_x0041_");
    assert_eq!(name["data"]["definition"], "'Raw _X0041_'!$A$2");
    assert_eq!(name["data"]["scope"]["kind"], "workbook");

    let read = decoded(&cli(
        &path,
        "read",
        &["--sheet", "Index", "--range", "B6", "--cells-only"],
    ));
    let item = cell(&read, "B6");
    let formula = &item["data"]["formula"];
    assert_eq!(formula["text"], "Rate_x005F_x0041_+1");
    assert_eq!(formula["derived_expression"]["value"], "Rate_x0041_+1");
    assert_eq!(formula["cache"]["value"]["value"], 69.0);
    assert_eq!(item["source"]["file_hash"], name["source"]["file_hash"]);

    let sheet = decoded(&cli(
        &path,
        "read",
        &["--sheet", "Review _x0041_", "--range", "A2", "--cells-only"],
    ));
    assert_eq!(cell(&sheet, "A2")["data"]["stored"]["value"]["value"], 17.0);
}

#[test]
fn han_cell_ledgers_retain_saved_values_and_sheet_evidence_in_both_formats() {
    for (file, hash, format) in [NATIVE, OOXML] {
        let path = sample(file);
        let list = decoded(&cli(&path, "sheets", &[]));
        assert_eq!(list["file_hash"], hash);
        let sheets = list["sheets"].as_array().unwrap();
        let ledger = sheets
            .iter()
            .find(|sheet| sheet["name"] == "Ledger")
            .unwrap();
        let ledger_id = ledger["id"].as_str().unwrap();
        let notes = sheets
            .iter()
            .find(|sheet| sheet["name"] == "Private Notes")
            .unwrap();
        assert_eq!(notes["visibility"], "hidden");

        let model = decoded(&cli(&path, "extract", &[]));
        assert_eq!(model["source"]["sha256"], hash);
        assert_eq!(model["format"], format);
        assert_eq!(model["defined_names"][0]["name"], "LedgerTotals");
        let sheet = model["sheets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|sheet| sheet["id"] == ledger_id)
            .unwrap();
        assert_eq!(sheet["merges"][0]["range"], "A1:F1");
        assert_eq!(
            sheet["hyperlinks"][0]["target"],
            "https://example.invalid/untack"
        );

        let read = decoded(&cli(
            &path,
            "read",
            &["--sheet-id", ledger_id, "--range", "A4:F12", "--cells-only"],
        ));
        assert_eq!(
            cell(&read, "A4")["data"]["stored"]["value"]["value"],
            45292.5
        );
        assert_eq!(
            cell(&read, "B4")["data"]["stored"]["value"]["value"],
            "한글 café"
        );
        assert!(
            cell(&read, "B4")["data"]["comments"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Reviewed in HanCell.")
        );
        assert_eq!(
            cell(&read, "B10")["data"]["stored"]["value"]["value"],
            "First line\n둘째 줄"
        );
        assert_eq!(
            cell(&read, "E6")["data"]["formula"]["cache"]["value"]["value"],
            -2.5
        );
        let total = cell(&read, "E8");
        assert_eq!(
            total["source"],
            json!({"file_hash":hash, "sheet_id":ledger_id,"range":"E8"})
        );
        assert_eq!(total["data"]["formula"]["cache"]["value"]["value"], 12.5);
        assert_eq!(total["data"]["formula"]["cache"]["freshness"], "unknown");
        assert_eq!(
            cell(&read, "E10")["data"]["formula"]["cache"]["value"]["value"],
            "#DIV/0!"
        );
        assert_eq!(
            cell(&read, "F10")["data"]["formula"]["cache"]["value"]["value"],
            ""
        );

        for text in ["hidden source", "hidden sheet value"] {
            let query = ["--query", text, "--context", "0"];
            assert_eq!(decoded(&cli(&path, "find", &query))["total_items"], 1);
            assert_eq!(
                decoded(&cli(
                    &path,
                    "find",
                    &[&query[..], &["--exclude-hidden"]].concat()
                ))["total_items"],
                0
            );
        }
        let images = decoded(&cli(&path, "images", &["--sheet-id", ledger_id]));
        assert_eq!(images["file_hash"], hash);
        assert_eq!(images["images"].as_array().unwrap().len(), 1);
        assert_eq!(images["images"][0]["anchor"], "A14:B15");
        assert_eq!(images["images"][0]["format"], "png");
        assert_eq!(
            images["images"][0]["sha256"],
            "475c55d1232acf8bfafa952061cb4f2f934efaa173f4bb1320c9f6fc321687bd"
        );
    }
}

#[test]
fn native_han_cell_ledger_supports_rendering_and_cited_session_queries() {
    let path = sample(NATIVE.0);
    let range = ["--sheet", "Ledger", "--range", "A3:F8"];
    let view = String::from_utf8(cli(&path, "view", &range)).unwrap();
    assert!(view.contains("한글 café"));
    let table = decoded(&cli(
        &path,
        "read-table",
        &[&range[..], &["--format", "html"]].concat(),
    ));
    assert_eq!(table["source"]["file_hash"], NATIVE.1);
    assert_eq!(table["source"]["range"], "A3:F8");
    assert!(table["html"].as_str().unwrap().contains("한글 café"));
    assert!(
        table["cell_sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|source| { source["range"] == "E8" && source["file_hash"] == NATIVE.1 })
    );

    let discovery = decoded(&cli(&path, "tables", &["--sheet", "Ledger"]));
    assert_eq!(
        discovery["sheet_contexts"][0]["inspection_range"]["range"],
        "A1:F14"
    );
    let markdown = String::from_utf8(cli(&path, "export", &["--sheet", "Ledger"])).unwrap();
    assert!(markdown.contains("2024-01-01T12:00:00"));
    assert!(markdown.contains("Reviewed in HanCell."));
    assert!(markdown.contains("Grand total"));

    let first = cli(
        &path,
        "chunks",
        &[&range[..], &["--page-size", "1", "--chunk-bytes", "32"]].concat(),
    );
    let page = decoded(&first);
    let token = page["continuation"].as_str().unwrap();
    let sheet_id = page["records"][0]["sheet_id"].as_str().unwrap();
    let next = cli(
        &path,
        "chunks",
        &[
            &range[..],
            &[
                "--page-size",
                "2",
                "--chunk-bytes",
                "32",
                "--continuation",
                token,
            ],
        ]
        .concat(),
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("session")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({"operation":"chunks","sheet_id":sheet_id,"range":"A3:F8",
                         "page_size":2,"chunk_bytes":32,"continuation":token});
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    assert_eq!(checked(child.wait_with_output().unwrap(), "session"), next);
}

#[test]
fn hancell_order_saves_keep_table_citations_validation_targets_and_1904_dates() {
    for (file, hash, format) in [
        (
            "orders-native.cell",
            "0941b3e85d9c0269212497b18c1b39d57db763e512441c7b24f238fda6aff2da",
            "han_cell2010_binary",
        ),
        (
            "orders-ooxml.cell",
            "d6f585a00fee933852c2da7d8905d12b7b7199c7c1a007fefaa8790b2efbbb9b",
            "ooxml_spreadsheet",
        ),
        (
            "orders-biff8.xls",
            "a2e00b8d4d6e9114b079f0d213cd4746476b52e356228833a509015758fd01b3",
            "biff8_spreadsheet",
        ),
    ] {
        let path = sample(file);
        let sheets = decoded(&cli(&path, "sheets", &[]));
        let id = sheets["sheets"][0]["id"].as_str().unwrap();
        let model = decoded(&cli(&path, "extract", &[]));
        assert_eq!(model["source"]["sha256"], hash);
        assert_eq!(model["format"], format);
        assert_eq!(model["date_system"], "excel1904");

        let inspection = decoded(&cli(&path, "inspect", &["--preview-cells", "0"]));
        let items = inspection["items"].as_array().unwrap();
        let validation = items
            .iter()
            .find(|item| item["kind"] == "data_validation")
            .unwrap();
        assert_eq!(
            validation["source"],
            json!({"file_hash": hash, "sheet_id": id, "range": "D5:D8"})
        );
        assert_eq!(validation["data"]["validation_type"], "whole");
        if format == "han_cell2010_binary" {
            let association = items
                .iter()
                .find(|item| item["kind"] == "native_table_association")
                .unwrap();
            assert_eq!(association["source"]["range"], "B4:F8");
            assert_eq!(association["data"]["status"], "linked");
            assert_eq!(
                association["data"]["column_record_indices"],
                json!([1, 2, 3, 4, 5])
            );
            let filter = items
                .iter()
                .find(|item| item["kind"] == "binary_auto_filter_record")
                .unwrap();
            assert_eq!(filter["data"]["native_table_context"]["status"], "linked");
        }

        let tables = decoded(&cli(&path, "tables", &[]));
        let candidates = tables["candidates"].as_array().unwrap();
        let candidate = candidates
            .iter()
            .find(|item| item["source"]["range"] == "B4:F8")
            .unwrap();
        assert_eq!(candidate["source"]["file_hash"], hash);
        assert_eq!(candidate["source"]["sheet_id"], id);
        let headers = candidate["headers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|header| header["text"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            headers,
            ["SKU", "Due date", "Units", "Unit price", "Line total"]
        );

        let table = decoded(&cli(
            &path,
            "read-table",
            &["--sheet-id", id, "--range", "B4:F8"],
        ));
        assert_eq!(
            table["source"],
            json!({"file_hash": hash, "sheet_id": id, "range": "B4:F8"})
        );
        assert_eq!(table["presentation"]["normalized_date_cells"], 4);
        assert_eq!(table["presentation"]["formulas_evaluated"], false);
        assert!(
            table["markdown"]
                .as_str()
                .unwrap()
                .contains("1904-01-02T12:00:00")
        );
        assert!(
            table["cell_sources"]
                .as_array()
                .unwrap()
                .iter()
                .any(|source| source["range"] == "F8")
        );

        let exported = String::from_utf8(cli(&path, "export", &[])).unwrap();
        assert!(exported.contains("A-001|1904-01-02T12:00:00|2|2.25|4.5"));
        assert!(exported.contains("Total|30.5"));
    }
}

#[test]
fn hancell_pivot_saves_retain_cache_rows_and_saved_report_totals() {
    for (file, native) in [("pivot-native.cell", true), ("pivot-ooxml.cell", false)] {
        let path = sample(file);
        let workbook = decoded(&cli(&path, "extract", &[]));
        let sheet = workbook["sheets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|sheet| sheet["name"] == "Pilot Summary")
            .unwrap();
        let id = sheet["id"].as_str().unwrap();
        let cache_rows = if native {
            let pivot = &sheet["binary_pivot_tables"][0];
            let cache = &workbook["binary_pivot_caches"][0];
            assert_eq!(pivot["name"], "RevenueByRegion");
            assert_eq!(pivot["body"], "B3:C8");
            assert_eq!(pivot["cache_index"], cache["index"]);
            assert_eq!(cache["source_reference"]["range"], "A1:D9");
            assert_eq!(cache["data"]["fields"][0]["name"], "Region");
            assert_eq!(cache["data"]["rows_decoded"], true);
            &cache["data"]["rows"]
        } else {
            let pivot = &sheet["pivot_tables"][0];
            let cache = &workbook["pivot_caches"][0];
            assert_eq!(pivot["name"], "RevenueByRegion");
            assert_eq!(pivot["location"]["range"], "B3:C8");
            assert_eq!(pivot["cache_id"], cache["cache_id"]);
            assert_eq!(cache["source"]["worksheet"]["range"], "A1:D9");
            assert_eq!(cache["source"]["worksheet"]["sheet"], "Pilot Source");
            assert_eq!(cache["fields"][0]["name"], "Region");
            &cache["records"]["rows"]
        };
        assert_eq!(cache_rows.as_array().unwrap().len(), 8);

        let totals = decoded(&cli(
            &path,
            "read",
            &["--sheet-id", id, "--range", "C5:C8", "--cells-only"],
        ));
        for (address, amount) in [("C5", 305.0), ("C6", 105.0), ("C7", 45.0), ("C8", 455.0)] {
            let record = cell(&totals, address);
            assert_eq!(record["data"]["stored"]["value"]["value"], amount, "{file}");
            assert_eq!(record["source"]["range"], address);
        }
    }
}

#[test]
fn hancell_full_grid_saves_keep_sparse_citations_and_paged_utf8_spans() {
    for file in ["sparse-native.cell", "sparse-ooxml.cell"] {
        let path = sample(file);
        let list = decoded(&cli(&path, "sheets", &[]));
        let id = list["sheets"][0]["id"].as_str().unwrap();
        let hash = list["file_hash"].as_str().unwrap();
        assert_eq!(list["sheets"][0]["observed_bounds"], "A1:XFD1048576");
        assert_eq!(list["sheets"][0]["stored_cell_count"], 10);

        let read = decoded(&cli(
            &path,
            "read",
            &["--sheet-id", id, "--range", "A1:XFD1048576", "--cells-only"],
        ));
        assert_eq!(read["items"].as_array().unwrap().len(), 10);
        let last = cell(&read, "XFD1048576");
        assert_eq!(
            last["source"],
            json!({"file_hash":hash,"sheet_id":id,"range":"XFD1048576"})
        );
        assert_eq!(
            last["data"]["formula"]["cache"]["value"]["value"],
            1064960.0
        );

        let original = cli(&path, "chunks", &["--chunk-bytes", "40"]);
        let mut continuation = None;
        let mut records = Vec::new();
        for _ in 0..10 {
            let mut options = vec!["--chunk-bytes", "40", "--page-size", "1"];
            if let Some(token) = continuation.as_deref() {
                options.extend(["--continuation", token]);
            }
            let page = decoded(&cli(&path, "chunks", &options));
            records.extend(page["records"].as_array().unwrap().iter().cloned());
            continuation = page["continuation"].as_str().map(str::to_owned);
            if continuation.is_none() {
                break;
            }
        }
        assert!(continuation.is_none());
        assert!(records.len() > 1);
        let unpaged = std::str::from_utf8(&original)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(records, unpaged);
        let verify_span = |address, expected| {
            for record in &records {
                let text = record["text"].as_str().unwrap();
                for cell in record["cells"].as_array().unwrap() {
                    if cell["address"] == address {
                        let start = cell["text_bytes"][0].as_u64().unwrap() as usize;
                        let end = cell["text_bytes"][1].as_u64().unwrap() as usize;
                        assert_eq!(&text[start..end], expected);
                        return;
                    }
                }
            }
            panic!("missing citation for {address}");
        };
        verify_span("C3", "자료 🚀");
        verify_span("XFD1048576", "1064960");
    }
}

#[test]
fn hancell_visible_only_find_and_chunks_filter_real_saved_visibility() {
    let path = sample("visibility-links-native.cell");
    let sheets = decoded(&cli(&path, "sheets", &[]));
    let hash = sheets["file_hash"].as_str().unwrap();
    assert_eq!(
        hash,
        "2682fa4e07f627ec2f6e1fada5ba6ee2b789939ffbdbb503d42731207bf4b1cd"
    );
    let inventory = sheets["sheets"].as_array().unwrap();
    assert_eq!(inventory[0]["name"], "보관 원본");
    assert_eq!(inventory[0]["visibility"], "very_hidden");
    assert_eq!(inventory[1]["visibility"], "hidden");
    let visible = &inventory[2];
    assert_eq!(visible["name"], "Ops' Review");
    let id = visible["id"].as_str().unwrap();
    let mut args = vec!["--query", "Quality tag", "--context", "0"];
    let all = decoded(&cli(&path, "find", &args));
    assert_eq!(all["items"].as_array().unwrap().len(), 5);
    args.push("--exclude-hidden");
    let shown = decoded(&cli(&path, "find", &args));
    let matched = shown["items"].as_array().unwrap();
    assert_eq!(matched.len(), 1);
    assert_eq!(
        matched[0]["source"],
        json!({"file_hash":hash,"sheet_id":id,"range":"B3"})
    );

    let read = decoded(&cli(
        &path,
        "read",
        &["--sheet-id", id, "--range", "B9:B11"],
    ));
    let links = read["items"].as_array().unwrap();
    assert!(links.iter().any(|item| {
        item["kind"] == "hyperlink"
            && item["data"]["target"] == "https://example.invalid/reference"
            && item["source"] == json!({"file_hash":hash,"sheet_id":id,"range":"B10"})
    }));
    let note = &cell(&read, "B11")["data"]["comments"][0];
    assert_eq!(note["author"], "Untack QA");
    assert!(
        note["text"]
            .as_str()
            .unwrap()
            .ends_with("Stored note on blank cell")
    );

    let chunks = cli(&path, "chunks", &["--exclude-hidden"]);
    let chunks: Vec<Value> = std::str::from_utf8(&chunks)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(chunks.iter().all(|chunk| chunk["sheet_id"] == id));
    assert!(chunks.iter().any(|chunk| {
        chunk["kind"] == "comment"
            && chunk["text"]
                .as_str()
                .is_some_and(|text| text.ends_with("Stored note on blank cell"))
    }));
}

#[test]
fn hancell_shared_pivot_cache_preserves_the_saved_source_snapshot() {
    let path = sample("pivot-shared-cache-native.cell");
    let book = decoded(&cli(&path, "extract", &[]));
    let caches = book["binary_pivot_caches"].as_array().unwrap();
    assert_eq!(caches.len(), 1);
    let cache = &caches[0];
    assert_eq!(cache["source_reference"]["range"], "A1:G25");
    let saved = &cache["data"];
    let rows = saved["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 24);
    let total = &saved["fields"][5];
    assert_eq!(total["name"], "Total");
    let first_total = rows[0]["shared_indices"][5]["item_index"].as_u64().unwrap() as usize;
    assert_eq!(total["items"][first_total]["value"]["value"], 3.75);
    assert_eq!(
        saved["fields"][3]["items"][0]["date_components"]["year"],
        2025
    );
    assert_eq!(saved["fields"][6]["items"][0]["value"]["value"], true);

    for (name, table_name, range) in [
        ("Regional Counts", "RegionalCountsPivot", "H9"),
        ("Status Totals", "StatusTotalsPivot", "C7"),
    ] {
        let sheet = book["sheets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|sheet| sheet["name"] == name)
            .unwrap();
        let table = &sheet["binary_pivot_tables"][0];
        assert_eq!(table["name"], table_name);
        assert_eq!(table["cache_index"], cache["index"]);
        let read = decoded(&cli(
            &path,
            "read",
            &["--sheet", name, "--range", range, "--cells-only"],
        ));
        let result = cell(&read, range);
        assert_eq!(result["data"]["stored"]["value"]["value"], 435.0);
        assert_eq!(result["source"]["range"], range);
    }
    let read = decoded(&cli(
        &path,
        "read",
        &["--sheet", "Orders Data", "--range", "F2", "--cells-only"],
    ));
    assert_eq!(
        cell(&read, "F2")["data"]["stored"]["value"]["value"],
        9999.5
    );
}

#[test]
fn hancell_validation_saves_preserve_rules_and_relative_origins() {
    for (file, list) in [
        ("validation-criteria-native.cell", "\"North,South,남부\""),
        ("validation-criteria-biff8.xls", "\"North\0South\0남부\""),
    ] {
        let path = sample(file);
        let book = decoded(&cli(&path, "extract", &[]));
        let sheet = &book["sheets"][0];
        let rules = sheet["data_validations"]["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 8);
        for (rule, (target, kind, first, second)) in rules.iter().zip([
            ("B3:B5", "whole", "1", Some("100")),
            ("C3:C5", "decimal", "0.25", Some("9.75")),
            ("D3:D5", "list", list, None),
            ("E3:E5", "list", "$K$2:$K$4", None),
            ("F3:F5", "date", "45658", Some("46022")),
            ("G3:G5", "time", "0.25", Some("0.75")),
            ("H3:H5", "textLength", "2", Some("8")),
            ("I3:I5", "custom", "AND(I3>=B3,I3<=B3+10)", None),
        ]) {
            assert_eq!(rule["references"]["ranges"], json!([target]), "{file}");
            assert_eq!(rule["validation_type"], kind);
            assert_eq!(rule["binary_formula1"]["decoded_formula"], first);
            assert_eq!(rule["binary_formula2"]["decoded_formula"].as_str(), second);
            assert_eq!(
                rule["attributes"]["binary_formula_reference_origin"],
                &target[..2]
            );
            assert_eq!(rule["binary_source"]["stream"], "Workbook");
        }
    }
}
