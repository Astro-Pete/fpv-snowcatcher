#!/usr/bin/env python3
# ==================================================
# File: generate_user_guide_pdf.py
# Description: Generate the FPV_Snowcatcher user-guide PDF from its Markdown and screenshots
# Created: 2026-12-11 15:10 (UTC)
# Last modified: 2026-12-11 15:30 (UTC)
# Change log:
#   2026-12-11 15:30 - Headings start a new page when too little room is left under them
#   2026-12-11 15:10 - Adapted from the ESIG Opcode Analyser guide generator: FPV_Snowcatcher names, Version 0.1,
#                      cover icon from assets/icon-2048.png, clickable [text](url) links
# ==================================================
"""
Generate User Guide PDF from User Guide.md using reportlab.
"""

import re
from pathlib import Path

from reportlab.lib.pagesizes import A4
from reportlab.lib.units import mm
from reportlab.lib.styles import getSampleStyleSheet, ParagraphStyle
from reportlab.lib.colors import HexColor, black, white
from reportlab.platypus import (
    SimpleDocTemplate, Paragraph, Spacer, Image, Table, TableStyle,
    HRFlowable, PageBreak, KeepTogether, CondPageBreak
)
from reportlab.lib.enums import TA_LEFT, TA_CENTER, TA_RIGHT

# ---------------------------------------------------------------------------
# Paths
# ---------------------------------------------------------------------------
BASE = Path(__file__).resolve().parents[1]
MD_PATH = BASE / "FPV_Snowcatcher User Guide.md"
ASSETS = BASE / "assets"
VERSION = "0.3"
OUT_PDF = BASE / f"FPV_Snowcatcher V{VERSION} User Guide.pdf"
OUT_PDF.parent.mkdir(parents=True, exist_ok=True)

# ---------------------------------------------------------------------------
# Colour palette
# ---------------------------------------------------------------------------
C_BG       = HexColor("#1e1e2e")   # dark background (not used in body but for title)
C_ACCENT   = HexColor("#1a5fa8")   # dark blue (H1 / cover title)
C_HEAD1    = HexColor("#1a3a6b")   # dark blue
C_HEAD2    = HexColor("#1a5fa8")   # dark blue (main sections)
C_HEAD3    = HexColor("#c45f00")   # orange (subsections)
C_CODE_BG  = HexColor("#f0f2f5")   # light grey code background
C_TABLE_H  = HexColor("#1a5fa8")   # dark blue table header
C_TABLE_R  = HexColor("#f7f8fa")   # very light row
C_TABLE_R2 = HexColor("#eef1f6")   # slightly darker alternating row
C_TEXT     = HexColor("#1a1a1a")   # near-black body text
C_RULE     = HexColor("#b0b8c8")   # light rule
C_CAPTION  = HexColor("#5a6a80")   # muted caption

# ---------------------------------------------------------------------------
# Styles
# ---------------------------------------------------------------------------
W, H = A4
MARGIN = 20 * mm

styles = getSampleStyleSheet()

def make_style(name, **kw):
    return ParagraphStyle(name, **kw)

S_NORMAL = make_style("fpv_normal",
    fontName="Helvetica", fontSize=9, leading=13,
    textColor=C_TEXT, spaceAfter=4)

S_H1 = make_style("fpv_h1",
    fontName="Helvetica-Bold", fontSize=16, leading=20, keepWithNext=True,
    textColor=C_ACCENT, spaceBefore=14, spaceAfter=6)

S_H2 = make_style("fpv_h2",
    fontName="Helvetica-Bold", fontSize=12, leading=16, keepWithNext=True,
    textColor=C_HEAD2, spaceBefore=10, spaceAfter=4)

S_H3 = make_style("fpv_h3",
    fontName="Helvetica-Bold", fontSize=10, leading=13, keepWithNext=True,
    textColor=C_HEAD3, spaceBefore=8, spaceAfter=3)

S_H4 = make_style("fpv_h4",
    fontName="Helvetica-BoldOblique", fontSize=9.5, leading=12, keepWithNext=True,
    textColor=C_HEAD3, spaceBefore=6, spaceAfter=2)

