import Foundation

public enum LumenCommandResolution: Equatable, Sendable {
    case search
    /// Invoke the existing translation parser using the unchanged original string.
    case translation
    case discovery
    case missingArgument(commandID: String)
    case argumentTooLong(commandID: String, maximumUTF8Bytes: Int)
    case question(String)
    case image(String)
    case clipboard(String)
    case window(String)
    case browserTabs(String)
    case web(commandID: String, title: String, url: URL)
}

public struct LumenHTTPSQueryLink: Sendable {
    public let commandID: String
    public let keyword: String
    public let title: String
    private let baseURL: URL
    private let queryKey: String
    private let fixedQueryItems: [URLQueryItem]

    /// The configured base must be an HTTPS origin/path, with no credentials, query, or fragment.
    public init?(commandID: String, keyword: String, title: String, baseURL: URL, queryKey: String, fixedQueryItems: [URLQueryItem] = []) {
        let ascii = Set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-".utf8)
        guard !commandID.isEmpty, !title.isEmpty, !keyword.isEmpty, keyword.utf8.count <= 24,
              keyword.utf8.allSatisfy({ ascii.contains($0) }),
              keyword.utf8.first.map({ (65...90).contains($0) || (97...122).contains($0) }) == true,
              !queryKey.isEmpty, queryKey.utf8.count <= 64,
              queryKey.utf8.allSatisfy({ ascii.contains($0) || $0 == 95 }),
              let parts = URLComponents(url: baseURL, resolvingAgainstBaseURL: false),
              parts.scheme?.lowercased() == "https", let host = parts.host, !host.isEmpty,
              parts.user == nil, parts.password == nil,
              parts.query == nil, parts.fragment == nil,
              parts.port == nil || parts.port == 443,
              !fixedQueryItems.contains(where: { $0.name == queryKey }) else { return nil }
        self.commandID = commandID
        self.keyword = keyword.lowercased()
        self.title = title
        self.baseURL = baseURL
        self.queryKey = queryKey
        self.fixedQueryItems = fixedQueryItems
    }

    public func url(for query: String) -> URL? {
        guard !query.isEmpty, query.utf8.count <= LumenCommandCatalog.maximumURLArgumentBytes,
              var parts = URLComponents(url: baseURL, resolvingAgainstBaseURL: false) else { return nil }
        // Encode '+' as %2B: HTML form-style decoders otherwise treat it as a space.
        // Construct a single query field; arbitrary text cannot become a second parameter.
        let unreserved = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
        guard let escaped = query.addingPercentEncoding(withAllowedCharacters: unreserved) else { return nil }
        parts.queryItems = fixedQueryItems.isEmpty ? nil : fixedQueryItems
        let prefix = parts.percentEncodedQuery.map { $0 + "&" } ?? ""
        parts.percentEncodedQuery = prefix + queryKey + "=" + escaped
        return parts.url
    }

    public var destinationHost: String { baseURL.host ?? "" }
}

public struct LumenCommandCatalog: Sendable {
    /// 5 workflow categories displayed in the `?` Command Palette (`#169`).
    public enum PaletteCategory: String, CaseIterable, Equatable, Sendable {
        case searchPreview = "search_preview"
        case windowTiling = "window_tiling"
        case clipboardSnippets = "clipboard_snippets"
        case localAI = "local_ai"
        case tabsScripts = "tabs_scripts"

        public var titleKey: String {
            switch self {
            case .searchPreview: return "palette.cat.search_preview"
            case .windowTiling: return "palette.cat.window_tiling"
            case .clipboardSnippets: return "palette.cat.clipboard_snippets"
            case .localAI: return "palette.cat.local_ai"
            case .tabsScripts: return "palette.cat.tabs_scripts"
            }
        }

        public var symbolName: String {
            switch self {
            case .searchPreview: return "magnifyingglass"
            case .windowTiling: return "rectangle.split.2x1"
            case .clipboardSnippets: return "clipboard"
            case .localAI: return "sparkles"
            case .tabsScripts: return "safari"
            }
        }
    }

    public struct Entry: Equatable, Sendable {
        public let keyword: String
        public let title: String
        public let commandID: String
        public let destinationHost: String?
        public let isFilter: Bool
        public let exampleHint: String?
        public let exampleHintZh: String?
        public let category: PaletteCategory
        private let customFillText: String?

