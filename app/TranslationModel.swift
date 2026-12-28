import Combine
import Foundation
import UniformTypeIdentifiers

struct TranslationCommand: Equatable {
    let raw: String
    let text: String
    let source: TranslationLanguage
    let target: TranslationLanguage
    let unsupportedLanguage: String?

    private static let aliases: [(TranslationLanguage, [String])] = [
        (.simplifiedChinese, ["中", "中文", "汉语", "简中", "简体中文", "chinese", "mandarin", "zh", "zh-cn", "zh-hans", "zho", "chi"]),
        (.traditionalChinese, ["繁", "繁中", "繁体中文", "traditional-chinese", "zh-tw", "zh-hant"]),
        (.english, ["英", "英语", "英文", "english", "en", "eng"]),
        (.french, ["法", "法语", "法文", "french", "français", "fr", "fra"]),
        (.german, ["德", "德语", "德文", "german", "deutsch", "de", "deu"]),
        (.japanese, ["日", "日语", "日文", "japanese", "日本語", "ja", "jp", "jpn"]),
        (.russian, ["俄", "俄语", "俄文", "russian", "русский", "ru", "rus"]),
        (.korean, ["韩", "韩语", "韩文", "korean", "한국어", "ko", "kr", "kor"]),
        (.spanish, ["西", "西语", "西班牙语", "西班牙文", "spanish", "español", "es", "spa"]),
        (.portuguese, ["葡", "葡语", "葡萄牙语", "葡萄牙文", "portuguese", "português", "pt", "por"]),
        (.italian, ["意", "意语", "意大利语", "意大利文", "italian", "italiano", "it", "ita"]),
        (.arabic, ["阿", "阿拉伯语", "阿拉伯文", "arabic", "ar", "ara"]),
    ]

    static func parse(_ raw: String) -> Self? {
        let input = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let (head, tail) = split(input)
        let prefix = head.lowercased()
        var text = tail
        var requested: TranslationLanguage?
        var unsupported: String?
        switch prefix {
        case "翻译", "translate":
            // Keep explicit document filenames (e.g. "translate notes.pdf") searchable.
            if !tail.contains(where: \.isWhitespace),
               let type = UTType(filenameExtension: (tail as NSString).pathExtension),
               type.isDeclared, type.conforms(to: .content) { return nil }
        case "译", "tr":
            let (word, rest) = split(tail)
            // English "it" is common at the start of source text. Italian remains
            // available as tr:it, tr Italian, or tr 意.
            if word.lowercased() != "it", let language = language(for: word) {
                requested = language
                text = rest
            }
        default:
            if prefix.hasPrefix("tr:") || prefix.hasPrefix("译:") || prefix.hasPrefix("译：") {
                let word = String(head.dropFirst(prefix.hasPrefix("tr:") ? 3 : 2))
                requested = language(for: word)
                if requested == nil { unsupported = word }
            } else {
                let stem = prefix.hasPrefix("tr") ? "tr" : "译"
                guard prefix.hasPrefix(stem) else { return nil }
                let attached = String(head.dropFirst(stem.count))
                // Tight aliases must begin with an ideograph, so "tree" and
                // "translate.pdf" keep their normal search behavior.
                guard attached.unicodeScalars.first?.properties.isIdeographic == true,
                      let language = language(for: attached) else { return nil }
                requested = language
            }
        }

        let hasHan = text.unicodeScalars.contains { $0.properties.isIdeographic }
        return Self(raw: raw, text: text,
                    source: requested != nil ? .automatic : (hasHan ? .simplifiedChinese : .english),
                    target: requested ?? (hasHan ? .english : .simplifiedChinese),
                    unsupportedLanguage: unsupported)
    }

    private static func split(_ text: String) -> (String, String) {
        let boundary = text.firstIndex(where: \.isWhitespace) ?? text.endIndex
        let rest = text[boundary...].drop(while: \.isWhitespace)
        return (String(text[..<boundary]), String(rest))
    }

