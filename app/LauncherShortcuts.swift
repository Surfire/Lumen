import AppKit
import CryptoKit
import os
import SwiftUI

struct SavedShortcut: Codable, Equatable, Identifiable {
    enum Target: Codable, Equatable {
        case application(String)
        case folder(String)
        case web(URL)
    }

    let id: UUID
    var title: String
    var alias: String
    var target: Target
    var pinned: Bool
    var lastOpened: Date?
    var queryParameter: String? = nil
    var rowID: String { "shortcut:" + id.uuidString }

    var symbol: String {
        switch target {
        case .application: return "app"
        case .folder: return "folder"
        case .web: return "link"
        }
    }

    var detail: String {
        switch target {
        case .application(let identifier): return alias.isEmpty ? identifier : alias
        case .folder(let path): return (path as NSString).abbreviatingWithTildeInPath
        case .web(let url): return url.absoluteString
        }
    }

    var queryLink: LumenHTTPSQueryLink? {
        guard case .web(let url) = target, let queryParameter else { return nil }
        return .init(commandID: rowID, keyword: alias, title: title, baseURL: url, queryKey: queryParameter)
    }

    static func webURL(_ value: String) -> URL? {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.utf8.count <= 4096, let parts = URLComponents(string: trimmed),
              ["https", "http"].contains(parts.scheme?.lowercased() ?? ""),
              let host = parts.host, !host.isEmpty, parts.user == nil, parts.password == nil
        else { return nil }
        return parts.url
    }
}

@MainActor
final class LauncherFrecency {
    private struct Entry: Codable {
        var count: Double
        var lastOpened: Date
    }

    private let defaults: UserDefaults?
    private let key = "launcher.frecency.v1"
    private let queryKey = "launcher.frecency.query.v1"
    private let capacity = 512
    private var entries: [String: Entry]
    private var queryEntries: [String: Entry]

    init(defaults: UserDefaults?) {
        self.defaults = defaults
        entries = defaults?.data(forKey: key).flatMap { try? JSONDecoder().decode([String: Entry].self, from: $0) } ?? [:]
        queryEntries = defaults?.data(forKey: queryKey).flatMap { try? JSONDecoder().decode([String: Entry].self, from: $0) } ?? [:]
    }

    private struct FileIDCache: Sendable {
        static let maxEntries = 2048
        var values: [String: String] = [:]
        var keys: [String] = []
        var head = 0

        mutating func insert(_ id: String, for path: String) {
            if values[path] != nil { return }
            if values.count >= Self.maxEntries {
                let evicted = keys[head]
                keys[head] = path
                head = (head + 1) % Self.maxEntries
                values.removeValue(forKey: evicted)
            } else {
                keys.append(path)
            }
            values[path] = id
        }
    }

    private nonisolated static let fileIDCache = OSAllocatedUnfairLock(initialState: FileIDCache())

    nonisolated static func fileID(_ path: String) -> String {
        if let cached = fileIDCache.withLock({ $0.values[path] }) {
            return cached
        }
        // Do not keep a plaintext list of opened file paths in preferences.
        let id = "file:" + Data(SHA256.hash(data: Data(path.utf8))).base64EncodedString()
        fileIDCache.withLock { $0.insert(id, for: path) }
        return id
    }

    nonisolated static func queryEntryKey(query: String, targetID: String) -> String? {
        let normalized = LaunchCatalog.normalized(query)
        guard !normalized.isEmpty else { return nil }
        let payload = normalized + "\0" + targetID
        return "q:" + Data(SHA256.hash(data: Data(payload.utf8))).base64EncodedString()
    }

    func noteOpened(_ id: String, query: String = "", now: Date = .now) {
        let prior = entries[id].map { $0.count * decay($0.lastOpened, now: now, days: 14) } ?? 0
        entries[id] = Entry(count: min(prior + 1, 64), lastOpened: now)
        if entries.count > capacity {
            let keep = entries.sorted { $0.value.lastOpened > $1.value.lastOpened }.prefix(capacity)
            entries = Dictionary(uniqueKeysWithValues: keep.map { ($0.key, $0.value) })
        }
        if let data = try? JSONEncoder().encode(entries) { defaults?.set(data, forKey: key) }

        if let qKey = Self.queryEntryKey(query: query, targetID: id) {
            let qPrior = queryEntries[qKey].map { $0.count * decay($0.lastOpened, now: now, days: 14) } ?? 0
            queryEntries[qKey] = Entry(count: min(qPrior + 1, 64), lastOpened: now)
            if queryEntries.count > capacity {
                let keep = queryEntries.sorted { $0.value.lastOpened > $1.value.lastOpened }.prefix(capacity)
                queryEntries = Dictionary(uniqueKeysWithValues: keep.map { ($0.key, $0.value) })
            }
            if let data = try? JSONEncoder().encode(queryEntries) { defaults?.set(data, forKey: queryKey) }
        }
    }

