# Reproducing checks

See the [architecture guide](ARCHITECTURE.md) for code ownership and the
[script guide](../scripts/README.md) for validation and research entry points.

The public checks require the pinned Rust toolchain, a platform C linker and Python 3. They need no original workbook downloads, model access or Python third-party packages:

```bash
python3 scripts/check_project.py
```

The native benchmark tests use Python's `resource` module and GNU time at
`/usr/bin/time`. Run the full public checks on Linux or WSL with GNU time installed.

`cargo` must be on PATH or installed at `~/.cargo/bin/cargo`. On Linux or WSL,
if your setup requires a linker override, set it to the absolute path of your
installed linker or wrapper:

```bash
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/path/to/linker
```

`check_project.py` checks Rust formatting and runs the Rust and Python tests,
including the standalone grader and an optimized-Python run of the legacy oracle
tests. It also compares regenerated fixture bytes, checks independent fixture
expectations, and verifies local file links in the maintained guides. The
[Public checks workflow](../.github/workflows/public-checks.yml) runs the same
command on pushes to `main` and on pull requests.

For the two public [formula answer checks](FORMULA_CONTEXT.md), run
`cargo test --locked -p untack-cli --test cli_workflow formula_context`.
The tests check the CLI evidence. Scoring an agent's final answer is a separate step.

`generate_followup_fixtures.py` creates the three authored CFB, Cell8, and BIFF8
examples under `fixtures/legacy/`. They exercise numeric zero, saved formula
values and errors, inert derived macro expressions, and a continued formula
string that changes encoding. They contain no downloaded workbook bytes
and supplement the larger Rust adversarial corpus.

## Original inputs and research environment

`fixtures/acquisition.json` records local destinations, original hashes, source URLs and archive members for the seven pinned modern fixtures, four legacy originals and six additional table workbooks. Check availability without network access:

```bash
python3 scripts/acquire_fixtures.py --check
```

To acquire one missing original, explicitly select its manifest ID:

```bash
python3 scripts/acquire_fixtures.py --fetch random-name-picker
```

The downloader bounds source/member bytes, checks pinned archive and workbook hashes, and never substitutes changed bytes or overwrites an existing differing file. ZIP members are read individually, not extracted as paths. Download availability does not establish redistribution permission; original files remain under ignored `data/`. If a source disappears or changes, report that input as unavailable. The original 174-file inventory and historical baseline executables are not recreated by this helper.

Independent legacy comparisons need only these research dependencies:

```bash
python3 -m venv data/research-venv
data/research-venv/bin/python -m pip install -r scripts/requirements-research.txt
python3 scripts/check_project.py --private --research-python data/research-venv/bin/python
```

The private runner selects the two original-workbook tests in `review_adversarial`,
then runs the fixture/corpus release checks, four-file legacy oracle and table
holdout checks. Other ignored tests have their own prerequisites; some write
historical research projections or require environment-supplied passwords. Run
those explicitly after reviewing their inputs/output destinations, rather than
using a blanket workspace `--ignored` invocation.

The full private runner additionally requires the retained 174-file corpus/manifest and public HTML/PDF oracle artifacts used by `verify_legacy_public_content.py`. A fresh checkout with only the downloaded workbooks cannot reproduce those oracle comparisons. Missing inputs fail explicitly.

## Coverage-guided fuzzing

`fuzz/` is a separate Cargo workspace with its own lockfile and pinned `libfuzzer-sys`; it adds no production dependency. Its `extract` target exercises canonical and compact parsing, bounded inspection, and Markdown rendering on the same input. Typed resource/format failures are expected; panics fail the run. Input/model/output/time ceilings keep cases bounded.

With a nightly toolchain and cargo-fuzz installed, the usual rust-fuzz workflow is:

```bash
mkdir -p fuzz/corpus/extract
cp fixtures/synthetic/*.cell fixtures/legacy/*.cell fixtures/legacy/*.nxl fuzz/corpus/extract/
cargo +nightly fuzz run extract -- -max_total_time=60 -timeout=5 -rss_limit_mb=1024 -max_len=131072
```