        public init(
            keyword: String,
            title: String,
            commandID: String,
            destinationHost: String?,
            isFilter: Bool = false,
            exampleHint: String? = nil,
            exampleHintZh: String? = nil,
            category: PaletteCategory = .tabsScripts,
            customFillText: String? = nil
        ) {
            self.keyword = keyword
            self.title = title
            self.commandID = commandID
            self.destinationHost = destinationHost
            self.isFilter = isFilter
            self.exampleHint = exampleHint
            self.exampleHintZh = exampleHintZh
            self.category = category
            self.customFillText = customFillText
        }

        /// Commands append a trailing space; filter prefixes stay flush so `QueryFilterHints` opens immediately.
        public var fillText: String {
            if let customFillText { return customFillText }
            return isFilter ? keyword : keyword + " "
        }

        public func localizedExample(chinese: Bool) -> String? {
            if chinese, let exampleHintZh { return exampleHintZh }
            return exampleHint ?? exampleHintZh
        }
    }

    public static let filterDiscoveryEntries: [Entry] = [
        .init(
            keyword: "s:",
            title: "Filter by Size",
            commandID: "filter:size",
            destinationHost: nil,
            isFilter: true,
            exampleHint: "s:>10mb · s:<1mb → Size filter",
            exampleHintZh: "s:>10mb · s:<1mb → 按大小筛选",
            category: .searchPreview
        ),
        .init(
            keyword: "m:",
            title: "Filter by Modified Date",
            commandID: "filter:modified",
            destinationHost: nil,
            isFilter: true,
            exampleHint: "m:today · m:7d → Modified date",
            exampleHintZh: "m:today · m:7d → 按修改时间",
            category: .searchPreview
        ),
        .init(
            keyword: "kind:",
            title: "Filter by File Kind",
            commandID: "filter:kind",
            destinationHost: nil,
            isFilter: true,
            exampleHint: "kind:doc · kind:code → File kind",
            exampleHintZh: "kind:doc · kind:code → 按文件类型",
            category: .searchPreview
        ),
        .init(
            keyword: "ext:",
            title: "Filter by Extension",
            commandID: "filter:ext",
            destinationHost: nil,
            isFilter: true,
            exampleHint: "ext:pdf · ext:xlsx → Extension",
            exampleHintZh: "ext:pdf · ext:xlsx → 按扩展名",
            category: .searchPreview
        ),
    ]

    public static let windowPaletteEntries: [Entry] = [
        .init(
            keyword: "win",
            title: "Window Management",
            commandID: "window",
            destinationHost: nil,
            exampleHint: "win 21 → 2:1 split · win left → Left half",
            exampleHintZh: "win 21 → 2:1 分屏 · win left → 左半屏",
            category: .windowTiling
        ),
        .init(
            keyword: "win 21",
            title: "2:1 Split Ratio",
            commandID: "window:ratio21",
            destinationHost: nil,
            exampleHint: "win 21 → 2:1 split (67% / 33%)",
            exampleHintZh: "win 21 → 2:1 比例分屏",
            category: .windowTiling,
            customFillText: "win 21"
        ),
        .init(
            keyword: "win swap",
            title: "Swap Two Windows",
            commandID: "window:swap",
            destinationHost: nil,
            exampleHint: "win swap → Swap two tiled windows",
            exampleHintZh: "win swap → 互换双窗",
            category: .windowTiling,
            customFillText: "win swap"
        ),
        .init(
            keyword: "win rotate",
            title: "Rotate Tiled Windows",
            commandID: "window:rotate",
            destinationHost: nil,
            exampleHint: "win rotate → Rotate 2–4 windows",
            exampleHintZh: "win rotate → 顺时针轮换窗口",
            category: .windowTiling,
            customFillText: "win rotate"
        ),
    ]

