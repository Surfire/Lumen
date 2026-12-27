import AppKit
import ApplicationServices
import Carbon
import Combine
import Foundation

/// Snapshot of a single open browser tab matching `lumen_domain::browser_tabs::BrowserTab`.
struct BrowserTabItem: Codable, Identifiable, Equatable, Hashable, Sendable {
    let browser: String
    let window_index: UInt32
    let tab_index: UInt32
    let title: String
    let url: String
    let active: Bool

    var id: String {
        "\(browser):\(window_index):\(tab_index):\(url)"
    }

    var domain: String {
        guard let comps = URLComponents(string: url),
              let host = comps.host?.lowercased(), !host.isEmpty else {
            return ""
        }
        return host.hasPrefix("www.") && host.count > 4 ? String(host.dropFirst(4)) : host
    }

    var displayTitle: String {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty { return trimmed }
        return domain.isEmpty ? url : domain
    }
}

/// Scored browser tab returned by `lumen_rank_browser_tabs_json`.
struct ScoredBrowserTabItem: Codable, Equatable, Sendable {
    let tab: BrowserTabItem
    let score: Int32
}

/// macOS AppleEvents / TCC Automation permission status.
enum AutomationPermissionStatus: Equatable, Sendable {
    case granted
    case requiresConsent
    case denied
    case unavailable
}

/// Supported zero-extension macOS browsers (`#167`).
enum SupportedMacBrowser: String, CaseIterable, Sendable {
    case safari = "Safari"
    case chrome = "Google Chrome"
    case edge = "Microsoft Edge"
    case arc = "Arc"
    case brave = "Brave Browser"
    case vivaldi = "Vivaldi"

    var bundleIdentifier: String {
        switch self {
        case .safari: return "com.apple.Safari"
        case .chrome: return "com.google.Chrome"
        case .edge: return "com.microsoft.edgemac"
        case .arc: return "company.thebrowser.Browser"
        case .brave: return "com.brave.Browser"
        case .vivaldi: return "com.vivaldi.Vivaldi"
        }
    }

    var shortName: String {
        switch self {
        case .safari: return "Safari"
        case .chrome: return "Chrome"
        case .edge: return "Edge"
        case .arc: return "Arc"
        case .brave: return "Brave"
        case .vivaldi: return "Vivaldi"
        }
    }

    static func fromDisplayName(_ raw: String) -> SupportedMacBrowser? {
        let lower = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        switch lower {
        case "safari": return .safari
        case "chrome", "google chrome": return .chrome
        case "edge", "microsoft edge": return .edge
        case "arc": return .arc
        case "brave", "brave browser": return .brave
        case "vivaldi": return .vivaldi
        default: return nil
        }
    }
}

/// Zero-extension macOS Browser Tab search & low-weight main-search blending service (`#167`).
/// Never persists tabs to disk and strictly suppresses TCC Automation popups during ambient main search.
@MainActor
final class BrowserTabService: ObservableObject {
    static let blendEnabledDefaultsKey = "lumen.browserTabsBlendEnabled"
    static let automationPrivacyURL = URL(
        string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation"
    )!
    nonisolated static let cacheTTL: Duration = .seconds(5)
    nonisolated static let perBrowserTimeout: Duration = .milliseconds(1500)

    typealias PermissionChecker = @Sendable (_ bundleID: String, _ askUserIfNeeded: Bool) -> AutomationPermissionStatus
    typealias RunningBrowsersProvider = @Sendable () -> [SupportedMacBrowser]
    typealias BrowserTabsFetcher = @Sendable (_ browser: SupportedMacBrowser) -> [BrowserTabItem]

    @Published private(set) var cachedTabs: [BrowserTabItem] = []
    @Published private(set) var permissionDenied: Bool = false
    @Published private(set) var isRefreshing: Bool = false

    private var cachedAt: ContinuousClock.Instant?
    private var cachedWasExplicit: Bool = false
    private var refreshTask: Task<Void, Never>?
    private var generation: UInt64 = 0

    private let permissionChecker: PermissionChecker
    private let runningBrowsersProvider: RunningBrowsersProvider
    private let tabsFetcher: BrowserTabsFetcher

    init(
        permissionChecker: PermissionChecker? = nil,
        runningBrowsersProvider: RunningBrowsersProvider? = nil,
        tabsFetcher: BrowserTabsFetcher? = nil
    ) {
        self.permissionChecker = permissionChecker ?? { bundleID, askUser in
            BrowserTabService.systemAutomationPermission(bundleID: bundleID, askUserIfNeeded: askUser)
        }
        self.runningBrowsersProvider = runningBrowsersProvider ?? {
            BrowserTabService.liveRunningBrowsers()
        }
        self.tabsFetcher = tabsFetcher ?? { browser in
            BrowserTabService.fetchTabsViaOSAScript(for: browser)
        }
    }

