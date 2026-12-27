import Foundation

/// Pure command router & zero-prefix smart intent classifier extracted from `LumenApp.swift`.
/// Keeps deterministic command verbs (`tr`, `qa`, `ai`, `img`, `cb`, `win`, `tab`, `?`) rock-solid
/// while allowing Tab directory scoping to compose cleanly with `qa`/`ai`, `img`, `tr`, and scripts.
enum CommandRouter {
    struct Resolution: Equatable {
        let command: LumenCommandResolution
        let translationCommand: TranslationCommand?
        let preservesDirectoryScope: Bool
    }

    @MainActor
    static func resolve(
        raw text: String,
        literalCommand: String?,
        inDirectoryScope: Bool,
        activeContext: CapturedContext?,
        catalog: LumenCommandCatalog
    ) -> Resolution {
        let allowCommands = (literalCommand == nil)
        let parsedTranslation = allowCommands ? TranslationCommand.parse(text) : nil
        let translationCommand = parsedTranslation.map {
            SelectionContextBridge.resolvedTranslation($0, with: activeContext)
        }
        let resolvedCandidate: LumenCommandResolution = allowCommands
            ? catalog.resolve(text, isExistingTranslation: { _ in translationCommand != nil })
            : .search

        let isScopedQuestion: Bool = {
            if case .question = resolvedCandidate { return true }
            if case .missingArgument(let id) = resolvedCandidate, id == "qa" { return true }
            return false
        }()
        let isScopedImage: Bool = {
            if case .image = resolvedCandidate { return true }
            if case .missingArgument(let id) = resolvedCandidate, id == "img" { return true }
            return false
        }()
        let isScopedTranslation = (resolvedCandidate == .translation)

        var next: LumenCommandResolution
        let preservesScope: Bool
        if !inDirectoryScope {
            next = resolvedCandidate
            preservesScope = false
        } else if isScopedQuestion || isScopedImage || isScopedTranslation {
            // Directory scoping composes seamlessly with QA/AI, Image Search, and Translation.
            next = resolvedCandidate
            preservesScope = true
        } else {
            next = .search
            preservesScope = true
        }

        if allowCommands {
            switch next {
            case .missingArgument(let commandID) where commandID == "qa":
                if !inDirectoryScope,
                   let resolved = SelectionContextBridge.resolvedQuestion(rawPayload: "", with: activeContext) {
                    next = .question(resolved)
                }
            case .question(let payload):
                if !inDirectoryScope,
                   let resolved = SelectionContextBridge.resolvedQuestion(rawPayload: payload, with: activeContext) {
                    next = .question(resolved)
                }
            case .missingArgument(let commandID) where commandID != "img" && commandID != "qa":
                if !inDirectoryScope,
                   let entry = catalog.entries.first(where: { $0.commandID == commandID }),
                   let payload = SelectionContextBridge.resolvedWebPayload("", with: activeContext) {
                    next = catalog.resolve("\(entry.keyword) \(payload)")
                }
            default:
                break
            }
        }

        return Resolution(
            command: next,
            translationCommand: next == .translation ? translationCommand : nil,
            preservesDirectoryScope: preservesScope
        )
    }

    // MARK: - Progressive Zero-Prefix Natural-Language Question Detection

    private static let englishQuestionStarters: [String] = [
        "what ", "how ", "why ", "when ", "where ", "who ", "which ",
        "explain ", "summarize ", "summarise ", "compare ", "write ",
        "can you ", "could you ", "please ", "help me "
    ]

    private static let chineseQuestionStarters: [String] = [
        "什么是", "怎么", "如何", "为什么", "帮我", "总结", "解释", "对比", "请问", "能不能", "可以帮"
    ]

    /// Returns `true` when bare search input looks like a natural-language question that could
    /// benefit from a progressive `↵ Ask Local AI` suggestion row when lexical hits are sparse.
    /// Never matches file paths, structured filter queries, or single short keywords.
    static func looksLikeNaturalQuestion(_ raw: String) -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 4, trimmed.utf8.count <= 1_024 else { return false }
        if trimmed.hasPrefix("/") || trimmed.hasPrefix("~/") || trimmed == "?" || trimmed == "？" {
            return false
        }
        // Structured filters belong strictly to file search.
        if LauncherFileQuery(trimmed).isFiltered {
            return false
        }
        if trimmed.hasSuffix("?") || trimmed.hasSuffix("？") {
            let body = trimmed.dropLast().trimmingCharacters(in: .whitespacesAndNewlines)
            return body.count >= 3
        }
        let lower = trimmed.lowercased()
        if englishQuestionStarters.contains(where: { lower.hasPrefix($0) }) {
            return trimmed.split(whereSeparator: \.isWhitespace).count >= 2
        }
        if chineseQuestionStarters.contains(where: { trimmed.hasPrefix($0) }) {
            return trimmed.count >= 4
        }
        return false
    }
}
