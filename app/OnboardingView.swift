import AppKit
import ApplicationServices
import SwiftUI

/// Persisted completion flag & window controller for the dismissible 3-step 60-second First-Run Onboarding.
@MainActor
final class OnboardingWindowController: NSObject, NSWindowDelegate {
    static let completedDefaultsKey = "onboarding.completed.v1"

    private var window: NSWindow?
    private let defaults: UserDefaults?

    init(defaults: UserDefaults?) {
        self.defaults = defaults
    }

    static func shouldPresentOnLaunch(
        defaults: UserDefaults?,
        hasExistingDatabase: Bool,
        hasConfiguredContentRoots: Bool,
        isSmokeRun: Bool
    ) -> Bool {
        guard !isSmokeRun else { return false }
        if defaults?.bool(forKey: completedDefaultsKey) == true { return false }
        if hasExistingDatabase || hasConfiguredContentRoots {
            defaults?.set(true, forKey: completedDefaultsKey)
            return false
        }
        return true
    }

    func markCompleted() {
        defaults?.set(true, forKey: Self.completedDefaultsKey)
    }

    func show(
        model: Launcher,
        translation: TranslationPanelModel,
        windowManagement: WindowManagement,
        recordShortcut: @escaping (NSEvent) -> Void,
        onComplete: @escaping ([String], String?) -> Void
    ) {
        if window == nil {
            let win = NSPanel(
                contentRect: NSRect(x: 0, y: 0, width: 580, height: 470),
                styleMask: [.titled, .closable, .fullSizeContentView],
                backing: .buffered,
                defer: false
            )
            win.title = model.tr("onboarding.welcome")
            win.titlebarAppearsTransparent = true
            win.titleVisibility = .hidden
            win.isReleasedWhenClosed = false
            win.hidesOnDeactivate = false
            win.delegate = self
            win.center()
            let view = OnboardingView(
                model: model,
                translation: translation,
                windowManagement: windowManagement,
                recordShortcut: recordShortcut,
                onDismiss: { [weak self] in
                    self?.markCompleted()
                    self?.window?.close()
                },
                onFinish: { [weak self] selectedFolders, aiPreset in
                    self?.markCompleted()
                    onComplete(selectedFolders, aiPreset)
                    self?.window?.close()
                }
            )
            win.contentView = NSHostingView(rootView: view)
            window = win
        }
        NSApp.activate(ignoringOtherApps: true)
        window?.makeKeyAndOrderFront(nil)
    }

    func windowWillClose(_ notification: Notification) {
        markCompleted()
    }
}

@MainActor
struct OnboardingView: View {
    @Environment(\.colorSchemeContrast) private var contrast
    @ObservedObject var model: Launcher
    @ObservedObject var translation: TranslationPanelModel
    @ObservedObject var windowManagement: WindowManagement
    let recordShortcut: (NSEvent) -> Void
    let onDismiss: () -> Void
    let onFinish: ([String], String?) -> Void

    @State private var step = 0
    @State private var includeDocuments = true
    @State private var includeDesktop = true
    @State private var extraFolders: [String] = []
    @State private var aiChoice: String = "later"
    @State private var accessibilityTrusted = AXIsProcessTrusted()

    private var chinese: Bool { model.zh }

    private var documentsPath: String {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Documents").path
    }
    private var desktopPath: String {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Desktop").path
    }

    var body: some View {
        VStack(spacing: 0) {
            // Top Brand Header (preserves Lumen's origami deer icon)
            HStack(spacing: 12) {
                Image(nsImage: NSApp.applicationIconImage)
                    .resizable()
                    .interpolation(.high)
                    .frame(width: 40, height: 40)
                    .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(tr("onboarding.welcome"))
                        .font(.system(size: 18, weight: .bold))
                        .foregroundStyle(LumenTheme.textPrimary)
                    Text(tr("onboarding.subtitle"))
                        .font(.system(size: 12))
                        .foregroundStyle(LumenTheme.textSecondary)
                }
                Spacer()
                stepIndicator
            }
            .padding(.horizontal, 24)
            .padding(.top, 34)
            .padding(.bottom, 16)

            LumenSettingsHairline()

            // Step Content
            Group {
                switch step {
                case 0:
                    hotkeyStep
                case 1:
                    foldersStep
                default:
                    aiAndPermissionsStep
                }
            }
            .padding(24)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)

