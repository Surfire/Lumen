import AppKit
import Foundation
import os

struct LauncherAITool: Equatable, Identifiable, Sendable {
    enum Kind: Equatable, Sendable {
        /// Desktop IDE/editor that natively accepts a folder URL via LaunchServices.
        case desktopWorkspaceApp(url: URL, bundleID: String)
        /// Desktop AI client that does not handle folder open-file events:
        /// copies the project directory path to the pasteboard and activates the app.
        case desktopAppCopyPath(url: URL, bundleID: String)
        /// Interactive CLI / local web server launched in the user's preferred terminal inside the project directory.
        case cli(executableURL: URL, arguments: [String])
    }

    let id: String
    let displayName: String
    let kind: Kind

    var symbol: String {
        switch kind {
        case .desktopWorkspaceApp: return "macwindow"
        case .desktopAppCopyPath: return "sparkles"
        case .cli: return "terminal"
        }
    }
}

enum LauncherAITools {
    private struct DesktopSpec {
        let id: String
        let displayName: String
        let bundleIDs: [String]
        let fallbackAppNames: [String]
        let copiesPathInsteadOfOpenFiles: Bool
    }

    private struct CLISpec {
        let id: String
        let displayName: String
        let binaryNames: [String]
        let arguments: [String]
    }

    private static let desktopSpecs: [DesktopSpec] = [
        DesktopSpec(
            id: "antigravity-app",
            displayName: "Antigravity",
            bundleIDs: ["com.google.antigravity"],
            fallbackAppNames: ["Antigravity.app"],
            copiesPathInsteadOfOpenFiles: true
        ),
        DesktopSpec(
            id: "dsh-app",
            displayName: "DeepSeek Harness (DSH)",
            bundleIDs: ["com.deepseek.dsh"],
            fallbackAppNames: ["DeepSeek Harness.app"],
            copiesPathInsteadOfOpenFiles: true
        ),
        DesktopSpec(
            id: "claude-app",
            displayName: "Claude",
            bundleIDs: ["com.anthropic.claudefordesktop"],
            fallbackAppNames: ["Claude.app"],
            copiesPathInsteadOfOpenFiles: true
        ),
        DesktopSpec(
            id: "codex-app",
            displayName: "Codex",
            bundleIDs: ["com.openai.codex"],
            fallbackAppNames: ["Codex.app"],
            copiesPathInsteadOfOpenFiles: false
        ),
        DesktopSpec(
            id: "cursor-app",
            displayName: "Cursor",
            bundleIDs: ["com.todesktop.230313mzl4w4u92"],
            fallbackAppNames: ["Cursor.app"],
            copiesPathInsteadOfOpenFiles: false
        ),
        DesktopSpec(
            id: "vscode-app",
            displayName: "VS Code",
            bundleIDs: ["com.microsoft.VSCode"],
            fallbackAppNames: ["Visual Studio Code.app"],
            copiesPathInsteadOfOpenFiles: false
        ),
        DesktopSpec(
            id: "windsurf-app",
            displayName: "Windsurf",
            bundleIDs: ["com.exafunction.windsurf"],
            fallbackAppNames: ["Windsurf.app"],
            copiesPathInsteadOfOpenFiles: false
        ),
        DesktopSpec(
            id: "zed-app",
            displayName: "Zed",
            bundleIDs: ["dev.zed.Zed"],
            fallbackAppNames: ["Zed.app"],
            copiesPathInsteadOfOpenFiles: false
        ),
    ]

    private static let cliSpecs: [CLISpec] = [
        CLISpec(
            id: "antigravity-cli",
            displayName: "Antigravity CLI (agy)",
            binaryNames: ["agy"],
            arguments: []
        ),
        CLISpec(
            id: "claude-cli",
            displayName: "Claude Code (claude)",
            binaryNames: ["claude"],
            arguments: []
        ),
        CLISpec(
            id: "codex-cli",
            displayName: "Codex CLI (codex)",
            binaryNames: ["codex"],
            arguments: []
        ),
        CLISpec(
            id: "dsh-web",
            displayName: "DSH Web (dsh web)",
            binaryNames: ["dsh"],
            arguments: ["web"]
        ),
        CLISpec(
            id: "dsh-cli",
            displayName: "DSH CLI (dsh tui)",
            binaryNames: ["dsh"],
            arguments: ["tui"]
        ),
    ]

    private struct DiscoveryCacheState {
        var tools: [LauncherAITool]?
        var refreshedAt: CFAbsoluteTime = 0
        var refreshInFlight = false
    }

    private static let discoveryCache = OSAllocatedUnfairLock(initialState: DiscoveryCacheState())
    private static let discoveryCacheTTLSeconds: CFAbsoluteTime = 60

