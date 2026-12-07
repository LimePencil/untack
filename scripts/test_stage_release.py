from hashlib import sha256
from io import BytesIO
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile


ROOT = Path(__file__).resolve().parents[1]
VERSION = "0.1.6"
RELEASE_TEXT = ("CHANGELOG.md", "LICENSE")
GNU = "x86_64-unknown-linux-gnu"
WINDOWS = "x86_64-pc-windows-msvc"
WASI = "wasm32-wasip1"
TARGETS = {
    "x86_64-unknown-linux-musl": (".tar.gz", "untack"),
    GNU: (".tar.gz", "untack"),
    WINDOWS: (".zip", "untack.exe"),
    WASI: (".tar.gz", "untack.wasm"),
    "aarch64-apple-darwin": (".tar.gz", "untack"),
}


class StageReleaseTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.downloads = self.root / "downloads"
        self.output = self.root / "assets"
        self.archives = {}
        for target in TARGETS:
            self.archives[target] = self.write_archive(target)

    def payloads(self, target):
        files = {name: (ROOT / name).read_bytes().replace(b"\r\n", b"\n") for name in RELEASE_TEXT}
        files["settlement.cell"] = (ROOT / "fixtures/synthetic/settlement.cell").read_bytes()
        files[TARGETS[target][1]] = b"placeholder executable"
        if target == WASI:
            for name in ("untack_markdown.wasm", "untack.mjs", "spreadsheet.mjs"):
                files[name] = b"placeholder module"
        else:
            files["linked-report-native.cell"] = (
                ROOT / "fixtures/hancell/linked-report-native.cell"
            ).read_bytes()
        return files

    def write_archive(self, target, files=None, root=None):
        if files is None:
            files = self.payloads(target)
        extension = TARGETS[target][0]
        stem = f"untack-v{VERSION}-{target}"
        root = root or stem
        directory = self.downloads / f"untack-{target}"
        directory.mkdir(parents=True, exist_ok=True)
        destination = directory / f"{stem}{extension}"
        if extension == ".zip":
            with zipfile.ZipFile(destination, "w") as archive:
                for name, content in files.items():
                    archive.writestr(f"{root}/{name}", content)
        else:
            with tarfile.open(destination, "w:gz") as archive:
                for name, content in files.items():
                    entry = tarfile.TarInfo(f"{root}/{name}")
                    entry.size = len(content)
                    archive.addfile(entry, BytesIO(content))
        return destination

    def stage(self, version=VERSION, checkout=ROOT):
        return subprocess.run(
            [sys.executable, str(checkout / "scripts/stage_release.py"), "--version", version,
             "--artifacts", str(self.downloads), "--output", str(self.output)],
            capture_output=True, text=True,
        )

    def assert_rejected(self, message, version=VERSION):
        result = self.stage(version)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn(message, result.stderr)
        self.assertEqual(set(self.root.iterdir()), {self.downloads})

    def test_stages_original_archive_bytes_and_sorted_checksums(self):
        result = self.stage()
        self.assertEqual(result.returncode, 0, result.stderr)
        names = {archive.name for archive in self.archives.values()}
        self.assertEqual({path.name for path in self.output.iterdir()}, names | {"SHA256SUMS"})
        checksums = []
        for archive in sorted(self.archives.values(), key=lambda path: path.name):
            source = archive.read_bytes()
            self.assertEqual((self.output / archive.name).read_bytes(), source)
            checksums.append(f"{sha256(source).hexdigest()}  {archive.name}\n")
        self.assertEqual((self.output / "SHA256SUMS").read_bytes(), "".join(checksums).encode())

    def test_rejects_a_missing_artifact_directory(self):
        self.archives[WASI].unlink()
        self.archives[WASI].parent.rmdir()
        self.assert_rejected("untack-wasm32-wasip1")

    def test_rejects_a_second_archive_in_an_artifact_directory(self):
        self.archives[GNU].with_name("duplicate.tar.gz").write_bytes(self.archives[GNU].read_bytes())
        self.assert_rejected("duplicate.tar.gz")

    def test_rejects_an_archive_named_for_another_version(self):
        self.assert_rejected("untack-v0.1.7", version="0.1.7")

    def test_rejects_a_version_with_path_components(self):
        self.assert_rejected("Use a release version", version="0.1.6/../0.1.7")

    def test_rejects_a_malformed_archive(self):
        self.archives[WINDOWS].write_bytes(b"invalid archive")
        self.assert_rejected(f"{self.archives[WINDOWS].name}: File is not a zip file")

    def corrupt_zip_member(self, payload):
        archive = self.archives[WINDOWS]
        data = bytearray(archive.read_bytes())
        offset = data.index(payload)
        data[offset] ^= 1
        archive.write_bytes(data)

    def test_rejects_a_corrupt_executable_member(self):
        self.corrupt_zip_member(b"placeholder executable")
        self.assert_rejected("Bad CRC-32")

    def test_rejects_a_corrupt_nested_zip_member(self):
        files = self.payloads(WINDOWS)
        files["licenses/dependency/LICENSE"] = b"nested dependency license"
        self.write_archive(WINDOWS, files)
        self.corrupt_zip_member(b"nested dependency license")
        self.assert_rejected("Bad CRC-32")

    def test_rejects_a_truncated_gzip_trailer(self):
        archive = self.archives[GNU]
        archive.write_bytes(archive.read_bytes()[:-8])
        self.assert_rejected("end-of-stream marker")

    def test_rejects_a_root_named_for_another_version(self):
        self.write_archive(GNU, root=f"untack-v0.1.5-{GNU}")
        self.assert_rejected("Unexpected archive entry path")

    def test_rejects_a_changed_workbook(self):
        files = self.payloads(WINDOWS)
        content = files["linked-report-native.cell"]
        files["linked-report-native.cell"] = bytes([content[0] ^ 1]) + content[1:]
        self.write_archive(WINDOWS, files)
        self.assert_rejected("/linked-report-native.cell' differs from the checkout")

    def test_requires_wasi_modules_at_the_archive_root(self):
        files = self.payloads(WASI)
        files["nested/untack_markdown.wasm"] = files.pop("untack_markdown.wasm")
        self.write_archive(WASI, files)
        self.assert_rejected("Missing archive entries")

    def test_rejects_duplicate_required_archive_members(self):
        with tarfile.open(self.archives[GNU], "w:gz") as archive:
            files = self.payloads(GNU)
            for name, content in [*files.items(), ("untack", b"second executable")]:
                entry = tarfile.TarInfo(f"untack-v{VERSION}-{GNU}/{name}")
                entry.size = len(content)
                archive.addfile(entry, BytesIO(content))
        self.assert_rejected("Duplicate archive entry")

    def test_accepts_windows_crlf_in_release_text(self):
        files = self.payloads(WINDOWS)
        for name in RELEASE_TEXT:
            files[name] = files[name].replace(b"\n", b"\r\n")
        self.write_archive(WINDOWS, files)
        result = self.stage()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            (self.output / self.archives[WINDOWS].name).read_bytes(),
            self.archives[WINDOWS].read_bytes(),
        )

    def test_rejects_unix_crlf_in_release_text(self):
        files = self.payloads(GNU)
        files["LICENSE"] = files["LICENSE"].replace(b"\n", b"\r\n")
        self.write_archive(GNU, files)
        self.assert_rejected("/LICENSE' differs from the checkout")

    def test_accepts_crlf_release_text_in_the_checkout(self):
        checkout = self.root / "checkout"
        for name in (*RELEASE_TEXT, "scripts/stage_release.py", "scripts/package_release.py",
                     "fixtures/synthetic/settlement.cell", "fixtures/hancell/linked-report-native.cell"):
            content = (ROOT / name).read_bytes()
            if name in RELEASE_TEXT:
                content = content.replace(b"\r\n", b"\n").replace(b"\n", b"\r\n")
            path = checkout / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
        result = self.stage(checkout=checkout)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.output / "SHA256SUMS").is_file())

    def test_refuses_an_existing_output_directory(self):
        self.output.mkdir()
        sentinel = self.output / self.archives[WINDOWS].name
        sentinel.write_bytes(b"existing release asset")
        result = self.stage()
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("Output already exists", result.stderr)
        self.assertEqual(list(self.output.iterdir()), [sentinel])
        self.assertEqual(sentinel.read_bytes(), b"existing release asset")


if __name__ == "__main__":
    unittest.main()
