#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
"""Generate the reusable multi-page, multi-element Word (.docx) fidelity fixture."""

from pathlib import Path
import os, struct, sys, zlib, zipfile

OUT = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().with_name("complex-multipage-fidelity.docx")

def make_chart_png(w=480, h=220):
    """Generate a real colorful multi-bar chart PNG with pure stdlib."""
    rows = []
    bars = [
        (40, 100, 50, (33, 89, 211)),     # Blue
        (120, 180, 30, (20, 147, 67)),    # Green
        (200, 260, 85, (211, 79, 11)),    # Orange
        (280, 340, 25, (132, 46, 211)),   # Purple
        (360, 420, 65, (198, 34, 34)),    # Red
    ]
    for y in range(h):
        row = bytearray([0])  # filter byte
        for x in range(w):
            # Clean subtle border & axis lines
            if x < 2 or x >= w - 2 or y < 2 or y >= h - 2:
                r, g, b = (203, 213, 225)
            elif y == h - 24 and 24 <= x <= w - 20:
                r, g, b = (51, 65, 85)
            elif x == 24 and 18 <= y <= h - 24:
                r, g, b = (51, 65, 85)
            elif y in (50, 95, 140) and 25 <= x <= w - 20:
                r, g, b = (226, 232, 240)
            else:
                r, g, b = (248, 250, 252)
                for x0, x1, top, col in bars:
                    if x0 <= x <= x1 and top <= y < h - 24:
                        r, g, b = col
                        break
            row.extend((r, g, b))
        rows.append(bytes(row))
    raw = b"".join(rows)
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")

def xml_esc(s):
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace('"', "&quot;")

def rpr(
    bold=False,
    italic=False,
    underline=False,
    strike=False,
    color=None,
    highlight=None,
    shd=None,
    font=None,
    size=None,
    vert_align=None,
    caps=False,
    small_caps=False,
):
    parts = []
    if font:
        parts.append(f'<w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:cs="{font}"/>')
    if bold: parts.append("<w:b/>")
    if italic: parts.append("<w:i/>")
    if caps: parts.append("<w:caps/>")
    if small_caps: parts.append("<w:smallCaps/>")
    if underline: parts.append('<w:u w:val="single"/>')
    if strike: parts.append("<w:strike/>")
    if color: parts.append(f'<w:color w:val="{color}"/>')
    if size: parts.append(f'<w:sz w:val="{int(size * 2)}"/><w:szCs w:val="{int(size * 2)}"/>')
    if vert_align: parts.append(f'<w:vertAlign w:val="{vert_align}"/>')
    if highlight: parts.append(f'<w:highlight w:val="{highlight}"/>')
    if shd: parts.append(f'<w:shd w:val="clear" w:color="auto" w:fill="{shd}"/>')
    return f"<w:rPr>{''.join(parts)}</w:rPr>" if parts else ""

def run(text, **kw):
    return f'<w:r>{rpr(**kw)}<w:t xml:space="preserve">{xml_esc(text)}</w:t></w:r>'

def para(
    inner,
    style=None,
    align=None,
    num_id=None,
    ilvl=None,
    borders=None,
    shd=None,
    page_break=False,
    indent=None,
    spacing=None,
    sect_pr=None,
):
    ppr = []
    if style: ppr.append(f'<w:pStyle w:val="{style}"/>')
    if page_break: ppr.append("<w:pageBreakBefore/>")
    if num_id is not None:
        ppr.append(f'<w:numPr><w:ilvl w:val="{ilvl or 0}"/><w:numId w:val="{num_id}"/></w:numPr>')
    if borders: ppr.append(f"<w:pBdr>{borders}</w:pBdr>")
    if shd: ppr.append(f'<w:shd w:val="clear" w:color="auto" w:fill="{shd}"/>')
    if spacing: ppr.append(spacing)
    if indent: ppr.append(indent)
    if align: ppr.append(f'<w:jc w:val="{align}"/>')
    if sect_pr: ppr.append(sect_pr)
    ppr_xml = f"<w:pPr>{''.join(ppr)}</w:pPr>" if ppr else ""
    return f"<w:p>{ppr_xml}{inner}</w:p>"

# Build rich multi-page OOXML body
body = []

# --- PAGE 1: Hierarchy, Alignments, Inline Styles, ALL Word Highlights, Shadings & Text Colors ---
body.append(para(run("Quartalsbericht Q4/2026 — Architektur, Farben & Qualitätsaudit"), style="Heading1"))
body.append(para(
    run("Dieser komplexe mehrseitige Word-Test prüft ") +
    run("Fettschrift", bold=True) + run(", ") +
    run("Kursiv", italic=True) + run(", ") +
    run("Unterstrichen", underline=True) + run(", ") +
    run("Durchgestrichen", strike=True) + run(", ") +
    run("Kombiniert (Fett+Kursiv+Unterstrichen)", bold=True, italic=True, underline=True) + run(", ") +
    run("Inline-Code: select_all()", font="Consolas", shd="E4E4E7") + run(" sowie einen ") +
    '<w:hyperlink r:id="rIdLink1">' + run("externen Link zu Myoxus", color="2159D3", underline=True) + "</w:hyperlink>" +
    run(" und einen ") +
    '<w:hyperlink w:anchor="sec_finances">' + run("internen Lesezeichen-Sprung zu Finanzen", color="2159D3", underline=True) + "</w:hyperlink>" +
    run("."),
))
body.append(para(run("Zentrierte Zusammenfassung (align=center)", italic=True), align="center"))
body.append(para(run("Rechtsbündiges Datum: 29. Dezember 2026 (align=right)"), align="right"))
body.append(para(run("Blocksatz-Absatz (align=both): Eine zuverlässige Office-Konvertierung erhält sowohl die Dokumentstruktur als auch farbige Hervorhebungen, Tabellenfarben und Fußnoten über mehrere Seiten hinweg ohne stillen Datenverlust."), align="both"))