    /// O(1) non-blocking read for SwiftUI row builders. Refreshes off the main thread when cold or stale.
    static func cachedInstalled() -> [LauncherAITool] {
        let now = CFAbsoluteTimeGetCurrent()
        let (cached, shouldRefresh): ([LauncherAITool], Bool) = discoveryCache.withLock { state in
            let fresh = state.tools != nil && (now - state.refreshedAt) < discoveryCacheTTLSeconds
            if fresh || state.refreshInFlight {
                return (state.tools ?? [], false)
            }
            state.refreshInFlight = true
            return (state.tools ?? [], true)
        }
        if shouldRefresh {
            DispatchQueue.global(qos: .utility).async {
                let discovered = discoverInstalled()
                let finishedAt = CFAbsoluteTimeGetCurrent()
                discoveryCache.withLock { state in
                    state.tools = discovered
                    state.refreshedAt = finishedAt
                    state.refreshInFlight = false
                }
            }
        }
        return cached
    }

    /// Pre-warms the background AI-tool discovery cache (called post-wake off the hot path).
    static func warmInstalledCache() {
        _ = cachedInstalled()
    }

    /// Performs synchronous discovery for explicit user-triggered menus (⌘K -> Open in AI Tool)
    /// and updates the shared cache so right-click menus reflect fresh state immediately.
    static func discoverAndCacheInstalled() -> [LauncherAITool] {
        let discovered = discoverInstalled()
        let now = CFAbsoluteTimeGetCurrent()
        discoveryCache.withLock { state in
            state.tools = discovered
            state.refreshedAt = now
            state.refreshInFlight = false
        }
        return discovered
    }

    /// Lazy discovery called only when opening the "Open in AI Tool" submenu.
    /// Never called on the search hot path.
    static func discoverInstalled(
        fileManager: FileManager = .default,
        environment: [String: String] = ProcessInfo.processInfo.environment,
        resolveBundleID: (String) -> URL? = { NSWorkspace.shared.urlForApplication(withBundleIdentifier: $0) },
        applicationRoots: [URL]? = nil
    ) -> [LauncherAITool] {
        var tools: [LauncherAITool] = []
        let appRoots = applicationRoots ?? [
            URL(fileURLWithPath: "/Applications", isDirectory: true),
            fileManager.homeDirectoryForCurrentUser.appendingPathComponent("Applications", isDirectory: true),
        ]

        for spec in desktopSpecs {
            if let appURL = resolveDesktopApp(spec, fileManager: fileManager, resolveBundleID: resolveBundleID, appRoots: appRoots) {
                let bundleID = Bundle(url: appURL)?.bundleIdentifier ?? spec.bundleIDs.first ?? spec.id
                let kind: LauncherAITool.Kind = spec.copiesPathInsteadOfOpenFiles
                    ? .desktopAppCopyPath(url: appURL, bundleID: bundleID)
                    : .desktopWorkspaceApp(url: appURL, bundleID: bundleID)
                tools.append(LauncherAITool(
                    id: spec.id,
                    displayName: spec.displayName,
                    kind: kind
                ))
            }
        }

        let searchDirs = cliSearchDirectories(fileManager: fileManager, environment: environment)
        for spec in cliSpecs {
            if let exeURL = resolveCLI(spec.binaryNames, in: searchDirs, fileManager: fileManager) {
                tools.append(LauncherAITool(
                    id: spec.id,
                    displayName: spec.displayName,
                    kind: .cli(executableURL: exeURL, arguments: spec.arguments)
                ))
            }
        }

        return tools
    }

    private static func resolveDesktopApp(
        _ spec: DesktopSpec,
        fileManager: FileManager,
        resolveBundleID: (String) -> URL?,
        appRoots: [URL]
    ) -> URL? {
        for bundleID in spec.bundleIDs {
            if let url = resolveBundleID(bundleID), fileManager.fileExists(atPath: url.path) {
                let name = url.lastPathComponent.lowercased()
                if spec.id == "codex-app" && !name.contains("codex") {
                    continue
                }
                return url.standardizedFileURL
            }
        }
        for root in appRoots {
            for appName in spec.fallbackAppNames {
                let candidate = root.appendingPathComponent(appName, isDirectory: true)
                if fileManager.fileExists(atPath: candidate.path) {
                    return candidate.standardizedFileURL
                }
            }
        }
        return nil
    }

    static func cliSearchDirectories(
        fileManager: FileManager = .default,
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) -> [String] {
        let home = fileManager.homeDirectoryForCurrentUser.path
        var rawDirs: [String] = []
        if let pathEnv = environment["PATH"] {
            rawDirs.append(contentsOf: pathEnv.split(separator: ":").map(String.init))
        }
        rawDirs.append(contentsOf: [
            "\(home)/.local/bin",
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "\(home)/.cargo/bin",
            "\(home)/.npm-global/bin",
            "\(home)/.volta/bin",
            "\(home)/.bun/bin",
            "/usr/bin",
            "/bin",
        ])
        var seen = Set<String>()
        var result: [String] = []
        for dir in rawDirs {
            let trimmed = dir.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty, seen.insert(trimmed).inserted else { continue }
            result.append(trimmed)
        }
        return result
    }

