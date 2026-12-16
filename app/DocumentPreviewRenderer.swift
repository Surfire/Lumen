#if os(macOS)
import AppKit
import Foundation
import ImageIO
import Security
import UniformTypeIdentifiers

enum DocumentPreviewRenderer {
    private static let maxMarkdownBytes = 2 * 1024 * 1024
    private static let maxWordBytes = 12 * 1024 * 1024
    private static let maxSpreadsheetBytes = 16 * 1024 * 1024
    private static let maxDelimitedBytes = 2 * 1024 * 1024
    private static let maxHTMLBytes = 4 * 1024 * 1024
    private static let maxPlainTextBytes = 512 * 1024
    private static let maxDelimitedRows = 1500
    private static let maxDelimitedCols = 64
    private static let maxAttachmentBytes = 8 * 1024 * 1024
    private static let maxTotalAttachmentBytes = 16 * 1024 * 1024
    private static let maxAttachments = 32

    /// Renders a resident local file into a self-contained HTML preview package.
    /// Callers must already be inside `LocalFile.withResidentFile`.
    static func render(
        url: URL,
        format: RichPreviewFormat,
        evidence: PreviewEvidence?,
        isPending: (URL) -> Bool = LocalFile.isUbiquitousPlaceholder
    ) -> RichPreviewContent? {
        switch format {
        case .markdown:
            return renderMarkdown(url: url, evidence: evidence, isPending: isPending)
        case .word:
            return renderWord(url: url, evidence: evidence)
        case .spreadsheet:
            return renderSpreadsheet(url: url, evidence: evidence)
        case .delimited:
            return renderDelimited(url: url, evidence: evidence)
        case .html:
            return renderHTML(url: url, evidence: evidence, isPending: isPending)
        case .plainText:
            guard let text = readBoundedUTF8(at: url, maxBytes: maxPlainTextBytes) else { return nil }
            let isCode = MacPreviewRenderer.isCodeExtension(url.pathExtension)
            return renderPlainText(text: text, isCode: isCode, fileName: url.lastPathComponent, evidence: evidence)
        }
    }

    static func sanitizeStandaloneHTML(_ html: String, csp: String) -> String? {
        CorePreviewFFI.sanitizeStandaloneHTML(html, csp: csp)
    }

    static func renderPlainText(
        text: String,
        isCode: Bool,
        fileName: String,
        evidence: PreviewEvidence?
    ) -> RichPreviewContent {
        let normalized = text.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
        let lines = normalized.split(separator: "\n", omittingEmptySubsequences: false)
        let headerHTML = "<div class=\"lumen-file-header\"><span class=\"lumen-file-name\">\(escapeHTML(fileName))</span><span class=\"lumen-file-meta\">\(lines.count) lines</span></div>"
        let bodyHTML: String
        if isCode {
            var out = String()
            out.reserveCapacity(normalized.utf8.count + lines.count * 44)
            out += headerHTML
            out += "<pre class=\"lumen-code-view\"><code>"
            for line in lines {
                out += "<span class=\"lumen-code-line\">"
                out += escapeHTML(String(line))
                out += "\n</span>"
            }
            out += "</code></pre>"
            bodyHTML = out
        } else {
            bodyHTML = headerHTML + "<div class=\"lumen-plain-prose\">\(escapeHTML(normalized))</div>"
        }
        return wrapDocument(
            format: .plainText,
            bodyHTML: bodyHTML,
            extraCSS: "",
            localResources: [:],
            memoryResources: [:],
            memoryMimeTypes: [:],
            evidence: evidence,
            prefersPaperCanvas: false,
            bodyClass: isCode ? "lumen-mode-code" : "lumen-mode-plain"
        )
    }

    // MARK: - Bounded File Readers