S_CODE = make_style("fpv_code",
    fontName="Courier", fontSize=8, leading=11,
    textColor=HexColor("#1a1a1a"), spaceAfter=4,
    backColor=C_CODE_BG, leftIndent=6, rightIndent=6,
    borderPad=4)

S_QUOTE = make_style("fpv_quote",
    fontName="Helvetica-Oblique", fontSize=8.5, leading=12,
    textColor=HexColor("#4a4a8a"), leftIndent=12,
    spaceAfter=4)

S_BULLET = make_style("fpv_bullet",
    fontName="Helvetica", fontSize=9, leading=13,
    textColor=C_TEXT, leftIndent=16, firstLineIndent=0, spaceAfter=2,
    bulletIndent=3, bulletFontName="Helvetica")

S_NUMBERED = make_style("fpv_numbered",
    fontName="Helvetica", fontSize=9, leading=13,
    textColor=C_TEXT, leftIndent=18, firstLineIndent=-18, spaceAfter=3)

S_TABLE_HEADER = make_style("fpv_table_header",
    fontName="Helvetica-Bold", fontSize=8, leading=10, textColor=white)

S_TABLE_CELL = make_style("fpv_table_cell",
    fontName="Helvetica", fontSize=8, leading=10, textColor=C_TEXT)

S_CAPTION = make_style("fpv_caption",
    fontName="Helvetica-Oblique", fontSize=8, leading=10,
    textColor=C_CAPTION, alignment=TA_CENTER, spaceAfter=6)

S_TITLE = make_style("fpv_title",
    fontName="Helvetica-Bold", fontSize=28, leading=34,
    textColor=C_ACCENT, alignment=TA_CENTER, spaceAfter=4)

S_SUBTITLE = make_style("fpv_subtitle",
    fontName="Helvetica", fontSize=12, leading=16,
    textColor=C_CAPTION, alignment=TA_CENTER, spaceAfter=16)

# ---------------------------------------------------------------------------
# Header / Footer canvas callback
# ---------------------------------------------------------------------------
def add_header_footer(canvas, doc):
    canvas.saveState()
    page = doc.page
    # Header rule
    canvas.setStrokeColor(C_RULE)
    canvas.setLineWidth(0.5)
    canvas.line(MARGIN, H - 14*mm, W - MARGIN, H - 14*mm)
    canvas.setFont("Helvetica", 7)
    canvas.setFillColor(C_CAPTION)
    canvas.drawString(MARGIN, H - 12*mm, "FPV_Snowcatcher — User Guide")
    canvas.drawRightString(W - MARGIN, H - 12*mm, f"Version {VERSION}")
    # Footer rule
    canvas.line(MARGIN, 12*mm, W - MARGIN, 12*mm)
    canvas.drawCentredString(W / 2, 8*mm, f"Page {page}")
    canvas.restoreState()

# ---------------------------------------------------------------------------
# Image helper
# ---------------------------------------------------------------------------
USABLE_W = W - 2 * MARGIN

def make_image(rel_path: str, caption=None):
    """Return [Image, (optional) Paragraph caption] or [] if file missing."""
    # rel_path is relative to BASE
    full = BASE / rel_path
    if not full.exists():
        # Try just the filename in assets
        full = ASSETS / Path(rel_path).name
    if not full.exists():
        return []

    from PIL import Image as PILImage
    with PILImage.open(full) as im:
        iw, ih = im.size

    # Scale to fit page width (max) but never upscale
    scale = min(USABLE_W / iw, 1.0)
    disp_w = iw * scale
    disp_h = ih * scale
    # Cap height at ~120mm so images don't dominate
    max_h = 110 * mm
    if disp_h > max_h:
        scale2 = max_h / disp_h
        disp_w *= scale2
        disp_h = max_h

    items = [Image(str(full), width=disp_w, height=disp_h)]
    if caption:
        items.append(Paragraph(caption, S_CAPTION))
    return items

