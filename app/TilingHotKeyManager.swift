import AppKit
import Carbon
import Combine
import Foundation

/// Optional global window tiling shortcut actions (`#166`).
/// All 6 actions default to `nil` (disabled) so zero global shortcuts are registered unless configured.
enum TilingHotKeyAction: String, CaseIterable, Codable, Identifiable, Sendable {
    case leftHalf = "left_half"
    case rightHalf = "right_half"
    case maximize = "maximize"
    case center = "center"
    case swap = "swap"
    case rotate = "rotate"

    var id: String { rawValue }

    var windowCommand: WindowCommand {
        switch self {
        case .leftHalf: return .leftHalf
        case .rightHalf: return .rightHalf
        case .maximize: return .maximize
        case .center: return .center
        case .swap: return .swap
        case .rotate: return .rotate
        }
    }

    /// Distinct Carbon `EventHotKeyID` signature (`LWT1`..`LWT6`).
    nonisolated var carbonSignature: OSType {
        switch self {
        case .leftHalf: return 0x4C575431  // LWT1
        case .rightHalf: return 0x4C575432 // LWT2
        case .maximize: return 0x4C575433  // LWT3
        case .center: return 0x4C575434    // LWT4
        case .swap: return 0x4C575435      // LWT5
        case .rotate: return 0x4C575436    // LWT6
        }
    }

    var titleKey: String {
        switch self {
        case .leftHalf: return "settings.tiling_hotkey.left_half"
        case .rightHalf: return "settings.tiling_hotkey.right_half"
        case .maximize: return "settings.tiling_hotkey.maximize"
        case .center: return "settings.tiling_hotkey.center"
        case .swap: return "settings.tiling_hotkey.swap"
        case .rotate: return "settings.tiling_hotkey.rotate"
        }
    }

    var symbolName: String {
        switch self {
        case .leftHalf: return "rectangle.lefthalf.filled"
        case .rightHalf: return "rectangle.righthalf.filled"
        case .maximize: return "arrow.up.left.and.arrow.down.right"
        case .center: return "rectangle.center.inset.filled"
        case .swap: return "arrow.left.arrow.right"
        case .rotate: return "arrow.clockwise"
        }
    }

    @MainActor
    func title(_ model: Launcher) -> String {
        model.tr(titleKey)
    }
}

@MainActor
final class TilingHotKeyManager: ObservableObject {
    static let defaultsKeyPrefix = "lumen.tilingHotKey."

    @Published private(set) var bindings: [TilingHotKeyAction: HotKey] = [:]
    @Published private(set) var issues: [TilingHotKeyAction: HotKeyIssue] = [:]

    private let defaults: UserDefaults?
    private let enableCarbonRegistration: Bool
    private let onTrigger: (TilingHotKeyAction) -> Void
    private var registrars: [TilingHotKeyAction: GlobalHotKey] = [:]
    private(set) var carbonRegistrationAttempts: Int = 0

    init(
        defaults: UserDefaults?,
        enableCarbonRegistration: Bool = true,
        onTrigger: @escaping (TilingHotKeyAction) -> Void
    ) {
        self.defaults = defaults
        self.enableCarbonRegistration = enableCarbonRegistration
        self.onTrigger = onTrigger
    }

    var configuredCount: Int { bindings.count }

    func hotKey(for action: TilingHotKeyAction) -> HotKey? {
        bindings[action]
    }

    func issue(for action: TilingHotKeyAction) -> HotKeyIssue? {
        issues[action]
    }

    static func defaultsKey(for action: TilingHotKeyAction) -> String {
        defaultsKeyPrefix + action.rawValue
    }

    /// Loads any persisted user bindings. Unbound actions perform zero `RegisterEventHotKey` calls.
    func loadSavedBindings(
        model: Launcher,
        mainHotKey: HotKey?,
        clipboardHotKey: HotKey?
    ) {
        for action in TilingHotKeyAction.allCases {
            let key = Self.defaultsKey(for: action)
            guard let data = defaults?.data(forKey: key),
                  let saved = try? JSONDecoder().decode(HotKey.self, from: data) else {
                continue
            }
            do {
                try applyBinding(
                    saved,
                    for: action,
                    model: model,
                    mainHotKey: mainHotKey,
                    clipboardHotKey: clipboardHotKey,
                    persist: false
                )
            } catch {
                registrars[action]?.disable()
                bindings.removeValue(forKey: action)
                issues[action] = (error as? HotKeyIssue) ?? .invalid
            }
        }
    }

