import CryptoKit
import Darwin
import Foundation
import ImageIO
import SQLite3
import UniformTypeIdentifiers

enum ClipboardTemplateExpander: Sendable {
    static let maximumClipboardBytes = 16 * 1024
    private static let tokens = ["{{date}}", "{{time}}", "{{datetime}}", "{{clipboard}}"]
    private static let posixLocale = Locale(identifier: "en_US_POSIX")
    private static let gregorianCalendar = Calendar(identifier: .gregorian)

    static func containsVariables(_ text: String) -> Bool {
        guard text.contains("{{") else { return false }
        return tokens.contains { text.contains($0) }
    }

    static func expand(_ template: String, clipboardText: String? = nil, now: Date = .now,
                       timeZone: TimeZone = .current) -> String {
        guard template.contains("{{") else { return template }
        var output = ""
        output.reserveCapacity(template.count)

        var dateValue: String?
        var timeValue: String?
        var dateTimeValue: String?
        var clipboardValue: String?

        func formatted(_ format: String) -> String {
            let formatter = DateFormatter()
            formatter.calendar = gregorianCalendar
            formatter.locale = posixLocale
            formatter.timeZone = timeZone
            formatter.dateFormat = format
            return formatter.string(from: now)
        }

        var index = template.startIndex
        while index < template.endIndex {
            if template[index] == "{", template[index...].hasPrefix("{{") {
                let slice = template[index...]
                if slice.hasPrefix("{{date}}") {
                    let value = dateValue ?? formatted("yyyy-MM-dd")
                    dateValue = value
                    output.append(value)
                    index = template.index(index, offsetBy: "{{date}}".count)
                    continue
                }
                if slice.hasPrefix("{{time}}") {
                    let value = timeValue ?? formatted("HH:mm")
                    timeValue = value
                    output.append(value)
                    index = template.index(index, offsetBy: "{{time}}".count)
                    continue
                }
                if slice.hasPrefix("{{datetime}}") {
                    let value = dateTimeValue ?? formatted("yyyy-MM-dd HH:mm")
                    dateTimeValue = value
                    output.append(value)
                    index = template.index(index, offsetBy: "{{datetime}}".count)
                    continue
                }
                if slice.hasPrefix("{{clipboard}}") {
                    let value = clipboardValue ?? Self.cappedUTF8(clipboardText ?? "", maxBytes: maximumClipboardBytes)
                    clipboardValue = value
                    output.append(value)
                    index = template.index(index, offsetBy: "{{clipboard}}".count)
                    continue
                }
            }
            output.append(template[index])
            index = template.index(after: index)
        }
        return output
    }

    private static func cappedUTF8(_ value: String, maxBytes: Int) -> String {
        let utf8 = value.utf8
        guard utf8.count > maxBytes else { return value }
        var end = utf8.index(utf8.startIndex, offsetBy: maxBytes, limitedBy: utf8.endIndex) ?? utf8.endIndex
        while end != utf8.endIndex, utf8[end] & 0xc0 == 0x80 { utf8.formIndex(before: &end) }
        return String(decoding: utf8[..<end], as: UTF8.self)
    }
}

enum ClipboardFilterKind: String, CaseIterable, Equatable, Hashable, Sendable, Codable {
    case all
    case text
    case image
    case file
    case pinned

    func stepped(_ delta: Int) -> ClipboardFilterKind {
        let cases = Self.allCases
        guard !cases.isEmpty, let index = cases.firstIndex(of: self) else { return .all }
        let count = cases.count
        return cases[((index + delta) % count + count) % count]
    }
}

enum ClipboardMatchKind: String, Equatable, Hashable, Sendable, Codable {
    case exact
    case body
    case ocr
    case fileBody = "file_body"
    case semanticText = "semantic_text"
    case semanticImage = "semantic_image"
    case fuzzy

    var showsBadge: Bool {
        switch self {
        case .body, .ocr, .fileBody, .semanticText, .semanticImage:
            return true
        case .exact, .fuzzy:
            return false
        }
    }
}

struct ClipboardSearchMatch: Equatable, Hashable, Sendable {
    let matchKind: ClipboardMatchKind
    let score: Double
    let excerpt: String?

    init(matchKind: ClipboardMatchKind, score: Double = 1.0, excerpt: String? = nil) {
        self.matchKind = matchKind
        self.score = score
        self.excerpt = excerpt
    }
}

struct ClipboardSizeRange: Equatable, Decodable, Sendable {
    let min_bytes: UInt64?
    let max_bytes: UInt64?

    func matches(_ bytes: UInt64) -> Bool {
        if let lo = min_bytes, bytes < lo { return false }
        if let hi = max_bytes, bytes > hi { return false }
        return true
    }
}

struct ClipboardTimeRange: Equatable, Decodable, Sendable {
    let min_ms: UInt64?
    let max_ms: UInt64?

    func matches(_ tsMs: UInt64) -> Bool {
        if let lo = min_ms, tsMs < lo { return false }
        if let hi = max_ms, tsMs > hi { return false }
        return true
    }
}

struct EffectiveClipboardQuery: Equatable, Decodable, Sendable {
    let filter: ClipboardFilterKind
    let explicit_filter: ClipboardFilterKind?
    let text: String
    let terms: [String]
    let size_filter: ClipboardSizeRange?
    let time_filter: ClipboardTimeRange?
    let app_filter: String?
    let sort: SearchSortOrder
    let explicit_sort: SearchSortOrder?
    let eligible_for_enriched: Bool

    var eligibleForEnriched: Bool { eligible_for_enriched }

    init(
        filter: ClipboardFilterKind,
        explicit_filter: ClipboardFilterKind?,
        text: String,
        terms: [String],
        size_filter: ClipboardSizeRange? = nil,
        time_filter: ClipboardTimeRange? = nil,
        app_filter: String? = nil,
        sort: SearchSortOrder = .relevance,
        explicit_sort: SearchSortOrder? = nil,
        eligible_for_enriched: Bool = false
    ) {
        self.filter = filter
        self.explicit_filter = explicit_filter
        self.text = text
        self.terms = terms
        self.size_filter = size_filter
        self.time_filter = time_filter
        self.app_filter = app_filter
        self.sort = sort
        self.explicit_sort = explicit_sort
        self.eligible_for_enriched = eligible_for_enriched
    }

    private enum CodingKeys: String, CodingKey {
        case filter
        case explicit_filter
        case text
        case terms
        case size_filter
        case time_filter
        case app_filter
        case sort
        case explicit_sort
        case eligible_for_enriched
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        filter = try c.decode(ClipboardFilterKind.self, forKey: .filter)
        explicit_filter = try c.decodeIfPresent(ClipboardFilterKind.self, forKey: .explicit_filter)
        text = try c.decode(String.self, forKey: .text)
        terms = try c.decode([String].self, forKey: .terms)
        size_filter = try c.decodeIfPresent(ClipboardSizeRange.self, forKey: .size_filter)
        time_filter = try c.decodeIfPresent(ClipboardTimeRange.self, forKey: .time_filter)
        app_filter = try c.decodeIfPresent(String.self, forKey: .app_filter)
        sort = try c.decodeIfPresent(SearchSortOrder.self, forKey: .sort) ?? .relevance
        explicit_sort = try c.decodeIfPresent(SearchSortOrder.self, forKey: .explicit_sort)
        eligible_for_enriched = try c.decodeIfPresent(Bool.self, forKey: .eligible_for_enriched) ?? false
    }
}

struct ClipboardFuseMetaDTO: Encodable, Equatable, Sendable {
    let captured_at_ms: UInt64
    let byte_size: UInt64?
}

struct ClipboardSearchHitDTO: Equatable, Codable, Sendable {
    let id: String
    let match_kind: ClipboardMatchKind
    let score: Double
    let excerpt: String?
}

struct ClipboardLexicalSearchOutcome: Equatable, Sendable {
    let effectiveQuery: EffectiveClipboardQuery
    let items: [ClipboardItem]
    let hits: [ClipboardSearchHitDTO]
    let matchesByID: [Int64: ClipboardSearchMatch]
}

struct ClipboardItem: Identifiable, Equatable, Sendable {
    let id: Int64
    let text: String?    // nil for images; image bytes are read only when needed
    let capturedAt: Date
    let sourceBundleID: String?
    let sourceAppName: String?
    let pinned: Bool
    /// Absolute path of a copied file reference; its bytes are never stored.
    let filePath: String?
    let alias: String?
    /// Optional auto-expiry timestamp for unpinned sensitive clips (`#168`).
    let expiresAt: Date?
    /// Persisted offline Vision OCR text for image clips (`v0.17.0`).
    let ocrText: String?
    /// Lowercase hex-encoded SHA-256 content digest persisted in `clips.digest`.
    let contentDigest: String
    /// Payload size in bytes from SQLite (`LENGTH(image)` / `LENGTH(CAST(text AS BLOB))`);
    /// always `nil` for file clips so cloud placeholders are never touched.
    let byteSize: UInt64?

    var isFile: Bool { filePath != nil }
    var isImage: Bool { text == nil && filePath == nil }
    var hasAlias: Bool { alias?.isEmpty == false }
    var isExpiringSensitive: Bool { !pinned && expiresAt != nil }
    var kindRawValue: String { isFile ? "file" : (isImage ? "image" : "text") }
    var capturedAtMs: UInt64 { UInt64(max(0.0, capturedAt.timeIntervalSince1970 * 1000.0)) }

    /// Stable non-empty lowercase hex digest for `LiveClipRef.digest` across restarts.
    var contentDigestHex: String {
        if !contentDigest.isEmpty { return contentDigest }
        let domainByte: UInt8 = isFile ? 2 : (isImage ? 1 : 0)
        let rawPayload: String = filePath ?? text ?? ocrText ?? "clip:\(id)"
        var data = Data([domainByte])
        data.append(contentsOf: SHA256.hash(data: Data(rawPayload.utf8)))
        return ClipboardStore.hexString(data)
    }

    private struct PreparedTerm {
        let bytes: [UInt8]
        let lowMask: UInt64
        let highMask: UInt64
        let nonAsciiMask: UInt64
        let scalarRanges: [Range<Int>]
        let allIdenticalBytes: Bool
        let kmpLPS: [Int]

        init(_ folded: String) {
            let b = Array(folded.utf8)
            bytes = b
            (lowMask, highMask, nonAsciiMask) = SearchField.presenceMask(b)
            var ranges: [Range<Int>] = []
            ranges.reserveCapacity(folded.unicodeScalars.count)
            var offset = 0
            for scalar in folded.unicodeScalars {
                let end = offset + scalar.utf8.count
                ranges.append(offset..<end)
                offset = end
            }
            scalarRanges = ranges
            let first = b.first ?? 0
            allIdenticalBytes = !b.isEmpty && b.allSatisfy { $0 == first }
            var lps = [Int](repeating: 0, count: b.count)
            var prefix = 0
            if b.count > 1 {
                for index in 1..<b.count {
                    while prefix > 0 && b[index] != b[prefix] { prefix = lps[prefix - 1] }
                    if b[index] == b[prefix] { prefix += 1 }
                    lps[index] = prefix
                }
            }
            kmpLPS = lps
        }
    }

    private struct SearchField: Equatable, Sendable {
        let bytes: [UInt8]
        let lowMask: UInt64
        let highMask: UInt64
        let nonAsciiMask: UInt64

        init(_ value: String) {
            bytes = Array(ClipboardItem.fold(value).utf8)
            (lowMask, highMask, nonAsciiMask) = Self.presenceMask(bytes)
        }

        static func presenceMask(_ bytes: [UInt8]) -> (UInt64, UInt64, UInt64) {
            var low: UInt64 = 0
            var high: UInt64 = 0
            var nonAscii: UInt64 = 0
            for byte in bytes {
                let bit = UInt64(1) << (byte & 63)
                switch byte {
                case 0..<64: low |= bit
                case 64..<128: high |= bit
                default: nonAscii |= bit
                }
            }
            return (low, high, nonAscii)
        }

        @inline(__always)
        private static func load16(_ ptr: UnsafePointer<UInt8>) -> SIMD16<UInt8> {
            var v = SIMD16<UInt8>()
            _ = withUnsafeMutableBytes(of: &v) { memcpy($0.baseAddress!, ptr, 16) }
            return v
        }

