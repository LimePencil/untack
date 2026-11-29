//! Picture metadata and bytes from authored OOXML and BIFF8 workbooks.
use serde_json::json;
use std::io::{Cursor, Write};
use untack_core::{
    export,
    extract::extract_bytes,
    images::{ImageReader, sha256_hex, sniff},
    limits::Limits,
    model::{CoverageStatus, ExtractionStatus, ImageFormat, ImageSource, SheetImage, Workbook},
    query::{self, InspectRequest, QueryOptions},
};
use zip::{ZipWriter, write::SimpleFileOptions};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    bytes
}

fn picture(attributes: &str, blip: &str) -> String {
    format!(
        r#"<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="2" {attributes}/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip {blip}/></xdr:blipFill><xdr:spPr/></xdr:pic>"#
    )
}

fn drawing(anchors: &str) -> String {
    format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{REL}">{anchors}</xdr:wsDr>"#
    )
}

fn two_cell(pic: &str) -> String {
    format!(
        r#"<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:row>2</xdr:row></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:row>5</xdr:row></xdr:to>{pic}<xdr:clientData/></xdr:twoCellAnchor>"#
    )
}

/// One worksheet with a drawing part, its relationships and optional media.
fn workbook(drawing: &str, drawing_relationships: &str, media: Option<&[u8]>) -> Vec<u8> {
    workbook_with_media(
        drawing,
        drawing_relationships,
        media.map(|bytes| ("xl/media/image1.png", "image/png", bytes)),
    )
}

