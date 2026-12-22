import AppKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers

struct MigratedSnippetPayload: Codable, Equatable {
    var title: String
    var keyword: String
    var content: String
    var pinned: Bool
    var auto_expand: Bool?
}

struct MigratedQuicklinkPayload: Codable, Equatable {
    var name: String
    var keyword: String
    var url_template: String
}

struct MigratedFolderAliasPayload: Codable, Equatable {
    var alias: String
    var path: String
}

struct MigratedScriptPayload: Codable, Equatable {
    var name: String
    var keyword: String
    var filename: String
    var content: String
    var description: String
    var mode: String
    var needs_argument: Bool
    var argument_placeholder: String
    var source: String
}

struct LumenConfigBundlePayload: Codable, Equatable {
    var schema_version: UInt32
    var source: String
    var snippets: [MigratedSnippetPayload]
    var quicklinks: [MigratedQuicklinkPayload]
    var folder_aliases: [MigratedFolderAliasPayload]
    var scripts: [MigratedScriptPayload]
    var keybindings_macos: [String: String?]?
    var keybindings_windows: [String: String?]?
    var warnings: [String]?
}

struct MigrationApplyReport: Equatable {
    var snippets: Int = 0
    var quicklinks: Int = 0
    var aliases: Int = 0
    var scripts: Int = 0
    var skipped: Int = 0
}

@MainActor
enum LauncherMigration {
    static func exportBundle(from model: Launcher) -> LumenConfigBundlePayload {
        let snippets = model.snippets.snippets.map { s in
            MigratedSnippetPayload(
                title: s.title,
                keyword: s.alias,
                content: s.content,
                pinned: s.pinnedToHome,
                auto_expand: s.autoExpand
            )
        }
        var quicklinks: [MigratedQuicklinkPayload] = []
        var aliases: [MigratedFolderAliasPayload] = []
        for entry in model.shortcuts.entries {
            switch entry.target {
            case .web(let url):
                var template = url.absoluteString
                if let param = entry.queryParameter, !param.isEmpty {
                    let sep = template.contains("?") ? "&" : "?"
                    template += "\(sep)\(param)={query}"
                }
                quicklinks.append(MigratedQuicklinkPayload(
                    name: entry.title,
                    keyword: entry.alias,
                    url_template: template
                ))
            case .folder(let path):
                let trimmedAlias = entry.alias.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmedAlias.isEmpty {
                    aliases.append(MigratedFolderAliasPayload(alias: trimmedAlias, path: path))
                }
            case .application:
                break
            }
        }
        return LumenConfigBundlePayload(
            schema_version: 1,
            source: "lumen-macos",
            snippets: snippets,
            quicklinks: quicklinks,
            folder_aliases: aliases,
            scripts: [],
            keybindings_macos: model.keybindings.overrides.isEmpty ? nil : model.keybindings.overrides,
            keybindings_windows: nil,
            warnings: nil
        )
    }

    static func applyBundle(_ bundle: LumenConfigBundlePayload, to model: Launcher) -> MigrationApplyReport {
        var report = MigrationApplyReport()

        for snip in bundle.snippets {
            let trimmedKeyword = snip.keyword.trimmingCharacters(in: .whitespacesAndNewlines)
            let aliasCandidate = trimmedKeyword.isEmpty
                ? String(snip.title.lowercased().filter { $0.isASCII && ($0.isLetter || $0.isNumber) }.prefix(16))
                : trimmedKeyword
            let finalAlias = aliasCandidate.isEmpty ? "snip\(abs(snip.content.hashValue) % 10000)" : aliasCandidate
            let normalizedContent = snip.content.replacingOccurrences(of: "$|$", with: "{{cursor}}")
            let autoExpand = snip.auto_expand ?? false
            switch model.snippets.save(
                alias: finalAlias,
                title: snip.title,
                content: normalizedContent,
                pinnedToHome: snip.pinned,
                autoExpand: autoExpand
            ) {
            case .saved:
                report.snippets += 1
            default:
                report.skipped += 1
            }
        }

        for link in bundle.quicklinks {
            var baseStr = link.url_template.trimmingCharacters(in: .whitespacesAndNewlines)
            var queryParam: String? = nil
            if let comps = URLComponents(string: baseStr), let items = comps.queryItems,
               let match = items.first(where: { $0.value == "{query}" }) {
                queryParam = match.name
                var stripped = comps
                let remaining = items.filter { $0.name != match.name || $0.value != "{query}" }
                stripped.queryItems = remaining.isEmpty ? nil : remaining
                baseStr = stripped.url?.absoluteString ?? baseStr
            } else {
                baseStr = baseStr.replacingOccurrences(of: "{query}", with: "")
            }
            guard let url = SavedShortcut.webURL(baseStr) else {
                report.skipped += 1
                continue
            }
            let record = SavedShortcut(
                id: UUID(),
                title: link.name.isEmpty ? link.keyword : link.name,
                alias: link.keyword,
                target: .web(url),
                pinned: false,
                lastOpened: nil,
                queryParameter: queryParam
            )
            if model.shortcuts.save(record) {
                report.quicklinks += 1
            } else {
                report.skipped += 1
            }
        }

        for folder in bundle.folder_aliases {
            let record = SavedShortcut(
                id: UUID(),
                title: URL(fileURLWithPath: folder.path).lastPathComponent,
                alias: folder.alias,
                target: .folder(folder.path),
                pinned: false,
                lastOpened: nil,
                queryParameter: nil
            )
            if model.shortcuts.save(record) {
                report.aliases += 1
            } else {
                report.skipped += 1
            }
        }

        if !bundle.scripts.isEmpty, let scriptsDir = LauncherScriptFiles.createSuggestedFolder() {
            for script in bundle.scripts {
                let target = scriptsDir.appendingPathComponent(script.filename)
                if FileManager.default.fileExists(atPath: target.path) {
                    report.skipped += 1
                    continue
                }
                do {
                    try script.content.write(to: target, atomically: true, encoding: .utf8)
                    try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: target.path)
                    report.scripts += 1
                } catch {
                    report.skipped += 1
                }
            }
        } else {
            report.skipped += bundle.scripts.count
        }

