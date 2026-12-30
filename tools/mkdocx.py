# -*- coding: utf-8 -*-
"""Generate a small, valid .docx for the WordCraft StepCore showcase.

Pure stdlib (zipfile). Two pages: page 1 has a title, subtitle, inline
bold/italic and bullets; a page break leads to page 2 (exercises paging with
n/p in the module). Usage: python tools/mkdocx.py out.docx
"""
import sys
import zipfile

CONTENT_TYPES = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
</Types>"""

RELS = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"""

DOC_RELS = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"""

STYLES = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="23"/><w:szCs w:val="23"/></w:rPr></w:rPrDefault>
<w:pPrDefault><w:pPr><w:spacing w:after="140" w:line="276" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>
<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
</w:styles>"""

W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'


def run(text, bold=False, italic=False, sz=None, color=None, mono=False):
    rpr = ""
    if bold:
        rpr += "<w:b/>"
    if italic:
        rpr += "<w:i/>"
    if sz:
        rpr += f'<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/>'
    if color:
        rpr += f'<w:color w:val="{color}"/>'
    if mono:
        rpr += '<w:rFonts w:ascii="JetBrains Mono" w:hAnsi="JetBrains Mono"/>'
    if rpr:
        rpr = f"<w:rPr>{rpr}</w:rPr>"
    return f'<w:r>{rpr}<w:t xml:space="preserve">{text}</w:t></w:r>'


def para(*runs, before=None, after=None, align=None, indent=None, border=False):
    ppr = ""
    if before is not None or after is not None:
        a = f' w:after="{after}"' if after is not None else ""
        b = f' w:before="{before}"' if before is not None else ""
        ppr += f"<w:spacing{b}{a}/>"
    if align:
        ppr += f'<w:jc w:val="{align}"/>'
    if indent:
        ppr += f'<w:ind w:left="{indent}"/>'
    if border:
        ppr += (
            "<w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"4\" "
            'w:color="2B579A"/></w:pBdr>'
        )
    if ppr:
        ppr = f"<w:pPr>{ppr}</w:pPr>"
    return f"<w:p>{ppr}{''.join(runs)}</w:p>"


body = []
body.append(para(run("StepCore × WordCraft", bold=True, sz=52, color="1F3864"), after=60, border=True))
body.append(para(run("A real word processor as a portable StepCore module", italic=True, sz=26, color="595959"), after=220))
body.append(para(
    run("This page was read from a .docx by "),
    run("WordCraft", bold=True),
    run("'s own engine — "),
    run("wordcraft-docx", mono=True),
    run(" → "),
    run("wordcraft-layout", mono=True),
    run(" → "),
    run("vello_cpu", mono=True),
    run(" — and drawn through StepCore's gfx2d: no browser, no JavaScript, no imports.", ),
))
body.append(para(
    run("Everything below is rendered by one 21 MB wasm module driven by step(): "
        "the host only supplies a framebuffer and the document bytes.", ),
))
body.append(para(run("What is inside", bold=True, sz=30, color="1F3864"), before=160, after=80))
for t in [
    "docx import: paragraphs, runs, bold/italic, colours, fonts, tracked changes;",
    "layout: line breaking, shaping (harfrust), page geometry, headers and footers;",
    "raster: vello_cpu at 8.3 MP/s here, sent to gfx2d as ≤800 KB texture tiles;",
    "input: n / p switch pages, q quits — plain IN_KEY events.",
]:
    body.append(para(run("•  "), run("  " + t), indent=360, after=60))
body.append(para(
    run("Page 1 of 2. Press "),
    run("n", mono=True, bold=True),
    run(" for the next page.", italic=True),
    before=160,
))
# page break
body.append('<w:p><w:r><w:br w:type="page"/></w:r></w:p>')
body.append(para(run("Second page", bold=True, sz=44, color="1F3864"), after=60, border=True))
body.append(para(
    run("This is page 2. Same document, same module; the engine laid out two pages "
        "from the same .docx and the module keeps both in memory.", ),
))
body.append(para(
    run("A StepCore module carries its own code and data: here that includes the "
        "entire text layout and CPU rasteriser. A 32-bit C host — the Windows 98 "
        "one — gets the very same bytes.", ),
))
body.append(para(
    run("Press "),
    run("p", mono=True, bold=True),
    run(" to go back, "),
    run("q", mono=True, bold=True),
    run(" to quit.", italic=True),
))

DOC = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
    f"<w:document {W}><w:body>"
    + "".join(body)
    + '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/>'
    '<w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
    'w:header="851" w:footer="992" w:gutter="0"/></w:sectPr>'
    "</w:body></w:document>"
)

out = sys.argv[1] if len(sys.argv) > 1 else "wordcraft-demo.docx"
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    z.writestr("[Content_Types].xml", CONTENT_TYPES)
    z.writestr("_rels/.rels", RELS)
    z.writestr("word/document.xml", DOC)
    z.writestr("word/styles.xml", STYLES)
    z.writestr("word/_rels/document.xml.rels", DOC_RELS)
print("wrote", out)
