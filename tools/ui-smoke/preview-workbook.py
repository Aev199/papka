"""A real, macro-free workbook for Quick Look. Only creates a new test file."""
from pathlib import Path
from sys import argv
from zipfile import ZipFile, ZIP_DEFLATED

package = "http://schemas.openxmlformats.org/package/2006"
office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
sheet = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
mime = "application/vnd.openxmlformats-officedocument.spreadsheetml"

with ZipFile(Path(argv[1]), "x", ZIP_DEFLATED) as archive:
    archive.writestr("[Content_Types].xml", f"""<Types xmlns="{package}/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/xl/workbook.xml" ContentType="{mime}.sheet.main+xml"/>
<Override PartName="/xl/worksheets/sheet1.xml" ContentType="{mime}.worksheet+xml"/>
</Types>""")
    archive.writestr("_rels/.rels", f"""<Relationships xmlns="{package}/relationships">
<Relationship Id="rId1" Type="{office}/officeDocument" Target="xl/workbook.xml"/>
</Relationships>""")
    archive.writestr("xl/workbook.xml", f"""<workbook xmlns="{sheet}" xmlns:r="{office}">
<sheets><sheet name="РД" sheetId="1" r:id="rId1"/></sheets></workbook>""")
    archive.writestr("xl/_rels/workbook.xml.rels", f"""<Relationships xmlns="{package}/relationships">
<Relationship Id="rId1" Type="{office}/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>""")
    archive.writestr("xl/worksheets/sheet1.xml", f"""<worksheet xmlns="{sheet}">
<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Проверка</t></is></c>
<c r="B1"><v>114</v></c></row></sheetData></worksheet>""")
