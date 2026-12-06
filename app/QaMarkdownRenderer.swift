import AppKit

/// Pure-AppKit, streaming-safe Markdown to `NSAttributedString` renderer for `qa` answers.
/// Uses dynamic system colors (automatic Light/Dark adaptation), strips raw Markdown syntax,
/// never executes HTML or fetches remote URLs, and tolerates unclosed fences mid-stream.
enum QaMarkdownRenderer {
    private static let baseFontSize: CGFloat = 13
    private static let codeFontSize: CGFloat = 12

    private static var bodyFont: NSFont { .systemFont(ofSize: baseFontSize) }
    private static var boldFont: NSFont { .systemFont(ofSize: baseFontSize, weight: .bold) }
    private static var italicFont: NSFont { NSFontManager.shared.convert(bodyFont, toHaveTrait: .italicFontMask) }
    private static var boldItalicFont: NSFont { NSFontManager.shared.convert(boldFont, toHaveTrait: .italicFontMask) }
    private static var monoFont: NSFont { .monospacedSystemFont(ofSize: codeFontSize, weight: .regular) }
    private static var monoBoldFont: NSFont { .monospacedSystemFont(ofSize: codeFontSize, weight: .semibold) }
    private static var inlineCodeBackground: NSColor { NSColor.labelColor.withAlphaComponent(0.075) }
    private static var codeBlockBackground: NSColor { NSColor.labelColor.withAlphaComponent(0.055) }

    static func attributedString(from raw: String) -> NSAttributedString {
        let normalized = raw
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        let lines = normalized.components(separatedBy: "\n")
        let result = NSMutableAttributedString()
        var index = 0
        var hasBlock = false

        func appendBlock(_ block: NSAttributedString) {
            if hasBlock {
                result.append(NSAttributedString(string: "\n", attributes: [.font: bodyFont]))
            }
            result.append(block)
            hasBlock = true
        }

        while index < lines.count {
            let line = lines[index]
            let trimmed = line.trimmingCharacters(in: .whitespaces)

            if trimmed.isEmpty {
                index += 1
                continue
            }

            // 1. Fenced code block (``` or ~~~), tolerant of unclosed fence during streaming.
            if let fence = codeFenceMarker(trimmed) {
                var codeLines: [String] = []
                index += 1
                while index < lines.count {
                    let candidate = lines[index].trimmingCharacters(in: .whitespaces)
                    if candidate.hasPrefix(fence), candidate.dropFirst(fence.count).trimmingCharacters(in: .whitespaces).isEmpty {
                        index += 1
                        break
                    }
                    codeLines.append(lines[index])
                    index += 1
                }
                appendBlock(renderCodeBlock(codeLines.joined(separator: "\n")))
                continue
            }

            // 2. ATX Heading (# .. ######)
            if let (level, headingText) = parseHeading(trimmed) {
                appendBlock(renderHeading(headingText, level: level, isFirst: !hasBlock))
                index += 1
                continue
            }

            // 3. Horizontal rule (---, ***, ___)
            if isHorizontalRule(trimmed) {
                appendBlock(renderHorizontalRule())
                index += 1
                continue
            }

            // 4. Markdown table (header row + separator row)
            if index + 1 < lines.count,
               isTableRow(trimmed),
               isTableSeparator(lines[index + 1].trimmingCharacters(in: .whitespaces)) {
                let headerCells = parseTableCells(trimmed)
                index += 2
                var bodyRows: [[String]] = []
                while index < lines.count {
                    let rowTrimmed = lines[index].trimmingCharacters(in: .whitespaces)
                    guard !rowTrimmed.isEmpty, isTableRow(rowTrimmed) else { break }
                    bodyRows.append(parseTableCells(rowTrimmed))
                    index += 1
                }
                appendBlock(renderTable(header: headerCells, rows: bodyRows))
                continue
            }

            // 5. Blockquote (> ...)
            if trimmed.hasPrefix(">") {
                var quoteLines: [String] = []
                while index < lines.count {
                    let qTrim = lines[index].trimmingCharacters(in: .whitespaces)
                    guard qTrim.hasPrefix(">") else { break }
                    var content = String(qTrim.dropFirst())
                    if content.hasPrefix(" ") { content.removeFirst() }
                    quoteLines.append(content)
                    index += 1
                }
                appendBlock(renderBlockquote(quoteLines.joined(separator: "\n")))
                continue
            }

            // 6. Unordered or ordered list item
            if let listItem = parseListItem(line) {
                var items: [(indent: Int, marker: String, text: String)] = [listItem]
                index += 1
                while index < lines.count {
                    let nextLine = lines[index]
                    let nextTrim = nextLine.trimmingCharacters(in: .whitespaces)
                    if nextTrim.isEmpty { break }
                    if let nextItem = parseListItem(nextLine) {
                        items.append(nextItem)
                        index += 1
                    } else if nextLine.hasPrefix("  ") || nextLine.hasPrefix("\t"),
                              codeFenceMarker(nextTrim) == nil,
                              parseHeading(nextTrim) == nil,
                              !isHorizontalRule(nextTrim) {
                        items[items.count - 1].text += "\n" + nextTrim
                        index += 1
                    } else {
                        break
                    }
                }
                appendBlock(renderList(items))
                continue
            }

            // 7. Paragraph (coalesce contiguous plain lines)
            var paraLines: [String] = [line]
            index += 1
            while index < lines.count {
                let nextLine = lines[index]
                let nextTrim = nextLine.trimmingCharacters(in: .whitespaces)
                if nextTrim.isEmpty
                    || codeFenceMarker(nextTrim) != nil
                    || parseHeading(nextTrim) != nil
                    || isHorizontalRule(nextTrim)
                    || nextTrim.hasPrefix(">")
                    || parseListItem(nextLine) != nil
                    || (index + 1 < lines.count && isTableRow(nextTrim) && isTableSeparator(lines[index + 1].trimmingCharacters(in: .whitespaces))) {
                    break
                }
                paraLines.append(nextLine)
                index += 1
            }
            appendBlock(renderParagraph(paraLines.joined(separator: "\n")))
        }

        return result
    }