# ---------------------------------------------------------------------------
# Table helper
# ---------------------------------------------------------------------------
def make_table(headers, rows):
    """Build a styled Table from header list and list-of-lists rows."""
    col_count = len(headers)
    usable = USABLE_W - 2  # slight inset
    col_w = usable / col_count

    data = [
        [Paragraph(md_inline(str(value)), S_TABLE_HEADER) for value in headers],
        *[[Paragraph(md_inline(str(value)), S_TABLE_CELL) for value in row] for row in rows],
    ]
    t = Table(data, colWidths=[col_w] * col_count, repeatRows=1)
    style = TableStyle([
        ("BACKGROUND",  (0, 0), (-1, 0),  C_TABLE_H),
        ("TEXTCOLOR",   (0, 0), (-1, 0),  white),
        ("FONTNAME",    (0, 0), (-1, 0),  "Helvetica-Bold"),
        ("FONTSIZE",    (0, 0), (-1, 0),  8),
        ("BOTTOMPADDING", (0, 0), (-1, 0), 4),
        ("TOPPADDING",    (0, 0), (-1, 0), 4),
        ("FONTNAME",    (0, 1), (-1, -1), "Helvetica"),
        ("FONTSIZE",    (0, 1), (-1, -1), 8),
        ("TEXTCOLOR",   (0, 1), (-1, -1), C_TEXT),
        ("BOTTOMPADDING", (0, 1), (-1, -1), 3),
        ("TOPPADDING",    (0, 1), (-1, -1), 3),
        ("ROWBACKGROUNDS", (0, 1), (-1, -1), [C_TABLE_R, C_TABLE_R2]),
        ("GRID",        (0, 0), (-1, -1), 0.3, C_RULE),
        ("ALIGN",       (0, 0), (-1, -1), "LEFT"),
        ("VALIGN",      (0, 0), (-1, -1), "TOP"),
        ("WORDWRAP",    (0, 0), (-1, -1), True),
    ])
    t.setStyle(style)
    return t

# ---------------------------------------------------------------------------
# Markdown → Flowables parser
# ---------------------------------------------------------------------------
# Image references in the MD look like: ![Caption](path/to/image.png)
RE_IMG = re.compile(r'!\[([^\]]*)\]\(([^)]+)\)')
# Inline code
RE_CODE_INLINE = re.compile(r'`([^`]+)`')
# Bold
RE_BOLD = re.compile(r'\*\*(.+?)\*\*')
# Bold+italic / italic
RE_ITALIC = re.compile(r'\*(.+?)\*')
# Links: [text](https://...)
RE_LINK = re.compile(r'\[([^\]]+)\]\((https?://[^)\s]+)\)')

def md_inline(text: str) -> str:
    """Convert inline markdown to ReportLab XML."""
    # Escape XML first (except we'll add tags back)
    text = text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
    # Links → clickable, blue and underlined
    text = RE_LINK.sub(lambda m: f'<link href="{m.group(2)}" color="#1a5fa8"><u>{m.group(1)}</u></link>', text)
    # Inline code → Courier font
    text = RE_CODE_INLINE.sub(lambda m: f'<font face="Courier" size="8">{m.group(1)}</font>', text)
    # Bold
    text = RE_BOLD.sub(lambda m: f'<b>{m.group(1)}</b>', text)
    # Italic (only single *, after bold done)
    text = RE_ITALIC.sub(lambda m: f'<i>{m.group(1)}</i>', text)
    return text


