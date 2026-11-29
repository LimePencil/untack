# SpiroChart original charts and worksheets — 2026-10-27

Eight distinct **BIFF4 originals** from SpiroChart 1.6a add four charts and their
four matching worksheets to the corpus. Independent source checks and the
maintained inventory agree on **26,997 physical records**, four chart scopes,
16 DATALINKs, **zero REFST records and zero multi-area DATALINKs**. All eight named
links have explicit companion definitions. The combined inventory now contains
**1,093 inputs: 1,091 scanned and two locked**.

This evidence adds no production behavior changes.
Issue #24 remains open:
these originals do not exercise its remaining REFST requirement.

## Source and acquisition

Paul Koch's [October 1994 author announcement](https://info-mac.org/viewtopic.php?t=14269)
identifies SpiroChart 1.6a as worksheets and charts created in Excel 4.0. It names
the historical archive `/info-mac/grf/util/spiro-chart-16a-excel.hqx`.
The preserved [Info-Mac V disc 2](https://archive.org/details/InfoMac5Disk2.img)
metadata describes a January 1995 edition containing a November 1994 archive
snapshot. Its HFS catalog contains the exact SpiroChart 1.6a folder, four
LoopChart files, four LoopSheet files and the October 1994 ReadMe.

The archive member is `Info Mac 5 - Disk 2.img.Bin`, 329,645,824 bytes. Only
**21 HTTP ranges totaling 1,804,181 bytes** were downloaded. Every response has
HTTP 206, the exact requested Content-Range and full object size, the same quoted
ETag, and a locally verified length and SHA-256. The range chain is retained
with the source metadata and final archive storage URLs.

Static extraction reads the MacBinary resource fork, NDIF chunk map and HFS
catalog, then reconstructs the selected data forks. All eight Excel originals
have zero resource-fork length. A separate reviewer independently reconstructed
those forks from the cached ranges, checked their complete catalog paths and
identifiers, and reproduced every original hash. The eight hashes are unique
and do not overlap the preceding 1,085 inputs.

The advertised **whole-image MD5/SHA-1 and NDIF whole-volume checksum remain
unverified** because the complete image was not downloaded. The ETag is not a
cryptographic digest. The evidence establishes the recorded partial-range chain
and local byte integrity, without a whole-archive authenticity claim. The
independent bounds review covers the observed chunk table and catalog; it does
not certify the research decoder for arbitrary malformed images.

Finder types are XLC3 for charts and XLS4 for worksheets, all with creator XCEL.
Their actual `0x0409` BOF records establish BIFF4; the XLC3 label is not treated
as proof of BIFF3. No workbook macros, proprietary applications, SDKs, installers
or emulated runtimes were executed. Originals remain private.

## Source, model and saved-value checks

The independent physical walk and maintained bounded scanner account for all
26,997 records and eight substreams. The immutable reader produces readable,
explicitly **partial** models for all eight sources, retaining **17,440 cells**
and **6,076 complete chart records**, including chart BOF and EOF. The model
check compares the complete ordered chart record sequences, source hashes,
stream and scope identities, record IDs, offsets and raw bytes.

All 16 DATALINK payloads match the model's saved roles, reference/source types,
external indices, number-format indices, area counts, names and rectangles.
Eight are direct/literal links; eight are external named links with one area.
Single-file extraction leaves those eight names unresolved. The offline
companion checks below do not add automatic cross-file reader resolution.

The reader binary SHA-256 is
`2eae5ace1c42281da893b45333900d77e8c0bd5f09dee7272abcfaa0b84b0729`.
The initial 8 MiB output-budget harness reached the output limit on LoopSheet B
and is preserved as a **historical failed attempt**, not successful whole-model
validation. The separate `check_models_final.py` sets both configured and CLI
output limits to 256 MiB and passes all eight sources. Its reports and outputs
are kept separately from the initial attempt.

An additional comparison with **xlrd 2.0.2** checks all **17,440 saved cell
values** in the four worksheet models: 138 stored values and **17,302 formula
caches**. Each model cell's address, saved type and value agree; every nonblank
xlrd cell is accounted for. Formulas were not evaluated. Cache freshness,
formula-expression correctness, chart rendering and complete-format semantics
are outside this check.

## Explicit companion evidence

For each chart's two named links, the saved external index selects an exact
LoopSheet filename. The acquired worksheet has exactly one matching complete
hidden NAME, and its absolute area token agrees with the chart's saved
rectangle. This independently establishes **eight exact companion matches**:
two each for LoopSheet A, B, C and Cxy. No suffix stripping, path aliasing, case
normalization or inferred filename substitution is used.

Across the accumulated evidence, **293 named links lack same-file definitions**:
**123 have explicitly verified companion definitions and 170 remain unresolved**.
The eight new matches do not reclassify earlier unresolved links and do not
change single-file extraction behavior. Companion matching alone does not
supply a multi-area or REFST witness.

## Combined inventory, exclusions and validation

The hash-checked combined inventory contains **1,093 distinct inputs**, with
**1,091 scanned and two locked**, no errors or truncated samples, and unchanged
prior/new per-file scanner results. The scanned dialects are 469 Cell8, 154
BIFF8, 243 BIFF4, 194 BIFF3 and 31 BIFF2. They contain **602,774 records and
2,560 BOF substreams**. Locked inputs provide no absence evidence.

ReadMe, PICT examples, movie data and an unrelated HyperCard sample are excluded
from the spreadsheet manifest. The failed first-disc raw-HFS attempt and its
incomplete exploratory request log are preserved but support no conclusions
about the eight originals; their complete acquisition chain is on disc 2.
The separately identified EXGRAPH.XLC remains a report-only lead without
acquired original bytes. No broad archive-absence claim follows.

The author checks, independent range/source/companion review, final model
comparison, xlrd saved-value comparison and combined inventory checks passed.
The public project gate (`python3 scripts/check_project.py`) passed: **929 Rust
tests and 47 Python tests**, with 17 private tests left ignored. This report introduces
no production implementation change. Historical manifests and failed-attempt
artifacts remain intact.

## Reproducibility pins

[SPIRO_CHART_ORIGINALS_20261027.json](SPIRO_CHART_ORIGINALS_20261027.json) records
all eight original hashes, source/archive identities, exact companion evidence,
validation counts and pinned private artifacts. Private material resides under
`data/issue-closure-20261027/older-refst-new-sources-followup/`.

The new manifest SHA-256 is
`ab8b86eb68377c0b3a4b7fc51ede5cf991676b79f5feec55691ca9baedd793ae`.
The independent acquisition/source review has SHA-256
`520bf150c0d6b7841a913ec35346b58055e6348220c75e7276327db79241852d`.
The combined manifest SHA-256 is
`5afb7e191d7a168e014638a902ef9ad90138cceec7e00f560984f845e03f2136`;
its inventory SHA-256 is
`8441b18ce14621d79765c818a91f4fd5102671e4ab24805ebfb8d0449350fc48`.
