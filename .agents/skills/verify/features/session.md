# Reuse a workbook snapshot

Run multiple queries through one CLI process. Requests within the session limits use the same workbook snapshot and receive a JSON reply on stdout.

## Sub-features

- `request` runs inventory and cell reads in one process and matches one-shot output.
- `recover` reports an invalid request and continues with the next request.
- `limit` stops the session when a transport limit is exceeded.

## How to get to it (user POV)

- Start `session FILE` and write one JSON request per line to stdin. Read the responses from stdout and close stdin when finished.
- Redirect a saved request file into `session FILE` to verify a repeatable batch.

## Driving it with the command logger

Preconditions. Doctor passes and `fixtures/synthetic/settlement.cell` is present. [Session protocol](../../../../docs/CLI.md#reusing-an-immutable-workbook-snapshot)

```bash
book=fixtures/synthetic/settlement.cell
cat > "$verify_dir/session-requests.jsonl" <<'JSONL'
{"operation":"sheets"}
{"operation":"read","sheet_id":"sheet:2","range":"B3:C3","cells_only":true}
JSONL
drive session-batch 0 session "$book" < "$verify_dir/session-requests.jsonl"
drive session-sheets 0 sheets "$book"
drive session-read 0 read "$book" --sheet-id sheet:2 --range B3:C3 --cells-only
cat "$verify_dir/session-sheets.stdout" "$verify_dir/session-read.stdout" \
    | cmp - "$verify_dir/session-batch.stdout"

cat > "$verify_dir/session-errors.jsonl" <<'JSONL'
{"operation":"read","sheet_id":"sheet:missing","range":"A1"}
{"operation":"sheets"}
JSONL
drive session-recover 1 session "$book" < "$verify_dir/session-errors.jsonl"
drive session-limit 1 session "$book" --max-requests 1 < "$verify_dir/session-requests.jsonl"
cmp "$verify_dir/session-sheets.stdout" "$verify_dir/session-limit.stdout"
```

- The first batch returns exactly two lines, identical to the outputs from the corresponding one-shot commands. Both report the same workbook hash. The read cites hidden `sheet:2`, with saved values `12` and `16`.
- The second batch writes an `unknown_sheet` error followed by the successful inventory on stdout. Keep both request files with the command transcripts.
- With `--max-requests 1`, stdout contains the inventory alone. Stderr reports `session_limit` and the process exits.

## Gotchas

- Capture stderr separately to keep the stdout replies parseable as JSON Lines.
- The batch closes stdin before inspecting responses. To verify response timing or exchange a continuation interactively, run the same `session` command with separate stdin and stdout pipes. Send and flush one request, capture its response while stdin is open, and close stdin after the last response.
- Start a new session to observe changes to workbook bytes. If the behavior under test requires `--cache-dir`, use an owner-only directory under `scratch/` for that run.
