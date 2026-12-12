import AppKit
import SwiftUI

// MARK: - Block-Incremental Native SwiftUI Markdown Renderer for Lumen AI & Launcher QA

enum AgentMarkdownBlock: Identifiable, Equatable {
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

struct AgentMarkdownListItem: Identifiable, Equatable {
    let id: Int
    let marker: String
    let indent: Int
    let text: String
}

/// Immutable split of a parsed Markdown message into frozen closed blocks and the trailing
/// active block(s) still receiving tokens during streaming.
struct AgentMarkdownSnapshot: Equatable {
    let frozenBlocks: [AgentMarkdownBlock]
    let activeBlocks: [AgentMarkdownBlock]
    let frozenVersion: UInt64

    var activeBlock: AgentMarkdownBlock? { activeBlocks.last }

    var allBlocks: [AgentMarkdownBlock] {
        frozenBlocks + activeBlocks
    }
}

/// Bounded `@MainActor` block-incremental parser cache:
/// - O(1) cache hits for historical conversation messages in `LazyVStack`
/// - O(1) UTF-8 byte-offset prefix freeze + O(trailing active block) incremental re-parsing while streaming
@MainActor
final class AgentMarkdownBlockCache {
    static let shared = AgentMarkdownBlockCache()

    struct Entry {
        let normalized: String
        let frozenBlocks: [AgentMarkdownBlock]
        let activeBlocks: [AgentMarkdownBlock]
        let frozenVersion: UInt64
        /// UTF-8 byte count of the frozen prefix (O(1) index into native Swift UTF-8 String).
        let frozenUTF8Count: Int
        let nextStableID: Int

        var snapshot: AgentMarkdownSnapshot {
            AgentMarkdownSnapshot(
                frozenBlocks: frozenBlocks,
                activeBlocks: activeBlocks,
                frozenVersion: frozenVersion
            )
        }
    }

    private let maxEntries = 48
    private let maxStreamingEntries = 4
    private var entriesByHash: [Int: Entry] = [:]
    private var lruOrder: [Int] = []
    /// Small bounded MRU list of active streaming entries so alternating/multi-pane views don't thrash.
    private var streamingEntries: [Entry] = []
    private var nextVersionCounter: UInt64 = 1

    func resetForTesting() {
        entriesByHash.removeAll()
        lruOrder.removeAll()
        streamingEntries.removeAll()
    }

    private func recordStreamingEntry(_ entry: Entry, replacingIndex: Int? = nil) {
        if let idx = replacingIndex, idx < streamingEntries.count {
            streamingEntries.remove(at: idx)
        }
        streamingEntries.append(entry)
        if streamingEntries.count > maxStreamingEntries {
            streamingEntries.removeFirst(streamingEntries.count - maxStreamingEntries)
        }
    }

    /// Exact byte-level UTF-8 prefix comparison via SIMD `memcmp` (avoids O(N) Unicode grapheme normalization).
    private static func utf8PrefixEquals(_ lhs: String, _ rhs: String, byteCount: Int) -> Bool {
        if byteCount == 0 { return true }
        guard lhs.utf8.count >= byteCount, rhs.utf8.count >= byteCount else { return false }
        if let equal = lhs.utf8.withContiguousStorageIfAvailable({ aBuf in
            rhs.utf8.withContiguousStorageIfAvailable { bBuf -> Bool in
                guard aBuf.count >= byteCount, bBuf.count >= byteCount,
                      let aPtr = aBuf.baseAddress, let bPtr = bBuf.baseAddress else {
                    return false
                }
                if aPtr == bPtr { return true }
                return memcmp(aPtr, bPtr, byteCount) == 0
            }
        }), let result = equal {
            return result
        }
        let aEnd = lhs.utf8.index(lhs.utf8.startIndex, offsetBy: byteCount)
        let bEnd = rhs.utf8.index(rhs.utf8.startIndex, offsetBy: byteCount)
        return lhs.utf8[..<aEnd].elementsEqual(rhs.utf8[..<bEnd])
    }

    /// Scans only `[offset ..< s.utf8.count]` for `\r` (0x0D) using `memchr`.
    private static func utf8ContainsCR(_ s: String, fromUTF8Offset offset: Int = 0) -> Bool {
        let total = s.utf8.count
        guard offset < total else { return false }
        if let found = s.utf8.withContiguousStorageIfAvailable({ buf -> Bool in
            guard let base = buf.baseAddress, offset < buf.count else { return false }
            return memchr(base.advanced(by: offset), 0x0D, buf.count - offset) != nil
        }) {
            return found
        }
        let start = s.utf8.index(s.utf8.startIndex, offsetBy: offset)
        return s.utf8[start...].contains(0x0D)
    }

    private func allocateFrozenVersion() -> UInt64 {
        defer { nextVersionCounter &+= 1 }
        return nextVersionCounter
    }

    func blocks(for raw: String) -> [AgentMarkdownBlock] {
        snapshot(for: raw).allBlocks
    }

    /// Computes the maximum number of leading blocks in `parsed` that are permanently closed and
    /// safe to freeze: never freezes a continuable block (table, list, blockquote, paragraph) right
    /// before an unterminated trailing line (missing `\n`), preventing mid-line streaming chunks
    /// like `"| B1"` or `"2."` from splitting tables or ordered lists.
    private static func safeFreezeCount(for parsed: AgentMarkdownParser.ParseResult, in text: String) -> Int {
        let metas = parsed.metas
        guard metas.count > 1 else { return 0 }
        var candidate = metas.count - 1
        while candidate > 0 {
            let prev = metas[candidate - 1]
            let next = metas[candidate]
            let separatedByBlankLine = next.startLineIndex > prev.endLineIndex
            let boundaryLineTerminated = text[next.startOffset...].utf8.contains(0x0A)
            if prev.isSelfClosed || separatedByBlankLine || boundaryLineTerminated {
                return candidate
            }
            candidate -= 1
        }
        return 0
    }

    private func buildIncrementalEntry(
        normalized: String,
        prev: Entry,
        tail: String,
        parsedTail: AgentMarkdownParser.ParseResult
    ) -> Entry {
        let addedFreezeCount = Self.safeFreezeCount(for: parsedTail, in: tail)
        if addedFreezeCount > 0 {
            let boundary = parsedTail.metas[addedFreezeCount]
            let addedUTF8 = tail.utf8.distance(from: tail.utf8.startIndex, to: boundary.startOffset)
            var merged = prev.frozenBlocks
            merged.append(contentsOf: parsedTail.blocks.prefix(addedFreezeCount))
            return Entry(
                normalized: normalized,
                frozenBlocks: merged,
                activeBlocks: Array(parsedTail.blocks.dropFirst(addedFreezeCount)),
                frozenVersion: allocateFrozenVersion(),
                frozenUTF8Count: prev.frozenUTF8Count + addedUTF8,
                nextStableID: boundary.startID
            )
        }
        // Frozen prefix unchanged: reuse exact array and frozenVersion so SwiftUI skips
        // diffing the entire frozen subtree in O(1).
        return Entry(
            normalized: normalized,
            frozenBlocks: prev.frozenBlocks,
            activeBlocks: parsedTail.blocks,
            frozenVersion: prev.frozenVersion,
            frozenUTF8Count: prev.frozenUTF8Count,
            nextStableID: prev.nextStableID
        )
    }

