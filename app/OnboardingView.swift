import AppKit
import ApplicationServices
import SwiftUI

/// Pure state model for the skippable 3-card 30-Second Quick Tour (`#169`).
struct QuickTourState: Equatable, Sendable {
    static let totalCards = 3
    /// The 5 highest-impact shortcuts & prefixes highlighted across the 3-card cheat sheet.
    static let highlightedShortcuts = ["Hotkey", "⌘Y", "Tab", "win 21", "?"]

    private(set) var cardIndex: Int = 0
    private(set) var skipped: Bool = false
    private(set) var completed: Bool = false

    var isFirstCard: Bool { cardIndex == 0 }
    var isLastCard: Bool { cardIndex == Self.totalCards - 1 }

    mutating func selectCard(_ index: Int) {
        guard (0..<Self.totalCards).contains(index) else { return }
        cardIndex = index
    }

    mutating func next() {
        if cardIndex + 1 < Self.totalCards {
            cardIndex += 1
        } else {
            completed = true
        }
    }

    mutating func previous() {
        if cardIndex > 0 {
            cardIndex -= 1
        }
    }

    mutating func skip() {
        skipped = true
        completed = true
    }
}

/// Persisted completion flag & window controller for First-Run Onboarding and the re-openable 30s Quick Tour.
@MainActor
final class OnboardingWindowController: NSObject, NSWindowDelegate {
    static let completedDefaultsKey = "onboarding.completed.v1"
    static let onboardingWindowSize = NSSize(width: 760, height: 560)
    static let quickTourWindowSize = NSSize(width: 860, height: 580)

    private var window: NSWindow?
    private var quickTourWindow: NSWindow?
    private var quickTourKeyMonitor: Any?
    private var quickTourKeyHandler: ((UInt16) -> Bool)?
    private let defaults: UserDefaults?

    init(defaults: UserDefaults?) {
        self.defaults = defaults
    }

    deinit {
        if let monitor = quickTourKeyMonitor {
            NSEvent.removeMonitor(monitor)
        }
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
                contentRect: NSRect(origin: .zero, size: Self.onboardingWindowSize),
                styleMask: [.titled, .closable, .fullSizeContentView],
                backing: .buffered,
                defer: false
            )
            win.title = model.t("欢迎使用 Lumen", "Welcome to Lumen")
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

    /// Opens the standalone skippable 3-card 30-Second Quick Tour (`860x580`) anytime from Settings (`#169`).
    func showQuickTour(model: Launcher, onTryCommand: ((String) -> Void)? = nil) {
        let win: NSPanel
        let isFirstCreation: Bool
        if let existing = quickTourWindow as? NSPanel {
            win = existing
            isFirstCreation = false
        } else {
            let created = NSPanel(
                contentRect: NSRect(origin: .zero, size: Self.quickTourWindowSize),
                styleMask: [.titled, .closable, .fullSizeContentView],
                backing: .buffered,
                defer: false
            )
            created.titlebarAppearsTransparent = true
            created.titleVisibility = .hidden
            created.isReleasedWhenClosed = false
            created.hidesOnDeactivate = false
            created.delegate = self
            quickTourWindow = created
            win = created
            isFirstCreation = true
        }
        win.setContentSize(Self.quickTourWindowSize)
        if isFirstCreation {
            win.center()
        }
        win.title = model.tr("onboarding.tour_title")
        let root = QuickTourStandaloneSheet(
            model: model,
            registerKeyHandler: { [weak self] handler in
                self?.quickTourKeyHandler = handler
            },
            onTryCommand: { prefix in
                onTryCommand?(prefix)
            },
            onClose: { [weak self] in
                self?.quickTourWindow?.close()
            }
        )
        win.contentView = NSHostingView(rootView: root)
        installQuickTourKeyMonitorIfNeeded()
        NSApp.activate(ignoringOtherApps: true)
        win.makeKeyAndOrderFront(nil)
    }

