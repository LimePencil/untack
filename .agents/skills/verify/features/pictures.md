# List and save worksheet pictures

Find embedded pictures by sheet and saved anchor. Save selected picture bytes and verify them against the workbook's picture inventory.

## Sub-features

- `list` shows picture IDs and anchor ranges and can filter out hidden anchors.
- `save` writes a selected embedded picture and reports its path and hash.
- `marker` locates the same picture ID in a Markdown export.

## How to get to it (user POV)

- Run `images FILE` to list pictures. Add `--exclude-hidden` to limit the listing to visible pictures.
- Run `images FILE --image ID --output-dir DIR` to save one embedded picture.
- Run `export FILE` and use the ID in an image marker to select the picture in `images`.

## Driving it with the command logger

Preconditions. Doctor passes and `fixtures/hancell/pictures-native.cell` is present. [Native picture fixture assertions](../../../../crates/untack-cli/tests/image_workflow.rs#L531)

```bash
book=fixtures/hancell/pictures-native.cell
drive pictures-all 2 images "$book"
drive pictures-visible 2 images "$book" --exclude-hidden
drive pictures-save 2 images "$book" --exclude-hidden --image image7 \
    --output-dir "$verify_dir/outputs/pictures"
drive pictures-export 2 export "$book"
```

- The full inventory has seven pictures. The visible listing omits `image1` at `B7` and `image2` at `I6` and retains `image7` at `B22`.
- The save receipt reports `image7` with a `saved_path` ending in `image7.png`. Check the single saved PNG against the listed `size_bytes` and SHA-256. The Markdown names `image7` and `B22` in the same marker.

## Gotchas

- The native fixture reports partial extraction. Expect exit `2` and check the receipt and the file to confirm the selected image was saved.
- `--exclude-hidden` can filter pictures by anchor visibility even if the worksheet is visible.
- Linked images appear as metadata. Use a picture with stored bytes when testing the save path.
