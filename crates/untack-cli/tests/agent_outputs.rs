mod support;

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use support::{TestDirectory, fixture};

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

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
fn chunk_and_markdown_outputs_can_be_pinned_to_original_workbook_bytes() {
    let dir = TestDirectory::new("untack-pinned-documents");
    let book = dir.path.join("book.cell");
    let original = fs::read(fixture("settlement")).unwrap();
    let hash = sha256(&original);
    let uppercase = hash.to_ascii_uppercase();
    let changed = fixture("cell-semantics");
    for (command, format) in [("chunks", "jsonl"), ("export", "markdown")] {
        fs::write(&book, &original).unwrap();
        let path = dir.path.join(format!("document.{format}"));
        let destination = path.to_str().unwrap();
        let baseline = run_path(command, &book, &[]);
        success(&baseline, 0);
        let pinned = run_path(command, &book, &["--expected-file-hash", &uppercase]);
        success(&pinned, 0);
        assert_eq!(pinned.stdout, baseline.stdout);

        let args = ["--expected-file-hash", &hash, "--output", destination];
        let saved = run_path(command, &book, &args);
        success(&saved, 0);
        let receipt: Value = serde_json::from_slice(&saved.stdout).unwrap();
        assert_eq!(receipt["file_hash"], hash);
        assert_eq!(receipt["bytes"], baseline.stdout.len());
        assert_eq!(fs::read(&path).unwrap(), baseline.stdout);

        fs::copy(&changed, &book).unwrap();
        failure(&run_path(command, &book, &args), "changed_input");
        failure(
            &run_path(command, &book, &["--expected-file-hash", &hash]),
            "changed_input",
        );
        assert_eq!(fs::read(&path).unwrap(), baseline.stdout);
    }
    failure(
        &run_path(
            "chunks",
            &book,
            &["--page-size", "1", "--expected-file-hash", &hash],
        ),
        "changed_input",
    );
}

