import Foundation

/// User-selectable search result sort order shared across file search, clipboard search,
/// and cross-platform Rust FFI boundaries (`lumen_domain::SearchSort`).
enum SearchSortOrder: String, Equatable, Hashable, CaseIterable, Codable, Sendable {
    case relevance = "relevance"
    case timeDesc = "time_desc"
    case timeAsc = "time_asc"
    case sizeDesc = "size_desc"
    case sizeAsc = "size_asc"

    var isExplicit: Bool { self != .relevance }

    var canonicalToken: String? {
        switch self {
        case .relevance: return nil
        case .timeDesc: return "time:desc"
        case .timeAsc: return "time:asc"
        case .sizeDesc: return "size:desc"
        case .sizeAsc: return "size:asc"
        }
    }

    /// Parse a single whitespace-delimited sort token matching Rust `SearchSort::parse_token` 1:1.
    ///
    /// Reuses existing `size:` (`s:`/`sz:`) and `time:`/`modified:` (`m:`/`mtime:`/`date:`/`mod:`)
    /// prefixes with disjoint sort values (`desc`/`asc`/`big`/`small`/`new`/`old`), and keeps
    /// `sort:...` as a silent backwards-compatible alias.
    static func parseToken(_ word: String) -> SearchSortOrder? {
        let normalized = word.lowercased().replacingOccurrences(of: "：", with: ":")
        guard let colon = normalized.firstIndex(of: ":"), colon > normalized.startIndex else {
            return nil
        }
        let key = normalized[..<colon]
        let rest = normalized[normalized.index(after: colon)...]
        guard !rest.isEmpty else { return nil }
        switch key {
        case "size", "sz", "s":
            switch rest {
            case "desc", "big", "large", "largest", "max", "down":
                return .sizeDesc
            case "asc", "small", "smallest", "min", "up":
                return .sizeAsc
            default:
                return nil
            }
        case "time", "modified", "mtime", "date", "mod", "m":
            switch rest {
            case "desc", "new", "newest", "latest", "recent", "down":
                return .timeDesc
            case "asc", "old", "oldest", "earliest", "up":
                return .timeAsc
            default:
                return nil
            }
        case "sort":
            switch rest {
            case "relevance", "default", "rel":
                return .relevance
            case "time", "mtime", "date", "new", "newest", "recent", "time-desc", "mtime-desc", "date-desc":
                return .timeDesc
            case "time-asc", "mtime-asc", "date-asc", "old", "oldest":
                return .timeAsc
            case "size", "big", "large", "largest", "size-desc":
                return .sizeDesc
            case "size-asc", "small", "smallest":
                return .sizeAsc
            default:
                return nil
            }
        default:
            return nil
        }
    }
}