    // MARK: - Block Parsers

    private static func codeFenceMarker(_ trimmed: String) -> String? {
        if trimmed.hasPrefix("```") { return "```" }
        if trimmed.hasPrefix("~~~") { return "~~~" }
        return nil
    }

    private static func parseHeading(_ trimmed: String) -> (Int, String)? {
        var hashes = 0
        for ch in trimmed {
            if ch == "#" { hashes += 1 } else { break }
        }
        guard (1...6).contains(hashes) else { return nil }
        let after = trimmed.dropFirst(hashes)
        guard after.first == " " || after.first == "\t" else { return nil }
        var text = after.trimmingCharacters(in: .whitespaces)
        while text.hasSuffix("#") {
            let withoutHash = text.dropLast()
            if withoutHash.last == " " || withoutHash.last == "\t" || withoutHash.isEmpty {
                text = withoutHash.trimmingCharacters(in: .whitespaces)
            } else {
                break
            }
        }
        return text.isEmpty ? nil : (hashes, text)
    }

    private static func isHorizontalRule(_ trimmed: String) -> Bool {
        let compact = trimmed.filter { $0 != " " && $0 != "\t" }
        guard compact.count >= 3, let first = compact.first, first == "-" || first == "*" || first == "_" else {
            return false
        }
        return compact.allSatisfy { $0 == first }
    }