    static func defaultBlendEnabled(in defaults: UserDefaults?) -> Bool {
        defaults?.object(forKey: blendEnabledDefaultsKey) as? Bool ?? true
    }

    // MARK: - Zero-Popup TCC Permission Gate

    nonisolated static func systemAutomationPermission(
        bundleID: String,
        askUserIfNeeded: Bool
    ) -> AutomationPermissionStatus {
        let descriptor = NSAppleEventDescriptor(bundleIdentifier: bundleID)
        let status = AEDeterminePermissionToAutomateTarget(
            descriptor.aeDesc,
            AEEventClass(typeWildCard),
            AEEventID(typeWildCard),
            askUserIfNeeded
        )
        switch Int(status) {
        case Int(noErr):
            return .granted
        case -1744: // errAEEventWouldRequireUserConsent
            return .requiresConsent
        case Int(errAEEventNotPermitted): // -1743
            return .denied
        case Int(procNotFound): // -600
            return .unavailable
        default:
            return .unavailable
        }
    }

    /// Pure off-main-thread collection logic enforcing the zero-popup ambient privacy guardrail:
    /// - When `askUserIfNeeded == false` (ambient main-search blending), ONLY `.granted` browsers
    ///   are queried; `.requiresConsent` and `.denied` browsers are silently skipped with zero popups.
    /// - When `askUserIfNeeded == true` (explicit `tab` / `标签页` prefix), queries running browsers
    ///   after `permissionChecker(bundleID, true)` grants access, recording `anyDenied` if refused.
    nonisolated static func collectTabsSnapshot(
        askUserIfNeeded: Bool,
        runningBrowsers: [SupportedMacBrowser],
        permissionChecker: PermissionChecker,
        tabsFetcher: BrowserTabsFetcher
    ) -> (tabs: [BrowserTabItem], anyDenied: Bool) {
        guard !runningBrowsers.isEmpty else { return ([], false) }
        var collected: [BrowserTabItem] = []
        var anyDenied = false
        for browser in runningBrowsers {
            if Task.isCancelled { break }
            let status = permissionChecker(browser.bundleIdentifier, askUserIfNeeded)
            switch status {
            case .granted:
                let items = tabsFetcher(browser).filter {
                    !Self.isPrivateWindowTitle($0.title) && !Self.isPrivateWindowTitle($0.browser)
                }
                collected.append(contentsOf: items)
            case .denied:
                if askUserIfNeeded {
                    anyDenied = true
                }
            case .requiresConsent, .unavailable:
                // Ambient blending (`askUserIfNeeded == false`) MUST silently skip without prompting.
                break
            }
        }
        return (collected, anyDenied)
    }

    // MARK: - Snapshot Cache Lifecycle (5s In-Memory Only, Never Persisted)

    func invalidateCache() {
        cachedAt = nil
        cachedWasExplicit = false
    }

    func clearTransientSnapshot() {
        refreshTask?.cancel()
        refreshTask = nil
        isRefreshing = false
    }

    private func isCacheFresh(requireExplicit: Bool) -> Bool {
        guard let cachedAt else { return false }
        if requireExplicit && !cachedWasExplicit { return false }
        return cachedAt.duration(to: .now) < Self.cacheTTL
    }

    /// Ambient refresh for main-search low-weight blending (`askUserIfNeeded = false`, zero TCC popups).
    func refreshAmbientIfNeeded(onUpdated: (@MainActor () -> Void)? = nil) {
        if isCacheFresh(requireExplicit: false) { return }
        if refreshTask != nil { return }
        startRefresh(askUserIfNeeded: false, onUpdated: onUpdated)
    }

    /// Explicit refresh when user enters `tab` / `标签页` prefix (`askUserIfNeeded = true`).
    func refreshExplicitIfNeeded(force: Bool = false, onUpdated: (@MainActor () -> Void)? = nil) {
        if !force && isCacheFresh(requireExplicit: true) { return }
        refreshTask?.cancel()
        startRefresh(askUserIfNeeded: true, onUpdated: onUpdated)
    }

