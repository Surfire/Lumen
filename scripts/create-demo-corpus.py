#!/usr/bin/env python3
"""Create a 100% synthetic, zero-PII bilingual demo workspace corpus for Lumen."""

import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile
from xml.sax.saxutils import escape
import zipfile


SWIFT_PDF_GENERATOR = r"""
import AppKit
import CoreGraphics
import CoreText
import Foundation

struct PageSpec: Decodable {
    let kind: String
    let title: String
    let subtitle: String
    let badge: String
    let footerLeft: String
    let footerRight: String
    let kpis: [KPI]
    let chartTitle: String
    let chartCategories: [String]
    let chartSeriesA: [Double]
    let chartSeriesB: [Double]
    let chartLegendA: String
    let chartLegendB: String
    let tableTitle: String
    let tableHeaders: [String]
    let tableRows: [[String]]
    let bodyTitle: String
    let bodyParagraphs: [String]
    let highlightNote: String
}

struct KPI: Decodable {
    let label: String
    let value: String
    let delta: String
}

struct DocSpec: Decodable {
    let outputPath: String
    let pages: [PageSpec]
}

struct BundleSpec: Decodable {
    let docs: [DocSpec]
}

func cgColor(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat, _ a: CGFloat = 1.0) -> CGColor {
    CGColor(srgbRed: r / 255.0, green: g / 255.0, blue: b / 255.0, alpha: a)
}

func nsColor(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat, _ a: CGFloat = 1.0) -> NSColor {
    NSColor(srgbRed: r / 255.0, green: g / 255.0, blue: b / 255.0, alpha: a)
}

func font(size: CGFloat, weight: NSFont.Weight = .regular, mono: Bool = false) -> NSFont {
    if mono {
        return NSFont.monospacedDigitSystemFont(ofSize: size, weight: weight)
    }
    return NSFont.systemFont(ofSize: size, weight: weight)
}

func drawText(
    _ text: String,
    in rect: CGRect,
    font: NSFont,
    color: NSColor,
    alignment: NSTextAlignment = .left,
    lineSpacing: CGFloat = 3.0,
    ctx: CGContext
) {
    let style = NSMutableParagraphStyle()
    style.alignment = alignment
    style.lineSpacing = lineSpacing
    style.lineBreakMode = .byWordWrapping
    let attrs: [NSAttributedString.Key: Any] = [
        .font: font,
        .foregroundColor: color,
        .paragraphStyle: style,
    ]
    let attrStr = NSAttributedString(string: text, attributes: attrs)
    NSGraphicsContext.saveGraphicsState()
    let nsCtx = NSGraphicsContext(cgContext: ctx, flipped: false)
    NSGraphicsContext.current = nsCtx
    attrStr.draw(with: rect, options: [.usesLineFragmentOrigin, .usesFontLeading])
    NSGraphicsContext.restoreGraphicsState()
}

func fillRoundedRect(_ ctx: CGContext, rect: CGRect, radius: CGFloat, fill: CGColor, stroke: CGColor? = nil, lineWidth: CGFloat = 1.0) {
    let path = CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil)
    ctx.saveGState()
    ctx.addPath(path)
    ctx.setFillColor(fill)
    ctx.fillPath()
    if let stroke {
        ctx.addPath(path)
        ctx.setStrokeColor(stroke)
        ctx.setLineWidth(lineWidth)
        ctx.strokePath()
    }
    ctx.restoreGState()
}

func renderCoverPage(ctx: CGContext, page: PageSpec, bounds: CGRect) {
    // Clean high-contrast cover page with geometric accents
    ctx.setFillColor(cgColor(248, 250, 252))
    ctx.fill(bounds)

    // Left deep slate band
    let band = CGRect(x: 0, y: 0, width: 228, height: bounds.height)
    ctx.setFillColor(cgColor(15, 23, 42))
    ctx.fill(band)

    // Coral accent bar
    fillRoundedRect(ctx, rect: CGRect(x: 34, y: 462, width: 44, height: 6), radius: 3, fill: cgColor(225, 29, 72))
    drawText(page.badge, in: CGRect(x: 34, y: 420, width: 170, height: 32),
             font: font(size: 11, weight: .semibold), color: nsColor(251, 113, 133), ctx: ctx)
    drawText("LUMEN WORKSPACE\nSYNTHETIC BRIEF", in: CGRect(x: 34, y: 315, width: 170, height: 70),
             font: font(size: 12, weight: .medium), color: nsColor(148, 163, 184), lineSpacing: 4, ctx: ctx)

    // Decorative KPI bars on dark band
    let miniBars: [(CGFloat, CGColor)] = [
        (132, cgColor(225, 29, 72)),
        (96, cgColor(56, 189, 248)),
        (114, cgColor(16, 185, 129)),
    ]
    for (idx, item) in miniBars.enumerated() {
        let y = CGFloat(140 - idx * 24)
        fillRoundedRect(ctx, rect: CGRect(x: 34, y: y, width: 155, height: 10), radius: 5, fill: cgColor(30, 41, 59))
        fillRoundedRect(ctx, rect: CGRect(x: 34, y: y, width: item.0, height: 10), radius: 5, fill: item.1)
    }
    drawText(page.footerLeft, in: CGRect(x: 28, y: 26, width: 184, height: 30),
             font: font(size: 9.0), color: nsColor(148, 163, 184), ctx: ctx)

    // Main title area on right
    fillRoundedRect(ctx, rect: CGRect(x: 266, y: 454, width: 136, height: 24), radius: 12,
                    fill: cgColor(255, 241, 242), stroke: cgColor(254, 205, 211), lineWidth: 1)
    drawText(page.badge, in: CGRect(x: 274, y: 457, width: 120, height: 18),
             font: font(size: 10, weight: .semibold), color: nsColor(190, 18, 60), alignment: .center, ctx: ctx)

    drawText(page.title, in: CGRect(x: 266, y: 332, width: 486, height: 110),
             font: font(size: 27, weight: .bold), color: nsColor(15, 23, 42), lineSpacing: 5, ctx: ctx)
    drawText(page.subtitle, in: CGRect(x: 266, y: 274, width: 486, height: 50),
             font: font(size: 12.5, weight: .regular), color: nsColor(71, 85, 105), lineSpacing: 4, ctx: ctx)

    // Summary cards on cover
    let cardW: CGFloat = 152
    for (idx, kpi) in page.kpis.prefix(3).enumerated() {
        let x = 266 + CGFloat(idx) * (cardW + 14)
        let card = CGRect(x: x, y: 162, width: cardW, height: 90)
        fillRoundedRect(ctx, rect: card, radius: 10, fill: cgColor(255, 255, 255), stroke: cgColor(226, 232, 240))
        drawText(kpi.label, in: CGRect(x: x + 12, y: 220, width: cardW - 24, height: 18),
                 font: font(size: 9.5, weight: .medium), color: nsColor(100, 116, 139), ctx: ctx)
        drawText(kpi.value, in: CGRect(x: x + 12, y: 188, width: cardW - 24, height: 30),
                 font: font(size: 18, weight: .bold, mono: true), color: nsColor(15, 23, 42), ctx: ctx)
        drawText(kpi.delta, in: CGRect(x: x + 12, y: 167, width: cardW - 24, height: 18),
                 font: font(size: 9.5, weight: .semibold), color: nsColor(16, 185, 129), ctx: ctx)
    }

    // Bottom executive note card
    fillRoundedRect(ctx, rect: CGRect(x: 266, y: 56, width: 486, height: 92), radius: 10,
                    fill: cgColor(241, 245, 249), stroke: cgColor(203, 213, 225))
    drawText(page.bodyTitle, in: CGRect(x: 282, y: 122, width: 454, height: 18),
             font: font(size: 10.5, weight: .semibold), color: nsColor(30, 41, 59), ctx: ctx)
    drawText(page.bodyParagraphs.joined(separator: " "), in: CGRect(x: 282, y: 64, width: 454, height: 54),
             font: font(size: 9.6), color: nsColor(71, 85, 105), lineSpacing: 3, ctx: ctx)

    drawText(page.footerRight, in: CGRect(x: 540, y: 28, width: 212, height: 18),
             font: font(size: 9.5), color: nsColor(148, 163, 184), alignment: .right, ctx: ctx)
}

func renderDashboardPage(ctx: CGContext, page: PageSpec, bounds: CGRect) {
    // Page background
    ctx.setFillColor(cgColor(248, 250, 252))
    ctx.fill(bounds)

    // Top dark header banner
    let headerRect = CGRect(x: 0, y: bounds.height - 88, width: bounds.width, height: 88)
    ctx.setFillColor(cgColor(15, 23, 42))
    ctx.fill(headerRect)
    ctx.setFillColor(cgColor(225, 29, 72))
    ctx.fill(CGRect(x: 0, y: bounds.height - 91, width: bounds.width, height: 3))

    drawText(page.title, in: CGRect(x: 36, y: bounds.height - 48, width: 530, height: 30),
             font: font(size: 19, weight: .bold), color: nsColor(255, 255, 255), ctx: ctx)
    drawText(page.subtitle, in: CGRect(x: 36, y: bounds.height - 76, width: 540, height: 22),
             font: font(size: 10.5, weight: .regular), color: nsColor(203, 213, 225), ctx: ctx)

    fillRoundedRect(ctx, rect: CGRect(x: bounds.width - 202, y: bounds.height - 56, width: 166, height: 26),
                    radius: 13, fill: cgColor(225, 29, 72, 0.22), stroke: cgColor(251, 113, 133, 0.7))
    drawText(page.badge, in: CGRect(x: bounds.width - 196, y: bounds.height - 52, width: 154, height: 18),
             font: font(size: 10, weight: .semibold), color: nsColor(254, 205, 211), alignment: .center, ctx: ctx)

    // Highlighted executive callout strip right below header
    fillRoundedRect(ctx, rect: CGRect(x: 36, y: 392, width: bounds.width - 72, height: 42),
                    radius: 8, fill: cgColor(255, 251, 235), stroke: cgColor(251, 191, 36))
    fillRoundedRect(ctx, rect: CGRect(x: 46, y: 403, width: 6, height: 20), radius: 3, fill: cgColor(245, 158, 11))
    drawText(page.highlightNote, in: CGRect(x: 62, y: 401, width: bounds.width - 110, height: 26),
             font: font(size: 10.5, weight: .semibold), color: nsColor(120, 53, 15), ctx: ctx)

    // 3 KPI cards row
    let kpiCount = max(1, min(3, page.kpis.count))
    let totalW = bounds.width - 72
    let gap: CGFloat = 14
    let cardW = (totalW - gap * CGFloat(kpiCount - 1)) / CGFloat(kpiCount)
    for (idx, kpi) in page.kpis.prefix(3).enumerated() {
        let x = 36 + CGFloat(idx) * (cardW + gap)
        let cardRect = CGRect(x: x, y: 304, width: cardW, height: 76)
        fillRoundedRect(ctx, rect: cardRect, radius: 9, fill: cgColor(255, 255, 255), stroke: cgColor(226, 232, 240))
        drawText(kpi.label, in: CGRect(x: x + 14, y: 356, width: cardW - 28, height: 18),
                 font: font(size: 9.5, weight: .medium), color: nsColor(100, 116, 139), ctx: ctx)
        drawText(kpi.value, in: CGRect(x: x + 14, y: 326, width: cardW - 28, height: 28),
                 font: font(size: 20, weight: .bold, mono: true), color: nsColor(15, 23, 42), ctx: ctx)
        drawText(kpi.delta, in: CGRect(x: x + 14, y: 309, width: cardW - 28, height: 16),
                 font: font(size: 9.5, weight: .semibold), color: nsColor(5, 150, 105), ctx: ctx)
    }

    // Left card: Vector bar + trend chart
    let chartCard = CGRect(x: 36, y: 122, width: 326, height: 168)
    fillRoundedRect(ctx, rect: chartCard, radius: 9, fill: cgColor(255, 255, 255), stroke: cgColor(226, 232, 240))
    drawText(page.chartTitle, in: CGRect(x: 48, y: 266, width: 204, height: 18),
             font: font(size: 10.0, weight: .bold), color: nsColor(15, 23, 42), ctx: ctx)

    // Legend
    fillRoundedRect(ctx, rect: CGRect(x: 248, y: 270, width: 8, height: 8), radius: 2, fill: cgColor(225, 29, 72))
    drawText(page.chartLegendA, in: CGRect(x: 259, y: 266, width: 42, height: 16),
             font: font(size: 8.2, weight: .medium), color: nsColor(71, 85, 105), ctx: ctx)
    fillRoundedRect(ctx, rect: CGRect(x: 302, y: 270, width: 8, height: 8), radius: 2, fill: cgColor(59, 130, 246))
    drawText(page.chartLegendB, in: CGRect(x: 313, y: 266, width: 46, height: 16),
             font: font(size: 8.2, weight: .medium), color: nsColor(71, 85, 105), ctx: ctx)

    let plot = CGRect(x: 52, y: 150, width: 294, height: 104)
    for step in 0...3 {
        let y = plot.minY + CGFloat(step) * (plot.height / 3.0)
        ctx.setStrokeColor(cgColor(226, 232, 240))
        ctx.setLineWidth(0.75)
        ctx.move(to: CGPoint(x: plot.minX, y: y))
        ctx.addLine(to: CGPoint(x: plot.maxX, y: y))
        ctx.strokePath()
    }
    let maxVal = max(1.0, (page.chartSeriesA + page.chartSeriesB).max() ?? 100.0)
    let count = max(1, page.chartCategories.count)
    let groupW = plot.width / CGFloat(count)
    var trendPoints: [CGPoint] = []
    for idx in 0..<count {
        let valA = idx < page.chartSeriesA.count ? page.chartSeriesA[idx] : 0
        let valB = idx < page.chartSeriesB.count ? page.chartSeriesB[idx] : 0
        let hA = max(6, CGFloat(valA / maxVal) * (plot.height - 10))
        let hB = max(6, CGFloat(valB / maxVal) * (plot.height - 10))
        let gx = plot.minX + CGFloat(idx) * groupW + groupW * 0.22
        let barW: CGFloat = min(19, groupW * 0.26)
        fillRoundedRect(ctx, rect: CGRect(x: gx, y: plot.minY, width: barW, height: hA), radius: 3, fill: cgColor(225, 29, 72))
        fillRoundedRect(ctx, rect: CGRect(x: gx + barW + 4, y: plot.minY, width: barW, height: hB), radius: 3, fill: cgColor(59, 130, 246))
        trendPoints.append(CGPoint(x: gx + barW + 2, y: plot.minY + hA + 3))
        let cat = page.chartCategories[idx]
        drawText(cat, in: CGRect(x: plot.minX + CGFloat(idx) * groupW, y: 130, width: groupW, height: 16),
                 font: font(size: 8.5, weight: .medium), color: nsColor(100, 116, 139), alignment: .center, ctx: ctx)
    }
    if trendPoints.count >= 2 {
        ctx.saveGState()
        ctx.setStrokeColor(cgColor(245, 158, 11))
        ctx.setLineWidth(1.8)
        ctx.move(to: trendPoints[0])
        for pt in trendPoints.dropFirst() { ctx.addLine(to: pt) }
        ctx.strokePath()
        for pt in trendPoints {
            ctx.setFillColor(cgColor(245, 158, 11))
            ctx.fillEllipse(in: CGRect(x: pt.x - 3, y: pt.y - 3, width: 6, height: 6))
        }
        ctx.restoreGState()
    }

    // Right card: Structured data table with wider first column
    let tableCard = CGRect(x: 376, y: 122, width: bounds.width - 412, height: 168)
    fillRoundedRect(ctx, rect: tableCard, radius: 9, fill: cgColor(255, 255, 255), stroke: cgColor(226, 232, 240))
    drawText(page.tableTitle, in: CGRect(x: 390, y: 266, width: tableCard.width - 28, height: 18),
             font: font(size: 10.5, weight: .bold), color: nsColor(15, 23, 42), ctx: ctx)

    let colCount = max(1, page.tableHeaders.count)
    let tableLeft = tableCard.minX + 12
    let tableW = tableCard.width - 24
    let firstColW = colCount == 4 ? tableW * 0.36 : tableW / CGFloat(colCount)
    let restColW = colCount > 1 ? (tableW - firstColW) / CGFloat(colCount - 1) : tableW
    func colRect(_ idx: Int, y: CGFloat) -> CGRect {
        if idx == 0 {
            return CGRect(x: tableLeft + 6, y: y, width: firstColW - 8, height: 16)
        }
        let x = tableLeft + firstColW + CGFloat(idx - 1) * restColW + 4
        return CGRect(x: x, y: y, width: restColW - 10, height: 16)
    }

    let headerRowRect = CGRect(x: tableLeft, y: 240, width: tableW, height: 20)
    fillRoundedRect(ctx, rect: headerRowRect, radius: 4, fill: cgColor(241, 245, 249))
    for (cIdx, h) in page.tableHeaders.enumerated() {
        drawText(h, in: colRect(cIdx, y: 242),
                 font: font(size: 8.3, weight: .bold), color: nsColor(51, 65, 85),
                 alignment: cIdx == 0 ? .left : .right, ctx: ctx)
    }
    for (rIdx, row) in page.tableRows.prefix(5).enumerated() {
        let ry = CGFloat(217 - rIdx * 21)
        if rIdx % 2 == 1 {
            fillRoundedRect(ctx, rect: CGRect(x: tableLeft, y: ry - 2, width: tableW, height: 20), radius: 3, fill: cgColor(248, 250, 252))
        }
        for (cIdx, val) in row.prefix(colCount).enumerated() {
            let isPositive = val.hasPrefix("+")
            let color = isPositive ? nsColor(5, 150, 105) : nsColor(30, 41, 59)
            drawText(val, in: colRect(cIdx, y: ry),
                     font: font(size: 8.3, weight: cIdx == 0 ? .semibold : .regular, mono: cIdx > 0),
                     color: color, alignment: cIdx == 0 ? .left : .right, ctx: ctx)
        }
    }

    // Bottom dense commentary card
    let bodyCard = CGRect(x: 36, y: 38, width: bounds.width - 72, height: 74)
    fillRoundedRect(ctx, rect: bodyCard, radius: 9, fill: cgColor(255, 255, 255), stroke: cgColor(226, 232, 240))
    drawText(page.bodyTitle, in: CGRect(x: 50, y: 92, width: bodyCard.width - 28, height: 16),
             font: font(size: 10, weight: .bold), color: nsColor(15, 23, 42), ctx: ctx)
    drawText(page.bodyParagraphs.joined(separator: " "), in: CGRect(x: 50, y: 42, width: bodyCard.width - 28, height: 48),
             font: font(size: 9.2), color: nsColor(51, 65, 85), lineSpacing: 2.5, ctx: ctx)

    // Footer
    drawText(page.footerLeft, in: CGRect(x: 36, y: 14, width: 380, height: 16),
             font: font(size: 8.5), color: nsColor(100, 116, 139), ctx: ctx)
    drawText(page.footerRight, in: CGRect(x: bounds.width - 260, y: 14, width: 224, height: 16),
             font: font(size: 8.5), color: nsColor(100, 116, 139), alignment: .right, ctx: ctx)
}

let args = CommandLine.arguments
guard args.count == 2 else {
    fputs("Usage: gen_pdf <bundle.json>\n", stderr)
    exit(2)
}

let data = try Data(contentsOf: URL(fileURLWithPath: args[1]))
let bundle = try JSONDecoder().decode(BundleSpec.self, from: data)

for doc in bundle.docs {
    let url = URL(fileURLWithPath: doc.outputPath)
    try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    var mediaBox = CGRect(x: 0, y: 0, width: 792, height: 540)
    guard let consumer = CGDataConsumer(url: url as CFURL),
          let pdfCtx = CGContext(consumer: consumer, mediaBox: &mediaBox, nil) else {
        fputs("Failed to create PDF context for \(doc.outputPath)\n", stderr)
        exit(1)
    }
    for page in doc.pages {
        pdfCtx.beginPDFPage(nil)
        if page.kind == "cover" {
            renderCoverPage(ctx: pdfCtx, page: page, bounds: mediaBox)
        } else {
            renderDashboardPage(ctx: pdfCtx, page: page, bounds: mediaBox)
        }
        pdfCtx.endPDFPage()
    }
    pdfCtx.closePDF()
}
"""


