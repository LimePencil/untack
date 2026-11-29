# OOXML shared-formula expressions — 2026-10-21

OOXML shared followers now expose separately derived expressions with citations
to their master and their own cell. Across 66 distinct originals, 23,911 followers
gain expressions. The 67 tested paths include one duplicate source and therefore
contain 23,920 additions. Original formula text, attributes, caches and source
identities remain intact. All 576 clean Markdown exports are byte-identical.
Tracks issue 78;
the [manifest](SHARED_FORMULAS_20261021.json) pins implementations and evidence.

## Behavior and source rules

The reader selects a unique master by its sheet-local shared index and requires
both master and follower to lie in the declared range. Relative A1 row and column
components shift by the physical cell offset; absolute components remain fixed.
For example, master `A1+$B$2` at C3 becomes `B2+$B$2` at D4. A master can follow
its follower in XML order, and a follower can be above or left of the master.

Microsoft's [CellFormula definition](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.cellformula?view=openxml-3.0.1)
establishes the shared-index relation, relative-location rule, master override of
nonempty follower text, and the distinction between explicitly shared cells and
ordinary formulas inside the range. Stored follower text is preserved even when
the master's expression supplies the derivation.

Translation recognizes cell ranges, ordinary whole-column/row ranges, mixed
absolute references, quoted and 3-D sheet qualifiers, numbered external-workbook
qualifiers, string literals, names, constants and ordinary formula punctuation.
It distinguishes the function call `LOG10(...)` from an A1-looking reference.
Only reference operands change; original whitespace, literals and qualifiers
remain in the derived spelling. External workbooks are not opened.

Each master is compiled once per group and discarded before the next group.
The reader indexes stored followers without enumerating range rectangles. Sparse
index scans check elapsed time every 1,024 cells and at their boundaries;
translation also checks work and string limits. Retained derivation text and
provenance count against extraction budgets.

`find --formulas` can match the new expressions. Evidence tables label them as
derived and retain the complete original formula record with provenance. Clean
Markdown continues to display saved results. Query binding advances to
`shared_formulas_v1`; older inspect/read/find continuations require restart.
Metadata binding remains `features_v17`.

## Verification

- Public checks pass: 811 Rust tests, 24 Python tests, formatting, fixtures and
  documentation links. Seventeen private/opt-in Rust tests remain ignored.
- The 1,429-path comparison has 1,314 identical models, 67 verified changes,
  zero failures, two locked inputs and 46 rejected inputs. Every changed response
  matches its complete independently constructed expected model, including all
  unchanged fields, source hashes and exit status.
- The verifier reads the original worksheet XML and uses OpenPyXL 3.1.5's
  independent tokenizer and A1 translator. Its adapter preserves original
  whitespace gaps and unchanged defined-name qualifiers, avoiding upstream
  whitespace normalization/reordering and qualifier loss. The installed source
  hash and adapter script are pinned. See the primary
  [OpenPyXL formula documentation](https://openpyxl.readthedocs.io/en/stable/formula.html).
- All 134 deliberate expression/source-identity corruptions across changed
  paths are rejected by that same whole-model verifier. A separate encrypted
  original check verifies 16 masters and 196 followers, original encrypted-file
  citations, and ten additional corruption controls. Its complete responses
  exactly match the corresponding corpus-comparison artifacts.
- An authored workbook supplies another 320 masters and 640 followers with
  mixed axes, ranges, sheet qualifiers, names, strings, functions and offsets in
  both directions. Its whole-model comparison uses independent expected
  translations. Public cases additionally cover ambiguous/malformed groups,
  unsupported syntax, out-of-grid references, resource limits, search and
  Markdown/HTML evidence rendering. Authored cases are not original coverage.
- All 576 original Markdown exports remain byte-identical: 8,374,418 bytes and
  zero token delta. No new HTML tags or formula-evidence text enter these exports.

## Performance and cleanup

Alternating process-level medians include startup, complete output to
`/dev/null`, and GNU time peak RSS, after warmups and without other validation
jobs running. These are observations from this machine, not universal guarantees.

| Workload | Pairs | Before ms | After ms | Before KiB RSS | After KiB RSS |
| --- | --- | --- | --- | --- | --- |
| Full extraction, 13,113 shared followers | 30 | 120.373 | 152.245 | 37990 | 53174 |
| Largest Markdown export | 12 | 1236.962 | 1248.205 | 138844 | 138546 |

The full-extraction case now serializes 15,101,554 bytes instead of 8,283,472:
the extra expressions and citations have a measurable cost. It exceeds the
default 8 MiB full-response budget, so the measurement explicitly allows a
larger response. Bounded queries and clean Markdown retain their own limits.
No extraction speedup is claimed.

Removed 1,415 development-build files
(1.3GiB) and 1 batch-owned
Python cache file (10,606 bytes). Release/baseline
executables, original inputs and validation evidence are retained.

## Remaining limits

Structured references, ambiguous chained whole-axis ranges, unrecognized lexical
syntax and translations beyond worksheet boundaries remain unresolved, with no
partial expression published. Missing/duplicate masters and invalid group bounds
retain their diagnostics. This is reference reconstruction, not formula-grammar
validation, calculation or proof that saved caches are current. Native table
formula origins and the other legacy gaps remain separate work.