    private func startRefresh(askUserIfNeeded: Bool, onUpdated: (@MainActor () -> Void)?) {
        generation &+= 1
        let myGen = generation
        let checker = permissionChecker
        let browsersProvider = runningBrowsersProvider
        let fetcher = tabsFetcher
        isRefreshing = true
        refreshTask = Task { [weak self] in
            let outcome = await Task.detached(priority: .utility) {
                let running = browsersProvider()
                return Self.collectTabsSnapshot(
                    askUserIfNeeded: askUserIfNeeded,
                    runningBrowsers: running,
                    permissionChecker: checker,
                    tabsFetcher: fetcher
                )
            }.value
            guard !Task.isCancelled, let self, self.generation == myGen else { return }
            self.refreshTask = nil
            self.isRefreshing = false
            self.cachedAt = .now
            if askUserIfNeeded {
                self.cachedWasExplicit = true
                if self.permissionDenied != outcome.anyDenied {
                    self.permissionDenied = outcome.anyDenied
                }
            }
            if self.cachedTabs != outcome.tabs {
                self.cachedTabs = outcome.tabs
            }
            onUpdated?()
        }
    }

    // MARK: - Shared Rust C FFI Ranking & Markdown Link Formatting

    func rankedExplicitTabs(query: String, maxResults: Int = 40) -> [ScoredBrowserTabItem] {
        Self.rankTabs(cachedTabs, query: query, maxResults: maxResults, mainSearchBlend: false)
    }

    func blendedMainSearchTabs(query: String) -> [ScoredBrowserTabItem] {
        Self.rankTabs(cachedTabs, query: query, maxResults: 2, mainSearchBlend: true)
    }

    nonisolated static func rankTabs(
        _ tabs: [BrowserTabItem],
        query: String,
        maxResults: Int,
        mainSearchBlend: Bool
    ) -> [ScoredBrowserTabItem] {
        guard maxResults > 0, !tabs.isEmpty,
              var tabsBytes = try? JSONEncoder().encode(tabs) else {
            return []
        }
        tabsBytes.append(0)
        return tabsBytes.withUnsafeBytes { tabsBuf in
            guard let tabsBase = tabsBuf.bindMemory(to: CChar.self).baseAddress else { return [] }
            return query.withCString { queryPtr in
                guard let replyPtr = lumen_rank_browser_tabs_json(
                    tabsBase,
                    queryPtr,
                    maxResults,
                    mainSearchBlend
                ) else {
                    return []
                }
                defer { lumen_string_free(replyPtr) }
                let data = Data(bytesNoCopy: replyPtr, count: strlen(replyPtr), deallocator: .none)
                return (try? JSONDecoder().decode([ScoredBrowserTabItem].self, from: data)) ?? []
            }
        }
    }

    /// Formats `[title](url)` matching `lumen_domain::browser_tabs::format_markdown_link`.
    nonisolated static func formatMarkdownLink(title: String, url: String) -> String {
        var cleanURL = ""
        cleanURL.reserveCapacity(url.count + 8)
        for scalar in url.trimmingCharacters(in: .whitespacesAndNewlines).unicodeScalars {
            if CharacterSet.controlCharacters.contains(scalar) { continue }
            switch scalar.value {
            case 0x28: cleanURL.append("%28") // '('
            case 0x29: cleanURL.append("%29") // ')'
            case 0x20: cleanURL.append("%20") // ' '
            default: cleanURL.unicodeScalars.append(scalar)
            }
        }
        let normalizedTitle = title
            .split(whereSeparator: \.isWhitespace)
            .map(String.init)
            .joined(separator: " ")
        let rawLabel = normalizedTitle.isEmpty
            ? (cleanURL.isEmpty ? "Link" : cleanURL)
            : normalizedTitle
        var escapedTitle = ""
        escapedTitle.reserveCapacity(rawLabel.count + 4)
        for ch in rawLabel {
            if ch == "[" {
                escapedTitle.append("\\[")
            } else if ch == "]" {
                escapedTitle.append("\\]")
            } else {
                escapedTitle.append(ch)
            }
        }
        return "[\(escapedTitle)](\(cleanURL))"
    }

    nonisolated static func isPrivateWindowTitle(_ title: String) -> Bool {
        let lower = title.lowercased()
        return lower.contains("incognito")
            || lower.contains("inprivate")
            || lower.contains("private browsing")
            || lower.contains("private window")
            || lower.contains("无痕")
            || lower.contains("無痕")
            || lower.contains("隐私")
            || lower.contains("隱私")
            || lower.contains("隐身")
            || lower.contains("隱身")
    }

    // MARK: - Live macOS Browser Enumeration & Tab Actions