    private static func parseListItem(_ line: String) -> (indent: Int, marker: String, text: String)? {
        var spaces = 0
        var idx = line.startIndex
        while idx < line.endIndex {
            if line[idx] == " " {
                spaces += 1
                idx = line.index(after: idx)
            } else if line[idx] == "\t" {
                spaces += 4
                idx = line.index(after: idx)
            } else {
                break
            }
        }
        let rest = line[idx...]
        guard !rest.isEmpty else { return nil }
        let indentLevel = min(spaces / 2, 4)

        // Unordered list: -, *, + followed by space/tab
        if let first = rest.first, first == "-" || first == "*" || first == "+" {
            let after = rest.dropFirst()
            if after.first == " " || after.first == "\t" {
                let text = after.trimmingCharacters(in: .whitespaces)
                if !text.isEmpty {
                    let bullet = indentLevel == 0 ? "•" : (indentLevel == 1 ? "◦" : "▪")
                    return (indentLevel, bullet, text)
                }
            }
        }

        // Ordered list: 1. or 1) followed by space/tab
        var digitsEnd = rest.startIndex
        while digitsEnd < rest.endIndex, rest[digitsEnd].isASCII && rest[digitsEnd].isNumber {
            digitsEnd = rest.index(after: digitsEnd)
        }
        if digitsEnd > rest.startIndex, digitsEnd < rest.endIndex {
            let delim = rest[digitsEnd]
            if delim == "." || delim == ")" {
                let afterDelim = rest[rest.index(after: digitsEnd)...]
                if afterDelim.first == " " || afterDelim.first == "\t" {
                    let text = afterDelim.trimmingCharacters(in: .whitespaces)
                    if !text.isEmpty {
                        return (indentLevel, "\(rest[..<digitsEnd]).", text)
                    }
                }
            }
        }
        return nil
    }

    private static func isTableRow(_ trimmed: String) -> Bool {
        trimmed.contains("|") && trimmed.filter { $0 == "|" }.count >= 2
    }

    private static func isTableSeparator(_ trimmed: String) -> Bool {
        let cells = parseTableCells(trimmed)
        guard !cells.isEmpty else { return false }
        return cells.allSatisfy { cell in
            let s = cell.trimmingCharacters(in: .whitespaces)
            guard !s.isEmpty else { return false }
            let core = s.trimmingCharacters(in: CharacterSet(charactersIn: ":"))
            return core.count >= 2 && core.allSatisfy { $0 == "-" }
        }
    }

    private static func parseTableCells(_ trimmed: String) -> [String] {
        var s = trimmed
        if s.hasPrefix("|") { s.removeFirst() }
        if s.hasSuffix("|") { s.removeLast() }
        return s.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
    }

    // MARK: - Block Renderers

    private static func renderHeading(_ text: String, level: Int, isFirst: Bool) -> NSAttributedString {
        let size: CGFloat
        switch level {
        case 1: size = 16
        case 2: size = 14.5
        case 3: size = 13.5
        default: size = 13
        }
        let font = NSFont.systemFont(ofSize: size, weight: .semibold)
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 3
        style.paragraphSpacingBefore = isFirst ? 0 : (level <= 2 ? 8 : 5)
        style.paragraphSpacing = 4
        return renderInline(text, baseFont: font, boldFont: font, color: .labelColor, paragraphStyle: style)
    }

    private static func renderHorizontalRule() -> NSAttributedString {
        let style = NSMutableParagraphStyle()
        style.paragraphSpacingBefore = 4
        style.paragraphSpacing = 6
        return NSAttributedString(
            string: "────────────────────────────────────────",
            attributes: [
                .font: NSFont.systemFont(ofSize: 9, weight: .light),
                .foregroundColor: NSColor.separatorColor,
                .paragraphStyle: style,
            ]
        )
    }

    private static func renderParagraph(_ text: String) -> NSAttributedString {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 3.5
        style.paragraphSpacing = 6
        return renderInline(text, baseFont: bodyFont, boldFont: boldFont, color: .labelColor, paragraphStyle: style)
    }

    private static func renderBlockquote(_ text: String) -> NSAttributedString {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 3
        style.firstLineHeadIndent = 10
        style.headIndent = 18
        style.paragraphSpacing = 6
        let out = NSMutableAttributedString(
            string: "│ ",
            attributes: [
                .font: boldFont,
                .foregroundColor: NSColor.tertiaryLabelColor,
                .paragraphStyle: style,
            ]
        )
        out.append(renderInline(text, baseFont: bodyFont, boldFont: boldFont, color: .secondaryLabelColor, paragraphStyle: style))
        return out
    }