Run longer campaigns separately, preserve crash files, and reduce each finding into a deterministic regression. A short run is a smoke check, not exhaustive validation. See the [official setup](https://rust-fuzz.github.io/book/cargo-fuzz/setup.html) and [manual libFuzzer instrumentation](https://github.com/rust-fuzz/libfuzzer#manual-usage).

The local recorded run used the manual route with Rust 1.99.0, coverage instrumentation and no address sanitizer. An explicit `--target` keeps host build scripts uninstrumented:

```bash
RUSTFLAGS='-C passes=sancov-module -C llvm-args=-sanitizer-coverage-level=3 -C llvm-args=-sanitizer-coverage-inline-8bit-counters -C llvm-args=-sanitizer-coverage-pc-table' \
  cargo build --manifest-path fuzz/Cargo.toml --release --locked --target x86_64-unknown-linux-gnu
fuzz/target/x86_64-unknown-linux-gnu/release/extract fuzz/corpus/extract \
  -max_total_time=60 -timeout=5 -rss_limit_mb=1024 -max_len=131072
```

A working C++ compiler is needed for libFuzzer. On this host a local Zig C++ wrapper removes cc-rs's incompatible `--target=x86_64-unknown-linux-gnu` spelling, with `CXXSTDLIB=c++`. The project does not modify global compiler configuration.

## Current-feature agent evaluation

`fixtures/current_agent_tasks.json` declares six questions with two fresh repetitions each, covering hidden sheets, missing/empty/zero caches, HTML presentation/partial-success receipts, concise export, genuine legacy formulas and continued binary string results. Freeze identities before assigning agents:

```bash
python3 scripts/prepare_current_evaluation.py --binary target/release/untack \
  --output data/current-evaluation
```

Preparation never runs an agent and refuses to overwrite an existing plan. Give each independent agent only its assigned question, input path, CLI help, answer template and logging instructions. Use `scripts/eval_command.py --artifact-root data/current-evaluation --run-id RUN -- /absolute/untack ...` for every CLI command. Preserve errors and initial answers. Review every claim/citation against original XML, authored fixture facts or original binary records, and review the actual generated document for presentation claims. Record requested/inherited model settings accurately; unavailable resolved model identifiers stay null. This revised protocol is separate from the historical 39-run gate. Never convert unrun assignments or deterministic checks into an agent accuracy score.

The completed 2026-10-19 feature evaluation is summarized in [CURRENT_AGENT_EVALUATION.json](CURRENT_AGENT_EVALUATION.json). Its immutable protocol/plan retain their original preparation status; subsequent launch metadata, answers, logs, source review and results are separate artifacts under `data/project-followup-20261019/agent-evaluation-final/`. With those local artifacts present, rerun `python3 data/project-followup-20261019/agent-evaluation-final/verify_artifacts.py` to check executable/input identities, answer hashes, logged source references, generated files and receipts. Semantic judgements are retained in `manual-review.json`; this checker does not independently grade natural-language correctness. Preserve the separately logged initial help call under `data/project-followupup-20261019/` as the report documents.

## Expanded legacy corpus

The [legacy expansion report](LEGACY_EXPANSION.md) covers 284 additional originals and a non-workbook sidecar. Use `--manifest fixtures/legacy_expansion.json` with `scripts/acquire_fixtures.py` to check or fetch pinned inputs; supporting PDF inputs are included. Publisher session cookies are kept only for one download. Run `scripts/evaluate_legacy_corpus.py --binary target/release/untack --output data/legacy-expansion-recheck` with the research Python to compare all originals with the separate record decoder and verify original token/cache bytes. `scripts/verify_legacy_expansion_pdf.py` checks the separately transcribed PDF values. These expanded checks are explicit and are not silently added to the original four-file private gate.

## Build WASI modules

Run `python3 scripts/build_wasm.py` with the pinned Rust toolchain and the
`wasm32-wasip1` target. The script optimizes the CLI and reactor for size with
fat LTO, one code generation unit, and compressed relocations. Native builds
keep their Cargo profile. WASI uses the canonical OOXML worksheet parser
for both dense and sparse sheets. Native builds also have blank-cell
compaction and independent scalar comparison.

Optional flags control the output under `target/wasm32-wasip1/release/`
(or the same path under `CARGO_TARGET_DIR`).

- `--reactor-only` builds the full Node.js API without the CLI. This keeps
  CLI password handling and its dependencies out of the reactor build.
  The Rust library's default `encryption` feature and the CLI retain password
  support. The reactor still reports encrypted workbooks to callers.
- `--reader binary` or `--reader xml` builds a single reader without the CLI.
  These builds write `untack_binary.wasm` or `untack_xml.wasm` alongside the
  general module. Each accepts `--brotli` and `--wasm-opt`. Both readers share a
  Cargo cache under `target/readers/` so that neither replaces the general module.
- `--wasm-opt` runs Binaryen's `wasm-opt` (tested with version 120) on both
  binaries. Use the files in `optimized/` when packaging the smallest raw WASM.
- `--brotli` uses Node.js to write a `.wasm.br` file alongside the reactor.
  With `--wasm-opt`, the compressed file is in `optimized/`.
  Compare compressed sizes separately. Binaryen can increase the compressed size.

For a compressed Node.js installation, copy the `.br` file and both `.mjs`
files from `crates/untack-wasm/` into the same directory. Include the license
notices with your distribution. The loaders prefer a raw reactor if present.
Markdown, workbook and spreadsheet readers share the compiled module and
create a new WASI instance for each workbook.

To compare the [optional readers](WASM.md#load-a-reader-by-file-contents) with
the general reactor, build all three and run the integration check.

```sh
python3 scripts/build_wasm.py --reactor-only
python3 scripts/build_wasm.py --reader binary
python3 scripts/build_wasm.py --reader xml
node scripts/check_wasm_readers.mjs "${CARGO_TARGET_DIR:-target}/wasm32-wasip1/release"
```

## Prepare release archives

Run **Release builds** from the GitHub Actions tab using the branch or commit
you intend to release. The workflow builds the locked Rust workspace for Linux
x86-64 (GNU and static musl), Apple silicon macOS, Windows x86-64, and WASI
Preview 1. Each job extracts its archive and runs the packaged CLI against a
bundled workbook. The WASI job also checks the Node.js Markdown API against
OOXML and Cell8 workbooks.

The Linux jobs also run the extracted CLI and bundled workbooks in Docker.
The GNU archive runs in Ubuntu 22.04. The static musl archive runs in Ubuntu
20.04 and AlmaLinux 8. The musl archive includes the
[musl 1.2.5 copyright notice](../third_party/MUSL-1.2.5-COPYRIGHT.txt) for the
libc bundled with the pinned Rust toolchain.

To package and verify the musl archive locally, run the following on Linux
x86-64 with Docker available. To check the GNU runtime, set `target` to
`x86_64-unknown-linux-gnu` on a build host that produces a binary compatible with
Ubuntu 22.04.

```bash
target=x86_64-unknown-linux-musl
rustup target add "$target"
cargo build --locked --release -p untack-cli --target "$target"
python3 scripts/package_release.py --target "$target" \
  --binary "target/$target/release/untack" --output data/release-assets \
  --verify-linux-runtime
```

Check out the commit you intend to release. Set `run_id` to the **Release
builds** run ID and `version` to the workspace version without the `v` prefix.
The commands below download artifacts only if the run succeeded and its head
matches the checkout.

```bash
run_id=123456789
version=0.1.6
release_dir="data/release-v$version-$run_id"
checkout_sha=$(git rev-parse HEAD)
run_head=$(gh run view "$run_id" --json headSha,conclusion --jq '.headSha + " " + .conclusion')
test -n "$checkout_sha" && test "$run_head" = "$checkout_sha success" &&
  mkdir -p data && mkdir "$release_dir" &&
  gh run download "$run_id" --dir "$release_dir/downloads" &&
  python3 scripts/stage_release.py --version "$version" \
    --artifacts "$release_dir/downloads" --output "$release_dir/assets"
```

The staging command verifies archive integrity and checks executable and
module names. It compares bundled workbooks and release text against the
checkout. It copies the five archives and writes `SHA256SUMS` in the new
`assets` directory. Attach those six files to a GitHub release draft that
targets the same commit. Keep the draft until the release is ready to publish.