# Tracked changes: w:ins must survive, w:del must NOT appear!
body.append(para(
    run("Revisionskontrolle: ") +
    '<w:ins w:id="1" w:author="Auditor" w:date="2026-12-29T20:00:00Z">' + run("Eingefügter Freigabetext") + "</w:ins>" +
    '<w:del w:id="2" w:author="Auditor" w:date="2026-12-29T20:00:00Z"><w:r><w:delText>GELÖSCHTER_GEHEIMTEXT_DARF_NICHT_ERSCHEINEN</w:delText></w:r></w:del>' +
    run(" — Ende der Zeile.")
))

# Headings H2..H6
body.append(para(run("1. Alle 15 Word-Hervorhebungsfarben (w:highlight)"), style="Heading2"))
word_highlights = [
    ("yellow", "Yellow (Gelb)", None),
    ("green", "BrightGreen (Hellgrün)", None),
    ("cyan", "Turquoise (Türkis)", None),
    ("magenta", "Pink (Magenta)", None),
    ("blue", "Blue (Blau)", "FFFFFF"),
    ("red", "Red (Rot)", "FFFFFF"),
    ("darkBlue", "DarkBlue (Dunkelblau)", "FFFFFF"),
    ("darkCyan", "DarkCyan (Dunkeltürkis)", "FFFFFF"),
    ("darkGreen", "DarkGreen (Dunkelgrün)", "FFFFFF"),
    ("darkMagenta", "DarkMagenta (Violett)", "FFFFFF"),
    ("darkRed", "DarkRed (Dunkelrot)", "FFFFFF"),
    ("darkYellow", "DarkYellow (Ocker)", "FFFFFF"),
    ("darkGray", "Gray50 (Dunkelgrau)", "FFFFFF"),
    ("lightGray", "Gray25 (Hellgrau)", None),
    ("black", "Black (Schwarz)", "FFFFFF"),
]
hl_runs = []
for val, label, fg in word_highlights:
    hl_runs.append(run(f" {label} ", highlight=val, color=fg))
    hl_runs.append(run("  "))
body.append(para("".join(hl_runs)))

body.append(para(run("1.1 Word-Schattierungen (w:shd) — Pastell & Markenfarben"), style="Heading3"))
shd_items = [
    ("FFF2CC", "Pastell-Gelb (#FFF2CC)", None),
    ("D9E1F2", "Pastell-Blau (#D9E1F2)", None),
    ("E2EFDA", "Pastell-Grün (#E2EFDA)", None),
    ("FCE4D6", "Pastell-Orange (#FCE4D6)", None),
    ("F4CCCC", "Pastell-Rot (#F4CCCC)", None),
    ("EAD1DC", "Pastell-Violett (#EAD1DC)", None),
    ("D0E0E3", "Pastell-Petrol (#D0E0E3)", None),
    ("EFEFEF", "Pastell-Grau (#EFEFEF)", None),
    ("FF9D00", "Signal-Orange (#FF9D00)", None),
    ("1F3A52", "Dunkelblau-Badge (#1F3A52)", "FFFFFF"),
]
shd_runs = []
for fill, label, fg in shd_items:
    shd_runs.append(run(f" {label} ", shd=fill, color=fg))
    shd_runs.append(run("  "))
body.append(para("".join(shd_runs)))

body.append(para(run("1.2 Textfarben (w:color)"), style="Heading4"))
fg_items = [
    ("C62222", "Rot (#C62222)"),
    ("D34F0B", "Orange (#D34F0B)"),
    ("B67C04", "Gelb/Ocker (#B67C04)"),
    ("149343", "Grün (#149343)"),
    ("0782A0", "Petrol (#0782A0)"),
    ("2159D3", "Blau (#2159D3)"),
    ("842ED3", "Violett (#842ED3)"),
    ("7A7A7A", "Grau (#7A7A7A)"),
]
body.append(para(run("   ").join(run(lbl, color=col, bold=True) for col, lbl in fg_items)))

body.append(para(run("Überschrift Ebene 5 — Typografie-Prüfung"), style="Heading5"))
body.append(para(run("Überschrift Ebene 6 — Tiefste Ebene"), style="Heading6"))

# Horizontal divider (bottom border on empty paragraph)
body.append(para("", borders='<w:bottom w:val="single" w:sz="6" w:space="1" w:color="CBD5E1"/>'))