    private static func renderList(_ items: [(indent: Int, marker: String, text: String)]) -> NSAttributedString {
        let out = NSMutableAttributedString()
        for (idx, item) in items.enumerated() {
            if idx > 0 {
                out.append(NSAttributedString(string: "\n", attributes: [.font: bodyFont]))
            }
            let baseIndent = CGFloat(item.indent) * 14
            let style = NSMutableParagraphStyle()
            style.lineSpacing = 3
            style.firstLineHeadIndent = baseIndent + 2
            style.headIndent = baseIndent + 18
            style.paragraphSpacing = idx == items.count - 1 ? 6 : 2.5

            out.append(NSAttributedString(
                string: "\(item.marker) ",
                attributes: [
                    .font: boldFont,
                    .foregroundColor: NSColor.secondaryLabelColor,
                    .paragraphStyle: style,
                ]
            ))
            out.append(renderInline(item.text, baseFont: bodyFont, boldFont: boldFont, color: .labelColor, paragraphStyle: style))
        }
        return out
    }

    private static func renderCodeBlock(_ code: String) -> NSAttributedString {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 2.5
        style.firstLineHeadIndent = 8
        style.headIndent = 8
        style.paragraphSpacingBefore = 2
        style.paragraphSpacing = 6
        return NSAttributedString(
            string: code.isEmpty ? " " : code,
            attributes: [
                .font: monoFont,
                .foregroundColor: NSColor.labelColor,
                .backgroundColor: codeBlockBackground,
                .paragraphStyle: style,
            ]
        )
    }

    private static func renderTable(header: [String], rows: [[String]]) -> NSAttributedString {
        let allRows = [header] + rows
        let colCount = allRows.map(\.count).max() ?? 0
        guard colCount > 0 else { return NSAttributedString() }
        var widths = Array(repeating: 2, count: colCount)
        for row in allRows {
            for (c, cell) in row.enumerated() {
                widths[c] = min(max(widths[c], displayWidth(stripInlineSyntax(cell))), 28)
            }
        }
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 2.5
        style.paragraphSpacing = 6
        let out = NSMutableAttributedString()
        for (rIdx, row) in allRows.enumerated() {
            if rIdx > 0 {
                out.append(NSAttributedString(string: "\n", attributes: [.font: monoFont, .paragraphStyle: style]))
            }
            let padded = (0..<colCount).map { c -> String in
                let rawCell = c < row.count ? stripInlineSyntax(row[c]) : ""
                let pad = max(0, widths[c] - displayWidth(rawCell))
                return rawCell + String(repeating: " ", count: pad)
            }.joined(separator: " │ ")
            let isHeader = rIdx == 0
            out.append(NSAttributedString(
                string: padded,
                attributes: [
                    .font: isHeader ? monoBoldFont : monoFont,
                    .foregroundColor: NSColor.labelColor,
                    .backgroundColor: isHeader ? inlineCodeBackground : NSColor.clear,
                    .paragraphStyle: style,
                ]
            ))
            if isHeader {
                let sep = widths.map { String(repeating: "─", count: $0) }.joined(separator: "─┼─")
                out.append(NSAttributedString(
                    string: "\n" + sep,
                    attributes: [
                        .font: monoFont,
                        .foregroundColor: NSColor.separatorColor,
                        .paragraphStyle: style,
                    ]
                ))
            }
        }
        return out
    }

    private static func displayWidth(_ text: String) -> Int {
        var width = 0
        for scalar in text.unicodeScalars {
            let v = scalar.value
            if (0x1100...0x115F).contains(v)
                || (0x2E80...0xA4CF).contains(v)
                || (0xAC00...0xD7A3).contains(v)
                || (0xF900...0xFAFF).contains(v)
                || (0xFE10...0xFE6F).contains(v)
                || (0xFF00...0xFF60).contains(v)
                || (0x1F300...0x1FAFF).contains(v) {
                width += 2
            } else {
                width += 1
            }
        }
        return width
    }

