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

/// AppleScript dictionary family used by each supported macOS browser.
enum BrowserAppleScriptFamily: Equatable, Sendable {
    case safari
    case arc
    case chromium
}

/// Supported zero-extension macOS browsers (`#167`).
enum SupportedMacBrowser: String, CaseIterable, Identifiable, Sendable {
    case safari = "Safari"
    case chrome = "Google Chrome"
    case chromeCanary = "Google Chrome Canary"
    case edge = "Microsoft Edge"
    case arc = "Arc"
    case brave = "Brave Browser"
    case vivaldi = "Vivaldi"
    case opera = "Opera"
    case orion = "Orion"
    case chromium = "Chromium"
    case egoLite = "Ego Lite"

    var id: String { bundleIdentifier }

    var bundleIdentifier: String {
        switch self {
        case .safari: return "com.apple.Safari"
        case .chrome: return "com.google.Chrome"
        case .chromeCanary: return "com.google.Chrome.canary"
        case .edge: return "com.microsoft.edgemac"
        case .arc: return "company.thebrowser.Browser"
        case .brave: return "com.brave.Browser"
        case .vivaldi: return "com.vivaldi.Vivaldi"
        case .opera: return "com.operasoftware.Opera"
        case .orion: return "com.kagi.kagimacOS"
        case .chromium: return "org.chromium.Chromium"
        case .egoLite: return "com.citrolabs.ego.lite"
        }
    }

    var shortName: String {
        switch self {
        case .safari: return "Safari"
        case .chrome: return "Chrome"
        case .chromeCanary: return "Chrome Canary"
        case .edge: return "Edge"
        case .arc: return "Arc"
        case .brave: return "Brave"
        case .vivaldi: return "Vivaldi"
        case .opera: return "Opera"
        case .orion: return "Orion"
        case .chromium: return "Chromium"
        case .egoLite: return "Ego Lite"
        }
    }

    var scriptFamily: BrowserAppleScriptFamily {
        switch self {
        case .safari, .orion:
            return .safari
        case .arc:
            return .arc
        case .chrome, .chromeCanary, .edge, .brave, .vivaldi, .opera, .chromium, .egoLite:
            return .chromium
        }
    }

    static func fromDisplayName(_ raw: String) -> SupportedMacBrowser? {
        let lower = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        switch lower {
        case "safari": return .safari
        case "chrome", "google chrome": return .chrome
        case "chrome canary", "google chrome canary", "canary": return .chromeCanary
        case "edge", "microsoft edge": return .edge
        case "arc": return .arc
        case "brave", "brave browser": return .brave
        case "vivaldi": return .vivaldi
        case "opera": return .opera
        case "orion": return .orion
        case "chromium": return .chromium
        case "ego lite", "ego-lite", "egolite", "ego": return .egoLite
        default:
            return Self.allCases.first { $0.bundleIdentifier.lowercased() == lower }
        }
    }
}

/// Live installation, running state, and TCC Automation status for a supported macOS browser.
struct BrowserAutomationEntry: Identifiable, Equatable, Sendable {
    let browser: SupportedMacBrowser
    let isInstalled: Bool
    let isRunning: Bool
    let status: AutomationPermissionStatus

    var id: String { browser.bundleIdentifier }
}

/// Result of executing an in-process `NSAppleScript` on the dedicated serial OSA queue.
struct AppleScriptExecutionResult: Equatable, Sendable {
    let output: String
    let errorNumber: Int?
    let errorMessage: String?

    var succeeded: Bool { errorNumber == nil && errorMessage == nil }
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
    nonisolated static let perBrowserTimeout: Duration = .milliseconds(1800)
    nonisolated static let authorizationTimeout: Duration = .seconds(32)