#[test]
fn document_hash_pins_use_the_encrypted_bytes_when_a_password_is_supplied() {
    let dir = TestDirectory::new("untack-encrypted-document-hash");
    let book = dir.path.join("encrypted.xlsx");
    let password = dir.path.join("password");
    let clear = fs::read(fixture("settlement")).unwrap();
    let secret = "authored-document-password";
    let encrypted = msoffice_crypto::encrypt_ooxml(&clear, secret).unwrap();
    fs::write(&book, &encrypted).unwrap();
    fs::write(&password, secret).unwrap();
    let clear_hash = sha256(&clear);
    let encrypted_hash = sha256(&encrypted);

    for command in ["chunks", "export"] {
        let output = dir.path.join(command);
        let args = [
            "--password-file",
            password.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--expected-file-hash",
        ];
        let saved = run_path(
            command,
            &book,
            &[args.as_slice(), &[&encrypted_hash]].concat(),
        );
        success(&saved, 0);
        let receipt: Value = serde_json::from_slice(&saved.stdout).unwrap();
        assert_eq!(receipt["file_hash"], encrypted_hash);
        let original = fs::read(&output).unwrap();
        failure(
            &run_path(command, &book, &[args.as_slice(), &[&clear_hash]].concat()),
            "changed_input",
        );
        assert_eq!(fs::read(&output).unwrap(), original);
    }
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
    let resume_args = [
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
    ];
    let resume = run_chunks(&resume_args);
    success(&resume, 0);
    let hash = first["file_hash"].as_str().unwrap();
    let pinned_resume =
        run_chunks(&[resume_args.as_slice(), &["--expected-file-hash", hash]].concat());
    success(&pinned_resume, 0);
    assert_eq!(pinned_resume.stdout, resume.stdout);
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
        vec!["--chunk-bytes", "8", "--range", "A1:B4", "--with-context"],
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

#[test]
fn empty_chunk_file_receipt_records_the_source_and_fits_the_output_budget() {
    let dir = TestDirectory::new("untack-empty-chunk-file");
    let file = dir.path.join("empty.jsonl");
    let args = [
        "--sheet",
        "Summary",
        "--range",
        "XFD1048576",
        "--output",
        file.to_str().unwrap(),
    ];
    let output = run("chunks", "settlement", &args);
    success(&output, 0);
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    let input = fs::read(fixture("settlement")).unwrap();
    assert_eq!(receipt["file_hash"], sha256(&input));
    assert_eq!(receipt["bytes"], 0);
    assert!(fs::read(&file).unwrap().is_empty());

    fs::write(&file, b"previous index").unwrap();
    let below_limit = (output.stdout.len() - 1).to_string();
    failure(
        &run(
            "chunks",
            "settlement",
            &[args.as_slice(), &["--max-output-bytes", &below_limit]].concat(),
        ),
        "output_limit",
    );
    assert_eq!(fs::read(&file).unwrap(), b"previous index");
    let at_limit = output.stdout.len().to_string();
    let exact = run(
        "chunks",
        "settlement",
        &[args.as_slice(), &["--max-output-bytes", &at_limit]].concat(),
    );
    success(&exact, 0);
    assert_eq!(exact.stdout, output.stdout);
    assert!(fs::read(&file).unwrap().is_empty());
}

fn chunk_records(output: &Output) -> Vec<Value> {
    std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn context_distinguishes_parallel_saves_by_content_even_with_the_same_suffix() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    let mut first = None;
    for (file, format) in [
        ("csv-import-biff8.xls", "BIFF8 (Excel 97-2003)"),
        ("csv-import-native.cell", "HanCell Cell8"),
        ("csv-import-ooxml.cell", "Office Open XML (OOXML)"),
    ] {
        let book = folder.join(file);
        let output = run_path("chunks", &book, &["--with-context"]);
        success(&output, 2);
        let mut records = chunk_records(&output);
        assert_eq!(records.len(), 1);
        let context = records[0]
            .as_object_mut()
            .unwrap()
            .remove("context_text")
            .unwrap();
        let heading = context.as_str().unwrap().lines().next().unwrap();
        assert!(heading.contains(format), "{heading}");
        assert!(!heading.contains(file));
        assert_eq!(records, chunk_records(&run_path("chunks", &book, &[])));
        let text = &records[0]["text"];
        assert_eq!(first.get_or_insert_with(|| text.clone()), text);
        assert_eq!(records[0]["file_hash"], sha256(&fs::read(book).unwrap()));
    }
}

#[test]
fn chunk_context_preserves_original_records_and_keeps_table_evidence_local() {
    let args = ["--exclude-hidden", "--chunk-bytes", "72"];
    let plain = run("chunks", "agent-tables", &args);
    let generate = |extra: &[&str]| {
        run(
            "chunks",
            "agent-tables",
            &[args.as_slice(), &["--with-context"], extra].concat(),
        )
    };
    let rich = generate(&[]);
    success(&rich, 0);
    // Captured from the preceding context format for the same input and options.
    let previous = concat!(
        "c1.52fcaa12a33e861d811249d1ff1c5dc9107de447b905103cda5363cf9ee014dd.",
        "1fdd3cdaa9a9858791ec152fc71b6f89166647172389ebbf6e832790e8f366e6.0000000000000001"
    );
    failure(
        &generate(&["--page-size", "1", "--continuation", previous]),
        "changed_request",
    );
    let mut records = chunk_records(&rich);
    let contexts: Vec<_> = records
        .iter_mut()
        .map(|r| {
            r.as_object_mut()
                .unwrap()
                .remove("context_text")
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(records, chunk_records(&plain));
    let row = contexts.iter().find(|s| s.contains("A4:C4")).unwrap();
    assert!(row.contains("A1:C5 title A1:C1=\"개발 사업비\" unit A2=\"금액 단위: 원\""));
    assert!(row.contains("E1:G5 title E1:G1=\"운영 사업비\" unit E2=\"금액 단위: 천원\""));
    assert!(row.contains("B3=\"금액\"") && row.contains("A4:C4\t연구\t1000"));
    let total = contexts.iter().find(|s| s.contains("A9:C9")).unwrap();
    assert!(total.contains("[conflicting units]") && total.contains("중복 합산하지 않음"));
    assert!(!total.contains("금액 단위: 원"));
    let restricted = generate(&["--sheet", "표문맥", "--range", "B3:B5"]);
    success(&restricted, 0);
    let data = String::from_utf8(restricted.stdout).unwrap();
    assert!(!data.contains("단위") && !data.contains("사업비") && !data.contains("항목"));
    let bytes = rich.stdout.len();
    success(&generate(&["--max-output-bytes", &bytes.to_string()]), 0);
    failure(
        &generate(&["--max-output-bytes", &(bytes - 1).to_string()]),
        "output_limit",
    );
}

#[test]
fn chunk_context_distinguishes_hidden_gaps_caches_errors_and_fragments() {
    let book =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/ledger-native.cell");
    let rich = run_path(
        "chunks",
        &book,
        &["--with-context", "--exclude-hidden", "--chunk-bytes", "128"],
    );
    let contexts = chunk_records(&rich)
        .into_iter()
        .map(|r| r["context_text"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!contexts.contains("Unit Price") && !contexts.contains("hidden source"));
    assert!(contexts.contains("A4:C4") && contexts.contains("E4:F4\t[formula cache]9\ttrue"));
    assert!(
        contexts.contains("[formula cache][error]\"#DIV/0!\"")
            && contexts.contains("[formula cache][empty saved result]")
    );
    assert!(contexts.contains("comment B4") && contexts.contains("First line\\n둘째 줄"));
    let tiny = run(
        "chunks",
        "agent-tables",
        &["--chunk-bytes", "4", "--with-context"],
    );
    success(&tiny, 0);
    let records = chunk_records(&tiny);
    let first = &records[0];
    assert_eq!(first["text"], "개");
    assert!(
        first["context_text"]
            .as_str()
            .unwrap()
            .contains("[bytes 0..3/16]\"개\"")
    );
    let pictures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/pictures-native.cell");
    let rich = run_path(
        "chunks",
        &pictures,
        &["--include-pictures", "--with-context"],
    );
    success(&rich, 2);
    let pics: Vec<_> = chunk_records(&rich)
        .into_iter()
        .filter(|r| r["kind"] == "picture")
        .collect();
    assert_eq!(pics.len(), 7);
    assert!(
        pics.iter()
            .all(|r| r["context_text"].as_str().unwrap().contains("\npicture"))
    );
}

#[test]
fn explicit_delimited_chunks_recover_literal_cells_by_sheet_id_and_original_hash() {
    let dir = TestDirectory::new("untack-delimited");
    let path = dir.path.join("book.xlsx");
    let bytes = "\u{feff}Code,City\r\n001,\"서울, 한국\"\r\n".as_bytes();
    fs::write(&path, bytes).unwrap();
    failure(&run_path("chunks", &path, &[]), "extraction_failed");
    let csv = |command: &str, args: &[&str]| {
        run_path(
            command,
            &path,
            &[&["--input-format", "csv"][..], args].concat(),
        )
    };
    let json = |command, args: &[&str]| -> Value {
        let output = csv(command, args);
        success(&output, 0);
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let hash = sha256(bytes);
    let inventory = json("sheets", &[]);
    assert_eq!(inventory["file_hash"], hash);
    assert_eq!(inventory["sheets"][0]["stored_cell_count"], 4);
    let chunk = json("chunks", &["--with-context", "--exclude-hidden"]);
    assert_eq!(chunk["sheet_id"], "csv:1");
    assert_eq!(chunk["file_hash"], hash);
    assert!(
        chunk["context_text"]
            .as_str()
            .unwrap()
            .contains("서울, 한국")
    );
    let source = &chunk["cells"][3];
    assert_eq!(source["address"], "B2");
    let range = &source["text_bytes"];
    let text = chunk["text"].as_str().unwrap();
    let start = range[0].as_u64().unwrap() as usize;
    let end = range[1].as_u64().unwrap() as usize;
    assert_eq!(&text[start..end], "서울, 한국");
    let args = [
        "--sheet-id",
        "csv:1",
        "--range",
        "B2",
        "--cells-only",
        "--expected-file-hash",
        &hash,
    ];
    let read = json("read", &args);
    assert_eq!(read["items"][0]["source"]["file_hash"], hash);
    assert_eq!(read["items"][0]["source"]["range"], "B2");
    assert_eq!(
        read["items"][0]["data"]["stored"]["value"]["value"],
        "서울, 한국"
    );
    let model = json("extract", &[]);
    assert_eq!(model["format"], "csv");
    assert_eq!(model["source"]["file_name"], "book.xlsx");
    let export = csv("export", &[]);
    success(&export, 0);
    assert!(String::from_utf8(export.stdout).unwrap().contains("001"));
    failure(&csv("chunks", &["--max-output-bytes", "8"]), "output_limit");
    failure(
        &csv("chunks", &["--password-file", "missing"]),
        "invalid_arguments",
    );
    let split_flags = Command::new(env!("CARGO_BIN_EXE_untack"))
        .args(["--password-file", "missing", "session"])
        .arg(&path)
        .args(["--input-format", "csv"])
        .output()
        .unwrap();
    failure(&split_flags, "invalid_arguments");
    fs::write(&path, b"x,y\n").unwrap();
    failure(&csv("read", &args), "changed_input");
}

#[test]
fn changing_the_delimiter_on_identical_bytes_invalidates_query_and_chunk_pages() {
    let dir = TestDirectory::new("untack-delimiter");
    let path = dir.path.join("both.txt");
    fs::write(&path, "one,row\t1\ntwo,row\t2\n").unwrap();
    for (command, flags) in [
        ("chunks", ["--chunk-bytes", "4"].as_slice()),
        ("find", &["--query", "row", "--context", "0"]),
    ] {
        let args = [flags, &["--page-size", "1", "--input-format"]].concat();
        let first = run_path(command, &path, &[args.as_slice(), &["csv"]].concat());
        success(&first, 2);
        let page: Value = serde_json::from_slice(&first.stdout).unwrap();
        let token = page["continuation"].as_str().unwrap();
        let next = |format| {
            run_path(
                command,
                &path,
                &[args.as_slice(), &[format, "--continuation", token]].concat(),
            )
        };
        success(&next("csv"), if command == "chunks" { 2 } else { 0 });
        failure(&next("tsv"), "changed_request");
    }
    failure(
        &run_path(
            "read",
            &path,
            &[
                "--input-format",
                "tsv",
                "--sheet-id",
                "csv:1",
                "--range",
                "A1",
            ],
        ),
        "unknown_sheet",
    );
}

#[test]
fn delimited_inventory_and_range_reads_validate_fields_outside_the_selection() {
    let dir = TestDirectory::new("untack-delimited-limits");
    let path = dir.path.join("input.csv");
    let limits = dir.path.join("limits.json");
    let valid = "x\n,\"escaped \"\"quotes\"\"\"";
    for (input, config) in [
        ("x\n,\"unfinished", "{}"),
        ("x\n,\0", "{}"),
        (valid, r#"{"max_cells":2}"#),
        (valid, r#"{"max_string_bytes":10}"#),
        (valid, r#"{"max_decoded_text_bytes":42}"#),
        (valid, r#"{"max_processing_millis":0}"#),
    ] {
        fs::write(&path, input).unwrap();
        fs::write(&limits, config).unwrap();
        let flags = [
            "--input-format",
            "csv",
            "--limits",
            limits.to_str().unwrap(),
        ];
        let expected = failure(&run_path("extract", &path, &flags), "extraction_failed");
        for (command, extra) in [
            ("sheets", &[][..]),
            ("read", &["--sheet", "CSV", "--range", "A1"]),
            ("read", &["--sheet", "CSV", "--range", "invalid"]),
            ("read", &["--sheet", "CSV", "--range", "A1", "--cells-only"]),
        ] {
            let args = [&flags[..], extra].concat();
            let output = run_path(command, &path, &args);
            assert_eq!(failure(&output, "extraction_failed"), expected);
        }
    }
}