def write_text(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def write_docx(path: Path, title: str, paragraphs: list[str], table: tuple[list[str], list[list[str]]] | None = None) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
        '</Relationships>'
    )
    content_types = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '</Types>'
    )
    body_parts = [
        f'<w:p><w:r><w:rPr><w:b/><w:sz w:val="32"/></w:rPr><w:t>{escape(title)}</w:t></w:r></w:p>'
    ]
    for para in paragraphs:
        body_parts.append(f'<w:p><w:r><w:t>{escape(para)}</w:t></w:r></w:p>')

    if table:
        headers, rows = table
        tbl_rows = []
        header_cells = "".join(
            f'<w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>{escape(h)}</w:t></w:r></w:p></w:tc>'
            for h in headers
        )
        tbl_rows.append(f"<w:tr>{header_cells}</w:tr>")
        for row in rows:
            cells = "".join(f"<w:tc><w:p><w:r><w:t>{escape(c)}</w:t></w:r></w:p></w:tc>" for c in row)
            tbl_rows.append(f"<w:tr>{cells}</w:tr>")
        body_parts.append(f'<w:tbl>{"".join(tbl_rows)}</w:tbl>')

    document_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
        f'<w:body>{"".join(body_parts)}</w:body>'
        '</w:document>'
    )
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", content_types)
        zf.writestr("_rels/.rels", rels)
        zf.writestr("word/document.xml", document_xml)