    private static func language(for word: String) -> TranslationLanguage? {
        let alias = word.lowercased()
        return aliases.first { $0.1.contains(alias) }?.0
    }
}

@MainActor
final class TranslationPanelModel: ObservableObject {
    enum Activity: Equatable { case translating, testing, listing, discoveringMira }
    enum Status: Equatable {
        case saved
        case removedProvider
        case removedKey
        case connected
        case models(Int)
        case miraDiscovered(version: String, localModels: Int, cloudProviders: Int, authRequiredNeedsKey: Bool)
        case miraNotFound(detail: String)
        case webSearchSaved
        case webSearchRemovedKey
        case canceled
        case failure(TranslationFailure)
    }

    private struct Preferences: Codable {
        var providers: [TranslationProvider]
        var selected: UUID
        var source: TranslationLanguage
        var target: TranslationLanguage
    }

    @Published private(set) var providers: [TranslationProvider]
    @Published private(set) var selected: UUID
    // Retain the old preference fields for compatibility with existing installs.
    private let source: TranslationLanguage
    private let target: TranslationLanguage
    @Published private(set) var command: TranslationCommand?
    @Published private(set) var output = ""
    @Published private(set) var copied = false
    @Published private(set) var draft: TranslationProvider
    @Published var keyInput = ""
    @Published var shouldFocusKeyField = false
    @Published private(set) var activity: Activity?
    @Published private(set) var status: Status?
    @Published private var discovered: [String] = []
    private var discoveredEndpoint: TranslationEndpoint?
    @Published var translationStyle: TranslationStyle
    @Published var customTranslationPrompt: String

    // Opt-in Agent Web Search & Fetch configuration (#155)
    @Published private(set) var webSearchSettings: AgentWebSearchSettings
    @Published var webSearchKeyInput = ""
    @Published private(set) var webSearchStatus: Status?

    private static let preferenceKey = "translation.preferences.v1"
    static let translationStyleKey = "translation.style.v1"
    static let customTranslationPromptKey = "translation.customPrompt.v1"
    private let defaults: UserDefaults?
    private let client: TranslationClient
    private var work: Task<Void, Never>?
    private var generation = 0
    private var allowLanHttpOverride: Bool?

    var allowLanHttp: Bool {
        allowLanHttpOverride ?? LocalHttpEndpointPolicy.loadAllowLanHttp(from: defaults)
    }

    func syncAllowLanHttp(_ allow: Bool? = nil) {
        allowLanHttpOverride = allow
        objectWillChange.send()
    }

    init(defaults: UserDefaults? = .standard, client: TranslationClient = .init()) {
        self.defaults = defaults
        self.client = client
        let local = TranslationProvider.localOMLX
        let saved = defaults?.data(forKey: Self.preferenceKey)
            .flatMap { try? JSONDecoder().decode(Preferences.self, from: $0) }
        let available = saved?.providers ?? [local]
        let current = available.first(where: { $0.id == saved?.selected }) ?? available.first ?? TranslationProvider()
        providers = available
        selected = current.id
        draft = current
        source = saved?.source ?? .automatic
        let storedTarget = saved?.target ?? .simplifiedChinese
        target = storedTarget == .automatic ? .simplifiedChinese : storedTarget
        translationStyle = TranslationStyle.parse(defaults?.string(forKey: Self.translationStyleKey))
        customTranslationPrompt = TranslationClient.normalizeCustomPrompt(defaults?.string(forKey: Self.customTranslationPromptKey)) ?? ""
        webSearchSettings = AgentWebSearchSettings.load(from: defaults)
    }

    func setTranslationStyle(_ style: TranslationStyle) {
        guard translationStyle != style else { return }
        translationStyle = style
        defaults?.set(style.rawValue, forKey: Self.translationStyleKey)
    }

    func setCustomTranslationPrompt(_ raw: String) {
        let capped = String(raw.unicodeScalars.prefix(TranslationClient.maxCustomPromptChars))
        if customTranslationPrompt != capped {
            customTranslationPrompt = capped
        }
        if let normalized = TranslationClient.normalizeCustomPrompt(capped) {
            defaults?.set(normalized, forKey: Self.customTranslationPromptKey)
        } else {
            defaults?.removeObject(forKey: Self.customTranslationPromptKey)
        }
    }