    nonisolated static func liveRunningBrowsers() -> [SupportedMacBrowser] {
        let runningIDs: Set<String> = MainActor.assumeIsolatedIfMainThread {
            Set(
                NSWorkspace.shared.runningApplications
                    .filter { !$0.isTerminated }
                    .compactMap(\.bundleIdentifier)
            )
        }
        return SupportedMacBrowser.allCases.filter { runningIDs.contains($0.bundleIdentifier) }
    }

    func activateTab(_ tab: BrowserTabItem) async -> Bool {
        guard let browser = SupportedMacBrowser.fromDisplayName(tab.browser),
              (1...9999).contains(tab.window_index),
              (1...9999).contains(tab.tab_index) else {
            return false
        }
        let script = Self.activateScript(for: browser, windowIndex: tab.window_index, tabIndex: tab.tab_index)
        let ok = await Task.detached(priority: .userInitiated) {
            Self.runOSAScript(script, timeout: Self.perBrowserTimeout) != nil
        }.value
        if ok {
            invalidateCache()
        }
        return ok
    }

    func closeTab(_ tab: BrowserTabItem) async -> Bool {
        guard let browser = SupportedMacBrowser.fromDisplayName(tab.browser),
              (1...9999).contains(tab.window_index),
              (1...9999).contains(tab.tab_index) else {
            return false
        }
        let script = Self.closeScript(for: browser, windowIndex: tab.window_index, tabIndex: tab.tab_index)
        let ok = await Task.detached(priority: .userInitiated) {
            Self.runOSAScript(script, timeout: Self.perBrowserTimeout) != nil
        }.value
        if ok {
            cachedTabs.removeAll { $0.id == tab.id }
            invalidateCache()
        }
        return ok
    }

    // MARK: - Bounded 1.5s AppleScript / osascript Execution (Fixed Integer Indices Only)

    nonisolated static func fetchTabsViaOSAScript(for browser: SupportedMacBrowser) -> [BrowserTabItem] {
        let script = listTabsScript(for: browser)
        guard let output = runOSAScript(script, timeout: perBrowserTimeout), !output.isEmpty else {
            return []
        }
        return parseTabLines(output, browserName: browser.shortName)
    }

    nonisolated static func parseTabLines(_ output: String, browserName: String) -> [BrowserTabItem] {
        var results: [BrowserTabItem] = []
        for rawLine in output.split(whereSeparator: \.isNewline) {
            let parts = rawLine.split(separator: "\t", omittingEmptySubsequences: false)
            guard parts.count >= 5,
                  let winIdx = UInt32(parts[0]),
                  let tabIdx = UInt32(parts[1]) else {
                continue
            }
            let isActive = parts[2] == "1" || parts[2].lowercased() == "true"
            let url = String(parts[3]).trimmingCharacters(in: .whitespacesAndNewlines)
            let title = parts[4...].joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !url.isEmpty || !title.isEmpty else { continue }
            if isPrivateWindowTitle(title) { continue }
            results.append(BrowserTabItem(
                browser: browserName,
                window_index: winIdx,
                tab_index: tabIdx,
                title: title,
                url: url,
                active: isActive
            ))
        }
        return results
    }

