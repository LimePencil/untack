#!/usr/bin/env python3
"""Add one chart with saved values to the public settlement fixture."""

from argparse import ArgumentParser
from pathlib import Path
from zipfile import ZipFile, ZipInfo


REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PACKAGE_REL = "http://schemas.openxmlformats.org/package/2006/relationships"
DRAWING = "http://schemas.openxmlformats.org/drawingml/2006"


def relationship(name: str, target: str) -> str:
    return (
        f'<Relationships xmlns="{PACKAGE_REL}">'
        f'<Relationship Id="{name}" Type="{REL}/{name}" Target="{target}"/>'
        "</Relationships>"
    )


def create(output: Path) -> None:
    source = Path(__file__).resolve().parents[4] / "fixtures/synthetic/settlement.cell"
    parts = {
        "xl/worksheets/_rels/sheet1.xml.rels": relationship("drawing", "../drawings/drawing1.xml"),
        "xl/drawings/_rels/drawing1.xml.rels": relationship("chart", "../charts/chart1.xml"),
        "xl/drawings/drawing1.xml": f"""
<xdr:wsDr xmlns:xdr="{DRAWING}/spreadsheetDrawing" xmlns:a="{DRAWING}/main"
          xmlns:c="{DRAWING}/chart" xmlns:r="{REL}">
  <xdr:twoCellAnchor>
    <xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from>
    <xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>
    <xdr:graphicFrame>
      <xdr:nvGraphicFramePr><xdr:cNvPr id="1" name="Travel allowance"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr>
      <xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm>
      <a:graphic><a:graphicData uri="{DRAWING}/chart"><c:chart r:id="chart"/></a:graphicData></a:graphic>
    </xdr:graphicFrame>
    <xdr:clientData/>
  </xdr:twoCellAnchor>
</xdr:wsDr>""",
        "xl/charts/chart1.xml": f"""
<chartSpace xmlns="{DRAWING}/chart" xmlns:a="{DRAWING}/main">
  <chart>
    <title><tx><rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Travel allowance</a:t></a:r></a:p></rich></tx></title>
    <plotArea><pieChart><ser><idx val="0"/><order val="0"/>
      <tx><v>Saved totals</v></tx>
      <cat><strLit><ptCount val="2"/><pt idx="0"><v>Q1</v></pt><pt idx="1"><v>Q2</v></pt></strLit></cat>
      <val><numRef><f>Archive!$B$3:$C$3</f><numCache><formatCode>General</formatCode><ptCount val="2"/>
        <pt idx="0"><v>12</v></pt><pt idx="1"><v>16</v></pt>
      </numCache></numRef></val>
    </ser></pieChart></plotArea>
  </chart>
</chartSpace>""",
    }
    content_types = (
        '<Override PartName="/xl/drawings/drawing1.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/>'
        '<Override PartName="/xl/charts/chart1.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/>'
    )
    insertions = {
        "[Content_Types].xml": ("</Types>", content_types),
        "xl/worksheets/sheet1.xml": ("</worksheet>", '<drawing r:id="drawing"/>'),
    }
    with ZipFile(source) as workbook, ZipFile(output, "x") as fixture:
        for entry in workbook.infolist():
            data = workbook.read(entry)
            if entry.filename in insertions:
                closing, content = insertions[entry.filename]
                before, after = data.decode("utf-8").split(closing)
                data = (before + content + closing + after).encode("utf-8")
            fixture.writestr(entry, data)
        for name, contents in parts.items():
            fixture.writestr(ZipInfo(name), contents.strip())


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="Path for a new workbook in the run's scratch directory")
    create(parser.parse_args().output)