    func snapshot(for raw: String) -> AgentMarkdownSnapshot {
        let rawUTF8Count = raw.utf8.count

        // Fast path 1 & 2: check bounded MRU streaming entries (most recent first).
        // Avoids full-string `\r` scan when `raw` monotonically appends to `prev.normalized`
        // (which is already CR-free) and uses SIMD `memcmp` instead of Unicode grapheme `Substring.==`.
        for idx in streamingEntries.indices.reversed() {
            let prev = streamingEntries[idx]
            let prevUTF8Count = prev.normalized.utf8.count

            // Exact match (layout re-evaluation with unchanged text).
            if rawUTF8Count == prevUTF8Count,
               Self.utf8PrefixEquals(raw, prev.normalized, byteCount: rawUTF8Count) {
                if idx != streamingEntries.count - 1 {
                    recordStreamingEntry(prev, replacingIndex: idx)
                }
                return prev.snapshot
            }

            // Monotonic streaming append with frozen prefix: only scan the newly appended suffix
            // `[prevUTF8Count ..< rawUTF8Count]` for `\r` when the entire `prev.normalized` prefix matches.
            if prev.frozenUTF8Count > 0,
               rawUTF8Count >= prevUTF8Count,
               !Self.utf8ContainsCR(raw, fromUTF8Offset: prevUTF8Count),
               Self.utf8PrefixEquals(raw, prev.normalized, byteCount: prevUTF8Count) {
                let rawEnd = raw.utf8.index(raw.utf8.startIndex, offsetBy: prev.frozenUTF8Count)
                let tail = String(raw[rawEnd...])
                let parsedTail = AgentMarkdownParser.parse(tail, startID: prev.nextStableID)
                let entry = buildIncrementalEntry(normalized: raw, prev: prev, tail: tail, parsedTail: parsedTail)
                recordStreamingEntry(entry, replacingIndex: idx)
                return entry.snapshot
            }

            // Active-tail edit preserving the frozen prefix without CR in the active tail.
            if prev.frozenUTF8Count > 0,
               rawUTF8Count >= prev.frozenUTF8Count,
               Self.utf8PrefixEquals(raw, prev.normalized, byteCount: prev.frozenUTF8Count),
               !Self.utf8ContainsCR(raw, fromUTF8Offset: prev.frozenUTF8Count) {
                let rawEnd = raw.utf8.index(raw.utf8.startIndex, offsetBy: prev.frozenUTF8Count)
                let tail = String(raw[rawEnd...])
                let parsedTail = AgentMarkdownParser.parse(tail, startID: prev.nextStableID)
                let entry = buildIncrementalEntry(normalized: raw, prev: prev, tail: tail, parsedTail: parsedTail)
                recordStreamingEntry(entry, replacingIndex: idx)
                return entry.snapshot
            }
        }

        let normalized = Self.utf8ContainsCR(raw)
            ? raw.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
            : raw

        let key = normalized.hashValue
        if let hit = entriesByHash[key], hit.normalized == normalized {
            return hit.snapshot
        }

        // Fallback incremental path for CR-normalized streaming inputs.
        let normUTF8Count = normalized.utf8.count
        for idx in streamingEntries.indices.reversed() {
            let prev = streamingEntries[idx]
            if prev.frozenUTF8Count > 0,
               normUTF8Count >= prev.frozenUTF8Count,
               Self.utf8PrefixEquals(normalized, prev.normalized, byteCount: prev.frozenUTF8Count) {
                let normEnd = normalized.utf8.index(normalized.utf8.startIndex, offsetBy: prev.frozenUTF8Count)
                let tail = String(normalized[normEnd...])
                let parsedTail = AgentMarkdownParser.parse(tail, startID: prev.nextStableID)
                let entry = buildIncrementalEntry(normalized: normalized, prev: prev, tail: tail, parsedTail: parsedTail)
                recordStreamingEntry(entry, replacingIndex: idx)
                store(entry, key: key)
                return entry.snapshot
            }
        }

        let parsed = AgentMarkdownParser.parse(normalized, startID: 0)
        let freezeCount = Self.safeFreezeCount(for: parsed, in: normalized)
        let frozenBlocks = freezeCount > 0 ? Array(parsed.blocks.prefix(freezeCount)) : []
        let activeBlocks = Array(parsed.blocks.dropFirst(freezeCount))
        let frozenUTF8Count: Int
        let nextStableID: Int
        if freezeCount > 0 {
            let boundary = parsed.metas[freezeCount]
            frozenUTF8Count = normalized.utf8.distance(from: normalized.utf8.startIndex, to: boundary.startOffset)
            nextStableID = boundary.startID
        } else {
            frozenUTF8Count = 0
            nextStableID = 0
        }
        let entry = Entry(
            normalized: normalized,
            frozenBlocks: frozenBlocks,
            activeBlocks: activeBlocks,
            frozenVersion: allocateFrozenVersion(),
            frozenUTF8Count: frozenUTF8Count,
            nextStableID: nextStableID
        )
        recordStreamingEntry(entry)
        store(entry, key: key)
        return entry.snapshot
    }

    private func store(_ entry: Entry, key: Int) {
        entriesByHash[key] = entry
        lruOrder.removeAll { $0 == key }
        lruOrder.append(key)
        if lruOrder.count > maxEntries {
            let evicted = lruOrder.removeFirst()
            entriesByHash.removeValue(forKey: evicted)
        }
    }
}

/// Bounded `@MainActor` cache for parsed inline Markdown `AttributedString`s so frozen paragraphs,
/// list items, headings, and table cells never re-parse inline Markdown during streaming updates.
@MainActor
final class AgentInlineMarkdownCache {
    static let shared = AgentInlineMarkdownCache()

    private let maxEntries = 512
    private var cache: [String: AttributedString] = [:]
    private var insertionOrder: [String] = []

    var entryCount: Int { cache.count }

    func resetForTesting() {
        cache.removeAll()
        insertionOrder.removeAll()
    }

    func attributed(for raw: String, cacheResult: Bool = true) -> AttributedString {
        if let hit = cache[raw] {
            return hit
        }
        let parsed: AttributedString
        if let attr = try? AttributedString(
            markdown: raw,
            options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        ) {
            parsed = attr
        } else {
            parsed = AttributedString(raw)
        }
        guard cacheResult else { return parsed }
        cache[raw] = parsed
        insertionOrder.append(raw)
        if insertionOrder.count > maxEntries {
            let evictCount = maxEntries / 4
            for key in insertionOrder.prefix(evictCount) {
                cache.removeValue(forKey: key)
            }
            insertionOrder.removeFirst(evictCount)
        }
        return parsed
    }
}

/// Bounded `@MainActor` cache for syntax-highlighted code blocks, with O(1) prefix reuse
/// across streaming lines inside a growing active code block.
@MainActor
private final class AgentCodeHighlightCache {
    static let shared = AgentCodeHighlightCache()