def col_name(index: int) -> str:
    n = index
    letters = []
    while True:
        letters.append(chr(65 + (n % 26)))
        n = (n // 26) - 1
        if n < 0:
            break
    return "".join(reversed(letters))


def write_xlsx(path: Path, sheets: list[tuple[str, list[list[str]]]]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    root_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>'
        '</Relationships>'
    )
    shared: list[str] = []
    shared_index: dict[str, int] = {}

    def intern(value: str) -> int:
        if value in shared_index:
            return shared_index[value]
        idx = len(shared)
        shared.append(value)
        shared_index[value] = idx
        return idx

    sheet_overrides = []
    workbook_sheets = []
    workbook_rels = []
    sheet_entries = []

    for idx, (name, rows) in enumerate(sheets, start=1):
        sheet_overrides.append(
            f'<Override PartName="/xl/worksheets/sheet{idx}.xml" '
            'ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
        )
        workbook_sheets.append(f'<sheet name="{escape(name)}" sheetId="{idx}" r:id="rId{idx}"/>')
        workbook_rels.append(
            f'<Relationship Id="rId{idx}" '
            'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" '
            f'Target="worksheets/sheet{idx}.xml"/>'
        )
        rows_xml = []
        for r_idx, row in enumerate(rows, start=1):
            cells_xml = []
            for c_idx, val in enumerate(row):
                s_idx = intern(val)
                ref = f"{col_name(c_idx)}{r_idx}"
                cells_xml.append(f'<c r="{ref}" t="s"><v>{s_idx}</v></c>')
            rows_xml.append(f'<row r="{r_idx}">{"".join(cells_xml)}</row>')
        sheet_xml = (
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
            f'<sheetData>{"".join(rows_xml)}</sheetData>'
            '</worksheet>'
        )
        sheet_entries.append((f"xl/worksheets/sheet{idx}.xml", sheet_xml))

    sst_items = "".join(f"<si><t>{escape(s)}</t></si>" for s in shared)
    shared_strings_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        f'<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="{len(shared)}" uniqueCount="{len(shared)}">'
        f"{sst_items}</sst>"
    )
    workbook_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">'
        f'<sheets>{"".join(workbook_sheets)}</sheets>'
        '</workbook>'
    )
    workbook_rels_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        f'{"".join(workbook_rels)}</Relationships>'
    )
    content_types = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
        '<Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>'
        f'{"".join(sheet_overrides)}</Types>'
    )

    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", content_types)
        zf.writestr("_rels/.rels", root_rels)
        zf.writestr("xl/workbook.xml", workbook_xml)
        zf.writestr("xl/_rels/workbook.xml.rels", workbook_rels_xml)
        zf.writestr("xl/sharedStrings.xml", shared_strings_xml)
        for entry_path, xml_body in sheet_entries:
            zf.writestr(entry_path, xml_body)


