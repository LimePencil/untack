# Untack verification map

Use the [verification skill](../SKILL.md) to build the CLI, load `drive`, and run Doctor. Each recipe starts from that baseline and records evidence under the same `verify_dir`.

## Baseline preconditions

- Use the executable built for this run and the tracked fixtures named in the recipe.
- Save generated files under the run's `outputs/` directory. Use `scratch/` for disposable inputs or session caches.
- Match the stated exit code and inspect the observable result. Retain the request, command transcript, and generated files that prove it.

## Features

- [Discover sheets and cite workbook evidence](workbook-evidence.md) covers `sheets`, `find`, `read`, `formula-caches`, `inspect`, and `extract`.
- [Export Markdown and range views](documents.md) covers `export`, `tables`, `read-table`, and `view`.
- [Build a cited retrieval index](chunks.md) covers `chunks` streams, file saves, and continuation.
- [Reuse a workbook snapshot](session.md) covers JSON Lines requests to `session`.
- [List and save worksheet pictures](pictures.md) covers `images` and picture markers in Markdown.
- [Read saved chart data](charts.md) covers `charts`, `inspect --charts`, and `extract --charts`.