    func resetCustomTranslationPrompt() {
        customTranslationPrompt = ""
        defaults?.removeObject(forKey: Self.customTranslationPromptKey)
    }

    var needsMiraAuthKeyHighlight: Bool {
        if case .miraDiscovered(_, _, _, let needsKey) = status {
            return needsKey
        }
        return false
    }

    var provider: TranslationProvider? { providers.first { $0.id == selected } }
    typealias StreamingAnswer = @MainActor (String, @escaping TranslationClient.Delta) async throws -> String

    func resolvedProviderCredentials(
        providerID: UUID? = nil,
        modelOverride: String? = nil
    ) -> (provider: TranslationProvider, endpointURL: String, apiKey: String?)? {
        let chosen: TranslationProvider? = if let providerID {
            providers.first(where: { $0.id == providerID }) ?? provider
        } else {
            provider
        }
        guard var chosen else { return nil }
        if let modelOverride {
            let trimmed = modelOverride.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { chosen.model = trimmed }
        }
        guard TranslationClient.isValidModel(chosen.model),
              let endpoint = try? TranslationEndpoint(chosen.endpoint, allowLanHttp: allowLanHttp) else { return nil }
        let key = try? client.secrets.key(provider: chosen.id, endpoint: endpoint)
        return (chosen, endpoint.url.absoluteString, key)
    }

    func fetchAvailableModels(providerID: UUID) async -> [String] {
        guard let target = providers.first(where: { $0.id == providerID }) else { return [] }
        return (try? await client.models(target, allowLanHttp: allowLanHttp)) ?? []
    }

    func answerWithSavedProvider(groundedContext: String? = nil) -> StreamingAnswer? {
        let allowLan = allowLanHttp
        guard let provider, TranslationClient.isValidModel(provider.model),
              (try? TranslationEndpoint(provider.endpoint, allowLanHttp: allowLan)) != nil else { return nil }
        return { [client] question, onDelta in
            try await client.answer(question, groundedContext: groundedContext, provider: provider, allowLanHttp: allowLan, onDelta: onDelta)
        }
    }

    var availableModels: [String] {
        guard let endpoint = try? TranslationEndpoint(draft.endpoint, allowLanHttp: allowLanHttp), endpoint == discoveredEndpoint else { return [] }
        return discovered
    }

    var canTranslate: Bool {
        guard activity == nil, let command, command.unsupportedLanguage == nil, let provider else { return false }
        return TranslationClient.isValidInput(command.text) && TranslationClient.isValidModel(provider.model)
            && (try? TranslationEndpoint(provider.endpoint, allowLanHttp: allowLanHttp)) != nil
    }

    func choose(_ id: UUID) {
        guard activity == nil, let provider = providers.first(where: { $0.id == id }) else { return }
        selected = id
        draft = provider
        resetDraftState()
        output = ""
        store()
    }

    func newProvider() {
        guard activity == nil else { return }
        draft = TranslationProvider()
        resetDraftState()
    }

    func editDraft(_ field: WritableKeyPath<TranslationProvider, String>, value: String) {
        guard activity == nil else { return }
        var next = draft
        next[keyPath: field] = value
        draft = next
    }

    func saveProvider() {
        guard activity == nil else { return }
        do {
            var proposed = draft
            let name = proposed.name.trimmingCharacters(in: .whitespacesAndNewlines)
            guard (1...100).contains(name.utf8.count), !TranslationClient.containsControlCharacters(name) else {
                throw TranslationFailure.invalidProvider
            }
            proposed.name = name
            let endpoint = try TranslationEndpoint(proposed.endpoint, allowLanHttp: allowLanHttp)
            proposed.endpoint = endpoint.url.absoluteString
            proposed.model = proposed.model.trimmingCharacters(in: .whitespacesAndNewlines)
            guard proposed.model.isEmpty || TranslationClient.isValidModel(proposed.model)
            else { throw TranslationFailure.missingModel }
            if !keyInput.isEmpty {
                guard TranslationClient.isValidKey(keyInput) else { throw TranslationFailure.invalidKey }
                try client.secrets.save(keyInput, provider: proposed.id, endpoint: endpoint)
            }
            if let index = providers.firstIndex(where: { $0.id == proposed.id }) {
                providers[index] = proposed
            } else {
                providers.append(proposed)
            }
            selected = proposed.id
            draft = proposed
            keyInput = ""
            shouldFocusKeyField = false
            output = ""
            store()
            status = .saved
        } catch { showFailure(error) }
    }

