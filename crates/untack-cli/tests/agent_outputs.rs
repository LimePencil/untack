mod support;

use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use support::{TestDirectory, fixture};

fn run(command: &str, book: &str, args: &[&str]) -> Output {
    run_path(command, &fixture(book), args)
}

fn run_path(command: &str, book: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg(command)
        .arg(book)
        .args(args)
        .output()
        .unwrap()
}

fn success(output: &Output, status: i32) {
    assert_eq!(
        output.status.code(),
        Some(status),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
}

fn json_output(command: &str, book: &str, args: &[&str]) -> Value {
    let result = run(command, book, args);
    success(&result, 0);
    serde_json::from_slice(&result.stdout).unwrap()
}

fn failure(output: &Output, code: &str) -> Value {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code);
    error
}

#[test]
fn chunk_text_can_be_indexed_and_its_cells_recovered_from_the_original_hash() {
    let doc = run(
        "chunks",
        "settlement",
        &["--sheet", "Summary", "--range", "A2:B2"],
    );
    success(&doc, 0);
    let text = String::from_utf8(doc.stdout).unwrap();
    let rows: Vec<Value> = text
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(rows.len(), 1);
    let chunk = &rows[0];
    let passage = chunk["text"].as_str().unwrap();
    assert!(passage.contains("Rate adjustment") && passage.contains("#NAME?"));
    let sheet = chunk["sheet_id"].as_str().unwrap();
    let read = json_output(
        "read",
        "settlement",
        &["--sheet", sheet, "--range", "B2", "--cells-only"],
    );
    assert_eq!(chunk["file_hash"], read["items"][0]["source"]["file_hash"]);
    let cells = chunk["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 2);
    assert_eq!(cells[0]["address"], "A2");
    assert_eq!(cells[1]["address"], read["items"][0]["source"]["range"]);
}

#[test]
fn saving_chunks_reports_partial_extraction_and_preserves_existing_file_on_failure() {
    let dir = TestDirectory::new("untack-chunks-output");
    let path = dir.path.join("index.jsonl");
    let destination = path.to_str().unwrap();
    let output = run("chunks", "cell-semantics", &["--output", destination]);
    success(&output, 2);
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    let saved = fs::read(&path).unwrap();
    assert_eq!(receipt["saved"], true);
    assert_eq!(receipt["format"], "jsonl");
    assert_eq!(receipt["extraction_status"], "partial");
    assert_eq!(receipt["bytes"], saved.len());
    let streamed = run("chunks", "cell-semantics", &[]);
    success(&streamed, 2);
    assert_eq!(streamed.stdout, saved);
    for line in std::str::from_utf8(&saved).unwrap().lines() {
        let chunk: Value = serde_json::from_str(line).unwrap();
        assert_eq!(chunk["extraction_status"], "partial");
    }

    let failure = run(
        "chunks",
        "cell-semantics",
        &["--max-output-bytes", "12", "--output", destination],
    );
    assert_eq!(failure.status.code(), Some(1));
    assert!(failure.stdout.is_empty());
    assert_eq!(fs::read(path).unwrap(), saved);
}

#[test]
fn chunk_stream_output_limit_suggests_paging_and_preserves_destination() {
    let streamed = run("chunks", "settlement", &[]);
    success(&streamed, 0);
    let budget = (streamed.stdout.len() - 1).to_string();
    let dir = TestDirectory::new("untack-chunks-output-limit");
    let path = dir.path.join("index.jsonl");
    let original = b"existing index\n";
    fs::write(&path, original).unwrap();
    let destination = path.to_str().unwrap();
    let args = ["--max-output-bytes", budget.as_str()];
    let save_args = [&args[..], &["--output", destination]].concat();

    for args in [&args[..], &save_args] {
        let error = failure(&run("chunks", "settlement", args), "output_limit");
        let message = error["error"]["message"].as_str().unwrap();
        assert!(message.contains("--page-size"), "{message}");
        assert!(message.contains("omit --output"), "{message}");
    }
    assert_eq!(fs::read(path).unwrap(), original);

    let page = run(
        "chunks",
        "settlement",
        &[&args[..], &["--page-size", "1"]].concat(),
    );
    success(&page, 2);
    let page: Value = serde_json::from_slice(&page.stdout).unwrap();
    assert_eq!(page["records"].as_array().unwrap().len(), 1);
    assert!(page["continuation"].is_string());
}

#[test]
fn picture_chunks_are_opt_in_and_cite_saved_hancell_anchors() {
    let book =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/pictures-native.cell");
    let default = run_path("chunks", &book, &[]);
    success(&default, 2);
    let included = run_path("chunks", &book, &["--include-pictures"]);
    success(&included, 2);
    assert!(included.stdout.starts_with(&default.stdout));
    let pictures = |output: &Output| {
        std::str::from_utf8(&output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|record| record["kind"] == "picture")
            .collect::<Vec<_>>()
    };
    assert!(pictures(&default).is_empty());
    let all = pictures(&included);
    assert_eq!(all.len(), 7);
    assert_eq!(all[0]["row_hidden"], true);
    assert_eq!(all[1]["column_hidden"], true);

    let visible_args = ["--include-pictures", "--exclude-hidden"];
    let visible = run_path("chunks", &book, &visible_args);
    success(&visible, 2);
    let inventory = run_path("images", &book, &["--exclude-hidden"]);
    success(&inventory, 2);
    let inventory: Value = serde_json::from_slice(&inventory.stdout).unwrap();
    let visible_pictures = pictures(&visible);
    let images = inventory["images"].as_array().unwrap();
    assert_eq!(visible_pictures.len(), images.len());
    for (picture, image) in visible_pictures.iter().zip(images) {
        assert_eq!(picture["image_id"], image["id"]);
        assert_eq!(picture["sheet_id"], image["sheet_id"]);
        assert_eq!(picture["anchor"], image["anchor"]);
        assert_eq!(picture["source_part"], image["drawing_part"]);
        assert_eq!(picture["file_hash"], inventory["file_hash"]);
        assert_eq!(picture["text_field"], "name");
        assert_eq!(picture["text"], image["name"]);
    }
    let badge = visible_pictures.last().unwrap();
    assert_eq!(badge["text"], "Visible badge");
    assert_eq!(badge["anchor"], "B22");

    let directory = TestDirectory::new("untack-picture-chunks");
    let path = directory.path.join("pictures.jsonl");
    let saved = run_path(
        "chunks",
        &book,
        &[&visible_args[..], &["--output", path.to_str().unwrap()]].concat(),
    );
    success(&saved, 2);
    assert_eq!(fs::read(path).unwrap(), visible.stdout);
}

#[test]
fn chunk_range_requires_a_sheet() {
    failure(
        &run("chunks", "settlement", &["--range", "B2"]),
        "invalid_arguments",
    );
}

#[test]
fn chunk_pages_rejoin_jsonl_and_preserve_partial_extraction_status() {
    let output = run("chunks", "cell-semantics", &["--chunk-bytes", "48"]);
    success(&output, 2);
    let expected: Vec<Value> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(expected.len() > 2);

    let mut continuation: Option<String> = None;
    for (index, expected) in expected.chunks(2).enumerate() {
        let mut args = vec!["--chunk-bytes", "48", "--page-size", "2"];
        if let Some(token) = &continuation {
            args.extend(["--continuation", token]);
        }
        let output = run("chunks", "cell-semantics", &args);
        success(&output, 2);
        assert_eq!(output.stdout.last(), Some(&b'\n'));
        let page: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            page["records"].as_array().unwrap(),
            expected,
            "page {index}"
        );
        assert_eq!(page["file_hash"], expected[0]["file_hash"]);
        assert_eq!(page["extraction_status"], "partial");
        continuation = page["continuation"].as_str().map(str::to_owned);
        assert_eq!(
            page["response_status"],
            if continuation.is_some() {
                "truncated"
            } else {
                "complete"
            }
        );
    }
    assert!(continuation.is_none());
}

