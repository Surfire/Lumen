import AppKit
import SwiftUI

// MARK: - Block-Level Native SwiftUI Markdown Renderer for Lumen AI

private enum AgentMarkdownBlock: Identifiable {
    case heading(id: Int, level: Int, text: String)
    case paragraph(id: Int, text: String)
    case bulletList(id: Int, items: [AgentMarkdownListItem])
    case orderedList(id: Int, items: [AgentMarkdownListItem])
    case table(id: Int, headers: [String], rows: [[String]])
    case codeBlock(id: Int, language: String?, code: String)
    case blockquote(id: Int, text: String)
    case divider(id: Int)

    var id: Int {
        switch self {
        case .heading(let id, _, _),
             .paragraph(let id, _),
             .bulletList(let id, _),
             .orderedList(let id, _),
             .table(let id, _, _),
             .codeBlock(let id, _, _),
             .blockquote(let id, _),
             .divider(let id):
            return id
        }
    }
}

private struct AgentMarkdownListItem: Identifiable {
    let id: Int
    let marker: String
    let indent: Int
    let text: String
}

@MainActor
struct AgentMarkdownView: View {
    let markdown: String

    private var blocks: [AgentMarkdownBlock] {
        Self.parseBlocks(markdown)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(blocks) { block in
                blockView(block)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private func blockView(_ block: AgentMarkdownBlock) -> some View {
        switch block {
        case .heading(_, let level, let text):
            VStack(alignment: .leading, spacing: 4) {
                inlineText(text)
                    .font(headingFont(level))
                    .foregroundStyle(.primary)
                    .lineSpacing(3)
                    .textSelection(.enabled)
                if level <= 2 {
                    Divider()
                        .opacity(level == 1 ? 0.45 : 0.22)
                }
            }
            .padding(.top, level == 1 ? 4 : 6)

        case .paragraph(_, let text):
            inlineText(text)
                .font(.system(size: 13.5))
                .foregroundStyle(.primary.opacity(0.94))
                .lineSpacing(5)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)

        case .bulletList(_, let items):
            VStack(alignment: .leading, spacing: 5) {
                ForEach(items) { item in
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        Text(item.indent > 0 ? "◦" : "•")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(.secondary)
                            .frame(width: 12, alignment: .center)
                        inlineText(item.text)
                            .font(.system(size: 13.5))
                            .foregroundStyle(.primary.opacity(0.94))
                            .lineSpacing(4.5)
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                    }
                    .padding(.leading, CGFloat(min(item.indent, 3)) * 16)
                }
            }

        case .orderedList(_, let items):
            VStack(alignment: .leading, spacing: 6) {
                ForEach(items) { item in
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        Text(verbatim: item.marker)
                            .font(.system(size: 12.5, weight: .semibold, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .frame(minWidth: 20, alignment: .trailing)
                        inlineText(item.text)
                            .font(.system(size: 13.5))
                            .foregroundStyle(.primary.opacity(0.94))
                            .lineSpacing(4.5)
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                    }
                    .padding(.leading, CGFloat(min(item.indent, 3)) * 16)
                }
            }

        case .table(_, let headers, let rows):
            AgentMarkdownTableView(headers: headers, rows: rows)

        case .codeBlock(_, let language, let code):
            AgentMarkdownCodeBlockView(language: language, code: code)

        case .blockquote(_, let text):
            HStack(alignment: .top, spacing: 10) {
                RoundedRectangle(cornerRadius: 2)
                    .fill(Color.accentColor.opacity(0.65))
                    .frame(width: 3)
                inlineText(text)
                    .font(.system(size: 13))
                    .foregroundStyle(.secondary)
                    .lineSpacing(4.5)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 8))

        case .divider:
            Divider()
                .padding(.vertical, 4)
        }
    }

    private func headingFont(_ level: Int) -> Font {
        switch level {
        case 1: return .system(size: 17, weight: .bold)
        case 2: return .system(size: 15.5, weight: .semibold)
        case 3: return .system(size: 14, weight: .semibold)
        default: return .system(size: 13.5, weight: .semibold)
        }
    }

    fileprivate static func inlineTextView(_ raw: String) -> Text {
        if let attr = try? AttributedString(
            markdown: raw,
            options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        ) {
            return Text(attr)
        }
        return Text(verbatim: raw)
    }

    private func inlineText(_ raw: String) -> Text {
        Self.inlineTextView(raw)
    }