    private static func readExactBoundedData(at url: URL, maxBytes: Int) -> Data? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        guard let data = try? handle.read(upToCount: maxBytes + 1),
              !data.isEmpty,
              data.count <= maxBytes else {
            return nil
        }
        return data
    }

    private static func readBoundedUTF8(at url: URL, maxBytes: Int) -> String? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        guard let data = try? handle.read(upToCount: maxBytes), !data.isEmpty else { return nil }
        let validEnd = data.withUnsafeBytes { raw -> Int? in
            guard let base = raw.baseAddress, raw.count > 0 else { return nil }
            if memchr(base, 0, raw.count) != nil { return nil }
            var end = raw.count
            if end == maxBytes {
                let ptr = base.assumingMemoryBound(to: UInt8.self)
                var lead = end - 1
                while lead >= 0, end - lead <= 3, ptr[lead] & 0xC0 == 0x80 { lead -= 1 }
                if lead >= 0, ptr[lead] >= 0xC0 {
                    let needed = ptr[lead] >= 0xF0 ? 4 : (ptr[lead] >= 0xE0 ? 3 : 2)
                    if end - lead < needed { end = lead }
                }
            }
            return end
        }
        guard let end = validEnd else { return nil }
        return String(data: end == data.count ? data : data.prefix(end), encoding: .utf8)
    }

    // MARK: - Markdown Renderer

    private static func renderMarkdown(
        url: URL,
        evidence: PreviewEvidence?,
        isPending: (URL) -> Bool
    ) -> RichPreviewContent? {
        guard let source = readBoundedUTF8(at: url, maxBytes: maxMarkdownBytes) else { return nil }
        let baseDir = url.deletingLastPathComponent().standardizedFileURL
        let prepared: MarkdownMediaPrepass.Result = withoutActuallyEscaping(isPending) { escapingPending in
            var prepass = MarkdownMediaPrepass(baseDirectory: baseDir, isPending: escapingPending)
            return prepass.prepare(source)
        }
        guard var renderedBody = CorePreviewFFI.renderMarkdownHTML(
            prepared.markdown,
            imageMap: prepared.imageMap
        ) else {
            return nil
        }
        for item in prepared.htmlReplacements {
            renderedBody = renderedBody.replacingOccurrences(of: item.marker, with: item.html)
        }
        return wrapDocument(
            format: .markdown,
            bodyHTML: "<article class=\"lumen-markdown\">\(renderedBody)</article>",
            extraCSS: "",
            localResources: prepared.localResources,
            memoryResources: [:],
            memoryMimeTypes: [:],
            evidence: evidence,
            prefersPaperCanvas: false,
            bodyClass: "lumen-mode-markdown"
        )
    }

    // MARK: - Word (DOCX / RTF) Renderer

    private static func renderWord(url: URL, evidence: PreviewEvidence?) -> RichPreviewContent? {
        guard let data = readExactBoundedData(at: url, maxBytes: maxWordBytes) else { return nil }
        let ext = url.pathExtension.lowercased()
        let docType: NSAttributedString.DocumentType = (ext == "rtf") ? .rtf : .officeOpenXML
        guard let attributed = try? NSAttributedString(
            data: data,
            options: [.documentType: docType],
            documentAttributes: nil
        ) else {
            return nil
        }

        let mutable = NSMutableAttributedString(attributedString: attributed)
        let salt = randomHex(byteCount: 8)
        var memoryResources: [String: Data] = [:]
        var memoryMimeTypes: [String: String] = [:]
        var replacementTags: [(marker: String, html: String)] = []
        var totalAttBytes = 0

        var attachmentRanges: [(NSRange, NSTextAttachment)] = []
        mutable.enumerateAttribute(.attachment, in: NSRange(location: 0, length: mutable.length)) { value, range, _ in
            if let attachment = value as? NSTextAttachment {
                attachmentRanges.append((range, attachment))
            }
        }

        for (reverseOffset, pair) in attachmentRanges.reversed().enumerated() {
            let index = attachmentRanges.count - 1 - reverseOffset
            let (range, attachment) = pair
            if memoryResources.count < maxAttachments,
               let (imgData, mime) = extractImageData(from: attachment),
               imgData.count <= maxAttachmentBytes,
               totalAttBytes + imgData.count <= maxTotalAttachmentBytes {
                let token = "\(index)"
                memoryResources[token] = imgData
                memoryMimeTypes[token] = mime
                totalAttBytes += imgData.count
                let marker = "LUMENATT\(salt)X\(token)END"
                let alt = attachment.fileWrapper?.preferredFilename ?? "Image \(index + 1)"
                let imgHTML = "<img class=\"lumen-docx-img\" src=\"lumen-local://att/\(token)\" alt=\"\(escapeHTML(alt))\">"
                replacementTags.append((marker: marker, html: imgHTML))
                mutable.replaceCharacters(in: range, with: marker)
            } else {
                mutable.replaceCharacters(in: range, with: "")
            }
        }

        guard let htmlData = try? mutable.data(
            from: NSRange(location: 0, length: mutable.length),
            documentAttributes: [.documentType: NSAttributedString.DocumentType.html]
        ),
        let rawHTML = String(data: htmlData, encoding: .utf8),
        !rawHTML.isEmpty else {
            return nil
        }

        let extractedCSS = sanitizeCocoaCSS(extractTagContent(from: rawHTML, tag: "style") ?? "")
        let rawBody = extractTagContent(from: rawHTML, tag: "body") ?? rawHTML
        guard var safeBody = CorePreviewFFI.sanitizeHTMLFragment(rawBody, allowClasses: true) else {
            return nil
        }
        for item in replacementTags {
            safeBody = safeBody.replacingOccurrences(of: item.marker, with: item.html)
        }
        guard !safeBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }

        let wrappedBody = "<div class=\"lumen-paper-stage\"><div class=\"lumen-paper-sheet\">\(safeBody)</div></div>"
        return wrapDocument(
            format: .word,
            bodyHTML: wrappedBody,
            extraCSS: extractedCSS,
            localResources: [:],
            memoryResources: memoryResources,
            memoryMimeTypes: memoryMimeTypes,
            evidence: evidence,
            prefersPaperCanvas: true,
            bodyClass: "lumen-mode-word"
        )
    }

    private static func extractImageData(from attachment: NSTextAttachment) -> (Data, String)? {
        if let raw = attachment.fileWrapper?.regularFileContents ?? attachment.contents, !raw.isEmpty {
            if let mime = detectImageMime(data: raw, fileType: attachment.fileType, filename: attachment.fileWrapper?.preferredFilename) {
                if mime == "image/tiff", let png = convertToPNG(raw) {
                    return (png, "image/png")
                }
                return (raw, mime)
            }
            if let png = convertToPNG(raw) {
                return (png, "image/png")
            }
        }
        if let image = attachment.image,
           let cgImage = image.cgImage(forProposedRect: nil, context: nil, hints: nil),
           let png = encodePNG(cgImage) {
            return (png, "image/png")
        }
        return nil
    }

    private static func detectImageMime(data: Data, fileType: String?, filename: String?) -> String? {
        let bytes = [UInt8](data.prefix(12))
        if bytes.count >= 8, bytes[0] == 0x89, bytes[1] == 0x50, bytes[2] == 0x4E, bytes[3] == 0x47 {
            return "image/png"
        }
        if bytes.count >= 3, bytes[0] == 0xFF, bytes[1] == 0xD8, bytes[2] == 0xFF {
            return "image/jpeg"
        }
        if bytes.count >= 6,
           (bytes.starts(with: [0x47, 0x49, 0x46, 0x38, 0x37, 0x61]) || bytes.starts(with: [0x47, 0x49, 0x46, 0x38, 0x39, 0x61])) {
            return "image/gif"
        }
        if bytes.count >= 12,
           bytes[0...3] == [0x52, 0x49, 0x46, 0x46],
           bytes[8...11] == [0x57, 0x45, 0x42, 0x50] {
            return "image/webp"
        }
        if bytes.count >= 4,
           (bytes[0...3] == [0x49, 0x49, 0x2A, 0x00] || bytes[0...3] == [0x4D, 0x4D, 0x00, 0x2A]) {
            return "image/tiff"
        }
        if let fileType, let ut = UTType(fileType), ut.conforms(to: .image), let mime = ut.preferredMIMEType {
            return mime
        }
        if let filename {
            let ext = (filename as NSString).pathExtension.lowercased()
            if let ut = UTType(filenameExtension: ext), ut.conforms(to: .image), let mime = ut.preferredMIMEType {
                return mime
            }
        }
        return nil
    }

    private static func convertToPNG(_ data: Data) -> Data? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let cgImage = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
            return nil
        }
        return encodePNG(cgImage)
    }

    private static func encodePNG(_ image: CGImage) -> Data? {
        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out as CFMutableData, UTType.png.identifier as CFString, 1, nil) else {
            return nil
        }
        CGImageDestinationAddImage(dest, image, nil)
        guard CGImageDestinationFinalize(dest) else { return nil }
        return Data(referencing: out)
    }

    private static func extractTagContent(from html: String, tag: String) -> String? {
        guard let openStart = html.range(of: "<\(tag)", options: .caseInsensitive),
              let openEnd = html.range(of: ">", range: openStart.upperBound..<html.endIndex),
              let closeStart = html.range(of: "</\(tag)>", options: .caseInsensitive, range: openEnd.upperBound..<html.endIndex),
              openEnd.upperBound <= closeStart.lowerBound else {
            return nil
        }
        return String(html[openEnd.upperBound..<closeStart.lowerBound])
    }

    private static func sanitizeCocoaCSS(_ css: String) -> String {
        guard !css.isEmpty else { return "" }
        var cleaned = css.replacingOccurrences(of: "<", with: "")
        let forbiddenPatterns = [
            "@import[^;]*;?",
            "url\\s*\\([^)]*\\)",
            "expression\\s*\\([^)]*\\)",
            "behavior\\s*:[^;]*;?",
            "-moz-binding\\s*:[^;]*;?",
        ]
        for pattern in forbiddenPatterns {
            if let regex = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]) {
                cleaned = regex.stringByReplacingMatches(
                    in: cleaned,
                    range: NSRange(cleaned.startIndex..<cleaned.endIndex, in: cleaned),
                    withTemplate: ""
                )
            }
        }
        return cleaned
    }

    // MARK: - Spreadsheet (XLSX) Renderer

    private struct XLSXPreviewPayload: Decodable {
        struct Sheet: Decodable {
            let name: String
            let rows: [[String]]
            let truncated: Bool
        }
        let sheets: [Sheet]
    }

    private static func renderSpreadsheet(url: URL, evidence: PreviewEvidence?) -> RichPreviewContent? {
        guard let data = readExactBoundedData(at: url, maxBytes: maxSpreadsheetBytes) else { return nil }
        let jsonString: String? = data.withUnsafeBytes { raw -> String? in
            guard let base = raw.bindMemory(to: UInt8.self).baseAddress else { return nil }
            guard let ptr = lumen_preview_xlsx_json(base, raw.count) else { return nil }
            defer { lumen_string_free(ptr) }
            return String(cString: ptr)
        }
        guard let jsonString,
              let jsonData = jsonString.data(using: .utf8),
              let payload = try? JSONDecoder().decode(XLSXPreviewPayload.self, from: jsonData),
              !payload.sheets.isEmpty else {
            return nil
        }

        var html = String()
        html.reserveCapacity(min(512 * 1024, jsonString.utf8.count * 2 + 2048))
        html += "<div class=\"lumen-sheet-shell\">"
        html += "<div class=\"lumen-sheet-tabs\" role=\"tablist\">"
        for (idx, sheet) in payload.sheets.enumerated() {
            let active = idx == 0 ? " is-active" : ""
            html += "<button type=\"button\" class=\"lumen-sheet-tab\(active)\" role=\"tab\" aria-selected=\"\(idx == 0 ? "true" : "false")\" data-sheet-idx=\"\(idx)\" data-sheet-name=\"\(escapeHTML(sheet.name))\">\(escapeHTML(sheet.name))</button>"
        }
        html += "</div>"

        for (idx, sheet) in payload.sheets.enumerated() {
            let active = idx == 0 ? " is-active" : ""
            html += "<section class=\"lumen-sheet-panel\(active)\" data-sheet-idx=\"\(idx)\" data-sheet-name=\"\(escapeHTML(sheet.name))\">"
            if sheet.rows.isEmpty {
                html += "<div class=\"lumen-sheet-empty\">Empty sheet</div>"
            } else {
                let colCount = max(1, sheet.rows.reduce(0) { max($0, $1.count) })
                html += "<div class=\"lumen-sheet-wrap\"><table class=\"lumen-grid-table\"><thead><tr><th class=\"lumen-row-num\">#</th>"
                for c in 0..<colCount {
                    html += "<th>\(excelColumnName(c))</th>"
                }
                html += "</tr></thead><tbody>"
                for (rIdx, row) in sheet.rows.enumerated() {
                    let rowClass = rIdx == 0 ? " class=\"lumen-first-row\"" : ""
                    html += "<tr\(rowClass)><td class=\"lumen-row-num\">\(rIdx + 1)</td>"
                    for c in 0..<colCount {
                        let cell = c < row.count ? row[c] : ""
                        let cls = isNumericCell(cell) ? " class=\"lumen-num\"" : ""
                        html += "<td\(cls)>\(escapeHTML(cell))</td>"
                    }
                    html += "</tr>"
                }
                html += "</tbody></table></div>"
            }
            if sheet.truncated {
                html += "<div class=\"lumen-truncated-note\">Large workbook preview truncated to keep rendering instant.</div>"
            }
            html += "</section>"
        }
        html += "</div>"

        return wrapDocument(
            format: .spreadsheet,
            bodyHTML: html,
            extraCSS: "",
            localResources: [:],
            memoryResources: [:],
            memoryMimeTypes: [:],
            evidence: evidence,
            prefersPaperCanvas: false,
            bodyClass: "lumen-mode-spreadsheet"
        )
    }

    private static func excelColumnName(_ index: Int) -> String {
        var n = index
        var letters: [Character] = []
        repeat {
            let rem = n % 26
            if let scalar = UnicodeScalar(65 + rem) {
                letters.append(Character(scalar))
            }
            n = (n / 26) - 1
        } while n >= 0
        return String(letters.reversed())
    }

    private static func isNumericCell(_ value: String) -> Bool {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 32 else { return false }
        var stripped = trimmed
        for prefix in ["¥", "$", "€", "£", "+", "-"] where stripped.hasPrefix(prefix) {
            stripped.removeFirst()
            break
        }
        if stripped.hasSuffix("%") { stripped.removeLast() }
        stripped = stripped.replacingOccurrences(of: ",", with: "")
        guard !stripped.isEmpty else { return false }
        var sawDigit = false
        var sawDot = false
        for ch in stripped {
            if ch.isASCII && ch.isNumber {
                sawDigit = true
            } else if ch == "." && !sawDot {
                sawDot = true
            } else {
                return false
            }
        }
        return sawDigit
    }

    // MARK: - Delimited (CSV / TSV) Renderer

    private static func renderDelimited(url: URL, evidence: PreviewEvidence?) -> RichPreviewContent? {
        guard let text = readBoundedUTF8(at: url, maxBytes: maxDelimitedBytes) else { return nil }
        let delimiter: Character = url.pathExtension.lowercased() == "tsv" ? "\t" : ","
        let (rows, truncated) = parseDelimited(text, delimiter: delimiter, maxRows: maxDelimitedRows, maxCols: maxDelimitedCols)
        guard !rows.isEmpty else { return nil }

        let colCount = max(1, rows.reduce(0) { max($0, $1.count) })
        var html = "<div class=\"lumen-sheet-shell\"><div class=\"lumen-sheet-wrap\"><table class=\"lumen-grid-table\"><thead><tr><th class=\"lumen-row-num\">#</th>"
        let headerRow = rows[0]
        for c in 0..<colCount {
            let label = c < headerRow.count && !headerRow[c].isEmpty ? headerRow[c] : excelColumnName(c)
            html += "<th>\(escapeHTML(label))</th>"
        }
        html += "</tr></thead><tbody>"
        for (idx, row) in rows.dropFirst().enumerated() {
            html += "<tr><td class=\"lumen-row-num\">\(idx + 1)</td>"
            for c in 0..<colCount {
                let cell = c < row.count ? row[c] : ""
                let cls = isNumericCell(cell) ? " class=\"lumen-num\"" : ""
                html += "<td\(cls)>\(escapeHTML(cell))</td>"
            }
            html += "</tr>"
        }
        html += "</tbody></table></div>"
        if truncated {
            html += "<div class=\"lumen-truncated-note\">Preview truncated at \(maxDelimitedRows) rows / \(maxDelimitedCols) columns.</div>"
        }
        html += "</div>"

        return wrapDocument(
            format: .delimited,
            bodyHTML: html,
            extraCSS: "",
            localResources: [:],
            memoryResources: [:],
            memoryMimeTypes: [:],
            evidence: evidence,
            prefersPaperCanvas: false,
            bodyClass: "lumen-mode-spreadsheet"
        )
    }

    // MARK: - Standalone Offline HTML Renderer

    private static func renderHTML(
        url: URL,
        evidence: PreviewEvidence?,
        isPending: (URL) -> Bool
    ) -> RichPreviewContent? {
        guard let data = readExactBoundedData(at: url, maxBytes: maxHTMLBytes),
              let decodedHTML = decodeHTMLText(from: data) else {
            return nil
        }

        let csp = "default-src 'none'; img-src lumen-local: data:; style-src 'unsafe-inline' lumen-local:; font-src lumen-local: data:; media-src 'none'; script-src 'none'; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';"
        // Delegate active-tag stripping, blocked <meta> stripping, and quote/comment/RCDATA-aware
        // offline CSP <meta> injection to shared Rust `lumen_preview_sanitize_html_json`.
        guard var html = CorePreviewFFI.sanitizeStandaloneHTML(decodedHTML, csp: csp) else {
            return nil
        }

        let baseDirectory = url.deletingLastPathComponent().standardizedFileURL
        var localResources: [String: URL] = [:]
        var urlToToken: [URL: String] = [:]

        func resolveLocalAsset(_ raw: String) -> String? {
            let decodedEntity = decodeHTMLEntities(raw)
            var trimmed = decodedEntity.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.hasPrefix("<") && trimmed.hasSuffix(">") && trimmed.count >= 2 {
                trimmed = String(trimmed.dropFirst().dropLast()).trimmingCharacters(in: .whitespacesAndNewlines)
            }
            guard !trimmed.isEmpty, !trimmed.hasPrefix("#") else { return nil }
            let lower = trimmed.lowercased()
            if lower.hasPrefix("http://") || lower.hasPrefix("https://") || lower.hasPrefix("//") ||
               lower.hasPrefix("javascript:") || lower.hasPrefix("vbscript:") ||
               lower.hasPrefix("blob:") || lower.hasPrefix("file:") || lower.hasPrefix("lumen-local:") {
                return nil
            }
            let pathOnly: String
            if let qIdx = trimmed.firstIndex(where: { $0 == "?" || $0 == "#" }) {
                pathOnly = String(trimmed[..<qIdx])
            } else {
                pathOnly = trimmed
            }
            let decoded = pathOnly.removingPercentEncoding ?? pathOnly
            guard !decoded.isEmpty, !decoded.contains("\0") else { return nil }
            let resolved: URL
            if decoded.hasPrefix("/") {
                resolved = URL(fileURLWithPath: decoded).standardizedFileURL
            } else {
                resolved = URL(fileURLWithPath: decoded, relativeTo: baseDirectory).standardizedFileURL
            }
            // Never materialize cloud files; check pending status with materialization disabled.
            let pending = (try? LocalFile.withMaterializationDisabled { isPending(resolved) }) ?? true
            guard !pending else { return nil }
            if let existing = urlToToken[resolved] {
                return "lumen-local://res/\(existing)"
            }
            let token = "r\(urlToToken.count)"
            urlToToken[resolved] = token
            localResources[token] = resolved
            return "lumen-local://res/\(token)"
        }

        func rewriteAssetReference(_ raw: String, allowFragment: Bool = false) -> String? {
            let trimmed = decodeHTMLEntities(raw).trimmingCharacters(in: .whitespacesAndNewlines)
            let lower = trimmed.lowercased()
            if lower.hasPrefix("data:") || lower.hasPrefix("lumen-local:") || (allowFragment && trimmed.hasPrefix("#")) {
                return trimmed
            }
            return resolveLocalAsset(trimmed)
        }

        func rewriteCSSURLs(_ css: String) -> String {
            replaceMatches("url\\(\\s*(?:\"([^\"]*)\"|'([^']*)'|([^)\"']+?))\\s*\\)", in: css) { match, full in
                let raw = captureValue(in: match, groups: [1, 2, 3], text: full) ?? ""
                let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
                if trimmed.lowercased().hasPrefix("data:") || trimmed.hasPrefix("#") || trimmed.lowercased().hasPrefix("lumen-local:") {
                    return nil
                }
                if let safeURL = resolveLocalAsset(trimmed) {
                    return "url(\"\(escapeHTML(safeURL))\")"
                }
                return "url(\"\")"
            }
        }

        html = replaceMatches("<link\\b[^>]*>", in: html) { match, full in
            let tag = substring(of: full, nsRange: match.range) ?? ""
            let rel = attributeValue("rel", in: tag)?.lowercased() ?? ""
            let isStylesheet = rel.split(whereSeparator: \.isWhitespace).contains("stylesheet")
            if isStylesheet {
                guard let href = attributeValue("href", in: tag),
                      let safeHref = rewriteAssetReference(href) else {
                    return ""
                }
                return replacingAttribute("href", in: tag, with: safeHref)
            }
            if let href = attributeValue("href", in: tag) {
                let lower = href.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                if lower.hasPrefix("http://") || lower.hasPrefix("https://") || lower.hasPrefix("//") {
                    return ""
                }
            }
            return nil
        }

        html = replaceMatches("<(?:img|source)\\b[^>]*>", in: html) { match, full in
            var tag = substring(of: full, nsRange: match.range) ?? ""
            var changed = false
            if let src = attributeValue("src", in: tag) {
                if let safeSrc = rewriteAssetReference(src) {
                    tag = replacingAttribute("src", in: tag, with: safeSrc)
                } else {
                    let pattern = "\\bsrc\\s*=\\s*(?:\"([^\"]*)\"|'([^']*)'|([^\\s\"'=<>`]+))"
                    tag = replaceMatches(pattern, in: tag) { _, _ in
                        "src=\"\" data-lumen-blocked=\"1\""
                    }
                }
                changed = true
            }
            if let srcset = attributeValue("srcset", in: tag) {
                let safeEntries: [String] = srcset.split(separator: ",").compactMap { entry in
                    let parts = entry.trimmingCharacters(in: .whitespacesAndNewlines).split(whereSeparator: \.isWhitespace)
                    guard let first = parts.first,
                          let safeURL = rewriteAssetReference(String(first)) else {
                        return nil
                    }
                    if parts.count >= 2 {
                        return "\(safeURL) \(parts.dropFirst().joined(separator: " "))"
                    }
                    return safeURL
                }
                tag = replacingAttribute("srcset", in: tag, with: safeEntries.joined(separator: ", "))
                changed = true
            }
            return changed ? tag : nil
        }

        html = replaceMatches("(<style\\b[^>]*>)([\\s\\S]*?)(</style\\s*>)", in: html) { match, full in
            guard let open = captureValue(in: match, groups: [1], text: full),
                  let body = captureValue(in: match, groups: [2], text: full),
                  let close = captureValue(in: match, groups: [3], text: full) else {
                return nil
            }
            let rewritten = rewriteCSSURLs(body)
            return rewritten == body ? nil : (open + rewritten + close)
        }

        html = replaceMatches("\\bstyle\\s*=\\s*(?:\"([^\"]*)\"|'([^']*)')", in: html) { match, full in
            guard let css = captureValue(in: match, groups: [1, 2], text: full) else { return nil }
            let rewritten = rewriteCSSURLs(css)
            return rewritten == css ? nil : "style=\"\(escapeHTML(rewritten))\""
        }

        let injectedCSPMeta = "<meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"\(escapeHTML(csp))\">"
        let headSnippet = "<meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"\(csp)\"><style>:where(body){background-color:#ffffff;color:#1d1d1f;}img[data-lumen-blocked]{display:none!important;}</style>"
        let finalHTML: String
        if let metaRange = html.range(of: injectedCSPMeta) {
            var updated = html
            updated.replaceSubrange(metaRange, with: headSnippet)
            finalHTML = updated
        } else {
            finalHTML = headSnippet + html
        }

        let needles = highlightNeedles(from: evidence)
        let hasHighlights = !needles.primary.isEmpty || !needles.secondary.isEmpty
        return RichPreviewContent(
            format: .html,
            html: finalHTML,
            localResources: localResources,
            memoryResources: [:],
            memoryMimeTypes: [:],
            hasHighlights: hasHighlights,
            prefersPaperCanvas: false,
            primaryHighlights: needles.primary,
            secondaryHighlights: needles.secondary
        )
    }

    private static func decodeHTMLText(from data: Data) -> String? {
        let bytes = [UInt8](data)
        var rawString: String?
        if bytes.starts(with: [0xFF, 0xFE]) {
            rawString = String(data: data.dropFirst(2), encoding: .utf16LittleEndian)
        } else if bytes.starts(with: [0xFE, 0xFF]) {
            rawString = String(data: data.dropFirst(2), encoding: .utf16BigEndian)
        } else if bytes.starts(with: [0xEF, 0xBB, 0xBF]) {
            rawString = String(data: data.dropFirst(3), encoding: .utf8)
        }

        if rawString == nil, let utf8 = String(data: data, encoding: .utf8) {
            rawString = utf8
        }

        if rawString == nil {
            let head = String(decoding: data.prefix(4096), as: UTF8.self)
            if let regex = try? NSRegularExpression(pattern: "charset\\s*=\\s*[\"']?\\s*([A-Za-z0-9._-]+)", options: [.caseInsensitive]),
               let match = regex.firstMatch(in: head, range: NSRange(head.startIndex..<head.endIndex, in: head)),
               let name = captureValue(in: match, groups: [1], text: head) {
                let lowerName = name.lowercased()
                let cfEnc = CFStringConvertIANACharSetNameToEncoding(name as CFString)
                if cfEnc != kCFStringEncodingInvalidId {
                    let nsEnc = String.Encoding(rawValue: CFStringConvertEncodingToNSStringEncoding(cfEnc))
                    rawString = String(data: data, encoding: nsEnc)
                }
                if rawString == nil && (lowerName == "gb2312" || lowerName == "gbk" || lowerName == "gb_2312-80" || lowerName == "x-gbk") {
                    let gb18030 = String.Encoding(rawValue: CFStringConvertEncodingToNSStringEncoding(CFStringEncoding(CFStringEncodings.GB_18030_2000.rawValue)))
                    rawString = String(data: data, encoding: gb18030)
                }
            }
        }

        if rawString == nil {
            let cfEncodings: [CFStringEncodings] = [.GB_18030_2000, .big5, .shiftJIS]
            var suggested: [NSNumber] = [NSNumber(value: String.Encoding.utf8.rawValue)]
            suggested += cfEncodings.map {
                NSNumber(value: CFStringConvertEncodingToNSStringEncoding(CFStringEncoding($0.rawValue)))
            }
            suggested.append(NSNumber(value: String.Encoding.windowsCP1252.rawValue))
            var converted: NSString?
            if NSString.stringEncoding(
                for: data,
                encodingOptions: [.suggestedEncodingsKey: suggested],
                convertedString: &converted,
                usedLossyConversion: nil
            ) != 0 {
                rawString = converted as String?
            }
        }

        guard let decoded = rawString else { return nil }
        let clean = decoded.replacingOccurrences(of: "\0", with: "")
        guard !clean.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return clean
    }

    private static func replaceMatches(
        _ pattern: String,
        in input: String,
        options: NSRegularExpression.Options = [.caseInsensitive],
        transform: (NSTextCheckingResult, String) -> String?
    ) -> String {
        guard let regex = try? NSRegularExpression(pattern: pattern, options: options) else { return input }
        let matches = regex.matches(in: input, range: NSRange(input.startIndex..<input.endIndex, in: input))
        guard !matches.isEmpty else { return input }
        var out = String()
        out.reserveCapacity(input.count)
        var cursor = input.startIndex
        for match in matches {
            guard let range = Range(match.range, in: input), range.lowerBound >= cursor else { continue }
            out += input[cursor..<range.lowerBound]
            if let replacement = transform(match, input) {
                out += replacement
            } else {
                out += input[range]
            }
            cursor = range.upperBound
        }
        out += input[cursor...]
        return out
    }

    private static func substring(of text: String, nsRange: NSRange) -> String? {
        guard nsRange.location != NSNotFound, let range = Range(nsRange, in: text) else { return nil }
        return String(text[range])
    }

    private static func captureValue(in match: NSTextCheckingResult, groups: [Int], text: String) -> String? {
        for idx in groups where idx < match.numberOfRanges {
            if let value = substring(of: text, nsRange: match.range(at: idx)) {
                return value
            }
        }
        return nil
    }

    private static func attributeValue(_ name: String, in tag: String) -> String? {
        let pattern = "\\b\(NSRegularExpression.escapedPattern(for: name))\\s*=\\s*(?:\"([^\"]*)\"|'([^']*)'|([^\\s\"'=<>`]+))"
        guard let regex = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]),
              let match = regex.firstMatch(in: tag, range: NSRange(tag.startIndex..<tag.endIndex, in: tag)) else {
            return nil
        }
        return captureValue(in: match, groups: [1, 2, 3], text: tag)
    }

    private static func replacingAttribute(_ name: String, in tag: String, with value: String) -> String {
        let pattern = "\\b\(NSRegularExpression.escapedPattern(for: name))\\s*=\\s*(?:\"([^\"]*)\"|'([^']*)'|([^\\s\"'=<>`]+))"
        return replaceMatches(pattern, in: tag) { _, _ in
            "\(name)=\"\(escapeHTML(value))\""
        }
    }

    private static func decodeHTMLEntities(_ value: String) -> String {
        guard value.contains("&") else { return value }
        return value
            .replacingOccurrences(of: "&amp;", with: "&")
            .replacingOccurrences(of: "&quot;", with: "\"")
            .replacingOccurrences(of: "&#39;", with: "'")
            .replacingOccurrences(of: "&lt;", with: "<")
            .replacingOccurrences(of: "&gt;", with: ">")
    }

    private static func parseDelimited(
        _ input: String,
        delimiter: Character,
        maxRows: Int,
        maxCols: Int
    ) -> (rows: [[String]], truncated: Bool) {
        var rows: [[String]] = []
        var currentRow: [String] = []
        var field = String()
        var inQuotes = false
        var truncated = false
        let chars = Array(input)
        var i = 0

        func finishField() {
            if currentRow.count < maxCols {
                currentRow.append(field)
            } else {
                truncated = true
            }
            field.removeAll(keepingCapacity: true)
        }

        func finishRow() {
            finishField()
            if currentRow.count == 1 && currentRow[0].isEmpty && i >= chars.count {
                currentRow.removeAll(keepingCapacity: true)
                return
            }
            if rows.count < maxRows {
                rows.append(currentRow)
            } else {
                truncated = true
            }
            currentRow.removeAll(keepingCapacity: true)
        }

        while i < chars.count {
            if rows.count >= maxRows {
                truncated = true
                break
            }
            let ch = chars[i]
            if inQuotes {
                if ch == "\"" {
                    if i + 1 < chars.count && chars[i + 1] == "\"" {
                        field.append("\"")
                        i += 2
                    } else {
                        inQuotes = false
                        i += 1
                    }
                } else {
                    field.append(ch)
                    i += 1
                }
            } else {
                if ch == "\"" && field.isEmpty {
                    inQuotes = true
                    i += 1
                } else if ch == delimiter {
                    finishField()
                    i += 1
                } else if ch == "\r" {
                    if i + 1 < chars.count && chars[i + 1] == "\n" { i += 2 } else { i += 1 }
                    finishRow()
                } else if ch == "\n" {
                    i += 1
                    finishRow()
                } else {
                    field.append(ch)
                    i += 1
                }
            }
        }
        if !field.isEmpty || !currentRow.isEmpty {
            if rows.count < maxRows {
                finishRow()
            } else {
                truncated = true
            }
        }
        return (rows, truncated)
    }

    // MARK: - Highlight Candidate Extraction

    private static func highlightNeedles(from evidence: PreviewEvidence?) -> (primary: [String], secondary: [String]) {
        guard let evidence else { return ([], []) }
        var queryNeedles: [String] = []
        var snippetNeedles: [String] = []
        var seenQuery = Set<String>()
        var seenSnippet = Set<String>()

        func push(_ candidate: String, into list: inout [String], seen: inout Set<String>, minCount: Int) {
            let trimmed = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
            guard trimmed.count >= minCount else { return }
            let key = trimmed.lowercased()
            guard seen.insert(key).inserted else { return }
            if list.count < 16 { list.append(trimmed) }
        }

        if let rawHighlight = evidence.highlight?.trimmingCharacters(in: .whitespacesAndNewlines), !rawHighlight.isEmpty {
            let tokens = rawHighlight.split(whereSeparator: \.isWhitespace).map { raw -> String in
                String(raw).trimmingCharacters(in: CharacterSet(charactersIn: "\"'“”‘’"))
            }.filter { token in
                let lower = token.lowercased()
                return !lower.isEmpty && !lower.hasPrefix("kind:") && !lower.hasPrefix("path:")
                    && !lower.hasPrefix("ext:") && !token.hasPrefix("/") && !token.hasPrefix("~/")
            }
            let phrase = tokens.joined(separator: " ")
            if phrase.count >= 2 || containsCJK(phrase) {
                push(phrase, into: &queryNeedles, seen: &seenQuery, minCount: containsCJK(phrase) ? 1 : 2)
            }
            for token in tokens.sorted(by: { $0.count > $1.count }) {
                let minLen = containsCJK(token) ? 1 : 2
                push(token, into: &queryNeedles, seen: &seenQuery, minCount: minLen)
            }
        }

        let cleanSnippet = evidence.text
            .trimmingCharacters(in: CharacterSet(charactersIn: "….").union(.whitespacesAndNewlines))
        if cleanSnippet.count >= 4 {
            push(cleanSnippet, into: &snippetNeedles, seen: &seenSnippet, minCount: 4)
            let collapsed = cleanSnippet.split(whereSeparator: \.isWhitespace).joined(separator: " ")
            if collapsed != cleanSnippet {
                push(collapsed, into: &snippetNeedles, seen: &seenSnippet, minCount: 4)
            }
            if cleanSnippet.count > 48 {
                push(String(cleanSnippet.prefix(48)), into: &snippetNeedles, seen: &seenSnippet, minCount: 4)
            }
            let clauses = cleanSnippet.split(whereSeparator: {
                $0 == "\n" || $0 == "。" || $0 == "." || $0 == "；" || $0 == ";" ||
                $0 == "！" || $0 == "!" || $0 == "？" || $0 == "?" || $0 == "|" || $0 == "\t"
            })
            for clause in clauses {
                let piece = String(clause).trimmingCharacters(in: .whitespacesAndNewlines)
                if piece.count >= 4 || (containsCJK(piece) && piece.count >= 2) {
                    push(piece, into: &snippetNeedles, seen: &seenSnippet, minCount: containsCJK(piece) ? 2 : 4)
                }
            }
        }

        if evidence.match == .related {
            let dedupedQuery = queryNeedles.filter { !seenSnippet.contains($0.lowercased()) }
            return (snippetNeedles, dedupedQuery)
        }
        let dedupedSnippet = snippetNeedles.filter { !seenQuery.contains($0.lowercased()) }
        return (queryNeedles, dedupedSnippet)
    }

    private static func containsCJK(_ s: String) -> Bool {
        s.unicodeScalars.contains { scalar in
            (0x4E00...0x9FFF).contains(scalar.value) ||
            (0x3400...0x4DBF).contains(scalar.value) ||
            (0x3040...0x30FF).contains(scalar.value) ||
            (0xAC00...0xD7AF).contains(scalar.value)
        }
    }

    // MARK: - Document Shell, Native CSS & Highlight JS

    private static func wrapDocument(
        format: RichPreviewFormat,
        bodyHTML: String,
        extraCSS: String,
        localResources: [String: URL],
        memoryResources: [String: Data],
        memoryMimeTypes: [String: String],
        evidence: PreviewEvidence?,
        prefersPaperCanvas: Bool,
        bodyClass: String
    ) -> RichPreviewContent {
        let nonce = randomHex(byteCount: 16)
        let needles = highlightNeedles(from: evidence)
        let hasHighlights = !needles.primary.isEmpty || !needles.secondary.isEmpty
        let primaryJSON = encodeJSONStringArray(needles.primary)
        let secondaryJSON = encodeJSONStringArray(needles.secondary)

        let csp = "default-src 'none'; img-src lumen-local:; style-src 'nonce-\(nonce)'; script-src 'nonce-\(nonce)'; font-src 'none'; base-uri 'none'; form-action 'none';"
        let combinedCSS = extraCSS.isEmpty ? baseCSS : (extraCSS + "\n" + baseCSS)

        let html = """
        <!DOCTYPE html>
        <html lang="zh-CN">
        <head>
        <meta charset="utf-8">
        <meta name="viewport" content="width=device-width, initial-scale=1">
        <meta http-equiv="Content-Security-Policy" content="\(csp)">
        <style nonce="\(nonce)">
        \(combinedCSS)
        </style>
        </head>
        <body class="\(bodyClass)">
        <main class="lumen-doc-body">
        \(bodyHTML)
        </main>
        <script nonce="\(nonce)">
        (function() {
          const primaryNeedles = \(primaryJSON);
          const secondaryNeedles = \(secondaryJSON);
          const root = document.querySelector('.lumen-doc-body') || document.body;
          const skipTags = new Set(['SCRIPT', 'STYLE', 'MARK', 'NOSCRIPT', 'TEXTAREA']);

          function shouldSkip(node) {
            let el = node.parentElement;
            while (el && el !== root) {
              if (skipTags.has(el.tagName)) return true;
              if (el.classList && (
                el.classList.contains('lumen-sheet-tabs') ||
                el.classList.contains('lumen-remote-badge') ||
                el.classList.contains('lumen-img-fallback') ||
                el.classList.contains('lumen-truncated-note') ||
                el.classList.contains('lumen-row-num') ||
                el.classList.contains('lumen-file-header')
              )) return true;
              el = el.parentElement;
            }
            return false;
          }

          function attachImageFallback(img) {
            function replaceBroken() {
              if (!img || !img.parentNode) return;
              const alt = (img.getAttribute('alt') || '').trim();
              if (alt) {
                const pill = document.createElement('span');
                pill.className = 'lumen-img-fallback';
                pill.textContent = alt;
                img.replaceWith(pill);
              } else {
                img.remove();
              }
            }
            img.addEventListener('error', replaceBroken, { once: true });
            if (img.complete && img.naturalWidth === 0) {
              replaceBroken();
            }
          }

          document.querySelectorAll('img').forEach(attachImageFallback);

          const sheetTabs = Array.from(document.querySelectorAll('.lumen-sheet-tab'));
          const sheetPanels = Array.from(document.querySelectorAll('.lumen-sheet-panel'));
          let activeSheetIndex = sheetPanels.length > 0 ? 0 : -1;

          function currentSheetName() {
            if (activeSheetIndex < 0 || activeSheetIndex >= sheetPanels.length) return null;
            return sheetPanels[activeSheetIndex].getAttribute('data-sheet-name') || null;
          }

          function selectSheet(idx) {
            const numeric = Number(idx);
            if (!Number.isFinite(numeric) || numeric < 0 || numeric >= sheetPanels.length) return;
            activeSheetIndex = numeric;
            sheetTabs.forEach((tab, i) => {
              const on = i === numeric;
              tab.classList.toggle('is-active', on);
              tab.setAttribute('aria-selected', on ? 'true' : 'false');
            });
            sheetPanels.forEach((panel, i) => {
              panel.classList.toggle('is-active', i === numeric);
            });
            if (window.__lumenPreview) {
              window.__lumenPreview.activeSheet = currentSheetName();
              window.__lumenPreview.activeSheetIndex = activeSheetIndex;
            }
            const activeTab = sheetTabs[numeric];
            if (activeTab && typeof activeTab.scrollIntoView === 'function') {
              activeTab.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'instant' });
            }
          }

          sheetTabs.forEach((tab) => {
            tab.addEventListener('click', () => {
              selectSheet(Number(tab.getAttribute('data-sheet-idx')));
            });
          });

          function collectTextNodes() {
            const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, null);
            const nodes = [];
            let current;
            while ((current = walker.nextNode())) {
              if (!current.nodeValue || !current.nodeValue.trim()) continue;
              if (shouldSkip(current)) continue;
              nodes.push(current);
            }
            return nodes;
          }

          function findRangesInText(text, needles) {
            const lower = text.toLowerCase();
            const found = [];
            for (let n = 0; n < needles.length; n++) {
              const needle = needles[n];
              const needleLower = needle.toLowerCase();
              if (!needleLower) continue;
              let pos = 0;
              while (pos < lower.length) {
                const idx = lower.indexOf(needleLower, pos);
                if (idx === -1) break;
                const end = idx + needleLower.length;
                let overlaps = false;
                for (let k = 0; k < found.length; k++) {
                  if (idx < found[k].end && end > found[k].start) {
                    overlaps = true;
                    break;
                  }
                }
                if (!overlaps) {
                  found.push({ start: idx, end: end });
                }
                pos = end;
              }
            }
            found.sort((a, b) => a.start - b.start);
            return found;
          }

          function applyHighlights(needles) {
            if (!needles || needles.length === 0) return [];
            const nodes = collectTextNodes();
            const marks = [];
            const maxMarks = 200;
            for (let i = 0; i < nodes.length && marks.length < maxMarks; i++) {
              const node = nodes[i];
              const text = node.nodeValue || '';
              const ranges = findRangesInText(text, needles);
              if (ranges.length === 0) continue;
              const frag = document.createDocumentFragment();
              let cursor = 0;
              for (let r = 0; r < ranges.length && marks.length < maxMarks; r++) {
                const range = ranges[r];
                if (range.start > cursor) {
                  frag.appendChild(document.createTextNode(text.slice(cursor, range.start)));
                }
                const mark = document.createElement('mark');
                mark.className = 'lumen-hit';
                mark.textContent = text.slice(range.start, range.end);
                frag.appendChild(mark);
                marks.push(mark);
                cursor = range.end;
              }
              if (cursor < text.length) {
                frag.appendChild(document.createTextNode(text.slice(cursor)));
              }
              if (node.parentNode) {
                node.parentNode.replaceChild(frag, node);
              }
            }
            return marks;
          }

          let hits = [];
          if (primaryNeedles.length > 0) {
            hits = applyHighlights(primaryNeedles);
          }
          if (hits.length === 0 && secondaryNeedles.length > 0) {
            hits = applyHighlights(secondaryNeedles);
          }

          let activeIndex = hits.length > 0 ? 0 : -1;

          function postState() {
            if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.lumenPreview) {
              try {
                window.webkit.messageHandlers.lumenPreview.postMessage({
                  matchCount: hits.length,
                  activeIndex: activeIndex,
                  activeSheet: currentSheetName()
                });
              } catch (_) {}
            }
          }

          function focusHit(idx, smooth) {
            if (hits.length === 0) return;
            const wrapped = ((idx % hits.length) + hits.length) % hits.length;
            if (activeIndex >= 0 && activeIndex < hits.length) {
              hits[activeIndex].classList.remove('lumen-hit-active');
            }
            activeIndex = wrapped;
            const target = hits[activeIndex];
            target.classList.add('lumen-hit-active');
            const panel = target.closest('.lumen-sheet-panel');
            if (panel) {
              const sheetIdx = Number(panel.getAttribute('data-sheet-idx'));
              if (Number.isFinite(sheetIdx) && sheetIdx !== activeSheetIndex) {
                selectSheet(sheetIdx);
              }
            }
            target.scrollIntoView({ block: 'center', inline: 'nearest', behavior: smooth ? 'smooth' : 'instant' });
            if (window.__lumenPreview) {
              window.__lumenPreview.activeIndex = activeIndex;
              window.__lumenPreview.activeSheet = currentSheetName();
              window.__lumenPreview.activeSheetIndex = activeSheetIndex;
            }
            postState();
          }

          function scrollToHash(rawHash) {
            const clean = String(rawHash || '').replace(/^#/, '');
            if (!clean) return false;
            let decoded = clean;
            try { decoded = decodeURIComponent(clean); } catch (_) {}
            const target = document.getElementById(decoded) || document.getElementById(clean);
            if (target) {
              target.scrollIntoView({ block: 'start', inline: 'nearest', behavior: 'smooth' });
              return true;
            }
            return false;
          }

          window.__lumenPreview = {
            matchCount: hits.length,
            activeIndex: activeIndex,
            activeSheet: currentSheetName(),
            activeSheetIndex: activeSheetIndex,
            jump: function(delta) {
              if (hits.length === 0) return -1;
              focusHit(activeIndex + Number(delta || 0), true);
              return activeIndex;
            },
            selectSheet: selectSheet,
            scrollToHash: scrollToHash
          };

          if (hits.length > 0) {
            focusHit(0, false);
            window.addEventListener('load', function() {
              document.querySelectorAll('img').forEach((img) => {
                if (img.complete && img.naturalWidth === 0) {
                  img.dispatchEvent(new Event('error'));
                }
              });
              if (activeIndex >= 0 && activeIndex < hits.length) {
                hits[activeIndex].scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' });
              }
            }, { once: true });
          } else {
            postState();
          }
        })();
        </script>
        </body>
        </html>
        """

        return RichPreviewContent(
            format: format,
            html: html,
            localResources: localResources,
            memoryResources: memoryResources,
            memoryMimeTypes: memoryMimeTypes,
            hasHighlights: hasHighlights,
            prefersPaperCanvas: prefersPaperCanvas
        )
    }

    private static let baseCSS = """
    :root {
      color-scheme: light dark;
      --bg: transparent;
      --surface: rgba(255, 255, 255, 0.72);
      --surface-subtle: rgba(28, 25, 23, 0.045);
      --surface-code: rgba(28, 25, 23, 0.055);
      --text: #1c1917;
      --text-secondary: #57534e;
      --border: rgba(28, 25, 23, 0.11);
      --border-soft: rgba(28, 25, 23, 0.065);
      --accent: #b36210;
      --badge-bg: rgba(28, 25, 23, 0.065);
      --badge-border: rgba(28, 25, 23, 0.13);
      --badge-text: #44403c;
      --hit-bg: rgba(255, 208, 56, 0.45);
      --hit-text: #1c1917;
      --hit-active-bg: #fbbf24;
      --hit-active-text: #111827;
      --hit-active-ring: #d97706;
      --table-cell: rgba(255, 255, 255, 0.56);
      --table-stripe: rgba(28, 25, 23, 0.03);
      --table-head: rgba(245, 242, 237, 0.86);
      --paper-stage: transparent;
      --paper-card: rgba(255, 254, 251, 0.96);
      --shadow-paper: 0 1px 4px rgba(28, 25, 23, 0.08), 0 6px 20px rgba(28, 25, 23, 0.06);
    }
    @media (prefers-color-scheme: dark) {
      :root {
        --bg: transparent;
        --surface: rgba(36, 36, 41, 0.72);
        --surface-subtle: rgba(255, 255, 255, 0.055);
        --surface-code: rgba(0, 0, 0, 0.28);
        --text: #f4f4f6;
        --text-secondary: #a4a4b0;
        --border: rgba(255, 255, 255, 0.12);
        --border-soft: rgba(255, 255, 255, 0.08);
        --accent: #e09843;
        --badge-bg: rgba(255, 255, 255, 0.085);
        --badge-border: rgba(255, 255, 255, 0.15);
        --badge-text: #d6dce6;
        --hit-bg: rgba(251, 191, 36, 0.32);
        --hit-text: #fef3c7;
        --hit-active-bg: #f59e0b;
        --hit-active-text: #111827;
        --hit-active-ring: #fde68a;
        --table-cell: rgba(28, 28, 32, 0.48);
        --table-stripe: rgba(255, 255, 255, 0.035);
        --table-head: rgba(36, 36, 41, 0.86);
        --paper-stage: transparent;
        --paper-card: rgba(255, 254, 251, 0.94);
        --shadow-paper: 0 2px 12px rgba(0, 0, 0, 0.38);
      }
    }
    * { box-sizing: border-box; }
    html, body {
      margin: 0;
      padding: 0;
      background: var(--bg);
      color: var(--text);
      font-family: -apple-system, BlinkMacSystemFont, "PingFang SC", "Hiragino Sans GB", "SF Pro Text", "Helvetica Neue", sans-serif;
      font-size: 13.5px;
      line-height: 1.65;
      -webkit-font-smoothing: antialiased;
      overflow-wrap: break-word;
    }
    .lumen-doc-body { width: 100%; }
    .lumen-markdown {
      max-width: 820px;
      margin: 0 auto;
      padding: 16px 20px 56px;
    }
    .lumen-markdown > :first-child { margin-top: 0; }
    .lumen-markdown h1, .lumen-markdown h2, .lumen-markdown h3,
    .lumen-markdown h4, .lumen-markdown h5, .lumen-markdown h6 {
      margin: 1.3em 0 0.55em;
      font-weight: 650;
      line-height: 1.3;
      letter-spacing: -0.01em;
    }
    .lumen-markdown h1 { font-size: 1.65em; padding-bottom: 0.3em; border-bottom: 1px solid var(--border-soft); }
    .lumen-markdown h2 { font-size: 1.32em; padding-bottom: 0.25em; border-bottom: 1px solid var(--border-soft); }
    .lumen-markdown h3 { font-size: 1.12em; }
    .lumen-markdown h4 { font-size: 1.0em; }
    .lumen-markdown p { margin: 0.72em 0; }
    .lumen-markdown a { color: var(--accent); text-decoration: none; }
    .lumen-markdown a:hover { text-decoration: underline; }
    .lumen-markdown hr { border: 0; border-top: 1px solid var(--border); margin: 1.4em 0; }
    .lumen-markdown img {
      max-width: 100%;
      height: auto;
      border-radius: 8px;
      vertical-align: middle;
    }
    .lumen-markdown [align="center"] { text-align: center; }
    .lumen-markdown [align="right"] { text-align: right; }
    .lumen-markdown [align="left"] { text-align: left; }
    .lumen-markdown ul, .lumen-markdown ol {
      margin: 0.6em 0;
      padding-left: 1.55em;
    }
    .lumen-markdown li { margin: 0.28em 0; }
    .lumen-markdown li > p { margin: 0.3em 0; }
    .lumen-markdown blockquote {
      margin: 0.9em 0;
      padding: 0.55em 0.95em;
      border-left: 3px solid var(--accent);
      background: var(--surface-subtle);
      border-radius: 0 6px 6px 0;
      color: var(--text-secondary);
    }
    .lumen-markdown blockquote > :first-child { margin-top: 0; }
    .lumen-markdown blockquote > :last-child { margin-bottom: 0; }
    .lumen-markdown code {
      font-family: "SF Mono", Menlo, Monaco, Consolas, monospace;
      font-size: 0.89em;
      padding: 0.14em 0.38em;
      border-radius: 5px;
      background: var(--surface-code);
      border: 1px solid var(--border-soft);
    }
    .lumen-markdown pre {
      margin: 0.85em 0;
      padding: 11px 13px;
      border-radius: 8px;
      background: var(--surface-code);
      border: 1px solid var(--border-soft);
      overflow-x: auto;
      line-height: 1.52;
    }
    .lumen-markdown pre code {
      padding: 0;
      border: 0;
      background: transparent;
      font-size: 12px;
      display: block;
    }
    .lumen-markdown .tok-kw { color: #a626a4; font-weight: 600; }
    .lumen-markdown .tok-str { color: #50a14f; }
    .lumen-markdown .tok-cmt { color: #8c959f; font-style: italic; }
    .lumen-markdown .tok-num { color: #2b59c3; }
    .lumen-markdown .tok-type { color: #0f766e; }
    .lumen-markdown .tok-mac { color: #b45309; }
    @media (prefers-color-scheme: dark) {
      .lumen-markdown .tok-kw { color: #f48fb1; }
      .lumen-markdown .tok-str { color: #98c379; }
      .lumen-markdown .tok-cmt { color: #7f8c8d; }
      .lumen-markdown .tok-num { color: #b4a7f5; }
      .lumen-markdown .tok-type { color: #6ee7df; }
      .lumen-markdown .tok-mac { color: #f5b971; }
    }
    .lumen-table-wrap {
      width: 100%;
      overflow-x: auto;
      margin: 0.9em 0;
      border: 1px solid var(--border);
      border-radius: 8px;
    }
    .lumen-markdown table {
      width: 100%;
      border-collapse: collapse;
      font-size: 12.5px;
    }
    .lumen-markdown th, .lumen-markdown td {
      padding: 7px 10px;
      border-bottom: 1px solid var(--border-soft);
      border-right: 1px solid var(--border-soft);
      vertical-align: top;
    }
    .lumen-markdown th:last-child, .lumen-markdown td:last-child { border-right: 0; }
    .lumen-markdown tr:last-child td { border-bottom: 0; }
    .lumen-markdown th {
      background: var(--table-head);
      font-weight: 600;
      text-align: left;
      white-space: nowrap;
    }
    .lumen-markdown tbody tr:nth-child(even) { background: var(--table-stripe); }
    .lumen-align-left { text-align: left; }
    .lumen-align-center { text-align: center; }
    .lumen-align-right { text-align: right; }
    .lumen-task {
      display: inline-flex;
      align-items: center;
      justify-content: center;
      width: 14px;
      height: 14px;
      margin-right: 6px;
      border-radius: 3.5px;
      border: 1px solid var(--border);
      font-size: 10px;
      vertical-align: -1px;
    }
    .lumen-task-done {
      background: var(--accent);
      border-color: var(--accent);
      color: #ffffff;
    }
    .lumen-markdown details {
      margin: 0.85em 0;
      padding: 8px 12px;
      border: 1px solid var(--border);
      border-radius: 8px;
      background: var(--surface-subtle);
    }
    .lumen-markdown summary {
      cursor: pointer;
      font-weight: 600;
    }
    .lumen-remote-badge, .lumen-img-fallback {
      display: inline-flex;
      align-items: center;
      padding: 2px 8px;
      margin: 2px 3px;
      border-radius: 999px;
      background: var(--badge-bg);
      border: 1px solid var(--badge-border);
      color: var(--badge-text);
      font-size: 11px;
      font-weight: 500;
      line-height: 1.35;
      vertical-align: middle;
    }
    /* Word / RTF paper canvas */
    .lumen-mode-word {
      background: var(--paper-stage);
    }
    .lumen-paper-stage {
      padding: 14px 16px 56px;
    }
    .lumen-paper-sheet {
      max-width: 780px;
      margin: 0 auto;
      padding: 24px 28px;
      background: var(--paper-card);
      color: #1c1917;
      border: 1px solid var(--border-soft);
      border-radius: 10px;
      box-shadow: var(--shadow-paper);
      line-height: 1.6;
    }
    .lumen-paper-sheet table {
      border-collapse: collapse;
      max-width: 100%;
    }
    .lumen-paper-sheet td, .lumen-paper-sheet th {
      padding: 4px 8px;
    }
    .lumen-docx-img {
      max-width: 100%;
      height: auto;
      border-radius: 4px;
    }
    /* Spreadsheet & Delimited */
    .lumen-mode-spreadsheet {
      font-size: 12.5px;
      overflow: hidden;
    }
    .lumen-sheet-shell {
      display: flex;
      flex-direction: column;
      height: 100vh;
      overflow: hidden;
      background: var(--bg);
    }
    .lumen-sheet-tabs {
      flex: 0 0 auto;
      display: flex;
      gap: 4px;
      padding: 8px 12px;
      overflow-x: auto;
      background: var(--table-head);
      border-bottom: 1px solid var(--border);
    }
    .lumen-sheet-tab {
      appearance: none;
      border: 1px solid transparent;
      background: transparent;
      color: var(--text-secondary);
      padding: 4px 11px;
      border-radius: 6px;
      font-size: 12px;
      font-weight: 500;
      white-space: nowrap;
      cursor: pointer;
    }
    .lumen-sheet-tab:hover {
      background: var(--badge-bg);
      color: var(--text);
    }
    .lumen-sheet-tab.is-active {
      background: var(--surface);
      color: var(--text);
      border-color: var(--border);
      font-weight: 600;
      box-shadow: 0 1px 2px rgba(0, 0, 0, 0.06);
    }
    .lumen-sheet-panel {
      display: none;
      flex: 1 1 auto;
      min-height: 0;
      overflow: auto;
      background: var(--bg);
      padding-bottom: 52px;
    }
    .lumen-sheet-panel.is-active {
      display: block;
    }
    .lumen-sheet-empty {
      padding: 24px 16px;
      color: var(--text-secondary);
    }
    .lumen-sheet-wrap {
      width: 100%;
    }
    .lumen-grid-table {
      width: 100%;
      border-collapse: separate;
      border-spacing: 0;
      font-variant-numeric: tabular-nums;
      background: var(--table-cell);
    }
    .lumen-grid-table th, .lumen-grid-table td {
      padding: 6px 10px;
      border-right: 1px solid var(--border-soft);
      border-bottom: 1px solid var(--border-soft);
      white-space: pre-wrap;
      word-break: break-word;
      max-width: 320px;
      vertical-align: top;
      line-height: 1.45;
    }
    @media (max-width: 520px) {
      .lumen-grid-table th, .lumen-grid-table td {
        padding: 5px 8px;
        max-width: 185px;
      }
    }
    .lumen-grid-table thead th {
      position: sticky;
      top: 0;
      z-index: 10;
      background: var(--table-head);
      font-weight: 600;
      text-align: left;
      color: var(--text-secondary);
      border-bottom: 1px solid var(--border);
    }
    .lumen-grid-table .lumen-row-num {
      width: 40px;
      min-width: 40px;
      text-align: right;
      color: var(--text-secondary);
      background: var(--table-head);
      user-select: none;
      -webkit-user-select: none;
    }
    .lumen-grid-table tbody td:not(.lumen-row-num) {
      background: var(--table-cell);
      color: var(--text);
    }
    .lumen-grid-table tbody tr:nth-child(even) td:not(.lumen-row-num) {
      background: var(--table-stripe);
    }
    .lumen-grid-table tr.lumen-first-row td:not(.lumen-row-num) {
      font-weight: 600;
    }
    .lumen-grid-table td.lumen-num {
      text-align: right;
    }
    .lumen-truncated-note {
      padding: 10px 14px;
      font-size: 11.5px;
      color: var(--text-secondary);
    }
    /* Plain Text & Source Code */
    .lumen-file-header {
      position: sticky;
      top: 0;
      z-index: 10;
      display: flex;
      align-items: center;
      justify-content: space-between;
      padding: 7px 14px;
      background: var(--table-head);
      border-bottom: 1px solid var(--border-soft);
      font-size: 11.5px;
      color: var(--text-secondary);
    }
    .lumen-file-name {
      font-weight: 600;
      color: var(--text);
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .lumen-code-view {
      margin: 0;
      padding: 10px 0 56px;
      font-family: "SF Mono", Menlo, Monaco, Consolas, monospace;
      font-size: 12px;
      line-height: 1.56;
      overflow-x: auto;
      counter-reset: line;
    }
    .lumen-code-line {
      display: block;
      padding: 0 14px 0 0;
      white-space: pre;
    }
    .lumen-code-line::before {
      counter-increment: line;
      content: counter(line);
      display: inline-block;
      width: 44px;
      padding-right: 12px;
      margin-right: 10px;
      text-align: right;
      color: var(--text-secondary);
      opacity: 0.65;
      border-right: 1px solid var(--border-soft);
      user-select: none;
      -webkit-user-select: none;
    }
    .lumen-plain-prose {
      padding: 14px 18px 56px;
      white-space: pre-wrap;
      word-break: break-word;
      font-size: 13px;
      line-height: 1.65;
    }
    /* Match Highlights */
    mark.lumen-hit {
      background: var(--hit-bg);
      color: var(--hit-text);
      padding: 0.04em 0.14em;
      border-radius: 3px;
    }
    mark.lumen-hit.lumen-hit-active {
      background: var(--hit-active-bg);
      color: var(--hit-active-text);
      box-shadow: 0 0 0 1.5px var(--hit-active-ring);
    }
    """

    // MARK: - Utilities

    private static func randomHex(byteCount: Int) -> String {
        var bytes = [UInt8](repeating: 0, count: byteCount)
        if SecRandomCopyBytes(kSecRandomDefault, byteCount, &bytes) != errSecSuccess {
            for i in 0..<byteCount {
                bytes[i] = UInt8.random(in: 0...255)
            }
        }
        return bytes.map { String(format: "%02x", $0) }.joined()
    }

    private static func encodeJSONStringArray(_ values: [String]) -> String {
        guard let data = try? JSONSerialization.data(withJSONObject: values),
              let raw = String(data: data, encoding: .utf8) else {
            return "[]"
        }
        return raw
            .replacingOccurrences(of: "</", with: "<\\/")
            .replacingOccurrences(of: "\u{2028}", with: "\\u2028")
            .replacingOccurrences(of: "\u{2029}", with: "\\u2029")
    }

    static func escapeHTML(_ value: String) -> String {
        var out = String()
        out.reserveCapacity(value.utf8.count)
        for ch in value {
            switch ch {
            case "&": out += "&amp;"
            case "<": out += "&lt;"
            case ">": out += "&gt;"
            case "\"": out += "&quot;"
            case "'": out += "&#39;"
            default: out.append(ch)
            }
        }
        return out
    }
}

