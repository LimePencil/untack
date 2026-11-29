# Drawing text and a stored picture

HanCell created `drawings-native.cell` and `drawings-biff8.xls` with three
text-bearing rectangles and a picture. A fresh HanCell process reopened both
workbooks and returned the same text, including the multiline Korean and
emoji example. The binary versions store their drawing text in Cell8 direct
TXO strings and BIFF8 TXO continuations, respectively. The image is embedded
in both saves. The OOXML save from the same run stores the shapes and picture
with empty drawing paragraphs, which HanCell confirmed on a fresh reopen.

`drawings-long-biff8.xls` extends this example with a 9,220-code-unit
drawing split across three BIFF8 text continuation records and a separate
note at B2. A fresh HanCell process reopened the full text. The fixture
also verifies that the shape at D14:E16 remains hidden in visible-only
queries and that the cell note stays attached to B2.