# --- PAGE 2: Nested Lists, Task Checkboxes, Quotes, Shaded Word Callout, Code & Math ---
body.append(para(run("2. Listen, Aufgaben, Zitate, Hinweisbox & Formeln"), style="Heading1", page_break=True))

# 3-level bullet list (numId=1)
body.append(para(run("Aufzählung Ebene 1 mit ") + run("farbiger Hervorhebung", shd="FEF3A1", bold=True), num_id=1, ilvl=0))
body.append(para(run("Aufzählung Ebene 2 mit ") + run("rotem Warnhinweis", color="C62222", bold=True), num_id=1, ilvl=1))
body.append(para(run("Aufzählung Ebene 3 — tief verschachteltes Detail"), num_id=1, ilvl=2))
body.append(para(run("Zweiter Hauptpunkt auf Ebene 1"), num_id=1, ilvl=0))

# Numbered list (numId=2, starts at 1, plus nested ilvl=1)
body.append(para(run("Erster nummerierter Schritt: Anforderungsanalyse"), num_id=2, ilvl=0))
body.append(para(run("Unterschritt 1a: Datenmodell prüfen"), num_id=2, ilvl=1))
body.append(para(run("Unterschritt 1b: Farben & Kontraste testen"), num_id=2, ilvl=1))
body.append(para(run("Zweiter nummerierter Schritt: Roundtrip-Validierung"), num_id=2, ilvl=0))

# Word SDT Checkbox tasks
def checkbox_para(checked, label):
    val = "1" if checked else "0"
    glyph = "☒" if checked else "☐"
    sdt = (
        f'<w:sdt><w:sdtPr><w14:checkbox><w14:checked w14:val="{val}"/></w14:checkbox></w:sdtPr>'
        f'<w:sdtContent><w:r><w:t>{glyph}</w:t></w:r></w:sdtContent></w:sdt>'
    )
    return para(sdt + run(f" {label}"))

body.append(checkbox_para(True, "Erledigte Aufgabe: Theme-Tokens und Schattierungen prüfen"))
body.append(checkbox_para(False, "Offene Aufgabe: Komplexe Tabellen & Fußnoten verifizieren"))

# Blockquote
body.append(para(run("„Qualität entsteht nicht durch bloßes Parsen ohne Fehler, sondern durch sichtbare Treue bei Farben, Layout und Struktur.“ — Zitat-Absatz"), style="Quote"))

# Word Shaded Box / Callout-style 1x1 table (typical Word info callout!)
body.append("""
<w:tbl>
  <w:tblPr>
    <w:tblW w:w="9000" w:type="dxa"/>
    <w:tblBorders>
      <w:top w:val="none"/><w:right w:val="none"/><w:bottom w:val="none"/>
      <w:left w:val="single" w:sz="24" w:space="0" w:color="B67C04"/>
    </w:tblBorders>
  </w:tblPr>
  <w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>
  <w:tr><w:tc>
    <w:tcPr><w:tcW w:w="9000" w:type="dxa"/><w:shd w:val="clear" w:color="auto" w:fill="FEF3A1"/></w:tcPr>
    <w:p><w:r><w:rPr><w:b/><w:color w:val="B67C04"/></w:rPr><w:t>Wichtiger Word-Hinweisblock (1x1 schattierte Box)</w:t></w:r></w:p>
    <w:p><w:r><w:t>Dieser typische Word-Hinweiskasten nutzt eine gelbe Zellschattierung (#FEF3A1) und einen dicken linken Rand.</w:t></w:r></w:p>
  </w:tc></w:tr>
</w:tbl>
""")

# Monospace code block
code_lines = [
    'fn audit_roundtrip(input: &str) -> Result<usize, &str> {',
    '    // Kommentar mit Umlauten & XML: <tag attr="1" & "2">',
    '    Ok(input.len())',
    '}',
]
body.append(para('<w:r><w:br/></w:r>'.join(run(line, font='JetBrains Mono') for line in code_lines), style='MyoxusCode', shd='F3F4F6'))

# OMML Display Equation (x = (-b ± sqrt(b^2 - 4ac)) / 2a -> simpler a/b + c^2)
body.append("""
<w:p>
  <m:oMathPara>
    <m:oMath>
      <m:r><m:t>E</m:t></m:r>
      <m:r><m:t>=</m:t></m:r>
      <m:r><m:t>m</m:t></m:r>
      <m:sSup>
        <m:e><m:r><m:t>c</m:t></m:r></m:e>
        <m:sup><m:r><m:t>2</m:t></m:r></m:sup>
      </m:sSup>
    </m:oMath>
  </m:oMathPara>
</w:p>
""")

# --- PAGE 3: Complex Financial & Status Tables (Colors, Alignments, Merged Cells) ---
body.append(
    '<w:p><w:pPr><w:pStyle w:val="Heading1"/><w:pageBreakBefore/></w:pPr>'
    '<w:bookmarkStart w:id="10" w:name="sec_finances"/>'
    + run("3. Komplexe Tabellen: Farben, Ausrichtung & Verbundzellen") +
    '<w:bookmarkEnd w:id="10"/></w:p>'
)