    private func installQuickTourKeyMonitorIfNeeded() {
        guard quickTourKeyMonitor == nil else { return }
        quickTourKeyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self,
                  let tourWin = self.quickTourWindow,
                  tourWin.isVisible,
                  tourWin.isKeyWindow else {
                return event
            }
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
                .subtracting([.numericPad, .function])
            guard flags.isEmpty else { return event }
            if self.quickTourKeyHandler?(event.keyCode) == true {
                return nil
            }
            return event
        }
    }

    private func removeQuickTourKeyMonitor() {
        if let monitor = quickTourKeyMonitor {
            NSEvent.removeMonitor(monitor)
            quickTourKeyMonitor = nil
        }
        quickTourKeyHandler = nil
    }

    func windowWillClose(_ notification: Notification) {
        if (notification.object as? NSWindow) === window {
            markCompleted()
        } else if (notification.object as? NSWindow) === quickTourWindow {
            removeQuickTourKeyMonitor()
        }
    }
}

// MARK: - 3-Card 30-Second Quick Tour View (#169)

@MainActor
struct QuickTourCardsView: View {
    @ObservedObject var model: Launcher
    @Binding var tourState: QuickTourState
    var onTryCommand: ((String) -> Void)? = nil
    var staticPhase: Double? = nil
    var compactMode: Bool = false

    var body: some View {
        QuickTourShowcaseView(
            model: model,
            tourState: $tourState,
            onTryCommand: onTryCommand,
            staticPhase: staticPhase,
            compactMode: compactMode
        )
    }
}

@MainActor
private struct QuickTourStandaloneSheet: View {
    @ObservedObject var model: Launcher
    let registerKeyHandler: (@escaping (UInt16) -> Bool) -> Void
    let onTryCommand: (String) -> Void
    let onClose: () -> Void
    @State private var tourState = QuickTourState()

