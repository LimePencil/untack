#!/usr/bin/env python3
"""Run public checks, with an explicit opt-in for private corpus validation."""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]


def run(*arguments: str | Path) -> None:
    """Run one check from the repository root, stopping on its first failure."""
    subprocess.run([str(argument) for argument in arguments], cwd=ROOT, check=True)


def public_checks(cargo: str) -> None:
    run(cargo, "fmt", "--all", "--", "--check")
    run(cargo, "clippy", "--workspace", "--locked", "--all-targets", "--all-features", "--", "-D", "warnings")
    run(cargo, "test", "--workspace", "--locked")
    run(sys.executable, "-m", "unittest", "discover", "-s", "scripts", "-p", "test_*.py")
    run(
        sys.executable, "-O", "-m", "unittest", "discover",
        "-s", "scripts", "-p", "test_legacy_record_oracle.py",
    )
    run(sys.executable, "scripts/test_evaluation_scoring.py")
    for generator in ("generate_fixtures.py", "generate_followup_fixtures.py"):
        run(sys.executable, ROOT / "scripts" / generator, "--check")
    run(sys.executable, "scripts/check_fixtures.py")
    run(sys.executable, "scripts/check_docs.py")


def build_release_binary(cargo: str) -> Path:
    build = subprocess.run(
        [cargo, "build", "--release", "--locked", "-p", "untack-cli", "--bin", "untack",
         "--message-format=json-render-diagnostics"],
        cwd=ROOT, check=True, stdout=subprocess.PIPE, encoding="utf-8",
    )
    executables = []
    for line in build.stdout.split("\n"):
        if not line.startswith("{"):
            continue
        event = json.loads(line)
        if event.get("reason") != "compiler-artifact":
            continue
        target = event["target"]
        executable = event.get("executable")
        if target["name"] == "untack" and target["kind"] == ["bin"] and executable:
            executables.append(Path(executable))
    if len(executables) != 1:
        raise RuntimeError(f"Cargo reported {len(executables)} Untack executables; validation requires one")
    return executables[0]


def private_checks(cargo: str, research_python: Path, output: Path) -> None:
    run(sys.executable, "scripts/acquire_fixtures.py", "--check")
    # Other ignored tests require separate credentials or write historical research
    # projections. This gate covers the two retained HanCell witness tests only.
    run(cargo, "test", "--locked", "-p", "untack-core", "--test",
        "review_adversarial", "--", "--ignored")
    binary = build_release_binary(cargo)
    for mode in ("fixtures", "corpus"):
        run(
            sys.executable, "scripts/validate_release.py", "--binary", binary,
            "--mode", mode, "--require-genuine", "--output", output / mode,
        )
    run(research_python, "scripts/validate_legacy.py", "--binary", binary,
        "--output", output / "legacy")
    run(sys.executable, "scripts/measure_table_holdout.py", "--binary", binary,
        "--output", output / "tables")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--private", action="store_true",
        help="Require local originals and run release/corpus/legacy checks",
    )
    parser.add_argument(
        "--research-python", type=Path,
        help="Python with scripts/requirements-research.txt installed",
    )
    parser.add_argument("--output", type=Path, default=ROOT / "data/check-project")
    args = parser.parse_args()
    if args.private and args.research_python is None:
        parser.error("--private requires --research-python")

    cargo = shutil.which("cargo") or str(Path.home() / ".cargo/bin/cargo")
    public_checks(cargo)
    if args.private:
        private_checks(cargo, args.research_python.resolve(), args.output.resolve())
    print("All requested checks passed.")


if __name__ == "__main__":
    main()
