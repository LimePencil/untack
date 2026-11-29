# HanCell-authored fixtures

## Picture anchor visibility

HanCell 2020 saved the same seven-picture worksheet as native Cell8, OOXML,
and BIFF8. B7 is in a hidden row and I6 is in a hidden column. The two
move-and-size pictures at those anchors remain fully inside the hidden cells.
The pictures at B12:B14 and L6:N6 extend into visible cells. Three more
pictures have visible anchors. All seven reference the same HanCell-saved PNG.

Run the picture checks with
`cargo test -p untack-cli --locked --test image_workflow hancell_saved_pictures`.