        @inline(__always)
        private static func kmpPure(_ hBase: UnsafePointer<UInt8>, _ n: Int, _ nBase: UnsafePointer<UInt8>,
                                    _ m: Int, _ lps: [Int], start: Int) -> Bool {
            lps.withUnsafeBufferPointer { table in
                let lBase = table.baseAddress!
                var i = start
                var j = 0
                while i < n {
                    let b = hBase[i]
                    while j > 0 && nBase[j] != b { j = lBase[j &- 1] }
                    if nBase[j] == b {
                        j &+= 1
                        if j == m { return true }
                    }
                    i &+= 1
                }
                return false
            }
        }

        private static func containsSubstring(haystack: UnsafeBufferPointer<UInt8>, needle: UnsafeBufferPointer<UInt8>,
                                              allIdenticalBytes: Bool, lps: [Int], startOffset: Int) -> Bool {
            let n = haystack.count
            let m = needle.count
            let lastStart = n - m
            guard m > 0, startOffset <= lastStart, let hBase = haystack.baseAddress, let nBase = needle.baseAddress else { return false }
            if m == 1 { return memchr(hBase + startOffset, Int32(nBase[0]), n - startOffset) != nil }

            if allIdenticalBytes {
                let byte = nBase[0]
                var pos = startOffset
                while pos <= lastStart {
                    let end = pos + m - 1
                    if hBase[end] != byte {
                        pos = end + 1
                        continue
                    }
                    var runStart = end
                    while runStart > pos && hBase[runStart - 1] == byte { runStart -= 1 }
                    if runStart == pos { return true }
                    var next = end + 1
                    while next - runStart < m && next < n && hBase[next] == byte { next += 1 }
                    if next - runStart == m { return true }
                    pos = next + 1
                }
                return false
            }

            let off1 = 1
            let off2 = m >> 1
            let off3 = m - 1
            let v0 = SIMD16<UInt8>(repeating: nBase[0])
            let v1 = SIMD16<UInt8>(repeating: nBase[off1])
            let v2 = SIMD16<UInt8>(repeating: nBase[off2])
            let v3 = SIMD16<UInt8>(repeating: nBase[off3])
            var pos = startOffset
            var verifications = 0
            while pos <= lastStart - 15 {
                var mask = (load16(hBase + pos) .== v0) .& (load16(hBase + pos + off3) .== v3)
                if any(mask) {
                    mask = mask .& (load16(hBase + pos + off1) .== v1) .& (load16(hBase + pos + off2) .== v2)
                    if any(mask) {
                        for lane in 0..<16 where mask[lane] {
                            let candidate = pos + lane
                            if m <= 4 || memcmp(hBase + candidate, nBase, m) == 0 { return true }
                            verifications &+= 1
                            if verifications >= 32 {
                                return kmpPure(hBase, n, nBase, m, lps, start: candidate + 1)
                            }
                        }
                    }
                }
                pos &+= 16
            }
            while pos <= lastStart {
                if hBase[pos] == nBase[0] && hBase[pos + off3] == nBase[off3] &&
                    hBase[pos + off1] == nBase[off1] && hBase[pos + off2] == nBase[off2] {
                    if m <= 4 || memcmp(hBase + pos, nBase, m) == 0 { return true }
                    verifications &+= 1
                    if verifications >= 32 { return kmpPure(hBase, n, nBase, m, lps, start: pos + 1) }
                }
                pos &+= 1
            }
            return false
        }

        @inline(__always)
        func contains(_ term: PreparedTerm) -> Bool {
            if (lowMask & term.lowMask) != term.lowMask ||
                (highMask & term.highMask) != term.highMask ||
                (nonAsciiMask & term.nonAsciiMask) != term.nonAsciiMask {
                return false
            }
            return term.bytes.withUnsafeBufferPointer { needle in
                bytes.withUnsafeBufferPointer { field in
                    guard field.count >= needle.count else { return false }
                    return Self.containsSubstring(
                        haystack: field,
                        needle: needle,
                        allIdenticalBytes: term.allIdenticalBytes,
                        lps: term.kmpLPS,
                        startOffset: 0
                    )
                }
            }
        }

        @inline(__always)
        func matchesFuzzy(_ term: PreparedTerm) -> Bool {
            if (lowMask & term.lowMask) != term.lowMask ||
                (highMask & term.highMask) != term.highMask ||
                (nonAsciiMask & term.nonAsciiMask) != term.nonAsciiMask {
                return false
            }
            return term.bytes.withUnsafeBufferPointer { needle in
                bytes.withUnsafeBufferPointer { field in
                    guard field.count >= needle.count,
                          let base = field.baseAddress,
                          let query = needle.baseAddress else { return false }
                    var offset = 0
                    for scalar in term.scalarRanges {
                        let scalarStart = query + scalar.lowerBound
                        let lastStart = field.count - scalar.count
                        while true {
                            guard offset <= lastStart,
                                  let found = memchr(base + offset, Int32(scalarStart.pointee), lastStart - offset + 1) else {
                                return false
                            }
                            offset = UnsafeRawPointer(base).distance(to: UnsafeRawPointer(found))
                            if scalar.count == 1 || memcmp(found, scalarStart, scalar.count) == 0 { break }
                            offset += 1
                        }
                        offset += scalar.count
                    }
                    return true
                }
            }
        }
    }

    private struct SearchIndex: Equatable, Sendable {
        let aliasField: SearchField?
        let fileNameField: SearchField?
        let filePathField: SearchField?
        let textField: SearchField?
        let textScalarCount: Int
        let sourceFields: [SearchField]
        let ocrField: SearchField?

        init(text: String?, ocrText: String?, alias: String?,
             sourceAppName: String?, sourceBundleID: String?, filePath: String?) {
            self.aliasField = alias.map(SearchField.init)
            if let filePath {
                self.fileNameField = SearchField((filePath as NSString).lastPathComponent)
                self.filePathField = SearchField(filePath)
            } else {
                self.fileNameField = nil
                self.filePathField = nil
            }
            self.textField = text.map(SearchField.init)
            self.textScalarCount = text?.unicodeScalars.count ?? 0
            self.sourceFields = [sourceAppName, sourceBundleID].compactMap {
                guard let value = $0, !value.isEmpty else { return nil }
                return SearchField(value)
            }
            self.ocrField = ocrText.map(SearchField.init)
        }
    }

    private let searchIndex: SearchIndex

    init(id: Int64, text: String?, capturedAt: Date, sourceBundleID: String?, sourceAppName: String?, pinned: Bool,
         filePath: String? = nil, alias: String? = nil, expiresAt: Date? = nil,
         ocrText: String? = nil, contentDigest: String = "", byteSize: UInt64? = nil) {
        self.id = id
        self.text = text
        self.capturedAt = capturedAt
        self.sourceBundleID = sourceBundleID
        self.sourceAppName = sourceAppName
        self.pinned = pinned
        self.filePath = filePath
        let nonEmptyAlias = alias.flatMap { $0.isEmpty ? nil : $0 }
        self.alias = nonEmptyAlias
        self.expiresAt = pinned ? nil : expiresAt
        let normalizedOCR = ocrText.flatMap { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : $0 }
        self.ocrText = normalizedOCR
        self.contentDigest = contentDigest
        self.byteSize = byteSize ?? (filePath == nil ? text.map { UInt64($0.utf8.count) } : nil)
        self.searchIndex = SearchIndex(
            text: text,
            ocrText: normalizedOCR,
            alias: nonEmptyAlias,
            sourceAppName: sourceAppName,
            sourceBundleID: sourceBundleID,
            filePath: filePath
        )
    }

    private init(id: Int64, text: String?, capturedAt: Date, sourceBundleID: String?, sourceAppName: String?,
                 pinned: Bool, filePath: String?, alias: String?, expiresAt: Date?,
                 ocrText: String?, contentDigest: String, byteSize: UInt64?, searchIndex: SearchIndex) {
        self.id = id
        self.text = text
        self.capturedAt = capturedAt
        self.sourceBundleID = sourceBundleID
        self.sourceAppName = sourceAppName
        self.pinned = pinned
        self.filePath = filePath
        self.alias = alias
        self.expiresAt = pinned ? nil : expiresAt
        self.ocrText = ocrText
        self.contentDigest = contentDigest
        self.byteSize = byteSize
        self.searchIndex = searchIndex
    }

    func withPinned(_ pinned: Bool) -> ClipboardItem {
        ClipboardItem(id: id, text: text, capturedAt: capturedAt, sourceBundleID: sourceBundleID,
                      sourceAppName: sourceAppName, pinned: pinned, filePath: filePath, alias: alias,
                      expiresAt: pinned ? nil : expiresAt, ocrText: ocrText, contentDigest: contentDigest,
                      byteSize: byteSize, searchIndex: searchIndex)
    }

    func withMetadata(pinned: Bool, alias: String?) -> ClipboardItem {
        ClipboardItem(id: id, text: text, capturedAt: capturedAt, sourceBundleID: sourceBundleID,
                      sourceAppName: sourceAppName, pinned: pinned, filePath: filePath, alias: alias,
                      expiresAt: pinned ? nil : expiresAt, ocrText: ocrText, contentDigest: contentDigest,
                      byteSize: byteSize)
    }

    func withOCRText(_ text: String?) -> ClipboardItem {
        ClipboardItem(id: id, text: self.text, capturedAt: capturedAt, sourceBundleID: sourceBundleID,
                      sourceAppName: sourceAppName, pinned: pinned, filePath: filePath, alias: alias,
                      expiresAt: expiresAt, ocrText: text, contentDigest: contentDigest,
                      byteSize: byteSize)
    }

    func matchesFilter(_ filter: ClipboardFilterKind) -> Bool {
        switch filter {
        case .all: return true
        case .text: return !isFile && !isImage
        case .image: return isImage
        case .file: return isFile
        case .pinned: return pinned
        }
    }

    /// Matches `lumen_domain::clipboard_search::item_matches_effective_filters` 1:1.
    func matchesEffectiveFilters(_ effective: EffectiveClipboardQuery) -> Bool {
        guard matchesFilter(effective.filter) else { return false }
        if let sizeRange = effective.size_filter {
            guard let bytes = byteSize, sizeRange.matches(bytes) else { return false }
        }
        if let timeRange = effective.time_filter {
            guard timeRange.matches(capturedAtMs) else { return false }
        }
        if let appNeedle = effective.app_filter, !appNeedle.isEmpty {
            let matchedApp = sourceAppName.map { Self.fold($0).contains(appNeedle) } == true
                || sourceBundleID.map { Self.fold($0).contains(appNeedle) } == true
            guard matchedApp else { return false }
        }
        return true
    }

    private static func fold(_ value: String) -> String {
        if value.utf8.allSatisfy({ $0 < 128 }) {
            return value.lowercased()
        }
        return value.precomposedStringWithCompatibilityMapping
            .folding(options: [.caseInsensitive, .diacriticInsensitive], locale: nil)
            .precomposedStringWithCompatibilityMapping
    }

    private static let longTextExcerptThreshold = 100
    private static let defaultExcerptMaxChars = 120