// MARK: - Shared Rust Preview FFI Bridge (`crates/lumen-preview`)

private enum CorePreviewFFI {
    private struct HTMLReplyEnvelope: Decodable {
        struct Payload: Decodable {
            let html: String
        }
        let result: Payload?
        let error: String?
    }

    static func renderMarkdownHTML(_ markdown: String, imageMap: [String: String]) -> String? {
        struct Request: Encodable {
            let markdown: String
            let image_map: [String: String]
        }
        return invoke(Request(markdown: markdown, image_map: imageMap)) { jsonPtr in
            lumen_preview_markdown_html_json(jsonPtr)
        }
    }

    static func sanitizeHTMLFragment(_ html: String, allowClasses: Bool) -> String? {
        struct Request: Encodable {
            let html: String
            let mode: String
            let allow_classes: Bool
        }
        return invoke(Request(html: html, mode: "fragment", allow_classes: allowClasses)) { jsonPtr in
            lumen_preview_sanitize_html_json(jsonPtr)
        }
    }

    static func sanitizeStandaloneHTML(_ html: String, csp: String) -> String? {
        struct Request: Encodable {
            let html: String
            let mode: String
            let csp: String
        }
        return invoke(Request(html: html, mode: "standalone_csp", csp: csp)) { jsonPtr in
            lumen_preview_sanitize_html_json(jsonPtr)
        }
    }

