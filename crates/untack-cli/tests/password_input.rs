use std::{
    fs,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[test]
fn password_file_is_bounded_and_errors_do_not_echo_its_contents() {
    let path = std::env::temp_dir().join(format!(
        "untack-password-test-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    for (bytes, expected) in [
        (vec![b'S'; 4097], "password file exceeds 4096 bytes"),
        (
            vec![0xff, 0xfe, b'S'],
            "password file must contain UTF-8 text",
        ),
    ] {
        fs::write(&path, bytes).unwrap();
        for operation in ["sheets", "session"] {
            let output = Command::new(env!("CARGO_BIN_EXE_untack"))
                .args([operation, "unused.xlsx", "--password-file"])
                .arg(&path)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stdout.is_empty());
            let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
            assert_eq!(error["error"]["code"], "invalid_password");
            assert_eq!(error["error"]["message"], expected);
        }
    }
    fs::remove_file(path).unwrap();
}