    func boost(_ id: String, query: String = "", now: Date = .now) -> Int {
        let globalBoost: Int
        if let entry = entries[id] {
            let frequency = entry.count * decay(entry.lastOpened, now: now, days: 14)
            let recency = decay(entry.lastOpened, now: now, days: 3)
            globalBoost = min(12, Int(3 * log2(1 + frequency) + 4 * recency))
        } else {
            globalBoost = 0
        }
        let queryBoost: Int
        if let qKey = Self.queryEntryKey(query: query, targetID: id), let qEntry = queryEntries[qKey] {
            let frequency = qEntry.count * decay(qEntry.lastOpened, now: now, days: 14)
            let recency = decay(qEntry.lastOpened, now: now, days: 3)
            queryBoost = min(14, Int(4 * log2(1 + frequency) + 6 * recency))
        } else {
            queryBoost = 0
        }
        return globalBoost + queryBoost
    }

    private func decay(_ lastOpened: Date, now: Date, days: Double) -> Double {
        exp2(-max(0, now.timeIntervalSince(lastOpened)) / (86_400 * days))
    }

    func rankFiles(_ hits: [SearchHit], query: String = "") -> [SearchHit] {
        guard hits.count > 1, !entries.isEmpty || !queryEntries.isEmpty else { return hits }
        let now = Date.now
        return hits.enumerated().map { (index: $0.offset, hit: $0.element, rank: $0.offset - boost(Self.fileID($0.element.path), query: query, now: now)) }
            .sorted { ($0.rank, $0.index) < ($1.rank, $1.index) }.map(\.hit)
    }
}

@MainActor
final class ShortcutLibrary: ObservableObject {
    enum SaveResult: Equatable {
        case saved, invalid, aliasInUse(String)
    }

    @Published private(set) var entries: [SavedShortcut]
    @Published var includeOptionalLinks: Bool {
        didSet { defaults?.set(includeOptionalLinks, forKey: Self.optionalLinksKey) }
    }
    private static let optionalLinksKey = "launcher.includeOptionalLinks"
    private let defaults: UserDefaults?
    private let key = "launcher.savedShortcuts.v1"

    init(defaults: UserDefaults?) {
        self.defaults = defaults
        let data = defaults?.data(forKey: key)
        entries = data.flatMap { try? JSONDecoder().decode([SavedShortcut].self, from: $0) } ?? []
        includeOptionalLinks = defaults?.bool(forKey: Self.optionalLinksKey) ?? false
    }

    func save(_ shortcut: SavedShortcut) -> Bool {
        saveResult(shortcut) == .saved
    }

    func saveResult(_ shortcut: SavedShortcut) -> SaveResult {
        var shortcut = shortcut
        shortcut.title = shortcut.title.trimmingCharacters(in: .whitespacesAndNewlines)
        shortcut.alias = shortcut.alias.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !shortcut.title.isEmpty, shortcut.title.count <= 100, shortcut.alias.count <= 80,
              !shortcut.title.contains(where: \.isNewline), !shortcut.alias.contains(where: \.isNewline)
        else { return .invalid }
        switch shortcut.target {
        case .application(let identifier): guard identifier.hasPrefix("app:") else { return .invalid }
        case .folder(let path):
            guard SearchHit.existsOnDisk(at: path, kind: "directory") else { return .invalid }
            let normalizedAlias = shortcut.alias.lowercased()
            if !normalizedAlias.isEmpty {
                let duplicateFolderAlias = entries.contains { entry in
                    guard entry.id != shortcut.id, case .folder = entry.target else { return false }
                    return entry.alias.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == normalizedAlias
                }
                if LumenCommandCatalog.isBuiltInAlias(normalizedAlias, includeOptionalLinks: includeOptionalLinks)
                    || duplicateFolderAlias {
                    return .aliasInUse(normalizedAlias)
                }
            }
        case .web(let url): guard SavedShortcut.webURL(url.absoluteString) == url else { return .invalid }
        }
        if shortcut.queryParameter != nil {
            guard let link = shortcut.queryLink else { return .invalid }
            let keepsAlias = entries.first(where: { $0.id == shortcut.id })?.queryLink?.keyword == link.keyword
            if (!keepsAlias && LumenCommandCatalog.isBuiltInAlias(link.keyword, includeOptionalLinks: includeOptionalLinks))
                || entries.contains(where: { $0.id != shortcut.id && $0.queryLink?.keyword == link.keyword }) {
                return .aliasInUse(link.keyword)
            }
        }
        if let index = entries.firstIndex(where: { $0.id == shortcut.id }) {
            entries[index] = shortcut
        } else {
            guard entries.count < 128 else { return .invalid }
            entries.append(shortcut)
        }
        persist()
        return .saved
    }