    private static func invoke<Request: Encodable>(
        _ request: Request,
        call: (UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
    ) -> String? {
        guard var bytes = try? JSONEncoder().encode(request) else { return nil }
        bytes.append(0)
        let ptr = bytes.withUnsafeBytes { raw in
            call(raw.bindMemory(to: CChar.self).baseAddress)
        }
        guard let ptr else { return nil }
        defer { lumen_string_free(ptr) }
        let data = Data(bytesNoCopy: ptr, count: strlen(ptr), deallocator: .none)
        guard let envelope = try? JSONDecoder().decode(HTMLReplyEnvelope.self, from: data),
              envelope.error == nil else {
            return nil
        }
        return envelope.result?.html
    }
}

// MARK: - Markdown Local Media Prepass (Zero-Materialization Local Resource Registry)

private enum ResolvedImageSource {
    case local(String)
    case remote(String)
    case blockedCloud
    case invalid
}

private struct MarkdownMediaPrepass {
    struct HTMLReplacement {
        let marker: String
        let html: String
    }

    struct Result {
        let markdown: String
        let imageMap: [String: String]
        let localResources: [String: URL]
        let htmlReplacements: [HTMLReplacement]
    }

    let baseDirectory: URL
    let isPending: (URL) -> Bool
    private var localResources: [String: URL] = [:]
    private var urlToToken: [URL: String] = [:]
    private var imageMap: [String: String] = [:]
    private var htmlReplacements: [HTMLReplacement] = []
    private let salt = UUID().uuidString.replacingOccurrences(of: "-", with: "").prefix(12)

