#!/usr/bin/env python3
"""Package one Untack build and verify the extracted archive."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
from shutil import copy, make_archive, unpack_archive
import subprocess
from tempfile import TemporaryDirectory
from typing import NamedTuple


ROOT = Path(__file__).resolve().parents[1]
SETTLEMENT_FIXTURE = ROOT / "fixtures/synthetic/settlement.cell"
NATIVE_FIXTURE = ROOT / "fixtures/hancell/linked-report-native.cell"
WASI_TARGET = "wasm32-wasip1"
WASI_MODULE = "untack_markdown.wasm"
WASI_LAUNCHERS = ("untack.mjs", "spreadsheet.mjs")
LINUX_RUNTIME_IMAGES = {
    "x86_64-unknown-linux-gnu": (
        "ubuntu:22.04@sha256:b000e69a50ff940390233025e7a337fb8469b509e2334fa4d018ac30f3e18cdb",
    ),
    "x86_64-unknown-linux-musl": (
        "ubuntu:20.04@sha256:8feb4d8ca5354def3d8fce243717141ce31e2c428701f6682bd2fafe15388214",
        "almalinux:8@sha256:768bedc30fe0a536adb0a65d2eddb7caad364e514fbddd0ae9e026975f590342",
    ),
}


class ReleaseLayout(NamedTuple):
    root: str
    suffix: str
    executable: str

    @property
    def archive_name(self) -> str:
        return self.root + self.suffix

    @property
    def archive_format(self) -> str:
        return "zip" if self.suffix == ".zip" else "gztar"


def release_layout(version: str, target: str) -> ReleaseLayout:
    root = f"untack-v{version}-{target}"
    if "windows" in target:
        return ReleaseLayout(root, ".zip", "untack.exe")
    return ReleaseLayout(root, ".tar.gz", "untack.wasm" if target == WASI_TARGET else "untack")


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


def verify_archive(folder, exe, version, linux_image=None):
    command = [folder / exe]
    if linux_image is not None:
        command = [
            "docker", "run", "--rm", "--platform", "linux/amd64", "--network", "none",
            "--mount", f"type=bind,source={folder},target=/archive,readonly",
            "--workdir", "/archive", linux_image, f"./{exe}",
        ]
    output = subprocess.check_output([*command, "--version"], cwd=folder, text=True).strip()
    if output != f"untack {version}":
        raise SystemExit(f"Unexpected binary version: {output}")
    match = json.loads(subprocess.check_output(
        [*command, "find", "settlement.cell", "--query", "Travel allowance", "--context", "0"],
        cwd=folder, text=True, encoding="utf-8"))
    locations = [(item["source"]["sheet_id"], item["source"]["range"])
                 for item in match["items"]]
    if locations != [("sheet:2", "A3")]:
        raise SystemExit(f"Unexpected bundled workbook match: {locations}")
    document = json.loads(subprocess.check_output(
        [*command, "read", "settlement.cell", "--sheet", "sheet:2", "--range", "B3:C3",
         "--cells-only"], cwd=folder, text=True, encoding="utf-8"))
    values = {item["source"]["range"]: item["data"]["formula"]["cache"]["raw"]["text"]
              for item in document["items"]}
    if values != {"B3": "12", "C3": "16"}:
        raise SystemExit(f"Unexpected bundled workbook results: {values}")
    if document["file_hash"] != match["file_hash"]:
        raise SystemExit("Bundled workbook citations disagree on the file hash")

    result = subprocess.run(
        [*command, "read", NATIVE_FIXTURE.name, "--sheet", "Linked Report", "--range", "B2:B7",
         "--cells-only"], cwd=folder, capture_output=True, text=True, encoding="utf-8")
    if result.returncode != 2:
        raise SystemExit(
            f"Expected exit code 2 for {NATIVE_FIXTURE.name}, got {result.returncode}\n"
            f"stdout: {result.stdout}\nstderr: {result.stderr}")
    document = json.loads(result.stdout)
    statuses = (document["extraction_status"], document["response_status"])
    if statuses != ("partial", "complete"):
        raise SystemExit(f"Unexpected native workbook extraction and response statuses: {statuses}")
    file_hash = sha256((folder / NATIVE_FIXTURE.name).read_bytes()).hexdigest()
    if document["file_hash"] != file_hash:
        raise SystemExit(f"Unexpected native workbook hash: {document['file_hash']}")
    rows = [
        (item["source"]["range"], item["source"]["sheet_id"], item["source"]["file_hash"],
         item["data"]["formula"]["cache"]["value"])
        for item in document["items"]
    ]
    expected_rows = [
        (f"B{row}", "sheet2", file_hash, {"type": "number", "value": value})
        for row, value in enumerate((23, 46, 42, 7, 18, 26), start=2)
    ]
    if rows != expected_rows:
        raise SystemExit(f"Unexpected native workbook results: {rows}")
    formula = document["items"][0]["data"]["formula"]
    expression = formula["derived_expression"]["value"]
    freshness = formula["cache"]["freshness"]
    if expression != "'[source-native.cell]Source Data'!$B$2" or freshness != "unknown":
        raise SystemExit(f"Unexpected native workbook B2 formula or freshness: {expression}, {freshness}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--wasm-module", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--verify-linux-runtime", action="store_true",
                        help="also verify the extracted Linux x86-64 archive in Docker")
    args = parser.parse_args()
    wasm = args.target == WASI_TARGET
    if wasm != (args.wasm_module is not None):
        parser.error("--wasm-module is required for wasm32-wasip1 and only accepted for that target")
    if args.verify_linux_runtime and args.target not in LINUX_RUNTIME_IMAGES:
        parser.error("--verify-linux-runtime requires a Linux x86-64 release target")
    metadata = json.loads(cargo("metadata", "--locked", "--no-deps", "--format-version", "1"))
    version = next(pkg["version"] for pkg in metadata["packages"] if pkg["name"] == "untack-cli")
    layout = release_layout(version, args.target)
    packages_to_ship = ["untack-cli", "untack-wasm"] if wasm else ["untack-cli"]
    args.output.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory() as tmp:
        folder = Path(tmp) / layout.root
        folder.mkdir()
        copy(args.binary, folder / layout.executable)
        copy(ROOT / "LICENSE", folder)
        copy(ROOT / "CHANGELOG.md", folder)
        copy(SETTLEMENT_FIXTURE, folder)
        if wasm:
            copy(args.wasm_module, folder / WASI_MODULE)
            for launcher in WASI_LAUNCHERS:
                copy(ROOT / "crates/untack-wasm" / launcher, folder)
            copy(ROOT / "docs/WASM.md", folder / "README.md")
        else:
            copy(NATIVE_FIXTURE, folder)
        for notice in ("UNICODE-LICENSE.txt", "UNICODE-NOTICE.txt"):
            copy(ROOT / "third_party" / notice, folder)
        if args.target == "x86_64-unknown-linux-musl":
            copy(ROOT / "third_party/MUSL-1.2.5-COPYRIGHT.txt", folder)
        copy_dependency_licenses(args.target, folder / "licenses", packages_to_ship)
        archive = make_archive(str(args.output.resolve() / layout.root), layout.archive_format,
                               root_dir=tmp, base_dir=layout.root)
        extracted = Path(tmp) / "extracted"
        unpack_archive(archive, extracted)
        if wasm:
            subprocess.run(["node", ROOT / "scripts/check_wasm_release.mjs", extracted / layout.root,
                            version], check=True)
        else:
            verify_archive(extracted / layout.root, layout.executable, version)
            if args.verify_linux_runtime:
                for image in LINUX_RUNTIME_IMAGES[args.target]:
                    print(f"Verifying {layout.root} in {image}", flush=True)
                    verify_archive(extracted / layout.root, layout.executable, version, linux_image=image)
    print(archive)


if __name__ == "__main__":
    main()