def parse_md(md_text: str):
    """Convert markdown text to a list of ReportLab flowables."""
    flowables = []
    lines = md_text.splitlines()
    i = 0
    in_code_block = False
    code_lines = []
    in_table = False
    table_headers = []
    table_rows = []

    def flush_table():
        nonlocal in_table, table_headers, table_rows
        if table_headers:
            flowables.append(Spacer(1, 3))
            table = make_table(table_headers, table_rows)
            _, table_height = table.wrap(USABLE_W, 1000 * mm)
            if table_height <= 150 and flowables and isinstance(flowables[-2], Paragraph):
                lead = flowables.pop()
                flowables.pop()  # spacer immediately before the table
                flowables.append(KeepTogether([lead, table]))
            else:
                flowables.append(KeepTogether([table]) if table_height <= 150 else table)
            flowables.append(Spacer(1, 6))
        in_table = False
        table_headers = []
        table_rows = []

    while i < len(lines):
        line = lines[i]
        stripped = line.strip()

        # ---- code fence ----
        if stripped.startswith("```"):
            if in_code_block:
                # close
                code_text = "\n".join(code_lines)
                # wrap in pre-formatted paragraph
                safe = code_text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
                flowables.append(Paragraph(safe.replace("\n", "<br/>"), S_CODE))
                flowables.append(Spacer(1, 4))
                code_lines = []
                in_code_block = False
            else:
                if in_table:
                    flush_table()
                in_code_block = True
            i += 1
            continue

        if in_code_block:
            code_lines.append(line)
            i += 1
            continue

        # ---- horizontal rule ----
        if stripped in ("---", "***", "___"):
            if in_table:
                flush_table()
            i += 1
            continue

        # ---- image ----
        img_match = RE_IMG.match(stripped)
        if img_match:
            if in_table:
                flush_table()
            caption, rel_path = img_match.group(1), img_match.group(2)
            flowables.extend(make_image(rel_path, caption or None))
            i += 1
            continue

        # ---- headings ----
        if stripped.startswith("#### "):
            if in_table:
                flush_table()
            flowables.append(CondPageBreak(20 * mm))  # no heading stranded at a page bottom
            flowables.append(Paragraph(md_inline(stripped[5:]), S_H4))
            i += 1
            continue

        if stripped.startswith("### "):
            if in_table:
                flush_table()
            flowables.append(CondPageBreak(30 * mm))  # no heading stranded at a page bottom
            heading = Paragraph(md_inline(stripped[4:]), S_H3)
            next_line = i + 1
            while next_line < len(lines) and not lines[next_line].strip():
                next_line += 1
            next_image = RE_IMG.match(lines[next_line].strip()) if next_line < len(lines) else None
            if next_image:
                flowables.append(KeepTogether([heading] + make_image(next_image.group(2), next_image.group(1) or None)))
                i = next_line + 1
                continue
            if next_line < len(lines) and lines[next_line].strip().startswith("|"):
                rows = []
                while next_line < len(lines) and lines[next_line].strip().startswith("|"):
                    cells = [cell.strip() for cell in lines[next_line].strip().strip("|").split("|")]
                    if not all(re.match(r'^[-: ]+$', cell) for cell in cells):
                        rows.append(cells)
                    next_line += 1
                if rows:
                    table = make_table(rows[0], rows[1:])
                    _, table_height = table.wrap(USABLE_W, 1000 * mm)
                    if table_height <= 150:
                        flowables.append(KeepTogether([heading, Spacer(1, 3), table]))
                        i = next_line
                        continue
                    # A long table splits across pages; keep its heading with the first rows.
                    flowables.append(CondPageBreak(45 * mm))
            flowables.append(heading)
            i += 1
            continue
        if stripped.startswith("## "):
            if in_table:
                flush_table()
            flowables.append(CondPageBreak(40 * mm))  # no heading stranded at a page bottom
            heading = Paragraph(md_inline(stripped[3:]), S_H2)
            next_line = i + 1
            while next_line < len(lines) and not lines[next_line].strip():
                next_line += 1
            next_image = RE_IMG.match(lines[next_line].strip()) if next_line < len(lines) else None
            if next_image:
                flowables.append(KeepTogether([heading] + make_image(next_image.group(2), next_image.group(1) or None)))
                i = next_line + 1
                continue
            flowables.append(heading)
            i += 1
            continue
        if stripped.startswith("# "):
            if in_table:
                flush_table()
            flowables.append(Paragraph(md_inline(stripped[2:]), S_H1))
            i += 1
            continue

        # ---- blockquote ----
        if stripped.startswith("> "):
            if in_table:
                flush_table()
            flowables.append(Paragraph(md_inline(stripped[2:]), S_QUOTE))
            i += 1
            continue

        # ---- bullet list ----
        if stripped.startswith("- ") or stripped.startswith("* "):
            if in_table:
                flush_table()
            flowables.append(Paragraph(md_inline(stripped[2:]), S_BULLET, bulletText="•"))
            i += 1
            continue

        numbered = re.match(r'^(\d+)\.\s+(.*)$', stripped)
        if numbered:
            if in_table:
                flush_table()
            flowables.append(Paragraph(md_inline(stripped), S_NUMBERED))
            i += 1
            continue

        # ---- table ----
        if stripped.startswith("|"):
            cells = [c.strip() for c in stripped.strip("|").split("|")]
            if not in_table:
                # first row = headers
                table_headers = cells
                in_table = True
                table_rows = []
                i += 1
                # skip separator row
                if i < len(lines) and re.match(r'^\|[-| :]+\|$', lines[i].strip()):
                    i += 1
                continue
            else:
                # data row — skip separator rows
                if all(re.match(r'^[-: ]+$', c) for c in cells):
                    i += 1
                    continue
                table_rows.append(cells)
                i += 1
                continue
        else:
            if in_table:
                flush_table()

        # ---- blank line ----
        if not stripped:
            flowables.append(Spacer(1, 5))
            i += 1
            continue

        # ---- normal paragraph ----
        flowables.append(Paragraph(md_inline(stripped), S_NORMAL))
        i += 1

    if in_table:
        flush_table()
    if in_code_block and code_lines:
        safe = "\n".join(code_lines).replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
        flowables.append(Paragraph(safe.replace("\n", "<br/>"), S_CODE))

    return flowables