    // MARK: - Block Parser (streaming-safe, zero regex backtracking)

    private static func parseBlocks(_ raw: String) -> [AgentMarkdownBlock] {
        let normalized = raw
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        let lines = normalized.components(separatedBy: "\n")
        var blocks: [AgentMarkdownBlock] = []
        var idx = 0
        var nextID = 0

        func makeID() -> Int {
            defer { nextID += 1 }
            return nextID
        }

        while idx < lines.count {
            let line = lines[idx]
            let trimmed = line.trimmingCharacters(in: .whitespaces)

            if trimmed.isEmpty {
                idx += 1
                continue
            }

            // 1. Fenced code block (``` or ~~~)
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                let marker = String(trimmed.prefix(3))
                let langRaw = trimmed.dropFirst(3).trimmingCharacters(in: .whitespaces)
                let lang = langRaw.isEmpty ? nil : String(langRaw)
                var codeLines: [String] = []
                idx += 1
                while idx < lines.count {
                    let cand = lines[idx].trimmingCharacters(in: .whitespaces)
                    if cand.hasPrefix(marker) && cand.dropFirst(3).trimmingCharacters(in: .whitespaces).isEmpty {
                        idx += 1
                        break
                    }
                    codeLines.append(lines[idx])
                    idx += 1
                }
                blocks.append(.codeBlock(id: makeID(), language: lang, code: codeLines.joined(separator: "\n")))
                continue
            }

            // 2. Horizontal rule (--- / *** / ___)
            if isHorizontalRule(trimmed) {
                blocks.append(.divider(id: makeID()))
                idx += 1
                continue
            }

            // 3. ATX Heading (# .. ######)
            if let (level, text) = parseHeading(trimmed) {
                blocks.append(.heading(id: makeID(), level: level, text: text))
                idx += 1
                continue
            }

            // 4. Markdown Pipe Table (header + separator row)
            if idx + 1 < lines.count,
               let headers = parseTableRow(trimmed),
               isTableSeparator(lines[idx + 1].trimmingCharacters(in: .whitespaces), expectedCols: headers.count) {
                idx += 2
                var rows: [[String]] = []
                while idx < lines.count {
                    let rowLine = lines[idx].trimmingCharacters(in: .whitespaces)
                    if rowLine.isEmpty || !rowLine.contains("|") { break }
                    if let cells = parseTableRow(rowLine) {
                        var padded = cells
                        while padded.count < headers.count { padded.append("") }
                        if padded.count > headers.count { padded = Array(padded.prefix(headers.count)) }
                        rows.append(padded)
                        idx += 1
                    } else {
                        break
                    }
                }
                blocks.append(.table(id: makeID(), headers: headers, rows: rows))
                continue
            }

            // 5. Blockquote (> ...)
            if trimmed.hasPrefix(">") {
                var quoteLines: [String] = []
                while idx < lines.count {
                    let qt = lines[idx].trimmingCharacters(in: .whitespaces)
                    guard qt.hasPrefix(">") else { break }
                    var content = String(qt.dropFirst())
                    if content.hasPrefix(" ") { content.removeFirst() }
                    quoteLines.append(content)
                    idx += 1
                }
                blocks.append(.blockquote(id: makeID(), text: quoteLines.joined(separator: "\n")))
                continue
            }

            // 6. Unordered list (- / * / +)
            if let first = parseBulletItem(line) {
                var items: [AgentMarkdownListItem] = [
                    AgentMarkdownListItem(id: makeID(), marker: "•", indent: first.indent, text: first.text)
                ]
                idx += 1
                while idx < lines.count {
                    let nextLine = lines[idx]
                    let nextTrimmed = nextLine.trimmingCharacters(in: .whitespaces)
                    if nextTrimmed.isEmpty { break }
                    if let item = parseBulletItem(nextLine) {
                        items.append(AgentMarkdownListItem(id: makeID(), marker: "•", indent: item.indent, text: item.text))
                        idx += 1
                    } else if nextLine.hasPrefix("  ") || nextLine.hasPrefix("\t"), !items.isEmpty {
                        let last = items.removeLast()
                        items.append(AgentMarkdownListItem(id: last.id, marker: last.marker, indent: last.indent, text: last.text + "\n" + nextTrimmed))
                        idx += 1
                    } else {
                        break
                    }
                }
                blocks.append(.bulletList(id: makeID(), items: items))
                continue
            }

            // 7. Ordered list (1. / 2. / ...)
            if let first = parseOrderedItem(line) {
                var items: [AgentMarkdownListItem] = [
                    AgentMarkdownListItem(id: makeID(), marker: first.marker, indent: first.indent, text: first.text)
                ]
                idx += 1
                while idx < lines.count {
                    let nextLine = lines[idx]
                    let nextTrimmed = nextLine.trimmingCharacters(in: .whitespaces)
                    if nextTrimmed.isEmpty { break }
                    if let item = parseOrderedItem(nextLine) {
                        items.append(AgentMarkdownListItem(id: makeID(), marker: item.marker, indent: item.indent, text: item.text))
                        idx += 1
                    } else if nextLine.hasPrefix("  ") || nextLine.hasPrefix("\t"), !items.isEmpty {
                        let last = items.removeLast()
                        items.append(AgentMarkdownListItem(id: last.id, marker: last.marker, indent: last.indent, text: last.text + "\n" + nextTrimmed))
                        idx += 1
                    } else {
                        break
                    }
                }
                blocks.append(.orderedList(id: makeID(), items: items))
                continue
            }

            // 8. Paragraph (coalesce consecutive plain lines until next block starter or blank line)
            var paraLines: [String] = [trimmed]
            idx += 1
            while idx < lines.count {
                let next = lines[idx]
                let nt = next.trimmingCharacters(in: .whitespaces)
                if nt.isEmpty
                    || nt.hasPrefix("```")
                    || nt.hasPrefix("~~~")
                    || nt.hasPrefix(">")
                    || isHorizontalRule(nt)
                    || parseHeading(nt) != nil
                    || parseBulletItem(next) != nil
                    || parseOrderedItem(next) != nil
                    || (idx + 1 < lines.count && parseTableRow(nt) != nil && isTableSeparator(lines[idx + 1].trimmingCharacters(in: .whitespaces), expectedCols: parseTableRow(nt)?.count ?? 0)) {
                    break
                }
                paraLines.append(nt)
                idx += 1
            }
            blocks.append(.paragraph(id: makeID(), text: paraLines.joined(separator: "\n")))
        }