    var canRemoveProvider: Bool {
        activity == nil && providers.contains { $0.id == draft.id }
    }

    func removeProvider() {
        guard canRemoveProvider else { return }
        do {
            try client.secrets.remove(provider: draft.id)
            providers.removeAll { $0.id == draft.id }
            let next = provider ?? providers.first ?? TranslationProvider()
            selected = next.id
            draft = next
            resetDraftState()
            output = ""
            copied = false
            store()
            status = .removedProvider
        } catch { showFailure(error) }
    }

    var canRemoveKey: Bool {
        guard activity == nil,
              let provider = providers.first(where: { $0.id == draft.id }),
              let endpoint = try? TranslationEndpoint(draft.endpoint, allowLanHttp: allowLanHttp) else { return false }
        return endpoint.url.absoluteString == provider.endpoint
    }

    func removeKey() {
        guard canRemoveKey else { return }
        do {
            try client.secrets.remove(provider: draft.id)
            keyInput = ""
            status = .removedKey
        } catch { showFailure(error) }
    }

    func checkProvider(listModels: Bool) {
        guard activity == nil else { return }
        let provider = draft
        let testKey = keyInput.isEmpty ? nil : keyInput
        let allowLan = allowLanHttp
        discoveredEndpoint = nil
        discovered = []
        start(listModels ? .listing : .testing) { [client] model in
            let models = try await client.models(provider, testKey: testKey, allowLanHttp: allowLan)
            try Task.checkCancellation()
            if listModels {
                model.discoveredEndpoint = try TranslationEndpoint(provider.endpoint, allowLanHttp: allowLan)
                model.discovered = models
                model.status = .models(models.count)
            } else {
                model.status = .connected
            }
        }
    }

    /// Selects the optional custom URL to probe when clicking "Discover Local Mira".
    /// Defaults to `nil` (probing `http://127.0.0.1:8003`) so existing non-Mira loopback presets
    /// like `oMLX` (`127.0.0.1:8000`) or HTTPS cloud providers never divert the Mira probe,
    /// while custom LAN/Tailscale HTTP hosts (under `allowLanHttp`) or custom Mira ports are honored.
    static func preferredMiraProbeBaseURL(draft: TranslationProvider, allowLanHttp: Bool) -> String? {
        let trimmed = draft.endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.lowercased().hasPrefix("http://"),
              LocalHttpEndpointPolicy.isAllowedEndpointURL(trimmed, allowLanHttp: allowLanHttp),
              let parts = URLComponents(string: trimmed),
              let host = parts.host?.lowercased(), !host.isEmpty else {
            return nil
        }
        let isLoopback = (host == "127.0.0.1" || host == "localhost" || host == "::1" || host == "[::1]")
        if !isLoopback {
            return trimmed
        }
        let trimmedName = draft.name.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmedName.caseInsensitiveCompare("Mira") == .orderedSame || parts.port == 8003 {
            return trimmed
        }
        return nil
    }

    private static func compactMiraErrorDetail(_ raw: String?) -> String {
        let trimmed = (raw ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "unreachable" }
        let singleLine = trimmed
            .components(separatedBy: .newlines)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
            .joined(separator: " ")
        if singleLine.count <= 120 { return singleLine }
        return String(singleLine.prefix(117)) + "…"
    }