    var body: some View {
        QuickTourStandaloneContainerView(
            model: model,
            tourState: $tourState,
            onTryCommand: onTryCommand,
            onClose: onClose
        )
        .onAppear {
            registerKeyHandler { keyCode in
                switch keyCode {
                case 53: // Escape
                    tourState.skip()
                    onClose()
                    return true
                case 123: // Left Arrow
                    if !tourState.isFirstCard {
                        withAnimation(LumenMotion.selectionSpring()) {
                            tourState.previous()
                        }
                    }
                    return true
                case 124: // Right Arrow
                    if !tourState.isLastCard {
                        withAnimation(LumenMotion.selectionSpring()) {
                            tourState.next()
                        }
                    } else {
                        tourState.next()
                        onClose()
                    }
                    return true
                default:
                    return false
                }
            }
        }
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
    @State private var tourState = QuickTourState()
    @State private var includeDocuments = true
    @State private var includeDesktop = true
    @State private var extraFolders: [String] = []
    @State private var aiChoice: String = "later"
    @State private var accessibilityTrusted = AXIsProcessTrusted()

    private static let totalSteps = 4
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
                    Text(t("欢迎使用 Lumen", "Welcome to Lumen"))
                        .font(.system(size: 18, weight: .bold))
                        .foregroundStyle(LumenTheme.textPrimary)
                    Text(t("60 秒快速完成快捷键、内容目录配置与 30 秒核心功能速览",
                           "60-second setup for your hotkey, content folders, and 30-second quick tour"))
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
                case 2:
                    aiAndPermissionsStep
                default:
                    QuickTourCardsView(model: model, tourState: $tourState, compactMode: true)
                }
            }
            .padding(.horizontal, step == 3 ? 20 : 24)
            .padding(.vertical, step == 3 ? 14 : 22)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)

            LumenSettingsHairline()

            // Footer Navigation
            HStack(spacing: 10) {
                Button(step == 3 ? t("跳过速览", "Skip Tour") : t("稍后配置", "Skip")) {
                    if step == 3 {
                        finishOnboarding()
                    } else {
                        onDismiss()
                    }
                }
                .buttonStyle(LumenSecondaryButtonStyle())
                .accessibilityIdentifier("onboarding-skip")
                Spacer()
                if step > 0 {
                    Button(t("上一步", "Back")) {
                        if step == 3 && !tourState.isFirstCard {
                            tourState.previous()
                        } else {
                            step -= 1
                        }
                    }
                    .buttonStyle(LumenSecondaryButtonStyle())
                }
                if step < 3 {
                    Button(t("下一步", "Continue")) {
                        if step == 1 { accessibilityTrusted = AXIsProcessTrusted() }
                        if step == 2 { tourState = QuickTourState() }
                        step += 1
                    }
                    .buttonStyle(LumenPrimaryButtonStyle())
                    .accessibilityIdentifier("onboarding-next")
                } else if !tourState.isLastCard {
                    Button(t("下一张", "Next Card")) {
                        tourState.next()
                    }
                    .buttonStyle(LumenPrimaryButtonStyle())
                    .accessibilityIdentifier("onboarding-tour-next")
                } else {
                    Button(t("开始使用 Lumen", "Start Using Lumen"), action: finishOnboarding)
                        .buttonStyle(LumenPrimaryButtonStyle())
                        .accessibilityIdentifier("onboarding-finish")
                }
            }
            .padding(.horizontal, 24)
            .padding(.vertical, 14)
        }
        .background(LumenTheme.canvasBackground)
        .frame(width: OnboardingWindowController.onboardingWindowSize.width,
               height: OnboardingWindowController.onboardingWindowSize.height)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("onboarding-window")
    }

    private func finishOnboarding() {
        var folders: [String] = []
        if includeDocuments { folders.append(documentsPath) }
        if includeDesktop { folders.append(desktopPath) }
        for path in extraFolders where !folders.contains(path) {
            folders.append(path)
        }
        onFinish(folders, aiChoice == "later" ? nil : aiChoice)
    }

    private var stepIndicator: some View {
        HStack(spacing: 6) {
            ForEach(0..<Self.totalSteps, id: \.self) { idx in
                Capsule()
                    .fill(idx == step ? LumenTheme.amber : LumenTheme.wellBorder(contrast: contrast))
                    .frame(width: idx == step ? 18 : 6, height: 6)
            }
        }
        .accessibilityLabel(t("第 \(step + 1) 步，共 \(Self.totalSteps) 步", "Step \(step + 1) of \(Self.totalSteps)"))
    }

    private var hotkeyStep: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(t("1. 全局唤出快捷键", "1. Global Launcher Hotkey"))
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(LumenTheme.textPrimary)
            Text(t("默认使用 ⌥Space 随时唤出 Lumen。你也可以录制习惯的快捷键（如 ⌘Space，需先在系统设置中释放 Spotlight 冲突）。",
                   "Lumen opens anywhere with ⌥Space by default. You can keep it or record your preferred shortcut (such as ⌘Space if Spotlight is unbound)."))
                .font(.system(size: 12.5))
                .foregroundStyle(LumenTheme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)

            LumenSettingsWell(padding: 14) {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(t("当前快捷键", "Active Shortcut"))
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(LumenTheme.textPrimary)
                        if let issue = model.hotKeyIssue {
                            Text(hotkeyIssueMessage(issue))
                                .font(.system(size: 11.5))
                                .foregroundStyle(LumenTheme.red)
                        } else if model.hotKey != nil {
                            Text(t("已成功注册，随时可按快捷键唤出。", "Registered cleanly and ready to use."))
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
            Text(t("2. 选择文档内容检索目录", "2. Pick Document Content Folders"))
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(LumenTheme.textPrimary)
            Text(t("Lumen 会自动检索全盘文件名；勾选常用目录并完成后将自动提取 PDF / Word / Markdown 正文并实时更新（无需下载 AI 模型即可全文搜关键词；模糊语义搜索可在后续按需开启）。严格跳过未下载的云端占位文件。",
                   "Filename search works immediately. Selected folders are automatically full-text indexed for PDF, Office, and Markdown with live updates (zero AI models required for keyword search; optional semantic search can be enabled later). Cloud-only placeholders are never downloaded."))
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
                            .accessibilityLabel(t("移除目录", "Remove folder"))
                        }
                    }
                }
            }

            Button(t("添加其他目录…", "Add Another Folder…")) {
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
            Text(t("3. 本机 AI 与辅助功能状态", "3. Local AI & Accessibility"))
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(LumenTheme.textPrimary)

            LumenSettingsWell(padding: 12) {
                VStack(alignment: .leading, spacing: 8) {
                    Text(t("本机大模型 / 语义引擎", "LOCAL AI & SEMANTIC ENGINE"))
                        .font(.system(size: 10, weight: .semibold))
                        .tracking(0.8)
                        .foregroundStyle(LumenTheme.textTertiary)
                    Picker("", selection: $aiChoice) {
                        Text(t("保持默认本机配置（支持 Ollama / oMLX / 内置 Gemma，稍后可在设置调整）",
                               "Keep defaults (Ollama / oMLX / built-in Gemma — adjust anytime in Settings)"))
                            .tag("later")
                        Text(t("预设 Ollama 本机服务（http://127.0.0.1:11434/v1）",
                               "Preset Ollama local endpoint (http://127.0.0.1:11434/v1)"))
                            .tag("ollama")
                        Text(t("预设 oMLX 本机服务（http://127.0.0.1:8000/v1）",
                               "Preset oMLX local endpoint (http://127.0.0.1:8000/v1)"))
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
                        Text(t("辅助功能权限（可选）", "Accessibility Permission (Optional)"))
                            .font(.system(size: 12.5, weight: .semibold))
                            .foregroundStyle(LumenTheme.textPrimary)
                        Text(accessibilityTrusted
                             ? t("已授权：支持选词直译替换、自动分屏和文件弹窗快速切换。",
                                 "Granted: selection replace, window tiling, and File Dialog Quick Switch are ready.")
                             : t("未授权：核心文件与 AI 搜索不受影响；授权后可开启选词直译替换与自动分屏。",
                                 "Not granted yet: core search & AI work normally; grant to unlock selection replace and window tiling."))
                            .font(.system(size: 11.5))
                            .foregroundStyle(LumenTheme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer()
                    if !accessibilityTrusted {
                        Button(t("去授权…", "Grant Access…")) {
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
            return t("当前快捷键与系统或 Spotlight 冲突，请录制其他组合键或先在系统设置中取消绑定。",
                     "This shortcut is bound by macOS or Spotlight. Record another combination or unbind it in System Settings.")
        case .occupied:
            return t("当前快捷键已被其他应用占用，请录制其他组合键。",
                     "This shortcut is already used by another app. Record another combination.")
        case .app:
            return t("该快捷键为应用保留键（⌘,），请选择其他组合。",
                     "This shortcut is reserved by the app (⌘,). Choose another combination.")
        case .panelConflict(let actionName):
            return t("此快捷键已用于面板内「\(actionName)」。请选择其他组合或先修改该快捷键。",
                     "This shortcut is already assigned to “\(actionName)”. Choose another combination.")
        case .invalid:
            return t("需要至少一个修饰键（⌘ / ⌥ / ⌃）。", "Include at least one modifier key (⌘ / ⌥ / ⌃).")
        case .registration:
            return t("快捷键注册失败，请尝试其他组合键。", "Could not register this shortcut. Try another.")
        }
    }

    private func t(_ zh: String, _ en: String) -> String { L10n.pick(zh, en, chinese: chinese) }
}