    public static let maximumURLArgumentBytes = 2_048
    public static let maximumQuestionBytes = 16_384
    private static let reservedVerbs: Set<String> = [
        "ai", "qa", "tr", "translate", "img", "cb", "clip", "win", "tab",
    ]
    private static let defaultLinks = builtInLinks([
        ("google", "g", "Search Google", "https://www.google.com/search", "q"),
    ])
    private static let optionalLinksZH = optionalBuiltInLinks(chinese: true)
    private static let optionalLinksEN = optionalBuiltInLinks(chinese: false)
    private let links: [String: LumenHTTPSQueryLink]

    private static func optionalBuiltInLinks(chinese: Bool) -> [LumenHTTPSQueryLink] {
        builtInLinks([
            ("github", "gh", "Search GitHub", "https://github.com/search", "q"),
            ("wikipedia", "wiki", "Search Wikipedia",
             chinese ? "https://zh.wikipedia.org/w/index.php" : "https://en.wikipedia.org/w/index.php", "search"),
            ("maps", "map", "Search Maps", "https://www.google.com/maps/search/", "query"),
        ])
    }

    static func isBuiltInAlias(_ alias: String, includeOptionalLinks: Bool) -> Bool {
        reservedVerbs.contains(alias) || defaultLinks.contains { $0.keyword == alias }
            || (includeOptionalLinks && optionalLinksZH.contains { $0.keyword == alias })
    }

    public static func fallbackLinks(includeOptionalLinks: Bool, chinese: Bool) -> [LumenHTTPSQueryLink] {
        let optionals = includeOptionalLinks ? (chinese ? optionalLinksZH : optionalLinksEN) : []
        return defaultLinks + optionals
    }

    /// Built-in verbs and Google stay reserved. Saved links take precedence over
    /// opt-in built-ins so enabling those searches cannot redirect an existing alias.
    public init(includeOptionalLinks: Bool = false, additionalLinks: [LumenHTTPSQueryLink] = [], chinese: Bool = true) {
        var table: [String: LumenHTTPSQueryLink] = [:]
        var usedIDs = Set(["qa", "translate", "discover", "img", "clipboard", "window", "tab"])
        let optionals = includeOptionalLinks ? (chinese ? Self.optionalLinksZH : Self.optionalLinksEN) : []
        for link in Self.defaultLinks + additionalLinks + optionals {
            guard !Self.reservedVerbs.contains(link.keyword), table[link.keyword] == nil,
                  usedIDs.insert(link.commandID).inserted else { continue }
            table[link.keyword] = link
        }
        links = table
    }

    public var entries: [Entry] {
        [
            .init(keyword: "?", title: "Browse Commands", commandID: "discover", destinationHost: nil, category: .searchPreview),
            .init(
                keyword: "ai",
                title: "AI Assistant",
                commandID: "qa",
                destinationHost: nil,
                exampleHint: "ai summarize folder → Local AI",
                exampleHintZh: "ai 总结目录要点 → 本地 AI 助手",
                category: .localAI
            ),
            .init(
                keyword: "tr",
                title: "Translate",
                commandID: "translate",
                destinationHost: nil,
                exampleHint: "tr Hello → Instant translation",
                exampleHintZh: "tr Hello → 即时多语翻译",
                category: .localAI
            ),
            .init(
                keyword: "img",
                title: "Search Images",
                commandID: "img",
                destinationHost: nil,
                exampleHint: "img deer → Offline image search",
                exampleHintZh: "img 鹿 → 离线搜图",
                category: .localAI
            ),
            .init(
                keyword: "cb",
                title: "Clipboard History",
                commandID: "clipboard",
                destinationHost: nil,
                exampleHint: "cb invoice → History & offline OCR",
                exampleHintZh: "cb 发票 → 剪贴板与离线 OCR",
                category: .clipboardSnippets
            ),
            .init(
                keyword: "win",
                title: "Window Management",
                commandID: "window",
                destinationHost: nil,
                exampleHint: "win 21 → 2:1 split · win swap → Swap",
                exampleHintZh: "win 21 → 2:1 分屏 · win swap → 互换双窗",
                category: .windowTiling
            ),
            .init(
                keyword: "tab",
                title: "Open Browser Tabs",
                commandID: "tab",
                destinationHost: nil,
                exampleHint: "tab github → Switch browser tab",
                exampleHintZh: "tab github → 切换浏览器标签页",
                category: .tabsScripts
            ),
        ]
        + links.values.sorted { $0.keyword < $1.keyword }.map {
            Entry(
                keyword: $0.keyword,
                title: $0.title,
                commandID: $0.commandID,
                destinationHost: $0.destinationHost,
                exampleHint: "\($0.keyword) rust → \($0.destinationHost)",
                exampleHintZh: "\($0.keyword) rust → \($0.destinationHost)",
                category: .tabsScripts
            )
        }
    }