def tc(inner_xml, width=1800, shd=None, grid_span=None, vmerge=None):
    tcpr = [f'<w:tcW w:w="{width}" w:type="dxa"/>']
    if grid_span: tcpr.append(f'<w:gridSpan w:val="{grid_span}"/>')
    if vmerge == "restart": tcpr.append('<w:vMerge w:val="restart"/>')
    elif vmerge == "continue": tcpr.append('<w:vMerge/>')
    if shd: tcpr.append(f'<w:shd w:val="clear" w:color="auto" w:fill="{shd}"/>')
    return f'<w:tc><w:tcPr>{"".join(tcpr)}</w:tcPr>{inner_xml}</w:tc>'

def tr(cells_xml, header=False):
    trpr = "<w:trPr><w:tblHeader/><w:cantSplit/></w:trPr>" if header else "<w:trPr><w:cantSplit/></w:trPr>"
    return f"<w:tr>{trpr}{''.join(cells_xml)}</w:tr>"

tbl1_rows = [
    tr([
        tc(para(run("Projektpaket", bold=True, color="FFFFFF")), 2400, shd="1F3A52"),
        tc(para(run("Status", bold=True, color="FFFFFF"), align="center"), 1600, shd="1F3A52"),
        tc(para(run("Budget (€)", bold=True, color="FFFFFF"), align="right"), 1600, shd="1F3A52"),
        tc(para(run("Abweichung", bold=True, color="FFFFFF"), align="right"), 1400, shd="1F3A52"),
        tc(para(run("Anmerkung", bold=True, color="FFFFFF")), 2000, shd="1F3A52"),
    ], header=True),
    tr([
        tc(para(run("Core-Migration", bold=True)), 2400),
        tc(para(run("Abgeschlossen", bold=True, color="149343"), align="center"), 1600, shd="E1FAB1"),
        tc(para(run("124.500,00 €"), align="right"), 1600),
        tc(para(run("-3,2 %", color="149343", bold=True), align="right"), 1400),
        tc(para(run("Ohne ") + run("offene Risiken", highlight="green")), 2000),
    ]),
    tr([
        tc(para(run("Office-Fidelity", bold=True)), 2400, shd="F8FAFC"),
        tc(para(run("In Prüfung", bold=True, color="B67C04"), align="center"), 1600, shd="FEF3A1"),
        tc(para(run("68.200,00 €"), align="right"), 1600, shd="F8FAFC"),
        tc(para(run("+4,8 %", color="C62222", bold=True), align="right"), 1400, shd="F8FAFC"),
        tc(para(run("Farben & Tabellen ") + run("kritisch", highlight="yellow", bold=True)), 2000, shd="F8FAFC"),
    ]),
    tr([
        tc(para(run("SSO-Rollout", bold=True)), 2400),
        tc(para(run("Blockiert", bold=True, color="C62222"), align="center"), 1600, shd="FED5D5"),
        tc(para(run("42.000,00 €"), align="right"), 1600),
        tc(para(run("+12,5 %", color="C62222", bold=True), align="right"), 1400),
        tc(para(run("Wartet auf Freigabe") + run(" (Prio 1)", color="C62222", bold=True)), 2000),
    ]),
    tr([
        tc(para(run("Architektur-Doku", bold=True)), 2400, shd="F8FAFC"),
        tc(para(run("Geplant", bold=True, color="2159D3"), align="center"), 1600, shd="CCE2FE"),
        tc(para(run("19.800,00 €"), align="right"), 1600, shd="F8FAFC"),
        tc(para(run("0,0 %", color="7A7A7A"), align="right"), 1400, shd="F8FAFC"),
        tc(para(run("Zwei Absätze in Zelle:") ) + para(run("Zweite Zeile mit ") + run("Violett", shd="EDDDFF")), 2000, shd="F8FAFC"),
    ]),
]
body.append(
    '<w:tbl><w:tblPr><w:tblW w:w="9000" w:type="dxa"/>'
    '<w:tblBorders><w:top w:val="single" w:sz="4" w:color="CBD5E1"/><w:bottom w:val="single" w:sz="4" w:color="CBD5E1"/>'
    '<w:left w:val="single" w:sz="4" w:color="CBD5E1"/><w:right w:val="single" w:sz="4" w:color="CBD5E1"/>'
    '<w:insideH w:val="single" w:sz="4" w:color="CBD5E1"/><w:insideV w:val="single" w:sz="4" w:color="CBD5E1"/></w:tblBorders>'
    '</w:tblPr><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="1600"/><w:gridCol w:w="1600"/><w:gridCol w:w="1400"/><w:gridCol w:w="2000"/></w:tblGrid>'
    + "".join(tbl1_rows) + "</w:tbl>"
)

body.append(para(run("3.1 Tabelle mit verbundenen Zellen (gridSpan & vMerge)"), style="Heading3"))
tbl2_rows = [
    tr([
        tc(para(run("Bereich", bold=True)), 3000, shd="EAECEF"),
        tc(para(run("Halbjahr H2 (verbunden über 2 Spalten)", bold=True), align="center"), 6000, shd="CCE2FE", grid_span=2),
    ], header=True),
    tr([
        tc(para(run("Infrastruktur (vMerge)", bold=True)), 3000, shd="E2EFDA", vmerge="restart"),
        tc(para(run("Q3: 99,98 %")), 3000),
        tc(para(run("Q4: 99,99 %")), 3000),
    ]),
    tr([
        tc(para(""), 3000, shd="E2EFDA", vmerge="continue"),
        tc(para(run("Latenz p95: 42 ms")), 3000),
        tc(para(run("Latenz p95: 38 ms")), 3000),
    ]),
]
body.append(
    '<w:tbl><w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr>'
    '<w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>'
    + "".join(tbl2_rows) + "</w:tbl>"
)

