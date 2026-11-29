# Contributing to Untack

## Report a bug

Open a GitHub issue with enough detail to reproduce the bug. Include the following.

- The Untack version. Run the same executable with `--version`.
- The exact command you ran, with passwords and other secrets removed.
- The output you expected and the output you got, with any private data removed.
- A small synthetic workbook that reproduces the bug, if it depends on the input.
  If GitHub rejects the file extension, attach the workbook in a `.zip` archive.

Keep private original workbooks off GitHub. See the [fixture guide](docs/FIXTURES.md) for examples of public synthetic workbooks.

## Submit a pull request

Keep the pull request focused on one change. Add regression tests for changes to parser, query, or CLI behavior.

From the repository root, run `python3 scripts/check_project.py`. See the [development guide](docs/DEVELOPMENT.md) for setup and check details.

Use these headings in the pull request description.

### As-is

Describe the current behavior and the problem it causes.

### To-be

Describe what changes and how the new behavior addresses the problem.

### Validation

List the checks you ran and their results. Mention any checks you could not run.