            LumenSettingsHairline()

            // Footer Navigation
            HStack(spacing: 10) {
                Button(tr("common.skip"), action: onDismiss)
                    .buttonStyle(LumenSecondaryButtonStyle())
                    .accessibilityIdentifier("onboarding-skip")
                Spacer()
                if step > 0 {
                    Button(tr("common.back")) { step -= 1 }
                        .buttonStyle(LumenSecondaryButtonStyle())
                }
                if step < 2 {
                    Button(tr("onboarding.continue")) {
                        if step == 1 { accessibilityTrusted = AXIsProcessTrusted() }
                        step += 1
                    }
                    .buttonStyle(LumenPrimaryButtonStyle())
                    .accessibilityIdentifier("onboarding-next")
                } else {
                    Button(tr("onboarding.start_using")) {
                        var folders: [String] = []
                        if includeDocuments { folders.append(documentsPath) }
                        if includeDesktop { folders.append(desktopPath) }
                        for path in extraFolders where !folders.contains(path) {
                            folders.append(path)
                        }
                        onFinish(folders, aiChoice == "later" ? nil : aiChoice)
                    }
                    .buttonStyle(LumenPrimaryButtonStyle())
                    .accessibilityIdentifier("onboarding-finish")
                }
            }
            .padding(.horizontal, 24)
            .padding(.vertical, 14)
        }
        .background(LumenTheme.canvasBackground)
        .frame(width: 580, height: 470)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("onboarding-window")
    }

    private var stepIndicator: some View {
        HStack(spacing: 6) {
            ForEach(0..<3, id: \.self) { idx in
                Capsule()
                    .fill(idx == step ? LumenTheme.amber : LumenTheme.wellBorder(contrast: contrast))
                    .frame(width: idx == step ? 18 : 6, height: 6)
            }
        }
        .accessibilityLabel(tr("onboarding.step_of_3", ["step": "\(step + 1)"]))
    }

    private var hotkeyStep: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(tr("onboarding.step1_title"))
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(LumenTheme.textPrimary)
            Text(tr("onboarding.step1_desc"))
                .font(.system(size: 12.5))
                .foregroundStyle(LumenTheme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)

            LumenSettingsWell(padding: 14) {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(tr("onboarding.active_shortcut"))
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(LumenTheme.textPrimary)
                        if let issue = model.hotKeyIssue {
                            Text(hotkeyIssueMessage(issue))
                                .font(.system(size: 11.5))
                                .foregroundStyle(LumenTheme.red)
                        } else if model.hotKey != nil {
                            Text(tr("onboarding.shortcut_registered"))
                                .font(.system(size: 11.5))
                                .foregroundStyle(LumenTheme.green)
                        }
                    }
                    Spacer()
                    ShortcutControl(model: model, record: recordShortcut)
                }
            }
        }
    }

    private var foldersStep: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(tr("onboarding.step2_title"))
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(LumenTheme.textPrimary)
            Text(tr("onboarding.step2_desc"))
                .font(.system(size: 12.5))
                .foregroundStyle(LumenTheme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)

            LumenSettingsWell(padding: 12) {
                VStack(alignment: .leading, spacing: 10) {
                    Toggle(isOn: $includeDocuments) {
                        Label("~/Documents", systemImage: "doc.text.fill")
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(LumenTheme.textPrimary)
                    }
                    LumenSettingsHairline()
                    Toggle(isOn: $includeDesktop) {
                        Label("~/Desktop", systemImage: "menubar.dock.rectangle")
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(LumenTheme.textPrimary)
                    }
                    ForEach(extraFolders, id: \.self) { folder in
                        LumenSettingsHairline()
                        HStack {
                            Label((folder as NSString).abbreviatingWithTildeInPath, systemImage: "folder.fill")
                                .font(.system(size: 12.5))
                                .foregroundStyle(LumenTheme.textPrimary)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer()
                            Button {
                                extraFolders.removeAll { $0 == folder }
                            } label: {
                                Image(systemName: "xmark.circle.fill")
                                    .foregroundStyle(LumenTheme.textTertiary)
                            }
                            .buttonStyle(.borderless)
                            .accessibilityLabel(tr("onboarding.remove_folder"))
                        }
                    }
                }
            }

            Button(tr("onboarding.add_another_folder")) {
                let panel = NSOpenPanel()
                panel.canChooseDirectories = true
                panel.canChooseFiles = false
                panel.allowsMultipleSelection = true
                panel.resolvesAliases = false
                if panel.runModal() == .OK {
                    for url in panel.urls where !extraFolders.contains(url.path) && url.path != documentsPath && url.path != desktopPath {
                        extraFolders.append(url.path)
                    }
                }
            }
            .buttonStyle(LumenSecondaryButtonStyle())
        }
    }

    private var aiAndPermissionsStep: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(tr("onboarding.step3_title"))
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(LumenTheme.textPrimary)

            LumenSettingsWell(padding: 12) {
                VStack(alignment: .leading, spacing: 8) {
                    Text(tr("onboarding.local_ai_section"))
                        .font(.system(size: 10, weight: .semibold))
                        .tracking(0.8)
                        .foregroundStyle(LumenTheme.textTertiary)
                    Picker("", selection: $aiChoice) {
                        Text(tr("onboarding.keep_defaults"))
                            .tag("later")
                        Text(tr("onboarding.preset_ollama"))
                            .tag("ollama")
                        Text(tr("onboarding.preset_omlx"))
                            .tag("omlx")
                    }
                    .pickerStyle(.radioGroup)
                    .labelsHidden()
                    .font(.system(size: 12))
                }
            }

            LumenSettingsWell(padding: 12) {
                HStack(spacing: 12) {
                    Image(systemName: accessibilityTrusted ? "checkmark.shield.fill" : "accessibility")
                        .font(.system(size: 18))
                        .foregroundStyle(accessibilityTrusted ? LumenTheme.green : LumenTheme.amber)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(tr("onboarding.accessibility_optional"))
                            .font(.system(size: 12.5, weight: .semibold))
                            .foregroundStyle(LumenTheme.textPrimary)
                        Text(accessibilityTrusted
                             ? tr("onboarding.accessibility_granted_desc")
                             : tr("onboarding.accessibility_not_granted_desc"))
                            .font(.system(size: 11.5))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer()
                    if !accessibilityTrusted {
                        Button(tr("onboarding.grant_access_ellipsis")) {
                            windowManagement.requestAccessibilityAccess()
                            accessibilityTrusted = AXIsProcessTrusted()
                        }
                        .buttonStyle(LumenSecondaryButtonStyle())
                    }
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                accessibilityTrusted = AXIsProcessTrusted()
            }
        }
    }

    private func hotkeyIssueMessage(_ issue: HotKeyIssue) -> String {
        switch issue {
        case .system:
            return tr("onboarding.shortcut_spotlight_conflict")
        case .occupied:
            return tr("onboarding.shortcut_other_app")
        case .app:
            return tr("onboarding.shortcut_reserved")
        case .panelConflict(let actionName):
            return tr("onboarding.shortcut_panel_conflict", ["action": "\(actionName)"])
        case .invalid:
            return tr("onboarding.shortcut_need_modifier")
        case .registration:
            return tr("onboarding.shortcut_reg_failed")
        }
    }

    private func tr(_ key: String, _ args: [String: String] = [:]) -> String { L10n.t(key, locale: L10n.locale(chinese: chinese), args) }
}
