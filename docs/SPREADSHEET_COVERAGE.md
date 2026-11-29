# XLS and XLSX compatibility

This report is a historical compatibility batch.
Acceptance means the parser returns an evidence model, including an explicit
`partial` status where features remain unsupported. It does not mean Excel
rendering, formula evaluation, chart rendering, or every workbook feature is
implemented. Corrupt bytes are not replaced with invented cells.

## Reader changes

- Native BIFF2/3/4 streams and BIFF5/7 compound workbooks now preserve sparse
  stored cells, saved formula results, styles, sheet identity, and original
  record evidence. Older formula tokens remain opaque where their expression
  grammar has not been implemented. Their format is `biff_spreadsheet`.
- CFB compatibility repairs recover declared workbook bytes from observed writer
  defects. Required bytes, allocation ownership, bounds, and cycles are still
  checked. Every recovery produces a diagnostic.
- BIFF8 now handles extended BOOLERR values, LABEL suffixes, observed FORMAT
  count discrepancies, stale unused SST metadata, and bounded stream trailers.
  Chart caches are retained as opaque source evidence rather than worksheet
  cells. BLANK/value overlaps retain both original records; conflicting styles
  remain unresolved, and conflicting stored values still fail.
- XLSX supports omitted row/cell coordinates, empty string representations,
  whitespace around shared-string indexes, UTF-16 XML, and a narrow pre-release
  SpreadsheetML projection. Invalid boolean values and style indexes retain
  their lexical evidence and diagnostics. The optional
  `CellStyle.style_index_attribute` stores the source spelling of invalid style
  indexes and negative zero spellings such as `-0`.
- ZIP compatibility handles unambiguous backslash member names, case differences
  in relationship-part lookup, and an ASCII-name UTF-8 flag discrepancy.
  Duplicate aliases, traversal, overlap, damaged CRCs, and truncated members
  remain errors. An unaddressable malformed external relationship in an
  unsupported pivot cache is disclosed without inventing its target.

## Password-protected files

Password-to-open support covers BIFF XOR (including BIFF5), RC4, RC4 CryptoAPI,
OOXML Standard AES, and OOXML Agile AES. A password must be supplied explicitly;
there is no guessed or automatic fallback password. Decryption is in memory.

```sh
untack sheets book.xls --password-file /path/to/password.txt
untack extract book.xlsx --password-file /path/to/password.txt
```

The password file is bounded to 4096 UTF-8 bytes; one final LF or CRLF is removed.
The library counterparts are `untack_core::password::extract_path` and
`extract_bytes`. Source hashes and citations still identify the original
encrypted input. A diagnostic explains that part contents and binary record
offsets describe the decrypted workbook. Passwords are not included in the model.

`max_encryption_iterations` defaults to 1,000,000. Declared output sizes and
iteration counts are checked before decryption; output and elapsed time are
bounded. The crypto dependency's key-derivation loop cannot be interrupted
mid-loop, so its iteration bound limits that atomic work and elapsed time is
checked around it. The pinned dependency is `msoffice-crypto` 0.1.0-rc.7.

## Original-file evidence

The XLS corpus contains 417 original Apache POI files. The XLSX corpus contains
426 original Apache POI and calamine files, pinned by upstream commit, URL, and
SHA-256. Original binaries and credentials stay in ignored local research data.
The machine-readable result manifest records the final executable and reports.

### Evaluated ordinary-file acceptance

The reporting policy includes verified password-protected workbooks, excludes
known malformed/truncated inputs and source-verified hostile test fixtures, and
reports unavailable passwords separately. With the two documented explicit XML
budget overrides, the evaluated corpus is:

| Format | Accepted / evaluated | Excluded malformed or truncated | Excluded expansion fixtures | Unknown password, unverified |
| --- | ---: | ---: | ---: | ---: |
| XLS | 402 / 402 | 14 | 0 | 1 |
| XLSX | 396 / 396 | 25 | 4 | 1 |

This is **100% acceptance of the evaluated ordinary-file corpus**, including
partial evidence models. It is not full workbook feature coverage or a guarantee
for untested files. The unknown-password cases have not been counted as passes.

The four DTD-bearing XLSX files are deliberate entity-expansion stress fixtures.
Apache POI's pinned tests expect their rejection; original-byte inspection and
our parser confirm that behavior for all four. They remain rejected and count as
passing rejection tests. See [the DTD fixture audit](DTD_FIXTURE_AUDIT.json).

The original raw totals, before applying these exclusions or supplying passwords
and explicit resource overrides, remain below for comparison.

| Corpus | Before this batch | After, without passwords and with default limits |
| --- | ---: | ---: |
| XLS originals | 352 / 417 | 397 / 417 |
| XLSX originals | 373 / 426 | 392 / 426 |

Five additional XLS and two additional XLSX corpus originals were independently
verified with explicit published fixture passwords. A separately acquired Agile
AES XLSX original brings encryption verification to eight originals across all
five encryption families. Two large XLSX originals
require an explicit higher XML budget. Unknown passwords, malformed test inputs,
the four deliberate expansion fixtures, and a truncated XLSB file misnamed `.xls`
remain explicit errors.
These results are corpus coverage, not a claim that every possible XLS/XLSX file
or feature is supported.

Independent checks include original CFB stream byte identity with olefile,
385,520 cell comparisons for recovered CFB files, 2,387 older-BIFF cells and
287 XF/177 FORMAT comparisons with xlrd, and 19,401 values plus 21,524 raw cell
sources for record compatibility cases. XLSX comparisons use calamine,
openpyxl, and direct original XML; intentional whitespace and escape-decoding
differences are separately explained. Encrypted original outputs are checked
against msoffcrypto-tool, including a record adapter for its unsupported BIFF5
wrapper, and every source citation is checked against the encrypted input hash.

Reproducible local evidence and scripts are under
`data/all-spreadsheets-20261019/`.

Validation passed 453 tests on an isolated checkout of the exact staged source,
459 tests in the working tree, and all four separately invoked corpus-dependent
tests. The 288 native legacy originals, 21 modern fixtures, 16 scripted workflows,
and 13 stress scenarios also passed. Across the 352 previously accepted public
XLS files, all 1,112,813 ordinary cells and 61,231 formulas/caches are unchanged;
the only removals are 18 independently verified chart-cache entries.
