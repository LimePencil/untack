mod support;

use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use support::TestDirectory;

fn workbook(directory: &TestDirectory, names: [&str; 2]) -> PathBuf {
    let [first, second] = names;
    let path = directory.path.join("sheets.xml");
    fs::write(
        &path,
        format!(
            r#"<?xml version="1.0"?>
<Workbook xmlns="urn:schemas-microsoft-com:office:spreadsheet"
          xmlns:ss="urn:schemas-microsoft-com:office:spreadsheet">
  <Worksheet ss:Name="{first}">
    <Table>
      <Row><Cell><Data ss:Type="Number">17</Data></Cell></Row>
      <Row><Cell><Data ss:Type="Number">17</Data></Cell></Row>
    </Table>
  </Worksheet>
  <Worksheet ss:Name="{second}">
    <Table>
      <Row><Cell><Data ss:Type="Number">18</Data></Cell></Row>
      <Row><Cell><Data ss:Type="Number">18</Data></Cell></Row>
    </Table>
  </Worksheet>
</Workbook>"#
        ),
    )
    .unwrap();
    path
}

fn command(file: &Path, operation: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_untack"));
    command.arg(operation).arg(file);
    command
}

fn run(file: &Path, operation: &str, args: &[&str]) -> Output {
    command(file, operation).args(args).output().unwrap()
}

fn json(output: &Output, status: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(status),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn error_code(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1));
    serde_json::from_slice::<Value>(&output.stderr).unwrap()["error"]["code"]
        .as_str()
        .unwrap()
        .into()
}

#[test]
fn stable_ids_from_inventory_select_cells_when_original_names_collide() {
    let directory = TestDirectory::new("untack-sheet-selection");
    let file = workbook(&directory, ["xml2003-sheet-2", "xml2003-sheet-1"]);
    let inventory = json(&run(&file, "sheets", &[]), 2);
    for (index, number) in [17.0, 18.0].into_iter().enumerate() {
        let id = inventory["sheets"][index]["id"].as_str().unwrap();
        assert_eq!(
            inventory["sheets"][1 - index]["name"],
            id,
            "the other sheet has a name equal to the ID"
        );
        assert_eq!(
            error_code(&run(
                &file,
                "read",
                &["--sheet", id, "--range", "A1", "--cells-only"]
            )),
            "ambiguous_sheet"
        );
        let result = json(
            &run(
                &file,
                "read",
                &["--sheet-id", id, "--range", "A1", "--cells-only"],
            ),
            2,
        );
        assert_eq!(result["items"][0]["source"]["sheet_id"], id);
        assert_eq!(result["items"][0]["source"]["range"], "A1");
        assert_eq!(
            result["items"][0]["data"]["stored"]["value"]["value"],
            number
        );
    }
}

#[test]
fn cli_sheet_options_enforce_selection_where_required() {
    let file = support::fixture("agent-report");
    for (operation, args, selection_required) in [
        ("chunks", &["--range", "A1"][..], true),
        ("export", &[][..], false),
        ("find", &["--query", "17"][..], false),
        ("read", &["--range", "A1"][..], true),
        ("read-table", &["--range", "A1"][..], true),
        ("tables", &[][..], false),
        ("view", &["--range", "A1"][..], true),
    ] {
        assert_eq!(
            error_code(&run(
                &file,
                operation,
                &[args, &["--sheet", "사업비", "--sheet-id", "sheet:1"]].concat(),
            )),
            "invalid_arguments",
            "{operation} rejects both selectors"
        );
        if selection_required {
            assert_eq!(
                error_code(&run(&file, operation, args)),
                "invalid_arguments",
                "{operation} requires a selector"
            );
        }
    }
    assert_eq!(
        error_code(&run(
            &file,
            "read",
            &["--sheet-id", "sheet:2", "--range", "A1", "--exclude-hidden"],
        )),
        "hidden_sheet_excluded"
    );
    assert_eq!(
        error_code(&run(
            &file,
            "read",
            &["--sheet-id", "보관", "--range", "A1"]
        )),
        "unknown_sheet"
    );
}

