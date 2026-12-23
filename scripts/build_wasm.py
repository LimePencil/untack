#!/usr/bin/env python3
"""Build the release WASI binaries with stable source paths."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess


ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true", help="Use Cargo's existing dependency cache")
    parser.add_argument("--wasm-opt", action="store_true",
                        help="Write smaller WASI binaries under release/optimized using Binaryen")
    parser.add_argument("--brotli", action="store_true",
                        help="Also compress the Node.js reactor using Node's Brotli encoder")
    parser.add_argument("--reactor-only", action="store_true",
                        help="Build only the multi-format Node.js module without CLI dependencies")
    parser.add_argument("--reader", choices=("binary", "xml"),
                        help="Build only the reactor for the chosen spreadsheet reader")
    args = parser.parse_args()
    cargo_home = (ROOT / Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")).resolve()
    flags = [
        f"--remap-path-prefix={ROOT}=/untack",
        f"--remap-path-prefix={cargo_home}=/cargo",
        "-Clink-arg=--compress-relocations",
    ]
    command = ["cargo", "build", "--locked", "--release", "--target", "wasm32-wasip1",
               "-p", "untack-wasm"]
    target = ROOT / os.environ.get("CARGO_TARGET_DIR", "target")
    release = target / "wasm32-wasip1" / "release"
    reactor = f"untack_{args.reader or 'markdown'}.wasm"
    binaries = [reactor]
    if args.reader:
        reader_target = target / "readers"
        command.extend(["--target-dir", str(reader_target), "--features",
                        f"untack-wasm/{args.reader}-reader"])
    elif not args.reactor_only:
        command.extend(["-p", "untack-cli"])
        binaries.append("untack.wasm")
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

    if args.reader:
        release.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(
            reader_target / "wasm32-wasip1" / "release" / "untack_markdown.wasm",
            release / reactor,
        )
    if args.wasm_opt:
        optimized = release / "optimized"
        optimized.mkdir(exist_ok=True)
        for name in binaries:
            subprocess.run([
                "wasm-opt", release / name,
                "--enable-bulk-memory", "--enable-sign-ext", "--enable-nontrapping-float-to-int",
                "--enable-multivalue", "--enable-reference-types",
                "-Oz", "--merge-similar-functions", "--code-folding",
                "--duplicate-function-elimination", "--reorder-functions", "--reorder-locals",
                "--optimize-stack-ir", "-o", optimized / name,
            ], check=True)
        release = optimized
    if args.brotli:
        subprocess.run([
            "node", "-e",
            'const fs = require("node:fs"), path = process.argv[1];'
            'fs.writeFileSync(path + ".br", require("node:zlib").brotliCompressSync(fs.readFileSync(path)))',
            release / reactor,
        ], check=True)


if __name__ == "__main__":
    main()