    private struct CacheKey: Hashable {
        let code: String
        let language: String
        let isDark: Bool
    }

    private struct StreamingPrefix {
        let language: String
        let isDark: Bool
        let prefixCode: String
        let prefixUTF8Count: Int
        let prefixAttributed: AttributedString
    }

    private let maxEntries = 96
    private let maxStreamingPrefixes = 4
    private var cache: [CacheKey: AttributedString] = [:]
    private var insertionOrder: [CacheKey] = []
    private var streamingPrefixes: [StreamingPrefix] = []

    private func recordStreamingPrefix(_ prefix: StreamingPrefix, replacingIndex: Int? = nil) {
        if let idx = replacingIndex, idx < streamingPrefixes.count {
            streamingPrefixes.remove(at: idx)
        }
        streamingPrefixes.append(prefix)
        if streamingPrefixes.count > maxStreamingPrefixes {
            streamingPrefixes.removeFirst(streamingPrefixes.count - maxStreamingPrefixes)
        }
    }

    private static func utf8PrefixEquals(_ code: String, prefix: String, byteCount: Int) -> Bool {
        if byteCount == 0 { return true }
        guard code.utf8.count >= byteCount, prefix.utf8.count >= byteCount else { return false }
        if let equal = code.utf8.withContiguousStorageIfAvailable({ aBuf in
            prefix.utf8.withContiguousStorageIfAvailable { bBuf -> Bool in
                guard aBuf.count >= byteCount, bBuf.count >= byteCount,
                      let aPtr = aBuf.baseAddress, let bPtr = bBuf.baseAddress else {
                    return false
                }
                if aPtr == bPtr { return true }
                return memcmp(aPtr, bPtr, byteCount) == 0
            }
        }), let result = equal {
            return result
        }
        let cut = code.utf8.index(code.utf8.startIndex, offsetBy: byteCount)
        return code.utf8[..<cut].elementsEqual(prefix.utf8)
    }

    func highlighted(
        _ code: String,
        language: String?,
        colorScheme: ColorScheme,
        cacheResult: Bool = true
    ) -> AttributedString {
        let normalizedLang = language?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        let isDark = colorScheme == .dark
        let key = CacheKey(code: code, language: normalizedLang, isDark: isDark)
        if let hit = cache[key] {
            return hit
        }

        // Streaming active code-block fast path: reuse already-highlighted completed lines
        // across up to 4 concurrent streaming panes when no multiline comment/template is open.
        for idx in streamingPrefixes.indices.reversed() {
            let prev = streamingPrefixes[idx]
            if prev.language == normalizedLang,
               prev.isDark == isDark,
               code.utf8.count >= prev.prefixUTF8Count,
               Self.utf8PrefixEquals(code, prefix: prev.prefixCode, byteCount: prev.prefixUTF8Count) {
                let cut = code.utf8.index(code.utf8.startIndex, offsetBy: prev.prefixUTF8Count)
                let tail = String(code[cut...])
                let tailAttr = AgentCodeSyntaxHighlighter.highlight(tail, language: normalizedLang, colorScheme: colorScheme)
                var combined = prev.prefixAttributed
                combined.append(tailAttr)
                advanceStreamingPrefixIfSafe(
                    code: code,
                    language: normalizedLang,
                    isDark: isDark,
                    colorScheme: colorScheme,
                    base: prev,
                    replacingIndex: idx
                )
                return combined
            }
        }

        let full = AgentCodeSyntaxHighlighter.highlight(code, language: normalizedLang, colorScheme: colorScheme)
        if code.count <= 24_000 {
            if let lastNL = code.lastIndex(of: "\n") {
                let prefixEnd = code.index(after: lastNL)
                let prefixStr = String(code[..<prefixEnd])
                if Self.isSafeLineSplitPrefix(prefixStr) {
                    let prefixAttr = AgentCodeSyntaxHighlighter.highlight(prefixStr, language: normalizedLang, colorScheme: colorScheme)
                    recordStreamingPrefix(StreamingPrefix(
                        language: normalizedLang,
                        isDark: isDark,
                        prefixCode: prefixStr,
                        prefixUTF8Count: prefixStr.utf8.count,
                        prefixAttributed: prefixAttr
                    ))
                }
            }
            if cacheResult {
                cache[key] = full
                insertionOrder.append(key)
                if insertionOrder.count > maxEntries {
                    let evictCount = maxEntries / 4
                    for old in insertionOrder.prefix(evictCount) {
                        cache.removeValue(forKey: old)
                    }
                    insertionOrder.removeFirst(evictCount)
                }
            }
        }
        return full
    }

    private func advanceStreamingPrefixIfSafe(
        code: String,
        language: String,
        isDark: Bool,
        colorScheme: ColorScheme,
        base: StreamingPrefix,
        replacingIndex: Int
    ) {
        guard code.count <= 24_000 else { return }
        let start = code.utf8.index(code.utf8.startIndex, offsetBy: base.prefixUTF8Count)
        guard let lastNL = code[start...].lastIndex(of: "\n") else { return }
        let newPrefixEnd = code.index(after: lastNL)
        let delta = String(code[start..<newPrefixEnd])
        guard !delta.isEmpty, Self.isSafeLineSplitPrefix(delta) else { return }
        var nextAttr = base.prefixAttributed
        nextAttr.append(AgentCodeSyntaxHighlighter.highlight(delta, language: language, colorScheme: colorScheme))
        let nextPrefixStr = String(code[..<newPrefixEnd])
        recordStreamingPrefix(
            StreamingPrefix(
                language: language,
                isDark: isDark,
                prefixCode: nextPrefixStr,
                prefixUTF8Count: nextPrefixStr.utf8.count,
                prefixAttributed: nextAttr
            ),
            replacingIndex: replacingIndex
        )
    }

    /// Ensures no multiline `/* ... */` comment or template backtick crosses the split boundary.
    private static func isSafeLineSplitPrefix(_ slice: String) -> Bool {
        !slice.contains("/*") && !slice.contains("*/") && !slice.contains("`") && !slice.contains("\"\"\"")
    }
}

enum AgentMarkdownParser {
    struct BlockMeta {
        let startOffset: String.Index
        let startID: Int
        let startLineIndex: Int
        let endLineIndex: Int
        let isSelfClosed: Bool
    }

    struct ParseResult {
        let blocks: [AgentMarkdownBlock]
        let metas: [BlockMeta]
        let lastBlockStartOffset: String.Index?
        let lastBlockID: Int
    }

