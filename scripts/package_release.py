#!/usr/bin/env python3
"""Package one Untack build and verify the extracted archive."""
import argparse
import json
from pathlib import Path
from shutil import copy, make_archive, unpack_archive
import subprocess
from tempfile import TemporaryDirectory


ROOT = Path(__file__).resolve().parents[1]


def cargo(*args):
    return subprocess.check_output(["cargo", *args], cwd=ROOT, text=True, encoding="utf-8")


def copy_dependency_licenses(target, destination, packages_to_ship):
    packages = json.loads(cargo("metadata", "--locked", "--format-version", "1",
                                "--filter-platform", target))["packages"]
    linked = set()
    for name in packages_to_ship:
        linked.update(cargo("tree", "--locked", "-p", name, "--target", target, "--prefix",
                            "none", "--edges", "normal,no-proc-macro", "--format", "{p}").splitlines())
    for package in packages:
        name = f'{package["name"]} v{package["version"]}'
        if name not in linked:
            continue
        source = Path(package["manifest_path"]).parent
        files = {path for path in source.iterdir() if path.is_file() and path.name.upper().startswith(
            ("LICENSE", "COPYING", "NOTICE", "UNLICENSE"))}
        if package["license_file"]:
            files.add(source / package["license_file"])
        if not files:
            raise SystemExit(f"No license file found for {name} ({package['license']})")
        folder = destination / name.replace(" v", "-")
        folder.mkdir(parents=True)
        for path in sorted(files):
            copy(path, folder / path.name)


def verify_archive(folder, exe, version):
    binary = folder / exe
    output = subprocess.check_output([binary, "--version"], cwd=folder, text=True).strip()
    if output != f"untack {version}":
        raise SystemExit(f"Unexpected binary version: {output}")
    match = json.loads(subprocess.check_output(
        [binary, "find", "settlement.cell", "--query", "Travel allowance", "--context", "0"],
        cwd=folder, text=True, encoding="utf-8"))
    locations = [(item["source"]["sheet_id"], item["source"]["range"])
                 for item in match["items"]]
    if locations != [("sheet:2", "A3")]:
        raise SystemExit(f"Unexpected bundled workbook match: {locations}")
    document = json.loads(subprocess.check_output(
        [binary, "read", "settlement.cell", "--sheet", "sheet:2", "--range", "B3:C3",
         "--cells-only"], cwd=folder, text=True, encoding="utf-8"))
    values = {item["source"]["range"]: item["data"]["formula"]["cache"]["raw"]["text"]
              for item in document["items"]}
    if values != {"B3": "12", "C3": "16"}:
        raise SystemExit(f"Unexpected bundled workbook results: {values}")
    if document["file_hash"] != match["file_hash"]:
        raise SystemExit("Bundled workbook citations disagree on the file hash")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--wasm-module", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    wasm = args.target == "wasm32-wasip1"
    if wasm != (args.wasm_module is not None):
        parser.error("--wasm-module is required for wasm32-wasip1 and only accepted for that target")
    metadata = json.loads(cargo("metadata", "--locked", "--no-deps", "--format-version", "1"))
    version = next(pkg["version"] for pkg in metadata["packages"] if pkg["name"] == "untack-cli")
    windows = "windows" in args.target
    exe = "untack.wasm" if wasm else "untack.exe" if windows else "untack"
    packages_to_ship = ["untack-cli", "untack-wasm"] if wasm else ["untack-cli"]
    name = f"untack-v{version}-{args.target}"
    args.output.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory() as tmp:
        folder = Path(tmp) / name
        folder.mkdir()
        copy(args.binary, folder / exe)
        copy(ROOT / "LICENSE", folder)
        copy(ROOT / "CHANGELOG.md", folder)
        copy(ROOT / "fixtures/synthetic/settlement.cell", folder)
        if wasm:
            copy(args.wasm_module, folder / "untack_markdown.wasm")
            copy(ROOT / "crates/untack-wasm/untack.mjs", folder)
            copy(ROOT / "crates/untack-wasm/spreadsheet.mjs", folder)
            copy(ROOT / "docs/WASM.md", folder / "README.md")
        for notice in ("UNICODE-LICENSE.txt", "UNICODE-NOTICE.txt"):
            copy(ROOT / "third_party" / notice, folder)
        copy_dependency_licenses(args.target, folder / "licenses", packages_to_ship)
        archive = make_archive(str(args.output.resolve() / name), "zip" if windows else "gztar",
                               root_dir=tmp, base_dir=name)
        extracted = Path(tmp) / "extracted"
        unpack_archive(archive, extracted)
        if wasm:
            subprocess.run(["node", ROOT / "scripts/check_wasm_release.mjs", extracted / name,
                            version], check=True)
        else:
            verify_archive(extracted / name, exe, version)
    print(archive)


if __name__ == "__main__":
    main()