    init(baseDirectory: URL, isPending: @escaping (URL) -> Bool) {
        self.baseDirectory = baseDirectory
        self.isPending = isPending
    }

    private static func hasMediaCandidate(_ text: String) -> Bool {
        var copy = text
        return copy.withUTF8 { buf -> Bool in
            guard let base = buf.baseAddress, buf.count >= 2 else { return false }
            let n = buf.count
            if memchr(base, 0x21, n) != nil && text.contains("![") {
                return true
            }
            guard memchr(base, 0x3C, n) != nil else { return false }
            if (memchr(base, 0x69, n) != nil || memchr(base, 0x49, n) != nil)
                && (memchr(base, 0x6D, n) != nil || memchr(base, 0x4D, n) != nil)
                && text.range(of: "<img", options: [.caseInsensitive, .literal]) != nil
            {
                return true
            }
            if (memchr(base, 0x73, n) != nil || memchr(base, 0x53, n) != nil)
                && (memchr(base, 0x6F, n) != nil || memchr(base, 0x4F, n) != nil)
                && text.range(of: "<source", options: [.caseInsensitive, .literal]) != nil
            {
                return true
            }
            return false
        }
    }

    mutating func prepare(_ markdown: String) -> Result {
        guard Self.hasMediaCandidate(markdown) else {
            return Result(markdown: markdown, imageMap: [:], localResources: [:], htmlReplacements: [])
        }
        let normalized = markdown
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        let lines = normalized.split(separator: "\n", omittingEmptySubsequences: false)
        var outLines: [String] = []
        outLines.reserveCapacity(lines.count)

        var activeFenceMarker: Character?
        var activeFenceLength = 0

        for rawLine in lines {
            let line = String(rawLine)
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if let marker = activeFenceMarker {
                outLines.append(line)
                if isFenceClose(trimmed, marker: marker, minLength: activeFenceLength) {
                    activeFenceMarker = nil
                    activeFenceLength = 0
                }
                continue
            }
            if let fence = parseFenceOpen(trimmed) {
                activeFenceMarker = fence.marker
                activeFenceLength = fence.length
                outLines.append(line)
                continue
            }
            outLines.append(scanLine(line))
        }

        return Result(
            markdown: outLines.joined(separator: "\n"),
            imageMap: imageMap,
            localResources: localResources,
            htmlReplacements: htmlReplacements
        )
    }

