use std::io::{Cursor, Read, Write};
use untack_core::{
    content::extract_saved_values_bytes,
    export::{ExportError, markdown},
    extract::extract_bytes,
    limits::Limits,
    model::*,
};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const TC: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";
const PERSON_REL: &str = "http://schemas.microsoft.com/office/2017/10/relationships/person";
const THREAD_REL: &str =
    "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment";

fn package(sheet_body: &str, people: Option<&str>, comments: Option<&str>) -> Vec<u8> {
    let mut parts = vec![
        ("[Content_Types].xml", format!(r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>{}{}</Types>"#,
            people.map(|_| r#"<Override PartName="/xl/persons/person.xml" ContentType="application/vnd.ms-excel.person+xml"/>"#).unwrap_or(""),
            comments.map(|_| r#"<Override PartName="/xl/threadedComments/threadedComment1.xml" ContentType="application/vnd.ms-excel.threadedcomments+xml"/>"#).unwrap_or(""))),
        ("_rels/.rels", format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="book" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
        ("xl/workbook.xml", format!(r#"<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets><sheet name="Saved" sheetId="1" r:id="sheet"/></sheets></workbook>"#)),
        ("xl/_rels/workbook.xml.rels", format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="sheet" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/>{}</Relationships>"#,
            people.map(|_| format!(r#"<Relationship Id="people" Type="{PERSON_REL}" Target="persons/person.xml"/>"#)).unwrap_or_default())),
        ("xl/worksheets/sheet1.xml", format!(r#"<worksheet xmlns="{NS}" xmlns:x14="{X14}" xmlns:xm="{XM}">{sheet_body}</worksheet>"#)),
    ];
    if let Some(people) = people {
        parts.push((
            "xl/persons/person.xml",
            format!(r#"<personList xmlns="{TC}">{people}</personList>"#),
        ));
    }
    if let Some(comments) = comments {
        parts.push((
            "xl/threadedComments/threadedComment1.xml",
            format!(r#"<ThreadedComments xmlns="{TC}">{comments}</ThreadedComments>"#),
        ));
        parts.push(("xl/worksheets/_rels/sheet1.xml.rels", format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="threads" Type="{THREAD_REL}" Target="../threadedComments/threadedComment1.xml"/></Relationships>"#)));
    }
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, xml) in parts {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(xml.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn status(book: &Workbook, feature: &str) -> CoverageStatus {
    book.coverage
        .iter()
        .find(|item| item.feature == feature)
        .unwrap()
        .status
}

fn change_part(bytes: Vec<u8>, target: &str, old: &str, new: &str) -> Vec<u8> {
    let mut input = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..input.len() {
        let mut part = input.by_index(index).unwrap();
        let name = part.name().unwrap().to_string();
        let mut text = String::new();
        part.read_to_string(&mut text).unwrap();
        if name == target {
            text = text.replace(old, new);
        }
        output
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        output.write_all(text.as_bytes()).unwrap();
    }
    output.finish().unwrap().into_inner()
}

#[test]
fn threaded_comments_keep_people_reply_identity_and_original_text() {
    let people = r#"<person displayName="한_x0041_😀" id="{PERSON}" userId="saved-id" providerId="original-provider"/>"#;
    let comments = r#"<threadedComment ref="Z99" dT="2026-04-07T14:14:05.49" personId="{PERSON}" id="{ROOT}" done="0"><text xml:space="preserve">한_x0041_😀 </text><mentions><mention mentionpersonId="{PERSON}" mentionId="{MENTION}" startIndex="0" length="3"/></mentions></threadedComment><threadedComment personId="{PERSON}" id="{REPLY}" parentId="{ROOT}"><text/></threadedComment><threadedComment ref="A1" personId="{PERSON}" id="{NO-TEXT}"/>"#;
    let bytes = package(
        r#"<sheetData><row r="1"><c r="A1"><v>7</v></c></row></sheetData>"#,
        Some(people),
        Some(comments),
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(book.people.len(), 1);
    assert_eq!(book.people[0].display_name.as_deref(), Some("한A😀"));
    assert_eq!(book.people[0].attributes["displayName"], "한_x0041_😀");
    let comments = &book.sheets[0].threaded_comments;
    assert_eq!(comments.len(), 3);
    assert_eq!(comments[0].id.as_deref(), Some("{ROOT}"));
    assert_eq!(
        comments[0].date_time.as_deref(),
        Some("2026-04-07T14:14:05.49")
    );
    assert_eq!(comments[0].range, Some("Z99".parse().unwrap()));
    assert_eq!(comments[0].source_text.as_deref(), Some("한_x0041_😀 "));
    assert_eq!(comments[0].text.as_deref(), Some("한A😀 "));
    assert_eq!(comments[0].done, Some(false));
    assert_eq!(
        comments[0].mentions[0].person_id.as_deref(),
        Some("{PERSON}")
    );
    assert_eq!(comments[0].mentions[0].start_index, Some(0));
    assert_eq!(comments[0].mentions[0].length, Some(3));
    assert_eq!(
        comments[0].properties[0].attributes["{http://www.w3.org/XML/1998/namespace}space"],
        "preserve"
    );
    assert_eq!(comments[1].parent_id.as_deref(), Some("{ROOT}"));
    assert!(comments[1].range.is_none());
    assert_eq!(comments[1].text.as_deref(), Some(""));
    assert!(comments[2].text.is_none());
    assert_eq!(book.sheets[0].cells.len(), 1);
    assert!(book.sheets[0].cells[0].comments.is_empty());
    assert!(book.sheets[0].unattached_comments.is_empty());
    assert_eq!(
        status(&book, "threaded_comments"),
        CoverageStatus::Extracted
    );
    assert_eq!(status(&book, "people"), CoverageStatus::Extracted);
    let encoded = serde_json::to_value(&book).unwrap();
    assert_eq!(serde_json::from_value::<Workbook>(encoded).unwrap(), book);
}

#[test]
fn markdown_exports_threaded_comments_at_saved_anchors_and_on_the_sheet() {
    let comments = r#"
        <threadedComment ref="A1" id="{ROOT}" personId="{P}"><text>Review _x0041_ &lt;ok&gt;</text></threadedComment>
        <threadedComment ref="B1" id="{SPARSE}" personId="{P}"><text>Only comment</text></threadedComment>
        <threadedComment parentId="{ROOT}" id="{REPLY}" personId="{P}"><text>확인 *saved*</text></threadedComment>
        <threadedComment ref="B8" id="{WHITESPACE}" personId="{P}"><text>   </text></threadedComment>
        <threadedComment ref="B9" id="{EMPTY}" personId="{P}"><text/></threadedComment>
        <threadedComment id="{MISSING}" personId="{P}"/>
    "#;
    let bytes = package(
        r#"<sheetData><row r="1"><c r="A1"><v>7</v></c></row></sheetData>"#,
        None,
        Some(comments),
    );
    let book = extract_saved_values_bytes(bytes, &Limits::default()).unwrap();
    let expected = concat!(
        "## Saved\n\n",
        "|||\n-|-\n",
        "7<br>Comment: Review A \\<ok\\>|Comment: Only comment\n\n",
        "Comment: 확인 \\*saved\\*\n\n",
    );
    let mut limits = Limits {
        max_output_bytes: expected.len() as u64,
        ..Limits::default()
    };
    assert_eq!(markdown(book.workbook(), None, &limits).unwrap(), expected);
    limits.max_output_bytes -= 1;
    assert!(matches!(
        markdown(book.workbook(), None, &limits),
        Err(ExportError::Limit(_))
    ));
}

#[test]
fn invalid_anchors_and_flags_remain_lexical_without_invented_references() {
    let comments = r#"<threadedComment ref="A1:B2" personId="{P}" id="{C}" done="maybe"><text>saved</text></threadedComment>"#;
    let body = "<sheetData/>";
    let book = extract_bytes(package(body, None, Some(comments)), &Limits::default()).unwrap();
    let comment = &book.sheets[0].threaded_comments[0];
    assert_eq!(comment.reference.as_deref(), Some("A1:B2"));
    assert_eq!(comment.attributes["done"], "maybe");
    assert!(comment.range.is_none());
    assert!(comment.done.is_none());
    assert!(book.sheets[0].cells.is_empty());
    assert_eq!(
        status(&book, "threaded_comments"),
        CoverageStatus::PresentButUnsupported
    );
}

#[test]
fn extension_metadata_obeys_text_and_object_budgets() {
    let comment = format!(
        r#"<threadedComment ref="A1" personId="{{P}}" id="{{C}}"><text>{}</text></threadedComment>"#,
        "한".repeat(1000)
    );
    let bytes = package("<sheetData/>", None, Some(&comment));
    let limits = Limits {
        max_decoded_text_bytes: 2000,
        ..Limits::default()
    };
    assert!(
        extract_bytes(bytes, &limits)
            .unwrap_err()
            .to_string()
            .contains("decoded model text bytes")
    );
    let comments =
        r#"<threadedComment ref="A1" personId="{P}" id="{C}"><text>saved</text></threadedComment>"#
            .repeat(100);
    let bytes = package("<sheetData/>", None, Some(&comments));
    let limits = Limits {
        max_metadata_items: 256,
        ..Limits::default()
    };
    extract_bytes(package("<sheetData/>", None, None), &limits).unwrap();
    assert!(
        extract_bytes(bytes, &limits)
            .unwrap_err()
            .to_string()
            .contains("metadata items")
    );
}

#[test]
fn unselected_person_and_threaded_comment_alternatives_remain_source_evidence_and_partial() {
    let people = r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:future="urn:future-persons"><mc:Choice Requires="future"><person displayName="unselected-person" id="{HIDDEN-P}"/></mc:Choice><mc:Fallback><person displayName="selected-person" id="{P}"/></mc:Fallback></mc:AlternateContent>"#;
    let comments = r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:future="urn:future-comments"><mc:Choice Requires="future"><threadedComment ref="A1" id="{HIDDEN-C}" personId="{HIDDEN-P}"><text>unselected-comment</text></threadedComment></mc:Choice><mc:Fallback><threadedComment ref="B2" id="{C}" personId="{P}"><text>selected-comment</text></threadedComment></mc:Fallback></mc:AlternateContent>"#;
    let book = extract_bytes(
        package("<sheetData/>", Some(people), Some(comments)),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(book.people.len(), 1);
    assert_eq!(
        book.people[0].display_name.as_deref(),
        Some("selected-person")
    );
    assert_eq!(book.sheets[0].threaded_comments.len(), 1);
    assert_eq!(
        book.sheets[0].threaded_comments[0].text.as_deref(),
        Some("selected-comment")
    );
    assert_eq!(
        status(&book, "people"),
        CoverageStatus::PresentButUnsupported
    );
    assert_eq!(
        status(&book, "threaded_comments"),
        CoverageStatus::PresentButUnsupported
    );
    let source = serde_json::to_string(&book.extension_content).unwrap();
    assert!(source.contains("unselected-person"));
    assert!(source.contains("unselected-comment"));
    assert!(book.sheets[0].cells.is_empty());
}

#[test]
fn external_person_and_thread_relationships_preserve_targets_as_unopened_evidence() {
    let bytes = package(
        "<sheetData/>",
        Some(r#"<person displayName="Saved" id="{PERSON}"/>"#),
        Some(r#"<threadedComment ref="A1" id="{COMMENT}" personId="{PERSON}"/>"#),
    );
    let bytes = change_part(
        bytes,
        "xl/_rels/workbook.xml.rels",
        r#"Target="persons/person.xml""#,
        r#"Target="https://example.invalid/people" TargetMode="External""#,
    );
    let bytes = change_part(
        bytes,
        "xl/worksheets/_rels/sheet1.xml.rels",
        r#"Target="../threadedComments/threadedComment1.xml""#,
        r#"Target="https://example.invalid/threads" TargetMode="External""#,
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    assert!(book.people.is_empty());
    assert!(book.sheets[0].threaded_comments.is_empty());
    assert!(
        book.diagnostics
            .iter()
            .any(|item| item.code == "external_person_part"
                && item.message.contains("https://example.invalid/people"))
    );
    assert!(
        book.sheets[0]
            .diagnostics
            .iter()
            .any(|item| item.code == "external_threaded_comment_part"
                && item.message.contains("https://example.invalid/threads"))
    );
    assert_eq!(
        status(&book, "people"),
        CoverageStatus::PresentButUnsupported
    );
    assert_eq!(
        status(&book, "threaded_comments"),
        CoverageStatus::PresentButUnsupported
    );
}
