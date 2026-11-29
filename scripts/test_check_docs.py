import tempfile
from pathlib import Path
import unittest

from check_docs import check_document, local_links


class DocumentationLinksTests(unittest.TestCase):
    def test_external_fragment_and_fenced_examples_are_not_local_files(self):
        text = '''[web](https://example.com/a) [section](#heading)
```md
[example](missing.md)
```
[local](<a file.md#section>)
'''
        self.assertEqual(list(local_links(text)), [(5, "a file.md")])

    def test_missing_public_link_fails_but_private_evidence_is_optional(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            document = root / "README.md"
            (root / "present.md").write_text("Present")
            document.write_text(
                "[good](present.md) [bad](absent.md) [private](data/report.json)"
            )
            self.assertEqual(check_document(document, root),
                             ["README.md:1: missing link target absent.md"])

    def test_reference_link_checks_its_local_destination(self):
        text = '[Guide][setup]\n\n[setup]: docs/missing.md "Setup guide"\n'
        self.assertEqual(list(local_links(text)), [(3, "docs/missing.md")])

    def test_balanced_parentheses_are_part_of_the_destination(self):
        text = "[local](docs/example(old).md#section) [angle](<docs/other (draft).md>)"
        self.assertEqual(list(local_links(text)), [
            (1, "docs/example(old).md"),
            (1, "docs/other (draft).md"),
        ])

    def test_ignore_inline_code_examples_and_keep_links_with_code_labels(self):
        text = "`[example](ignored.md)` and [`command`](docs/present.md)"
        self.assertEqual(list(local_links(text)), [(1, "docs/present.md")])


if __name__ == "__main__":
    unittest.main()