    private mutating func scanLine(_ line: String) -> String {
        guard Self.hasMediaCandidate(line) else { return line }
        let chars = Array(line)
        // O(N) precomputed bracket matching so adversarial repeated `![![...` never goes O(N^2).
        var closeBracket = [Int](repeating: -1, count: chars.count)
        var bracketStack: [Int] = []
        var k = 0
        while k < chars.count {
            let c = chars[k]
            if c == "\\" && k + 1 < chars.count {
                k += 2
                continue
            }
            if c == "[" {
                bracketStack.append(k)
            } else if c == "]", let openIdx = bracketStack.popLast() {
                closeBracket[openIdx] = k
            }
            k += 1
        }
        var unclosedTickLengths = Set<Int>()
        var noGtFrom = chars.count
        var out = String()
        out.reserveCapacity(line.count)
        var i = 0
        while i < chars.count {
            let ch = chars[i]
            if ch == "\\" && i + 1 < chars.count {
                out.append(ch)
                out.append(chars[i + 1])
                i += 2
                continue
            }
            if ch == "`" {
                let start = i
                var ticks = 0
                while i < chars.count && chars[i] == "`" { ticks += 1; i += 1 }
                var closeIdx: Int?
                if !unclosedTickLengths.contains(ticks) {
                    var j = i
                    while j < chars.count {
                        if chars[j] == "`" {
                            let runStart = j
                            var run = 0
                            while j < chars.count && chars[j] == "`" { run += 1; j += 1 }
                            if run == ticks {
                                closeIdx = runStart + run
                                break
                            }
                        } else {
                            j += 1
                        }
                    }
                    if closeIdx == nil {
                        unclosedTickLengths.insert(ticks)
                    }
                }
                if let end = closeIdx {
                    out += String(chars[start..<end])
                    i = end
                } else {
                    out += String(chars[start..<i])
                }
                continue
            }

            if ch == "!" && i + 1 < chars.count && chars[i + 1] == "[" {
                if let dest = extractMarkdownImageDestination(chars: chars, from: i, closeBracket: closeBracket) {
                    registerMarkdownImageDestination(dest.rawTarget)
                }
                out.append(ch)
                i += 1
                continue
            }

            if ch == "<" && i < noGtFrom,
               let (tagEnd, replacement) = consumeMediaHTMLTag(chars: chars, from: i, noGtFrom: &noGtFrom) {
                let marker = "LUMENMDMEDIA\(salt)X\(htmlReplacements.count)END"
                htmlReplacements.append(HTMLReplacement(marker: marker, html: replacement))
                out += marker
                i = tagEnd
                continue
            }

            out.append(ch)
            i += 1
        }
        return out
    }