    /// Categorized entries for the `?` Command Palette across all 5 workflow groups (`#169`).
    public var paletteEntries: [Entry] {
        let searchGroup = Self.filterDiscoveryEntries
        let windowGroup = Self.windowPaletteEntries
        let clipboardGroup = entries.filter { $0.commandID == "clipboard" }
        let aiGroup = entries.filter { ["qa", "img", "translate"].contains($0.commandID) }
        let tabsAndLinksGroup = entries.filter { $0.category == .tabsScripts && $0.commandID != "discover" }
        return searchGroup + windowGroup + clipboardGroup + aiGroup + tabsAndLinksGroup
    }

    public func resolve(_ input: String, isExistingTranslation: (String) -> Bool = { _ in false }) -> LumenCommandResolution {
        // Pass raw input to the active 0.3.2 translator; no clone of its multilingual parsing.
        if isExistingTranslation(input) { return .translation }
        if input == "?" || input == "？" { return .discovery }

        let delimiter = input.firstIndex(where: { $0 == " " || $0 == "\t" })
        let token = input[..<(delimiter ?? input.endIndex)]
        guard !token.isEmpty else { return .search }

        // Support Chinese browser-tab prefix `标签页` / `标签页 <query>`.
        if token == "标签页" {
            guard let delimiter else { return .browserTabs("") }
            let payload = input[input.index(after: delimiter)...].trimmingCharacters(in: .whitespacesAndNewlines)
            return .browserTabs(payload)
        }

        // Bare qa/g are still searchable filenames. Except for cb/clip/win/tab, a command
        // starts at the first character and requires a space/tab. Newlines are payload only.
        guard token.utf8.count <= (delimiter == nil ? 4 : 24),
              token.utf8.allSatisfy({ $0 < 128 }) else { return .search }
        let keyword = token.lowercased()
        let isClipboard = keyword == "cb" || keyword == "clip"
        guard let delimiter else {
            if isClipboard { return .clipboard("") }
            if keyword == "win" { return .window("") }
            if keyword == "tab" { return .browserTabs("") }
            return .search
        }
        let payload = input[input.index(after: delimiter)...].trimmingCharacters(in: .whitespacesAndNewlines)
        if isClipboard { return .clipboard(payload) }
        if keyword == "win" { return .window(payload) }
        if keyword == "tab" { return .browserTabs(payload) }
        if keyword == "img" {
            if payload.isEmpty { return .missingArgument(commandID: "img") }
            if payload.utf8.count > 8192 { return .argumentTooLong(commandID: "img", maximumUTF8Bytes: 8192) }
            return .image(payload)
        }
        if keyword == "ai" || keyword == "qa" {
            if payload.isEmpty { return .missingArgument(commandID: "qa") }
            if payload.utf8.count > Self.maximumQuestionBytes {
                return .argumentTooLong(commandID: "qa", maximumUTF8Bytes: Self.maximumQuestionBytes)
            }
            return .question(payload)
        }
        guard let link = links[keyword] else { return .search }
        if payload.isEmpty { return .missingArgument(commandID: link.commandID) }
        guard let url = link.url(for: payload) else {
            return .argumentTooLong(commandID: link.commandID, maximumUTF8Bytes: Self.maximumURLArgumentBytes)
        }
        return .web(commandID: link.commandID, title: link.title, url: url)
    }

    private static func builtInLinks(_ definitions: [(String, String, String, String, String)]) -> [LumenHTTPSQueryLink] {
        definitions.compactMap { id, verb, title, base, key in
            guard let url = URL(string: base) else { return nil }
            let fixed = id == "maps" ? [URLQueryItem(name: "api", value: "1")] : []
            return .init(commandID: id, keyword: verb, title: title, baseURL: url, queryKey: key, fixedQueryItems: fixed)
        }
    }
}