# --- PAGE 4: Embedded Chart Image + Caption, Footnotes, Endnote, Comment & Header/Footer ---
body.append(para(run("4. Eingebettete Grafik, Fußnoten, Endnote & Kommentar"), style="Heading1", page_break=True))

# Embedded PNG drawing (480x220 px -> ~4572000 x 2095500 EMU = 5 x 2.29 in)
body.append("""
<w:p>
  <w:r>
    <w:drawing>
      <wp:inline distT="0" distB="0" distL="0" distR="0">
        <wp:extent cx="4572000" cy="2095500"/>
        <wp:docPr id="1" name="Quartalsdiagramm" descr="Abbildung 1: Quartalsübersicht nach Bereich (PNG-Balkendiagramm)"/>
        <a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
          <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
            <pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
              <pic:nvPicPr><pic:cNvPr id="0" name="chart.png"/><pic:cNvPicPr/></pic:nvPicPr>
              <pic:blipFill><a:blip r:embed="rIdImg1"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
              <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="4572000" cy="2095500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>
            </pic:pic>
          </a:graphicData>
        </a:graphic>
      </wp:inline>
    </w:drawing>
  </w:r>
</w:p>
""")
body.append(para(run("Abbildung 1: Quartalsübersicht nach Bereich (PNG-Balkendiagramm)"), style="Caption"))

# Footnote, Endnote & Word Comment
body.append(para(
    run("Dieser Absatz verweist auf eine echte Word-Fußnote") +
    '<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r>' +
    run(", enthält eine ") +
    '<w:commentRangeStart w:id="0"/>' + run("kommentierte Textstelle", shd="FFF2CC") + '<w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r>' +
    run(" sowie eine Endnote am Dokumentende") +
    '<w:r><w:rPr><w:rStyle w:val="EndnoteReference"/></w:rPr><w:endnoteReference w:id="1"/></w:r>' +
    run(".")
))

# --- PAGE 5: Long-form Prose, Alignments (Left/Right/Center/Justify), Font Sizes, Sup/Sub, Caps & Indents ---
body.append(para(run("5. Lange Fließtexte, Ausrichtungen, Schriftgrößen & Typografie"), style="Heading1", page_break=True))

body.append(para(run("5.1 Langer Fließtext linksbündig (gemischte Inline-Stile, Hoch-/Tiefstellung & Größenwechsel)"), style="Heading2"))
body.append(para(
    run("In produktiven Unternehmensdokumenten stehen selten nur kurze Einzelzeilen. Typische Fachkonzepte, Vertragsentwürfe und Quartalsberichte bestehen aus mehrzeiligen, dicht formatierten Absätzen, in denen ") +
    run("zentrale Kernaussagen fett hervorgehoben", bold=True) +
    run(", Querverweise ") +
    run("kursiv gesetzt", italic=True) +
    run(" und kritische Fristen zusätzlich ") +
    run("unterstrichen und rot markiert", underline=True, color="C62222", bold=True) +
    run(" werden. Ebenso mischen Autoren häufig ältere, ") +
    run("durchgestrichene Entwurfswerte", strike=True, color="7A7A7A") +
    run(" direkt neben dem neuen Zielwert, technischen Bezeichnern wie ") +
    run("sync_document_state()", font="Consolas", shd="E4E4E7") +
    run(" sowie wissenschaftlichen Angaben wie ") +
    run("H") + run("2", vert_align="subscript") + run("O, CO") + run("2", vert_align="subscript") +
    run(", einer Rechenfläche von ") + run("250 m") + run("2", vert_align="superscript") +
    run(" oder einer Lastspitze von ") + run("10") + run("6", vert_align="superscript") +
    run(" Anfragen pro Tag. Zur visuellen Betonung wechseln Autoren vereinzelt sogar die Schriftgröße mitten im Fließtext — von ") +
    run("kleingedrucktem Zusatzhinweis (8,5 pt)", size=8.5, color="7A7A7A") +
    run(" über reguläre 11-pt-Prosa bis hin zu ") +
    run("größer hervorgehobenen Kennzahlen (15 pt)", size=15, bold=True, color="2159D3", shd="CCE2FE") +
    run(", ohne dass der Lesefluss oder der Zeilenumbruch im Editor auseinanderfallen darf."),
    align="left",
))