    private static func buildMatchExcerpt(_ raw: String, terms: [String], maxChars: Int = defaultExcerptMaxChars) -> String? {
        guard maxChars > 0 else { return nil }
        var compact = ""
        compact.reserveCapacity(min(raw.count, 4096))
        var prevWS = true
        for ch in raw {
            if ch.isWhitespace {
                if !prevWS {
                    compact.append(" ")
                    prevWS = true
                }
            } else {
                compact.append(ch)
                prevWS = false
            }
        }
        if compact.last == " " { compact.removeLast() }
        guard !compact.isEmpty else { return nil }
        let chars = Array(compact)
        if chars.count <= maxChars { return compact }

        let phrase = terms.joined(separator: " ")
        let matchCharStart: Int
        let matchCharEnd: Int
        if compact.utf8.allSatisfy({ $0 < 128 }) {
            let folded = compact.lowercased()
            func findAsciiRange(of needle: String) -> (Int, Int)? {
                guard !needle.isEmpty, let range = folded.range(of: needle) else { return nil }
                let start = folded.utf8.distance(from: folded.startIndex, to: range.lowerBound)
                let end = folded.utf8.distance(from: folded.startIndex, to: range.upperBound)
                return (start, end)
            }
            if let span = findAsciiRange(of: phrase) ?? terms.compactMap(findAsciiRange(of:)).min(by: { $0.0 < $1.0 }) {
                matchCharStart = min(span.0, chars.count)
                matchCharEnd = min(span.1, chars.count)
            } else {
                matchCharStart = 0
                matchCharEnd = 0
            }
        } else {
            var folded = ""
            folded.reserveCapacity(compact.count)
            var offsetToChar: [Int] = []
            offsetToChar.reserveCapacity(compact.count)
            for (ci, ch) in chars.enumerated() {
                let piece = fold(String(ch))
                folded.append(piece)
                for _ in piece.utf8 { offsetToChar.append(ci) }
            }
            func findByteRange(of needle: String) -> (Int, Int)? {
                guard !needle.isEmpty, let range = folded.range(of: needle) else { return nil }
                let start = folded.utf8.distance(from: folded.startIndex, to: range.lowerBound)
                let end = folded.utf8.distance(from: folded.startIndex, to: range.upperBound)
                return (start, end)
            }
            if let span = findByteRange(of: phrase) ?? terms.compactMap(findByteRange(of:)).min(by: { $0.0 < $1.0 }),
               span.0 < offsetToChar.count {
                matchCharStart = offsetToChar[span.0]
                let endByte = min(max(span.1 - 1, span.0), offsetToChar.count - 1)
                matchCharEnd = offsetToChar[endByte] + 1
            } else {
                matchCharStart = 0
                matchCharEnd = 0
            }
        }

        let matchLen = max(0, matchCharEnd - matchCharStart)
        var winStart = matchLen >= maxChars ? matchCharStart : max(0, matchCharStart - (maxChars - matchLen) / 3)
        var winEnd = min(chars.count, winStart + maxChars)
        if winEnd == chars.count {
            winStart = max(0, chars.count - maxChars)
        }
        if winStart > 0 {
            let probeEnd = min(winEnd, winStart + 12)
            if let rel = chars[winStart..<probeEnd].firstIndex(where: \.isWhitespace), rel < matchCharStart {
                winStart = rel + 1
                winEnd = min(chars.count, winStart + maxChars)
            }
        }
        var out = ""
        out.reserveCapacity(maxChars + 4)
        if winStart > 0 { out.append("…") }
        out.append(String(chars[winStart..<winEnd]).trimmingCharacters(in: .whitespaces))
        if winEnd < chars.count { out.append("…") }
        return out
    }

    private struct ParseRequestDTO: Encodable {
        let op = "parse"
        let query: String
        let ui_filter: ClipboardFilterKind
        let ui_sort: SearchSortOrder
        let now_ms: UInt64
        let tz_offset_secs: Int32
    }

    private struct ParseReplyDTO: Decodable {
        let result: EffectiveClipboardQuery?
    }

    private struct LexicalCandidateDTO: Encodable {
        let id: String
        let kind: String
        let pinned: Bool
        let text: String?
        let ocr_text: String?
        let alias: String?
        let source_app: String?
        let file_paths: [String]
        let captured_at_ms: UInt64
        let byte_size: UInt64?
        let source_bundle_id: String?
    }

    private struct LexicalRequestDTO: Encodable {
        let op = "lexical"
        let query: String
        let ui_filter: ClipboardFilterKind
        let ui_sort: SearchSortOrder
        let now_ms: UInt64
        let tz_offset_secs: Int32
        let items: [LexicalCandidateDTO]
        let limit: Int
    }

    private struct LexicalResultDTO: Decodable {
        let effective_query: EffectiveClipboardQuery
        let hits: [ClipboardSearchHitDTO]
    }

    private struct LexicalReplyDTO: Decodable {
        let result: LexicalResultDTO?
    }

    private struct HintsRequestDTO: Encodable {
        let op = "hints"
        let query: String
        let recent_apps: [String]
        let is_zh: Bool
    }

    private struct FilterHintDTO: Decodable {
        let code: String
        let desc: String
        let replacement: String
        let primary: Bool
    }

    private struct HintsResultDTO: Decodable {
        let hints: [FilterHintDTO]
    }

    private struct HintsReplyDTO: Decodable {
        let result: HintsResultDTO?
    }

    private struct FuseRequestDTO: Encodable {
        let op = "fuse"
        let lexical: [ClipboardSearchHitDTO]
        let enriched: [ClipboardSearchHitDTO]
        let sort: SearchSortOrder
        let meta: [String: ClipboardFuseMetaDTO]?
        let limit: Int
    }

    private struct FuseResultDTO: Decodable {
        let hits: [ClipboardSearchHitDTO]
    }

    private struct FuseReplyDTO: Decodable {
        let result: FuseResultDTO?
    }

    private static func callDomainSearch<Request: Encodable, Reply: Decodable>(_ request: Request) -> Reply? {
        guard var bytes = try? JSONEncoder().encode(request) else { return nil }
        bytes.append(0)
        let output: UnsafeMutablePointer<CChar>? = bytes.withUnsafeBytes { raw in
            guard let base = raw.bindMemory(to: CChar.self).baseAddress else { return nil }
            return lumen_domain_clipboard_search_json(base)
        }
        guard let output else { return nil }
        defer { lumen_string_free(output) }
        let data = Data(bytesNoCopy: output, count: strlen(output), deallocator: .none)
        return try? JSONDecoder().decode(Reply.self, from: data)
    }

