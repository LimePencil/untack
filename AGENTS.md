# Repository Guidelines

## Project Structure & Module Organization

This Rust workspace contains `crates/untack-core` (spreadsheet readers, evidence models, queries, and rendering) and `crates/untack-cli` (arguments, command dispatch, sessions, and output). Core implementations are grouped under `src/extract/`, `src/model/`, `src/query/`, and `src/legacy/`. Public integration tests live in each crate’s `tests/`; private-helper unit tests stay beside their implementations.

`fixtures/` holds authored workbooks, expectations, and acquisition manifests. `scripts/` contains Python validation and research tools; `fuzz/` is a separate Cargo workspace. Start with [docs/README.md](docs/README.md) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Private originals and local results belong under ignored `data/`.

## Build, Test, and Development Commands

Use pinned Rust 1.99.0, a platform C linker, and Python 3. Run from the repository root:

- `cargo build --workspace --locked`: build both crates.
- `cargo test --workspace --locked`: run public Rust tests.
- `cargo fmt --all -- --check`: verify Rust formatting.
- `cargo clippy --workspace --locked --all-targets --all-features -- -D warnings`: reject Rust and Clippy warnings.
- `python3 scripts/check_project.py`: run formatting, Clippy, Rust/Python tests, fixture checks, and documentation-link checks.
- `cargo run -p untack-cli -- sheets fixtures/synthetic/agent-report.cell`: inspect a bundled workbook.

See [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) for optional linker overrides and private-corpus prerequisites.

## Rust Build Cache Cleanup

Reuse the Cargo target directory while a batch of builds and tests is active. For isolated builds, set `CARGO_TARGET_DIR` to a task-specific path under ignored `data/` and let Cargo create the target directory. Use separate target directories when comparing builds from different revisions.

Clean each batch's generated build files once verification finishes and no active process needs them. Run `cargo clean --target-dir "$PWD/target"` for the default workspace target, or pass the exact target directory used for that batch. Keep verification logs under `data/` and report the space reclaimed when Cargo reports it. Leave shared Cargo downloads, installed toolchains, and other tasks' targets in place.

## Coding Style & Naming Conventions

Use Rust 2024 conventions and rustfmt’s default four-space indentation. Use `snake_case` for modules/functions and `PascalCase` for types. Python uses four spaces and descriptive `snake_case` names. Keep modules focused and visibility narrow. Preserve public import paths, serialized fields, cursor ordering, and resource accounting during refactors.

## Testing Guidelines

Use Rust `#[test]` and Python `unittest` with descriptive behavior-based test names; Python test files follow `test_*.py`. Add regression cases for parser, query, and CLI behavior changes, especially malformed inputs, limits, source hashes, and missing-versus-empty values. Run affected tests, then the public runner. Report private checks separately; never run all ignored tests blindly because some require credentials or write historical artifacts. No fixed percentage coverage threshold is enforced.

## Commit & Pull Request Guidelines

Follow existing prefixes: `feat:`, `fix:`, `test:`, `docs:`, `chore:`, or scoped `refactor(query):`. Keep commits focused. PR descriptions should explain the problem, resulting behavior, validation commands/results, and remaining limitations; link relevant issues or evidence reports. Preserve unrelated work and historical measurements. Never commit original corpora, proprietary SDK files, passwords, or generated local reports.