/// Normalize Spotlight-style qualifiers before sending them to the lexical engine.
struct LauncherFileQuery {
    private static let tokenRegex = try! NSRegularExpression(pattern: #"(?:[^\s"“”]+|["“][^"”]*(?:["”]|$))+"#)

    let words: String
    let sort: SearchSortOrder?
    private let kinds: [String]
    private let paths: [String]
    private let extensions: [String]
    private let sizeFilters: [String]
    private let modifiedFilters: [String]

    // A single effective kind lets the launcher skip a redundant folder text lookup.
    var kind: String? {
        guard let first = kinds.first, kinds.allSatisfy({ $0 == first }) else { return nil }
        return first
    }

    var isFiltered: Bool {
        !kinds.isEmpty || !paths.isEmpty || !extensions.isEmpty || !sizeFilters.isEmpty
            || !modifiedFilters.isEmpty || (sort?.isExplicit == true)
    }

    static func normalizedDirectoryScope(_ path: String) -> String {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        var normalized = trimmed.precomposedStringWithCanonicalMapping
        while normalized.count > 1, normalized.hasSuffix("/") {
            normalized.removeLast()
        }
        return normalized == "/" ? "/" : normalized + "/"
    }

    init(_ raw: String, scopedDirectory: String? = nil) {
        let fullRange = NSRange(raw.startIndex..<raw.endIndex, in: raw)
        let tokens = Self.tokenRegex.matches(in: raw, range: fullRange).compactMap { match in
            Range(match.range, in: raw).map { String(raw[$0]) }
        }
        var words: [String] = []
        var extensions: [String] = []
        var kinds: [String] = []
        var paths: [String] = []
        var sizeFilters: [String] = []
        var modifiedFilters: [String] = []
        var sort: SearchSortOrder?
        if let scopedDirectory {
            let normalizedScope = Self.normalizedDirectoryScope(scopedDirectory)
            if !normalizedScope.isEmpty {
                paths.append(normalizedScope)
            }
        }
        for token in tokens {
            let lower = token.lowercased()
            if lower.hasPrefix("kind:") {
                let value = lower.dropFirst(5)
                switch value {
                case "folder", "directory": kinds.append("folder")
                case "doc", "image", "video", "audio", "code", "archive", "app": kinds.append(String(value))
                default: words.append(token)
                }
            } else if lower.hasPrefix("path:"), let prefix = Self.prefix(String(token.dropFirst(5))) {
                paths.append(prefix)
            } else if let prefix = Self.prefix(token) {
                paths.append(prefix)
            } else if lower.hasPrefix("ext:") {
                let value = lower.dropFirst(4)
                let ext = value.hasPrefix(".") ? value.dropFirst() : value
                if !ext.isEmpty && ext.utf8.allSatisfy({ (97...122).contains($0) || (48...57).contains($0) }) {
                    extensions.append("ext:\(ext)")
                } else {
                    words.append(token)
                }
            } else if Self.isValidSizeFilter(lower) {
                sizeFilters.append(lower)
            } else if Self.isValidModifiedFilter(lower) {
                modifiedFilters.append(lower)
            } else if let parsedSort = SearchSortOrder.parseToken(token) {
                sort = parsedSort
            } else {
                words.append(token)
            }
        }
        self.words = words.joined(separator: " ")
        self.sort = sort
        self.kinds = kinds
        self.paths = paths
        self.extensions = extensions
        self.sizeFilters = sizeFilters
        self.modifiedFilters = modifiedFilters
    }

    var engineQuery: String {
        engineQuery(withFallbackSort: .relevance)
    }

    func engineQuery(withFallbackSort fallbackSort: SearchSortOrder) -> String {
        // The engine intersects paths and rejects conflicts; don't deduplicate or collapse qualifiers here.
        var tokens = paths.map { path in
            let quoteCharacters = "\"“”"
            let escaped = path.map { quoteCharacters.contains($0) || $0 == "\\" ? "\\\($0)" : String($0) }.joined()
            return path.contains(where: \.isWhitespace) ? "\"\(escaped)\"" : escaped
        }
        tokens += kinds.map { "kind:\($0)" }
        tokens += extensions
        tokens += sizeFilters
        tokens += modifiedFilters
        let effectiveSort = sort ?? fallbackSort
        if let sortToken = effectiveSort.canonicalToken {
            tokens.append(sortToken)
        }
        if !words.isEmpty { tokens.append(words) }
        return tokens.joined(separator: " ")
    }

    /// Strips any existing inline sort tokens (`size:desc`, `s:asc`, `time:desc`, `m:old`, `sort:...`)
    /// from `raw` while preserving filter ranges (`s:>10mb`, `m:7d`, `time:today`) and quoted spans,
    /// and optionally appends the canonical token for `sort` (when non-nil and explicit).
    static func replacingSortToken(in raw: String, with sort: SearchSortOrder?) -> String {
        let fullRange = NSRange(raw.startIndex..<raw.endIndex, in: raw)
        let matches = tokenRegex.matches(in: raw, range: fullRange)
        var kept: [String] = []
        kept.reserveCapacity(matches.count + 1)
        for match in matches {
            guard let range = Range(match.range, in: raw) else { continue }
            let token = String(raw[range])
            if SearchSortOrder.parseToken(token) != nil {
                continue
            }
            kept.append(token)
        }
        if let token = sort?.canonicalToken {
            kept.append(token)
        }
        return kept.joined(separator: " ")
    }

    private static func isValidSizeFilter(_ lower: String) -> Bool {
        let raw: Substring
        if lower.hasPrefix("size:") { raw = lower.dropFirst(5) }
        else if lower.hasPrefix("sz:") { raw = lower.dropFirst(3) }
        else if lower.hasPrefix("s:") { raw = lower.dropFirst(2) }
        else { return false }
        guard !raw.isEmpty else { return false }
        if let rangeIdx = raw.range(of: "..") {
            let left = raw[..<rangeIdx.lowerBound]
            let right = raw[rangeIdx.upperBound...]
            guard !left.isEmpty || !right.isEmpty else { return false }
            if !left.isEmpty, !isValidByteSize(left) { return false }
            if !right.isEmpty, !isValidByteSize(right) { return false }
            return true
        }
        let body: Substring
        if raw.hasPrefix(">=") || raw.hasPrefix("<=") {
            body = raw.dropFirst(2)
        } else if raw.hasPrefix(">") || raw.hasPrefix("<") {
            body = raw.dropFirst(1)
        } else {
            body = raw
        }
        return isValidByteSize(body)
    }

    private static func isValidByteSize(_ raw: Substring) -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty else { return false }
        let splitIdx = trimmed.firstIndex(where: { !$0.isASCII || (!$0.isNumber && $0 != ".") }) ?? trimmed.endIndex
        let numStr = trimmed[..<splitIdx]
        let unitStr = trimmed[splitIdx...].trimmingCharacters(in: .whitespaces)
        guard !numStr.isEmpty, numStr != ".", let val = Double(numStr), val.isFinite, val >= 0 else {
            return false
        }
        switch unitStr {
        case "", "b", "k", "kb", "kib", "m", "mb", "mib", "g", "gb", "gib", "t", "tb", "tib":
            return true
        default:
            return false
        }
    }