    func remove(_ shortcut: SavedShortcut) {
        entries.removeAll { $0.id == shortcut.id }
        persist()
    }

    func togglePin(_ shortcut: SavedShortcut) {
        guard let index = entries.firstIndex(where: { $0.id == shortcut.id }) else { return }
        entries[index].pinned.toggle()
        persist()
    }

    func noteOpened(_ shortcut: SavedShortcut) {
        guard case .folder = shortcut.target,
              let index = entries.firstIndex(where: { $0.id == shortcut.id }) else { return }
        entries[index].lastOpened = .now
        persist()
    }

    var home: [SavedShortcut] {
        let pins = entries.filter(\.pinned)
        let recentProjects = entries.filter {
            if case .folder = $0.target { return !$0.pinned && $0.lastOpened != nil }
            return false
        }.sorted { ($0.lastOpened ?? .distantPast) > ($1.lastOpened ?? .distantPast) }
        return pins + recentProjects.prefix(4)
    }

    func folderShortcut(forAlias rawAlias: String) -> SavedShortcut? {
        let targetAlias = rawAlias.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !targetAlias.isEmpty else { return nil }
        return entries.first { entry in
            guard case .folder = entry.target else { return false }
            let entryAlias = entry.alias.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            return !entryAlias.isEmpty && entryAlias == targetAlias
        }
    }

    func resolveFolderAliasQuery(_ raw: String) -> (shortcut: SavedShortcut, remainder: String)? {
        guard let delimiter = raw.firstIndex(where: \.isWhitespace) else { return nil }
        let keyword = String(raw[..<delimiter]).lowercased()
        guard !keyword.isEmpty,
              !LumenCommandCatalog.isBuiltInAlias(keyword, includeOptionalLinks: includeOptionalLinks),
              !entries.contains(where: { $0.queryLink?.keyword == keyword }),
              let shortcut = folderShortcut(forAlias: keyword) else {
            return nil
        }
        let remainder = String(raw[raw.index(after: delimiter)...])
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return (shortcut, remainder)
    }

    func matches(_ query: String) -> [(record: SavedShortcut, score: Int)] {
        let term = LaunchCatalog.normalized(query)
        guard !term.isEmpty else { return [] }
        return entries.compactMap { record -> (record: SavedShortcut, score: Int)? in
            let fields = [record.title, record.alias]
            let score = fields.map { field -> Int in
                let value = LaunchCatalog.normalized(field)
                if term == value { return 105 }
                guard term.count > 1 else { return 0 }
                if value.hasPrefix(term) { return 80 }
                return value.contains(term) ? 55 : 0
            }.max() ?? 0
            return score == 0 ? nil : (record, score)
        }.sorted { $0.score > $1.score }.prefix(6).map { $0 }
    }

    private func persist() {
        if let data = try? JSONEncoder().encode(entries) { defaults?.set(data, forKey: key) }
    }
}

@MainActor
final class ContextActions: ObservableObject {
    struct Item: Identifiable {
        let id: String
        let title: String
        let symbol: String
        let perform: () -> Void
    }

    @Published private(set) var items: [Item] = []
    @Published private(set) var selected = 0
    var isOpen: Bool { !items.isEmpty }

    func show(_ items: [Item]) {
        selected = 0
        self.items = items
    }

    func close() {
        guard !items.isEmpty else { return }
        items = []
        selected = 0
    }
    func move(_ delta: Int) {
        guard !items.isEmpty, delta != 0 else { return }
        if delta == 1 {
            selected = (selected + 1) % items.count
        } else if delta == -1 {
            selected = (selected - 1 + items.count) % items.count
        } else {
            selected = min(max(selected + delta, 0), items.count - 1)
        }
    }

    func run(_ index: Int? = nil) {
        let index = index ?? selected
        guard items.indices.contains(index) else { return }
        let item = items[index]
        close()
        item.perform()
    }
}

struct QuicklinksView: View {
    @ObservedObject var model: Launcher
    @ObservedObject var library: ShortcutLibrary
    let chooseFolder: (@escaping (URL) -> Void) -> Void