    /// Explicit user-triggered one-click local/LAN Mira discovery (`GET /.well-known/mira.json`).
    /// Zero startup network probing; runs off the main thread and degrades gracefully on failure.
    func discoverLocalMira() {
        guard activity == nil else { return }
        let allowLan = allowLanHttp
        let probeURL = Self.preferredMiraProbeBaseURL(draft: draft, allowLanHttp: allowLan)
        let pendingKey = keyInput
        shouldFocusKeyField = false
        start(.discoveringMira) { [client] model in
            let result = await client.discoverMira(baseURL: probeURL, allowLanHttp: allowLan)
            try Task.checkCancellation()
            guard result.ok, let disc = result.discovery else {
                model.status = .miraNotFound(detail: Self.compactMiraErrorDetail(result.error))
                return
            }
            let endpoint: TranslationEndpoint
            do {
                endpoint = try TranslationEndpoint(disc.openai_base_url, allowLanHttp: allowLan)
            } catch {
                model.status = .miraNotFound(detail: Self.compactMiraErrorDetail("invalid openai_base_url"))
                return
            }

            let existingIndex = model.providers.firstIndex { existing in
                if existing.name.trimmingCharacters(in: .whitespacesAndNewlines)
                    .caseInsensitiveCompare("Mira") == .orderedSame {
                    return true
                }
                if let ep = try? TranslationEndpoint(existing.endpoint, allowLanHttp: allowLan) {
                    return ep == endpoint
                }
                return false
            }

            var miraProvider: TranslationProvider
            if let existingIndex {
                miraProvider = model.providers[existingIndex]
                miraProvider.name = "Mira"
                miraProvider.endpoint = endpoint.url.absoluteString
                miraProvider.resolvedApiFormat = "openai_chat"
            } else {
                miraProvider = TranslationProvider(
                    name: "Mira",
                    endpoint: endpoint.url.absoluteString,
                    model: "",
                    apiFormat: nil
                )
            }

            if !pendingKey.isEmpty, TranslationClient.isValidKey(pendingKey) {
                try? client.secrets.save(pendingKey, provider: miraProvider.id, endpoint: endpoint)
                model.keyInput = ""
            }

            let savedKey = try? client.secrets.key(provider: miraProvider.id, endpoint: endpoint)
            let hasSavedKey = !(savedKey ?? "").isEmpty

            if let existingIndex {
                model.providers[existingIndex] = miraProvider
            } else {
                model.providers.append(miraProvider)
            }
            model.selected = miraProvider.id
            model.draft = miraProvider
            model.output = ""
            model.store()

            if disc.auth_required && !hasSavedKey {
                model.discoveredEndpoint = nil
                model.discovered = []
                model.shouldFocusKeyField = true
                model.status = .miraDiscovered(
                    version: disc.version,
                    localModels: disc.local_models,
                    cloudProviders: disc.cloud_providers,
                    authRequiredNeedsKey: true
                )
                return
            }

            let fetchedModels = (try? await client.models(miraProvider, allowLanHttp: allowLan)) ?? []
            try Task.checkCancellation()
            if !fetchedModels.isEmpty {
                model.discoveredEndpoint = endpoint
                model.discovered = fetchedModels
                if miraProvider.model.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    miraProvider.model = fetchedModels[0]
                    if let idx = model.providers.firstIndex(where: { $0.id == miraProvider.id }) {
                        model.providers[idx] = miraProvider
                    }
                    model.draft = miraProvider
                    model.store()
                }
            }
            model.shouldFocusKeyField = false
            model.status = .miraDiscovered(
                version: disc.version,
                localModels: disc.local_models,
                cloudProviders: disc.cloud_providers,
                authRequiredNeedsKey: false
            )
        }
    }

    // MARK: - Agent Web Search & Fetch Settings (#155)

    var hasWebSearchApiKey: Bool {
        webSearchSettings.storedApiKey(in: client.secrets) != nil
    }

    func setWebToolsEnabled(_ enabled: Bool) {
        var next = webSearchSettings
        next.enabled = enabled
        next.allowWebFetch = enabled
        webSearchSettings = next
        next.save(to: defaults)
        webSearchStatus = nil
    }

    func setWebSearchProvider(_ provider: AgentWebSearchProvider) {
        var next = webSearchSettings
        next.resolvedProvider = provider
        webSearchSettings = next
        webSearchKeyInput = ""
        next.save(to: defaults)
        webSearchStatus = nil
    }

    func editWebSearchBaseURL(_ raw: String) {
        var next = webSearchSettings
        next.baseUrl = raw
        webSearchSettings = next
    }

    func saveWebSearchSettings() {
        do {
            var next = webSearchSettings
            let validatedURL = try AgentWebSearchSettings.validateBaseURL(next.baseUrl, allowLanHttp: allowLanHttp)
            next.baseUrl = validatedURL
            if !webSearchKeyInput.isEmpty {
                try next.saveApiKey(webSearchKeyInput, in: client.secrets)
                webSearchKeyInput = ""
            }
            webSearchSettings = next
            next.save(to: defaults)
            webSearchStatus = .webSearchSaved
        } catch {
            webSearchStatus = .failure(error as? TranslationFailure ?? .invalidEndpoint)
        }
    }

    func removeWebSearchKey() {
        do {
            try webSearchSettings.removeApiKey(in: client.secrets)
            webSearchKeyInput = ""
            webSearchStatus = .webSearchRemovedKey
            objectWillChange.send()
        } catch {
            webSearchStatus = .failure(error as? TranslationFailure ?? .keychain)
        }
    }

    func resolvedAgentWebSearchPayload() -> AgentWebSearchPayload? {
        webSearchSettings.toPayload(secrets: client.secrets, allowLanHttp: allowLanHttp)
    }

    func translate() {
        guard canTranslate, let command, let provider else { return }
        let allowLan = allowLanHttp
        let style = translationStyle
        let customPrompt = TranslationClient.normalizeCustomPrompt(customTranslationPrompt)
        output = ""
        copied = false
        start(.translating) { [client] model in
            let result = try await client.translate(command.text, source: command.source, target: command.target,
                                                    provider: provider, style: style, customPrompt: customPrompt,
                                                    allowLanHttp: allowLan) { [weak model] delta in
                guard !Task.isCancelled, let model, model.command == command else { return }
                model.output += delta
            }
            try Task.checkCancellation()
            guard model.command == command else { return }
            model.output = result
        }
    }

    func setCommand(_ next: TranslationCommand?) {
        guard command != next else { return }
        if activity == .translating { cancel() }
        command = next
        output = ""
        copied = false
        if activity == nil { status = nil }
    }

    func noteCopied() { copied = true }

    func endSettingsSession() {
        if activity == .testing || activity == .listing || activity == .discoveringMira { cancel() }
        keyInput = ""
        webSearchKeyInput = ""
        shouldFocusKeyField = false
    }

    func cancel() {
        guard work != nil else { return }
        generation += 1
        work?.cancel()
        work = nil
        if activity == .translating { output = "" }
        activity = nil
        status = .canceled
    }

    private func start(_ activity: Activity,
                       perform: @escaping @MainActor (TranslationPanelModel) async throws -> Void) {
        generation += 1
        let current = generation
        self.activity = activity
        status = nil
        work = Task { [weak self] in
            guard let self else { return }
            do { try await perform(self) }
            catch {
                if !Task.isCancelled, self.generation == current {
                    if activity == .translating { self.output = "" }
                    self.showFailure(error)
                }
            }
            if self.generation == current {
                self.work = nil
                self.activity = nil
            }
        }
    }

    private func resetDraftState() {
        keyInput = ""
        shouldFocusKeyField = false
        discoveredEndpoint = nil
        discovered = []
        status = nil
    }

    private func showFailure(_ error: Error) {
        status = .failure(error as? TranslationFailure ?? .transport)
    }

    private func store() {
        let prefs = Preferences(providers: providers, selected: selected, source: source, target: target)
        if let data = try? JSONEncoder().encode(prefs) {
            defaults?.set(data, forKey: Self.preferenceKey)
        }
    }
}