    private static func stripInlineSyntax(_ text: String) -> String {
        renderInline(text, baseFont: bodyFont, boldFont: boldFont, color: .labelColor, paragraphStyle: nil).string
    }

    // MARK: - Inline Parser

    private static func renderInline(
        _ text: String,
        baseFont: NSFont,
        boldFont: NSFont,
        color: NSColor,
        paragraphStyle: NSParagraphStyle?
    ) -> NSAttributedString {
        let out = NSMutableAttributedString()
        var baseAttrs: [NSAttributedString.Key: Any] = [
            .font: baseFont,
            .foregroundColor: color,
        ]
        if let paragraphStyle {
            baseAttrs[.paragraphStyle] = paragraphStyle
        }

        let chars = Array(text)
        let n = chars.count
        var i = 0
        var plain = ""

        func flushPlain() {
            guard !plain.isEmpty else { return }
            out.append(NSAttributedString(string: plain, attributes: baseAttrs))
            plain.removeAll(keepingCapacity: true)
        }

        while i < n {
            let c = chars[i]

            // Backslash escape (\*, \`, \[, etc.)
            if c == "\\", i + 1 < n {
                let next = chars[i + 1]
                if "\\`*_{}[]()#+-.!~|".contains(next) {
                    plain.append(next)
                    i += 2
                    continue
                }
            }

            // Inline code: `...`
            if c == "`" {
                if let end = findClosingSingle(chars, from: i + 1, delimiter: "`") {
                    flushPlain()
                    let codeText = String(chars[(i + 1)..<end])
                    var attrs = baseAttrs
                    attrs[.font] = monoFont
                    attrs[.backgroundColor] = inlineCodeBackground
                    out.append(NSAttributedString(string: codeText, attributes: attrs))
                    i = end + 1
                    continue
                }
            }

            // Bold+Italic: ***...***
            if c == "*", i + 2 < n, chars[i + 1] == "*", chars[i + 2] == "*" {
                if let end = findClosingRepeat(chars, from: i + 3, char: "*", count: 3) {
                    flushPlain()
                    let inner = String(chars[(i + 3)..<end])
                    out.append(renderInline(inner, baseFont: boldItalicFont, boldFont: boldItalicFont, color: color, paragraphStyle: paragraphStyle))
                    i = end + 3
                    continue
                }
            }

            // Bold: **...** or __...__
            if (c == "*" || c == "_"), i + 1 < n, chars[i + 1] == c {
                if let end = findClosingRepeat(chars, from: i + 2, char: c, count: 2) {
                    flushPlain()
                    let inner = String(chars[(i + 2)..<end])
                    out.append(renderInline(inner, baseFont: boldFont, boldFont: boldFont, color: color, paragraphStyle: paragraphStyle))
                    i = end + 2
                    continue
                }
            }

            // Strikethrough: ~~...~~
            if c == "~", i + 1 < n, chars[i + 1] == "~" {
                if let end = findClosingRepeat(chars, from: i + 2, char: "~", count: 2) {
                    flushPlain()
                    let inner = String(chars[(i + 2)..<end])
                    let styled = NSMutableAttributedString(attributedString: renderInline(inner, baseFont: baseFont, boldFont: boldFont, color: .secondaryLabelColor, paragraphStyle: paragraphStyle))
                    styled.addAttribute(.strikethroughStyle, value: NSUnderlineStyle.single.rawValue, range: NSRange(location: 0, length: styled.length))
                    out.append(styled)
                    i = end + 2
                    continue
                }
            }

            // Italic: *...* (avoid matching stray spaces like "a * b")
            if c == "*", i + 1 < n, chars[i + 1] != " ", chars[i + 1] != "*" {
                if let end = findClosingSingle(chars, from: i + 1, delimiter: "*"),
                   end > i + 1,
                   chars[end - 1] != " " {
                    flushPlain()
                    let inner = String(chars[(i + 1)..<end])
                    let iFont = NSFontManager.shared.convert(baseFont, toHaveTrait: .italicFontMask)
                    out.append(renderInline(inner, baseFont: iFont, boldFont: boldItalicFont, color: color, paragraphStyle: paragraphStyle))
                    i = end + 1
                    continue
                }
            }

            // Inert Markdown image ![alt](url) -> show alt text without fetching remote URLs
            if c == "!", i + 1 < n, chars[i + 1] == "[" {
                if let (label, nextIdx) = parseBracketLink(chars, openBracket: i + 1) {
                    flushPlain()
                    var attrs = baseAttrs
                    attrs[.foregroundColor] = NSColor.secondaryLabelColor
                    out.append(NSAttributedString(string: label.isEmpty ? "[image]" : "[\(label)]", attributes: attrs))
                    i = nextIdx
                    continue
                }
            }

            // Markdown link [label](url) -> styled inert label (zero unsafe external navigation)
            if c == "[" {
                if let (label, nextIdx) = parseBracketLink(chars, openBracket: i) {
                    flushPlain()
                    var attrs = baseAttrs
                    attrs[.foregroundColor] = NSColor.controlAccentColor
                    attrs[.underlineStyle] = NSUnderlineStyle.single.rawValue
                    out.append(NSAttributedString(string: label, attributes: attrs))
                    i = nextIdx
                    continue
                }
                // Inline numeric citation [1], [2], ...
                if let (cite, nextIdx) = parseNumericCitation(chars, openBracket: i) {
                    flushPlain()
                    var attrs = baseAttrs
                    attrs[.font] = NSFont.monospacedSystemFont(ofSize: max(11, baseFont.pointSize - 1), weight: .semibold)
                    attrs[.foregroundColor] = NSColor.controlAccentColor
                    out.append(NSAttributedString(string: cite, attributes: attrs))
                    i = nextIdx
                    continue
                }
            }

            plain.append(c)
            i += 1
        }
        flushPlain()
        return out
    }