body.append(para(run("5.2 Langer Absatz im Blocksatz (align=both, Erstzeileneinzug, Kapitälchen & Großbuchstaben)"), style="Heading2"))
body.append(para(
    run("Der Blocksatz zählt im deutschsprachigen Raum zu den verbreitetsten Satzformen für längere Berichte, Gutachten und Vorstandsprotokolle. ") +
    run("Gerade bei mehrzeiligen Textblöcken über sieben oder acht Zeilen hinweg zeigt sich sofort, ob Ausrichtung, Wortabstände, Silbentrennung und eingebettete Hervorhebungen harmonisch zusammenspielen. ") +
    run("In diesem Prüfabsatz kombinieren wir daher einen klassischen Erstzeileneinzug (1 cm), ") +
    run("Kapitälchen-Begriffe (Small Caps)", small_caps=True, bold=True) +
    run(" sowie ") +
    run("Versalien per Großbuchstaben-Flag (All Caps)", caps=True, color="0782A0") +
    run(" mit einer ") +
    run("gelben Textmarker-Stelle", highlight="yellow") +
    run(" und einer ") +
    run("pastellgrünen Schattierung", shd="E2EFDA") +
    run(". Nach dem Export zurück nach Word und erneutem Import muss dieser Absatz weiterhin exakt im Blocksatz stehen, alle Farben und Inline-Auszeichnungen bewahren und sowohl im hellen als auch im dunklen Design ohne Kontrastverlust lesbar bleiben."),
    align="both",
    indent='<w:ind w:firstLine="567"/>',
))

body.append(para(run("5.3 Längere rechtsbündige & zentrierte Textblöcke"), style="Heading2"))
body.append(para(
    run("Myoxus Qualitätsmanagement · Standort Stuttgart", bold=True, color="1F3A52") +
    '<w:r><w:br/></w:r>' +
    run("Prüfprotokoll Nr. QA-2026-Q4-019 · Vertraulichkeitsstufe: Intern", size=10, color="7A7A7A") +
    '<w:r><w:br/></w:r>' +
    run("Freigegeben am 29. Dezember 2026 nach vollständiger visueller Abnahme im Light- und Dark-Mode. Alle nachfolgenden Abschnitte dienen der zyklischen Langzeit-Regressionsprüfung von Office-Import und -Export.", italic=True, size=10),
    align="right",
))
body.append(para(
    run("„Ein Dokumenten-Editor beweist seine Alltagstauglichkeit nicht an Einzeilern, sondern an echten, vielseitigen Mehrseiter-Dokumenten — vom ersten Import bis zum wiederholten Roundtrip.“", bold=True, italic=True, size=13, color="2159D3") +
    '<w:r><w:br/></w:r>' +
    run("Leitsatz der Myoxus-Office-Fidelity-Prüfung · Version 2026.4", size=9.5, color="7A7A7A"),
    align="center",
))

body.append(para(run("5.4 Schriftgrößen-Staffel, Schriftarten, Hoch-/Tiefstellung & Einzug"), style="Heading2"))
body.append(para(run("Schriftgröße 8 pt — Kleingedrucktes, Fußnoten- und Rechtshinweistext für dichte Vertragsanhänge.", size=8, color="7A7A7A")))
body.append(para(run("Schriftgröße 10 pt (Georgia Serif) — Kompakter Fließtext in einer klassischen Serifenschrift für redaktionelle Dokumente.", size=10, font="Georgia")))
body.append(para(run("Schriftgröße 11 pt (Calibri Sans) — Standard-Bürotext als Referenzgröße für Word-Dokumente.", size=11, font="Calibri")))
body.append(para(run("Schriftgröße 14 pt — Betonter Vorspann (Lead-Absatz) für Kapitelanfänge und Zusammenfassungen.", size=14, bold=True, color="1F3A52")))
body.append(para(run("Schriftgröße 18 pt — Großer Zwischenruf ohne Überschriften-Gliederungsebene.", size=18, bold=True, color="2159D3")))
body.append(para(run("Schriftgröße 24 pt — Display-Größe für Deckblatt-Akzente.", size=24, bold=True, color="842ED3")))
body.append(para(
    run("Gemischt in einer Zeile: ") +
    run("8 pt winzig", size=8) + run(" · ") +
    run("11 pt normal", size=11) + run(" · ") +
    run("16 pt groß", size=16, bold=True, color="149343") + run(" · ") +
    run("22 pt sehr groß", size=22, bold=True, color="D34F0B")
))
body.append(para(
    run("Beidseitig eingerückter Absatz (links & rechts je 1,27 cm / 720 twips): Dieser Absatz prüft, ob reine Absatzeinzüge ohne Listen-Nummerierung beim Import als Einzug oder normaler Fließtext erscheinen und beim Export nicht fälschlich als Aufzählung interpretiert werden.", italic=True),
    indent='<w:ind w:left="720" w:right="720"/>',
    shd="F8FAFC",
))

# --- PAGE 6: Multi-Column Text (Word Section Columns: 2-col & 3-col, plus borderless 2-col layout table) ---
body.append(para(
    run("6. Mehrspaltiger Text (Word-Abschnittsspalten & Spalten-Layout)"),
    style="Heading1",
    page_break=True,
))
body.append(para(
    run("Dieser Abschnitt prüft zwei praxisübliche Word-Muster für Mehrspaltigkeit: erstens echte Word-Abschnittsspalten (<w:cols w:num=\"2\"> mit Trennlinie und <w:cols w:num=\"3\">) und zweitens eine rahmenlose 2-Spalten-Layouttabelle, wie sie in vielen Unternehmensvorlagen eingesetzt wird."),
    sect_pr='<w:sectPr><w:headerReference w:type="default" r:id="rIdHdr1"/><w:footerReference w:type="default" r:id="rIdFtr1"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708"/></w:sectPr>',
))