fn workbook_with_media(
    drawing: &str,
    drawing_relationships: &str,
    media: Option<(&str, &str, &[u8])>,
) -> Vec<u8> {
    let media_type = media.map_or_else(String::new, |(path, content_type, _)| {
        format!(r#"<Override PartName="/{path}" ContentType="{content_type}"/>"#)
    });
    let mut parts: Vec<(&str, Vec<u8>)> = vec![
        ("[Content_Types].xml", format!(r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/drawings/drawing1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/>{media_type}</Types>"#).into_bytes()),
        ("_rels/.rels", format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#).into_bytes()),
        ("xl/workbook.xml", format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Report" sheetId="1" r:id="rId1"/></sheets></workbook>"#).into_bytes()),
        ("xl/_rels/workbook.xml.rels", format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="rId1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#).into_bytes()),
        ("xl/worksheets/sheet1.xml", format!(r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Title</t></is></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#).into_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="rId1" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#).into_bytes()),
        ("xl/drawings/drawing1.xml", drawing.as_bytes().to_vec()),
        ("xl/drawings/_rels/drawing1.xml.rels", format!(r#"<Relationships xmlns="{PACKAGE_REL}">{drawing_relationships}</Relationships>"#).into_bytes()),
    ];
    if let Some((path, _, bytes)) = media {
        parts.push((path, bytes.to_vec()));
    }
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in parts {
        writer
            .start_file(
                name,
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        writer.write_all(&body).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn embedded(target: &str) -> String {
    format!(r#"<Relationship Id="rId1" Type="{REL}/image" Target="{target}"/>"#)
}

fn single(bytes: &[u8]) -> Vec<u8> {
    workbook(
        &drawing(&two_cell(&picture(
            r#"name="Logo" descr="Company logo""#,
            r#"r:embed="rId1""#,
        ))),
        &embedded("../media/image1.png"),
        Some(bytes),
    )
}

fn read(file: &[u8], image: &SheetImage) -> Result<Vec<u8>, untack_core::package::PackageError> {
    ImageReader::new(file, &Limits::default()).read(image)
}

fn image(book: &Workbook) -> &SheetImage {
    assert_eq!(book.sheets[0].images.len(), 1, "{:?}", book.sheets[0]);
    &book.sheets[0].images[0]
}

fn codes(book: &Workbook) -> Vec<&str> {
    book.sheets[0]
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect()
}

#[test]
fn ooxml_picture_records_metadata_and_the_reader_returns_the_bytes() {
    let limits = Limits::default();
    let file = single(&png(3, 2));
    let book = extract_bytes(file.clone(), &limits).unwrap();
    let picture = image(&book);
    assert_eq!(picture.id, "image1");
    assert_eq!(picture.name.as_deref(), Some("Logo"));
    assert_eq!(picture.description.as_deref(), Some("Company logo"));
    assert_eq!(picture.anchor, Some("B3:D6".parse().unwrap()));
    assert_eq!(picture.format, ImageFormat::Png);
    assert_eq!(picture.content_type.as_deref(), Some("image/png"));
    assert_eq!((picture.width_px, picture.height_px), (Some(3), Some(2)));
    assert_eq!(
        serde_json::to_value(&picture.source).unwrap(),
        json!({"kind": "part", "path": "xl/media/image1.png"})
    );
    assert_eq!(picture.sha256, Some(sha256_hex(&png(3, 2))));
    assert_eq!(read(&file, picture).unwrap(), png(3, 2));
    let coverage = book.coverage.iter().find(|c| c.feature == "images");
    assert_eq!(coverage.unwrap().sheet_ids, [book.sheets[0].id.clone()]);

    let markdown = export::markdown(&book, None, &limits).unwrap();
    assert!(
        markdown.contains("[Image image1 at B3:D6, PNG, 3x2 px: Logo: Company logo]"),
        "{markdown}"
    );
}

#[test]
fn sniff_reads_common_formats_and_sizes_and_survives_truncation() {
    let size = |bytes: &[u8]| {
        let sniffed = sniff(bytes);
        (sniffed.format, sniffed.width_px, sniffed.height_px)
    };
    assert_eq!(
        size(&png(640, 480)),
        (ImageFormat::Png, Some(640), Some(480))
    );
    let jpeg = [
        0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xc0, 0, 11, 8, 0, 20, 0, 30, 3, 0, 0, 0,
    ];
    assert_eq!(size(&jpeg), (ImageFormat::Jpeg, Some(30), Some(20)));
    assert_eq!(
        size(b"GIF89a\x10\x00\x08\x00"),
        (ImageFormat::Gif, Some(16), Some(8))
    );
    assert_eq!(size(b"<?xml version='1.0'?><svg/>").0, ImageFormat::Svg);
    assert_eq!(size(b"plain"), (ImageFormat::Unknown, None, None));
    assert_eq!(size(&[]), (ImageFormat::Unknown, None, None));
    for end in 0..png(1, 1).len() {
        let _ = sniff(&png(1, 1)[..end]);
    }
    for end in 0..jpeg.len() {
        let _ = sniff(&jpeg[..end]);
    }
}

#[test]
fn workbooks_without_pictures_serialize_without_an_images_field() {
    let book = extract_bytes(
        include_bytes!("../../../fixtures/synthetic/agent-report.cell").to_vec(),
        &Limits::default(),
    )
    .unwrap();
    assert!(!serde_json::to_string(&book).unwrap().contains("\"images\""));
    assert!(book.coverage.iter().all(|c| c.feature != "images"));
}

#[test]
fn linked_hidden_and_grouped_pictures_never_fetch_or_invent_bytes() {
    let linked = picture(r#"name="Remote""#, r#"r:link="rId2""#);
    let hidden = picture(r#"name="Secret" hidden="1""#, r#"r:embed="rId1""#);
    let grouped = picture(r#"name="Inner""#, r#"r:embed="rId1""#);
    let anchors = format!(
        r#"{}<xdr:oneCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:row>9</xdr:row></xdr:from>{hidden}</xdr:oneCellAnchor><xdr:twoCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:row>0</xdr:row></xdr:from><xdr:to><xdr:col>1</xdr:col><xdr:row>1</xdr:row></xdr:to><xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="9" name="Group" hidden="1"/></xdr:nvGrpSpPr>{grouped}</xdr:grpSp></xdr:twoCellAnchor>"#,
        two_cell(&linked)
    );
    let relationships = format!(
        r#"{}<Relationship Id="rId2" Type="{REL}/image" Target="https://example.invalid/remote.png" TargetMode="External"/>"#,
        embedded("../media/image1.png")
    );
    let file = workbook(&drawing(&anchors), &relationships, Some(&png(1, 1)));
    let limits = Limits::default();
    let book = extract_bytes(file.clone(), &limits).unwrap();
    let images = &book.sheets[0].images;
    assert_eq!(
        images.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["image1", "image2", "image3"]
    );
    assert_eq!(
        serde_json::to_value(&images[0].source).unwrap(),
        json!({"kind": "linked", "target": "https://example.invalid/remote.png"})
    );
    assert_eq!(
        (images[0].sha256.clone(), images[0].size_bytes),
        (None, None)
    );
    assert_eq!(images[1].hidden, Some(true));
    assert_eq!(
        images[2].hidden,
        Some(true),
        "a hidden group hides its pictures"
    );
    assert_eq!(images[2].anchor, Some("A1:B2".parse().unwrap()));
    assert!(
        read(&file, &images[0])
            .unwrap_err()
            .to_string()
            .contains("linked")
    );
    let markdown = export::markdown(&book, None, &limits).unwrap();
    assert!(
        markdown.contains("linked to https://example.invalid/remote.png"),
        "{markdown}"
    );
    assert!(markdown.contains("image2 at A10, PNG, 1x1 px, hidden: Secret"));
}

#[test]
fn broken_picture_references_become_warnings_without_stopping_extraction() {
    let limits = Limits::default();
    let pic = |blip| two_cell(&picture(r#"name="P""#, blip));
    let cases = [
        // No relationship attribute.
        (
            pic(""),
            embedded("../media/image1.png"),
            "image_reference_missing",
        ),
        // Unknown relationship ID.
        (
            pic(r#"r:embed="rId7""#),
            embedded("../media/image1.png"),
            "image_reference_missing",
        ),
        // The relationship targets a part that is not in the package.
        (
            pic(r#"r:embed="rId1""#),
            embedded("../media/gone.png"),
            "image_part_missing",
        ),
        // The relationship is not a picture relationship.
        (
            pic(r#"r:embed="rId1""#),
            format!(
                r#"<Relationship Id="rId1" Type="{REL}/oleObject" Target="../media/image1.png"/>"#
            ),
            "image_part_missing",
        ),
        (
            pic(r#"r:link="rId1""#),
            format!(
                r#"<Relationship Id="rId1" Type="{REL}/hyperlink" Target="https://example.invalid/" TargetMode="External"/>"#
            ),
            "image_part_missing",
        ),
    ];
    for (anchors, relationships, code) in cases {
        let book = extract_bytes(
            workbook(&drawing(&anchors), &relationships, Some(&png(1, 1))),
            &limits,
        )
        .unwrap();
        let picture = image(&book);
        assert_eq!(picture.format, ImageFormat::Unknown, "{code}");
        assert_eq!(picture.sha256, None, "{code}");
        assert_eq!(picture.source, ImageSource::Missing, "{code}");
        assert_eq!(codes(&book), [code]);
        assert_eq!(book.extraction_status, ExtractionStatus::Partial);
        // No picture read the media part, so it stays unsupported drawing content.
        let drawings = book.coverage.iter().find(|c| c.feature == "drawings");
        assert!(
            drawings
                .unwrap()
                .parts
                .contains(&"xl/media/image1.png".to_owned()),
            "{code}"
        );
    }
}

#[test]
fn damaged_picture_bytes_keep_what_the_prefix_declares() {
    let limits = Limits::default();
    let full = png(4, 4);
    // A PNG signature identifies the format even when the header is cut short;
    // empty bytes take the declared format.
    for bytes in [&full[..10], &full[..20], b""] {
        let book = extract_bytes(single(bytes), &limits).unwrap();
        let picture = image(&book);
        assert_eq!(picture.size_bytes, Some(bytes.len() as u64));
        assert_eq!(picture.sha256, Some(sha256_hex(bytes)));
        assert_eq!(picture.width_px, None);
        assert_eq!(picture.format, ImageFormat::Png);
    }
}

#[test]
fn picture_parts_obey_the_part_limit() {
    let small_parts = Limits {
        max_part_bytes: 1024,
        ..Limits::default()
    };
    assert!(extract_bytes(single(&vec![0u8; 4096]), &small_parts).is_err());
}

#[test]
fn many_pictures_of_one_part_read_the_part_once() {
    // Reading and hashing this part once per picture takes far longer than
    // the time limit; reading it once takes a small part of it.
    let bytes = [png(3, 2), vec![0; 1 << 20]].concat();
    let anchors: String = (0..1000)
        .map(|_| two_cell(&picture(r#"name="P""#, r#"r:embed="rId1""#)))
        .collect();
    let file = workbook(
        &drawing(&anchors),
        &embedded("../media/image1.png"),
        Some(&bytes),
    );
    let limits = Limits {
        max_processing_millis: 2_000,
        ..Limits::default()
    };
    let book = extract_bytes(file, &limits).unwrap();
    let images = &book.sheets[0].images;
    assert_eq!(images.len(), 1000);
    let sha256 = Some(sha256_hex(&bytes));
    assert!(images.iter().all(|image| image.sha256 == sha256));
}

#[test]
fn extracted_picture_parts_are_not_reported_as_unsupported_drawings() {
    let book = extract_bytes(single(&png(3, 2)), &Limits::default()).unwrap();
    let coverage = |feature| {
        let coverage = book.coverage.iter().find(|c| c.feature == feature);
        let coverage = coverage.unwrap_or_else(|| panic!("no {feature} coverage"));
        (coverage.status, coverage.parts.clone())
    };
    assert_eq!(
        coverage("images"),
        (
            CoverageStatus::Extracted,
            vec!["xl/media/image1.png".into()]
        )
    );
    // The drawing part keeps geometry and formatting that nothing extracts.
    let (status, drawings) = coverage("drawings");
    assert_eq!(status, CoverageStatus::PresentButUnsupported);
    assert!(drawings.contains(&"xl/drawings/drawing1.xml".to_owned()));
    assert!(!drawings.contains(&"xl/media/image1.png".to_owned()));
    let media = book
        .package_parts
        .iter()
        .find(|part| part.path == "xl/media/image1.png")
        .unwrap();
    assert_eq!(media.coverage, CoverageStatus::Extracted);
    assert_eq!(book.extraction_status, ExtractionStatus::Partial);
}

#[test]
fn a_picture_that_targets_a_drawing_part_leaves_it_unsupported() {
    let anchors = two_cell(&picture(r#"name="P""#, r#"r:embed="rId1""#));
    let file = workbook(&drawing(&anchors), &embedded("drawing1.xml"), None);
    let book = extract_bytes(file.clone(), &Limits::default()).unwrap();
    let picture = image(&book);
    assert_eq!(picture.source, ImageSource::Missing);
    assert_eq!(codes(&book), ["image_part_missing"]);
    assert!(read(&file, picture).is_err());
    let previously_saved = SheetImage {
        source: ImageSource::Part {
            path: "xl/drawings/drawing1.xml".into(),
        },
        ..picture.clone()
    };
    assert!(read(&file, &previously_saved).is_err());
    let drawings = book.coverage.iter().find(|c| c.feature == "drawings");
    assert!(
        drawings
            .unwrap()
            .parts
            .contains(&"xl/drawings/drawing1.xml".to_owned())
    );
    let part = book
        .package_parts
        .iter()
        .find(|part| part.path == "xl/drawings/drawing1.xml")
        .unwrap();
    assert_eq!(part.coverage, CoverageStatus::PresentButUnsupported);
}

#[test]
fn tiff_dimensions_use_the_first_complete_image_directory() {
    let little_endian = hex::decode(concat!(
        "49492a00080000000200",
        "000103000100000013000000",
        "010104000100000011000000",
        "00000000"
    ))
    .unwrap();
    let big_endian = hex::decode(concat!(
        "4d4d002a000000080002",
        "010000040000000100000013",
        "010100030000000100110000",
        "00000000"
    ))
    .unwrap();
    for bytes in [&little_endian, &big_endian] {
        let picture = sniff(bytes);
        assert_eq!(picture.format, ImageFormat::Tiff);
        assert_eq!((picture.width_px, picture.height_px), (Some(19), Some(17)));
    }

    let mut duplicate_tag = little_endian.clone();
    duplicate_tag[22] = 0;
    let mut non_scalar_width = little_endian.clone();
    non_scalar_width[14] = 2;
    let mut invalid_offset = little_endian.clone();
    invalid_offset[4] = 7;
    for bytes in [
        &little_endian[..little_endian.len() - 1],
        &duplicate_tag,
        &non_scalar_width,
        &invalid_offset,
    ] {
        let picture = sniff(bytes);
        assert_eq!(picture.format, ImageFormat::Tiff);
        assert_eq!((picture.width_px, picture.height_px), (None, None));
    }
}

#[test]
fn package_parts_declared_as_uncommon_images_keep_their_bytes() {
    let path = "xl/assets/diagram.jxl";
    let bytes = b"\xff\x0a\0\0";
    let anchors = two_cell(&picture(r#"name="P""#, r#"r:embed="rId1""#));
    let file = workbook_with_media(
        &drawing(&anchors),
        &embedded("../assets/diagram.jxl"),
        Some((path, "image/jxl", bytes)),
    );
    let book = extract_bytes(file.clone(), &Limits::default()).unwrap();
    let picture = image(&book);
    assert_eq!(picture.format, ImageFormat::Unknown);
    assert_eq!(picture.source, ImageSource::Part { path: path.into() });
    assert_eq!(read(&file, picture).unwrap(), bytes);
}

#[test]
fn svg_picture_bytes_are_preserved_without_requiring_workbook_xml() {
    let path = "xl/media/diagram.svg";
    let anchors = two_cell(&picture(r#"name="Diagram""#, r#"r:embed="rId1""#));
    for bytes in [
        br#"<?xml version="1.0"?><!DOCTYPE svg><svg xmlns="http://www.w3.org/2000/svg"/>"#
            .as_slice(),
        b"<svg",
    ] {
        let file = workbook_with_media(
            &drawing(&anchors),
            &embedded("../media/diagram.svg"),
            Some((path, "image/svg+xml", bytes)),
        );
        let book = extract_bytes(file.clone(), &Limits::default()).unwrap();
        let picture = image(&book);
        assert_eq!(picture.format, ImageFormat::Svg);
        assert_eq!(picture.sha256, Some(sha256_hex(bytes)));
        assert_eq!(read(&file, picture).unwrap(), bytes);
    }
}

#[test]
fn corrupt_stored_picture_bytes_fail_extraction() {
    let original = png(4, 4);
    let mut file = single(&original);
    let at = file
        .windows(original.len())
        .position(|window| window == original.as_slice())
        .unwrap();
    file[at + original.len() - 1] ^= 0xff;
    assert!(extract_bytes(file, &Limits::default()).is_err());
}

#[test]
fn inspect_lists_pictures_and_visibility_filters_hidden_ones() {
    let hidden = picture(r#"name="Secret" hidden="1""#, r#"r:embed="rId1""#);
    let anchors = format!(
        "{}<xdr:oneCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:row>9</xdr:row></xdr:from>{hidden}</xdr:oneCellAnchor>",
        two_cell(&picture(r#"name="Logo""#, r#"r:embed="rId1""#))
    );
    let book = extract_bytes(
        workbook(
            &drawing(&anchors),
            &embedded("../media/image1.png"),
            Some(&png(1, 1)),
        ),
        &Limits::default(),
    )
    .unwrap();
    let ids = |include_hidden| {
        let response = query::inspect(
            &book,
            &InspectRequest {
                options: QueryOptions {
                    include_hidden,
                    ..QueryOptions::default()
                },
                preview_cells: 0,
            },
            &Limits::default(),
        )
        .unwrap();
        response
            .items
            .iter()
            .filter(|item| item.kind == "image")
            .map(|item| item.data["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(true), ["image1", "image2"]);
    assert_eq!(ids(false), ["image1"]);
}

fn art(version: u16, instance: u16, kind: u16, body: &[u8]) -> Vec<u8> {
    let mut bytes = ((instance << 4) | version).to_le_bytes().to_vec();
    bytes.extend_from_slice(&kind.to_le_bytes());
    bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
    bytes.extend_from_slice(body);
    bytes
}

fn biff(id: u16, data: &[u8]) -> Vec<u8> {
    let mut out = id.to_le_bytes().to_vec();
    out.extend((data.len() as u16).to_le_bytes());
    out.extend(data);
    out
}

fn bof(kind: u16) -> Vec<u8> {
    let mut data = vec![0; 16];
    data[0..2].copy_from_slice(&0x0600u16.to_le_bytes());
    data[2..4].copy_from_slice(&kind.to_le_bytes());
    biff(0x0809, &data)
}

/// An OfficeArt picture store with one entry per `(picture record type, body)`.
fn picture_store(pictures: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let entries: Vec<u8> = pictures
        .iter()
        .flat_map(|(kind, body)| {
            let mut entry = vec![0u8; 36];
            entry.extend(art(0, 0, *kind, body));
            art(2, 6, 0xf007, &entry)
        })
        .collect();
    art(
        0xf,
        0,
        0xf000,
        &art(0xf, pictures.len() as u16, 0xf001, &entries),
    )
}

/// A bitmap picture body: a 16-byte UID, a tag byte, then the image bytes.
fn bitmap(image: &[u8]) -> Vec<u8> {
    let mut body = vec![0u8; 17];
    body.extend_from_slice(image);
    body
}

/// A metafile picture body: a 16-byte UID, a 34-byte header, then the data.
/// The header's compression byte marks the data as zlib-compressed.
fn compressed_metafile(metafile: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(metafile).unwrap();
    let compressed = encoder.finish().unwrap();
    let mut header = vec![0u8; 34];
    // Include the original and compressed sizes in the metafile header.
    header[0..4].copy_from_slice(&(metafile.len() as u32).to_le_bytes());
    header[28..32].copy_from_slice(&(compressed.len() as u32).to_le_bytes());
    header[33] = 0xfe;
    let mut body = vec![0u8; 16];
    body.extend(header);
    body.extend(compressed);
    body
}

/// A shape container that names store entry `pib` and anchors it at B3:D5.
fn picture_shape(pib: u32, name: &str, hidden: bool) -> Vec<u8> {
    let name: Vec<u8> = name
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut properties = vec![(0x4104u16, pib), (0x8380, name.len() as u32)];
    if hidden {
        // fUsefHidden (bit 17) and fHidden (bit 1) of the group shape Booleans.
        properties.push((0x03bf, (1 << 17) | 2));
    }
    let mut table: Vec<u8> = properties
        .iter()
        .flat_map(|(id, value)| [id.to_le_bytes().to_vec(), value.to_le_bytes().to_vec()].concat())
        .collect();
    table.extend_from_slice(&name);
    let mut anchor = vec![0u8; 18];
    for (at, value) in [(2, 1u16), (6, 2), (10, 3), (14, 4)] {
        anchor[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    let mut body = art(2, 75, 0xf00a, &[0; 8]);
    body.extend(art(3, properties.len() as u16, 0xf00b, &table));
    body.extend(art(0, 0, 0xf010, &anchor));
    art(0xf, 0, 0xf004, &body)
}

/// A raw BIFF8 workbook with one sheet. `group` and `drawing` are the
/// MSODRAWINGGROUP and MSODRAWING payloads.
fn biff8(group: &[u8], drawing: &[u8]) -> Vec<u8> {
    let mut out = bof(5);
    let pointer = out.len() + 4;
    out.extend(biff(0x0085, &[0, 0, 0, 0, 0, 0, 1, 0, b'S']));
    if !group.is_empty() {
        out.extend(biff(0x00eb, group));
    }
    out.extend(biff(0x000a, &[]));
    let offset = out.len() as u32;
    out[pointer..pointer + 4].copy_from_slice(&offset.to_le_bytes());
    out.extend(bof(0x10));
    // Payloads beyond one BIFF8 record continue in CONTINUE records.
    for (index, chunk) in drawing.chunks(8224).enumerate() {
        out.extend(biff(if index == 0 { 0x00ec } else { 0x003c }, chunk));
    }
    out.extend(biff(0x000a, &[]));
    out
}

fn dg_container(shapes: &[Vec<u8>]) -> Vec<u8> {
    art(0xf, 0, 0xf002, &art(0xf, 0, 0xf003, &shapes.concat()))
}

#[test]
fn biff8_picture_store_gives_metadata_and_the_reader_decodes_the_entry() {
    let file = biff8(
        &picture_store(&[(0xf01e, bitmap(&png(5, 7)))]),
        &dg_container(&[picture_shape(1, "Seal", true)]),
    );
    let book = extract_bytes(file.clone(), &Limits::default()).unwrap();
    let picture = image(&book);
    assert_eq!(picture.id, "image1");
    assert_eq!(picture.name.as_deref(), Some("Seal"));
    assert_eq!(picture.hidden, Some(true));
    assert_eq!(picture.anchor, Some("B3:D5".parse().unwrap()));
    assert_eq!(picture.format, ImageFormat::Png);
    assert_eq!((picture.width_px, picture.height_px), (Some(5), Some(7)));
    assert_eq!(
        serde_json::to_value(&picture.source).unwrap(),
        json!({"kind": "store", "index": 1})
    );
    assert_eq!(picture.sha256, Some(sha256_hex(&png(5, 7))));
    assert!(codes(&book).is_empty(), "{:?}", codes(&book));
    assert_eq!(read(&file, picture).unwrap(), png(5, 7));
    assert!(book.coverage.iter().any(|c| c.feature == "images"));
}

#[test]
fn biff8_hidden_group_hides_its_pictures() {
    let group = |hidden: bool, children: &[Vec<u8>]| {
        let mut body = picture_shape(0, "Group", hidden);
        body.extend(children.concat());
        art(0xf, 0, 0xf003, &body)
    };
    let drawing = art(
        0xf,
        0,
        0xf002,
        &group(
            false,
            &[
                group(true, &[picture_shape(1, "Inside", false)]),
                picture_shape(1, "Outside", false),
            ],
        ),
    );
    let book = extract_bytes(
        biff8(&picture_store(&[(0xf01e, bitmap(&png(1, 1)))]), &drawing),
        &Limits::default(),
    )
    .unwrap();
    let hidden: Vec<_> = book.sheets[0]
        .images
        .iter()
        .map(|image| (image.name.as_deref().unwrap(), image.hidden))
        .collect();
    assert_eq!(hidden, [("Inside", Some(true)), ("Outside", None)]);
}

#[test]
fn biff8_store_decodes_dib_and_compressed_metafile_entries() {
    let mut dib = 40u32.to_le_bytes().to_vec();
    dib.extend_from_slice(&1i32.to_le_bytes());
    dib.extend_from_slice(&1i32.to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&24u16.to_le_bytes());
    dib.extend_from_slice(&[0; 24]);
    dib.extend_from_slice(&[1, 2, 3, 0]);
    let metafile = b"\x01\x00\x09\x00metafile".to_vec();
    let file = biff8(
        &picture_store(&[
            (0xf01f, bitmap(&dib)),
            (0xf01b, compressed_metafile(&metafile)),
        ]),
        &dg_container(&[
            picture_shape(1, "Dib", false),
            picture_shape(2, "Wmf", false),
        ]),
    );
    let book = extract_bytes(file.clone(), &Limits::default()).unwrap();
    let images = &book.sheets[0].images;
    assert_eq!(images.len(), 2);
    assert_eq!(
        (images[0].format, images[1].format),
        (ImageFormat::Bmp, ImageFormat::Wmf)
    );
    assert_eq!(images[0].width_px, Some(1));
    let bmp = read(&file, &images[0]).unwrap();
    // The BMP file header points at the pixels after the 40-byte DIB header.
    assert_eq!(&bmp[..2], b"BM");
    assert_eq!(&bmp[10..14], &54u32.to_le_bytes());
    assert_eq!(&bmp[14..], dib);
    assert_eq!(read(&file, &images[1]).unwrap(), metafile);
}

#[test]
fn unrecognized_bytes_take_the_format_that_the_workbook_declares() {
    let limits = Limits::default();
    // OOXML declares the part's content type; BIFF8 declares the picture record type.
    let ooxml = extract_bytes(single(b"not an image"), &limits).unwrap();
    let biff = biff8(
        &picture_store(&[(0xf01e, bitmap(b"not an image"))]),
        &dg_container(&[picture_shape(1, "P", false)]),
    );
    let biff = extract_bytes(biff, &limits).unwrap();
    for book in [ooxml, biff] {
        let picture = image(&book);
        assert_eq!(picture.format, ImageFormat::Png);
        assert_eq!(picture.content_type.as_deref(), Some("image/png"));
        assert_eq!(picture.sha256, Some(sha256_hex(b"not an image")));
    }
}

#[test]
fn biff8_picture_without_a_store_entry_is_a_warning() {
    // Entry 2 does not exist, and a workbook with no store has none at all.
    for group in [picture_store(&[(0xf01e, bitmap(&png(1, 1)))]), Vec::new()] {
        let file = biff8(&group, &dg_container(&[picture_shape(2, "Gone", false)]));
        let book = extract_bytes(file.clone(), &Limits::default()).unwrap();
        let picture = image(&book);
        assert_eq!(picture.format, ImageFormat::Unknown);
        assert_eq!(picture.sha256, None);
        assert_eq!(picture.source, ImageSource::Missing);
        assert_eq!(codes(&book), ["legacy_image_unavailable"]);
        assert!(read(&file, picture).is_err());
    }
}

#[test]
fn biff8_truncated_picture_data_never_panics() {
    let limits = Limits::default();
    let group = picture_store(&[(0xf01e, bitmap(&png(5, 7)))]);
    let drawing = dg_container(&[picture_shape(1, "Seal", true)]);
    for end in 0..group.len() {
        let _ = extract_bytes(biff8(&group[..end], &drawing), &limits);
    }
    for end in 0..drawing.len() {
        let book = extract_bytes(biff8(&group, &drawing[..end]), &limits).unwrap();
        // A damaged drawing keeps the pictures read so far and warns once.
        assert!(book.sheets[0].images.is_empty() || codes(&book).len() <= 1);
    }
}

#[test]
fn biff8_deeply_nested_drawing_groups_are_a_warning_not_a_stack_overflow() {
    let depth = 200_000u32;
    let mut drawing = Vec::with_capacity(8 * (depth as usize + 1));
    drawing.extend(&art(0xf, 0, 0xf002, &[])[..4]);
    drawing.extend((8 * depth).to_le_bytes());
    for level in 1..=depth {
        drawing.extend(&art(0xf, 0, 0xf003, &[])[..4]);
        drawing.extend((8 * (depth - level)).to_le_bytes());
    }
    let book = extract_bytes(biff8(&[], &drawing), &Limits::default()).unwrap();
    assert!(book.sheets[0].images.is_empty());
    assert_eq!(codes(&book), ["legacy_image_drawing_unreadable"]);
}

#[test]
fn biff8_truncated_dib_is_unavailable_until_the_header_is_complete() {
    let mut dib = [0u8; 40];
    dib[..4].copy_from_slice(&40u32.to_le_bytes());
    dib[12..14].copy_from_slice(&1u16.to_le_bytes());
    dib[14..16].copy_from_slice(&24u16.to_le_bytes());
    for length in [0, 11, 35, 36, 39, 40] {
        let file = biff8(
            &picture_store(&[(0xf01f, bitmap(&dib[..length]))]),
            &dg_container(&[picture_shape(1, "Dib", false)]),
        );
        let book = extract_bytes(file, &Limits::default()).unwrap();
        let readable = matches!(image(&book).source, ImageSource::Store { .. });
        assert_eq!(readable, length == 40, "length {length}");
    }
}

#[test]
fn biff8_pict_file_header_counts_toward_the_part_byte_limit() {
    let file = biff8(
        &picture_store(&[(0xf01c, compressed_metafile(b"picture"))]),
        &dg_container(&[picture_shape(1, "Pict", false)]),
    );
    let book = extract_bytes(file.clone(), &Limits::default()).unwrap();
    let picture = image(&book);
    assert_eq!(picture.size_bytes, Some(519));
    let bytes = read(&file, picture).unwrap();
    assert_eq!(&bytes[..512], &[0; 512]);
    assert_eq!(&bytes[512..], b"picture");

    let limits = Limits {
        max_part_bytes: 518,
        ..Limits::default()
    };
    let limited = extract_bytes(file.clone(), &limits).unwrap();
    assert_eq!(image(&limited).source, ImageSource::Missing);
    assert_eq!(codes(&limited), ["legacy_image_unavailable"]);
    assert!(ImageReader::new(&file, &limits).read(picture).is_err());
}

#[test]
fn biff8_keeps_pictures_before_a_damaged_sibling_record() {
    let mut damaged = art(0xf, 0, 0xf004, &[0; 8]);
    damaged.truncate(9);
    let file = biff8(
        &picture_store(&[(0xf01e, bitmap(&png(1, 1)))]),
        &dg_container(&[picture_shape(1, "Seal", false), damaged]),
    );
    let book = extract_bytes(file, &Limits::default()).unwrap();
    assert_eq!(image(&book).name.as_deref(), Some("Seal"));
    assert_eq!(codes(&book), ["legacy_image_drawing_unreadable"]);
}

#[test]
fn biff8_decoded_picture_bytes_obey_the_expanded_and_part_limits() {
    let seal = (
        picture_store(&[(0xf01e, bitmap(&png(5, 7)))]),
        dg_container(&[picture_shape(1, "Seal", false)]),
    );
    let expanded = Limits {
        max_expanded_bytes: 8,
        ..Limits::default()
    };
    // A compressed metafile cannot expand past the part limit either.
    let bomb = (
        picture_store(&[(0xf01a, compressed_metafile(&vec![0u8; 100_000]))]),
        dg_container(&[picture_shape(1, "Bomb", false)]),
    );
    let small_parts = Limits {
        max_part_bytes: 2000,
        ..Limits::default()
    };
    for ((group, drawing), limits) in [(seal, expanded), (bomb, small_parts)] {
        let book = extract_bytes(biff8(&group, &drawing), &limits).unwrap();
        assert_eq!(image(&book).sha256, None);
        assert_eq!(codes(&book), ["legacy_image_unavailable"]);
    }
}