    static func parse(_ normalized: String, startID: Int = 0) -> ParseResult {
        // Build line slices with their exact String.Index start offsets so incremental caching
        // can reuse all completed blocks with zero guesswork.
        var lineSlices: [(start: String.Index, text: String)] = []
        var cursor = normalized.startIndex
        while cursor <= normalized.endIndex {
            if let nl = normalized[cursor...].firstIndex(of: "\n") {
                lineSlices.append((cursor, String(normalized[cursor..<nl])))
                cursor = normalized.index(after: nl)
            } else {
                lineSlices.append((cursor, String(normalized[cursor...])))
                break
            }
        }

        var blocks: [AgentMarkdownBlock] = []
        var metas: [BlockMeta] = []
        var idx = 0
        var nextID = startID
        var lastBlockStart: String.Index?
        var lastBlockID = startID

        func makeID() -> Int {
            defer { nextID += 1 }
            return nextID
        }

        while idx < lineSlices.count {
            let line = lineSlices[idx].text
            let trimmed = line.trimmingCharacters(in: .whitespaces)

            if trimmed.isEmpty {
                idx += 1
                continue
            }

            let blockStartLine = idx
            let blockStart = lineSlices[idx].start
            let blockIDStart = nextID

            // 1. Fenced code block (``` or ~~~)
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                let marker = String(trimmed.prefix(3))
                let langRaw = trimmed.dropFirst(3).trimmingCharacters(in: .whitespaces)
                let lang = langRaw.isEmpty ? nil : String(langRaw)
                var codeLines: [String] = []
                var fenceClosed = false
                idx += 1
                while idx < lineSlices.count {
                    let cand = lineSlices[idx].text.trimmingCharacters(in: .whitespaces)
                    if cand.hasPrefix(marker) && cand.dropFirst(3).trimmingCharacters(in: .whitespaces).isEmpty {
                        fenceClosed = true
                        idx += 1
                        break
                    }
                    codeLines.append(lineSlices[idx].text)
                    idx += 1
                }
                lastBlockStart = blockStart
                lastBlockID = blockIDStart
                blocks.append(.codeBlock(id: makeID(), language: lang, code: codeLines.joined(separator: "\n")))
                metas.append(BlockMeta(
                    startOffset: blockStart,
                    startID: blockIDStart,
                    startLineIndex: blockStartLine,
                    endLineIndex: idx,
                    isSelfClosed: fenceClosed
                ))
                continue
            }

            // 2. Horizontal rule (--- / *** / ___)
            if isHorizontalRule(trimmed) {
                lastBlockStart = blockStart
                lastBlockID = blockIDStart
                blocks.append(.divider(id: makeID()))
                idx += 1
                metas.append(BlockMeta(
                    startOffset: blockStart,
                    startID: blockIDStart,
                    startLineIndex: blockStartLine,
                    endLineIndex: idx,
                    isSelfClosed: true
                ))
                continue
            }

            // 3. ATX Heading (# .. ######)
            if let (level, text) = parseHeading(trimmed) {
                lastBlockStart = blockStart
                lastBlockID = blockIDStart
                blocks.append(.heading(id: makeID(), level: level, text: text))
                idx += 1
                metas.append(BlockMeta(
                    startOffset: blockStart,
                    startID: blockIDStart,
                    startLineIndex: blockStartLine,
                    endLineIndex: idx,
                    isSelfClosed: true
                ))
                continue
            }

            // 4. Markdown Pipe Table (header + separator row)
            if idx + 1 < lineSlices.count,
               let headers = parseTableRow(trimmed),
               isTableSeparator(lineSlices[idx + 1].text.trimmingCharacters(in: .whitespaces), expectedCols: headers.count) {
                idx += 2
                var rows: [[String]] = []
                while idx < lineSlices.count {
                    let rowLine = lineSlices[idx].text.trimmingCharacters(in: .whitespaces)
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
                lastBlockStart = blockStart
                lastBlockID = blockIDStart
                blocks.append(.table(id: makeID(), headers: headers, rows: rows))
                metas.append(BlockMeta(
                    startOffset: blockStart,
                    startID: blockIDStart,
                    startLineIndex: blockStartLine,
                    endLineIndex: idx,
                    isSelfClosed: false
                ))
                continue
            }

            // 5. Blockquote (> ...)
            if trimmed.hasPrefix(">") {
                var quoteLines: [String] = []
                while idx < lineSlices.count {
                    let qt = lineSlices[idx].text.trimmingCharacters(in: .whitespaces)
                    guard qt.hasPrefix(">") else { break }
                    var content = String(qt.dropFirst())
                    if content.hasPrefix(" ") { content.removeFirst() }
                    quoteLines.append(content)
                    idx += 1
                }
                lastBlockStart = blockStart
                lastBlockID = blockIDStart
                blocks.append(.blockquote(id: makeID(), text: quoteLines.joined(separator: "\n")))
                metas.append(BlockMeta(
                    startOffset: blockStart,
                    startID: blockIDStart,
                    startLineIndex: blockStartLine,
                    endLineIndex: idx,
                    isSelfClosed: false
                ))
                continue
            }

            // 6. Unordered list (- / * / +)
            if let first = parseBulletItem(line) {
                var items: [AgentMarkdownListItem] = [
                    AgentMarkdownListItem(id: makeID(), marker: "•", indent: first.indent, text: first.text)
                ]
                idx += 1
                while idx < lineSlices.count {
                    let nextLine = lineSlices[idx].text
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
                lastBlockStart = blockStart
                lastBlockID = blockIDStart
                blocks.append(.bulletList(id: makeID(), items: items))
                metas.append(BlockMeta(
                    startOffset: blockStart,
                    startID: blockIDStart,
                    startLineIndex: blockStartLine,
                    endLineIndex: idx,
                    isSelfClosed: false
                ))
                continue
            }

            // 7. Ordered list (1. / 2. / ...)
            if let first = parseOrderedItem(line) {
                var items: [AgentMarkdownListItem] = [
                    AgentMarkdownListItem(id: makeID(), marker: first.marker, indent: first.indent, text: first.text)
                ]
                idx += 1
                while idx < lineSlices.count {
                    let nextLine = lineSlices[idx].text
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
                lastBlockStart = blockStart
                lastBlockID = blockIDStart
                blocks.append(.orderedList(id: makeID(), items: items))
                metas.append(BlockMeta(
                    startOffset: blockStart,
                    startID: blockIDStart,
                    startLineIndex: blockStartLine,
                    endLineIndex: idx,
                    isSelfClosed: false
                ))
                continue
            }

            // 8. Paragraph (coalesce consecutive plain lines until next block starter or blank line)
            var paraLines: [String] = [trimmed]
            idx += 1
            while idx < lineSlices.count {
                let next = lineSlices[idx].text
                let nt = next.trimmingCharacters(in: .whitespaces)
                if nt.isEmpty
                    || nt.hasPrefix("```")
                    || nt.hasPrefix("~~~")
                    || nt.hasPrefix(">")
                    || isHorizontalRule(nt)
                    || parseHeading(nt) != nil
                    || parseBulletItem(next) != nil
                    || parseOrderedItem(next) != nil
                    || (idx + 1 < lineSlices.count && parseTableRow(nt) != nil && isTableSeparator(lineSlices[idx + 1].text.trimmingCharacters(in: .whitespaces), expectedCols: parseTableRow(nt)?.count ?? 0)) {
                    break
                }
                paraLines.append(nt)
                idx += 1
            }
            lastBlockStart = blockStart
            lastBlockID = blockIDStart
            blocks.append(.paragraph(id: makeID(), text: paraLines.joined(separator: "\n")))
            metas.append(BlockMeta(
                startOffset: blockStart,
                startID: blockIDStart,
                startLineIndex: blockStartLine,
                endLineIndex: idx,
                isSelfClosed: false
            ))
        }

        return ParseResult(blocks: blocks, metas: metas, lastBlockStartOffset: lastBlockStart, lastBlockID: lastBlockID)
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

// MARK: - Fast Zero-Dependency Linear Syntax Highlighter

enum AgentCodeSyntaxHighlighter {
    private static let swiftKeywords: Set<String> = [
        "import", "struct", "class", "enum", "protocol", "extension", "func", "let", "var", "if", "else",
        "guard", "switch", "case", "default", "for", "while", "repeat", "in", "return", "throw", "throws",
        "try", "catch", "async", "await", "actor", "private", "fileprivate", "internal", "public", "static",
        "final", "override", "init", "deinit", "self", "Self", "nil", "true", "false", "where", "as", "is",
        "defer", "mutating", "nonisolated", "some", "any", "typealias"
    ]
    private static let rustKeywords: Set<String> = [
        "fn", "let", "mut", "pub", "struct", "enum", "impl", "trait", "for", "while", "loop", "if", "else",
        "match", "return", "use", "mod", "crate", "super", "self", "Self", "async", "await", "move", "ref",
        "where", "type", "const", "static", "unsafe", "extern", "true", "false", "in", "as", "break", "continue"
    ]
    private static let pythonKeywords: Set<String> = [
        "def", "class", "if", "elif", "else", "for", "while", "in", "return", "yield", "import", "from", "as",
        "try", "except", "finally", "raise", "with", "lambda", "pass", "break", "continue", "and", "or", "not",
        "is", "None", "True", "False", "async", "await", "global", "nonlocal", "del", "assert"
    ]
    private static let jsKeywords: Set<String> = [
        "function", "const", "let", "var", "if", "else", "for", "while", "do", "switch", "case", "default",
        "return", "break", "continue", "class", "extends", "new", "this", "super", "import", "export", "from",
        "async", "await", "try", "catch", "finally", "throw", "typeof", "instanceof", "interface", "type",
        "enum", "null", "undefined", "true", "false", "of", "in"
    ]
    private static let shellKeywords: Set<String> = [
        "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "case", "esac", "function",
        "local", "export", "return", "exit", "set", "unset", "echo", "printf", "cd", "grep", "awk", "sed"
    ]
    private static let sqlKeywords: Set<String> = [
        "select", "from", "where", "join", "left", "right", "inner", "outer", "on", "group", "by", "order",
        "limit", "offset", "insert", "into", "values", "update", "set", "delete", "create", "table", "index",
        "drop", "alter", "as", "and", "or", "not", "null", "is", "in", "exists", "distinct", "having", "union"
    ]
    private static let commonKeywords: Set<String> = swiftKeywords.union(rustKeywords).union(pythonKeywords).union(jsKeywords)

    static func highlight(_ code: String, language: String?, colorScheme: ColorScheme) -> AttributedString {
        let lang = language?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        let isDark = colorScheme == .dark

        let keywordColor = isDark
            ? Color(red: 0.96, green: 0.56, blue: 0.72)
            : Color(red: 0.65, green: 0.14, blue: 0.42)
        let stringColor = isDark
            ? Color(red: 0.96, green: 0.65, blue: 0.45)
            : Color(red: 0.72, green: 0.24, blue: 0.12)
        let commentColor = isDark
            ? Color(red: 0.50, green: 0.56, blue: 0.52)
            : Color(red: 0.36, green: 0.44, blue: 0.38)
        let numberColor = isDark
            ? Color(red: 0.72, green: 0.66, blue: 0.98)
            : Color(red: 0.18, green: 0.32, blue: 0.74)
        let typeColor = isDark
            ? Color(red: 0.45, green: 0.82, blue: 0.86)
            : Color(red: 0.08, green: 0.44, blue: 0.52)

        let keywords: Set<String>
        let hashComments: Bool
        let dashComments: Bool
        let slashComments: Bool
        let caseInsensitiveKeywords: Bool

        switch lang {
        case "swift":
            keywords = swiftKeywords; hashComments = false; dashComments = false; slashComments = true; caseInsensitiveKeywords = false
        case "rust", "rs":
            keywords = rustKeywords; hashComments = false; dashComments = false; slashComments = true; caseInsensitiveKeywords = false
        case "python", "py":
            keywords = pythonKeywords; hashComments = true; dashComments = false; slashComments = false; caseInsensitiveKeywords = false
        case "js", "javascript", "ts", "typescript", "jsx", "tsx":
            keywords = jsKeywords; hashComments = false; dashComments = false; slashComments = true; caseInsensitiveKeywords = false
        case "sh", "bash", "zsh", "shell", "yaml", "yml", "toml", "rb", "ruby":
            keywords = shellKeywords; hashComments = true; dashComments = false; slashComments = false; caseInsensitiveKeywords = false
        case "sql", "sqlite":
            keywords = sqlKeywords; hashComments = false; dashComments = true; slashComments = false; caseInsensitiveKeywords = true
        case "json":
            keywords = ["true", "false", "null"]; hashComments = false; dashComments = false; slashComments = false; caseInsensitiveKeywords = false
        default:
            keywords = commonKeywords; hashComments = true; dashComments = false; slashComments = true; caseInsensitiveKeywords = false
        }

        // Guard extreme code blocks against excessive AttributedString run churn.
        guard code.count <= 24_000 else {
            return AttributedString(code)
        }

        var result = AttributedString()
        let chars = Array(code)
        let n = chars.count
        var i = 0
        var plainStart = 0

        func flushPlain(_ end: Int) {
            guard end > plainStart else { return }
            result.append(AttributedString(String(chars[plainStart..<end])))
        }

        func appendColored(_ start: Int, _ end: Int, color: Color, bold: Bool = false) {
            flushPlain(start)
            var part = AttributedString(String(chars[start..<end]))
            part.foregroundColor = color
            if bold {
                part.font = .system(size: 12, weight: .semibold, design: .monospaced)
            }
            result.append(part)
            plainStart = end
        }

        while i < n {
            let ch = chars[i]

            // Line comments
            if (slashComments && ch == "/" && i + 1 < n && chars[i + 1] == "/")
                || (hashComments && ch == "#")
                || (dashComments && ch == "-" && i + 1 < n && chars[i + 1] == "-") {
                let start = i
                while i < n && chars[i] != "\n" { i += 1 }
                appendColored(start, i, color: commentColor)
                continue
            }

            // Block comments /* ... */
            if slashComments && ch == "/" && i + 1 < n && chars[i + 1] == "*" {
                let start = i
                i += 2
                while i + 1 < n && !(chars[i] == "*" && chars[i + 1] == "/") { i += 1 }
                i = min(n, i + 2)
                appendColored(start, i, color: commentColor)
                continue
            }

            // Strings "...", '...', `...`
            if ch == "\"" || ch == "'" || ch == "`" {
                let quote = ch
                let start = i
                i += 1
                while i < n {
                    if chars[i] == "\\" && i + 1 < n {
                        i += 2
                        continue
                    }
                    if chars[i] == quote {
                        i += 1
                        break
                    }
                    if chars[i] == "\n" && quote != "`" {
                        break
                    }
                    i += 1
                }
                appendColored(start, i, color: stringColor)
                continue
            }

            // Numbers
            if ch.isASCII && ch.isNumber && (i == 0 || (!chars[i - 1].isLetter && chars[i - 1] != "_")) {
                let start = i
                i += 1
                while i < n && (chars[i].isNumber || chars[i] == "." || chars[i] == "_" || chars[i] == "x" || chars[i] == "X" || ("a"..."f").contains(chars[i]) || ("A"..."F").contains(chars[i])) {
                    i += 1
                }
                appendColored(start, i, color: numberColor)
                continue
            }

            // Identifiers, keywords, and PascalCase types
            if ch.isASCII && (ch.isLetter || ch == "_" || ch == "@") {
                let start = i
                i += 1
                while i < n && chars[i].isASCII && (chars[i].isLetter || chars[i].isNumber || chars[i] == "_") {
                    i += 1
                }
                let word = String(chars[start..<i])
                let lookup = caseInsensitiveKeywords ? word.lowercased() : word
                if word.hasPrefix("@") && word.count > 1 {
                    appendColored(start, i, color: keywordColor)
                } else if keywords.contains(lookup) {
                    appendColored(start, i, color: keywordColor, bold: true)
                } else if let first = word.first, first.isUppercase, word.count > 1,
                          word.dropFirst().contains(where: { $0.isLowercase }) {
                    appendColored(start, i, color: typeColor)
                }
                continue
            }

            i += 1
        }

        flushPlain(n)
        return result
    }
}

// MARK: - SwiftUI Markdown View

@MainActor
struct AgentMarkdownView: View {
    let markdown: String
    var compact: Bool = false
    var isStreaming: Bool = false

    private var blockSpacing: CGFloat { compact ? 7 : 10 }

    var body: some View {
        let snapshot = AgentMarkdownBlockCache.shared.snapshot(for: markdown)
        VStack(alignment: .leading, spacing: blockSpacing) {
            if !snapshot.frozenBlocks.isEmpty {
                FrozenMarkdownBlocksView(
                    blocks: snapshot.frozenBlocks,
                    frozenVersion: snapshot.frozenVersion,
                    compact: compact,
                    blockSpacing: blockSpacing
                )
                .equatable()
            }
            ForEach(snapshot.activeBlocks) { active in
                AgentMarkdownBlockRow(block: active, compact: compact, cacheInlineResults: !isStreaming)
                    .equatable()
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    fileprivate static func inlineTextView(_ raw: String, cacheResult: Bool = true) -> Text {
        Text(AgentInlineMarkdownCache.shared.attributed(for: raw, cacheResult: cacheResult))
    }
}

@MainActor
private struct FrozenMarkdownBlocksView: View, Equatable {
    let blocks: [AgentMarkdownBlock]
    let frozenVersion: UInt64
    let compact: Bool
    let blockSpacing: CGFloat

    nonisolated static func == (lhs: FrozenMarkdownBlocksView, rhs: FrozenMarkdownBlocksView) -> Bool {
        lhs.frozenVersion == rhs.frozenVersion
            && lhs.compact == rhs.compact
            && lhs.blockSpacing == rhs.blockSpacing
    }

    var body: some View {
        VStack(alignment: .leading, spacing: blockSpacing) {
            ForEach(blocks) { block in
                AgentMarkdownBlockRow(block: block, compact: compact)
                    .equatable()
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

@MainActor
private struct AgentMarkdownBlockRow: View, Equatable {
    let block: AgentMarkdownBlock
    let compact: Bool
    var cacheInlineResults: Bool = true

    nonisolated static func == (lhs: AgentMarkdownBlockRow, rhs: AgentMarkdownBlockRow) -> Bool {
        lhs.compact == rhs.compact
            && lhs.cacheInlineResults == rhs.cacheInlineResults
            && lhs.block == rhs.block
    }

    private var bodyFontSize: CGFloat { compact ? 13 : 13.5 }

    var body: some View {
        switch block {
        case .heading(_, let level, let text):
            VStack(alignment: .leading, spacing: compact ? 3 : 4) {
                inlineText(text)
                    .font(headingFont(level))
                    .foregroundStyle(LumenTheme.textPrimary)
                    .lineSpacing(compact ? 2.5 : 3)
                    .textSelection(.enabled)
                    .accessibilityAddTraits(.isHeader)
                if level <= 2 {
                    Divider()
                        .opacity(level == 1 ? 0.45 : 0.22)
                }
            }
            .padding(.top, level == 1 ? (compact ? 2 : 4) : (compact ? 4 : 6))

        case .paragraph(_, let text):
            inlineText(text)
                .font(.system(size: bodyFontSize))
                .foregroundStyle(LumenTheme.textPrimary.opacity(0.94))
                .lineSpacing(compact ? 4 : 5)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)

        case .bulletList(_, let items):
            VStack(alignment: .leading, spacing: compact ? 4 : 5) {
                ForEach(items) { item in
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        Text(item.indent > 0 ? "◦" : "•")
                            .font(.system(size: compact ? 12.5 : 13, weight: .semibold))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .frame(width: 12, alignment: .center)
                            .accessibilityHidden(true)
                        inlineText(item.text)
                            .font(.system(size: bodyFontSize))
                            .foregroundStyle(LumenTheme.textPrimary.opacity(0.94))
                            .lineSpacing(compact ? 3.5 : 4.5)
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                    }
                    .padding(.leading, CGFloat(min(item.indent, 3)) * 16)
                }
            }

        case .orderedList(_, let items):
            VStack(alignment: .leading, spacing: compact ? 4.5 : 6) {
                ForEach(items) { item in
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        Text(verbatim: item.marker)
                            .font(.system(size: compact ? 12 : 12.5, weight: .semibold, design: .monospaced))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .frame(minWidth: 20, alignment: .trailing)
                        inlineText(item.text)
                            .font(.system(size: bodyFontSize))
                            .foregroundStyle(LumenTheme.textPrimary.opacity(0.94))
                            .lineSpacing(compact ? 3.5 : 4.5)
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                    }
                    .padding(.leading, CGFloat(min(item.indent, 3)) * 16)
                }
            }

        case .table(_, let headers, let rows):
            AgentMarkdownTableView(
                headers: headers,
                rows: rows,
                compact: compact,
                cacheInlineResults: cacheInlineResults
            )
            .equatable()

        case .codeBlock(_, let language, let code):
            AgentMarkdownCodeBlockView(
                language: language,
                code: code,
                compact: compact,
                cacheHighlightResult: cacheInlineResults
            )
            .equatable()

        case .blockquote(_, let text):
            HStack(alignment: .top, spacing: 10) {
                RoundedRectangle(cornerRadius: 2)
                    .fill(LumenTheme.amber.opacity(0.75))
                    .frame(width: 3)
                    .accessibilityHidden(true)
                inlineText(text)
                    .font(.system(size: compact ? 12.5 : 13))
                    .foregroundStyle(LumenTheme.textSecondary)
                    .lineSpacing(compact ? 3.5 : 4.5)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }
            .padding(.horizontal, compact ? 10 : 12)
            .padding(.vertical, compact ? 6 : 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(LumenTheme.wellBackground.opacity(0.7), in: RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous))

        case .divider:
            Divider()
                .padding(.vertical, compact ? 2 : 4)
        }
    }

    private func headingFont(_ level: Int) -> Font {
        if compact {
            switch level {
            case 1: return .system(size: 15.5, weight: .bold)
            case 2: return .system(size: 14.5, weight: .semibold)
            case 3: return .system(size: 13.5, weight: .semibold)
            default: return .system(size: 13, weight: .semibold)
            }
        }
        switch level {
        case 1: return .system(size: 17, weight: .bold)
        case 2: return .system(size: 15.5, weight: .semibold)
        case 3: return .system(size: 14, weight: .semibold)
        default: return .system(size: 13.5, weight: .semibold)
        }
    }

    private func inlineText(_ raw: String) -> Text {
        AgentMarkdownView.inlineTextView(raw, cacheResult: cacheInlineResults)
    }
}

// MARK: - Native Table Component with Overflow Edge-Fade Cue

private struct TableWidthPreferenceKey: PreferenceKey {
    static var defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) {
        value = max(value, nextValue())
    }
}

@MainActor
private struct AgentMarkdownTableView: View, Equatable {
    @Environment(\.colorSchemeContrast) private var contrast
    let headers: [String]
    let rows: [[String]]
    var compact: Bool = false
    var cacheInlineResults: Bool = true
    @State private var containerWidth: CGFloat = 0
    @State private var contentWidth: CGFloat = 0

    nonisolated static func == (lhs: AgentMarkdownTableView, rhs: AgentMarkdownTableView) -> Bool {
        lhs.compact == rhs.compact
            && lhs.cacheInlineResults == rhs.cacheInlineResults
            && lhs.headers == rhs.headers
            && lhs.rows == rhs.rows
    }

    private var overflowsHorizontally: Bool {
        containerWidth > 0 && contentWidth > containerWidth + 2
    }

    var body: some View {
        let cellSize: CGFloat = compact ? 12 : 12.5
        let hPad: CGFloat = compact ? 10 : 12
        let vPad: CGFloat = compact ? 6 : 7
        ZStack(alignment: .trailing) {
            ScrollView(.horizontal, showsIndicators: overflowsHorizontally) {
                Grid(alignment: .topLeading, horizontalSpacing: 0, verticalSpacing: 0) {
                    GridRow {
                        ForEach(Array(headers.enumerated()), id: \.offset) { col, header in
                            AgentMarkdownView.inlineTextView(header, cacheResult: cacheInlineResults)
                                .font(.system(size: cellSize, weight: .semibold))
                                .foregroundStyle(LumenTheme.textPrimary)
                                .padding(.horizontal, hPad)
                                .padding(.vertical, vPad + 1)
                                .frame(minWidth: compact ? 84 : 96, maxWidth: 320, alignment: .leading)
                                .background(LumenTheme.wellBackground)
                                .overlay(alignment: .trailing) {
                                    if col < headers.count - 1 {
                                        Rectangle().fill(LumenTheme.hairline(contrast: contrast)).frame(width: 1)
                                    }
                                }
                        }
                    }
                    Divider()
                    ForEach(Array(rows.enumerated()), id: \.offset) { rIdx, row in
                        GridRow {
                            ForEach(Array(row.enumerated()), id: \.offset) { col, cell in
                                AgentMarkdownView.inlineTextView(cell, cacheResult: cacheInlineResults)
                                    .font(.system(size: cellSize))
                                    .foregroundStyle(LumenTheme.textPrimary.opacity(0.92))
                                    .lineSpacing(3.5)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .textSelection(.enabled)
                                    .padding(.horizontal, hPad)
                                    .padding(.vertical, vPad)
                                    .frame(minWidth: compact ? 84 : 96, maxWidth: 320, alignment: .leading)
                                    .background(rIdx % 2 == 1 ? LumenTheme.wellBackground.opacity(0.45) : Color.clear)
                                    .overlay(alignment: .trailing) {
                                        if col < row.count - 1 {
                                            Rectangle().fill(LumenTheme.hairline(contrast: contrast)).frame(width: 1)
                                        }
                                    }
                            }
                        }
                        if rIdx < rows.count - 1 {
                            Divider().opacity(0.4)
                        }
                    }
                }
                .background(GeometryReader { proxy in
                    Color.clear.preference(key: TableWidthPreferenceKey.self, value: proxy.size.width)
                })
                .clipShape(RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                        .strokeBorder(LumenTheme.cardBorder(contrast: contrast), lineWidth: 1)
                )
            }
            .onPreferenceChange(TableWidthPreferenceKey.self) { width in
                if abs(width - contentWidth) > 0.5 { contentWidth = width }
            }

            if overflowsHorizontally {
                LinearGradient(
                    colors: [LumenTheme.cardBackground.opacity(0), LumenTheme.cardBackground.opacity(0.92)],
                    startPoint: .leading,
                    endPoint: .trailing
                )
                .frame(width: 28)
                .clipShape(RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous))
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            }
        }
        .background(GeometryReader { proxy in
            Color.clear
                .onAppear { containerWidth = proxy.size.width }
                .onChange(of: proxy.size.width) { _, w in containerWidth = w }
        })
    }
}

// MARK: - Syntax-Highlighted Copyable Code Block Component

@MainActor
private struct AgentMarkdownCodeBlockView: View, Equatable {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.colorSchemeContrast) private var contrast
    let language: String?
    let code: String
    var compact: Bool = false
    var cacheHighlightResult: Bool = true
    @State private var copied = false

    nonisolated static func == (lhs: AgentMarkdownCodeBlockView, rhs: AgentMarkdownCodeBlockView) -> Bool {
        lhs.compact == rhs.compact
            && lhs.cacheHighlightResult == rhs.cacheHighlightResult
            && lhs.language == rhs.language
            && lhs.code == rhs.code
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(verbatim: language?.isEmpty == false ? language! : "code")
                    .font(.system(size: 10.5, weight: .medium, design: .monospaced))
                    .foregroundStyle(LumenTheme.textSecondary)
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
                    .foregroundStyle(copied ? LumenTheme.green : LumenTheme.textSecondary)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(copied ? L10n.t("agent.copied") : L10n.t("agent.copy_reply"))
            }
            .padding(.horizontal, 10)
            .padding(.vertical, compact ? 4 : 5)
            .background(LumenTheme.wellBackground.opacity(0.85))

            Divider().opacity(0.4)

            ScrollView(.horizontal, showsIndicators: true) {
                Text(AgentCodeHighlightCache.shared.highlighted(
                    code,
                    language: language,
                    colorScheme: colorScheme,
                    cacheResult: cacheHighlightResult
                ))
                    .font(.system(size: compact ? 11.5 : 12, design: .monospaced))
                    .lineSpacing(3.5)
                    .textSelection(.enabled)
                    .padding(compact ? 8 : 10)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .background(LumenTheme.inputBackground.opacity(0.92), in: RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: LumenTheme.cornerMD, style: .continuous)
                .strokeBorder(LumenTheme.cardBorder(contrast: contrast), lineWidth: 1)
        )
    }
}

// MARK: - NSScrollView Host for Launcher QA Compact Markdown (preserves PgUp/PgDn paging & AX IDs)

struct FixedWidthAgentMarkdown: View {
    let markdown: String
    let width: CGFloat
    var isStreaming: Bool = false

    var body: some View {
        AgentMarkdownView(markdown: markdown, compact: true, isStreaming: isStreaming)
            .frame(width: max(120, width), alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
    }
}

@MainActor
final class LauncherMarkdownDocumentView: NSView {
    let host: NSHostingView<FixedWidthAgentMarkdown>
    var renderedMarkdown: String = ""
    private var renderedWidth: CGFloat = 560
    private var renderedStreaming: Bool = false

    override var isFlipped: Bool { true }

    init(markdown: String, width: CGFloat = 560, isStreaming: Bool = false) {
        self.renderedMarkdown = markdown
        self.renderedWidth = max(120, width)
        self.renderedStreaming = isStreaming
        self.host = NSHostingView(rootView: FixedWidthAgentMarkdown(
            markdown: markdown,
            width: max(120, width),
            isStreaming: isStreaming
        ))
        super.init(frame: .zero)
        host.sizingOptions = [.intrinsicContentSize]
        addSubview(host)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func update(markdown: String, width: CGFloat, isStreaming: Bool = false) {
        let clamped = max(120, width)
        renderedMarkdown = markdown
        renderedWidth = clamped
        renderedStreaming = isStreaming
        host.rootView = FixedWidthAgentMarkdown(markdown: markdown, width: clamped, isStreaming: isStreaming)
    }

    func preferredHeight(forWidth width: CGFloat) -> CGFloat {
        let clamped = max(120, width)
        if abs(clamped - renderedWidth) > 1 {
            renderedWidth = clamped
            host.rootView = FixedWidthAgentMarkdown(
                markdown: renderedMarkdown,
                width: clamped,
                isStreaming: renderedStreaming
            )
        }
        host.frame = NSRect(x: 0, y: 0, width: clamped, height: max(1, host.frame.height))
        host.layoutSubtreeIfNeeded()
        return ceil(host.fittingSize.height) + 4
    }

    override func layout() {
        super.layout()
        host.frame = bounds
    }
}

@MainActor
struct LauncherMarkdownScrollView: NSViewRepresentable {
    let markdown: String
    let label: String
    let identifier: String
    var page: Int = 0
    var isStreaming: Bool = false

    final class Coordinator {
        var page = 0
        var lastMarkdown: String?
        var lastWidth: CGFloat = 0
        var lastIsStreaming = false
        private var pendingLayoutWork: DispatchWorkItem?
        private var lastLayoutTime: CFAbsoluteTime = 0
        static let streamingCoalesceInterval: TimeInterval = 0.033

        deinit {
            pendingLayoutWork?.cancel()
        }

        @MainActor
        func applyLayout(
            scroll: NSScrollView,
            doc: LauncherMarkdownDocumentView,
            markdown: String,
            width: CGFloat,
            isStreaming: Bool
        ) {
            lastLayoutTime = CFAbsoluteTimeGetCurrent()
            let savedOrigin = scroll.contentView.bounds.origin
            doc.update(markdown: markdown, width: width, isStreaming: isStreaming)
            let targetHeight = max(scroll.contentView.bounds.height, doc.preferredHeight(forWidth: width))
            doc.frame = NSRect(x: 0, y: 0, width: width, height: targetHeight)
            doc.layoutSubtreeIfNeeded()
            if savedOrigin.y > 0 {
                let maxY = max(0, doc.frame.height - scroll.contentView.bounds.height)
                scroll.contentView.scroll(to: NSPoint(x: 0, y: min(savedOrigin.y, maxY)))
                scroll.reflectScrolledClipView(scroll.contentView)
            }
        }

        @MainActor
        func scheduleOrRunLayout(
            scroll: NSScrollView,
            doc: LauncherMarkdownDocumentView,
            markdown: String,
            width: CGFloat,
            isStreaming: Bool
        ) {
            if !isStreaming {
                pendingLayoutWork?.cancel()
                pendingLayoutWork = nil
                applyLayout(scroll: scroll, doc: doc, markdown: markdown, width: width, isStreaming: false)
                return
            }

            let now = CFAbsoluteTimeGetCurrent()
            let elapsed = now - lastLayoutTime
            if elapsed >= Self.streamingCoalesceInterval && pendingLayoutWork == nil {
                applyLayout(scroll: scroll, doc: doc, markdown: markdown, width: width, isStreaming: true)
                return
            }

            pendingLayoutWork?.cancel()
            let delay = max(0.004, Self.streamingCoalesceInterval - elapsed)
            let work = DispatchWorkItem { [weak self, weak scroll, weak doc] in
                MainActor.assumeIsolated {
                    guard let self, let scroll, let doc else { return }
                    self.pendingLayoutWork = nil
                    self.applyLayout(scroll: scroll, doc: doc, markdown: markdown, width: width, isStreaming: true)
                }
            }
            pendingLayoutWork = work
            DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.identifier = NSUserInterfaceItemIdentifier(identifier)
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = false
        scroll.setAccessibilityLabel(label)
        let doc = LauncherMarkdownDocumentView(markdown: markdown, isStreaming: isStreaming)
        scroll.documentView = doc
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let doc = scroll.documentView as? LauncherMarkdownDocumentView else { return }
        scroll.setAccessibilityLabel(label)
        let viewportWidth = max(120, scroll.contentSize.width)
        let markdownChanged = context.coordinator.lastMarkdown != markdown
        let widthChanged = abs(viewportWidth - context.coordinator.lastWidth) > 1
        let streamingChanged = context.coordinator.lastIsStreaming != isStreaming
        if markdownChanged || widthChanged || streamingChanged {
            context.coordinator.lastMarkdown = markdown
            context.coordinator.lastWidth = viewportWidth
            context.coordinator.lastIsStreaming = isStreaming
            context.coordinator.scheduleOrRunLayout(
                scroll: scroll,
                doc: doc,
                markdown: markdown,
                width: viewportWidth,
                isStreaming: isStreaming
            )
        }
        let delta = page - context.coordinator.page
        context.coordinator.page = page
        guard delta != 0 else { return }
        let targetHeight = max(scroll.contentView.bounds.height, doc.preferredHeight(forWidth: viewportWidth))
        if abs(doc.frame.height - targetHeight) > 1 {
            doc.frame = NSRect(x: 0, y: 0, width: viewportWidth, height: targetHeight)
            doc.layoutSubtreeIfNeeded()
        }
        let view = scroll.contentView.bounds
        let maximum = max(0, doc.frame.height - view.height)
        let y = min(maximum, max(0, view.minY + CGFloat(delta) * max(18, view.height - 18)))
        scroll.contentView.scroll(to: NSPoint(x: 0, y: y))
        scroll.reflectScrolledClipView(scroll.contentView)
    }
}