body.append(para(run("6.1 Zweispaltiger Word-Abschnitt (Linke Spalte: Architektur)"), style="Heading3"))
body.append(para(
    run("In einem zweispaltigen Word-Abschnitt fließt der Text über die linke Spalte bis zum Spaltenende oder einem manuellen Spaltenumbruch. ") +
    run("Wichtige Kennzahlen wie ", italic=True) +
    run("99,98 % Verfügbarkeit", bold=True, color="149343", shd="E2EFDA") +
    run(" und kurze Absätze lassen sich im Magazin- oder Newsletter-Stil deutlich kompakter lesen als über die volle Seitenbreite."),
    align="both",
))
body.append(para(
    run("Ein zweiter Absatz in der linken Spalte beschreibt die Vorteile klarer Spaltentrennung für mehrseitige Statusberichte, Produktblätter und Handouts im Unternehmensalltag.") +
    '<w:r><w:br w:type="column"/></w:r>',
    align="both",
))
body.append(para(run("Rechte Spalte: Betrieb & Ausblick"), style="Heading3"))
body.append(para(
    run("Nach dem Spaltenumbruch beginnt die rechte Spalte unmittelbar neben der linken. ") +
    run("Hier stehen typischerweise Risiken, nächste Meilensteine oder ", color="1F3A52") +
    run("kritische Freigabetermine", bold=True, highlight="yellow") +
    run(" — direkt auf Augenhöhe zum Architekturbefund der linken Spalte."),
    align="both",
))
body.append(para(
    run("Am Ende des zweispaltigen Abschnitts schaltet ein fortlaufender Abschnittswechsel (continuous section break) sauber zurück auf das einspaltige Seitenlayout."),
    align="both",
    sect_pr='<w:sectPr><w:type w:val="continuous"/><w:cols w:num="2" w:space="720" w:sep="1"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708"/></w:sectPr>',
))

body.append(para(run("6.2 Dreispaltiger Kurzüberblick (Word w:cols num=3)"), style="Heading3"))
body.append(para(
    run("Säule 1 — Sicherheit: ", bold=True, color="C62222") +
    run("Strenge Mandantentrennung, verschlüsselte Übertragung und nachvollziehbare Audit-Logs für alle Dokumentzugriffe.") +
    '<w:r><w:br w:type="column"/></w:r>'
))
body.append(para(
    run("Säule 2 — Geschwindigkeit: ", bold=True, color="2159D3") +
    run("Lokale Rust-Konvertierung ohne externes LibreOffice, deterministische Exporte und flüssiges kollaboratives Arbeiten.") +
    '<w:r><w:br w:type="column"/></w:r>'
))
body.append(para(
    run("Säule 3 — Interoperabilität: ", bold=True, color="149343") +
    run("Verlustarmer Austausch zwischen Word (DOCX), OpenDocument (ODT), PDF und nativer Myoxus-Bearbeitung."),
    sect_pr='<w:sectPr><w:type w:val="continuous"/><w:cols w:num="3" w:space="480"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708"/></w:sectPr>',
))

body.append(para(run("6.3 Zweispaltiger Layout-Block via rahmenloser Word-Tabelle"), style="Heading3"))
tbl_cols_rows = [
    tr([
        tc(
            para(run("Spalte A — Ausgangslage", bold=True, color="1F3A52")) +
            para(run("Viele Word-Vorlagen nutzen eine einzeilige, rahmenlose 2-Spalten-Tabelle, um Inhalte stabil nebeneinander zu positionieren — unabhängig vom Seitenumbruch."), align="left"),
            4500,
            shd="F8FAFC",
        ),
        tc(
            para(run("Spalte B — Zielbild", bold=True, color="149343")) +
            para(run("In der rechten Spalte stehen die konkreten Maßnahmen mit ") + run("farbiger Hervorhebung", shd="E1FAB1", bold=True) + run(" und direktem Bezug zu Spalte A."), align="left"),
            4500,
        ),
    ])
]
body.append(
    '<w:tbl><w:tblPr><w:tblW w:w="9000" w:type="dxa"/>'
    '<w:tblBorders><w:top w:val="none"/><w:bottom w:val="none"/><w:left w:val="none"/><w:right w:val="none"/><w:insideH w:val="none"/><w:insideV w:val="none"/></w:tblBorders>'
    '</w:tblPr><w:tblGrid><w:gridCol w:w="4500"/><w:gridCol w:w="4500"/></w:tblGrid>'
    + "".join(tbl_cols_rows) + "</w:tbl>"
)

document_xml = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document
  xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
  xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
  xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math"
  xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">
  <w:body>
    {''.join(body)}
    <w:sectPr>
      <w:headerReference w:type="default" r:id="rIdHdr1"/>
      <w:footerReference w:type="default" r:id="rIdFtr1"/>
      <w:pgSz w:w="11906" w:h="16838"/>
      <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708"/>
    </w:sectPr>
  </w:body>