def write_svgs(root: Path) -> None:
    pipeline_svg = """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 760 220" width="760" height="220">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0f172a"/>
      <stop offset="100%" stop-color="#1e293b"/>
    </linearGradient>
    <linearGradient id="accent" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#e11d48"/>
      <stop offset="100%" stop-color="#fb7185"/>
    </linearGradient>
  </defs>
  <rect x="0" y="0" width="760" height="220" rx="16" fill="url(#bg)"/>
  <text x="28" y="38" fill="#f8fafc" font-family="-apple-system, BlinkMacSystemFont, sans-serif" font-size="16" font-weight="700">Lumen Zero-Copy Retrieval Pipeline</text>
  <text x="28" y="58" fill="#94a3b8" font-family="-apple-system, BlinkMacSystemFont, sans-serif" font-size="11.5">Persistent Rust SOA Index · FSEvents Watch · On-Demand WebKit &amp; PDFKit Preview</text>

  <rect x="28" y="84" width="154" height="96" rx="12" fill="#1e293b" stroke="#334155"/>
  <text x="44" y="112" fill="#fb7185" font-family="-apple-system, sans-serif" font-size="11" font-weight="700">01 · SCANNER</text>
  <text x="44" y="134" fill="#f1f5f9" font-family="-apple-system, sans-serif" font-size="13" font-weight="600">APFS + FSEvents</text>
  <text x="44" y="156" fill="#94a3b8" font-family="-apple-system, sans-serif" font-size="11">SF_DATALESS Safe</text>

  <path d="M188 132 L212 132" stroke="#fb7185" stroke-width="2.5" stroke-linecap="round"/>
  <polygon points="212,127 222,132 212,137" fill="#fb7185"/>

  <rect x="226" y="84" width="160" height="96" rx="12" fill="#1e293b" stroke="#e11d48" stroke-width="1.5"/>
  <text x="242" y="112" fill="#fb7185" font-family="-apple-system, sans-serif" font-size="11" font-weight="700">02 · CORE ENGINE</text>
  <text x="242" y="134" fill="#f1f5f9" font-family="-apple-system, sans-serif" font-size="13" font-weight="600">Rust Memory Index</text>
  <text x="242" y="156" fill="#34d399" font-family="ui-monospace, monospace" font-size="11">0.79 ms · 144.7 MiB</text>

  <path d="M392 132 L416 132" stroke="#38bdf8" stroke-width="2.5" stroke-linecap="round"/>
  <polygon points="416,127 426,132 416,137" fill="#38bdf8"/>

  <rect x="430" y="84" width="148" height="96" rx="12" fill="#1e293b" stroke="#334155"/>
  <text x="446" y="112" fill="#38bdf8" font-family="-apple-system, sans-serif" font-size="11" font-weight="700">03 · DOCUMENT</text>
  <text x="446" y="134" fill="#f1f5f9" font-family="-apple-system, sans-serif" font-size="13" font-weight="600">PDF / XLSX / DOCX</text>
  <text x="446" y="156" fill="#94a3b8" font-family="-apple-system, sans-serif" font-size="11">Page-Level FTS5</text>

  <path d="M584 132 L608 132" stroke="#34d399" stroke-width="2.5" stroke-linecap="round"/>
  <polygon points="608,127 618,132 608,137" fill="#34d399"/>

  <rect x="622" y="84" width="110" height="96" rx="12" fill="url(#accent)"/>
  <text x="636" y="116" fill="#fff1f2" font-family="-apple-system, sans-serif" font-size="11" font-weight="700">04 · NATIVE</text>
  <text x="636" y="138" fill="#ffffff" font-family="-apple-system, sans-serif" font-size="13" font-weight="700">AppKit UI</text>
  <text x="636" y="158" fill="#ffe4e6" font-family="-apple-system, sans-serif" font-size="11">⌘Y / Space</text>
</svg>
"""
    write_text(root / "Engineering/diagrams/lumen-pipeline.svg", pipeline_svg)

    qingshan_svg = """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 740 230" width="740" height="230">
  <defs>
    <linearGradient id="qsbg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0f172a"/>
      <stop offset="100%" stop-color="#172554"/>
    </linearGradient>
  </defs>
  <rect x="0" y="0" width="740" height="230" rx="16" fill="url(#qsbg)"/>
  <text x="26" y="36" fill="#f8fafc" font-family="PingFang SC, -apple-system, sans-serif" font-size="15.5" font-weight="700">青山科技 · 本地知识库与私有检索拓扑（2026 合成方案）</text>
  <text x="26" y="56" fill="#94a3b8" font-family="PingFang SC, -apple-system, sans-serif" font-size="11">离线数据不出内网 · Rust 毫秒索引 · 本地 Gemma 2 + oMLX 推理协同</text>

  <rect x="26" y="80" width="206" height="114" rx="12" fill="#1e293b" stroke="#334155"/>
  <text x="42" y="106" fill="#fb7185" font-family="PingFang SC, sans-serif" font-size="11" font-weight="700">数据源层 · 167 万文档</text>
  <text x="42" y="128" fill="#f1f5f9" font-family="PingFang SC, sans-serif" font-size="12.5" font-weight="600">PDF / Excel / Word / MD</text>
  <text x="42" y="150" fill="#cbd5e1" font-family="PingFang SC, sans-serif" font-size="11">• 云盘占位零静默下载</text>
  <text x="42" y="170" fill="#cbd5e1" font-family="PingFang SC, sans-serif" font-size="11">• FSEvents 毫秒级增量同步</text>

  <path d="M238 137 L264 137" stroke="#fb7185" stroke-width="2.5" stroke-linecap="round"/>
  <polygon points="264,132 274,137 264,142" fill="#fb7185"/>

  <rect x="278" y="80" width="206" height="114" rx="12" fill="#1e293b" stroke="#e11d48" stroke-width="1.5"/>
  <text x="294" y="106" fill="#38bdf8" font-family="PingFang SC, sans-serif" font-size="11" font-weight="700">检索内核 · 0.79 ms</text>
  <text x="294" y="128" fill="#f1f5f9" font-family="PingFang SC, sans-serif" font-size="12.5" font-weight="600">全拼 / 首字母 + 语义召回</text>
  <text x="294" y="150" fill="#cbd5e1" font-family="PingFang SC, sans-serif" font-size="11">• 常驻内存 144.7 MiB</text>
  <text x="294" y="170" fill="#34d399" font-family="PingFang SC, sans-serif" font-size="11">• 100% 本地回环 zero-telemetry</text>

  <path d="M490 137 L516 137" stroke="#34d399" stroke-width="2.5" stroke-linecap="round"/>
  <polygon points="516,132 526,137 516,142" fill="#34d399"/>

  <rect x="530" y="80" width="184" height="114" rx="12" fill="#1e293b" stroke="#334155"/>
  <text x="546" y="106" fill="#34d399" font-family="PingFang SC, sans-serif" font-size="11" font-weight="700">效率交互层 · 原生呈现</text>
  <text x="546" y="128" fill="#f1f5f9" font-family="PingFang SC, sans-serif" font-size="12.5" font-weight="600">Quick Switch + ⌘Y 预览</text>
  <text x="546" y="150" fill="#cbd5e1" font-family="PingFang SC, sans-serif" font-size="11">• 多表 Excel / PDF 页跳转</text>
  <text x="546" y="170" fill="#cbd5e1" font-family="PingFang SC, sans-serif" font-size="11">• 划词翻译与 ⌘↵ 原位替换</text>
</svg>
"""
    write_text(root / "Clients/Qingshan/diagrams/qingshan-topology.svg", qingshan_svg)