    func revalidateAll(
        model: Launcher,
        mainHotKey: HotKey?,
        clipboardHotKey: HotKey?
    ) {
        for action in TilingHotKeyAction.allCases {
            let key = Self.defaultsKey(for: action)
            guard let saved = bindings[action] ?? defaults?.data(forKey: key).flatMap({
                try? JSONDecoder().decode(HotKey.self, from: $0)
            }) else {
                continue
            }
            do {
                try applyBinding(
                    saved,
                    for: action,
                    model: model,
                    mainHotKey: mainHotKey,
                    clipboardHotKey: clipboardHotKey,
                    persist: false
                )
            } catch {
                registrars[action]?.disable()
                bindings.removeValue(forKey: action)
                issues[action] = (error as? HotKeyIssue) ?? .invalid
            }
        }
    }

    func record(
        event: NSEvent,
        for action: TilingHotKeyAction,
        model: Launcher,
        mainHotKey: HotKey?,
        clipboardHotKey: HotKey?
    ) {
        do {
            let candidate = try HotKey(event: event)
            try set(
                candidate,
                for: action,
                model: model,
                mainHotKey: mainHotKey,
                clipboardHotKey: clipboardHotKey
            )
        } catch {
            issues[action] = (error as? HotKeyIssue) ?? .invalid
        }
    }

    func set(
        _ candidate: HotKey,
        for action: TilingHotKeyAction,
        model: Launcher,
        mainHotKey: HotKey?,
        clipboardHotKey: HotKey?
    ) throws {
        do {
            try applyBinding(
                candidate,
                for: action,
                model: model,
                mainHotKey: mainHotKey,
                clipboardHotKey: clipboardHotKey,
                persist: true
            )
        } catch {
            issues[action] = (error as? HotKeyIssue) ?? .invalid
            throw error
        }
    }

    func clear(_ action: TilingHotKeyAction) {
        registrars[action]?.disable()
        bindings.removeValue(forKey: action)
        issues.removeValue(forKey: action)
        defaults?.removeObject(forKey: Self.defaultsKey(for: action))
    }

    func suspendAll() {
        for registrar in registrars.values {
            registrar.suspend()
        }
    }

    func resumeAll() {
        for registrar in registrars.values {
            registrar.resume()
        }
    }

    func closeAll() {
        for registrar in registrars.values {
            registrar.close()
        }
        registrars.removeAll()
    }

    /// Returns the first bound tiling action matching `candidate` (excluding `excluding` if provided).
    func conflictingAction(
        for candidate: HotKey,
        excluding: TilingHotKeyAction? = nil
    ) -> TilingHotKeyAction? {
        for action in TilingHotKeyAction.allCases where action != excluding {
            guard let existing = bindings[action] else { continue }
            if let dt = candidate.doubleTap {
                if existing.doubleTap == dt { return action }
            } else if existing.doubleTap == nil,
                      existing.code == candidate.code,
                      existing.modifiers == candidate.modifiers {
                return action
            }
        }
        return nil
    }

    func conflictingAction(forLabel candidateLabel: String) -> TilingHotKeyAction? {
        let trimmed = candidateLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        for action in TilingHotKeyAction.allCases {
            guard let existing = bindings[action] else { continue }
            if existing.label == trimmed || KeybindingEventCodec.chordsMatch(existing.label, trimmed) {
                return action
            }
        }
        return nil
    }

    // MARK: - Internal Validation & Registration

    private func applyBinding(
        _ candidate: HotKey,
        for action: TilingHotKeyAction,
        model: Launcher,
        mainHotKey: HotKey?,
        clipboardHotKey: HotKey?,
        persist: Bool
    ) throws {
        // Reject double-tap modifiers for global window tiling actions.
        if candidate.doubleTap != nil {
            throw HotKeyIssue.invalid
        }

        // 1. Check conflict against Main Global HotKey.
        if let mainHotKey,
           mainHotKey.doubleTap == nil,
           mainHotKey.code == candidate.code,
           mainHotKey.modifiers == candidate.modifiers {
            throw HotKeyIssue.panelConflict(model.t("全局快捷键", "Global Shortcut"))
        }

        // 2. Check conflict against Clipboard Global HotKey.
        if let clipboardHotKey,
           clipboardHotKey.doubleTap == nil,
           clipboardHotKey.code == candidate.code,
           clipboardHotKey.modifiers == candidate.modifiers {
            throw HotKeyIssue.panelConflict(model.t("剪贴板快捷键", "Clipboard Hotkey"))
        }

        // 3. Check conflict against sibling Tiling HotKeys.
        if let sibling = conflictingAction(for: candidate, excluding: action) {
            throw HotKeyIssue.panelConflict(sibling.title(model))
        }

        // 4. Check conflict against in-panel keybindings & system shortcuts.
        let panelConflict = model.keybindings.checkGlobalHotKeyConflict(candidate.label)
        try candidate.checkSystemShortcut(
            panelConflictAction: panelConflict,
            panelConflictTitle: panelConflict?.title(model),
            enforceDefaultCommaGuard: true
        )

        if enableCarbonRegistration {
            carbonRegistrationAttempts += 1
            let registrar = registrarFor(action)
            try registrar.set(
                candidate,
                panelConflictAction: panelConflict,
                panelConflictTitle: panelConflict?.title(model),
                enforceDefaultCommaGuard: true
            )
        }

        bindings[action] = candidate
        issues.removeValue(forKey: action)
        if persist, let encoded = try? JSONEncoder().encode(candidate) {
            defaults?.set(encoded, forKey: Self.defaultsKey(for: action))
        }
    }