    private static func findClosingSingle(_ chars: [Character], from start: Int, delimiter: Character) -> Int? {
        var j = start
        while j < chars.count {
            if chars[j] == delimiter, j > start {
                return j
            }
            j += 1
        }
        return nil
    }

    private static func findClosingRepeat(_ chars: [Character], from start: Int, char: Character, count: Int) -> Int? {
        guard start + count <= chars.count else { return nil }
        var j = start
        while j + count <= chars.count {
            var matched = true
            for k in 0..<count where chars[j + k] != char {
                matched = false
                break
            }
            if matched, j > start {
                return j
            }
            j += 1
        }
        return nil
    }

    private static func parseBracketLink(_ chars: [Character], openBracket: Int) -> (String, Int)? {
        guard openBracket < chars.count, chars[openBracket] == "[" else { return nil }
        var j = openBracket + 1
        while j < chars.count, chars[j] != "]" {
            if chars[j] == "\n" { return nil }
            j += 1
        }
        guard j < chars.count, j + 1 < chars.count, chars[j + 1] == "(" else { return nil }
        var k = j + 2
        var depth = 1
        while k < chars.count, depth > 0 {
            if chars[k] == "(" { depth += 1 }
            else if chars[k] == ")" { depth -= 1 }
            else if chars[k] == "\n" { return nil }
            if depth > 0 { k += 1 }
        }
        guard depth == 0, k < chars.count else { return nil }
        let label = String(chars[(openBracket + 1)..<j])
        return (label, k + 1)
    }

    private static func parseNumericCitation(_ chars: [Character], openBracket: Int) -> (String, Int)? {
        guard openBracket < chars.count, chars[openBracket] == "[" else { return nil }
        var j = openBracket + 1
        var digits = 0
        while j < chars.count, chars[j].isASCII && chars[j].isNumber {
            digits += 1
            j += 1
        }
        guard digits > 0, digits <= 3, j < chars.count, chars[j] == "]" else { return nil }
        return (String(chars[openBracket...j]), j + 1)
    }
}