def generate_pdfs(root: Path) -> None:
    import json

    bundle = {
        "docs": [
            {
                "outputPath": str(root / "Q4-Planning/2026-Q4-产品规划与财务复盘.pdf"),
                "pages": [
                    {
                        "kind": "cover",
                        "title": "2026 第四季度\n产品规划与经营复盘",
                        "subtitle": "核心检索体验升级 · 商业化里程碑 · 全渠道交付节奏（合成演示文档）",
                        "badge": "Q4 执行简报",
                        "footerLeft": "Lumen Workspace · 合成演示数据",
                        "footerRight": "第 1 页 · 封面概览",
                        "kpis": [
                            {"label": "年度累计合同额", "value": "¥152.4M", "delta": "+31.8% 同比"},
                            {"label": "活跃工作区留存", "value": "94.6%", "delta": "+4.2 pt"},
                            {"label": "P95 检索延迟", "value": "0.79 ms", "delta": "167 万实盘"},
                        ],
                        "chartTitle": "",
                        "chartCategories": [],
                        "chartSeriesA": [],
                        "chartSeriesB": [],
                        "chartLegendA": "",
                        "chartLegendB": "",
                        "tableTitle": "",
                        "tableHeaders": [],
                        "tableRows": [],
                        "bodyTitle": "简报导读与目录索引",
                        "bodyParagraphs": [
                            "本报告汇总 2026 年产品研发交付、重点客户部署及财务达成概况。",
                            "第 2 页呈现第四季度经营数据看板、区域增长明细与关键经营结论；第 3 页列出风险缓释及合规验收计划。"
                        ],
                        "highlightNote": "",
                    },
                    {
                        "kind": "dashboard",
                        "title": "2026 Q4 季度营收达成与产品交付看板",
                        "subtitle": "全业务线实收确认 · 华东与华南核心区域领跑 · 本地 AI 工作流贡献新增订阅",
                        "badge": "第 2 页 · 核心复盘",
                        "footerLeft": "2026-Q4-产品规划与财务复盘.pdf · 100% 合成演示报告",
                        "footerRight": "第 2 页 / 共 3 页 · 财务核验已锁定",
                        "kpis": [
                            {"label": "Q4 季度营收实收", "value": "¥48.6M", "delta": "+34.2% 同比增长"},
                            {"label": "年度目标预算完成率", "value": "108.4%", "delta": "+¥3.8M 超额达成"},
                            {"label": "企业版续约净留存", "value": "124.5%", "delta": "+6.1 pt 环比提升"},
                        ],
                        "chartTitle": "Q1–Q4 季度营收 vs 目标对比（百万元）",
                        "chartCategories": ["Q1", "Q2", "Q3", "Q4"],
                        "chartSeriesA": [29.4, 34.8, 41.2, 48.6],
                        "chartSeriesB": [28.0, 33.5, 39.0, 44.8],
                        "chartLegendA": "实收",
                        "chartLegendB": "预算目标",
                        "tableTitle": "重点业务单元 Q4 收入贡献明细",
                        "tableHeaders": ["业务单元", "Q4 实收", "预算目标", "同比增速"],
                        "tableRows": [
                            ["华东企业大区", "¥19.8M", "¥18.0M", "+38.4%"],
                            ["华南创新客户组", "¥12.4M", "¥11.5M", "+33.1%"],
                            ["华北政企交付部", "¥9.6M", "¥9.2M", "+29.0%"],
                            ["开发者原生生态", "¥6.8M", "¥6.1M", "+41.5%"],
                            ["汇总合计", "¥48.6M", "¥44.8M", "+34.2%"],
                        ],
                        "bodyTitle": "核心结论 · 季度营收增长驱动力复盘",
                        "bodyParagraphs": [
                            "第四季度实现季度营收 ¥48.6M，同比增长 34.2%，创全年单季新高。",
                            "增长主要由 Quick Switch 弹窗秒切与离线 Gemma 2 检索套件带动的团队扩容贡献；华东与华南区新签周期缩短 28%，预计 2027 Q1 延续高留存态势。"
                        ],
                        "highlightNote": "经营摘要：2026 Q4 季度营收 ¥48.6M（达成率 108.4%），超出季度营收基准目标 ¥3.8M。",
                    },
                    {
                        "kind": "dashboard",
                        "title": "2027 Q1 交付风险治理与资源排期矩阵",
                        "subtitle": "零遥测隐私基线 · 跨版本权限签名固化 · 全量百万级索引压测归档",
                        "badge": "第 3 页 · 治理与排期",
                        "footerLeft": "2026-Q4-产品规划与财务复盘.pdf · 内部治理清单",
                        "footerRight": "第 3 页 / 共 3 页",
                        "kpis": [
                            {"label": "P0 阻塞项清零率", "value": "100%", "delta": "连续 4 迭代达成"},
                            {"label": "CI 自动化回归覆盖", "value": "342 项", "delta": "含 GUI 与 Rust 核心"},
                            {"label": "内存预算上线红线", "value": "< 150 MiB", "delta": "1.67M 文件实测 144.7"},
                        ],
                        "chartTitle": "各阶段工程投入占比分布",
                        "chartCategories": ["索引核", "交互层", "本地AI", "安全测试"],
                        "chartSeriesA": [36, 28, 22, 14],
                        "chartSeriesB": [32, 26, 24, 18],
                        "chartLegendA": "Q4实际",
                        "chartLegendB": "Q1规划",
                        "tableTitle": "关键风控检查点与责任团队",
                        "tableHeaders": ["治理事项", "验证指标", "目标周期", "状态"],
                        "tableRows": [
                            ["云盘零静默拉取", "SF_DATALESS", "W1–W2", "+已锁定"],
                            ["密码框硬隔离", "AX 敏标记校验", "W2–W3", "+已锁定"],
                            ["Excel 多表跳转", "16 MB 解析预算", "W3–W4", "+已上线"],
                            ["离线语义量化", "768d 向量 <1 GiB", "W5–W6", "+已压测"],
                            ["发布签名归档", "SHA256SUMS", "W7", "+待发布"],
                        ],
                        "bodyTitle": "下阶段运营准则",
                        "bodyParagraphs": [
                            "所有新增桌面端交互均须通过热点路径零额外 I/O 审计，并保持跨版本本地签名延续性，确保辅助功能与目录权限升级无感保留。"
                        ],
                        "highlightNote": "工程底线：严禁后台扫描触碰在线占位文件，核心内存增量保持线性可控。",
                    },
                ],
            },
            {
                "outputPath": str(root / "Q4-Planning/Q4-Product-Roadmap-2026.pdf"),
                "pages": [
                    {
                        "kind": "cover",
                        "title": "Q4 Product Roadmap\n& Executive Review",
                        "subtitle": "Whole-Disk Search · Quick Switch Workflows · Private On-Device AI (Synthetic Demo)",
                        "badge": "Q4 ROADMAP 2026",
                        "footerLeft": "Lumen Workspace · Synthetic Corpus",
                        "footerRight": "Page 1 · Executive Cover",
                        "kpis": [
                            {"label": "Indexed Corpus Target", "value": "1.67M", "delta": "0.79 ms p50"},
                            {"label": "Memory Footprint", "value": "144.7 MiB", "delta": "Linear SoA"},
                            {"label": "Release Velocity", "value": "46 Builds", "delta": "Zero regressions"},
                        ],
                        "chartTitle": "",
                        "chartCategories": [],
                        "chartSeriesA": [],
                        "chartSeriesB": [],
                        "chartLegendA": "",
                        "chartLegendB": "",
                        "tableTitle": "",
                        "tableHeaders": [],
                        "tableRows": [],
                        "bodyTitle": "Document Scope & Reading Guide",
                        "bodyParagraphs": [
                            "This synthetic executive report summarizes Q4 engineering deliverables, enterprise adoption telemetry, and regional commercial execution.",
                            "Turn to Page 2 for quarterly KPI scorecards, revenue performance charts, and commercial sign-off targets."
                        ],
                        "highlightNote": "",
                    },
                    {
                        "kind": "dashboard",
                        "title": "Q4 Revenue Milestone & Commercial Dashboard",
                        "subtitle": "Verified enterprise rollout across EMEA, North America, and APAC teams",
                        "badge": "Page 2 · Key Metrics",
                        "footerLeft": "Q4-Product-Roadmap-2026.pdf · Synthetic Enterprise Brief",
                        "footerRight": "Page 2 of 3 · Signed Off",
                        "kpis": [
                            {"label": "Q4 Net ARR Added", "value": "$12.8M", "delta": "+38.5% YoY Growth"},
                            {"label": "Target Attainment", "value": "109.2%", "delta": "+$1.1M Above Plan"},
                            {"label": "Enterprise Retention", "value": "97.4%", "delta": "+3.8 pt QoQ"},
                        ],
                        "chartTitle": "Quarterly ARR Progression ($M)",
                        "chartCategories": ["Q1", "Q2", "Q3", "Q4"],
                        "chartSeriesA": [7.2, 8.9, 10.6, 12.8],
                        "chartSeriesB": [7.0, 8.5, 10.0, 11.7],
                        "chartLegendA": "Actual",
                        "chartLegendB": "Target",
                        "tableTitle": "Regional Segment Breakdown",
                        "tableHeaders": ["Segment", "Q4 Actual", "Q4 Plan", "YoY Delta"],
                        "tableRows": [
                            ["North America", "$5.6M", "$5.1M", "+41.2%"],
                            ["Western Europe", "$3.4M", "$3.1M", "+35.6%"],
                            ["APAC Enterprise", "$2.5M", "$2.3M", "+39.4%"],
                            ["Developer Direct", "$1.3M", "$1.2M", "+33.0%"],
                            ["Total Consolidated", "$12.8M", "$11.7M", "+38.5%"],
                        ],
                        "bodyTitle": "Executive Analysis · Revenue Milestone Attainment",
                        "bodyParagraphs": [
                            "Strong enterprise seat expansion propelled Q4 past our primary revenue milestone of $12.8M net ARR, beating baseline guidance by 9.2%.",
                            "Adoption of Quick Switch inside Open/Save sheets and offline Gemma 2 retrieval cut onboarding time by 42% while preserving strict zero-telemetry privacy guarantees."
                        ],
                        "highlightNote": "Q4 revenue milestone: $12.8M net ARR (+38.5% YoY) verified ahead of year-end freeze.",
                    },
                    {
                        "kind": "dashboard",
                        "title": "Q1 Readiness, Security Audit & Indexing Benchmarks",
                        "subtitle": "Apple Silicon M-series performance gates · Zero silent cloud hydration",
                        "badge": "Page 3 · Engineering Gate",
                        "footerLeft": "Q4-Product-Roadmap-2026.pdf · Verification Gate",
                        "footerRight": "Page 3 of 3",
                        "kpis": [
                            {"label": "Spotlight CLI Speedup", "value": "6.0x", "delta": "p95 latency ratio"},
                            {"label": "GUI Service Latency", "value": "0.031 ms", "delta": "p95 warm lookup"},
                            {"label": "Vector Scoring Speed", "value": "5.65 ms", "delta": "699K x 768d vectors"},
                        ],
                        "chartTitle": "Latency Reduction (ms)",
                        "chartCategories": ["v0.4", "v0.5", "v0.6", "v0.7"],
                        "chartSeriesA": [8.4, 3.2, 1.4, 0.79],
                        "chartSeriesB": [9.0, 4.1, 2.1, 1.2],
                        "chartLegendA": "p50",
                        "chartLegendB": "p95",
                        "tableTitle": "Release Verification Gates",
                        "tableHeaders": ["Gate", "Metric", "Window", "Status"],
                        "tableRows": [
                            ["SF_DATALESS", "0 cloud pulls", "Always", "+Verified"],
                            ["Password AX", "Secure abort", "Always", "+Verified"],
                            ["PDF Page Jump", "Page FTS5", "v0.7.1", "+Shipped"],
                            ["Multi-Sheet", "16 MB cap", "v0.7.1", "+Shipped"],
                            ["Auto-Update", "24h rollback", "v0.7.1", "+Shipped"],
                        ],
                        "bodyTitle": "Operational Sign-Off",
                        "bodyParagraphs": [
                            "All release artifacts are checksummed via SHA256SUMS and gated by real offscreen AppKit/WKWebView smoke verification."
                        ],
                        "highlightNote": "Architecture Sign-Off: Zero hot-path allocations added; memory scaling remains strictly linear up to 1.67M items.",
                    },
                ],
            },
            {
                "outputPath": str(root / "Clients/Qingshan/青山-2026-交付方案.pdf"),
                "pages": [
                    {
                        "kind": "cover",
                        "title": "青山科技\n2026 私有检索交付方案",
                        "subtitle": "百万文件离线索引 · 文件弹窗秒切 · 本地大模型问答（合成客户文档）",
                        "badge": "青山项目 · Qingshan",
                        "footerLeft": "青山科技合成项目文档 · 零真实个人隐私数据",
                        "footerRight": "第 1 页 · 方案封面",
                        "kpis": [
                            {"label": "覆盖终端规模", "value": "1,200 台", "delta": "Apple Silicon"},
                            {"label": "单机平均文档量", "value": "85 万份", "delta": "< 1 ms 响应"},
                            {"label": "私有网络隔离", "value": "100%", "delta": "零外网上传"},
                        ],
                        "chartTitle": "",
                        "chartCategories": [],
                        "chartSeriesA": [],
                        "chartSeriesB": [],
                        "chartLegendA": "",
                        "chartLegendB": "",
                        "tableTitle": "",
                        "tableHeaders": [],
                        "tableRows": [],
                        "bodyTitle": "项目背景与验收目标",
                        "bodyParagraphs": [
                            "本交付方案面向青山科技研发与法务团队，解决跨目录设计稿、合同 Word 与财务 Excel 的离线毫秒级查找与页面直达预览。"
                        ],
                        "highlightNote": "",
                    },
                    {
                        "kind": "dashboard",
                        "title": "青山项目分期实施与季度营收效益测算",
                        "subtitle": "一期文件引擎部署 · 二期多模态文档预览 · 内部效率收益量化看板",
                        "badge": "第 2 页 · 实施看板",
                        "footerLeft": "青山-2026-交付方案.pdf · 合成演示文件",
                        "footerRight": "第 2 页 / 共 2 页",
                        "kpis": [
                            {"label": "日均检索提效", "value": "38 分钟", "delta": "每人每日节省"},
                            {"label": "项目交付预算", "value": "¥1.68M", "delta": "按期分批验收"},
                            {"label": "文档解析覆盖", "value": "99.2%", "delta": "PDF/DOCX/XLSX"},
                        ],
                        "chartTitle": "各阶段部署终端数量爬坡（台）",
                        "chartCategories": ["M1", "M2", "M3", "M4"],
                        "chartSeriesA": [120, 380, 760, 1200],
                        "chartSeriesB": [100, 350, 720, 1200],
                        "chartLegendA": "上线",
                        "chartLegendB": "计划",
                        "tableTitle": "项目里程碑验收矩阵",
                        "tableHeaders": ["阶段", "核心交付物", "目标日期", "验收状态"],
                        "tableRows": [
                            ["T1 基础索引", "拼音秒搜", "10/15", "+已验收"],
                            ["T2 弹窗秒切", "Quick Switch", "11/05", "+已验收"],
                            ["T3 文档预览", "PDF 页高亮", "11/25", "+联调中"],
                            ["T4 离线 AI", "oMLX 问答", "12/15", "+排期中"],
                        ],
                        "bodyTitle": "青山项目交付结论",
                        "bodyParagraphs": [
                            "通过本地化部署 Lumen 常驻引擎，青山科技在完全断开外网的办公区实现了全拼/首字母毫秒检索与多工作表 Excel 离线预览。"
                        ],
                        "highlightNote": "交付确认：青山项目三期验收通过后，预计全年为业务团队节省超 14,000 工时检索损耗。",
                    },
                ],
            },
        ]
    }

    with tempfile.TemporaryDirectory(prefix="lumen-pdf-gen-") as tmp:
        tmp_path = Path(tmp)
        swift_src = tmp_path / "gen_pdf.swift"
        bin_path = tmp_path / "gen_pdf"
        spec_path = tmp_path / "spec.json"
        swift_src.write_text(SWIFT_PDF_GENERATOR, encoding="utf-8")
        spec_path.write_text(json.dumps(bundle, ensure_ascii=False), encoding="utf-8")
        subprocess.run(
            ["/usr/bin/xcrun", "swiftc", "-O", str(swift_src), "-o", str(bin_path)],
            check=True,
            timeout=60,
        )
        subprocess.run([str(bin_path), str(spec_path)], check=True, timeout=60)


