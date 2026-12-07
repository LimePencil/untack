#!/usr/bin/env python3
"""Validate downloaded Release builds artifacts and stage archives with SHA256SUMS."""
from __future__ import annotations

import argparse
import gzip
from hashlib import sha256
from pathlib import Path
import re
from shutil import copyfile
import stat
import tarfile
from tempfile import TemporaryDirectory
import zipfile
import zlib

from package_release import (
    NATIVE_FIXTURE,
    ROOT,
    SETTLEMENT_FIXTURE,
    WASI_LAUNCHERS,
    WASI_MODULE,
    WASI_TARGET,
    ReleaseLayout,
    release_layout,
)


TARGETS = (
    "aarch64-apple-darwin",
    WASI_TARGET,
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
    "x86_64-unknown-linux-musl",
)
RELEASE_TEXT = ("CHANGELOG.md", "LICENSE")


def require_children(directory: Path, expected: set[str]) -> None:
    actual = {path.name for path in directory.iterdir()}
    if actual != expected:
        raise ValueError(f"{directory} must contain {sorted(expected)}, found {sorted(actual)}")


def find_archives(version: str, artifacts: Path) -> list[tuple[str, ReleaseLayout, Path]]:
    directories = {f"untack-{target}": target for target in TARGETS}
    require_children(artifacts, set(directories))
    archives = []
    for name, target in directories.items():
        directory = artifacts / name
        if directory.is_symlink() or not directory.is_dir():
            raise ValueError(f"Expected an artifact directory at {directory}")
        layout = release_layout(version, target)
        require_children(directory, {layout.archive_name})
        source = directory / layout.archive_name
        if source.is_symlink() or not source.is_file():
            raise ValueError(f"Expected an archive file at {source}")
        archives.append((target, layout, source))
    return archives


def validate_members(layout, expected, members, open_member):
    seen = set()
    for name, is_directory, is_file, size, member in members:
        if is_directory:
            name = name.removesuffix("/")
        parts = name.split("/")
        if (parts[0] != layout.root or (len(parts) == 1 and not is_directory)
                or any(part in ("", ".", "..") for part in parts) or "\\" in name or "\0" in name):
            raise ValueError(f"Unexpected archive entry path {name!r}")
        if name in seen:
            raise ValueError(f"Duplicate archive entry {name!r}")
        seen.add(name)
        if not is_file and not is_directory:
            raise ValueError(f"Expected a regular file or directory at {name!r}")
        required = len(parts) == 2 and parts[1] in expected
        if required and (not is_file or size <= 0):
            raise ValueError(f"Expected a nonempty regular file at {name!r}")
        if not is_file:
            continue
        contents = expected[parts[1]] if required else None
        if contents is None:
            with open_member(member) as stream:
                length = sum(len(chunk) for chunk in iter(lambda: stream.read(65536), b""))
            if length != size:
                raise ValueError(f"Entry {name!r} has an invalid size")
            continue
        normalize = layout.archive_format == "zip" and parts[1] in RELEASE_TEXT
        limit = len(contents) + (contents.count(b"\n") if normalize else 0)
        if size > limit:
            raise ValueError(f"{name!r} differs from the checkout")
        with open_member(member) as stream:
            actual = stream.read(limit + 1)
        if normalize:
            actual = actual.replace(b"\r\n", b"\n")
        if actual != contents:
            raise ValueError(f"{name!r} differs from the checkout")
    missing = {f"{layout.root}/{name}" for name in expected} - seen
    if missing:
        raise ValueError(f"Missing archive entries {sorted(missing)}")


def validate_archive(path: Path, target: str, layout: ReleaseLayout) -> None:
    expected = {name: (ROOT / name).read_bytes().replace(b"\r\n", b"\n") for name in RELEASE_TEXT}
    expected[SETTLEMENT_FIXTURE.name] = SETTLEMENT_FIXTURE.read_bytes()
    expected[layout.executable] = None
    if target == WASI_TARGET:
        expected.update(dict.fromkeys((WASI_MODULE, *WASI_LAUNCHERS)))
    else:
        expected[NATIVE_FIXTURE.name] = NATIVE_FIXTURE.read_bytes()

    try:
        if layout.archive_format == "zip":
            with zipfile.ZipFile(path) as archive:
                members = (
                    (item.orig_filename, item.is_dir(),
                     not item.is_dir() and stat.S_IFMT(item.external_attr >> 16) in (0, stat.S_IFREG),
                     item.file_size, item)
                    for item in archive.infolist()
                )
                validate_members(layout, expected, members, archive.open)
        else:
            with gzip.open(path, "rb") as compressed:
                with tarfile.open(fileobj=compressed, mode="r:") as archive:
                    members = (
                        (item.name, item.isdir(), item.isfile(), item.size, item)
                        for item in archive
                    )
                    validate_members(layout, expected, members, archive.extractfile)
                while compressed.read(65536):
                    pass
    except (ValueError, OSError, EOFError, RuntimeError, tarfile.TarError,
            zipfile.BadZipFile, zlib.error) as error:
        raise ValueError(f"{path.name}: {error}") from error


def stage_release(version: str, artifacts: Path, output: Path) -> None:
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?", version):
        raise ValueError("Use a release version such as 0.1.6 without the v prefix")
    if output.exists() or output.is_symlink():
        raise ValueError(f"Output already exists at {output}")
    archives = find_archives(version, artifacts)
    with TemporaryDirectory(prefix=".untack-release-", dir=output.parent) as scratch:
        staged = Path(scratch) / output.name
        staged.mkdir()
        sums = {}
        for target, layout, source in archives:
            candidate = staged / layout.archive_name
            copyfile(source, candidate)
            validate_archive(candidate, target, layout)
            with candidate.open("rb") as stream:
                digest = sha256()
                for chunk in iter(lambda: stream.read(65536), b""):
                    digest.update(chunk)
            sums[candidate.name] = digest.hexdigest()
        manifest = "".join(f"{sums[name]}  {name}\n" for name in sorted(sums))
        (staged / "SHA256SUMS").write_bytes(manifest.encode("ascii"))
        if output.exists() or output.is_symlink():
            raise ValueError(f"Output already exists at {output}")
        staged.rename(output)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True, help="Release version without the v prefix")
    parser.add_argument("--artifacts", required=True, type=Path, help="Directory from gh run download")
    parser.add_argument("--output", required=True, type=Path, help="New directory for release assets")
    args = parser.parse_args()
    try:
        stage_release(args.version, args.artifacts, args.output)
    except (ValueError, OSError) as error:
        parser.exit(1, f"Error: {error}\n")
    print(args.output)


if __name__ == "__main__":
    main()
