#!/usr/bin/env python3
"""Generate small author-created OOXML examples with reproducible ZIP bytes.

Only the Python standard library is required. These are not HanCell-produced
files. Expected facts are authored separately under fixtures/expected/.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import tempfile
import zipfile
from xml.sax.saxutils import escape, quoteattr

ROOT = Path(__file__).resolve().parents[1]
MAIN = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PKG_REL = "http://schemas.openxmlformats.org/package/2006/relationships"
HC = "http://schemas.haansoft.com/office/spreadsheet/8.0"
MC = "http://schemas.openxmlformats.org/markup-compatibility/2006"
XML = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'


def inline(address: str, value: str, style: int = 0) -> str:
    return (f'<c r="{address}" t="inlineStr" s="{style}"><is>'
            f'<t xml:space="preserve">{escape(value)}</t></is></c>')


def number(address: str, value: str | int, style: int = 0) -> str:
    return f'<c r="{address}" s="{style}"><v>{value}</v></c>'


def row(index: int, cells: list[str], hidden: bool = False) -> str:
    visibility = ' hidden="1"' if hidden else ""
    return f'<row r="{index}"{visibility}>{"".join(cells)}</row>'


def worksheet(rows: list[str], dimension: str, before: str = "", after: str = "") -> str:
    return (f'{XML}<worksheet xmlns="{MAIN}" xmlns:r="{REL}">'
            f'<dimension ref="{dimension}"/>{before}<sheetData>{"".join(rows)}'
            f'</sheetData>{after}</worksheet>')


def styles() -> str:
    formats = [(164, "[h]:mm:ss"), (165, "000000"), (166, '"₩"#,##0'), (167, "0.0%")]
    definitions = "".join(f'<numFmt numFmtId="{n}" formatCode={quoteattr(text)}/>' for n, text in formats)
    xfs = "".join(f'<xf numFmtId="{n}" fontId="0" fillId="0" borderId="0" xfId="0"/>' for n in [0, 14, 164, 165, 166, 167])
    return (f'{XML}<styleSheet xmlns="{MAIN}"><numFmts count="4">{definitions}</numFmts>'
            '<fonts count="1"><font><sz val="11"/><name val="Fixture"/></font></fonts>'
            '<fills count="2"><fill><patternFill patternType="none"/></fill>'
            '<fill><patternFill patternType="gray125"/></fill></fills>'
            '<borders count="1"><border/></borders><cellStyleXfs count="1">'
            '<xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>'
            f'<cellXfs count="6">{xfs}</cellXfs><cellStyles count="1">'
            '<cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>')


def package(sheets: list[tuple[str, str, str]], date1904: str = "0", names: str = "") -> dict[str, str | bytes]:
    entries: dict[str, str | bytes] = {}
    sheet_definitions = []
    sheet_relationships = []
    overrides = []
    for index, (name, state, body) in enumerate(sheets, 1):
        state_attribute = f' state="{state}"' if state != "visible" else ""
        sheet_definitions.append(f'<sheet name={quoteattr(name)} sheetId="{index}" r:id="rId{index}"{state_attribute}/>')
        sheet_relationships.append(f'<Relationship Id="rId{index}" Type="{REL}/worksheet" Target="worksheets/sheet{index}.xml"/>')
        path = f"xl/worksheets/sheet{index}.xml"
        entries[path] = body
        overrides.append(f'<Override PartName="/{path}" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>')
    entries["xl/workbook.xml"] = (f'{XML}<workbook xmlns="{MAIN}" xmlns:r="{REL}"><workbookPr date1904="{date1904}"/>'
                                  f'<sheets>{"".join(sheet_definitions)}</sheets>{names}</workbook>')
    entries["xl/styles.xml"] = styles()
    entries["xl/_rels/workbook.xml.rels"] = (f'{XML}<Relationships xmlns="{PKG_REL}">{"".join(sheet_relationships)}'
                                              f'<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/></Relationships>')
    entries["_rels/.rels"] = (f'{XML}<Relationships xmlns="{PKG_REL}"><Relationship Id="office" '
                              f'Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>')
    entries["docProps/app.xml"] = (f'{XML}<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">'
                                  '<Application>hancell_parse author-created synthetic fixture</Application><AppVersion>1.0</AppVersion></Properties>')
    entries["[Content_Types].xml"] = (f'{XML}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                                     '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                                     '<Default Extension="xml" ContentType="application/xml"/>'
                                     '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
                                     '<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>'
                                     f'{"".join(overrides)}</Types>')
    return entries


def fixture_packages() -> dict[str, tuple[dict[str, str | bytes], str, list[str]]]:
    report = worksheet([
        row(1, [inline("A1", "2026년 연구개발 사업비")]),
        row(3, [inline("A3", "항목"), inline("B3", "금액(원)"), inline("C3", "집행률"), inline("D3", "소요시간")]),
        row(4, [inline("A4", "연구"), number("B4", 1200, 4), number("C4", "0.25", 5), number("D4", "1.5", 2)]),
        row(5, [inline("A5", "개발"), number("B5", 1800, 4), number("C5", "0.5", 5), number("D5", "0.5", 2)]),
        row(6, [inline("A6", "예비"), number("B6", 500, 4)], hidden=True),
        row(8, [inline("A8", "총사업비"), '<c r="B8" s="4"><f>SUM(B4:B5)</f><v>3000</v></c>']),
        row(10, [inline("A10", "관리번호"), number("B10", 123, 3)]),
        row(11, [inline("A11", "긴메모"), inline("B11", "한글😀" * 2000)]),
        row(12, [inline("A12", "외부 링크")]),
        row(13, [inline("A13", "보관 이동")]),
    ], "A1:D13", before='<cols><col min="4" max="4" hidden="1" width="12" customWidth="1"/></cols>',
       after='<mergeCells count="1"><mergeCell ref="A1:D1"/></mergeCells>'
             '<hyperlinks><hyperlink ref="A12" r:id="link1" tooltip="문서"/>'
             '<hyperlink ref="A13" location="\'보관\'!B2" display="보관 이동"/></hyperlinks>')
    hidden = worksheet([row(1, [inline("A1", "보관자료")]), row(2, [inline("A2", "보관값"), number("B2", 77)])], "A1:B2")
    internal = worksheet([row(2, [inline("A2", "내부값"), number("B2", 88)])], "A2:B2")
    named = ('<definedNames><definedName name="BudgetRecords">\'사업비\'!$B$4:$B$5</definedName>'
             '<definedName name="LocalReserve" localSheetId="0">\'사업비\'!$B$6</definedName>'
             '<definedName name="HiddenMarker" hidden="1">\'보관\'!$B$2</definedName></definedNames>')
    report_package = package([("사업비", "visible", report), ("보관", "hidden", hidden), ("내부", "veryHidden", internal)], names=named)
    report_package["xl/worksheets/_rels/sheet1.xml.rels"] = (f'{XML}<Relationships xmlns="{PKG_REL}">'
        f'<Relationship Id="link1" Type="{REL}/hyperlink" Target="https://example.invalid/report" TargetMode="External"/>'
        f'<Relationship Id="comment1" Type="{REL}/comments" Target="../comments1.xml"/></Relationships>')
    report_package["xl/comments1.xml"] = (f'{XML}<comments xmlns="{MAIN}"><authors><author>작성자</author></authors>'
        '<commentList><comment ref="B4" authorId="0"><text><t>실험비</t></text></comment></commentList></comments>')

    errors = ["#NULL!", "#DIV/0!", "#VALUE!", "#REF!", "#NAME?", "#NUM!", "#N/A"]
    semantics_rows = [
        row(1, ['<c r="B1"><f>1+1</f></c>', '<c r="C1"><f t="shared" ref="C1:C2" si="0">A4+1</f><v>1</v></c>',
                '<c r="D1"><f t="array" ref="D1:D2">ROW(A1:A2)</f><v>1</v></c>', f'<c r="E1" t="e"><v>{errors[0]}</v></c>', number("F1", 0, 1)]),
        row(2, ['<c r="A2"/>', '<c r="B2" t="str"><f>""</f><v/></c>', '<c r="C2"><f t="shared" si="0"/><v>1</v></c>', number("D2", 2),
                f'<c r="E2" t="e"><v>{errors[1]}</v></c>', number("F2", 59, 1)]),
        row(3, [inline("A3", ""), '<c r="B3"><f>1-1</f><v>0</v></c>', '<c r="C3"><f t="shared"/><v>3</v></c>',
                f'<c r="E3" t="e"><v>{errors[2]}</v></c>', number("F3", 60, 1)]),
        row(4, [number("A4", 0), '<c r="B4" t="e"><f>1/0</f><v>#DIV/0!</v></c>',
                f'<c r="E4" t="e"><v>{errors[3]}</v></c>', number("F4", 61, 1)]),
        row(5, ['<c r="A5" t="b"><v>1</v></c>', inline("B5", "#DIV/0!"), f'<c r="E5" t="e"><v>{errors[4]}</v></c>', number("F5", 17760, 1)]),
        row(6, ['<c r="B6" t="e"><v>#FUTURE!</v></c>', f'<c r="E6" t="e"><v>{errors[5]}</v></c>']),
        row(7, ['<c r="A7" t="s"><v>0</v></c>', f'<c r="E7" t="e"><v>{errors[6]}</v></c>']),
        row(8, ['<c r="A8" t="inlineStr"><is><r><t>한</t></r><r><t>글</t></r></is></c>', '<c r="B8"><f>NA()</f><v/></c>']),
    ]
    semantics_package = package([("의미", "visible", worksheet(semantics_rows, "A1:F8"))])
    semantics_package["xl/sharedStrings.xml"] = (f'{XML}<sst xmlns="{MAIN}" count="99" uniqueCount="99">'
        '<si><r><t>공유</t></r><r><t xml:space="preserve"> 문자열</t></r></si></sst>')
    semantics_package["xl/_rels/workbook.xml.rels"] = str(semantics_package["xl/_rels/workbook.xml.rels"]).replace(
        '</Relationships>', f'<Relationship Id="strings" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/></Relationships>')

    date_package = package([("날짜", "visible", worksheet([row(1, [number("A1", 0, 1)]), row(2, [number("A2", 1, 1)]),
                                  row(3, [number("A3", "0.5", 1)]), row(4, [number("A4", 60, 1)])], "A1:A4"))], date1904="true")
    style_package = package([("서식", "visible", worksheet([row(1, [number("A1", 17760, 1), number("B1", 123, 2), number("C1", "1.5", 3)])], "A1:C1"))])
    # Match genuine HanCell layout: AlternateContent wraps each record inside
    # cellXfs, not the entire collection. Counting both branches shifts indices.
    cell_xfs_records = ['<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>']
    for format_id in [14, 165, 164]:
        standard = f'<xf numFmtId="{format_id}" fontId="0" fillId="0" borderId="0" xfId="0"/>'
        extended = standard.replace('/>', ' hc:applyExtension="1"/>')
        cell_xfs_records.append(f'<mc:AlternateContent><mc:Choice Requires="hc">{extended}</mc:Choice><mc:Fallback>{standard}</mc:Fallback></mc:AlternateContent>')
    cell_xfs = '<cellXfs count="99">' + ''.join(cell_xfs_records) + '</cellXfs>'
    style_package["xl/styles.xml"] = (f'{XML}<styleSheet xmlns="{MAIN}" xmlns:mc="{MC}" xmlns:hc="{HC}" mc:Ignorable="hc">'
        '<numFmts count="99"><numFmt numFmtId="164" formatCode="[h]:mm:ss"/><numFmt numFmtId="165" formatCode="000000"/></numFmts>'
        '<fonts count="1"><mc:AlternateContent><mc:Choice Requires="hc"><font><name val="HanCell"/></font></mc:Choice>'
        '<mc:Fallback><font><name val="Fallback"/></font></mc:Fallback></mc:AlternateContent></fonts>'
        '<fills count="1"><fill><patternFill patternType="none"/></fill></fills><borders count="1"><border/></borders>'
        '<cellStyleXfs count="1"><mc:AlternateContent><mc:Choice Requires="hc"><xf numFmtId="0"/></mc:Choice>'
        '<mc:Fallback><xf numFmtId="0"/></mc:Fallback></mc:AlternateContent></cellStyleXfs>'
        f'{cell_xfs}'
        '<cellStyles count="5"><cellStyle xfId="0" builtinId="0"/></cellStyles>'
        '<dxfs count="1"><mc:AlternateContent><mc:Choice Requires="hc"><dxf><numFmt numFmtId="0" formatCode="General"/></dxf></mc:Choice>'
        '<mc:Fallback><dxf><numFmt numFmtId="0" formatCode="General"/></dxf></mc:Fallback></mc:AlternateContent></dxfs></styleSheet>')
    table_package = package([("표문맥", "visible", worksheet([
        row(1, [inline("A1", "개발 사업비"), inline("E1", "운영 사업비")]),
        row(2, [inline("A2", "금액 단위: 원"), inline("E2", "금액 단위: 천원")]),
        row(3, [inline("A3", "항목"), inline("B3", "금액"), inline("C3", "구분"), inline("E3", "항목"), inline("F3", "금액"), inline("G3", "구분")]),
        row(4, [inline("A4", "연구"), number("B4", 1000), inline("C4", "내역"), inline("E4", "대행"), number("F4", 2), inline("G4", "내역")]),
        row(5, [inline("A5", "소계"), number("B5", 1000), inline("C5", "소계"), inline("E5", "소계"), number("F5", 2), inline("G5", "소계")]),
        row(7, [inline("A7", "항목"), inline("B7", "금액"), inline("C7", "구분"), inline("E7", "항목"), inline("F7", "금액"), inline("G7", "구분")]),
        row(8, [inline("A8", "개발"), number("B8", 2000), inline("C8", "내역"), inline("E8", "유지"), number("F8", 3), inline("G8", "내역")], hidden=True),
        row(9, [inline("A9", "총계"), number("B9", 3000), inline("C9", "총계"), inline("E9", "총계"), number("F9", 5), inline("G9", "총계")]),
        row(10, [inline("A10", "주: 소계와 총계는 내역에 중복 합산하지 않음")]),
        row(11, [inline("B11", "금액(천원)")]),
    ], "A1:G11", after='<mergeCells count="2"><mergeCell ref="A1:C1"/><mergeCell ref="E1:G1"/></mergeCells>'))])
    sparse_package = package([
        ("원거리", "visible", worksheet([row(1, [inline("A1", "시작")]), row(1048576, [inline("XFD1048576", "끝")])], "A1")),
        ("과장된범위", "visible", worksheet([row(2, [inline("B2", "유일한 값")])], "A1:XFD1048576"))])
    unsupported = package([("기능", "hidden", worksheet([row(1, [inline("A1", "저장된 값")])], "A1", after='<drawing r:id="drawing1"/>'))])
    unsupported["xl/vbsProject.bin"] = b"SYNTHETIC VBS INVENTORY MARKER; NOT EXECUTABLE"
    unsupported["xl/vbaProject.bin"] = b"SYNTHETIC VBA INVENTORY MARKER; NOT EXECUTABLE"
    unsupported["xl/drawings/drawing1.xml"] = f'{XML}<wsDr xmlns="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"/>'
    unsupported["xl/charts/chart1.xml"] = f'{XML}<chartSpace xmlns="http://schemas.openxmlformats.org/drawingml/2006/chart"/>'
    unsupported["xl/externalLinks/externalLink1.xml"] = f'{XML}<externalLink xmlns="{MAIN}"/>'
    unsupported["xl/worksheets/_rels/sheet1.xml.rels"] = (f'{XML}<Relationships xmlns="{PKG_REL}">'
        f'<Relationship Id="drawing1" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>')
    missing = package([("없음", "visible", worksheet([], "A1"))])
    del missing["xl/worksheets/sheet1.xml"]
    broken = package([("손상", "visible", '<worksheet><sheetData>')])
    entries = package([("제한", "visible", worksheet([row(1, [inline("A1", "작은 파일")])], "A1"))])
    for index in range(20):
        entries[f"extras/part{index:02d}.bin"] = bytes([index])
    large_text = package([("문자열", "visible", worksheet([row(1, [inline("A1", "가" * 8192)])], "A1"))])
    unsafe_relationship = package([("경로", "visible", worksheet([], "A1"))])
    unsafe_relationship["xl/_rels/workbook.xml.rels"] = str(unsafe_relationship["xl/_rels/workbook.xml.rels"]).replace('Target="worksheets/sheet1.xml"', 'Target="../../outside.xml"')
    settlement = package([
        ("Summary", "visible", worksheet([
            row(2, [inline("A2", "Rate adjustment"),
                    '<c r="B2" t="e"><f t="array" ref="B2">SUM(AdjustmentRates)</f><v>#NAME?</v></c>']),
        ], "A2:B2")),
        ("Archive", "hidden", worksheet([
            row(3, [inline("A3", "Travel allowance"),
                    '<c r="B3"><f t="shared" si="0" ref="B3:C3">B4*2</f><v>12</v></c>',
                    '<c r="C3"><f t="shared" si="0"/><v>16</v></c>']),
            row(4, [number("B4", 6), number("C4", 8)]),
        ], "A3:C4")),
    ])
    return {
        "settlement": (settlement, "complete_for_supported_scope", ["hidden_sheet", "shared_formula", "array_formula", "saved_error"]),
        "agent-report": (report_package, "complete_for_supported_scope", ["agent_workflow", "korean", "merges", "visibility", "names", "comments", "hyperlinks", "long_text"]),
        "cell-semantics": (semantics_package, "partial", ["cache_presence", "shared_array_formulas", "errors", "rich_text", "dates_1900"]),
        "date1904": (date_package, "complete_for_supported_scope", ["dates_1904"]),
        "hancell-styles": (style_package, "partial", ["alternate_content", "style_counts", "unnamed_style", "number_format_context", "unsupported_style_extensions"]),
        "agent-tables": (table_package, "complete_for_supported_scope", ["adjacent_tables", "repeated_headers", "totals", "hidden_rows", "conflicting_units", "table_notes"]),
        "sparse-bounds": (sparse_package, "complete_for_supported_scope", ["sparse", "incorrect_dimensions"]),
        "unsupported-features": (unsupported, "partial", ["macros_inventory", "drawings", "charts", "external_links", "hidden_sheet"]),
        "missing-worksheet": (missing, "failed", ["missing_part"]),
        "malformed-xml": (broken, "failed", ["damaged_xml"]),
        "limit-entries": (entries, "partial", ["limit_override_entries", "unsupported_padding_parts"]),
        "limit-text": (large_text, "complete_for_supported_scope", ["limit_override_text"]),
        "unsafe-relationship": (unsafe_relationship, "failed", ["invalid_part_target"]),
    }


def write_zip(path: Path, entries: dict[str, str | bytes], duplicate: bool = False) -> None:
    # ZIP_STORED avoids zlib-version variation. Stable order, metadata, and timestamps
    # make the entire package identity reproducible on supported Python versions.
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_STORED) as archive:
        for name, body in sorted(entries.items()):
            info = zipfile.ZipInfo(name, (2000, 1, 1, 0, 0, 0))
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            archive.writestr(info, body.encode("utf-8") if isinstance(body, str) else body)
        if duplicate:
            import warnings
            with warnings.catch_warnings():
                warnings.simplefilter("ignore", UserWarning)
                info = zipfile.ZipInfo("xl/workbook.xml", (2000, 1, 1, 0, 0, 0))
                info.create_system = 3
                info.external_attr = 0o100644 << 16
                archive.writestr(info, str(entries["xl/workbook.xml"]).encode("utf-8"))


def generate(destination: Path) -> None:
    destination.mkdir(parents=True, exist_ok=True)
    records = []
    examples = fixture_packages()
    examples["duplicate-part"] = (examples["date1904"][0], "failed", ["duplicate_zip_part"])
    for name, (parts, status, features) in sorted(examples.items()):
        path = destination / f"{name}.cell"
        write_zip(path, parts, duplicate=name == "duplicate-part")
        with zipfile.ZipFile(path) as archive:
            expanded = sum(x.file_size for x in archive.infolist())
            entry_count = len(archive.infolist())
        records.append({"id": name, "kind": "synthetic_ooxml", "path": f"fixtures/synthetic/{path.name}",
                        "sha256": hashlib.sha256(path.read_bytes()).hexdigest(), "compressed_bytes": path.stat().st_size,
                        "expanded_bytes": expanded, "zip_entries": entry_count,
                        "producer": "scripts/generate_fixtures.py; not HanCell", "redistribution_status": "project_authored",
                        "expected_support_status": status, "features": features,
                        "expectations": f"fixtures/expected/{name}.json"})
    legacy = destination / "non-ooxml.cell"
    legacy.write_bytes(b"AUTHOR-CREATED UNSUPPORTED INPUT\nHCell Document File V2010 \x00\x01")
    records.append({"id": "non-ooxml", "kind": "synthetic_non_workbook", "path": "fixtures/synthetic/non-ooxml.cell",
                    "sha256": hashlib.sha256(legacy.read_bytes()).hexdigest(), "compressed_bytes": legacy.stat().st_size,
                    "producer": "scripts/generate_fixtures.py; not a genuine legacy file", "redistribution_status": "project_authored",
                    "expected_support_status": "unsupported", "features": ["non_zip_detection"], "expectations": "fixtures/expected/non-ooxml.json"})
    (destination / "manifest.json").write_text(json.dumps({"fixture_manifest_version": "1", "fixtures": records}, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "fixtures" / "synthetic")
    parser.add_argument("--check", action="store_true", help="Compare generated bytes with existing files without changing them")
    arguments = parser.parse_args()
    if arguments.check:
        with tempfile.TemporaryDirectory(prefix="untack-fixtures-") as temporary:
            fresh = Path(temporary)
            generate(fresh)
            for file in sorted(fresh.iterdir()):
                existing = arguments.output / file.name
                if not existing.is_file() or existing.read_bytes() != file.read_bytes():
                    raise SystemExit(f"Fixture differs or is missing: {existing}")
        print("All synthetic fixtures reproduce byte-for-byte.")
    else:
        generate(arguments.output)
        print(f"Generated synthetic fixtures in {arguments.output}")


if __name__ == "__main__":
    main()