def create_corpus(root: Path) -> list[Path]:
    root = root.expanduser().resolve()
    if root.exists():
        shutil.rmtree(root)
    root.mkdir(parents=True, exist_ok=True)

    write_svgs(root)
    generate_pdfs(root)

    # 1. Q4-Planning/
    write_docx(
        root / "Q4-Planning/Q4-核心产品规划评审纪要.docx",
        "2026 Q4 核心产品规划与季度营收评审纪要",
        [
            "评审结论：第四季度整体季度营收达到 ¥48.6M，同比增长 34.2%，超越既定目标基准 ¥3.8M。",
            "核心产品线在本季度完成三项关键交付：Quick Switch 弹窗秒切、多表 Excel 离线高亮预览以及 60 秒新鲜剪贴板边界保护。",
            "下一步重点：联合华东与华南交付团队推进企业知识库离线 Gemma 2 模型与本地 oMLX 问答链路压测（年度复盘口径 ¥48.6M）。",
        ],
        table=(
            ["模块", "负责人", "Q4 进展", "关联指标"],
            [
                ["全盘检索内核", "系统组", "已上线 v0.7.1", "0.79 ms / 167 万文件"],
                ["弹窗 Quick Switch", "桌面端组", "零剪贴板污染", "华东交付效率 +42%"],
                ["本地 AI 与搜图", "算法组", "Gemma 2 + oMLX", "离线季度营收贡献 ¥14.2M"],
            ],
        ),
    )

    write_text(
        root / "Q4-Planning/Q4-发布节奏清单.md",
        """# Q4 发布节奏清单（2026）

- **目标锚点**：支撑 Q4 季度营收冲刺 ¥48.6M 与企业版跨平台续约。
- **v0.7.0**：上线独立「常用短语」库、`⌘↵` 划词原位替换与 60s 剪贴板新鲜度防护。
- **v0.7.1**：增强多工作表 Excel 自动跳页、PDF 匹配页琥珀色高亮以及签名回滚自动更新。
""",
    )

    write_text(
        root / "Q4-Planning/Q4-季度营收看板说明.md",
        """# Q4 季度营收看板指标口径说明

本看板统一采用净实收确认口径统计 2026 Q1–Q4 季度营收与预算达成率：

| 季度 | 实收金额 | 预算目标 | 达成率 |
| :--- | ---: | ---: | ---: |
| Q1 | ¥29.4M | ¥28.0M | 105.0% |
| Q2 | ¥34.8M | ¥33.5M | 103.9% |
| Q3 | ¥41.2M | ¥39.0M | 105.6% |
| Q4 | ¥48.6M | ¥44.8M | 108.4% |
""",
    )

    write_text(
        root / "Q4-Planning/Q4-Milestone-Tracker.md",
        """# Q4 Milestone Tracker (2026)

Tracking final engineering & commercial sign-off toward the **$12.8M Q4 revenue milestone**.

- [x] Core Rust SoA name engine benchmarked at `0.79 ms` p50 across 1.67M disk items
- [x] Matched-page PDF amber highlight and adaptive floating Quick Look panel
- [x] Multi-sheet `.xlsx` automatic sheet switching for search evidence hits
- [x] Enterprise seat expansion exceeding the Q4 **$12.8M revenue milestone** (+38.5% YoY)
""",
    )

    write_text(
        root / "Q4-Planning/Release-Readiness-Checklist.md",
        """# Release Readiness Checklist — v0.7.1

All verification gates passed ahead of the Q4 commercial freeze and **revenue milestone** audit:

1. `cargo test --locked` — full Rust & FFI indexing/query suite green.
2. `scripts/smoke-launcher.py` — offscreen AppKit & WKWebView preview checks passed.
3. Cloud placeholder protection (`SF_DATALESS`) verified with zero silent materialization.
""",
    )

    # 2. Finance/
    write_xlsx(
        root / "Finance/2026-预算与季度营收对比.xlsx",
        [
            (
                "概览",
                [
                    ["业务单元", "Q4 实收", "预算目标", "同比"],
                    ["华东企业大区", "¥19.8M", "¥18.0M", "+38.4%"],
                    ["华南创新客户组", "¥12.4M", "¥11.5M", "+33.1%"],
                    ["华北政企交付部", "¥9.6M", "¥9.2M", "+29.0%"],
                    ["开发者原生生态", "¥6.8M", "¥6.1M", "+41.5%"],
                    ["季度营收合计", "¥48.6M", "¥44.8M", "+34.2%"],
                    ["研发与算力预算", "¥3.45M", "¥3.60M", "-4.2%"],
                    ["安全与签名基建", "¥0.74M", "¥0.75M", "-1.3%"],
                ],
            ),
            (
                "华东区域",
                [
                    ["城市中心", "签约数", "Q4 实收", "状态"],
                    ["上海张江", "42 家", "¥9.2M", "超额"],
                    ["杭州滨江", "31 家", "¥6.1M", "超额"],
                    ["苏州园区", "24 家", "¥4.5M", "超额"],
                ],
            ),
            (
                "Q4 Budget",
                [
                    ["Cost Center", "Budget", "Actual", "Delta"],
                    ["Core Engine", "$420K", "$398K", "-5.1%"],
                    ["Local AI Lab", "$185K", "$176K", "-4.8%"],
                    ["QA Matrix", "$96K", "$91K", "-4.8%"],
                ],
            ),
        ],
    )

    write_xlsx(
        root / "Finance/Q4-Budget-Forecast.xlsx",
        [
            (
                "Summary",
                [
                    ["Region", "Q4 Target", "Q4 Forecast", "Attainment", "Note"],
                    ["North America", "$5,100,000", "$5,600,000", "109.8%", "Above revenue milestone"],
                    ["Western Europe", "$3,100,000", "$3,400,000", "109.7%", "Enterprise renewal"],
                    ["APAC Enterprise", "$2,300,000", "$2,500,000", "108.7%", "Qingshan expansion"],
                    ["Developer Direct", "$1,200,000", "$1,300,000", "108.3%", "Organic growth"],
                ],
            ),
            (
                "Q4 Budget",
                [
                    ["Department", "Approved Budget", "Committed", "Remaining"],
                    ["Desktop & AppKit", "$380,000", "$362,000", "$18,000"],
                    ["Rust Core Search", "$310,000", "$295,000", "$15,000"],
                    ["Security & Privacy", "$140,000", "$131,000", "$9,000"],
                ],
            ),
            (
                "Regional Mix",
                [
                    ["Tier", "Share", "YoY Change"],
                    ["Enterprise", "64.2%", "+39.4%"],
                    ["Team Workspace", "25.7%", "+34.8%"],
                    ["Developer", "10.1%", "+33.0%"],
                ],
            ),
        ],
    )

    write_xlsx(
        root / "Finance/部门费用预算表.xlsx",
        [
            (
                "费用明细",
                [
                    ["部门名称", "人力预算", "云与硬件预算", "差旅预算", "合计预算"],
                    ["桌面端工程部", "¥4,200,000", "¥480,000", "¥120,000", "¥4,800,000"],
                    ["核心引擎组", "¥3,800,000", "¥620,000", "¥90,000", "¥4,510,000"],
                    ["测试与发布组", "¥1,950,000", "¥310,000", "¥65,000", "¥2,325,000"],
                ],
            ),
            (
                "汇总",
                [
                    ["年度科目", "预算总额", "已执行", "剩余额度"],
                    ["2026 研发总预算", "¥11,635,000", "¥10,980,000", "¥655,000"],
                ],
            ),
        ],
    )

    write_docx(
        root / "Finance/Q4-预算审批意见.docx",
        "2026 第四季度专项预算审批意见书",
        [
            "审批结论：原则同意 2026 Q4 研发与算力增补预算 ¥3,450,000，重点保障百万级磁盘索引与离线 Gemma 2 量化评估。",
            "财务复核：结合当前季度营收 ¥48.6M 的超额达成表现，研发费用率控制在 19.8%，整体现金流充裕健康。",
        ],
    )

    write_docx(
        root / "Finance/华东区季度营收复盘.docx",
        "2026 Q4 华东区域季度营收复盘报告",
        [
            "华东大区第四季度实现季度营收 ¥19.8M，占全公司总盘子的 40.7%，预算达成率 110.0%。",
            "上海张江与杭州滨江两大集群在文件弹窗秒切与隐私安全合规评测中表现突出。",
        ],
    )

    write_text(
        root / "Finance/2026-研发预算明细.md",
        """# 2026 研发预算明细与执行跟踪

- 2026 全年研发预算严格对齐季度营收节奏，Q4 重点投向 Rust 常驻内存压缩与 Apple Silicon 本地推理。
- 实测 1.67M 文件内存从 192 MiB 压降至 **144.7 MiB**，显著降低企业终端硬件升级预算压力。
""",
    )

    write_text(
        root / "Finance/华东区预算复盘.md",
        """# 华东区 Q4 预算与交付复盘

- 华东区 Q4 预算执行率 **96.8%**，同时超额完成季度营收目标 **¥1.8M**。
- 重点交付包含 `Clients/Qingshan` 青山科技千人级本地检索工作区试点。
""",
    )

    write_text(
        root / "Finance/财务预算归档/Q3-预算结转记录.md",
        """# Q3 至 Q4 财务预算结转记录

- 结转未动用测试设备预算 ¥215,000 至 Q4 苹果芯片真机兼容性验证专项。
""",
    )

    # 3. Engineering/
    write_text(
        root / "Engineering/Architecture-Overview.md",
        """# Lumen Architecture Overview

![Lumen Zero-Copy Retrieval Pipeline](./diagrams/lumen-pipeline.svg)

Lumen combines a persistent **Rust** in-memory name index with an **AppKit / SwiftUI** native launcher and on-demand offline document previewers.

## Verified Performance Highlights

| Metric | Scale | Observed Result |
| :--- | :--- | :--- |
| Pinyin Initials Lookup | 1,667,692 real disk files | **0.79 ms** median (`144.7 MiB` RAM) |
| Persistent Service Query | 150 interleaved runs | **0.013 ms** p50 / **0.031 ms** p95 |
| Vector Semantic Scoring | 699,050 × 768d vectors | **5.65 ms** (38× faster) |

Engineering delivery on v0.7.1 directly enabled the Q4 **$12.8M revenue milestone** across enterprise Apple Silicon deployments.
""",
    )

    write_docx(
        root / "Engineering/Executive-Brief-2026.docx",
        "Lumen v0.7.1 Engineering & Commercial Brief",
        [
            "Lumen v0.7.1 delivers sub-millisecond whole-disk search, Open/Save Quick Switch, selection pass-through, and offline Gemma 2 AI on Apple Silicon.",
            "Enterprise adoption in Q4 anchored the $12.8M revenue milestone while upholding four strict privacy boundaries (zero telemetry, zero silent iCloud downloads).",
        ],
    )

    write_text(
        root / "Engineering/Q4-架构升级规划.md",
        """# Q4 架构升级规划（v0.7.x）

- 围绕百万级全盘文件常驻内存控制与零拷贝 FFI 传输，支撑 Q4 季度营收目标达成。
- 完成 `DocumentPreviewRenderer` 对 Markdown、Word、多工作表 Excel 与 PDF 页码定位的统一渲染。
""",
    )

    # 4. Clients/Qingshan/
    write_text(
        root / "Clients/Qingshan/青山客户项目方案-2026.md",
        """# 青山科技 · 本地检索方案（2026）

![青山科技本地检索架构](./diagrams/qingshan-topology.svg)

为**青山科技**研发、法务与项目管理团队打造的 100% 离线桌面极速检索工作台，无需上传云端即可在百万文档中毫秒定位并直接阅读。

## 核心交付收益

| 能力维度 | 实测指标 | 业务价值 |
| :--- | :--- | :--- |
| **全盘拼音 / 首字母秒搜** | **0.79 ms**（167 万文件） | 输入 `qingshan` 或 `qs` 瞬时命中目标文档 |
| **文件弹窗秒切 (Quick Switch)** | **零剪贴板污染** | 打开/保存对话框回车直达项目目录 |
| **多格式离线直览** | `⌘Y` / `空格` | Markdown / Word / 多表 Excel / PDF 页内高亮 |
| **数据与云盘安全边界** | **0 次偷下载** | 严守 `SF_DATALESS` 云占位零自动拉取 |

## 阶段排期

1. **T1 基础索引**：覆盖 macOS 全盘与青山研发共享文档目录（已完成）。
2. **T2 弹窗与划词**：打通浏览器、Antigravity 与文本编辑器的划词 `tr` / `qa` 直通。
3. **T3 离线语义**：接入本机 `oMLX` 与内置 **Gemma 2** 图像/全文检索。
""",
    )

    write_xlsx(
        root / "Clients/Qingshan/青山项目排期与预算.xlsx",
        [
            (
                "里程碑排期",
                [
                    ["编号", "交付里程碑", "计划日期", "负责团队", "状态"],
                    ["M1", "全盘索引与中文拼音适配", "2026-10-15", "核心引擎组", "已验收"],
                    ["M2", "文件弹窗 Quick Switch 部署", "2026-11-05", "桌面端组", "已验收"],
                    ["M3", "PDF / Excel 离线内嵌预览", "2026-11-25", "文档组", "联调中"],
                    ["M4", "oMLX 本地大模型问答联调", "2026-12-15", "算法组", "排期中"],
                ],
            ),
            (
                "项目预算",
                [
                    ["预算科目", "金额", "占比", "备注"],
                    ["软件交付与定制", "¥980,000", "58.3%", "含签名打包"],
                    ["离线模型微调适配", "¥450,000", "26.8%", "Gemma 2 量化"],
                    ["年度维保与培训", "¥250,000", "14.9%", "7x24 响应"],
                ],
            ),
        ],
    )

    write_docx(
        root / "Clients/Qingshan/青山架构评审会议纪要.docx",
        "青山科技架构评审会议纪要（2026-11）",
        [
            "与会方确认：全部文件索引与语义向量均严格落盘在本地加密工作区，绝不向任何外部服务器发送文件名或正文片段。",
            "验收测试表明：使用 qingshan 拼音检索能在 1 ms 内返回所有关联方案、排期表与交付 PDF。",
        ],
    )

    write_text(
        root / "Clients/Qingshan/青山二期需求清单.md",
        """# 青山项目二期需求清单

- 支持项目别名 `qs` 一键锁定 `Clients/Qingshan` 目录范围搜索。
- 深化 `.xlsx` 多工作表预算自动定位与 `.pdf` 匹配页琥珀高亮。
""",
    )

    write_text(
        root / "Clients/Qingshan/青山上线验收清单.md",
        """# 青山上线验收清单

- [x] `qingshan` 全拼与 `qs` 首字母召回率 100%
- [x] 云盘在线文件零静默下载验证通过
- [x] 1,200 台 Apple Silicon 办公机签名包部署就绪
""",
    )

    return sorted(p for p in root.rglob("*") if p.is_file())


def main() -> int:
    parser = argparse.ArgumentParser(description="Create a synthetic, zero-PII bilingual demo corpus for Lumen.")
    parser.add_argument(
        "--output",
        "--root",
        dest="output",
        type=Path,
        default=Path.home() / "Documents/Lumen-Demo",
        help="Target directory for the synthetic workspace corpus (default: ~/Documents/Lumen-Demo)",
    )
    args = parser.parse_args()
    files = create_corpus(args.output)
    print(f"Created {len(files)} synthetic demo files in {args.output.expanduser().resolve()}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
