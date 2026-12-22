import Foundation
import SwiftUI

// MARK: - Loopback & Opt-In Private LAN Endpoint Validation & Config

/// Validates that an embedding endpoint strictly targets loopback HTTP (`127.0.0.1`, `[::1]`, `localhost`)
/// or a local absolute `unix:///path/to.sock` socket, matching Rust `local_openai::validate_loopback_url`.
func isLoopbackEndpointURL(_ raw: String) -> Bool {
    TextEmbeddingBackendConfig.isLoopbackEndpointURL(raw)
}

struct TextEmbeddingBackendConfig: Codable, Equatable, Sendable {
    enum Mode: String, Codable, CaseIterable, Identifiable, Sendable {
        case builtin
        case localOpenAI

        var id: Self { self }
    }

    static let defaultsKey = "launcher.textEmbeddingBackend.v1"
    static let allowLanHttpDefaultsKey = LocalHttpEndpointPolicy.allowLanHttpDefaultsKey
    static let defaultBaseURL = "http://127.0.0.1:8000/v1"

    var mode: Mode
    var baseURL: String
    var model: String
    var dimensions: Int?
    var signature: String?

    init(
        mode: Mode = .builtin,
        baseURL: String = Self.defaultBaseURL,
        model: String = "",
        dimensions: Int? = nil,
        signature: String? = nil
    ) {
        self.mode = mode
        self.baseURL = baseURL
        self.model = model
        self.dimensions = dimensions
        self.signature = signature
    }