    private static func resolveCLI(
        _ names: [String],
        in directories: [String],
        fileManager: FileManager
    ) -> URL? {
        for name in names {
            for dir in directories {
                let candidate = URL(fileURLWithPath: dir, isDirectory: true)
                    .appendingPathComponent(name, isDirectory: false)
                if fileManager.isExecutableFile(atPath: candidate.path) {
                    return candidate.standardizedFileURL
                }
            }
        }
        return nil
    }

    /// Strict POSIX single-quote escaping; safe against spaces, CJK, quotes, `$()`, and backticks.
    static func shellSingleQuoted(_ value: String) -> String {
        "'" + value.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    /// Build a self-cleaning login zsh launcher script that enters `directory` and execs `executable`.
    static func buildCLILaunchScript(
        directory: URL,
        executable: URL,
        arguments: [String]
    ) -> String {
        let dirArg = shellSingleQuoted(directory.path)
        let exeArg = shellSingleQuoted(executable.path)
        let extraArgs = arguments.map(shellSingleQuoted).joined(separator: " ")
        let execLine = extraArgs.isEmpty ? "exec \(exeArg)" : "exec \(exeArg) \(extraArgs)"
        return """
        #!/bin/zsh -l
        rm -f -- "$0"
        export PATH="/opt/homebrew/bin:/usr/local/bin:$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
        cd \(dirArg) || exit 1
        \(execLine)
        """
    }

    static func writeTemporaryLaunchScript(
        directory: URL,
        executable: URL,
        arguments: [String],
        tempDirectory: URL = FileManager.default.temporaryDirectory
    ) throws -> URL {
        let scriptURL = tempDirectory.appendingPathComponent("lumen-ai-\(UUID().uuidString).command")
        let content = buildCLILaunchScript(directory: directory, executable: executable, arguments: arguments)
        try content.write(to: scriptURL, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: scriptURL.path)
        return scriptURL
    }

    @MainActor
    static func launch(
        _ tool: LauncherAITool,
        in directoryURL: URL,
        preferredTerminalURL: URL? = LauncherFileTools.preferredTerminalApplicationURL(),
        pasteboard: NSPasteboard = .general,
        completion: @escaping @MainActor (Bool) -> Void
    ) {
        let config = NSWorkspace.OpenConfiguration()
        config.activates = true

        switch tool.kind {
        case .desktopWorkspaceApp(let appURL, _):
            NSWorkspace.shared.open([directoryURL], withApplicationAt: appURL, configuration: config) { app, error in
                DispatchQueue.main.async {
                    completion(app != nil && error == nil)
                }
            }
        case .desktopAppCopyPath(let appURL, _):
            _ = ClipboardManager.writeInternalString(directoryURL.path, to: pasteboard)
            NSWorkspace.shared.openApplication(at: appURL, configuration: config) { app, error in
                DispatchQueue.main.async {
                    completion(app != nil && error == nil)
                }
            }
        case .cli(let executableURL, let arguments):
            guard let terminalURL = preferredTerminalURL else {
                DispatchQueue.main.async { completion(false) }
                return
            }
            let scriptURL: URL
            do {
                scriptURL = try writeTemporaryLaunchScript(
                    directory: directoryURL,
                    executable: executableURL,
                    arguments: arguments
                )
            } catch {
                DispatchQueue.main.async { completion(false) }
                return
            }

            let terminalBundleID = Bundle(url: terminalURL)?.bundleIdentifier ?? ""
            switch terminalBundleID {
            case "com.mitchellh.ghostty", "org.alacritty":
                config.createsNewApplicationInstance = true
                config.arguments = ["-e", "/bin/zsh", "-l", scriptURL.path]
                NSWorkspace.shared.openApplication(at: terminalURL, configuration: config) { app, error in
                    DispatchQueue.main.async {
                        completion(app != nil && error == nil)
                    }
                }
            case "com.github.wez.wezterm":
                config.createsNewApplicationInstance = true
                config.arguments = ["start", "--", "/bin/zsh", "-l", scriptURL.path]
                NSWorkspace.shared.openApplication(at: terminalURL, configuration: config) { app, error in
                    DispatchQueue.main.async {
                        completion(app != nil && error == nil)
                    }
                }
            default:
                // Terminal.app, iTerm2, Warp, and standard macOS terminals execute `.command` directly
                // without triggering AppleScript Automation permission prompts.
                NSWorkspace.shared.open([scriptURL], withApplicationAt: terminalURL, configuration: config) { app, error in
                    DispatchQueue.main.async {
                        completion(app != nil && error == nil)
                    }
                }
            }
        }
    }
}