    private static func isValidModifiedFilter(_ lower: String) -> Bool {
        let raw: Substring
        if lower.hasPrefix("modified:") { raw = lower.dropFirst(9) }
        else if lower.hasPrefix("mtime:") { raw = lower.dropFirst(6) }
        else if lower.hasPrefix("time:") { raw = lower.dropFirst(5) }
        else if lower.hasPrefix("date:") { raw = lower.dropFirst(5) }
        else if lower.hasPrefix("mod:") { raw = lower.dropFirst(4) }
        else if lower.hasPrefix("m:") { raw = lower.dropFirst(2) }
        else { return false }
        guard !raw.isEmpty else { return false }
        switch raw {
        case "today", "yesterday", "week", "month":
            return true
        default:
            break
        }
        if let rangeIdx = raw.range(of: "..") {
            let left = raw[..<rangeIdx.lowerBound]
            let right = raw[rangeIdx.upperBound...]
            guard !left.isEmpty || !right.isEmpty else { return false }
            if !left.isEmpty, !isValidISODate(left) { return false }
            if !right.isEmpty, !isValidISODate(right) { return false }
            return true
        }
        if raw.hasPrefix(">=") || raw.hasPrefix("<=") {
            return isValidISODate(raw.dropFirst(2))
        }
        if raw.hasPrefix(">") || raw.hasPrefix("<") {
            return isValidISODate(raw.dropFirst(1))
        }
        if isValidISODate(raw) {
            return true
        }
        // Relative window: e.g. 24h, 7d, 2w, 3m, 1y
        guard raw.count >= 2, let unit = raw.last, ["h", "d", "w", "m", "y"].contains(unit),
              let count = Int(raw.dropLast()), (1...10_000).contains(count) else {
            return false
        }
        return true
    }

    private static func isValidISODate(_ raw: Substring) -> Bool {
        let parts = raw.split(separator: "-", omittingEmptySubsequences: false)
        guard parts.count == 3,
              let year = Int(parts[0]), (1970...2100).contains(year),
              let month = Int(parts[1]), (1...12).contains(month),
              let day = Int(parts[2]), (1...31).contains(day) else {
            return false
        }
        return true
    }

    private static func prefix(_ value: String) -> String? {
        let unquoted = value.trimmingCharacters(in: CharacterSet(charactersIn: "\"“”"))
        guard unquoted.hasPrefix("/") || unquoted.hasPrefix("~/") else { return nil }
        // Preserve the trailing slash, which distinguishes a subtree from its root row.
        return unquoted.precomposedStringWithCanonicalMapping
    }
}
