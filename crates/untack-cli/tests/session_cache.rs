#![cfg(unix)]

mod support;

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use support::{TestDirectory, fixture};

const DIRECTORY_PREFIX: &str = "untack-cache-test";

fn session(input: &Path, cache: Option<&Path>, args: &[&str]) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_untack"));
    command.arg("session").arg(input).args(args);
    if let Some(cache) = cache {
        command.arg("--cache-dir").arg(cache);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(
        concat!(
            "{\"operation\":\"sheets\"}\n",
            "{\"operation\":\"inspect\",\"preview_cells\":0}\n",
            "{\"operation\":\"read\",\"sheet\":\"sheet1\",\"range\":\"A1:B2\",\"cells_only\":true}\n",
            "{\"operation\":\"chunks\",\"page_size\":1000}\n",
        )
        .as_bytes(),
    );
    child.wait_with_output().unwrap()
}

fn entries(path: &Path) -> Vec<PathBuf> {
    fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}

#[test]
fn cached_responses_match_and_corruption_is_replaced() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let cache = directory.path.join("cache");
    let input = fixture("agent-report");
    let ordinary = session(&input, None, &[]);
    let first = session(&input, Some(&cache), &[]);
    assert_eq!(ordinary.stdout, first.stdout);
    assert_eq!(ordinary.status.code(), first.status.code());
    let files = entries(&cache);
    assert_eq!(files.len(), 1);
    let entry = &files[0];
    let metadata = fs::metadata(entry).unwrap();
    let second = session(&input, Some(&cache), &[]);
    assert_eq!(ordinary.stdout, second.stdout);
    assert_eq!(
        metadata.modified().unwrap(),
        fs::metadata(entry).unwrap().modified().unwrap()
    );
    let mut corrupt = fs::read(entry).unwrap();
    *corrupt.last_mut().unwrap() ^= 1;
    fs::write(entry, &corrupt).unwrap();
    let repaired = session(&input, Some(&cache), &[]);
    assert_eq!(ordinary.stdout, repaired.stdout);
    assert_ne!(fs::read(entry).unwrap(), corrupt);
    assert_eq!(entries(&cache).len(), 1);
}

#[test]
fn source_changes_and_stricter_limits_do_not_reuse_old_snapshots() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = directory.path.join("book.cell");
    let cache = directory.path.join("cache");
    fs::copy(fixture("agent-report"), &input).unwrap();
    let first = session(&input, Some(&cache), &[]);
    fs::copy(fixture("cell-semantics"), &input).unwrap();
    let changed = session(&input, Some(&cache), &[]);
    assert_ne!(first.stdout, changed.stdout);
    assert_eq!(changed.stdout, session(&input, None, &[]).stdout);
    assert_eq!(entries(&cache).len(), 2);
    let limits = directory.path.join("limits.json");
    fs::write(&limits, b"{\"max_cells\":1}").unwrap();
    let restricted = session(
        &input,
        Some(&cache),
        &["--limits", limits.to_str().unwrap()],
    );
    assert_eq!(restricted.status.code(), Some(1));
    assert!(restricted.stdout.is_empty());
    assert_eq!(entries(&cache).len(), 2);
}

#[test]
fn cache_entry_limit_keeps_successful_queries_and_removes_temporary_files() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let cache = directory.path.join("cache");
    let input = fixture("agent-report");
    let small = session(&input, Some(&cache), &["--max-cache-bytes", "1024"]);
    assert_eq!(small.stdout, session(&input, None, &[]).stdout);
    assert!(entries(&cache).is_empty());
}

#[test]
fn cached_numbers_and_formula_results_keep_exact_float_values() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let cache = directory.path.join("cache");
    let input = directory.path.join("numbers.xml");
    fs::write(
        &input,
        r#"<Workbook xmlns="urn:schemas-microsoft-com:office:spreadsheet"
        xmlns:ss="urn:schemas-microsoft-com:office:spreadsheet">
        <Worksheet ss:Name="sheet1"><Table><Row>
        <Cell><Data ss:Type="Number">1.522277362233831e-42</Data></Cell>
        <Cell ss:Formula="=RC[-1]"><Data ss:Type="Number">1.522277362233831e-42</Data></Cell>
        </Row></Table></Worksheet></Workbook>"#,
    )
    .unwrap();
    let ordinary = session(&input, None, &[]);
    assert!(matches!(ordinary.status.code(), Some(0 | 2)));
    let cold = session(&input, Some(&cache), &[]);
    let warm = session(&input, Some(&cache), &[]);
    assert_eq!(ordinary.stdout, cold.stdout);
    assert_eq!(ordinary.stdout, warm.stdout);
    assert_eq!(entries(&cache).len(), 1);
    let output = String::from_utf8(warm.stdout).unwrap();
    assert!(output.contains("1.522277362233831e-42"));
}

#[cfg(unix)]
#[test]
fn cache_directory_must_be_private_and_must_not_be_a_symlink() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let cache = directory.path.join("cache");
    fs::create_dir(&cache).unwrap();
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o755)).unwrap();
    let input = fixture("agent-report");
    let public = session(&input, Some(&cache), &[]);
    assert_eq!(public.status.code(), Some(1));
    assert!(public.stdout.is_empty());
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
    let link = directory.path.join("link");
    symlink(&cache, &link).unwrap();
    let linked = session(&input, Some(&link), &[]);
    assert_eq!(linked.status.code(), Some(1));
    assert!(linked.stdout.is_empty());
}
