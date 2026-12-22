#!/usr/bin/env python3
"""Build the release WASI binaries with stable source paths."""

import argparse
import os
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true", help="Use Cargo's existing dependency cache")
    args = parser.parse_args()
    cargo_home = (ROOT / Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")).resolve()
    flags = [
        f"--remap-path-prefix={ROOT}=/untack",
        f"--remap-path-prefix={cargo_home}=/cargo",
        "-Clink-arg=--compress-relocations",
    ]
    command = ["cargo", "build", "--locked", "--release", "--target", "wasm32-wasip1",
               "-p", "untack-cli", "-p", "untack-wasm"]
    if args.offline:
        command.append("--offline")
    subprocess.run(command, cwd=ROOT, env={
        **os.environ,
        "CARGO_PROFILE_RELEASE_OPT_LEVEL": "z",
        "CARGO_PROFILE_RELEASE_LTO": "fat",
        "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "1",
        "CARGO_PROFILE_RELEASE_PANIC": "abort",
        "CARGO_HOME": str(cargo_home),
        "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags),
    }, check=True)


if __name__ == "__main__":
    main()