    private enum Kind: String, CaseIterable { case application, folder, web }
    @State private var kind: Kind = .web
    @State private var editing: SavedShortcut?
    @State private var title = ""
    @State private var alias = ""
    @State private var destination = ""
    @State private var queryParameter = ""
    @State private var pinned = false
    @State private var saveResult: ShortcutLibrary.SaveResult?

    var body: some View {
        VStack(alignment: .leading, spacing: SettingsTheme.spacingLG) {
            LumenSettingsCard(title: model.tr("ui.built_in_web_search_a5f494"), icon: "globe") {
                Toggle(model.tr("ui.enable_github_wikipedia_and_google_8ef978"),
                       isOn: $library.includeOptionalLinks)
                Text(model.tr("ui.type_gh_wiki_or_map_9d72ff"))
                    .font(.system(size: 11.5))
                    .foregroundStyle(SettingsTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            LumenSettingsCard(title: model.tr("agent.saved"), icon: "bookmark") {
                if library.entries.isEmpty {
                    LumenSettingsWell {
                        Text(model.tr("ui.no_quicklinks_yet_1defd5"))
                            .font(.system(size: 12.5))
                            .foregroundStyle(SettingsTheme.textSecondary)
                    }
                } else {
                    LumenSettingsWell(padding: 4) {
                        VStack(spacing: 0) {
                            ForEach(Array(library.entries.enumerated()), id: \.element.id) { index, shortcut in
                                if index > 0 { LumenSettingsHairline().padding(.horizontal, 8) }
                                HStack(spacing: 10) {
                                    Label(shortcut.title, systemImage: shortcut.pinned ? "pin.fill" : shortcut.symbol)
                                        .font(.system(size: 12.5, weight: .medium))
                                        .foregroundStyle(SettingsTheme.textPrimary)
                                        .lineLimit(1)
                                    if !shortcut.alias.isEmpty {
                                        Text(shortcut.alias)
                                            .font(.system(size: 11, design: .monospaced))
                                            .foregroundStyle(SettingsTheme.amber)
                                            .padding(.horizontal, 6)
                                            .padding(.vertical, 2)
                                            .background(SettingsTheme.amber.opacity(0.12), in: Capsule())
                                    }
                                    Spacer(minLength: 8)
                                    Button(model.tr("ui.edit_530164")) { edit(shortcut) }
                                        .buttonStyle(LumenSecondaryButtonStyle())
                                        .controlSize(.small)
                                    Button(model.tr("ui.remove_e96390")) {
                                        library.remove(shortcut)
                                        if editing?.id == shortcut.id { reset() }
                                    }
                                    .buttonStyle(LumenSecondaryButtonStyle())
                                    .controlSize(.small)
                                }
                                .padding(.horizontal, 8)
                                .padding(.vertical, 7)
                            }
                        }
                    }
                }
            }

            LumenSettingsCard(title: editing == nil ? model.tr("ui.add_quicklink_129fb3") : model.tr("ui.edit_quicklink_3c78f8"),
                              icon: editing == nil ? "plus.circle" : "pencil.circle",
                              helpID: "help.quicklinks") {
                LabeledContent(model.tr("ui.destination_d42713")) {
                    Picker(model.tr("ui.destination_d42713"), selection: $kind) {
                        Text(model.tr("ui.application_b291be")).tag(Kind.application)
                        Text(model.tr("ui.project_folder_6d4b44")).tag(Kind.folder)
                        Text(model.tr("ui.website_2e8a57")).tag(Kind.web)
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .fixedSize()
                }
                .onChange(of: kind) { _, value in
                    if editing.map(kindOf) != value { destination = "" }
                }

                LumenSettingsHairline()

                HStack(alignment: .top, spacing: 12) {
                    VStack(alignment: .leading, spacing: 5) {
                        fieldLabel(model.tr("quicklinks.name_label"))
                        TextField("", text: $title,
                                  prompt: Text(model.tr("ui.e_g_github_issues_1fee23")))
                            .lumenWellField()
                    }
                    VStack(alignment: .leading, spacing: 5) {
                        fieldLabel(model.tr("ui.search_alias_optional_68722f"))
                        TextField("", text: $alias,
                                  prompt: Text(kind == .folder ? model.tr("ui.e_g_kh_be259c") : model.tr("ui.e_g_gh_03197c")))
                            .lumenWellField()
                    }
                }

                switch kind {
                case .application:
                    LabeledContent(model.tr("ui.application_b291be")) {
                        Picker(model.tr("ui.application_b291be"), selection: $destination) {
                            Text(model.tr("ui.choose_an_app_f8fabc")).tag("")
                            ForEach(model.installedActions) { action in
                                Text(action.title(chinese: model.zh)).tag(action.id)
                            }
                        }
                        .labelsHidden()
                        .frame(maxWidth: 260)
                    }
                case .folder:
                    LabeledContent(model.tr("ui.project_folder_6d4b44")) {
                        HStack(spacing: 8) {
                            Text(destination.isEmpty ? model.tr("ui.none_selected_579894") : (destination as NSString).abbreviatingWithTildeInPath)
                                .font(.system(size: 12))
                                .foregroundStyle(SettingsTheme.textSecondary)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Button(model.tr("settings.choose_c3b69e")) { chooseFolder { destination = IndexScope.folderPath($0) } }
                                .buttonStyle(LumenSecondaryButtonStyle())
                                .controlSize(.small)
                        }
                    }
                    Text(model.tr("ui.alias_optional_e_g_kh_859773"))
                        .font(.system(size: 11.5))
                        .foregroundStyle(SettingsTheme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                case .web:
                    HStack(alignment: .top, spacing: 12) {
                        VStack(alignment: .leading, spacing: 5) {
                            fieldLabel(model.tr("ui.website_url_b32233"))
                            TextField("", text: $destination, prompt: Text(verbatim: "https://example.com"))
                                .lumenWellField()
                        }
                        VStack(alignment: .leading, spacing: 5) {
                            fieldLabel(model.tr("ui.query_parameter_optional_a0f9a1"))
                            TextField("", text: $queryParameter, prompt: Text(verbatim: "q"))
                                .lumenWellField()
                        }
                        .frame(width: 170)
                    }
                    if !queryParameter.isEmpty {
                        Text(model.tr("ui.type_the_alias_and_a_e2de92"))
                            .font(.system(size: 11.5))
                            .foregroundStyle(SettingsTheme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }

                LumenSettingsHairline()

                HStack(spacing: 10) {
                    Toggle(model.tr("ui.pin_to_empty_search_120b4a"), isOn: $pinned)
                        .font(.system(size: 12.5))
                    Spacer()
                    if editing != nil {
                        Button(model.tr("ui.cancel_editing_b8f293")) { reset() }
                            .buttonStyle(LumenSecondaryButtonStyle())
                    }
                    Button(model.tr("agent.save_memory")) { save() }
                        .buttonStyle(LumenPrimaryButtonStyle())
                }

                if case .aliasInUse(let alias) = saveResult {
                    Text(model.tr("shortcuts.alias_in_use", ["alias": "\(alias)"]))
                        .font(.system(size: 12))
                        .foregroundStyle(SettingsTheme.amber)
                } else if saveResult == .invalid {
                    Text(model.tr("ui.check_the_name_alias_or_fb8dcb"))
                        .font(.system(size: 12))
                        .foregroundStyle(SettingsTheme.red)
                }
            }
        }
    }

    private func fieldLabel(_ label: String) -> some View {
        Text(label.uppercased())
            .font(.system(size: 10, weight: .semibold))
            .tracking(0.8)
            .foregroundStyle(SettingsTheme.textTertiary)
    }

    private func kindOf(_ shortcut: SavedShortcut) -> Kind {
        switch shortcut.target {
        case .application: return .application
        case .folder: return .folder
        case .web: return .web
        }
    }

    private func edit(_ shortcut: SavedShortcut) {
        editing = shortcut
        kind = kindOf(shortcut)
        title = shortcut.title
        alias = shortcut.alias
        pinned = shortcut.pinned
        queryParameter = shortcut.queryParameter ?? ""
        switch shortcut.target {
        case .application(let value), .folder(let value): destination = value
        case .web(let url): destination = url.absoluteString
        }
        saveResult = nil
    }

    private func reset() {
        editing = nil
        title = ""
        alias = ""
        destination = ""
        queryParameter = ""
        pinned = false
        saveResult = nil
    }

    private func save() {
        let target: SavedShortcut.Target
        switch kind {
        case .application:
            guard model.installedActions.contains(where: { $0.id == destination }) else { saveResult = .invalid; return }
            target = .application(destination)
        case .folder: target = .folder(destination)
        case .web:
            guard let url = SavedShortcut.webURL(destination) else { saveResult = .invalid; return }
            target = .web(url)
        }
        let parameter = queryParameter.trimmingCharacters(in: .whitespacesAndNewlines)
        let shortcut = SavedShortcut(id: editing?.id ?? UUID(), title: title, alias: alias,
                                     target: target, pinned: pinned, lastOpened: editing?.lastOpened,
                                     queryParameter: kind == .web && !parameter.isEmpty ? parameter : nil)
        let result = library.saveResult(shortcut)
        if result == .saved { reset() } else { saveResult = result }
    }
}