        return blocks
    }

    private static func isHorizontalRule(_ trimmed: String) -> Bool {
        guard trimmed.count >= 3 else { return false }
        let stripped = trimmed.replacingOccurrences(of: " ", with: "")
        guard stripped.count >= 3, let ch = stripped.first, ch == "-" || ch == "*" || ch == "_" else {
            return false
        }
        return stripped.allSatisfy { $0 == ch }
    }

    private static func parseHeading(_ trimmed: String) -> (Int, String)? {
        var hashes = 0
        for ch in trimmed {
            if ch == "#" { hashes += 1 } else { break }
        }
        guard (1...6).contains(hashes) else { return nil }
        let rest = trimmed.dropFirst(hashes)
        guard rest.first == " " || rest.first == "\t" else { return nil }
        let title = rest.trimmingCharacters(in: .whitespaces)
        guard !title.isEmpty else { return nil }
        return (hashes, title)
    }

    private static func leadingIndentLevel(_ line: String) -> Int {
        var spaces = 0
        for ch in line {
            if ch == " " { spaces += 1 }
            else if ch == "\t" { spaces += 2 }
            else { break }
        }
        return spaces / 2
    }

    private static func parseBulletItem(_ line: String) -> (indent: Int, text: String)? {
        let indent = leadingIndentLevel(line)
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.count >= 2 else { return nil }
        let first = trimmed.first!
        guard first == "-" || first == "*" || first == "+" || first == "•" else { return nil }
        let rest = trimmed.dropFirst()
        guard rest.first == " " || rest.first == "\t" else { return nil }
        return (indent, rest.trimmingCharacters(in: .whitespaces))
    }

    private static func parseOrderedItem(_ line: String) -> (indent: Int, marker: String, text: String)? {
        let indent = leadingIndentLevel(line)
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        var digits = ""
        var i = trimmed.startIndex
        while i < trimmed.endIndex && trimmed[i].isNumber && digits.count < 4 {
            digits.append(trimmed[i])
            i = trimmed.index(after: i)
        }
        guard !digits.isEmpty, i < trimmed.endIndex, trimmed[i] == "." || trimmed[i] == ")" else {
            return nil
        }
        let delim = trimmed[i]
        let afterDelim = trimmed.index(after: i)
        guard afterDelim < trimmed.endIndex, trimmed[afterDelim] == " " || trimmed[afterDelim] == "\t" else {
            return nil
        }
        let text = trimmed[afterDelim...].trimmingCharacters(in: .whitespaces)
        return (indent, "\(digits)\(delim)", text)
    }

    private static func parseTableRow(_ trimmed: String) -> [String]? {
        guard trimmed.contains("|") else { return nil }
        var body = trimmed
        if body.hasPrefix("|") { body.removeFirst() }
        if body.hasSuffix("|") { body.removeLast() }
        let parts = body.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
        guard parts.count >= 2 else { return nil }
        return parts
    }

    private static func isTableSeparator(_ trimmed: String, expectedCols: Int) -> Bool {
        guard expectedCols >= 2, let parts = parseTableRow(trimmed), parts.count == expectedCols else {
            return false
        }
        return parts.allSatisfy { cell in
            let clean = cell.trimmingCharacters(in: CharacterSet(charactersIn: ": "))
            return clean.count >= 2 && clean.allSatisfy { $0 == "-" }
        }
    }
}