#[test]
fn chunk_continuations_require_the_same_input_and_normalized_selection() {
    let dir = TestDirectory::new("untack-chunks-continuation");
    let book = dir.path.join("workbook.cell");
    fs::copy(fixture("settlement"), &book).unwrap();
    let run_chunks = |args: &[&str]| run_path("chunks", &book, args);
    let original = [
        "--page-size",
        "1",
        "--chunk-bytes",
        "8",
        "--sheet",
        "Summary",
        "--range",
        "A1:B4",
    ];
    let first = run_chunks(&original);
    success(&first, 2);
    let first: Value = serde_json::from_slice(&first.stdout).unwrap();
    let token = first["continuation"].as_str().unwrap();
    let sheet_id = first["records"][0]["sheet_id"].as_str().unwrap();
    let resume = run_chunks(&[
        "--page-size",
        "100",
        "--continuation",
        token,
        "--chunk-bytes",
        "8",
        "--sheet",
        sheet_id,
        "--range",
        "$a$1:$b$4",
    ]);
    success(&resume, 0);
    let resume: Value = serde_json::from_slice(&resume.stdout).unwrap();
    assert_eq!(resume["response_status"], "complete");
    assert!(resume["continuation"].is_null());

    let request = [
        "--page-size",
        "1",
        "--continuation",
        token,
        "--sheet",
        "Summary",
    ];
    for changed in [
        vec!["--chunk-bytes", "8", "--range", "A1:B3"],
        vec!["--chunk-bytes", "9", "--range", "A1:B4"],
        vec!["--chunk-bytes", "8", "--range", "A1:B4", "--exclude-hidden"],
        vec![
            "--chunk-bytes",
            "8",
            "--range",
            "A1:B4",
            "--include-pictures",
        ],
    ] {
        failure(
            &run_chunks(&[request.as_slice(), &changed].concat()),
            "changed_request",
        );
    }
    failure(
        &run_chunks(&[
            "--page-size",
            "1",
            "--continuation",
            token,
            "--chunk-bytes",
            "8",
        ]),
        "changed_request",
    );
    failure(
        &run_chunks(&[
            "--page-size",
            "1",
            "--continuation",
            token,
            "--sheet",
            "Missing",
        ]),
        "unknown_sheet",
    );
    fs::copy(fixture("cell-semantics"), &book).unwrap();
    failure(
        &run_chunks(&[original.as_slice(), &["--continuation", token]].concat()),
        "changed_input",
    );
}

