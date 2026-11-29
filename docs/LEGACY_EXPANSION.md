# Legacy corpus expansion — 2026-10-19

Collected and evaluated **284 additional, byte-distinct original workbooks**: 283 HanCell Cell8 files and one BIFF8/NXL file. None duplicates the four earlier legacy originals. The expanded retained legacy corpus therefore contains 288 workbooks. Original bytes and archives remain in ignored `data/`; only provenance, hashes and evaluation results are public.

The new corpus exposed one production gap: a local named-function call stored as `PtgName` followed by `PtgFuncVar` function `0x00ff`. The parser now reconstructs its expression while retaining the original name, tokens and saved result. It also prompted a downloader fix for anonymous session cookies across publisher redirects. [Machine-readable results](LEGACY_EXPANSION_RESULTS.json) bind the measurements to the inputs, executable, source files and retained artifacts.

## Collection and scope

| Source | New workbooks | Format |
| --- | ---: | --- |
| [Wellbook DIAT HanCell 2010 practice archive](http://www.wellbook.net/board022/34477) | 142 | Cell8 `0x1001` |
| [Wellbook children's HanCell 2010 archive](http://www.wellbook.net/board021/30476) | 141 | Cell8 `0x1001` |
| [Korea Post July 2014 Gwangyang auction notice](https://www.koreapost.go.kr/user/bbs/611/98/1772/bbsDataView/30023294.do) | 1 | BIFF8 `0x0600`, `.nxl` |

The DIAT ZIP also contains one 668-byte sharing sidecar whose name ends in `.cell`. Its UTF-16LE signature is `HCellShareFileInfo`; it is correctly rejected as an unknown non-workbook format and is excluded from the workbook denominator. The two archives contain 284 unique `.cell` members in total, including this sidecar.

[The acquisition manifest](../fixtures/legacy_expansion.json) retains exact archive-member spellings, Korean filenames, sizes, SHA-256 hashes, download URLs and source pages. The PDF used below is a separately pinned supporting input. Publisher downloads required an anonymous cookie to survive their redirect; the acquisition helper now handles this with a per-download cookie jar and a local HTTP regression test. Initial HTML error responses remain recorded in the private acquisition log. Publisher archives were available over HTTP, so hashes pin the retrieved bytes without authenticating their publisher origin. Redistribution permission has not been established.

These are two educational families and one related auction family, not a random compatibility sample. Sixteen new workbooks contain no saved nonblank values; 158 contain no formulas. Larger counts do not establish native rendering, unsupported record semantics or coverage of other binary generations.

## Evaluated results

| Check | Result |
| --- | --- |
| Canonical extraction | 284/284 workbook commands returned explicit partial extraction, exit `2` |
| Independent record comparison | 31,664/31,664 saved typed values, including formula caches; exact coordinate sets |
| Cell records and style indices | 38,664/38,664, including blank records; original stream bytes verified |
| Sheet names/order/visibility and merges | 863 sheets and 637 merges matched |
| Original formula caches and tokens | 2,904/2,904 byte checks passed |
| Cell8 expression reconstruction | 2,847/2,848 before; **2,848/2,848 after** |
| New NXL expression reconstruction | 50/56; six unresolved expressions remain explicit |
| Third-party NXL comparison | xlrd 2.0.2 matched all 103 nonblank typed values, sheet visibility and merges |
| Publisher PDF comparison | 86/86 selected typed values matched |
| Markdown export | 284/284 succeeded with exit `2`; all byte-identical before/after the fix |
| Non-workbook sidecar | Correctly rejected, exit `1` |

The separate Python record decoder reads the original `Workbook` stream through olefile; it does not use production JSON to generate expected values. It rejects unsupported continuation and alternate cell layouts rather than silently treating them as verified. Its initial version could not frame five Cell8 files with extended record lengths. Extending that checker resolved all five; these were checker limitations, not production parser failures. Dedicated tests cover extended lengths, dialect distinction and truncated headers/payloads. The decoder is a separate implementation, not an independently staffed evaluation or native HanCell oracle.

The PDF checks use physical page 3 (printed page 137) of the DIAT companion PDF and the completed practice workbook's `논문발표현황` sheet. [The fixed expectations](../fixtures/legacy_expansion_pdf_oracle.json) were manually transcribed from the rendered PDF, with thousands separators and rank suffixes removed for typed-value comparison. The rounded average and drawing title are excluded. One low-resolution Korean-label transcription was corrected after viewing the PDF at higher resolution; the full 86-cell set was retained. This is a selected published-content check, not a visual equivalence claim.

## Formula correction

In workbook `f9e10da3…`, sheet `수입동향`, cell `E15`, the original tokens reference defined name `_xlfn.AVERAGEIF`, followed by two ranges and a Korean condition. The derived result is now:

```text
_xlfn.AVERAGEIF(A3:A12,"냉동어류",E3:E12)
```

The decoder preserves `_xlfn.` and requires a directly resolved local name. It rejects missing/unresolved names, computed callable expressions, invalid argument counts, truncated tokens and the distinct Cetab command-table encoding. Function-name allocations remain included in expression limits. Two new Rust tests cover the genuine token sequence, operand classes, omitted arguments, zero actual arguments and malformed calls. Local named calls follow the [Ftab](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/00b5dd7d-51ca-4938-b7b7-483fe0e5933b), [PtgName](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/5f05c166-dfe3-4bbf-85aa-31c09c0258c0) and [PtgFuncVar](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/5d105171-6b73-4f40-a7cd-6bf2aae15e83) structures.

Only this workbook's canonical output changed: the derived expression appeared, its decode error disappeared, and expression coverage was updated. All saved values, tokens and Markdown bytes stayed unchanged. A standalone HTML view preserves the saved value `443`, formula evidence and source citation. No formula is calculated or executed; unknown cache freshness remains unchanged.

## Regression checks and reproduction

The release executable is `target/release/hancell`, SHA-256 `b8ff85a6d10c1586344b009382f21caddc10bb9a6c10d8436adbac9bad0073f7`. The prior frozen `f4ff209e…` executable remains available for comparisons and the twelve-agent evaluation remains tied to that prior executable.

Validation passed 319 Rust tests, 16 Python unit tests, 19 grader checks, authored-fixture regeneration, 21 modern release fixtures with 526 independent XML facts, 16 scripted workflows and 13 stress scenarios. The previous four legacy originals also passed their source/cache, export, HTML and 2,004 published-content checks. Two selected new HTML views completed their requested ranges. The first modern-release validator invocation lacked this host's linker environment and failed to build its probe; the corrected invocation passed. The existing installed executable was preserved.

```bash
# Original identities; no network. Individual --fetch IDs are also supported.
python3 scripts/acquire_fixtures.py --manifest fixtures/legacy_expansion.json --check
python3 scripts/acquire_fixtures.py --manifest fixtures/legacy_expansion.json --fetch koreapost-201407

# Requires olefile/xlrd from scripts/requirements-research.txt.
python3 scripts/evaluate_legacy_corpus.py --binary target/release/untack \
  --output data/legacy-expansion-recheck
python3 scripts/verify_legacy_expansion_pdf.py \
  --extraction-dir data/legacy-expansion-recheck \
  --output data/legacy-expansion-recheck/pdf-comparison.json

python3 scripts/check_project.py
```

Use the research virtual environment's Python for the corpus evaluation. The PDF verification itself uses the standard library and the pinned PDF's hash; reproducing manual visual review additionally used pypdfium2 4.30.0 and Pillow 11.3.0. The complete command outputs, failed attempts, downloads, baseline/final extractions and per-file results remain under `data/legacy-expansion-20261019/`.

Cell8 continuation, other unsupported records/versions, external names, shared/array semantics, native layout and recalculation remain outside the verified scope. All genuine workbooks continue to report partial extraction for unsupported features.