        if let importedKeybindings = bundle.keybindings_macos, !importedKeybindings.isEmpty {
            _ = model.keybindings.importOverrides(importedKeybindings, globalHotKeyLabel: model.hotKey?.label)
        }

        return report
    }
}

struct MigrationSettingsCard: View {
    @ObservedObject var model: Launcher
    @State private var statusText: String?
    @State private var isError = false
    @State private var busy = false

    var body: some View {
        LumenSettingsCard(title: model.tr("migration.section_title"), icon: "arrow.triangle.2.circlepath", helpID: "help.migration") {
            VStack(alignment: .leading, spacing: 10) {
                Text(model.tr("migration.section_desc"))
                    .font(.system(size: 11.5))
                    .foregroundStyle(SettingsTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    Button(model.tr("migration.import_alfred")) {
                        runImportPicker()
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .disabled(busy)

                    Button(model.tr("migration.export_bundle")) {
                        runExportPicker()
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .disabled(busy)

                    Button(model.tr("migration.import_bundle")) {
                        runImportPicker()
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .disabled(busy)
                }

                if let statusText {
                    Text(statusText)
                        .font(.system(size: 11.5))
                        .foregroundStyle(isError ? SettingsTheme.red : SettingsTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    private func runImportPicker() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        busy = true
        statusText = nil
        isError = false
        model.parseMigrationFile(at: url) { result in
            busy = false
            switch result {
            case .success(let bundle):
                let total = bundle.snippets.count
                    + bundle.quicklinks.count
                    + bundle.folder_aliases.count
                    + bundle.scripts.count
                    + (bundle.keybindings_macos?.count ?? 0)
                guard total > 0 else {
                    isError = false
                    statusText = model.tr("migration.confirm_empty")
                    return
                }
                let alert = NSAlert()
                alert.alertStyle = .informational
                alert.messageText = model.tr("migration.confirm_title")
                alert.informativeText = model.tr("migration.confirm_body", [
                    "source": bundle.source.isEmpty ? url.lastPathComponent : bundle.source,
                    "snippets": "\(bundle.snippets.count)",
                    "quicklinks": "\(bundle.quicklinks.count)",
                    "aliases": "\(bundle.folder_aliases.count)",
                    "scripts": "\(bundle.scripts.count)",
                ])
                alert.addButton(withTitle: model.tr("migration.confirm_action"))
                alert.addButton(withTitle: model.t("取消", "Cancel"))
                guard alert.runModal() == .alertFirstButtonReturn else { return }
                let report = model.applyMigrationBundle(bundle)
                isError = false
                statusText = model.tr("migration.summary", [
                    "snippets": "\(report.snippets)",
                    "quicklinks": "\(report.quicklinks)",
                    "aliases": "\(report.aliases)",
                    "scripts": "\(report.scripts)",
                    "skipped": "\(report.skipped)"
                ])
            case .failure(let err):
                isError = true
                statusText = model.tr("migration.error_invalid", ["reason": err.localizedDescription])
            }
        }
    }

    private func runExportPicker() {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "lumen-config-bundle.json"
        panel.allowedContentTypes = [.json]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            let bundle = LauncherMigration.exportBundle(from: model)
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            let data = try encoder.encode(bundle)
            try data.write(to: url, options: .atomic)
            isError = false
            statusText = model.tr("migration.export_success", ["path": url.path])
        } catch {
            isError = true
            statusText = model.tr("migration.error_invalid", ["reason": error.localizedDescription])
        }
    }
}