    var trimmedBaseURL: String {
        baseURL.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var trimmedModel: String {
        model.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var hasValidModelName: Bool {
        let m = trimmedModel
        return !m.isEmpty && m.utf8.count <= 256 && !m.contains(where: Self.isControlScalar)
    }

    var isValidLocalOpenAI: Bool {
        isValidLocalOpenAI(allowLanHttp: false)
    }

    func isValidLocalOpenAI(allowLanHttp: Bool) -> Bool {
        mode == .localOpenAI && Self.isAllowedEndpointURL(trimmedBaseURL, allowLanHttp: allowLanHttp) && hasValidModelName
    }

    var openAICliArguments: [String] {
        openAICliArguments(allowLanHttp: false)
    }

    func openAICliArguments(allowLanHttp: Bool) -> [String] {
        guard isValidLocalOpenAI(allowLanHttp: allowLanHttp) else { return [] }
        var args = ["--openai-url", trimmedBaseURL, "--openai-model", trimmedModel]
        if allowLanHttp {
            args.append("--allow-lan-http")
        }
        return args
    }

    static func loadAllowLanHttp(from defaults: UserDefaults?) -> Bool {
        LocalHttpEndpointPolicy.loadAllowLanHttp(from: defaults)
    }

    static func saveAllowLanHttp(_ allow: Bool, to defaults: UserDefaults?) {
        LocalHttpEndpointPolicy.saveAllowLanHttp(allow, to: defaults)
    }

    static func load(from defaults: UserDefaults?) -> TextEmbeddingBackendConfig {
        guard let data = defaults?.data(forKey: defaultsKey),
              let decoded = try? JSONDecoder().decode(TextEmbeddingBackendConfig.self, from: data) else {
            return TextEmbeddingBackendConfig()
        }
        return decoded
    }

    func save(to defaults: UserDefaults?) {
        guard let defaults, let data = try? JSONEncoder().encode(self) else { return }
        defaults.set(data, forKey: Self.defaultsKey)
    }

    static func isLoopbackEndpointURL(_ raw: String) -> Bool {
        isAllowedEndpointURL(raw, allowLanHttp: false)
    }

    /// Validates an `http://` (or `unix://`) local embedding/AI endpoint URL against `allowLanHttp`.
    /// Delegates to `LocalHttpEndpointPolicy` (single source of truth shared with TranslationClient).
    static func isAllowedEndpointURL(_ raw: String, allowLanHttp: Bool) -> Bool {
        LocalHttpEndpointPolicy.isAllowedEndpointURL(raw, allowLanHttp: allowLanHttp)
    }

    /// Validates an already-extracted host string (unbracketed or bracketed IPv6 literal,
    /// strict IPv4 literal, or hostname) for plaintext `http://` under `allowLanHttp`.
    static func isAllowedLocalHTTPHost(_ host: String, allowLanHttp: Bool) -> Bool {
        LocalHttpEndpointPolicy.isAllowedLocalHTTPHost(host, allowLanHttp: allowLanHttp)
    }

    private static func isControlScalar(_ ch: Character) -> Bool {
        ch.unicodeScalars.contains { $0.value < 0x20 || $0.value == 0x7F }
    }
}

// MARK: - Text Embedding Engine Card

struct TextEmbeddingEngineCard: View {
    @ObservedObject var model: Launcher
    @ObservedObject var assets: GemmaAssetManager
    @Binding var showAdvanced: Bool
    let onGemmaInstalled: (GemmaComponent) -> Void
    var onPrepareGemmaUninstall: (@MainActor (Bool, Bool) async -> Void)? = nil
    var onGemmaUninstalled: (GemmaUninstallResult) -> Void = { _ in }

    @State private var draft = TextEmbeddingBackendConfig()
    @State private var discoveredModels: [String] = []
    @State private var fetchingModels = false
    @State private var testingConnection = false
    @State private var fetchError: String?
    @State private var verificationResult: VerificationResult?

    private struct VerificationResult: Equatable {
        let baseURL: String
        let model: String
        let succeeded: Bool
        let dimensions: Int?
        let signature: String?
        let message: String
    }

    private var urlValid: Bool {
        TextEmbeddingBackendConfig.isAllowedEndpointURL(draft.baseURL, allowLanHttp: model.allowLanHttp)
    }

    private var draftValidLocalOpenAI: Bool {
        draft.isValidLocalOpenAI(allowLanHttp: model.allowLanHttp)
    }

    private var activeMatchesDraft: Bool {
        let saved = model.textEmbeddingBackend
        return saved.mode == draft.mode
            && saved.trimmedBaseURL == draft.trimmedBaseURL
            && saved.trimmedModel == draft.trimmedModel
    }

    private var currentVerification: VerificationResult? {
        guard let verificationResult,
              verificationResult.baseURL == draft.trimmedBaseURL,
              verificationResult.model == draft.trimmedModel else {
            return nil
        }
        return verificationResult
    }

    private var canApplyLocalOpenAI: Bool {
        draftValidLocalOpenAI && !testingConnection && !fetchingModels && !activeMatchesDraft
    }

    private var canSwitchToBuiltin: Bool {
        draft.mode == .builtin && model.textEmbeddingBackend.mode != .builtin
    }

    var body: some View {
        LumenSettingsCard(
            title: model.tr("settings.text_embedding_engine_5d54c5"),
            icon: "cpu",
            helpID: "help.local_embeddings",
            trailing: { headerStatusPill }
        ) {
            GemmaAssetSettings(
                launcher: model,
                assets: assets,
                scope: .textOnly,
                showAdvancedDisclosure: false,
                installed: onGemmaInstalled,
                prepareUninstall: onPrepareGemmaUninstall,
                uninstalled: onGemmaUninstalled
            )

            DisclosureGroup(model.tr("gemma.advanced_title"), isExpanded: $showAdvanced) {
                VStack(alignment: .leading, spacing: 12) {
                    GemmaAdvancedControls(
                        launcher: model,
                        assets: assets,
                        scope: .textOnly,
                        installed: onGemmaInstalled
                    )

                    LumenSettingsHairline()

                    modeSelector

                    switch draft.mode {
                    case .builtin:
                        if canSwitchToBuiltin {
                            LumenSettingsWell {
                                HStack(spacing: 10) {
                                    Text(model.tr("settings.document_search_currently_uses_a_3e1e83"))
                                        .font(.system(size: 12))
                                        .foregroundStyle(SettingsTheme.textSecondary)
                                        .fixedSize(horizontal: false, vertical: true)
                                    Spacer(minLength: 8)
                                    Button(model.tr("ui.apply_cfea41")) {
                                        var next = draft
                                        next.mode = .builtin
                                        model.applyTextEmbeddingBackend(next)
                                    }
                                    .buttonStyle(LumenPrimaryButtonStyle())
                                    .accessibilityIdentifier("settings.embedding.apply")
                                }
                            }
                        }
                    case .localOpenAI:
                        localOpenAIBody
                    }
                }
                .padding(.top, 8)
            }
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(SettingsTheme.textSecondary)

            LumenSettingsWell(padding: 10) {
                HStack(alignment: .center, spacing: 10) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(model.tr("settings.network.allow_lan_http_title"))
                            .font(.system(size: 12.5, weight: .medium))
                            .foregroundStyle(SettingsTheme.textPrimary)
                        Text(model.tr("settings.network.allow_lan_http_desc"))
                            .font(.system(size: 11.5))
                            .foregroundStyle(SettingsTheme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 8)
                    Toggle(
                        model.tr("settings.network.allow_lan_http_title"),
                        isOn: Binding(
                            get: { model.allowLanHttp },
                            set: { model.setAllowLanHttp($0) }
                        )
                    )
                    .labelsHidden()
                    .accessibilityIdentifier("settings.network.allow-lan-http")
                }
            }
        }
        .onAppear {
            syncFromModel()
            if model.textEmbeddingBackend.mode == .localOpenAI {
                showAdvanced = true
            }
        }
        .onChange(of: model.textEmbeddingBackend) { oldValue, newValue in
            if draft.mode == oldValue.mode && draft.trimmedBaseURL == oldValue.trimmedBaseURL
                && draft.trimmedModel == oldValue.trimmedModel {
                draft = newValue
            }
        }
    }

    // MARK: - Header Pill

    @ViewBuilder private var headerStatusPill: some View {
        let active = model.textEmbeddingBackend
        switch active.mode {
        case .builtin:
            switch model.localModelState {
            case .ready:
                LumenStatusPill(text: model.tr("settings.gemma_2_ready_3e6a69"), color: SettingsTheme.green)
            case .checking:
                LumenStatusPill(text: model.tr("settings.verifying_691f43"), color: SettingsTheme.amber)
            case .available:
                LumenStatusPill(text: model.tr("gemma.installed_badge"), color: SettingsTheme.green)
            case .unavailable, .unchecked:
                if assets.textInstalled {
                    LumenStatusPill(text: model.tr("gemma.installed_badge"), color: SettingsTheme.green)
                } else {
                    LumenStatusPill(text: model.tr("settings.not_installed_5cc41c"), color: SettingsTheme.textTertiary)
                }
            }
        case .localOpenAI:
            if let verified = currentVerification, verified.succeeded {
                let label = verified.dimensions.map { model.tr("embedding.mac.verified_dim", ["dim": "\($0)"]) }
                    ?? model.tr("settings.verified_aed3b8")
                LumenStatusPill(text: label, color: SettingsTheme.green)
            } else if model.localModelState == .ready {
                let label = active.dimensions.map { model.tr("embedding.mac.ready_dim", ["dim": "\($0)"]) }
                    ?? model.tr("settings.ready_20c7c5")
                LumenStatusPill(text: label, color: SettingsTheme.green)
            } else if model.localModelState == .checking {
                LumenStatusPill(text: model.tr("settings.checking_820d60"), color: SettingsTheme.amber)
            } else if case .unavailable = model.localModelState {
                LumenStatusPill(text: model.tr("settings.unavailable_2c9c1f"), color: SettingsTheme.red)
            } else {
                LumenStatusPill(text: model.tr("settings.local_server_e1aa85"), color: SettingsTheme.amber)
            }
        }
    }

    // MARK: - Segmented Backend Selector

    private var modeSelector: some View {
        HStack(spacing: 3) {
            modeOption(.builtin, title: model.tr("settings.built_in_gemma_2_bcfa53"),
                       identifier: "settings.embedding.mode.builtin")
            modeOption(.localOpenAI, title: model.tr("settings.local_server_omlx_ollama_2b7aa2"),
                       identifier: "settings.embedding.mode.localOpenAI")
        }
        .padding(3)
        .background(
            RoundedRectangle(cornerRadius: SettingsTheme.cornerMD, style: .continuous)
                .fill(SettingsTheme.wellBackground)
        )
    }

    private func modeOption(_ mode: TextEmbeddingBackendConfig.Mode, title: String, identifier: String) -> some View {
        let selected = draft.mode == mode
        return Button {
            withAnimation(.easeInOut(duration: 0.15)) {
                draft.mode = mode
            }
        } label: {
            Text(title)
                .font(.system(size: 12, weight: selected ? .semibold : .medium))
                .foregroundStyle(selected ? SettingsTheme.navActiveTitle : SettingsTheme.textSecondary)
                .lineLimit(1)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 7)
                .background(
                    RoundedRectangle(cornerRadius: SettingsTheme.cornerSM, style: .continuous)
                        .fill(selected ? SettingsTheme.navActiveBackground : Color.clear)
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier(identifier)
    }

    // MARK: - Local OpenAI Endpoint

    @ViewBuilder private var localOpenAIBody: some View {
        VStack(alignment: .leading, spacing: 12) {
            // Quick presets
            HStack(spacing: 8) {
                Text(model.tr("settings.presets_689128").uppercased())
                    .font(.system(size: 10, weight: .semibold))
                    .tracking(0.8)
                    .foregroundStyle(SettingsTheme.textTertiary)
                presetChip("oMLX (:8000)", url: "http://127.0.0.1:8000/v1")
                presetChip("Ollama (:11434)", url: "http://127.0.0.1:11434/v1")
                Spacer()
            }

            // Endpoint URL
            VStack(alignment: .leading, spacing: 5) {
                Text(
                    (model.allowLanHttp
                        ? model.tr("embedding.mac.endpoint_label")
                        : model.tr("settings.endpoint_url_loopback_only_91e572")
                    ).uppercased()
                )
                    .font(.system(size: 10, weight: .semibold))
                    .tracking(0.8)
                    .foregroundStyle(SettingsTheme.textTertiary)
                HStack(spacing: 8) {
                    TextField(
                        model.tr("settings.endpoint_url_65aaaa"),
                        text: $draft.baseURL,
                        prompt: Text(verbatim: model.allowLanHttp ? "http://192.168.1.50:11434/v1" : "http://127.0.0.1:8000/v1")
                    )
                    .lumenWellField()
                    .accessibilityIdentifier("settings.embedding.openai-url")

                    Button(model.tr("settings.fetch_models_235d8e")) {
                        fetchModels()
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .disabled(!urlValid || fetchingModels || testingConnection)
                    .accessibilityIdentifier("settings.embedding.fetch-models")
                }
                if !draft.trimmedBaseURL.isEmpty && !urlValid {
                    Text(model.allowLanHttp
                        ? model.tr("embedding.mac.lan_allowed_hint")
                        : model.tr("embedding.mac.loopback_only_hint")
                    )
                    .font(.system(size: 11))
                    .foregroundStyle(SettingsTheme.red)
                    .fixedSize(horizontal: false, vertical: true)
                }
            }

            // Model ID + discovered menu
            VStack(alignment: .leading, spacing: 5) {
                HStack {
                    Text(model.tr("settings.embedding_model_id_4668c8").uppercased())
                        .font(.system(size: 10, weight: .semibold))
                        .tracking(0.8)
                        .foregroundStyle(SettingsTheme.textTertiary)
                    Spacer()
                    if !discoveredModels.isEmpty {
                        Menu(model.tr("embedding.mac.discovered_count", ["count": "\(discoveredModels.count)"])) {
                            ForEach(discoveredModels, id: \.self) { id in
                                Button {
                                    draft.model = id
                                } label: {
                                    Text(verbatim: id)
                                }
                            }
                        }
                        .menuStyle(.borderlessButton)
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(SettingsTheme.amber)
                    }
                }
                TextField(
                    model.tr("settings.model_id_c7eb22"),
                    text: $draft.model,
                    prompt: Text(verbatim: "text-embedding-3-small / bge-m3 / nomic-embed-text")
                )
                .lumenWellField()
                .accessibilityIdentifier("settings.embedding.openai-model")
            }

            if let fetchError {
                Text(fetchError)
                    .font(.system(size: 11.5))
                    .foregroundStyle(SettingsTheme.red)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let verification = currentVerification {
                HStack(spacing: 8) {
                    LumenStatusPill(
                        text: verification.succeeded
                            ? (verification.dimensions.map { model.tr("embedding.mac.verified_dim", ["dim": "\($0)"]) }
                               ?? model.tr("settings.verified_aed3b8"))
                            : model.tr("settings.failed_09fef5"),
                        color: verification.succeeded ? SettingsTheme.green : SettingsTheme.red
                    )
                    Text(verification.message)
                        .font(.system(size: 11.5))
                        .foregroundStyle(verification.succeeded ? SettingsTheme.textSecondary : SettingsTheme.red)
                        .lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }

            // Actions
            HStack(spacing: 8) {
                Button {
                    testConnection()
                } label: {
                    HStack(spacing: 6) {
                        if testingConnection {
                            ProgressView().controlSize(.mini)
                        }
                        Text(model.tr("settings.test_connection_580f6a"))
                    }
                }
                .buttonStyle(LumenSecondaryButtonStyle())
                .disabled(!draftValidLocalOpenAI || testingConnection || fetchingModels)
                .accessibilityIdentifier("settings.embedding.test")

                if fetchingModels {
                    ProgressView().controlSize(.small)
                }

                Spacer()

                Button(model.tr("ui.apply_cfea41")) {
                    applyDraft()
                }
                .buttonStyle(LumenPrimaryButtonStyle())
                .disabled(!canApplyLocalOpenAI && currentVerification?.succeeded != true)
                .accessibilityIdentifier("settings.embedding.apply")
            }

            // Privacy & decoupling explanation
            LumenSettingsWell(padding: 10) {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "lock.shield")
                        .font(.system(size: 12))
                        .foregroundStyle(SettingsTheme.amber)
                        .padding(.top, 1)
                        .accessibilityHidden(true)
                    Text(model.allowLanHttp
                        ? model.tr("embedding.mac.lan_enabled_notice")
                        : model.tr("settings.strictly_loopback_only_127_0_6ddfee")
                    )
                    .font(.system(size: 11.5))
                    .foregroundStyle(SettingsTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    private func presetChip(_ title: String, url: String) -> some View {
        let selected = draft.trimmedBaseURL == url
        return Button(title) {
            draft.baseURL = url
            fetchError = nil
        }
        .buttonStyle(.plain)
        .font(.system(size: 11, weight: selected ? .semibold : .medium))
        .foregroundStyle(selected ? SettingsTheme.amber : SettingsTheme.textSecondary)
        .padding(.horizontal, 9)
        .padding(.vertical, 4)
        .background(
            Capsule().fill(selected ? SettingsTheme.amber.opacity(0.14) : SettingsTheme.wellBackground)
        )
        .overlay(
            Capsule().strokeBorder(selected ? SettingsTheme.amber.opacity(0.35) : SettingsTheme.wellBorder, lineWidth: 0.75)
                .allowsHitTesting(false)
        )
    }

    // MARK: - Actions

    private func syncFromModel() {
        let saved = model.textEmbeddingBackend
        draft = saved
    }

    private func fetchModels() {
        let targetURL = draft.trimmedBaseURL
        guard TextEmbeddingBackendConfig.isAllowedEndpointURL(targetURL, allowLanHttp: model.allowLanHttp) else { return }
        fetchingModels = true
        fetchError = nil
        Task { @MainActor in
            let result = await model.fetchOpenAIEmbeddingModels(url: targetURL)
            fetchingModels = false
            switch result {
            case .success(let models):
                discoveredModels = models
                if draft.trimmedModel.isEmpty, let first = models.first {
                    draft.model = first
                }
                if models.isEmpty {
                    fetchError = model.tr("settings.the_server_returned_no_models_5bb9ea")
                }
            case .failure(let error):
                discoveredModels = []
                fetchError = error.detail
            }
        }
    }

    private func testConnection() {
        let targetURL = draft.trimmedBaseURL
        let targetModel = draft.trimmedModel
        guard draftValidLocalOpenAI else { return }
        testingConnection = true
        fetchError = nil
        Task { @MainActor in
            let result = await model.verifyOpenAIEmbeddingEndpoint(url: targetURL, model: targetModel)
            testingConnection = false
            switch result {
            case .success(let status):
                if status.available && status.verified {
                    draft.dimensions = status.dimensions
                    draft.signature = status.signature
                    let sigNote = status.signature ?? targetModel
                    verificationResult = VerificationResult(
                        baseURL: targetURL,
                        model: targetModel,
                        succeeded: true,
                        dimensions: status.dimensions,
                        signature: status.signature,
                        message: model.tr("embedding.mac.connected_apply", ["sig": "\(sigNote)"])
                    )
                } else {
                    let detail = status.diagnostic ?? model.tr("settings.endpoint_verification_failed_3e93e7")
                    verificationResult = VerificationResult(
                        baseURL: targetURL,
                        model: targetModel,
                        succeeded: false,
                        dimensions: nil,
                        signature: nil,
                        message: detail
                    )
                }
            case .failure(let error):
                verificationResult = VerificationResult(
                    baseURL: targetURL,
                    model: targetModel,
                    succeeded: false,
                    dimensions: nil,
                    signature: nil,
                    message: error.detail
                )
            }
        }
    }

    private func applyDraft() {
        guard draftValidLocalOpenAI else { return }
        var next = TextEmbeddingBackendConfig(
            mode: .localOpenAI,
            baseURL: draft.trimmedBaseURL,
            model: draft.trimmedModel,
            dimensions: currentVerification?.succeeded == true ? currentVerification?.dimensions : nil,
            signature: currentVerification?.succeeded == true ? currentVerification?.signature : nil
        )
        if next.dimensions == nil && model.textEmbeddingBackend.trimmedBaseURL == next.baseURL
            && model.textEmbeddingBackend.trimmedModel == next.model {
            next.dimensions = model.textEmbeddingBackend.dimensions
            next.signature = model.textEmbeddingBackend.signature
        }
        model.applyTextEmbeddingBackend(next)
    }
}