    private func extractMarkdownImageDestination(
        chars: [Character],
        from start: Int,
        closeBracket: [Int]
    ) -> (rawTarget: String, end: Int)? {
        let closeIdx = closeBracket[start + 1]
        guard closeIdx >= 0 else { return nil }
        var j = closeIdx + 1
        guard j < chars.count, chars[j] == "(" else { return nil }
        j += 1
        while j < chars.count && chars[j].isWhitespace { j += 1 }
        guard j < chars.count else { return nil }
        var target = String()
        if chars[j] == "<" {
            j += 1
            while j < chars.count && chars[j] != ">" {
                target.append(chars[j])
                j += 1
            }
            guard j < chars.count else { return nil }
            j += 1
        } else {
            var parenDepth = 0
            while j < chars.count {
                let c = chars[j]
                if c == "\\" && j + 1 < chars.count {
                    target.append(chars[j + 1])
                    j += 2
                    continue
                }
                if c == "(" { parenDepth += 1 }
                else if c == ")" {
                    if parenDepth == 0 { break }
                    parenDepth -= 1
                } else if c.isWhitespace && parenDepth == 0 {
                    break
                }
                target.append(c)
                j += 1
            }
        }
        while j < chars.count && chars[j] != ")" {
            if chars[j] == "\\" { j += 2; continue }
            j += 1
        }
        guard j < chars.count && chars[j] == ")" else { return nil }
        return (target, j + 1)
    }

    private mutating func registerMarkdownImageDestination(_ rawTarget: String) {
        let trimmed = rawTarget.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        switch resolveImageSource(trimmed) {
        case .local(let safeURL):
            imageMap[trimmed] = safeURL
        case .blockedCloud:
            imageMap[trimmed] = "blocked_cloud"
        case .invalid:
            imageMap[trimmed] = "invalid"
        case .remote:
            break
        }
    }