    private func registrarFor(_ action: TilingHotKeyAction) -> GlobalHotKey {
        if let existing = registrars[action] {
            return existing
        }
        let trigger = onTrigger
        let created = GlobalHotKey(signature: action.carbonSignature) {
            trigger(action)
        }
        registrars[action] = created
        return created
    }
}

// MARK: - Collapsed Progressive-Disclosure Settings UI

import SwiftUI

@MainActor
struct TilingHotKeysSettingsSection: View {
    @ObservedObject var model: Launcher
    @ObservedObject var manager: TilingHotKeyManager
    @Binding var expanded: Bool
    let onRecord: (TilingHotKeyAction, NSEvent) -> Void
    let onClear: (TilingHotKeyAction) -> Void
    let onRecordingChanged: (Bool) -> Void

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            VStack(alignment: .leading, spacing: 8) {
                Text(model.tr("settings.tiling_hotkeys_desc"))
                    .font(.system(size: 11.5))
                    .foregroundStyle(SettingsTheme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)

                LumenSettingsWell(padding: 4) {
                    VStack(spacing: 0) {
                        ForEach(Array(TilingHotKeyAction.allCases.enumerated()), id: \.element.id) { index, action in
                            if index > 0 {
                                LumenSettingsHairline().padding(.horizontal, 8)
                            }
                            tilingRow(for: action)
                        }
                    }
                }
            }
            .padding(.top, 8)
        } label: {
            HStack(spacing: 8) {
                Text(model.tr("settings.tiling_hotkeys_title"))
                    .font(.system(size: 12.5, weight: .medium))
                    .foregroundStyle(SettingsTheme.textPrimary)
                Spacer(minLength: 4)
                if manager.configuredCount > 0 {
                    Text(model.t("已启用 \(manager.configuredCount) 项", "\(manager.configuredCount) active"))
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(SettingsTheme.amber)
                } else {
                    Text(model.t("默认全部关闭", "All off by default"))
                        .font(.system(size: 11))
                        .foregroundStyle(SettingsTheme.textSecondary)
                }
            }
        }
        .accessibilityIdentifier("settings.tiling-hotkeys.disclosure")
    }

    @ViewBuilder
    private func tilingRow(for action: TilingHotKeyAction) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                Image(systemName: action.symbolName)
                    .font(.system(size: 12))
                    .foregroundStyle(SettingsTheme.textSecondary)
                    .frame(width: 16)
                    .accessibilityHidden(true)
                Text(action.title(model))
                    .font(.system(size: 12.5))
                    .foregroundStyle(SettingsTheme.textPrimary)
                    .lineLimit(1)
                Spacer(minLength: 8)
                if let bound = manager.hotKey(for: action) {
                    ShortcutKeycaps(label: bound.label)
                        .fixedSize()
                        .accessibilityIdentifier("settings.tiling-hotkey.value.\(action.rawValue)")
                } else {
                    Text(model.t("未设置", "Off"))
                        .font(.system(size: 11.5))
                        .foregroundStyle(SettingsTheme.textTertiary)
                        .accessibilityIdentifier("settings.tiling-hotkey.value.\(action.rawValue)")
                }
                KeyChordRecorderControl(
                    model: model,
                    accessibilityID: "settings.tiling-hotkey.record.\(action.rawValue)",
                    onRecordingChanged: onRecordingChanged,
                    onRecord: { event in
                        onRecord(action, event)
                    }
                )
                .fixedSize()
                Button(model.t("清除", "Clear")) {
                    onClear(action)
                }
                .buttonStyle(LumenSecondaryButtonStyle())
                .controlSize(.small)
                .fixedSize()
                .disabled(manager.hotKey(for: action) == nil && manager.issue(for: action) == nil)
                .accessibilityIdentifier("settings.tiling-hotkey.clear.\(action.rawValue)")
            }
            if let issue = manager.issue(for: action) {
                Label(issue.title(model), systemImage: "exclamationmark.circle")
                    .font(.system(size: 11.5))
                    .foregroundStyle(SettingsTheme.amber)
                    .padding(.leading, 24)
                    .accessibilityIdentifier("settings.tiling-hotkey.issue.\(action.rawValue)")
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
    }
}
