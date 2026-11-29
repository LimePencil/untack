---
name: verify
description: Verify Untack CLI behavior against a binary built from the current checkout. Use when checking workbook discovery, cell citations, exports, retrieval passages, or JSON Lines sessions and collecting reproducible evidence.
---

# Verify Untack

Drive the `untack` binary to verify behavior users see. Use the [feature map](features/README.md) to choose the commands and expected results. `untack-core` and the WASI package have separate entry points and tests. [CLI reference](../../../docs/CLI.md) · [Public checks](../../../docs/DEVELOPMENT.md)

## Launch

Use a fresh Bash session on Linux or macOS with the pinned Rust toolchain, a C linker, and Python 3. Start in the checkout. The bundled fixtures need no account, service, or data import. Each run gets its own Cargo target and output paths, so runs can proceed concurrently.

```bash
set -e -o pipefail
cd "$(git rev-parse --show-toplevel)"
mkdir -p data/verify
verify_dir=$(mktemp -d "$PWD/data/verify/run.XXXXXX")
printf 'Verification evidence: %s\n' "$verify_dir"
mkdir "$verify_dir/outputs" "$verify_dir/scratch"
{
    git rev-parse HEAD
    git status --short
    rustc --version
} > "$verify_dir/source.txt"
CARGO_TARGET_DIR="$verify_dir/target" cargo build --locked -p untack-cli --bin untack \
    2>&1 | tee "$verify_dir/build.log"
untack="$verify_dir/target/debug/untack"
```

Load the function in [Helpers](#helpers), then run [Doctor](#doctor). A passing doctor means the build is ready to drive. Use the same Bash session for the recipes. Run [Cleanup](#cleanup) after the drive or a failed launch.

## Doctor

Run this read-only check after building and whenever results look wrong. It checks the executable identity and requires a usable sheet inventory from the bundled settlement workbook.

```bash
drive doctor-version 0 --version
drive doctor-sheets 0 sheets fixtures/synthetic/settlement.cell
python3 - "$verify_dir" <<'PY'
import json
from pathlib import Path
import sys

run = Path(sys.argv[1])
assert (run / "doctor-version.stdout").read_text().startswith("untack ")
inventory = json.loads((run / "doctor-sheets.stdout").read_bytes())
assert inventory["extraction_status"] == "complete_for_supported_scope"
assert inventory["response_status"] == "complete"
assert [(s["id"], s["name"], s["visibility"]) for s in inventory["sheets"]] == [
    ("sheet:1", "Summary", "visible"),
    ("sheet:2", "Archive", "hidden"),
]
PY
```

## Drive

Use the exact commands in the selected [feature recipe](features/README.md). Each `drive` call starts an isolated child process and preserves its stdout and stderr separately. For `session`, redirect a file of JSON Lines requests into the same child and close stdin at the end of the batch. Keep request files with the evidence.

Match the expected exit and inspect the actual content. Exit `0` indicates a complete response within supported scope. Exit `2` can mean partial extraction, pagination, a truncated field, or a partial save. Check the response status or save receipt before interpreting it. For exit `1`, check stderr for command errors and stdout for `session` request errors.

## Evidence

- Keep `source.txt`, `build.log`, and the transcripts under the printed `data/verify/run.*` directory. Each `runs/<step>/commands.jsonl` records the actual arguments, executable and input hashes, stdout, stderr, and exit code. Read `<step>.stdout` and `<step>.stderr` to inspect the latest invocation for that label.
- Drive public commands against the relevant fixture. Compare fields to the fixture expectations or original workbook records. For a citation, verify the workbook hash, sheet ID, and address. For a saved file, open it, check its bytes against the receipt, and confirm the input stayed unchanged using the before and after hashes in the transcript.
- Store generated documents and pictures in `outputs/`. For a failure expected to leave a destination untouched, compare the file before and after. If a precondition is unavailable, record the attempted command and the exact missing input.

## Cleanup

Let child commands exit. Close stdin for any interactive `session` you started and wait for that process. After the last build or command finishes, run the following with the same `verify_dir`. Retain the evidence directory, including `outputs/`.

```bash
: "${verify_dir:?Run Launch first}"
cargo clean --target-dir "$verify_dir/target" 2>&1 | tee "$verify_dir/cleanup.log"
rm -rf -- "$verify_dir/scratch"
test ! -e "$verify_dir/target"
```

After a completed drive, confirm the relevant transcript and any saved output are still readable.

## Helpers

`drive STEP EXPECTED_EXIT UNTACK_ARGS...` uses the repository's [command logger](../../../scripts/eval_command.py). Use a distinct step label for each action and inspect its saved streams. An unexpected exit fails the function after it saves the evidence.

```bash
drive() {
    local step=$1 expected=$2 actual=0
    shift 2
    python3 scripts/eval_command.py --artifact-root "$verify_dir" --run-id "$step" -- \
        "$untack" "$@" > "$verify_dir/$step.stdout" 2> "$verify_dir/$step.stderr" \
        || actual=$?
    if [[ $actual != "$expected" ]]; then
        cat "$verify_dir/$step.stderr" >&2
        printf '%s: expected exit %s, got %s\n' "$step" "$expected" "$actual" >&2
        return 1
    fi
}
```