#[test]
fn chunk_page_argument_and_output_errors_leave_stdout_empty() {
    for (args, code) in [
        (vec!["--page-size", "0"], "invalid_arguments"),
        (vec!["--page-size", "1001"], "invalid_limit"),
        (
            vec![
                "--sheet",
                "Summary",
                "--page-size",
                "1001",
                "--continuation",
                "token",
            ],
            "invalid_limit",
        ),
        (
            vec![
                "--sheet",
                "Missing",
                "--page-size",
                "1",
                "--continuation",
                "token",
            ],
            "unknown_sheet",
        ),
        (vec!["--continuation", "token"], "invalid_arguments"),
        (
            vec!["--page-size", "1", "--continuation", "token"],
            "invalid_continuation",
        ),
        (
            vec!["--page-size", "1", "--output", "unused.jsonl"],
            "invalid_arguments",
        ),
        (
            vec!["--page-size", "1", "--max-output-bytes", "12"],
            "output_limit",
        ),
    ] {
        failure(&run("chunks", "settlement", &args), code);
    }
}

#[test]
fn empty_chunk_selection_still_requires_room_for_its_page() {
    let args = [
        "--sheet",
        "Summary",
        "--range",
        "XFD1048576",
        "--page-size",
        "1",
    ];
    let empty = run("chunks", "settlement", &args);
    success(&empty, 0);
    let page: Value = serde_json::from_slice(&empty.stdout).unwrap();
    assert_eq!(page["records"], serde_json::json!([]));
    assert_eq!(page["response_status"], "complete");
    assert!(page["continuation"].is_null());

    let at_limit = empty.stdout.len().to_string();
    let below_limit = (empty.stdout.len() - 1).to_string();
    let exact = run(
        "chunks",
        "settlement",
        &[args.as_slice(), &["--max-output-bytes", &at_limit]].concat(),
    );
    success(&exact, 0);
    assert_eq!(exact.stdout, empty.stdout);
    failure(
        &run(
            "chunks",
            "settlement",
            &[args.as_slice(), &["--max-output-bytes", &below_limit]].concat(),
        ),
        "output_limit",
    );
}