    nonisolated private static func listTabsScript(for browser: SupportedMacBrowser) -> String {
        let bundleID = browser.bundleIdentifier
        switch browser {
        case .safari:
            return """
            set outLines to {}
            tell application id "\(bundleID)"
                set winCount to count of windows
                repeat with wIdx from 1 to winCount
                    try
                        set w to window wIdx
                        set wName to (name of w) as text
                        if wName does not contain "Private" and wName does not contain "无痕" and wName does not contain "隐私" then
                            set activeIdx to 0
                            try
                                set activeIdx to index of current tab of w
                            end try
                            set tabNames to name of tabs of w
                            set tabURLs to URL of tabs of w
                            set tCount to count of tabNames
                            repeat with tIdx from 1 to tCount
                                set tTitle to (item tIdx of tabNames) as text
                                set tURL to ""
                                try
                                    set rawURL to item tIdx of tabURLs
                                    if rawURL is not missing value then set tURL to rawURL as text
                                end try
                                set actFlag to "0"
                                if tIdx is activeIdx then set actFlag to "1"
                                set end of outLines to (wIdx as text) & tab & (tIdx as text) & tab & actFlag & tab & tURL & tab & tTitle
                            end repeat
                        end if
                    end try
                end repeat
            end tell
            set AppleScript's text item delimiters to linefeed
            return outLines as text
            """
        case .arc:
            return """
            set outLines to {}
            tell application id "\(bundleID)"
                set winCount to count of windows
                repeat with wIdx from 1 to winCount
                    try
                        set w to window wIdx
                        set isPrivate to false
                        try
                            set wMode to (mode of w) as text
                            if wMode is "incognito" or wMode contains "private" then set isPrivate to true
                        end try
                        if not isPrivate then
                            set activeID to ""
                            try
                                set activeID to (id of active tab of w) as text
                            end try
                            set tabIDs to id of tabs of w
                            set tabTitles to title of tabs of w
                            set tabURLs to URL of tabs of w
                            set tCount to count of tabTitles
                            repeat with tIdx from 1 to tCount
                                set tTitle to (item tIdx of tabTitles) as text
                                set tURL to (item tIdx of tabURLs) as text
                                set actFlag to "0"
                                if ((item tIdx of tabIDs) as text) is activeID then set actFlag to "1"
                                set end of outLines to (wIdx as text) & tab & (tIdx as text) & tab & actFlag & tab & tURL & tab & tTitle
                            end repeat
                        end if
                    end try
                end repeat
            end tell
            set AppleScript's text item delimiters to linefeed
            return outLines as text
            """
        case .chrome, .edge, .brave, .vivaldi:
            return """
            set outLines to {}
            tell application id "\(bundleID)"
                set winCount to count of windows
                repeat with wIdx from 1 to winCount
                    try
                        set w to window wIdx
                        set isPrivate to false
                        try
                            set wMode to (mode of w) as text
                            if wMode is not "normal" then set isPrivate to true
                        end try
                        if not isPrivate then
                            set activeIdx to 0
                            try
                                set activeIdx to active tab index of w
                            end try
                            set tabTitles to title of tabs of w
                            set tabURLs to URL of tabs of w
                            set tCount to count of tabTitles
                            repeat with tIdx from 1 to tCount
                                set tTitle to (item tIdx of tabTitles) as text
                                set tURL to (item tIdx of tabURLs) as text
                                set actFlag to "0"
                                if tIdx is activeIdx then set actFlag to "1"
                                set end of outLines to (wIdx as text) & tab & (tIdx as text) & tab & actFlag & tab & tURL & tab & tTitle
                            end repeat
                        end if
                    end try
                end repeat
            end tell
            set AppleScript's text item delimiters to linefeed
            return outLines as text
            """
        }
    }

    nonisolated private static func activateScript(
        for browser: SupportedMacBrowser,
        windowIndex: UInt32,
        tabIndex: UInt32
    ) -> String {
        let bundleID = browser.bundleIdentifier
        switch browser {
        case .safari:
            return """
            tell application id "\(bundleID)"
                set current tab of window \(windowIndex) to tab \(tabIndex) of window \(windowIndex)
                set index of window \(windowIndex) to 1
                activate
            end tell
            """
        case .arc:
            return """
            tell application id "\(bundleID)"
                tell window \(windowIndex) to tell tab \(tabIndex) to select
                activate
            end tell
            """
        case .chrome, .edge, .brave, .vivaldi:
            return """
            tell application id "\(bundleID)"
                set active tab index of window \(windowIndex) to \(tabIndex)
                set index of window \(windowIndex) to 1
                activate
            end tell
            """
        }
    }

    nonisolated private static func closeScript(
        for browser: SupportedMacBrowser,
        windowIndex: UInt32,
        tabIndex: UInt32
    ) -> String {
        let bundleID = browser.bundleIdentifier
        switch browser {
        case .arc:
            return """
            tell application id "\(bundleID)"
                tell window \(windowIndex) to tell tab \(tabIndex) to close
            end tell
            """
        case .safari, .chrome, .edge, .brave, .vivaldi:
            return """
            tell application id "\(bundleID)"
                close tab \(tabIndex) of window \(windowIndex)
            end tell
            """
        }
    }

    nonisolated private static func runOSAScript(_ source: String, timeout: Duration) -> String? {
        let result = LauncherProcess.run(
            "/usr/bin/osascript",
            arguments: ["-e", source],
            deadline: ContinuousClock.now + timeout
        ) { Task.isCancelled }
        guard result.succeeded, !result.stdout.truncated else { return nil }
        return String(data: result.stdout.bytes, encoding: .utf8)
    }
}

private extension MainActor {
    nonisolated static func assumeIsolatedIfMainThread<T: Sendable>(_ operation: @MainActor () -> T) -> T {
        if Thread.isMainThread {
            return MainActor.assumeIsolated(operation)
        }
        return DispatchQueue.main.sync {
            MainActor.assumeIsolated(operation)
        }
    }
}