    private mutating func consumeMediaHTMLTag(
        chars: [Character],
        from start: Int,
        noGtFrom: inout Int
    ) -> (Int, String)? {
        let next = start + 1
        guard next < chars.count else { return nil }
        let first = chars[next]
        guard first == "i" || first == "I" || first == "s" || first == "S" else { return nil }
        var nameEnd = next + 1
        while nameEnd < chars.count && chars[nameEnd].isASCII && chars[nameEnd].isLetter {
            nameEnd += 1
        }
        let tagLen = nameEnd - next
        if first == "i" || first == "I" {
            guard tagLen == 3 else { return nil }
        } else {
            guard tagLen == 6,
                  chars[next + 1] == "o" || chars[next + 1] == "O" else { return nil }
        }
        let lowerTag = String(chars[next..<nameEnd]).lowercased()
        guard lowerTag == "img" || lowerTag == "source" else { return nil }
        guard nameEnd < chars.count && (chars[nameEnd].isWhitespace || chars[nameEnd] == "/" || chars[nameEnd] == ">") else {
            return nil
        }

        var quote: Character?
        var gt = nameEnd
        while gt < chars.count {
            let c = chars[gt]
            if let q = quote {
                if c == q { quote = nil }
            } else {
                if c == "\"" || c == "'" { quote = c }
                else if c == ">" { break }
            }
            gt += 1
        }
        guard gt < chars.count, chars[gt] == ">" else {
            if quote == nil {
                noGtFrom = min(noGtFrom, nameEnd)
            }
            return nil
        }
        let attrSlice = String(chars[nameEnd..<gt])
        let attrs = parseAttributes(attrSlice)

        if lowerTag == "img" {
            let rawSrc = attrs["src"] ?? ""
            let alt = attrs["alt"] ?? ""
            let html: String
            switch resolveImageSource(rawSrc) {
            case .local(let safeURL):
                var rebuilt = "<img src=\"\(DocumentPreviewRenderer.escapeHTML(safeURL))\""
                if !alt.isEmpty {
                    rebuilt += " alt=\"\(DocumentPreviewRenderer.escapeHTML(alt))\""
                }
                if let w = sanitizeDimension(attrs["width"]) { rebuilt += " width=\"\(w)\"" }
                if let h = sanitizeDimension(attrs["height"]) { rebuilt += " height=\"\(h)\"" }
                if let title = attrs["title"], !title.isEmpty {
                    rebuilt += " title=\"\(DocumentPreviewRenderer.escapeHTML(title))\""
                }
                rebuilt += ">"
                html = rebuilt
            case .remote(let remoteURL):
                let trimmedAlt = alt.trimmingCharacters(in: .whitespacesAndNewlines)
                let label = trimmedAlt.isEmpty ? (URL(string: remoteURL)?.host ?? "Image") : trimmedAlt
                html = "<span class=\"lumen-remote-badge\">\(DocumentPreviewRenderer.escapeHTML(label))</span>"
            case .blockedCloud:
                let trimmedAlt = alt.trimmingCharacters(in: .whitespacesAndNewlines)
                let label = trimmedAlt.isEmpty ? "Cloud image" : trimmedAlt
                html = "<span class=\"lumen-img-fallback\">\(DocumentPreviewRenderer.escapeHTML(label))</span>"
            case .invalid:
                html = ""
            }
            return (gt + 1, html)
        }

        guard let rawSrcset = attrs["srcset"], !rawSrcset.isEmpty else {
            return (gt + 1, "")
        }
        var safeEntries: [String] = []
        var hasRemoteOrInvalid = false
        for rawEntry in rawSrcset.split(separator: ",") {
            let parts = rawEntry.trimmingCharacters(in: .whitespacesAndNewlines).split(whereSeparator: \.isWhitespace)
            guard let first = parts.first else { continue }
            if case .local(let safeURL) = resolveImageSource(String(first)) {
                if parts.count >= 2, isSafeSrcsetDescriptor(String(parts[1])) {
                    safeEntries.append("\(safeURL) \(parts[1])")
                } else {
                    safeEntries.append(safeURL)
                }
            } else {
                hasRemoteOrInvalid = true
            }
        }
        guard !safeEntries.isEmpty && !hasRemoteOrInvalid else {
            return (gt + 1, "")
        }
        var rebuilt = "<source srcset=\"\(DocumentPreviewRenderer.escapeHTML(safeEntries.joined(separator: ", ")))\""
        if let media = attrs["media"], isSafeMediaQuery(media) {
            rebuilt += " media=\"\(DocumentPreviewRenderer.escapeHTML(media))\""
        }
        if let mime = attrs["type"], isSafeImageMime(mime) {
            rebuilt += " type=\"\(DocumentPreviewRenderer.escapeHTML(mime))\""
        }
        rebuilt += ">"
        return (gt + 1, rebuilt)
    }

    private mutating func resolveImageSource(_ raw: String) -> ResolvedImageSource {
        var trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("<") && trimmed.hasSuffix(">") && trimmed.count >= 2 {
            trimmed = String(trimmed.dropFirst().dropLast()).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        guard !trimmed.isEmpty else { return .invalid }
        let lower = trimmed.lowercased()
        if lower.hasPrefix("http://") || lower.hasPrefix("https://") || lower.hasPrefix("//") {
            return .remote(trimmed)
        }
        if lower.hasPrefix("javascript:") || lower.hasPrefix("vbscript:") || lower.hasPrefix("data:") ||
           lower.hasPrefix("blob:") || lower.hasPrefix("file:") {
            return .invalid
        }
        let pathOnly: String
        if let qIdx = trimmed.firstIndex(where: { $0 == "?" || $0 == "#" }) {
            pathOnly = String(trimmed[..<qIdx])
        } else {
            pathOnly = trimmed
        }
        let decoded = pathOnly.removingPercentEncoding ?? pathOnly
        guard !decoded.isEmpty, !decoded.contains("\0") else { return .invalid }
        let resolved: URL
        if decoded.hasPrefix("/") {
            resolved = URL(fileURLWithPath: decoded).standardizedFileURL
        } else {
            resolved = URL(fileURLWithPath: decoded, relativeTo: baseDirectory).standardizedFileURL
        }
        // Never materialize cloud files; check pending status with materialization disabled.
        let pending = (try? LocalFile.withMaterializationDisabled { isPending(resolved) }) ?? true
        if pending {
            return .blockedCloud
        }
        if let existing = urlToToken[resolved] {
            return .local("lumen-local://res/\(existing)")
        }
        let token = "r\(urlToToken.count)"
        urlToToken[resolved] = token
        localResources[token] = resolved
        return .local("lumen-local://res/\(token)")
    }

    private func parseFenceOpen(_ trimmed: String) -> (marker: Character, length: Int)? {
        guard let first = trimmed.first, first == "`" || first == "~" else { return nil }
        var count = 0
        for ch in trimmed {
            if ch == first { count += 1 } else { break }
        }
        guard count >= 3 else { return nil }
        if first == "`", trimmed.dropFirst(count).contains("`") { return nil }
        return (first, count)
    }

    private func isFenceClose(_ trimmed: String, marker: Character, minLength: Int) -> Bool {
        guard trimmed.count >= minLength else { return false }
        return trimmed.allSatisfy { $0 == marker }
    }

    private func parseAttributes(_ slice: String) -> [String: String] {
        var result: [String: String] = [:]
        let chars = Array(slice)
        var i = 0
        while i < chars.count {
            while i < chars.count && (chars[i].isWhitespace || chars[i] == "/") { i += 1 }
            if i >= chars.count { break }
            var name = String()
            while i < chars.count && !chars[i].isWhitespace && chars[i] != "=" && chars[i] != "/" {
                name.append(chars[i])
                i += 1
            }
            let lowerName = name.lowercased()
            if lowerName.isEmpty { break }
            while i < chars.count && chars[i].isWhitespace { i += 1 }
            var value = ""
            if i < chars.count && chars[i] == "=" {
                i += 1
                while i < chars.count && chars[i].isWhitespace { i += 1 }
                if i < chars.count && (chars[i] == "\"" || chars[i] == "'") {
                    let q = chars[i]
                    i += 1
                    let vStart = i
                    while i < chars.count && chars[i] != q { i += 1 }
                    value = decodeBasicEntities(String(chars[vStart..<i]))
                    if i < chars.count && chars[i] == q { i += 1 }
                } else {
                    let vStart = i
                    while i < chars.count && !chars[i].isWhitespace { i += 1 }
                    value = decodeBasicEntities(String(chars[vStart..<i]))
                }
            }
            if !lowerName.hasPrefix("on") {
                result[lowerName] = value
            }
        }
        return result
    }

    private func decodeBasicEntities(_ value: String) -> String {
        guard value.contains("&") else { return value }
        return value
            .replacingOccurrences(of: "&amp;", with: "&")
            .replacingOccurrences(of: "&quot;", with: "\"")
            .replacingOccurrences(of: "&#39;", with: "'")
            .replacingOccurrences(of: "&lt;", with: "<")
            .replacingOccurrences(of: "&gt;", with: ">")
    }

    private func sanitizeDimension(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !trimmed.isEmpty, trimmed.count <= 10 else { return nil }
        if trimmed.hasSuffix("%") {
            let num = trimmed.dropLast()
            guard !num.isEmpty, num.allSatisfy({ $0.isASCII && $0.isNumber }), let v = Int(num), v > 0, v <= 100 else { return nil }
            return "\(v)%"
        }
        let stripped = trimmed.hasSuffix("px") ? String(trimmed.dropLast(2)) : trimmed
        guard !stripped.isEmpty, stripped.allSatisfy({ $0.isASCII && $0.isNumber }), let v = Int(stripped), v > 0, v <= 4096 else { return nil }
        return "\(v)"
    }

    private func isSafeSrcsetDescriptor(_ descriptor: String) -> Bool {
        guard descriptor.count >= 2 && descriptor.count <= 8 else { return false }
        let suffix = descriptor.last!
        guard suffix == "x" || suffix == "w" else { return false }
        let body = descriptor.dropLast()
        return !body.isEmpty && body.allSatisfy { ($0.isASCII && $0.isNumber) || $0 == "." }
    }

    private func isSafeMediaQuery(_ media: String) -> Bool {
        guard !media.isEmpty && media.count <= 128 else { return false }
        return media.unicodeScalars.allSatisfy { scalar in
            let v = scalar.value
            return (v >= 0x30 && v <= 0x39) || (v >= 0x41 && v <= 0x5A) || (v >= 0x61 && v <= 0x7A) ||
                   scalar == " " || scalar == "(" || scalar == ")" || scalar == ":" || scalar == "-" ||
                   scalar == "." || scalar == "," || scalar == "/"
        }
    }

    private func isSafeImageMime(_ mime: String) -> Bool {
        let lower = mime.lowercased()
        guard lower.hasPrefix("image/"), lower.count <= 40 else { return false }
        return lower.dropFirst(6).allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "+" || $0 == ".") }
    }
}
#endif