    /// Parses clipboard query & inline/bare/structured filters via shared Rust `lumen_domain_clipboard_search_json`.
    static func parseQuery(
        _ query: String,
        uiFilter: ClipboardFilterKind = .all,
        uiSort: SearchSortOrder = .relevance,
        now: Date = .now,
        timeZone: TimeZone = .current
    ) -> EffectiveClipboardQuery {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            return EffectiveClipboardQuery(
                filter: uiFilter,
                explicit_filter: nil,
                text: "",
                terms: [],
                sort: uiSort,
                explicit_sort: nil
            )
        }
        let nowMs = UInt64(max(0.0, now.timeIntervalSince1970 * 1000.0))
        let tzOffset = Int32(timeZone.secondsFromGMT(for: now))
        if let reply: ParseReplyDTO = callDomainSearch(
            ParseRequestDTO(query: query, ui_filter: uiFilter, ui_sort: uiSort, now_ms: nowMs, tz_offset_secs: tzOffset)
        ), let parsed = reply.result {
            return parsed
        }
        return EffectiveClipboardQuery(
            filter: uiFilter,
            explicit_filter: nil,
            text: trimmed,
            terms: [fold(trimmed)],
            sort: uiSort,
            explicit_sort: nil
        )
    }

    /// Strips any inline `sort:...` tokens from a clipboard search field value while preserving
    /// any leading clipboard command prefix (`cb `, `clip `, `剪贴板 `).
    static func strippingSortTokens(from raw: String) -> String {
        let (commandPrefix, body) = splitLeadingClipboardCommandPrefix(raw)
        let cleanedBody = LauncherFileQuery.replacingSortToken(in: body, with: nil)
        return commandPrefix + cleanedBody
    }

    /// Splits an optional leading clipboard command prefix (`cb `, `clip `, `剪贴板 `) so Tab/click
    /// replacements preserve the user's command prefix cleanly while still working in standalone
    /// clipboard hotkey mode (`raw` without prefix).
    private static func splitLeadingClipboardCommandPrefix(_ raw: String) -> (prefix: String, body: String) {
        guard let firstWS = raw.firstIndex(where: { $0 == " " || $0 == "\t" }) else {
            let lower = raw.lowercased()
            if lower == "cb" || lower == "clip" || raw == "剪贴板" {
                return (raw, "")
            }
            return ("", raw)
        }
        let head = raw[..<firstWS]
        let lowerHead = head.lowercased()
        guard lowerHead == "cb" || lowerHead == "clip" || head == "剪贴板" else {
            return ("", raw)
        }
        var bodyStart = firstWS
        while bodyStart < raw.endIndex && (raw[bodyStart] == " " || raw[bodyStart] == "\t") {
            bodyStart = raw.index(after: bodyStart)
        }
        return (String(raw[..<bodyStart]), String(raw[bodyStart...]))
    }

    /// Returns inline Tab-completion filter hints for clipboard search via shared Rust
    /// `lumen_domain_clipboard_search_json` (`op: "hints"`), preserving any leading command prefix.
    static func suggestFilterHints(
        for raw: String,
        recentApps: [String],
        chinese: Bool
    ) -> [QueryFilterHint] {
        guard !raw.isEmpty, raw.last?.isWhitespace == false else { return [] }
        let (commandPrefix, innerQuery) = splitLeadingClipboardCommandPrefix(raw)
        guard !innerQuery.isEmpty, innerQuery.last?.isWhitespace == false else { return [] }
        guard let reply: HintsReplyDTO = callDomainSearch(
            HintsRequestDTO(query: innerQuery, recent_apps: recentApps, is_zh: chinese)
        ), let hints = reply.result?.hints else {
            return []
        }
        return hints.map { hint in
            QueryFilterHint(
                code: hint.code,
                desc: hint.desc,
                replacement: commandPrefix + hint.replacement,
                primary: hint.primary
            )
        }
    }

    private func scoreLexical(
        phraseTerm: PreparedTerm,
        preparedTerms: [PreparedTerm],
        rawTerms: [String]
    ) -> ClipboardSearchHitDTO? {
        let idx = searchIndex

        // Tier 1: Exact contiguous phrase hit (1:1 with lumen_domain::clipboard_search::score_lexical_item).
        if idx.aliasField?.contains(phraseTerm) == true || idx.fileNameField?.contains(phraseTerm) == true {
            return ClipboardSearchHitDTO(id: String(id), match_kind: .exact, score: 1.0, excerpt: nil)
        }
        if let rawText = text, idx.textField?.contains(phraseTerm) == true {
            let isLong = idx.textScalarCount > Self.longTextExcerptThreshold
            return ClipboardSearchHitDTO(
                id: String(id),
                match_kind: isLong ? .body : .exact,
                score: isLong ? 0.90 : 0.95,
                excerpt: isLong ? Self.buildMatchExcerpt(rawText, terms: rawTerms) : nil
            )
        }
        if idx.sourceFields.contains(where: { $0.contains(phraseTerm) }) || idx.filePathField?.contains(phraseTerm) == true {
            return ClipboardSearchHitDTO(id: String(id), match_kind: .exact, score: 0.88, excerpt: nil)
        }
        if let rawOCR = ocrText, idx.ocrField?.contains(phraseTerm) == true {
            return ClipboardSearchHitDTO(
                id: String(id),
                match_kind: .ocr,
                score: 0.85,
                excerpt: Self.buildMatchExcerpt(rawOCR, terms: rawTerms)
            )
        }

        // Tier 2: Multi-token AND match across the union of searchable fields.
        if preparedTerms.count > 1 {
            var allMatched = true
            var neededOCR = false
            var matchedText = false
            for term in preparedTerms {
                if idx.textField?.contains(term) == true {
                    matchedText = true
                    continue
                }
                if idx.aliasField?.contains(term) == true
                    || idx.fileNameField?.contains(term) == true
                    || idx.filePathField?.contains(term) == true
                    || idx.sourceFields.contains(where: { $0.contains(term) })
                {
                    continue
                }
                if idx.ocrField?.contains(term) == true {
                    neededOCR = true
                    continue
                }
                allMatched = false
                break
            }
            if allMatched {
                if neededOCR {
                    return ClipboardSearchHitDTO(
                        id: String(id),
                        match_kind: .ocr,
                        score: 0.72,
                        excerpt: ocrText.flatMap { Self.buildMatchExcerpt($0, terms: rawTerms) }
                    )
                }
                if matchedText, let rawText = text, idx.textScalarCount > Self.longTextExcerptThreshold {
                    return ClipboardSearchHitDTO(
                        id: String(id),
                        match_kind: .body,
                        score: 0.75,
                        excerpt: Self.buildMatchExcerpt(rawText, terms: rawTerms)
                    )
                }
                return ClipboardSearchHitDTO(id: String(id), match_kind: .exact, score: 0.78, excerpt: nil)
            }
        }

        // Tier 3: Single-token subsequence fuzzy fallback (char len >= 2).
        if preparedTerms.count == 1 && preparedTerms[0].scalarRanges.count >= 2 {
            let needle = preparedTerms[0]
            let fuzzyHit = idx.aliasField?.matchesFuzzy(needle) == true
                || idx.fileNameField?.matchesFuzzy(needle) == true
                || idx.sourceFields.contains(where: { $0.matchesFuzzy(needle) })
                || idx.textField?.matchesFuzzy(needle) == true
                || idx.ocrField?.matchesFuzzy(needle) == true
            if fuzzyHit {
                return ClipboardSearchHitDTO(id: String(id), match_kind: .fuzzy, score: 0.40, excerpt: nil)
            }
        }

        return nil
    }

    /// Matches `lumen_domain::clipboard_search::compare_clipboard_sort_meta` 1:1 (NULLS / 0 LAST).
    private static func compareSortMeta(_ sort: SearchSortOrder, lhs: ClipboardItem, rhs: ClipboardItem) -> ComparisonResult {
        func cmpTimeDesc(_ a: UInt64?, _ b: UInt64?) -> ComparisonResult {
            switch (a, b) {
            case (nil, nil): return .orderedSame
            case (nil, .some): return .orderedDescending
            case (.some, nil): return .orderedAscending
            case (.some(let x), .some(let y)):
                if x == y { return .orderedSame }
                return x > y ? .orderedAscending : .orderedDescending
            }
        }
        func cmpTimeAsc(_ a: UInt64?, _ b: UInt64?) -> ComparisonResult {
            switch (a, b) {
            case (nil, nil): return .orderedSame
            case (nil, .some): return .orderedDescending
            case (.some, nil): return .orderedAscending
            case (.some(let x), .some(let y)):
                if x == y { return .orderedSame }
                return x < y ? .orderedAscending : .orderedDescending
            }
        }
        let aTime: UInt64? = lhs.capturedAtMs > 0 ? lhs.capturedAtMs : nil
        let bTime: UInt64? = rhs.capturedAtMs > 0 ? rhs.capturedAtMs : nil
        switch sort {
        case .relevance:
            return .orderedSame
        case .timeDesc:
            return cmpTimeDesc(aTime, bTime)
        case .timeAsc:
            return cmpTimeAsc(aTime, bTime)
        case .sizeDesc:
            switch (lhs.byteSize, rhs.byteSize) {
            case (nil, nil): return cmpTimeDesc(aTime, bTime)
            case (nil, .some): return .orderedDescending
            case (.some, nil): return .orderedAscending
            case (.some(let x), .some(let y)):
                if x != y { return x > y ? .orderedAscending : .orderedDescending }
                return cmpTimeDesc(aTime, bTime)
            }
        case .sizeAsc:
            switch (lhs.byteSize, rhs.byteSize) {
            case (nil, nil): return cmpTimeDesc(aTime, bTime)
            case (nil, .some): return .orderedDescending
            case (.some, nil): return .orderedAscending
            case (.some(let x), .some(let y)):
                if x != y { return x < y ? .orderedAscending : .orderedDescending }
                return cmpTimeDesc(aTime, bTime)
            }
        }
    }

    /// Executes full lexical clipboard search directly through `lumen_domain_clipboard_search_json`
    /// (`op: "lexical"`) forwarding `ui_filter` and `ui_sort`.
    static func searchLexicalDomainFFI(
        _ items: [ClipboardItem],
        query: String,
        uiFilter: ClipboardFilterKind = .all,
        uiSort: SearchSortOrder = .relevance,
        limit: Int = 500,
        now: Date = .now,
        timeZone: TimeZone = .current
    ) -> ClipboardLexicalSearchOutcome? {
        let effectiveLimit = max(limit, 0)
        let nowMs = UInt64(max(0.0, now.timeIntervalSince1970 * 1000.0))
        let tzOffset = Int32(timeZone.secondsFromGMT(for: now))
        let candidates = items.map { item in
            LexicalCandidateDTO(
                id: String(item.id),
                kind: item.kindRawValue,
                pinned: item.pinned,
                text: item.text,
                ocr_text: item.ocrText,
                alias: item.alias,
                source_app: item.sourceAppName,
                file_paths: item.filePath.map { [$0] } ?? [],
                captured_at_ms: item.capturedAtMs,
                byte_size: item.byteSize,
                source_bundle_id: item.sourceBundleID
            )
        }
        guard let reply: LexicalReplyDTO = callDomainSearch(
            LexicalRequestDTO(
                query: query,
                ui_filter: uiFilter,
                ui_sort: uiSort,
                now_ms: nowMs,
                tz_offset_secs: tzOffset,
                items: candidates,
                limit: effectiveLimit
            )
        ), let result = reply.result else {
            return nil
        }
        let byID = Dictionary(uniqueKeysWithValues: items.map { ($0.id, $0) })
        var matchedItems: [ClipboardItem] = []
        var matchesByID: [Int64: ClipboardSearchMatch] = [:]
        matchedItems.reserveCapacity(result.hits.count)
        let hasTextTerms = !result.effective_query.terms.isEmpty
        for hit in result.hits {
            guard let id = Int64(hit.id), let item = byID[id] else { continue }
            matchedItems.append(item)
            if hasTextTerms {
                matchesByID[id] = ClipboardSearchMatch(
                    matchKind: hit.match_kind,
                    score: hit.score,
                    excerpt: hit.excerpt
                )
            }
        }
        return ClipboardLexicalSearchOutcome(
            effectiveQuery: result.effective_query,
            items: matchedItems,
            hits: result.hits,
            matchesByID: matchesByID
        )
    }

    static func searchLexical(
        _ items: [ClipboardItem],
        query: String,
        uiFilter: ClipboardFilterKind = .all,
        uiSort: SearchSortOrder = .relevance,
        limit: Int = 500,
        now: Date = .now,
        timeZone: TimeZone = .current
    ) -> ClipboardLexicalSearchOutcome {
        let effective = parseQuery(query, uiFilter: uiFilter, uiSort: uiSort, now: now, timeZone: timeZone)
        let effectiveLimit = max(limit, 0)
        guard effectiveLimit > 0, !items.isEmpty else {
            return ClipboardLexicalSearchOutcome(effectiveQuery: effective, items: [], hits: [], matchesByID: [:])
        }

        let foldedTerms = effective.text
            .split(whereSeparator: \.isWhitespace)
            .map { fold(String($0)) }
            .filter { !$0.isEmpty }
        if foldedTerms.isEmpty {
            let matched: [ClipboardItem]
            if effective.sort.isExplicit {
                var filtered = items.enumerated().filter { $0.element.matchesEffectiveFilters(effective) }
                filtered.sort { lhs, rhs in
                    let cmp = compareSortMeta(effective.sort, lhs: lhs.element, rhs: rhs.element)
                    if cmp != .orderedSame { return cmp == .orderedAscending }
                    return lhs.offset < rhs.offset
                }
                matched = Array(filtered.prefix(effectiveLimit).map(\.element))
            } else {
                matched = Array(items.filter { $0.matchesEffectiveFilters(effective) }.prefix(effectiveLimit))
            }
            let hits = matched.map {
                ClipboardSearchHitDTO(id: String($0.id), match_kind: .exact, score: 1.0, excerpt: nil)
            }
            return ClipboardLexicalSearchOutcome(
                effectiveQuery: effective,
                items: matched,
                hits: hits,
                matchesByID: [:]
            )
        }

        let phrase = foldedTerms.joined(separator: " ")
        let phraseTerm = PreparedTerm(phrase)
        let preparedTerms = foldedTerms.count == 1 ? [phraseTerm] : foldedTerms.map(PreparedTerm.init)

        var scored: [(recencyIdx: Int, item: ClipboardItem, hit: ClipboardSearchHitDTO)] = []
        scored.reserveCapacity(min(items.count, effectiveLimit))
        for (idx, item) in items.enumerated() {
            guard item.matchesEffectiveFilters(effective) else { continue }
            if let hit = item.scoreLexical(phraseTerm: phraseTerm, preparedTerms: preparedTerms, rawTerms: foldedTerms) {
                scored.append((idx, item, hit))
            }
        }

        if effective.sort.isExplicit {
            scored.sort { lhs, rhs in
                let cmp = compareSortMeta(effective.sort, lhs: lhs.item, rhs: rhs.item)
                if cmp != .orderedSame { return cmp == .orderedAscending }
                return lhs.recencyIdx < rhs.recencyIdx
            }
        } else {
            scored.sort { lhs, rhs in
                if lhs.hit.score != rhs.hit.score { return lhs.hit.score > rhs.hit.score }
                return lhs.recencyIdx < rhs.recencyIdx
            }
        }

        let capped = scored.prefix(effectiveLimit)
        var matchedItems: [ClipboardItem] = []
        var hits: [ClipboardSearchHitDTO] = []
        var matchesByID: [Int64: ClipboardSearchMatch] = [:]
        matchedItems.reserveCapacity(capped.count)
        hits.reserveCapacity(capped.count)
        matchesByID.reserveCapacity(capped.count)

        for entry in capped {
            matchedItems.append(entry.item)
            hits.append(entry.hit)
            matchesByID[entry.item.id] = ClipboardSearchMatch(
                matchKind: entry.hit.match_kind,
                score: entry.hit.score,
                excerpt: entry.hit.excerpt
            )
        }
        return ClipboardLexicalSearchOutcome(
            effectiveQuery: effective,
            items: matchedItems,
            hits: hits,
            matchesByID: matchesByID
        )
    }

    static func fuseHits(
        lexical: [ClipboardSearchHitDTO],
        enriched: [ClipboardSearchHitDTO],
        sort: SearchSortOrder = .relevance,
        meta: [String: ClipboardFuseMetaDTO]? = nil,
        limit: Int = 500
    ) -> [ClipboardSearchHitDTO] {
        guard limit > 0, !lexical.isEmpty || !enriched.isEmpty else { return [] }
        if let reply: FuseReplyDTO = callDomainSearch(
            FuseRequestDTO(lexical: lexical, enriched: enriched, sort: sort, meta: meta, limit: limit)
        ), let result = reply.result {
            return result.hits
        }
        return Array(lexical.prefix(limit))
    }

    /// Filter and rank clipboard items via `lumen_domain_clipboard_search_json` query parsing
    /// and pre-computed SIMD/KMP lexical scoring matching `lumen_domain::clipboard_search` 1:1.
    static func filtered(
        _ items: [ClipboardItem],
        for query: String,
        filter: ClipboardFilterKind = .all,
        sort: SearchSortOrder = .relevance
    ) -> [ClipboardItem] {
        searchLexical(items, query: query, uiFilter: filter, uiSort: sort, limit: max(items.count, 1)).items
    }
}

final class ClipboardStore: @unchecked Sendable {
    struct UpsertResult: Sendable {
        let item: ClipboardItem
        let evictedIDs: Set<Int64>
    }

    static let maximumTextBytes = 32 * 1024
    static let maximumImageBytes = 2 * 1024 * 1024
    static let defaultLimit = 200
    private static let maximumLimit = 500
    static let defaultSensitiveTTL = 90
    static let allowedSensitiveTTLs: [Int] = [0, 60, 90, 120]

    static func normalizeSensitiveTTL(_ raw: Int) -> Int {
        if raw <= 0 { return 0 }
        let candidates = [60, 90, 120]
        return candidates.min { lhs, rhs in
            let dl = abs(raw - lhs)
            let dr = abs(raw - rhs)
            if dl != dr { return dl < dr }
            return lhs == defaultSensitiveTTL
        } ?? defaultSensitiveTTL
    }

    static func isSensitiveText(_ text: String) -> Bool {
        text.withCString { ptr in
            lumen_is_sensitive_clipboard_text(ptr)
        }
    }
    static let defaultDirectory = canonicalStorageAnchor(FileManager.default.homeDirectoryForCurrentUser)
        .appendingPathComponent("Library/Application Support/Lumen/Clipboard", isDirectory: true)

    // Resolve only the trusted starting point, never the private path below it.
    // Foundation may abbreviate /private/var to the system symlink /var.
    static func canonicalStorageAnchor(_ url: URL) -> URL {
        guard let path = realpath(url.path, nil) else { return url }
        defer { free(path) }
        return URL(fileURLWithPath: String(cString: path), isDirectory: true)
    }

