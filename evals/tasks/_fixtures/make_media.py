#!/usr/bin/env python3
"""Small Office, PDF and notebook files for eval tasks, written from text in the task
scripts (our own content, no templates from elsewhere). Deterministic: the same input gives
the same bytes, so committed samples can be rebuilt and compared.

    from make_media import docx, xlsx, pptx, pdf, notebook
"""

import json
import zipfile
from xml.sax.saxutils import escape

STAMP = (1980, 1, 1, 0, 0, 0)
RELS_NS = "http://schemas.openxmlformats.org/package/2006/relationships"
DOC_REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
HEAD = '<?xml version="1.0" encoding="UTF-8"?>'


def _zip(path, parts):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, text in parts:
            info = zipfile.ZipInfo(name, STAMP)
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, text)


def _types(overrides, extra_defaults=""):
    o = "".join(f'<Override PartName="{p}" ContentType="{t}"/>' for p, t in overrides)
    return (HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            '<Default Extension="xml" ContentType="application/xml"/>' + extra_defaults + o + "</Types>")


def _rels(items):
    r = "".join(f'<Relationship Id="{i}" Type="{DOC_REL}/{t}" Target="{target}"/>' for i, t, target in items)
    return HEAD + f'<Relationships xmlns="{RELS_NS}">{r}</Relationships>'


def docx(path, blocks):
    """blocks: ("title"|"h1"|"h2"|"p"|"li", text) or ("table", [[cell, ...], ...])."""
    style = {"title": "Title", "h1": "Heading1", "h2": "Heading2"}
    body = []
    for kind, value in blocks:
        if kind == "table":
            rows = "".join("<w:tr>" + "".join(
                f'<w:tc><w:p><w:r><w:t xml:space="preserve">{escape(str(c))}</w:t></w:r></w:p></w:tc>'
                for c in row) + "</w:tr>" for row in value)
            body.append(f"<w:tbl>{rows}</w:tbl>")
            continue
        ppr = ""
        if kind in style:
            ppr = f'<w:pPr><w:pStyle w:val="{style[kind]}"/></w:pPr>'
        elif kind == "li":
            ppr = '<w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>'
        body.append(f'<w:p>{ppr}<w:r><w:t xml:space="preserve">{escape(value)}</w:t></w:r></w:p>')
    doc = (HEAD + '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
           f'xmlns:r="{DOC_REL}"><w:body>' + "".join(body) + "</w:body></w:document>")
    _zip(path, [
        ("[Content_Types].xml", _types([("/word/document.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml")])),
        ("_rels/.rels", _rels([("rId1", "officeDocument", "word/document.xml")])),
        ("word/document.xml", doc),
    ])


def _col(n):
    s = ""
    while True:
        s = chr(65 + n % 26) + s
        n = n // 26 - 1
        if n < 0:
            return s


def xlsx(path, sheets):
    """sheets: [(name, [[cell, ...], ...])]; numbers stay numbers, the rest is text."""
    parts, wb, rels, over = [], [], [], [("/xl/workbook.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml")]
    for i, (name, rows) in enumerate(sheets, start=1):
        xml_rows = []
        for r, row in enumerate(rows, start=1):
            cells = []
            for c, v in enumerate(row):
                ref = f"{_col(c)}{r}"
                if isinstance(v, bool):
                    cells.append(f'<c r="{ref}" t="b"><v>{int(v)}</v></c>')
                elif isinstance(v, (int, float)):
                    cells.append(f'<c r="{ref}"><v>{v}</v></c>')
                else:
                    cells.append(f'<c r="{ref}" t="inlineStr"><is><t>{escape(str(v))}</t></is></c>')
            xml_rows.append(f'<row r="{r}">' + "".join(cells) + "</row>")
        parts.append((f"xl/worksheets/sheet{i}.xml", HEAD + '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>' + "".join(xml_rows) + "</sheetData></worksheet>"))
        wb.append(f'<sheet name="{escape(name)}" sheetId="{i}" r:id="rId{i}"/>')
        rels.append((f"rId{i}", "worksheet", f"worksheets/sheet{i}.xml"))
        over.append((f"/xl/worksheets/sheet{i}.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"))
    _zip(path, [
        ("[Content_Types].xml", _types(over)),
        ("_rels/.rels", _rels([("rId1", "officeDocument", "xl/workbook.xml")])),
        ("xl/workbook.xml", HEAD + f'<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{DOC_REL}"><sheets>' + "".join(wb) + "</sheets></workbook>"),
        ("xl/_rels/workbook.xml.rels", _rels(rels)),
    ] + parts)