    /// Dedicated serial background queue for in-process `NSAppleScript` compilation & execution.
    /// Carbon/OSA component instances are not safe for concurrent multi-thread execution, so serializing
    /// off the main thread guarantees stability while attributing TCC events directly to `Lumen.app`.
    nonisolated private static let appleScriptQueue = DispatchQueue(
        label: "io.github.surfire.lumen.browser-applescript",
        qos: .utility
    )

    struct SnapshotOutcome: Equatable, Sendable {
        let tabs: [BrowserTabItem]
        let requiringConsent: [SupportedMacBrowser]
        let denied: [SupportedMacBrowser]

        var anyDenied: Bool { !denied.isEmpty }
    }

    typealias PermissionChecker = @Sendable (_ bundleID: String, _ askUserIfNeeded: Bool) -> AutomationPermissionStatus
    typealias RunningBrowsersProvider = @Sendable () -> [SupportedMacBrowser]
    typealias BrowserTabsFetcher = @Sendable (_ browser: SupportedMacBrowser) -> [BrowserTabItem]
    typealias InstalledBrowserURLProvider = @Sendable (_ bundleID: String) -> URL?
    typealias AuthorizationProbe = @Sendable (_ browser: SupportedMacBrowser) -> AppleScriptExecutionResult

    @Published private(set) var cachedTabs: [BrowserTabItem] = []
    @Published private(set) var permissionDenied: Bool = false
    @Published private(set) var isRefreshing: Bool = false
    @Published private(set) var browserStatuses: [BrowserAutomationEntry] = []
    @Published private(set) var browsersRequiringConsent: [SupportedMacBrowser] = []
    @Published private(set) var browsersDenied: [SupportedMacBrowser] = []
    @Published private(set) var authorizingBrowsers: Set<SupportedMacBrowser> = []

    var isAuthorizing: Bool { !authorizingBrowsers.isEmpty }

    /// Installed or currently running browsers ordered with running browsers first.
    var installedOrRunningBrowsers: [BrowserAutomationEntry] {
        browserStatuses
            .filter { $0.isInstalled || $0.isRunning }
            .sorted { lhs, rhs in
                if lhs.isRunning != rhs.isRunning { return lhs.isRunning && !rhs.isRunning }
                let lIdx = SupportedMacBrowser.allCases.firstIndex(of: lhs.browser) ?? 0
                let rIdx = SupportedMacBrowser.allCases.firstIndex(of: rhs.browser) ?? 0
                return lIdx < rIdx
            }
    }

    private var cachedAt: ContinuousClock.Instant?
    private var cachedWasExplicit: Bool = false
    private var refreshTask: Task<Void, Never>?
    private var statusRefreshTask: Task<Void, Never>?
    private var generation: UInt64 = 0
    private var browserAppIcons: [SupportedMacBrowser: NSImage] = [:]
    private var browserAppIconInFlight: Set<SupportedMacBrowser> = []

    private let permissionChecker: PermissionChecker
    private let runningBrowsersProvider: RunningBrowsersProvider
    private let tabsFetcher: BrowserTabsFetcher
    private let installedBrowserURLProvider: InstalledBrowserURLProvider
    private let authorizationProbe: AuthorizationProbe
    private let activateAppForPrompt: @MainActor () -> Void

    init(
        permissionChecker: PermissionChecker? = nil,
        runningBrowsersProvider: RunningBrowsersProvider? = nil,
        tabsFetcher: BrowserTabsFetcher? = nil,
        installedBrowserURLProvider: InstalledBrowserURLProvider? = nil,
        authorizationProbe: AuthorizationProbe? = nil,
        activateAppForPrompt: (@MainActor () -> Void)? = nil
    ) {
        self.permissionChecker = permissionChecker ?? { bundleID, askUser in
            BrowserTabService.systemAutomationPermission(bundleID: bundleID, askUserIfNeeded: askUser)
        }
        self.runningBrowsersProvider = runningBrowsersProvider ?? {
            BrowserTabService.liveRunningBrowsers()
        }
        self.tabsFetcher = tabsFetcher ?? { browser in
            BrowserTabService.fetchTabsViaAppleScript(for: browser)
        }
        self.installedBrowserURLProvider = installedBrowserURLProvider ?? { bundleID in
            BrowserTabService.liveInstalledApplicationURL(bundleID: bundleID)
        }
        self.authorizationProbe = authorizationProbe ?? { browser in
            let script = BrowserTabService.authorizationProbeScript(for: browser)
            return BrowserTabService.runAppleScript(script, timeout: BrowserTabService.authorizationTimeout)
        }
        self.activateAppForPrompt = activateAppForPrompt ?? {
            NSApp.activate(ignoringOtherApps: true)
        }
    }