    private static let systemRootAliases: [(prefix: String, target: String)] = {
        ["/var", "/tmp", "/etc"].compactMap { raw in
            let resolved = canonicalStorageAnchor(URL(fileURLWithPath: raw, isDirectory: true)).path
            return resolved != raw ? (raw, resolved) : nil
        }
    }()

    private static func canonicalizeSystemRoot(_ url: URL) -> URL {
        let path = url.path
        for alias in systemRootAliases {
            if path == alias.prefix {
                return URL(fileURLWithPath: alias.target, isDirectory: true)
            }
            if path.hasPrefix(alias.prefix + "/") {
                let suffix = String(path.dropFirst(alias.prefix.count))
                return URL(fileURLWithPath: alias.target + suffix, isDirectory: url.hasDirectoryPath)
            }
        }
        return url
    }
    private static let databaseName = ".history.sqlite"
    static let vectorsDatabaseName = ".vectors.sqlite"
    static let vectorsDatabaseURL = defaultDirectory.appendingPathComponent(vectorsDatabaseName)

    let directory: URL
    var vectorsDatabaseURL: URL { directory.appendingPathComponent(Self.vectorsDatabaseName) }
    private let lock = NSLock()
    private var connection: OpaquePointer?
    private var limit: Int

    init(directory: URL = ClipboardStore.defaultDirectory, limit: Int = ClipboardStore.defaultLimit) {
        self.directory = Self.canonicalizeSystemRoot(directory)
        self.limit = Self.boundedLimit(limit)
    }

    deinit {
        lock.withLock {
            sqlite3_close(connection)
            connection = nil
        }
    }

    static func boundedLimit(_ limit: Int) -> Int { min(max(1, limit), maximumLimit) }

    func contains(_ url: URL) -> Bool {
        let root = directory.path
        func isPrivate(_ path: String) -> Bool { path == root || path.hasPrefix(root + "/") }
        let resolvedURL = url.resolvingSymlinksInPath()
        return isPrivate(url.path)
            || isPrivate(resolvedURL.path)
            || isPrivate(Self.canonicalizeSystemRoot(url).path)
            || isPrivate(Self.canonicalizeSystemRoot(resolvedURL).path)
    }

    static func normalizedAlias(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !trimmed.isEmpty, trimmed.count <= 32 else { return nil }
        let hasForbidden = trimmed.unicodeScalars.contains {
            CharacterSet.whitespacesAndNewlines.contains($0) || CharacterSet.controlCharacters.contains($0)
        }
        return hasForbidden ? nil : trimmed
    }

