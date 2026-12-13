"""A real, macro-free workbook for Quick Look. Only creates a new test file."""
from pathlib import Path
from sys import argv
from zipfile import ZipFile, ZIP_DEFLATED

package = "http://schemas.openxmlformats.org/package/2006"
office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
sheet = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
mime = "application/vnd.openxmlformats-officedocument.spreadsheetml"

# Keep the default Windows capture fixture unchanged. The Linux layout
# probe also needs a real workbook whose tabs cannot fit in one row.
layout = argv[2:] == ["--layout"]
names = [f"Ведомость конструкций {i}" for i in range(1, 13)] if layout else ["РД"]
ids = range(1, len(names) + 1)
types = "\n".join(f'<Override PartName="/xl/worksheets/sheet{i}.xml" ContentType="{mime}.worksheet+xml"/>' for i in ids)
tabs = "".join(f'<sheet name="{names[i-1]}" sheetId="{i}" r:id="rId{i}"/>' for i in ids)
links = "\n".join(f'<Relationship Id="rId{i}" Type="{office}/worksheet" Target="worksheets/sheet{i}.xml"/>' for i in ids)

with ZipFile(Path(argv[1]), "x", ZIP_DEFLATED) as archive:
    archive.writestr("[Content_Types].xml", f"""<Types xmlns="{package}/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/xl/workbook.xml" ContentType="{mime}.sheet.main+xml"/>
{types}
</Types>""")
    archive.writestr("_rels/.rels", f"""<Relationships xmlns="{package}/relationships">
<Relationship Id="rId1" Type="{office}/officeDocument" Target="xl/workbook.xml"/>
</Relationships>""")
    archive.writestr("xl/workbook.xml", f"""<workbook xmlns="{sheet}" xmlns:r="{office}">
<sheets>{tabs}</sheets></workbook>""")
    archive.writestr("xl/_rels/workbook.xml.rels", f"""<Relationships xmlns="{package}/relationships">
{links}
</Relationships>""")
    for i in ids:
        if layout and i == 10:
            archive.writestr(f"xl/worksheets/sheet{i}.xml", f'<worksheet xmlns="{sheet}"><sheetData/></worksheet>')
            continue
        tiny = '<c r="C1"><v>4.75E-13</v></c><c r="D1"><v>-3.125E-14</v></c>' if layout and i == 12 else ""
        archive.writestr(f"xl/worksheets/sheet{i}.xml", f"""<worksheet xmlns="{sheet}">
<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Проверка</t></is></c>
<c r="B1"><v>{i if layout else 114}</v></c>{tiny}</row></sheetData></worksheet>""")