def pptx(path, slides):
    """slides: [([text, ...], notes or None)]."""
    ns = ('xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" '
          'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
          f'xmlns:r="{DOC_REL}"')
    def tree(texts):
        return "".join(f"<p:sp><p:txBody><a:p><a:r><a:t>{escape(t)}</a:t></a:r></a:p></p:txBody></p:sp>" for t in texts)
    parts, ids, rels = [], [], []
    for i, (texts, notes) in enumerate(slides, start=1):
        parts.append((f"ppt/slides/slide{i}.xml", HEAD + f"<p:sld {ns}><p:cSld><p:spTree>{tree(texts)}</p:spTree></p:cSld></p:sld>"))
        ids.append(f'<p:sldId id="{255 + i}" r:id="rId{i}"/>')
        rels.append((f"rId{i}", "slide", f"slides/slide{i}.xml"))
        if notes:
            parts.append((f"ppt/notesSlides/notesSlide{i}.xml", HEAD + f"<p:notes {ns}><p:cSld><p:spTree>{tree([notes])}</p:spTree></p:cSld></p:notes>"))
            parts.append((f"ppt/slides/_rels/slide{i}.xml.rels", _rels([("rId1", "notesSlide", f"../notesSlides/notesSlide{i}.xml")])))
    _zip(path, [
        ("[Content_Types].xml", _types([])),
        ("ppt/presentation.xml", HEAD + f"<p:presentation {ns}><p:sldIdLst>" + "".join(ids) + "</p:sldIdLst></p:presentation>"),
        ("ppt/_rels/presentation.xml.rels", _rels(rels)),
    ] + parts)


def pdf(path, pages):
    """pages: [[line, ...]] of plain ASCII text, Helvetica 11pt."""
    objs = []
    kids = []
    font_id = 3
    objs.append(None)  # 1 catalog
    objs.append(None)  # 2 pages
    objs.append(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    for lines in pages:
        text = "BT /F1 11 Tf 14 TL 56 780 Td " + " ".join(
            "(" + l.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)") + ") '" for l in lines) + " ET"
        stream = text.encode("latin-1")
        objs.append(b"<< /Length %d >>\nstream\n" % len(stream) + stream + b"\nendstream")
        content_id = len(objs)
        objs.append(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 %d 0 R >> >> /Contents %d 0 R >>" % (font_id, content_id))
        kids.append(len(objs))
    objs[0] = b"<< /Type /Catalog /Pages 2 0 R >>"
    objs[1] = b"<< /Type /Pages /Kids [" + b" ".join(b"%d 0 R" % k for k in kids) + b"] /Count %d >>" % len(kids)
    out = bytearray(b"%PDF-1.4\n")
    offsets = []
    for i, body in enumerate(objs, start=1):
        offsets.append(len(out))
        out += b"%d 0 obj\n" % i + body + b"\nendobj\n"
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1)
    for off in offsets:
        out += b"%010d 00000 n \n" % off
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objs) + 1, xref)
    with open(path, "wb") as f:
        f.write(out)


def notebook(path, cells):
    """cells: ("md", text) or ("code", source, outputs) with outputs as nbformat dicts."""
    out = []
    n = 0
    for cell in cells:
        if cell[0] == "md":
            out.append({"cell_type": "markdown", "metadata": {}, "source": cell[1].splitlines(True)})
        else:
            n += 1
            out.append({"cell_type": "code", "execution_count": n, "metadata": {},
                        "outputs": cell[2], "source": cell[1].splitlines(True)})
    nb = {"cells": out, "metadata": {"kernelspec": {"name": "python3", "display_name": "Python 3", "language": "python"}},
          "nbformat": 4, "nbformat_minor": 5}
    with open(path, "w", encoding="utf-8") as f:
        json.dump(nb, f, indent=1)
        f.write("\n")