    private static func validatedOptionalAlias(_ raw: String?) -> (valid: Bool, value: String?) {
        guard let raw else { return (true, nil) }
        if raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return (true, nil) }
        guard let normalized = normalizedAlias(raw) else { return (false, nil) }
        return (true, normalized)
    }

    private static func boundedText(_ value: String) -> String? {
        let utf8 = value.utf8
        var end = utf8.index(utf8.startIndex, offsetBy: maximumTextBytes, limitedBy: utf8.endIndex) ?? utf8.endIndex
        // Back up at most three bytes to avoid truncating a UTF-8 scalar.
        while end != utf8.endIndex, utf8[end] & 0xc0 == 0x80 { utf8.formIndex(before: &end) }
        let bounded = String(decoding: utf8[..<end], as: UTF8.self)
        return bounded.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : bounded
    }

    static func hexString(_ data: Data?) -> String {
        guard let data, !data.isEmpty else { return "" }
        let hexChars: [UInt8] = Array("0123456789abcdef".utf8)
        var out = [UInt8]()
        out.reserveCapacity(data.count * 2)
        for byte in data {
            out.append(hexChars[Int(byte >> 4)])
            out.append(hexChars[Int(byte & 0x0f)])
        }
        return String(decoding: out, as: UTF8.self)
    }

    private func selectItemsLocked(_ db: OpaquePointer, whereClause: String = "", orderBy: String) throws -> [ClipboardItem] {
        typealias RawRow = (id: Int64, text: String?, capturedAt: Date, bundleID: String?, appName: String?,
                            pinned: Bool, filePath: String?, alias: String?, expiresAt: Date?,
                            ocrText: String?, contentDigest: String, byteSize: UInt64?)
        let sql = "SELECT id, text, captured, bundle_id, app_name, pinned, file_path, alias, expires_at, ocr_text, digest, COALESCE(LENGTH(image), LENGTH(CAST(text AS BLOB))) FROM clips \(whereClause) ORDER BY \(orderBy)"
        let rows: [RawRow] = try statement(db, sql) { row in
            var records: [RawRow] = []
            while try next(row) {
                let isPinned = sqlite3_column_int(row, 5) != 0
                let rawExpires: Date? = sqlite3_column_type(row, 8) == SQLITE_NULL
                    ? nil
                    : Date(timeIntervalSince1970: sqlite3_column_double(row, 8))
                let rawByteSize: UInt64? = sqlite3_column_type(row, 11) == SQLITE_NULL
                    ? nil
                    : UInt64(max(0, sqlite3_column_int64(row, 11)))
                records.append((sqlite3_column_int64(row, 0), text(row, 1),
                                Date(timeIntervalSince1970: sqlite3_column_double(row, 2)),
                                text(row, 3), text(row, 4), isPinned,
                                text(row, 6), text(row, 7), isPinned ? nil : rawExpires,
                                text(row, 9), Self.hexString(data(row, 10)), rawByteSize))
            }
            return records
        }
        return rows.map {
            ClipboardItem(id: $0.id, text: $0.text, capturedAt: $0.capturedAt,
                          sourceBundleID: $0.bundleID, sourceAppName: $0.appName, pinned: $0.pinned,
                          filePath: $0.filePath, alias: $0.alias, expiresAt: $0.expiresAt,
                          ocrText: $0.ocrText, contentDigest: $0.contentDigest, byteSize: $0.byteSize)
        }
    }

    func items() throws -> [ClipboardItem] {
        try lock.withLock {
            guard let db = try databaseLocked() else { return [] }
            return try selectItemsLocked(db, orderBy: "recency DESC")
        }
    }

    func templateItems() throws -> [ClipboardItem] {
        try lock.withLock {
            guard let db = try databaseLocked() else { return [] }
            return try selectItemsLocked(db, whereClause: "WHERE alias IS NOT NULL AND alias != ''",
                                         orderBy: "pinned DESC, recency DESC")
        }
    }

    func addText(_ value: String, capturedAt: Date, bundleID: String?, appName: String?,
                 sensitiveTTLSeconds: Int = 0) throws -> Bool {
        try upsertText(value, capturedAt: capturedAt, bundleID: bundleID, appName: appName,
                       sensitiveTTLSeconds: sensitiveTTLSeconds) != nil
    }

    func upsertText(_ value: String, capturedAt: Date, bundleID: String?, appName: String?,
                    sensitiveTTLSeconds: Int = 0) throws -> UpsertResult? {
        guard let bounded = Self.boundedText(value) else { return nil }
        let normalizedTTL = Self.normalizeSensitiveTTL(sensitiveTTLSeconds)
        let expiresAt: Date? = (normalizedTTL > 0 && Self.isSensitiveText(bounded))
            ? capturedAt.addingTimeInterval(TimeInterval(normalizedTTL))
            : nil
        return try upsert(text: bounded, image: nil, thumbnail: nil, filePath: nil, bytes: Data(bounded.utf8),
                          capturedAt: capturedAt, bundleID: bundleID, appName: appName, expiresAt: expiresAt)
    }

    func addImage(_ png: Data, thumbnail: Data, capturedAt: Date, bundleID: String?, appName: String?) throws -> Bool {
        try upsertImage(png, thumbnail: thumbnail, capturedAt: capturedAt, bundleID: bundleID, appName: appName) != nil
    }

    func upsertImage(_ png: Data, thumbnail: Data, capturedAt: Date, bundleID: String?, appName: String?) throws -> UpsertResult? {
        guard !png.isEmpty, png.count <= Self.maximumImageBytes,
              !thumbnail.isEmpty, thumbnail.count <= Self.maximumImageBytes else { return nil }
        return try upsert(text: nil, image: png, thumbnail: thumbnail, filePath: nil, bytes: png,
                          capturedAt: capturedAt, bundleID: bundleID, appName: appName)
    }

    func addFile(_ path: String, capturedAt: Date, bundleID: String?, appName: String?) throws -> Bool {
        try upsertFile(path, capturedAt: capturedAt, bundleID: bundleID, appName: appName) != nil
    }

    /// Records a reference to a copied file. Only the path is stored; the file is never read here.
    func upsertFile(_ path: String, capturedAt: Date, bundleID: String?, appName: String?) throws -> UpsertResult? {
        guard !path.isEmpty else { return nil }
        return try upsert(text: nil, image: nil, thumbnail: nil, filePath: path, bytes: Data(path.utf8),
                          capturedAt: capturedAt, bundleID: bundleID, appName: appName)
    }

    private static func contentDigest(domainByte: UInt8, bytes: Data) -> Data {
        var digest = Data([domainByte])
        digest.append(contentsOf: SHA256.hash(data: bytes))
        return digest
    }

    private func upsert(text: String?, image: Data?, thumbnail: Data?, filePath: String?, bytes: Data,
                        capturedAt: Date, bundleID: String?, appName: String?, expiresAt: Date? = nil) throws -> UpsertResult? {
        // Distinguish text, images and files even if their bytes match (domain byte 0 = text,
        // 1 = image, 2 = file). At capacity with only pins, don't write a new entry that would
        // immediately be evicted.
        let persistedTimestamp = capturedAt.timeIntervalSince1970
        let storedCapturedAt = Date(timeIntervalSince1970: persistedTimestamp)
        let persistedExpiresAt = expiresAt?.timeIntervalSince1970
        let storedExpiresAt = persistedExpiresAt.map(Date.init(timeIntervalSince1970:))
        let digest = Self.contentDigest(domainByte: filePath != nil ? 2 : (image == nil ? 0 : 1), bytes: bytes)
        let digestHex = Self.hexString(digest)
        let committed: (id: Int64, pinned: Bool, alias: String?, expiresAt: Date?, ocrText: String?, evicted: Set<Int64>)? = try lock.withLock {
            guard let db = try databaseLocked(create: true) else { throw StoreError.unavailable }
            return try transaction(db) {
                let expiredEvicted = try purgeExpiredLocked(db, nowTimestamp: persistedTimestamp)
                let existing = try statement(db, """
                    SELECT id, pinned, alias, recency = (SELECT MAX(recency) FROM clips), expires_at, ocr_text
                    FROM clips WHERE digest = ? ORDER BY recency DESC LIMIT 1
                    """) { row -> (id: Int64, pinned: Bool, alias: String?, newest: Bool, expiresAt: Double?, ocrText: String?)? in
                    try bind(digest, to: row, at: 1)
                    guard try next(row) else { return nil }
                    let exp = sqlite3_column_type(row, 4) == SQLITE_NULL ? nil : sqlite3_column_double(row, 4)
                    return (sqlite3_column_int64(row, 0), sqlite3_column_int(row, 1) != 0,
                            self.text(row, 2), sqlite3_column_int(row, 3) != 0, exp, self.text(row, 5))
                }
                if let existing {
                    let effectiveExp = existing.pinned ? nil : persistedExpiresAt
                    if existing.newest && existing.expiresAt == effectiveExp && expiredEvicted.isEmpty {
                        return nil
                    }
                    try statement(db, """
                        UPDATE clips SET captured = ?1, bundle_id = ?2, app_name = ?3, expires_at = ?4,
                            recency = CASE WHEN ?5 THEN recency ELSE (SELECT MAX(recency) + 1 FROM clips) END
                        WHERE id = ?6
                        """) { row in
                        try requireOK(sqlite3_bind_double(row, 1, persistedTimestamp))
                        try bind(bundleID, to: row, at: 2)
                        try bind(appName, to: row, at: 3)
                        if let effectiveExp {
                            try requireOK(sqlite3_bind_double(row, 4, effectiveExp))
                        } else {
                            try requireOK(sqlite3_bind_null(row, 4))
                        }
                        try requireOK(sqlite3_bind_int(row, 5, existing.newest ? 1 : 0))
                        try requireOK(sqlite3_bind_int64(row, 6, existing.id))
                        _ = try next(row)
                    }
                    return (existing.id, existing.pinned, existing.alias,
                            existing.pinned ? nil : storedExpiresAt, existing.ocrText, expiredEvicted)
                }
                try statement(db, """
                    INSERT INTO clips (text, image, thumbnail, captured, bundle_id, app_name, digest, file_path, expires_at, recency)
                    SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?9, ?10, COALESCE(MAX(recency), 0) + 1 FROM clips
                    HAVING (SELECT COUNT(*) FROM clips WHERE pinned = 1) < ?8
                    """) { row in
                    try bind(text, to: row, at: 1)
                    try bind(image, to: row, at: 2)
                    try bind(thumbnail, to: row, at: 3)
                    try requireOK(sqlite3_bind_double(row, 4, persistedTimestamp))
                    try bind(bundleID, to: row, at: 5)
                    try bind(appName, to: row, at: 6)
                    try bind(digest, to: row, at: 7)
                    try requireOK(sqlite3_bind_int64(row, 8, Int64(limit)))
                    try bind(filePath, to: row, at: 9)
                    if let persistedExpiresAt {
                        try requireOK(sqlite3_bind_double(row, 10, persistedExpiresAt))
                    } else {
                        try requireOK(sqlite3_bind_null(row, 10))
                    }
                    _ = try next(row)
                }
                guard sqlite3_changes(db) != 0 else { return nil }
                let id = sqlite3_last_insert_rowid(db)
                var evicted = try pruneLocked(db, limit: limit)
                evicted.formUnion(expiredEvicted)
                return (id, false, nil, storedExpiresAt, nil, evicted)
            }
        }
        guard let committed else { return nil }
        let storedByteSize: UInt64? = filePath != nil
            ? nil
            : (image.map { UInt64($0.count) } ?? text.map { UInt64($0.utf8.count) })
        let item = ClipboardItem(id: committed.id, text: text, capturedAt: storedCapturedAt,
                                 sourceBundleID: bundleID, sourceAppName: appName, pinned: committed.pinned,
                                 filePath: filePath, alias: committed.alias, expiresAt: committed.expiresAt,
                                 ocrText: committed.ocrText, contentDigest: digestHex, byteSize: storedByteSize)
        return UpsertResult(item: item, evictedIDs: committed.evicted)
    }

    /// Purges unpinned expired sensitive items (`pinned == 0 && expires_at <= now`).
    /// Pinned items NEVER auto-expire.
    func purgeExpired(now: Date = .now) throws -> Set<Int64> {
        try lock.withLock {
            guard let db = try databaseLocked() else { return [] }
            return try purgeExpiredLocked(db, nowTimestamp: now.timeIntervalSince1970)
        }
    }

    private func purgeExpiredLocked(_ db: OpaquePointer, nowTimestamp: Double) throws -> Set<Int64> {
        try statement(db, """
            DELETE FROM clips
            WHERE pinned = 0 AND expires_at IS NOT NULL AND expires_at <= ?1
            RETURNING id
            """) { row in
            try requireOK(sqlite3_bind_double(row, 1, nowTimestamp))
            var removed = Set<Int64>()
            while try next(row) {
                removed.insert(sqlite3_column_int64(row, 0))
            }
            return removed
        }
    }

    func image(id: Int64) throws -> Data? { try validatedPNG("image", id: id) }
    func thumbnail(id: Int64) throws -> Data? { try validatedPNG("thumbnail", id: id) }

    private func validatedPNG(_ column: String, id: Int64) throws -> Data? {
        guard let bytes = try lock.withLock({ try imageBytesLocked(column, id: id) }),
              let source = Self.imageSource(bytes), Self.isDecodablePNG(source) else { return nil }
        return bytes
    }

    private func imageBytesLocked(_ column: String, id: Int64) throws -> Data? {
        guard let db = try databaseLocked() else { return nil }
        return try statement(db, "SELECT \(column) FROM clips WHERE id = ?1 AND typeof(\(column)) = 'blob' AND length(\(column)) BETWEEN 1 AND ?2") { row in
            try requireOK(sqlite3_bind_int64(row, 1, id))
            try requireOK(sqlite3_bind_int(row, 2, Int32(Self.maximumImageBytes)))
            guard try next(row) else { return nil }
            return data(row, 0)
        }
    }

    static func imageSource(_ bytes: Data) -> CGImageSource? {
        CGImageSourceCreateWithData(bytes as CFData, [kCGImageSourceShouldCache: false] as CFDictionary)
    }

    static func isDecodablePNG(_ source: CGImageSource) -> Bool {
        guard CGImageSourceGetType(source) == UTType.png.identifier as CFString,
              CGImageSourceGetCount(source) >= 1,
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = properties[kCGImagePropertyPixelWidth] as? Int,
              let height = properties[kCGImagePropertyPixelHeight] as? Int,
              width > 0, height > 0, width <= 32_000_000 / height,
              CGImageSourceGetStatus(source) == .statusComplete,
              CGImageSourceGetStatusAtIndex(source, 0) == .statusComplete else { return false }
        // Check decoding without asking ImageIO to cache a full-resolution raster.
        return CGImageSourceCreateThumbnailAtIndex(source, 0, [
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceThumbnailMaxPixelSize: 64
        ] as CFDictionary) != nil
    }

    enum Age: Sendable {
        case week, days15, month, all

        func cutoff(at now: Date, calendar: Calendar = .current) -> Date? {
            switch self {
            case .week: return calendar.date(byAdding: .day, value: -7, to: now)
            case .days15: return calendar.date(byAdding: .day, value: -15, to: now)
            case .month: return calendar.date(byAdding: .month, value: -1, to: now)
            case .all: return nil
            }
        }
    }

    enum Kind: Sendable { case image, text, file, all }

    func notePasted(ids: Set<Int64>, at date: Date) throws {
        guard !ids.isEmpty else { return }
        try lock.withLock {
            guard let db = try databaseLocked() else { return }
            try transaction(db) {
                try statement(db, "UPDATE clips SET last_pasted = ?1 WHERE id = ?2") { row in
                    try requireOK(sqlite3_bind_double(row, 1, date.timeIntervalSince1970))
                    for id in ids {
                        try requireOK(sqlite3_bind_int64(row, 2, id))
                        _ = try next(row)
                        try requireOK(sqlite3_reset(row))
                    }
                }
            }
        }
    }

    private func cleanupQuery<T>(age: Age, kind: Kind, now: Date, countOnly: Bool, empty: T,
                                 read: (OpaquePointer) throws -> T) throws -> T {
        try lock.withLock {
            guard let db = try databaseLocked() else { return empty }
            var sql = countOnly ? "SELECT COUNT(*) FROM clips" : "DELETE FROM clips"
            sql += " WHERE pinned = 0"
            switch kind {
            case .image: sql += " AND image IS NOT NULL"
            case .text: sql += " AND text IS NOT NULL"
            case .file: sql += " AND file_path IS NOT NULL"
            case .all: break
            }
            if age != .all { sql += " AND COALESCE(last_pasted, captured) < ?1" }
            if !countOnly { sql += " RETURNING id" }
            return try statement(db, sql) { row in
                if let cutoff = age.cutoff(at: now) {
                    try requireOK(sqlite3_bind_double(row, 1, cutoff.timeIntervalSince1970))
                }
                return try read(row)
            }
        }
    }

    func cleanupCount(age: Age, kind: Kind, now: Date = .now) throws -> Int {
        try cleanupQuery(age: age, kind: kind, now: now, countOnly: true, empty: 0) { row in
            try next(row) ? Int(sqlite3_column_int64(row, 0)) : 0
        }
    }

    func clean(age: Age, kind: Kind, now: Date = .now) throws -> Set<Int64> {
        try cleanupQuery(age: age, kind: kind, now: now, countOnly: false, empty: []) { row in
            var removed = Set<Int64>()
            while try next(row) { removed.insert(sqlite3_column_int64(row, 0)) }
            return removed
        }
    }

    func noteUsed(id: Int64) throws {
        try lock.withLock {
            try updateLocked(id, "UPDATE clips SET recency = (SELECT MAX(recency) + 1 FROM clips) WHERE id = ?")
        }
    }

    func togglePin(id: Int64) throws {
        _ = try togglePinReturningEvicted(id: id)
    }

    func togglePinReturningEvicted(id: Int64) throws -> (pinned: Bool, evictedIDs: Set<Int64>)? {
        try lock.withLock {
            guard let db = try databaseLocked() else { return nil }
            return try transaction(db) {
                let pinned = try statement(db, """
                    UPDATE clips
                    SET pinned = 1 - pinned,
                        expires_at = CASE WHEN pinned = 0 THEN NULL ELSE expires_at END
                    WHERE id = ? RETURNING pinned
                    """) { row -> Bool? in
                    try requireOK(sqlite3_bind_int64(row, 1, id))
                    var value: Bool?
                    while try next(row) { value = sqlite3_column_int(row, 0) != 0 }
                    return value
                }
                guard let pinned else { return nil }
                let evicted = try pruneLocked(db, limit: limit)
                return (pinned, evicted)
            }
        }
    }

    func setTemplateMetadata(id: Int64, alias: String?, pinned: Bool) throws -> (pinned: Bool, alias: String?, evictedIDs: Set<Int64>)? {
        let parsedAlias = Self.validatedOptionalAlias(alias)
        guard parsedAlias.valid else { return nil }
        let resolvedAlias = parsedAlias.value
        return try lock.withLock {
            guard let db = try databaseLocked() else { return nil }
            return try transaction(db) {
                let targetText = try statement(db, "SELECT text FROM clips WHERE id = ?1") { row -> (found: Bool, isText: Bool) in
                    try requireOK(sqlite3_bind_int64(row, 1, id))
                    guard try next(row) else { return (false, false) }
                    return (true, text(row, 0) != nil)
                }
                guard targetText.found, (resolvedAlias == nil || targetText.isText) else { return nil }
                if let resolvedAlias, try aliasExistsLocked(db, alias: resolvedAlias, excludingID: id) {
                    return nil
                }
                try statement(db, "UPDATE clips SET alias = ?1, pinned = ?2 WHERE id = ?3") { row in
                    try bind(resolvedAlias, to: row, at: 1)
                    try requireOK(sqlite3_bind_int(row, 2, pinned ? 1 : 0))
                    try requireOK(sqlite3_bind_int64(row, 3, id))
                    _ = try next(row)
                }
                guard sqlite3_changes(db) != 0 else { return nil }
                let evicted = try pruneLocked(db, limit: limit)
                return (pinned, resolvedAlias, evicted)
            }
        }
    }

    func createTemplate(text: String, alias: String?, pinned: Bool, capturedAt: Date) throws -> UpsertResult? {
        guard let bounded = Self.boundedText(text) else { return nil }
        let parsedAlias = Self.validatedOptionalAlias(alias)
        guard parsedAlias.valid else { return nil }
        let resolvedAlias = parsedAlias.value
        let persistedTimestamp = capturedAt.timeIntervalSince1970
        let storedCapturedAt = Date(timeIntervalSince1970: persistedTimestamp)
        let digest = Self.contentDigest(domainByte: 0, bytes: Data(bounded.utf8))
        return try lock.withLock {
            guard let db = try databaseLocked(create: true) else { throw StoreError.unavailable }
            return try transaction(db) {
                let existing = try statement(db, """
                    SELECT id, bundle_id, app_name FROM clips WHERE digest = ?1 ORDER BY recency DESC LIMIT 1
                    """) { row -> (id: Int64, bundleID: String?, appName: String?)? in
                    try bind(digest, to: row, at: 1)
                    guard try next(row) else { return nil }
                    return (sqlite3_column_int64(row, 0), self.text(row, 1), self.text(row, 2))
                }
                if let resolvedAlias, try aliasExistsLocked(db, alias: resolvedAlias, excludingID: existing?.id) {
                    return nil
                }
                if let existing {
                    try statement(db, """
                        UPDATE clips SET text = ?1, captured = ?2, pinned = ?3, alias = ?4,
                            recency = COALESCE((SELECT MAX(recency) FROM clips), 0) + 1 WHERE id = ?5
                        """) { row in
                        try bind(bounded, to: row, at: 1)
                        try requireOK(sqlite3_bind_double(row, 2, persistedTimestamp))
                        try requireOK(sqlite3_bind_int(row, 3, pinned ? 1 : 0))
                        try bind(resolvedAlias, to: row, at: 4)
                        try requireOK(sqlite3_bind_int64(row, 5, existing.id))
                        _ = try next(row)
                    }
                    let evicted = try pruneLocked(db, limit: limit)
                    let item = ClipboardItem(id: existing.id, text: bounded, capturedAt: storedCapturedAt,
                                             sourceBundleID: existing.bundleID, sourceAppName: existing.appName,
                                             pinned: pinned, filePath: nil, alias: resolvedAlias,
                                             contentDigest: Self.hexString(digest))
                    return UpsertResult(item: item, evictedIDs: evicted)
                }
                try statement(db, """
                    INSERT INTO clips (text, image, thumbnail, captured, bundle_id, app_name, digest, file_path, alias, pinned, recency)
                    SELECT ?1, NULL, NULL, ?2, NULL, NULL, ?3, NULL, ?4, ?5, COALESCE(MAX(recency), 0) + 1 FROM clips
                    HAVING (?5 = 1 OR (SELECT COUNT(*) FROM clips WHERE pinned = 1) < ?6)
                    """) { row in
                    try bind(bounded, to: row, at: 1)
                    try requireOK(sqlite3_bind_double(row, 2, persistedTimestamp))
                    try bind(digest, to: row, at: 3)
                    try bind(resolvedAlias, to: row, at: 4)
                    try requireOK(sqlite3_bind_int(row, 5, pinned ? 1 : 0))
                    try requireOK(sqlite3_bind_int64(row, 6, Int64(limit)))
                    _ = try next(row)
                }
                guard sqlite3_changes(db) != 0 else { return nil }
                let id = sqlite3_last_insert_rowid(db)
                let evicted = try pruneLocked(db, limit: limit)
                let item = ClipboardItem(id: id, text: bounded, capturedAt: storedCapturedAt,
                                         sourceBundleID: nil, sourceAppName: nil,
                                         pinned: pinned, filePath: nil, alias: resolvedAlias,
                                         contentDigest: Self.hexString(digest))
                return UpsertResult(item: item, evictedIDs: evicted)
            }
        }
    }

    func updateTemplate(id: Int64, text: String, alias: String?, pinned: Bool) throws -> UpsertResult? {
        guard let bounded = Self.boundedText(text) else { return nil }
        let parsedAlias = Self.validatedOptionalAlias(alias)
        guard parsedAlias.valid else { return nil }
        let resolvedAlias = parsedAlias.value
        let digest = Self.contentDigest(domainByte: 0, bytes: Data(bounded.utf8))
        return try lock.withLock {
            guard let db = try databaseLocked() else { return nil }
            return try transaction(db) {
                let existing = try statement(db, """
                    SELECT text, captured, bundle_id, app_name, digest FROM clips WHERE id = ?1
                    """) { row -> (capturedAt: Date, bundleID: String?, appName: String?, digest: Data?)? in
                    try requireOK(sqlite3_bind_int64(row, 1, id))
                    guard try next(row), self.text(row, 0) != nil else { return nil }
                    return (Date(timeIntervalSince1970: sqlite3_column_double(row, 1)),
                            self.text(row, 2), self.text(row, 3), self.data(row, 4))
                }
                guard let existing else { return nil }
                if let resolvedAlias, try aliasExistsLocked(db, alias: resolvedAlias, excludingID: id) {
                    return nil
                }
                var duplicateID: Int64?
                if existing.digest != digest {
                    let collision = try statement(db, """
                        SELECT id, alias FROM clips WHERE digest = ?1 AND id != ?2 LIMIT 1
                        """) { row -> (id: Int64, hasAlias: Bool)? in
                        try bind(digest, to: row, at: 1)
                        try requireOK(sqlite3_bind_int64(row, 2, id))
                        guard try next(row) else { return nil }
                        let existingAlias = self.text(row, 1)
                        return (sqlite3_column_int64(row, 0), existingAlias?.isEmpty == false)
                    }
                    if let collision {
                        guard !collision.hasAlias else { return nil }
                        duplicateID = collision.id
                    }
                }
                if let duplicateID {
                    try updateLocked(duplicateID, "DELETE FROM clips WHERE id = ?")
                }
                try statement(db, """
                    UPDATE clips SET text = ?1, digest = ?2, alias = ?3, pinned = ?4 WHERE id = ?5
                    """) { row in
                    try bind(bounded, to: row, at: 1)
                    try bind(digest, to: row, at: 2)
                    try bind(resolvedAlias, to: row, at: 3)
                    try requireOK(sqlite3_bind_int(row, 4, pinned ? 1 : 0))
                    try requireOK(sqlite3_bind_int64(row, 5, id))
                    _ = try next(row)
                }
                guard sqlite3_changes(db) != 0 else { return nil }
                var evicted = try pruneLocked(db, limit: limit)
                if let duplicateID { evicted.insert(duplicateID) }
                let item = ClipboardItem(id: id, text: bounded, capturedAt: existing.capturedAt,
                                         sourceBundleID: existing.bundleID, sourceAppName: existing.appName,
                                         pinned: pinned, filePath: nil, alias: resolvedAlias,
                                         contentDigest: Self.hexString(digest))
                return UpsertResult(item: item, evictedIDs: evicted)
            }
        }
    }

    private func aliasExistsLocked(_ db: OpaquePointer, alias: String, excludingID: Int64?) throws -> Bool {
        if let excludingID {
            return try statement(db, "SELECT 1 FROM clips WHERE alias = ?1 AND id != ?2 LIMIT 1") { row in
                try bind(alias, to: row, at: 1)
                try requireOK(sqlite3_bind_int64(row, 2, excludingID))
                return try next(row)
            }
        }
        return try statement(db, "SELECT 1 FROM clips WHERE alias = ?1 LIMIT 1") { row in
            try bind(alias, to: row, at: 1)
            return try next(row)
        }
    }

    func updateText(id: Int64, text: String) throws -> ClipboardItem? {
        try updateTextReturningEvicted(id: id, text: text)?.item
    }

    func updateTextReturningEvicted(id: Int64, text: String) throws -> UpsertResult? {
        guard let bounded = Self.boundedText(text) else { return nil }
        let digest = Self.contentDigest(domainByte: 0, bytes: Data(bounded.utf8))
        return try lock.withLock {
            guard let db = try databaseLocked() else { return nil }
            return try transaction(db) {
                let existing = try statement(db, """
                    SELECT text, captured, bundle_id, app_name, pinned, alias
                    FROM clips
                    WHERE id = ?1 AND file_path IS NULL AND text IS NOT NULL
                    """) { row -> (capturedAt: Date, bundleID: String?, appName: String?, pinned: Bool, alias: String?)? in
                    try requireOK(sqlite3_bind_int64(row, 1, id))
                    guard try next(row), self.text(row, 0) != nil else { return nil }
                    return (Date(timeIntervalSince1970: sqlite3_column_double(row, 1)),
                            self.text(row, 2), self.text(row, 3),
                            sqlite3_column_int(row, 4) != 0,
                            self.text(row, 5))
                }
                guard let existing else { return nil }

                var mergedPinned = existing.pinned
                var mergedAlias = existing.alias.flatMap { $0.isEmpty ? nil : $0 }
                var removedIDs = Set<Int64>()

                let collisions = try statement(db, """
                    SELECT id, pinned, alias FROM clips WHERE digest = ?1 AND id != ?2
                    """) { row -> [(id: Int64, pinned: Bool, alias: String?)] in
                    try bind(digest, to: row, at: 1)
                    try requireOK(sqlite3_bind_int64(row, 2, id))
                    var found: [(id: Int64, pinned: Bool, alias: String?)] = []
                    while try next(row) {
                        found.append((sqlite3_column_int64(row, 0),
                                      sqlite3_column_int(row, 1) != 0,
                                      self.text(row, 2)))
                    }
                    return found
                }
                for dup in collisions {
                    if dup.pinned { mergedPinned = true }
                    if mergedAlias == nil, let dupAlias = dup.alias, !dupAlias.isEmpty {
                        mergedAlias = dupAlias
                    }
                    try statement(db, "DELETE FROM clips WHERE id = ?1") { row in
                        try requireOK(sqlite3_bind_int64(row, 1, dup.id))
                        _ = try next(row)
                    }
                    removedIDs.insert(dup.id)
                }

                try statement(db, """
                    UPDATE clips SET text = ?1, digest = ?2, pinned = ?3, alias = ?4
                    WHERE id = ?5 AND file_path IS NULL AND text IS NOT NULL
                    """) { row in
                    try bind(bounded, to: row, at: 1)
                    try bind(digest, to: row, at: 2)
                    try requireOK(sqlite3_bind_int(row, 3, mergedPinned ? 1 : 0))
                    try bind(mergedAlias, to: row, at: 4)
                    try requireOK(sqlite3_bind_int64(row, 5, id))
                    _ = try next(row)
                }
                guard sqlite3_changes(db) != 0 else { return nil }
                var evicted = try pruneLocked(db, limit: limit)
                evicted.formUnion(removedIDs)
                let item = ClipboardItem(id: id, text: bounded, capturedAt: existing.capturedAt,
                                         sourceBundleID: existing.bundleID, sourceAppName: existing.appName,
                                         pinned: mergedPinned, filePath: nil, alias: mergedAlias,
                                         contentDigest: Self.hexString(digest))
                return UpsertResult(item: item, evictedIDs: evicted)
            }
        }
    }

    /// Atomically persists or clears normalized bounded OCR text for an image clip (`v0.17.0`).
    func updateOCRText(id: Int64, text: String?) throws -> Bool {
        let normalized = text.flatMap { Self.boundedText($0) }
        return try lock.withLock {
            guard let db = try databaseLocked() else { return false }
            return try transaction(db) {
                try statement(db, """
                    UPDATE clips SET ocr_text = ?1
                    WHERE id = ?2 AND text IS NULL AND file_path IS NULL
                    """) { row in
                    try bind(normalized, to: row, at: 1)
                    try requireOK(sqlite3_bind_int64(row, 2, id))
                    _ = try next(row)
                }
                return sqlite3_changes(db) != 0
            }
        }
    }

    func mergeTexts(ids: [Int64], separator: String, capturedAt: Date = .now) throws -> ClipboardItem? {
        try mergeTextsReturningEvicted(ids: ids, separator: separator, capturedAt: capturedAt)?.item
    }

    func mergeTextsReturningEvicted(ids: [Int64], separator: String, capturedAt: Date = .now) throws -> UpsertResult? {
        var seen = Set<Int64>()
        let orderedIDs = ids.filter { seen.insert($0).inserted }
        guard orderedIDs.count >= 2 else { return nil }

        let texts: [String] = try lock.withLock {
            guard let db = try databaseLocked() else { return [] }
            let placeholders = orderedIDs.indices.map { "?\($0 + 1)" }.joined(separator: ", ")
            let sql = "SELECT id, text FROM clips WHERE id IN (\(placeholders)) AND file_path IS NULL AND text IS NOT NULL"
            let byID: [Int64: String] = try statement(db, sql) { row in
                for (offset, id) in orderedIDs.enumerated() {
                    try requireOK(sqlite3_bind_int64(row, Int32(offset + 1), id))
                }
                var map: [Int64: String] = [:]
                while try next(row) {
                    if let value = self.text(row, 1) {
                        map[sqlite3_column_int64(row, 0)] = value
                    }
                }
                return map
            }
            return orderedIDs.compactMap { byID[$0] }
        }
        guard texts.count >= 2 else { return nil }
        let joined = texts.joined(separator: separator)
        guard let bounded = Self.boundedText(joined) else { return nil }
        if let upserted = try upsertText(bounded, capturedAt: capturedAt, bundleID: nil, appName: nil) {
            return upserted
        }
        let digest = Self.contentDigest(domainByte: 0, bytes: Data(bounded.utf8))
        return try lock.withLock {
            guard let db = try databaseLocked() else { return nil }
            let existing: ClipboardItem? = try statement(db, """
                SELECT id, text, captured, bundle_id, app_name, pinned, file_path, alias, expires_at, ocr_text, digest,
                       COALESCE(LENGTH(image), LENGTH(CAST(text AS BLOB)))
                FROM clips WHERE digest = ?1 ORDER BY recency DESC LIMIT 1
                """) { row in
                try bind(digest, to: row, at: 1)
                guard try next(row) else { return nil }
                let isPinned = sqlite3_column_int(row, 5) != 0
                let rawExpires: Date? = sqlite3_column_type(row, 8) == SQLITE_NULL
                    ? nil
                    : Date(timeIntervalSince1970: sqlite3_column_double(row, 8))
                let rawByteSize: UInt64? = sqlite3_column_type(row, 11) == SQLITE_NULL
                    ? nil
                    : UInt64(max(0, sqlite3_column_int64(row, 11)))
                return ClipboardItem(id: sqlite3_column_int64(row, 0), text: self.text(row, 1),
                                     capturedAt: Date(timeIntervalSince1970: sqlite3_column_double(row, 2)),
                                     sourceBundleID: self.text(row, 3), sourceAppName: self.text(row, 4),
                                     pinned: isPinned,
                                     filePath: self.text(row, 6), alias: self.text(row, 7),
                                     expiresAt: isPinned ? nil : rawExpires,
                                     ocrText: self.text(row, 9),
                                     contentDigest: Self.hexString(self.data(row, 10)),
                                     byteSize: rawByteSize)
            }
            return existing.map { UpsertResult(item: $0, evictedIDs: []) }
        }
    }

    func removeMany(ids: [Int64]) throws -> [Int64] {
        var seen = Set<Int64>()
        let uniqueIDs = ids.filter { seen.insert($0).inserted }
        guard !uniqueIDs.isEmpty else { return [] }
        return try lock.withLock {
            guard let db = try databaseLocked() else { return [] }
            return try transaction(db) {
                let placeholders = uniqueIDs.indices.map { "?\($0 + 1)" }.joined(separator: ", ")
                let sql = "DELETE FROM clips WHERE id IN (\(placeholders)) RETURNING id"
                let deleted: Set<Int64> = try statement(db, sql) { row in
                    for (offset, id) in uniqueIDs.enumerated() {
                        try requireOK(sqlite3_bind_int64(row, Int32(offset + 1), id))
                    }
                    var ids = Set<Int64>()
                    while try next(row) {
                        ids.insert(sqlite3_column_int64(row, 0))
                    }
                    return ids
                }
                return uniqueIDs.filter { deleted.contains($0) }
            }
        }
    }

    func remove(ids: Set<Int64>) throws {
        guard !ids.isEmpty else { return }
        _ = try removeMany(ids: Array(ids))
    }

    func remove(id: Int64) throws {
        try lock.withLock { try updateLocked(id, "DELETE FROM clips WHERE id = ?") }
    }

    func clearUnpinned() throws {
        try lock.withLock { if let db = try databaseLocked() { try execute(db, "DELETE FROM clips WHERE pinned = 0") } }
    }

    func clearAll() throws {
        try lock.withLock { if let db = try databaseLocked() { try execute(db, "DELETE FROM clips") } }
    }

    func setLimit(_ value: Int) throws {
        _ = try setLimitReturningEvicted(value)
    }

    func setLimitReturningEvicted(_ value: Int) throws -> Set<Int64> {
        try lock.withLock {
            let value = Self.boundedLimit(value)
            let evicted = if let db = try databaseLocked() { try pruneLocked(db, limit: value) } else { Set<Int64>() }
            limit = value
            return evicted
        }
    }

    private func pruneLocked(_ db: OpaquePointer, limit: Int) throws -> Set<Int64> {
        try statement(db, """
            DELETE FROM clips WHERE id IN (
                SELECT id FROM clips WHERE pinned = 0 ORDER BY recency DESC LIMIT -1
                OFFSET MAX(0, ? - (SELECT COUNT(*) FROM clips WHERE pinned = 1))
            ) RETURNING id
            """) { row in
            try requireOK(sqlite3_bind_int64(row, 1, Int64(limit)))
            var evicted: Set<Int64> = []
            while try next(row) { evicted.insert(sqlite3_column_int64(row, 0)) }
            return evicted
        }
    }

    private func updateLocked(_ id: Int64, _ sql: String) throws {
        guard let db = try databaseLocked() else { return }
        try statement(db, sql) { row in
            try requireOK(sqlite3_bind_int64(row, 1, id))
            _ = try next(row)
        }
    }

    private enum StoreError: Error { case unavailable }

    private func openDirectory(_ url: URL, create: Bool) throws -> Int32? {
        let flags = O_RDONLY | O_DIRECTORY | O_NOFOLLOW_ANY | O_CLOEXEC
        let fd = open(url.path, flags)
        if fd >= 0 { return fd }
        guard errno == ENOENT else { throw StoreError.unavailable }
        guard create else { return nil }
        let parent = url.deletingLastPathComponent()
        guard parent.path != url.path, let parentFD = try openDirectory(parent, create: true) else { throw StoreError.unavailable }
        defer { close(parentFD) }
        let name = url.lastPathComponent
        guard mkdirat(parentFD, name, 0o700) == 0 || errno == EEXIST else { throw StoreError.unavailable }
        let child = openat(parentFD, name, flags)
        guard child >= 0 else { throw StoreError.unavailable }
        return child
    }

    private func isPrivateStorageFile(_ info: stat) -> Bool {
        info.st_mode & S_IFMT == S_IFREG && info.st_nlink == 1
    }

    private func storageFileExists(_ name: String, in directoryFD: Int32) throws -> Bool {
        var info = stat()
        if fstatat(directoryFD, name, &info, AT_SYMLINK_NOFOLLOW) == 0 {
            guard isPrivateStorageFile(info) else { throw StoreError.unavailable }
            return true
        }
        guard errno == ENOENT else { throw StoreError.unavailable }
        return false
    }

    private func databaseLocked(create: Bool = false) throws -> OpaquePointer? {
        guard let directoryFD = try openDirectory(directory, create: create) else { return nil }
        defer { close(directoryFD) }
        // All payloads are SQLite BLOBs, not separate files. Reject links on the
        // database and sidecars before chmod or any SQLite recovery or cleanup.
        let name = Self.databaseName
        let exists = try storageFileExists(name, in: directoryFD)
        for suffix in ["-wal", "-shm", "-journal"] { _ = try storageFileExists(name + suffix, in: directoryFD) }
        if let connection {
            guard exists else { throw StoreError.unavailable }
            return connection
        }
        guard exists || create else { return nil }
        guard fchmod(directoryFD, 0o700) == 0 else { throw StoreError.unavailable }
        var localDirectory = directory
        var resources = URLResourceValues()
        resources.isExcludedFromBackup = true
        try localDirectory.setResourceValues(resources)
        try prepareFile(name, in: directoryFD, create: !exists)
        var handle: OpaquePointer?
        do {
            let path = directory.appendingPathComponent(name).path
            try requireOK(sqlite3_open_v2(path, &handle, SQLITE_OPEN_READWRITE | SQLITE_OPEN_NOFOLLOW, nil))
            guard let db = handle else { throw StoreError.unavailable }
            sqlite3_busy_timeout(db, 1000)
            // DELETE journals inherit the database mode. Don't leave freed payloads in
            // SQLite pages or send any part of this store to the index engine or diagnostics.
            try execute(db, """
                PRAGMA journal_mode = DELETE;
                PRAGMA temp_store = MEMORY;
                PRAGMA auto_vacuum = FULL;
                PRAGMA secure_delete = ON;
                CREATE TABLE IF NOT EXISTS clips (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    text TEXT, image BLOB, thumbnail BLOB,
                    captured REAL NOT NULL, bundle_id TEXT, app_name TEXT,
                    pinned INTEGER NOT NULL DEFAULT 0,
                    digest BLOB NOT NULL, recency INTEGER NOT NULL UNIQUE
                );
                """)
            try addFilePathColumnIfNeeded(db)
            try addAliasColumnIfNeeded(db)
            try addColumnIfNeeded(db, named: "last_pasted", definition: "REAL")
            try addColumnIfNeeded(db, named: "expires_at", definition: "REAL")
            try addColumnIfNeeded(db, named: "ocr_text", definition: "TEXT")
            connection = db
            return db
        } catch {
            sqlite3_close(handle)
            throw error
        }
    }

    // Idempotent: databases created before file clips lack the column.
    private func addFilePathColumnIfNeeded(_ db: OpaquePointer) throws {
        try addColumnIfNeeded(db, named: "file_path", definition: "TEXT")
    }

    // Idempotent: databases created before templates lack the alias column.
    private func addAliasColumnIfNeeded(_ db: OpaquePointer) throws {
        try addColumnIfNeeded(db, named: "alias", definition: "TEXT")
    }

    private func addColumnIfNeeded(_ db: OpaquePointer, named column: String, definition: String) throws {
        let hasColumn = try statement(db, "PRAGMA table_info(clips)") { row in
            while try next(row) {
                if text(row, 1) == column { return true }
            }
            return false
        }
        if !hasColumn { try execute(db, "ALTER TABLE clips ADD COLUMN \(column) \(definition)") }
    }

    // Close the permission-setting descriptor before SQLite takes POSIX locks.
    private func prepareFile(_ name: String, in directoryFD: Int32, create: Bool) throws {
        let createFlags = create ? O_CREAT | O_EXCL : 0
        let fd = openat(directoryFD, name, O_RDWR | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC | createFlags, 0o600)
        guard fd >= 0 else { throw StoreError.unavailable }
        defer { close(fd) }
        var info = stat()
        guard fstat(fd, &info) == 0, isPrivateStorageFile(info), fchmod(fd, 0o600) == 0 else {
            throw StoreError.unavailable
        }
    }

    private func transaction<T>(_ db: OpaquePointer, _ body: () throws -> T) throws -> T {
        try execute(db, "BEGIN IMMEDIATE")
        do {
            let result = try body()
            try execute(db, "COMMIT")
            return result
        } catch {
            try? execute(db, "ROLLBACK")
            throw error
        }
    }

    private func execute(_ db: OpaquePointer, _ sql: String) throws {
        try requireOK(sqlite3_exec(db, sql, nil, nil, nil))
    }

    private func statement<T>(_ db: OpaquePointer, _ sql: String, _ body: (OpaquePointer) throws -> T) throws -> T {
        var handle: OpaquePointer?
        defer { sqlite3_finalize(handle) }
        try requireOK(sqlite3_prepare_v2(db, sql, -1, &handle, nil))
        guard let handle else { throw StoreError.unavailable }
        return try body(handle)
    }

    private func next(_ row: OpaquePointer) throws -> Bool {
        switch sqlite3_step(row) {
        case SQLITE_ROW: return true
        case SQLITE_DONE: return false
        default: throw StoreError.unavailable
        }
    }

    private func requireOK(_ status: Int32) throws {
        guard status == SQLITE_OK else { throw StoreError.unavailable }
    }

    private let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)

    private func bind(_ value: Data?, to row: OpaquePointer, at index: Int32) throws {
        try requireOK(value?.withUnsafeBytes {
            sqlite3_bind_blob(row, index, $0.baseAddress, Int32($0.count), transient)
        } ?? sqlite3_bind_null(row, index))
    }

    private func bind(_ value: String?, to row: OpaquePointer, at index: Int32) throws {
        guard let value else { try requireOK(sqlite3_bind_null(row, index)); return }
        let size = Int32(value.utf8.count)
        try requireOK(value.withCString { sqlite3_bind_text(row, index, $0, size, transient) })
    }

    private func data(_ row: OpaquePointer, _ index: Int32) -> Data? {
        guard let pointer = sqlite3_column_blob(row, index) else { return nil }
        return Data(bytes: pointer, count: Int(sqlite3_column_bytes(row, index)))
    }

    private func text(_ row: OpaquePointer, _ index: Int32) -> String? {
        guard let pointer = sqlite3_column_text(row, index) else { return nil }
        return String(decoding: UnsafeBufferPointer(start: pointer, count: Int(sqlite3_column_bytes(row, index))), as: UTF8.self)
    }
}