# ---------------------------------------------------------------------------
# Cover page
# ---------------------------------------------------------------------------
def cover_page():
    items = []
    items.append(Spacer(1, 18*mm))
    items.append(Paragraph("FPV_Snowcatcher", S_TITLE))
    items.append(Paragraph(f"User Guide — Version {VERSION}", S_SUBTITLE))
    items.append(Spacer(1, 5*mm))
    # The cover icon: the app's icon at print size (scripts/make-icon.py).
    icon_path = BASE.parent.parent / "assets" / "icon-2048.png"
    if icon_path.exists():
        from PIL import Image as PILImage
        with PILImage.open(icon_path) as icon:
            iw, ih = icon.size
        side = 85 * mm
        scale = min(side / iw, side / ih)
        items.append(Image(str(icon_path), width=iw * scale, height=ih * scale,
                           hAlign="CENTER"))
    items.append(Spacer(1, 12*mm))

    items.append(Spacer(1, 10*mm))
    items.append(HRFlowable(width="100%", thickness=0.5, color=C_RULE))
    items.append(Spacer(1, 6*mm))
    items.append(Paragraph(
        "Analog 5.8 GHz FPV video on a Mac or Windows PC, from a USB Wi-Fi adapter used as a radio receiver: "
        "live, full screen and low latency, with a built-in DVR.",
        make_style("fpv_cover_body",
            fontName="Helvetica", fontSize=10, leading=15,
            textColor=C_CAPTION, alignment=TA_CENTER)))
    items.append(PageBreak())
    return items


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------
def build():
    md_text = MD_PATH.read_text(encoding="utf-8")

    # Strip the source metadata comment and title block — the PDF cover supplies both.
    lines = md_text.splitlines()
    if lines and lines[0].strip() == "<!--":
        end_comment = next((i for i, line in enumerate(lines) if line.strip() == "-->"), -1)
        if end_comment >= 0:
            lines = lines[end_comment + 1:]
    title_line = next((i for i, line in enumerate(lines) if line.startswith("# ")), -1)
    if title_line >= 0:
        end_title = next((i for i in range(title_line + 1, len(lines)) if lines[i].strip() == "---"), title_line + 1)
        lines = lines[end_title + 1:]
    md_text = "\n".join(lines)

    doc = SimpleDocTemplate(
        str(OUT_PDF),
        pagesize=A4,
        leftMargin=MARGIN,
        rightMargin=MARGIN,
        topMargin=20*mm,
        bottomMargin=18*mm,
        title="FPV_Snowcatcher — User Guide",
        author="FPV_Snowcatcher",
    )

    story = []
    story.extend(cover_page())
    story.extend(parse_md(md_text))

    doc.build(story, onFirstPage=add_header_footer, onLaterPages=add_header_footer)
    print(f"PDF written to: {OUT_PDF}")


if __name__ == "__main__":
    build()