// MARK: - Native Table Component

@MainActor
private struct AgentMarkdownTableView: View {
    let headers: [String]
    let rows: [[String]]

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            Grid(alignment: .topLeading, horizontalSpacing: 0, verticalSpacing: 0) {
                GridRow {
                    ForEach(Array(headers.enumerated()), id: \.offset) { col, header in
                        AgentMarkdownView.inlineTextView(header)
                            .font(.system(size: 12.5, weight: .semibold))
                            .foregroundStyle(.primary)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 8)
                            .frame(minWidth: 96, maxWidth: 320, alignment: .leading)
                            .background(Color.primary.opacity(0.06))
                            .overlay(alignment: .trailing) {
                                if col < headers.count - 1 {
                                    Rectangle().fill(Color.primary.opacity(0.08)).frame(width: 1)
                                }
                            }
                    }
                }
                Divider()
                ForEach(Array(rows.enumerated()), id: \.offset) { rIdx, row in
                    GridRow {
                        ForEach(Array(row.enumerated()), id: \.offset) { col, cell in
                            AgentMarkdownView.inlineTextView(cell)
                                .font(.system(size: 12.5))
                                .foregroundStyle(.primary.opacity(0.92))
                                .lineSpacing(3.5)
                                .fixedSize(horizontal: false, vertical: true)
                                .textSelection(.enabled)
                                .padding(.horizontal, 12)
                                .padding(.vertical, 7)
                                .frame(minWidth: 96, maxWidth: 320, alignment: .leading)
                                .background(rIdx % 2 == 1 ? Color.primary.opacity(0.025) : Color.clear)
                                .overlay(alignment: .trailing) {
                                    if col < row.count - 1 {
                                        Rectangle().fill(Color.primary.opacity(0.06)).frame(width: 1)
                                    }
                                }
                        }
                    }
                    if rIdx < rows.count - 1 {
                        Divider().opacity(0.4)
                    }
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(Color.primary.opacity(0.12), lineWidth: 1))
        }
    }
}

// MARK: - Copyable Code Block Component

@MainActor
private struct AgentMarkdownCodeBlockView: View {
    let language: String?
    let code: String
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(verbatim: language?.isEmpty == false ? language! : "code")
                    .font(.system(size: 10.5, weight: .medium, design: .monospaced))
                    .foregroundStyle(.secondary)
                Spacer()
                Button {
                    if ClipboardManager.writeInternalString(code, to: .general) {
                        copied = true
                        DispatchQueue.main.asyncAfter(deadline: .now() + 1.6) {
                            copied = false
                        }
                    }
                } label: {
                    HStack(spacing: 3) {
                        Image(systemName: copied ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 10))
                        if copied {
                            Text(L10n.t("agent.copied"))
                                .font(.system(size: 10.5))
                        }
                    }
                    .foregroundStyle(copied ? .green : .secondary)
                }
                .buttonStyle(.borderless)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(Color.primary.opacity(0.045))

            Divider().opacity(0.4)

            ScrollView(.horizontal, showsIndicators: true) {
                Text(verbatim: code)
                    .font(.system(size: 12, design: .monospaced))
                    .lineSpacing(3.5)
                    .textSelection(.enabled)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .background(Color(nsColor: .textBackgroundColor).opacity(0.75), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(Color.primary.opacity(0.1), lineWidth: 1))
    }
}