</w:document>
"""

styles_xml = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
  <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="40"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:pPr><w:outlineLvl w:val="2"/></w:pPr><w:rPr><w:b/><w:sz w:val="26"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Heading4"><w:name w:val="heading 4"/><w:pPr><w:outlineLvl w:val="3"/></w:pPr><w:rPr><w:b/><w:sz w:val="24"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Heading5"><w:name w:val="heading 5"/><w:pPr><w:outlineLvl w:val="4"/></w:pPr><w:rPr><w:b/><w:sz w:val="22"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Heading6"><w:name w:val="heading 6"/><w:pPr><w:outlineLvl w:val="5"/></w:pPr><w:rPr><w:b/><w:sz w:val="20"/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/><w:rPr><w:i/></w:rPr></w:style>
  <w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/></w:style>
  <w:style w:type="paragraph" w:styleId="MyoxusCode"><w:name w:val="MyoxusCode"/><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas"/></w:rPr></w:style>
</w:styles>
"""

numbering_xml = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="0">
    <w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl>
    <w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/><w:lvlText w:val="◦"/></w:lvl>
    <w:lvl w:ilvl="2"><w:numFmt w:val="bullet"/><w:lvlText w:val="▪"/></w:lvl>
  </w:abstractNum>
  <w:abstractNum w:abstractNumId="1">
    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
    <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2."/></w:lvl>
  </w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
  <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>
"""

footnotes_xml = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
  <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Fußnote 1: Detaillierte Quellenangabe mit </w:t></w:r><w:r><w:rPr><w:b/><w:color w:val="2159D3"/></w:rPr><w:t>hervorgehobenem Verweis</w:t></w:r><w:r><w:t>.</w:t></w:r></w:p></w:footnote>
</w:footnotes>
"""

endnotes_xml = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:endnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
  <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/></w:r><w:r><w:t xml:space="preserve"> Endnote 1: Abschließende Revisionsbemerkung am Dokumentende.</w:t></w:r></w:p></w:endnote>
</w:endnotes>
"""

comments_xml = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:comment w:id="0" w:author="Daniel" w:date="2026-12-29T20:15:00Z"><w:p><w:r><w:t>Review-Kommentar: Bitte Zahlen und Farben im Q4-Bericht nochmals abgleichen.</w:t></w:r></w:p></w:comment>
</w:comments>
"""

header_xml = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:p><w:r><w:t>Myoxus Qualitätsaudit Q4/2026 — Vertraulich</w:t></w:r></w:p>
</w:hdr>
"""

footer_xml = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:p><w:r><w:t>Erstellt für Word Im-/Export-Prüfung</w:t></w:r></w:p>
</w:ftr>
"""

doc_rels = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdStyles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
  <Relationship Id="rIdNum" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>
  <Relationship Id="rIdFn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>
  <Relationship Id="rIdEn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes" Target="endnotes.xml"/>
  <Relationship Id="rIdCmt" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/>
  <Relationship Id="rIdHdr1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>
  <Relationship Id="rIdFtr1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" Target="footer1.xml"/>
  <Relationship Id="rIdImg1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/chart.png"/>
  <Relationship Id="rIdLink1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://myoxus.example.org/docs" TargetMode="External"/>
</Relationships>
"""

root_rels = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>
</Relationships>
"""

core_xml = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:title>Quartalsbericht Q4/2026 — Fidelity Audit</dc:title>
  <dc:creator>Myoxus QA</dc:creator>
</cp:coreProperties>
"""

content_types = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
  <Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/>
  <Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/>
  <Override PartName="/word/endnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml"/>
  <Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/>
  <Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/>
  <Override PartName="/word/footer1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"/>
  <Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>
</Types>
"""

def write_deterministic(zf: zipfile.ZipFile, name: str, data: str | bytes) -> None:
    info = zipfile.ZipInfo(filename=name, date_time=(2026, 1, 1, 0, 0, 0))
    info.compress_type = zipfile.ZIP_DEFLATED
    zf.writestr(info, data.encode("utf-8") if isinstance(data, str) else data)


with zipfile.ZipFile(OUT, "w", zipfile.ZIP_DEFLATED) as zf:
    write_deterministic(zf, "[Content_Types].xml", content_types)
    write_deterministic(zf, "_rels/.rels", root_rels)
    write_deterministic(zf, "docProps/core.xml", core_xml)
    write_deterministic(zf, "word/document.xml", document_xml)
    write_deterministic(zf, "word/styles.xml", styles_xml)
    write_deterministic(zf, "word/numbering.xml", numbering_xml)
    write_deterministic(zf, "word/footnotes.xml", footnotes_xml)
    write_deterministic(zf, "word/endnotes.xml", endnotes_xml)
    write_deterministic(zf, "word/comments.xml", comments_xml)
    write_deterministic(zf, "word/header1.xml", header_xml)
    write_deterministic(zf, "word/footer1.xml", footer_xml)
    write_deterministic(zf, "word/_rels/document.xml.rels", doc_rels)
    write_deterministic(zf, "word/media/chart.png", make_chart_png())

print("Generated complex DOCX:", OUT, os.path.getsize(OUT), "bytes")
