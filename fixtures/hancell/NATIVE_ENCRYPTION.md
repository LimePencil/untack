# HanCell-saved fixtures

## Native password format

HanCell 2020 saved the project-authored `protected-native.cell` as a
password-protected Cell8 workbook. It has a root `HCellCrypto` marker and an
encrypted Workbook stream. The password remains local. The test checks
that Untack identifies this unsupported encryption with or without a
password argument.