#[test]
fn distinct_sheet_selectors_keep_legacy_lookups_and_bind_explicit_query_pages() {
    let directory = TestDirectory::new("untack-sheet-selection");
    let file = workbook(&directory, ["First", "Second"]);
    let id = "xml2003-sheet-1";
    for (operation, args, request_fields) in [
        (
            "read",
            &["--range", "A1:A2", "--cells-only"][..],
            serde_json::json!({"operation": "read", "range": "A1:A2", "cells_only": true}),
        ),
        (
            "find",
            &["--query", "17", "--context", "0"][..],
            serde_json::json!({"operation": "find", "query": "17", "context_radius": 0}),
        ),
    ] {
        let legacy_args = [args, &["--page-size", "1", "--sheet", id]].concat();
        let name_args = [args, &["--page-size", "1", "--sheet", "First"]].concat();
        let exact_args = [args, &["--page-size", "1", "--sheet-id", id]].concat();
        let legacy_page = json(&run(&file, operation, &legacy_args), 2);
        let name_page = json(&run(&file, operation, &name_args), 2);
        let explicit = run(&file, operation, &exact_args);
        let explicit_page = json(&explicit, 2);
        assert_eq!(explicit_page["items"], legacy_page["items"]);
        assert_eq!(explicit_page["items"], name_page["items"]);
        assert_eq!(explicit_page["items"][0]["source"]["range"], "A1");

        let token = explicit_page["continuation"].as_str().unwrap();
        let legacy_token = legacy_page["continuation"].as_str().unwrap();
        assert_ne!(token, legacy_token);
        for (selection, other_token) in [(&legacy_args, token), (&exact_args, legacy_token)] {
            assert_eq!(
                error_code(&run(
                    &file,
                    operation,
                    &[selection.as_slice(), &["--continuation", other_token]].concat(),
                )),
                "changed_request"
            );
        }
        let explicit_last = run(
            &file,
            operation,
            &[exact_args.as_slice(), &["--continuation", token]].concat(),
        );
        let last_page = json(&explicit_last, 2);
        assert_eq!(last_page["items"][0]["source"]["sheet_id"], id);
        assert_eq!(last_page["items"][0]["source"]["range"], "A2");
        assert_eq!(last_page["response_status"], "complete");

        let mut request = request_fields;
        request["sheet_id"] = serde_json::json!(id);
        request["options"] = serde_json::json!({"page_size": 1});
        let first_request = request.clone();
        request["options"]["continuation"] = serde_json::json!(token);
        let session_pages = session(&file, &[first_request, request]);
        assert_eq!(session_pages.status.code(), Some(2));
        assert_eq!(
            session_pages.stdout,
            [explicit.stdout, explicit_last.stdout].concat()
        );
    }
}

fn session(file: &Path, requests: &[Value]) -> Output {
    use std::{io::Write, process::Stdio};

    let input = requests
        .iter()
        .map(|request| format!("{request}\n"))
        .collect::<String>();
    let mut child = command(file, "session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn session_validates_selectors_and_recovers_after_invalid_requests() {
    use serde_json::json;

    let directory = TestDirectory::new("untack-sheet-selection");
    let file = workbook(&directory, ["xml2003-sheet-2", "xml2003-sheet-1"]);
    let id = "xml2003-sheet-2";
    let requests = [
        json!({"operation": "read", "sheet": id, "range": "A1"}),
        json!({"operation": "read", "range": "A1"}),
        json!({"operation": "read", "sheet": id, "sheet_id": id, "range": "A1"}),
        json!({"operation": "find", "sheet": id, "sheet_id": id, "query": "18"}),
        json!({"operation": "read", "sheet_id": id, "range": "A1", "cells_only": true}),
        json!({"operation": "find", "sheet_id": id, "query": "18"}),
    ];
    let output = session(&file, &requests);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    let lines: Vec<Value> = output
        .stdout
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(lines.len(), requests.len());
    assert_eq!(lines[0]["error"]["code"], "ambiguous_sheet");
    for line in &lines[1..4] {
        assert_eq!(line["error"]["code"], "invalid_request");
    }
    assert_eq!(lines[4]["items"][0]["source"]["sheet_id"], id);
    assert_eq!(lines[4]["items"][0]["source"]["range"], "A1");
    assert_eq!(
        lines[4]["items"][0]["data"]["stored"]["value"]["value"],
        18.0
    );
    assert_eq!(lines[5]["items"].as_array().unwrap().len(), 2);
    assert_eq!(lines[5]["items"][0]["source"]["sheet_id"], id);
}
