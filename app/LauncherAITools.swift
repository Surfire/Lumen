import AppKit
import Foundation

struct LauncherAITool: Equatable, Identifiable, Sendable {
    enum Kind: Equatable, Sendable {
        case desktopApp(url: URL, bundleID: String)
        case cli(executableURL: URL, arguments: [String])
    }

    let id: String
    let displayName: String
    let kind: Kind

    var symbol: String {
        switch kind {
        case .desktopApp: return "sparkles"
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
            fallbackAppNames: ["Antigravity.app"]
        ),
        DesktopSpec(
            id: "claude-app",
            displayName: "Claude",
            bundleIDs: ["com.anthropic.claudefordesktop"],
            fallbackAppNames: ["Claude.app"]
        ),
        DesktopSpec(
            id: "codex-app",
            displayName: "Codex",
            bundleIDs: ["com.openai.codex"],
            fallbackAppNames: ["Codex.app"]
        ),
        DesktopSpec(
            id: "dsh-app",
            displayName: "DeepSeek Harness (DSH)",
            bundleIDs: ["com.deepseek.dsh"],
            fallbackAppNames: ["DeepSeek Harness.app"]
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
            id: "dsh-cli",
            displayName: "DSH CLI (dsh)",
            binaryNames: ["dsh"],
            arguments: ["tui"]
        ),
    ]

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
                tools.append(LauncherAITool(
                    id: spec.id,
                    displayName: spec.displayName,
                    kind: .desktopApp(url: appURL, bundleID: bundleID)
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

    /// Build a self-cleaning zsh launcher script that enters `directory` and execs `executable`.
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
        #!/bin/zsh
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

    static func launch(
        _ tool: LauncherAITool,
        in directoryURL: URL,
        preferredTerminalURL: URL? = LauncherFileTools.preferredTerminalApplicationURL(),
        completion: @escaping @MainActor (Bool) -> Void
    ) {
        let config = NSWorkspace.OpenConfiguration()
        config.activates = true

        switch tool.kind {
        case .desktopApp(let appURL, _):
            NSWorkspace.shared.open([directoryURL], withApplicationAt: appURL, configuration: config) { app, error in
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
                config.arguments = ["-e", "/bin/zsh", scriptURL.path]
                NSWorkspace.shared.openApplication(at: terminalURL, configuration: config) { app, error in
                    DispatchQueue.main.async {
                        completion(app != nil && error == nil)
                    }
                }
            case "com.github.wez.wezterm":
                config.createsNewApplicationInstance = true
                config.arguments = ["start", "--", "/bin/zsh", scriptURL.path]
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