    static func defaultBlendEnabled(in defaults: UserDefaults?) -> Bool {
        defaults?.object(forKey: blendEnabledDefaultsKey) as? Bool ?? true
    }

    /// Resolves the browser's real macOS app icon off-main using standard `NSWorkspace.shared.icon(forFile:)`,
    /// returning cached artwork immediately in O(1) or a lightweight SF Symbol fallback on cold miss.
    func appIcon(for browser: SupportedMacBrowser) -> NSImage {
        if let cached = browserAppIcons[browser] {
            return cached
        }
        if let url = installedBrowserURLProvider(browser.bundleIdentifier) {
            if let cachedCG = FileIconCache.cachedFileIcon(for: url.path) {
                let image = NSImage(cgImage: cachedCG, size: NSSize(width: 28, height: 28))
                browserAppIcons[browser] = image
                return image
            }
            if browserAppIconInFlight.insert(browser).inserted {
                let appPath = url.path
                DispatchQueue.global(qos: .utility).async { [weak self] in
                    let icon = NSWorkspace.shared.icon(forFile: appPath)
                    var rect = NSRect(x: 0, y: 0, width: 56, height: 56)
                    let cg = icon.cgImage(forProposedRect: &rect, context: nil, hints: nil)
                    DispatchQueue.main.async { [weak self] in
                        guard let self else { return }
                        self.browserAppIconInFlight.remove(browser)
                        if let cg {
                            self.browserAppIcons[browser] = NSImage(cgImage: cg, size: NSSize(width: 28, height: 28))
                            self.objectWillChange.send()
                        }
                    }
                }
            }
        }
        return NSImage(systemSymbolName: "globe", accessibilityDescription: browser.rawValue)
            ?? NSImage(size: NSSize(width: 24, height: 24))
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
    /// - Queries ONLY `.granted` running browsers for open non-private tabs.
    /// - Tracks `.requiresConsent` (`-1744`) and `.denied` (`-1743`) running browsers explicitly so
    ///   `tab` search and Settings can offer a reliable one-click foreground TCC authorization button
    ///   instead of silently showing "No matching open browser tabs".
    nonisolated static func collectTabsSnapshot(
        askUserIfNeeded: Bool,
        runningBrowsers: [SupportedMacBrowser],
        permissionChecker: PermissionChecker,
        tabsFetcher: BrowserTabsFetcher
    ) -> SnapshotOutcome {
        guard !runningBrowsers.isEmpty else {
            return SnapshotOutcome(tabs: [], requiringConsent: [], denied: [])
        }
        var collected: [BrowserTabItem] = []
        var requiringConsent: [SupportedMacBrowser] = []
        var denied: [SupportedMacBrowser] = []
        for browser in runningBrowsers {
            if Task.isCancelled { break }
            let status = permissionChecker(browser.bundleIdentifier, askUserIfNeeded)
            switch status {
            case .granted:
                let items = tabsFetcher(browser).filter {
                    !Self.isPrivateWindowTitle($0.title) && !Self.isPrivateWindowTitle($0.browser)
                }
                collected.append(contentsOf: items)
            case .requiresConsent:
                requiringConsent.append(browser)
            case .denied:
                denied.append(browser)
            case .unavailable:
                break
            }
        }
        return SnapshotOutcome(tabs: collected, requiringConsent: requiringConsent, denied: denied)
    }

    // MARK: - Live Per-Browser Status Inspection & Foreground TCC Authorization

    /// Zero-popup status inspection across all `SupportedMacBrowser.allCases`.
    /// Never triggers TCC consent dialogs (`askUserIfNeeded: false`).
    @discardableResult
    func refreshBrowserStatuses() async -> [BrowserAutomationEntry] {
        let checker = permissionChecker
        let runningProvider = runningBrowsersProvider
        let urlProvider = installedBrowserURLProvider
        let entries = await Task.detached(priority: .utility) {
            let runningSet = Set(runningProvider())
            return SupportedMacBrowser.allCases.map { browser in
                let running = runningSet.contains(browser)
                let installed = running || (urlProvider(browser.bundleIdentifier) != nil)
                let status: AutomationPermissionStatus = running
                    ? checker(browser.bundleIdentifier, false)
                    : .unavailable
                return BrowserAutomationEntry(
                    browser: browser,
                    isInstalled: installed,
                    isRunning: running,
                    status: status
                )
            }
        }.value
        applyStatusEntries(entries, updateExplicitDeniedFlag: true)
        return entries
    }

    func scheduleBrowserStatusRefresh(onUpdated: (@MainActor () -> Void)? = nil) {
        statusRefreshTask?.cancel()
        statusRefreshTask = Task { [weak self] in
            guard let self else { return }
            _ = await self.refreshBrowserStatuses()
            guard !Task.isCancelled else { return }
            onUpdated?()
        }
    }

    private func applyStatusEntries(_ entries: [BrowserAutomationEntry], updateExplicitDeniedFlag: Bool) {
        if browserStatuses != entries {
            browserStatuses = entries
        }
        let consent = entries.filter { $0.isRunning && $0.status == .requiresConsent }.map(\.browser)
        let denied = entries.filter { $0.isRunning && $0.status == .denied }.map(\.browser)
        if browsersRequiringConsent != consent {
            browsersRequiringConsent = consent
        }
        if browsersDenied != denied {
            browsersDenied = denied
        }
        if updateExplicitDeniedFlag {
            let anyDenied = !denied.isEmpty
            if permissionDenied != anyDenied {
                permissionDenied = anyDenied
            }
        }
    }

    /// Requests macOS Automation (AppleEvents) authorization for `browser`:
    /// 1. Activates `Lumen.app` on `MainActor` FIRST so macOS presents the native TCC consent dialog cleanly on top
    ///    even when invoked from Lumen's `.nonactivatingPanel`.
    /// 2. Runs `AEDeterminePermissionToAutomateTarget(..., askUserIfNeeded: true)` off `MainActor` AND executes a
    ///    benign 1-line in-process `NSAppleScript` (`count of windows`) so TCC attributes the event directly to `Lumen.app`.
    /// 3. Immediately refreshes `browserStatuses` and `cachedTabs`.
    @discardableResult
    func requestAuthorization(
        for browser: SupportedMacBrowser,
        onUpdated: (@MainActor () -> Void)? = nil
    ) async -> AutomationPermissionStatus {
        authorizingBrowsers.insert(browser)
        defer { authorizingBrowsers.remove(browser) }

        activateAppForPrompt()

        let checker = permissionChecker
        let probe = authorizationProbe
        let resolvedStatus = await Task.detached(priority: .userInitiated) { () -> AutomationPermissionStatus in
            let initial = checker(browser.bundleIdentifier, true)
            switch initial {
            case .denied, .unavailable:
                return initial
            case .granted, .requiresConsent:
                // Dispatch a benign 1-line in-process AppleEvent so macOS reliably pops the TCC sheet
                // when `AEDeterminePermissionToAutomateTarget` alone returns -1744 without prompting.
                let probeResult = probe(browser)
                if probeResult.succeeded {
                    return .granted
                }
                if probeResult.errorNumber == Int(errAEEventNotPermitted) { // -1743
                    return .denied
                }
                if probeResult.errorNumber == -1744 {
                    return .requiresConsent
                }
                return checker(browser.bundleIdentifier, false)
            }
        }.value

        invalidateCache()
        _ = await refreshBrowserStatuses()
        await refreshTabsNow(isExplicit: true)
        onUpdated?()
        return resolvedStatus
    }

    /// Sequentially requests TCC Automation consent for all currently running browsers in `browsersRequiringConsent`.
    func requestAuthorizationForPendingBrowsers(onUpdated: (@MainActor () -> Void)? = nil) async {
        let targets = browsersRequiringConsent
        guard !targets.isEmpty else { return }
        for browser in targets {
            _ = await requestAuthorization(for: browser)
        }
        onUpdated?()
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
        startRefresh(isExplicit: false, onUpdated: onUpdated)
    }

    /// Explicit refresh when user enters `tab` / `标签页` prefix.
    /// Probes running browsers with `askUserIfNeeded = false` so typing `tab` never hangs or misfires
    /// background TCC prompts from the `.nonactivatingPanel`; unconsented running browsers surface cleanly
    /// in `browsersRequiringConsent` with a 1-click foreground `requestAuthorization` button.
    func refreshExplicitIfNeeded(force: Bool = false, onUpdated: (@MainActor () -> Void)? = nil) {
        if !force && isCacheFresh(requireExplicit: true) { return }
        refreshTask?.cancel()
        startRefresh(isExplicit: true, onUpdated: onUpdated)
    }

    private func refreshTabsNow(isExplicit: Bool) async {
        await withCheckedContinuation { continuation in
            refreshTask?.cancel()
            startRefresh(isExplicit: isExplicit) {
                continuation.resume()
            }
        }
    }

    private func startRefresh(isExplicit: Bool, onUpdated: (@MainActor () -> Void)?) {
        generation &+= 1
        let myGen = generation
        let checker = permissionChecker
        let browsersProvider = runningBrowsersProvider
        let fetcher = tabsFetcher
        let urlProvider = installedBrowserURLProvider
        isRefreshing = true
        refreshTask = Task { [weak self] in
            let (outcome, entries) = await Task.detached(priority: .utility) {
                let running = browsersProvider()
                let snapshot = Self.collectTabsSnapshot(
                    askUserIfNeeded: false,
                    runningBrowsers: running,
                    permissionChecker: checker,
                    tabsFetcher: fetcher
                )
                let runningSet = Set(running)
                let consentSet = Set(snapshot.requiringConsent)
                let deniedSet = Set(snapshot.denied)
                let statusList = SupportedMacBrowser.allCases.map { browser -> BrowserAutomationEntry in
                    let isRun = runningSet.contains(browser)
                    let isInst = isRun || (urlProvider(browser.bundleIdentifier) != nil)
                    let status: AutomationPermissionStatus
                    if !isRun {
                        status = .unavailable
                    } else if consentSet.contains(browser) {
                        status = .requiresConsent
                    } else if deniedSet.contains(browser) {
                        status = .denied
                    } else {
                        status = .granted
                    }
                    return BrowserAutomationEntry(
                        browser: browser,
                        isInstalled: isInst,
                        isRunning: isRun,
                        status: status
                    )
                }
                return (snapshot, statusList)
            }.value
            guard !Task.isCancelled, let self, self.generation == myGen else {
                onUpdated?()
                return
            }
            self.refreshTask = nil
            self.isRefreshing = false
            self.cachedAt = .now
            self.applyStatusEntries(entries, updateExplicitDeniedFlag: isExplicit)
            if isExplicit {
                self.cachedWasExplicit = true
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

    nonisolated static func liveInstalledApplicationURL(bundleID: String) -> URL? {
        MainActor.assumeIsolatedIfMainThread {
            NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID)
        }
    }

    func activateTab(_ tab: BrowserTabItem) async -> Bool {
        guard let browser = SupportedMacBrowser.fromDisplayName(tab.browser),
              (1...9999).contains(tab.window_index),
              (1...9999).contains(tab.tab_index) else {
            return false
        }
        let script = Self.activateScript(for: browser, windowIndex: tab.window_index, tabIndex: tab.tab_index)
        let ok = await Task.detached(priority: .userInitiated) {
            Self.runAppleScript(script, timeout: Self.perBrowserTimeout).succeeded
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
            Self.runAppleScript(script, timeout: Self.perBrowserTimeout).succeeded
        }.value
        if ok {
            cachedTabs.removeAll { $0.id == tab.id }
            invalidateCache()
        }
        return ok
    }

    // MARK: - In-Process NSAppleScript Execution (Bounded Timeout, Direct Lumen.app TCC Attribution)

    nonisolated static func fetchTabsViaAppleScript(for browser: SupportedMacBrowser) -> [BrowserTabItem] {
        let script = listTabsScript(for: browser)
        let result = runAppleScript(script, timeout: perBrowserTimeout)
        guard result.succeeded, !result.output.isEmpty else {
            return []
        }
        return parseTabLines(result.output, browserName: browser.shortName)
    }

    nonisolated static func fetchTabsViaOSAScript(for browser: SupportedMacBrowser) -> [BrowserTabItem] {
        fetchTabsViaAppleScript(for: browser)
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

    nonisolated static func authorizationProbeScript(for browser: SupportedMacBrowser) -> String {
        """
        with timeout of 30 seconds
            tell application id "\(browser.bundleIdentifier)" to count of windows
        end timeout
        """
    }

    nonisolated static func listTabsScript(for browser: SupportedMacBrowser) -> String {
        let bundleID = browser.bundleIdentifier
        switch browser.scriptFamily {
        case .safari:
            return """
            set fieldSep to character id 9
            set outLines to {}
            with timeout of 2 seconds
                tell application id "\(bundleID)"
                    set winCount to count of windows
                    repeat with wIdx from 1 to winCount
                        try
                            set w to window wIdx
                            set wName to ""
                            try
                                set wName to (name of w) as text
                            end try
                            if wName does not contain "Private" and wName does not contain "无痕" and wName does not contain "隐私" then
                                set activeIdx to 0
                                try
                                    set activeIdx to index of current tab of w
                                end try
                                set tabNames to name of tabs of w
                                set tabURLs to URL of tabs of w
                                set tCount to count of tabNames
                                repeat with tIdx from 1 to tCount
                                    set tTitle to ""
                                    try
                                        set rawTitle to item tIdx of tabNames
                                        if rawTitle is not missing value then set tTitle to rawTitle as text
                                    end try
                                    set tURL to ""
                                    try
                                        set rawURL to item tIdx of tabURLs
                                        if rawURL is not missing value then set tURL to rawURL as text
                                    end try
                                    set actFlag to "0"
                                    if tIdx is activeIdx then set actFlag to "1"
                                    set end of outLines to (wIdx as text) & fieldSep & (tIdx as text) & fieldSep & actFlag & fieldSep & tURL & fieldSep & my cleanSingleLine(tTitle)
                                end repeat
                            end if
                        end try
                    end repeat
                end tell
            end timeout
            set AppleScript's text item delimiters to linefeed
            return outLines as text

            on cleanSingleLine(rawText)
                set tid to AppleScript's text item delimiters
                set AppleScript's text item delimiters to {return, linefeed}
                set pieces to text items of rawText
                set AppleScript's text item delimiters to " "
                set cleaned to pieces as text
                set AppleScript's text item delimiters to tid
                return cleaned
            end cleanSingleLine
            """
        case .arc:
            return """
            set fieldSep to character id 9
            set outLines to {}
            with timeout of 2 seconds
                tell application id "\(bundleID)"
                    set winCount to count of windows
                    repeat with wIdx from 1 to winCount
                        try
                            set w to window wIdx
                            set isPrivate to false
                            try
                                set wMode to (mode of w) as text
                                if wMode contains "incognito" or wMode contains "private" or wMode contains "inprivate" then set isPrivate to true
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
                                    set tTitle to ""
                                    try
                                        set rawTitle to item tIdx of tabTitles
                                        if rawTitle is not missing value then set tTitle to rawTitle as text
                                    end try
                                    set tURL to ""
                                    try
                                        set rawURL to item tIdx of tabURLs
                                        if rawURL is not missing value then set tURL to rawURL as text
                                    end try
                                    set actFlag to "0"
                                    if ((item tIdx of tabIDs) as text) is activeID then set actFlag to "1"
                                    set end of outLines to (wIdx as text) & fieldSep & (tIdx as text) & fieldSep & actFlag & fieldSep & tURL & fieldSep & my cleanSingleLine(tTitle)
                                end repeat
                            end if
                        end try
                    end repeat
                end tell
            end timeout
            set AppleScript's text item delimiters to linefeed
            return outLines as text

            on cleanSingleLine(rawText)
                set tid to AppleScript's text item delimiters
                set AppleScript's text item delimiters to {return, linefeed}
                set pieces to text items of rawText
                set AppleScript's text item delimiters to " "
                set cleaned to pieces as text
                set AppleScript's text item delimiters to tid
                return cleaned
            end cleanSingleLine
            """
        case .chromium:
            return """
            set fieldSep to character id 9
            set outLines to {}
            with timeout of 2 seconds
                tell application id "\(bundleID)"
                    set winCount to count of windows
                    repeat with wIdx from 1 to winCount
                        try
                            set w to window wIdx
                            set isPrivate to false
                            try
                                set wMode to (mode of w) as text
                                if wMode contains "incognito" or wMode contains "private" or wMode contains "inprivate" or wMode contains "off_the_record" or wMode contains "guest" then set isPrivate to true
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
                                    set tTitle to ""
                                    try
                                        set rawTitle to item tIdx of tabTitles
                                        if rawTitle is not missing value then set tTitle to rawTitle as text
                                    end try
                                    set tURL to ""
                                    try
                                        set rawURL to item tIdx of tabURLs
                                        if rawURL is not missing value then set tURL to rawURL as text
                                    end try
                                    set actFlag to "0"
                                    if tIdx is activeIdx then set actFlag to "1"
                                    set end of outLines to (wIdx as text) & fieldSep & (tIdx as text) & fieldSep & actFlag & fieldSep & tURL & fieldSep & my cleanSingleLine(tTitle)
                                end repeat
                            end if
                        end try
                    end repeat
                end tell
            end timeout
            set AppleScript's text item delimiters to linefeed
            return outLines as text

            on cleanSingleLine(rawText)
                set tid to AppleScript's text item delimiters
                set AppleScript's text item delimiters to {return, linefeed}
                set pieces to text items of rawText
                set AppleScript's text item delimiters to " "
                set cleaned to pieces as text
                set AppleScript's text item delimiters to tid
                return cleaned
            end cleanSingleLine
            """
        }
    }

    nonisolated static func activateScript(
        for browser: SupportedMacBrowser,
        windowIndex: UInt32,
        tabIndex: UInt32
    ) -> String {
        let bundleID = browser.bundleIdentifier
        switch browser.scriptFamily {
        case .safari:
            return """
            with timeout of 2 seconds
                tell application id "\(bundleID)"
                    set current tab of window \(windowIndex) to tab \(tabIndex) of window \(windowIndex)
                    try
                        set index of window \(windowIndex) to 1
                    end try
                    activate
                end tell
            end timeout
            """
        case .arc:
            return """
            with timeout of 2 seconds
                tell application id "\(bundleID)"
                    tell window \(windowIndex) to tell tab \(tabIndex) to select
                    activate
                end tell
            end timeout
            """
        case .chromium:
            return """
            with timeout of 2 seconds
                tell application id "\(bundleID)"
                    try
                        set minimized of window \(windowIndex) to false
                    end try
                    set active tab index of window \(windowIndex) to \(tabIndex)
                    try
                        set index of window \(windowIndex) to 1
                    end try
                    activate
                end tell
            end timeout
            """
        }
    }

    nonisolated static func closeScript(
        for browser: SupportedMacBrowser,
        windowIndex: UInt32,
        tabIndex: UInt32
    ) -> String {
        let bundleID = browser.bundleIdentifier
        switch browser.scriptFamily {
        case .arc:
            return """
            with timeout of 2 seconds
                tell application id "\(bundleID)"
                    tell window \(windowIndex) to tell tab \(tabIndex) to close
                end tell
            end timeout
            """
        case .safari, .chromium:
            return """
            with timeout of 2 seconds
                tell application id "\(bundleID)"
                    close tab \(tabIndex) of window \(windowIndex)
                end tell
            end timeout
            """
        }
    }

    nonisolated static func runAppleScript(
        _ source: String,
        timeout: Duration
    ) -> AppleScriptExecutionResult {
        if Task.isCancelled {
            return AppleScriptExecutionResult(output: "", errorNumber: -128, errorMessage: "Cancelled")
        }
        final class ResultBox: @unchecked Sendable {
            let lock = NSLock()
            var value: AppleScriptExecutionResult?
        }
        let box = ResultBox()
        let cancelledFlag = OSAllocatedLockFlag()
        let semaphore = DispatchSemaphore(value: 0)

        appleScriptQueue.async {
            defer { semaphore.signal() }
            if cancelledFlag.isSet { return }
            let outcome: AppleScriptExecutionResult = autoreleasepool {
                guard let script = NSAppleScript(source: source) else {
                    return AppleScriptExecutionResult(
                        output: "",
                        errorNumber: -1,
                        errorMessage: "Failed to initialize NSAppleScript"
                    )
                }
                var errorDict: NSDictionary?
                let descriptor = script.executeAndReturnError(&errorDict)
                if let errorDict {
                    let errNum = errorDict[NSAppleScript.errorNumber] as? Int ?? -1
                    let errMsg = (errorDict[NSAppleScript.errorBriefMessage] as? String)
                        ?? (errorDict[NSAppleScript.errorMessage] as? String)
                        ?? "AppleScript execution failed"
                    return AppleScriptExecutionResult(
                        output: "",
                        errorNumber: errNum,
                        errorMessage: errMsg
                    )
                }
                return AppleScriptExecutionResult(
                    output: descriptor.stringValue ?? "",
                    errorNumber: nil,
                    errorMessage: nil
                )
            }
            box.lock.withLock { box.value = outcome }
        }

        let comps = timeout.components
        let millis = max(50, Int(comps.seconds * 1000) + Int(comps.attoseconds / 1_000_000_000_000_000))
        let waitResult = semaphore.wait(timeout: .now() + .milliseconds(millis))
        if waitResult == .timedOut || Task.isCancelled {
            cancelledFlag.set()
            return AppleScriptExecutionResult(
                output: "",
                errorNumber: -1712, // errAETimeout
                errorMessage: "AppleScript timed out"
            )
        }
        return box.lock.withLock {
            box.value ?? AppleScriptExecutionResult(output: "", errorNumber: -1, errorMessage: "No result")
        }
    }
}

private final class OSAllocatedLockFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var flag = false

    var isSet: Bool {
        lock.withLock { flag }
    }

    func set() {
        lock.withLock { flag = true }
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
