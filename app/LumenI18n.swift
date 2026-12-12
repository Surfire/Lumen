import Combine
import Foundation

/// Lightweight observable locale state shared across secondary windows (e.g. AI Workspace)
/// so language switches update open windows live without subscribing them to launcher keystrokes.
@MainActor
final class LumenLocaleState: ObservableObject {
    @Published var locale: LumenLocale

    init(locale: LumenLocale) {
        self.locale = locale
    }
}

enum LumenLocale: String, CaseIterable, Identifiable, Sendable {
    case en = "en"
    case zhHans = "zh-Hans"
    case zhHant = "zh-Hant"
    case ja = "ja"
    case ko = "ko"
    case fr = "fr"
    case de = "de"
    case es = "es"

    var id: String { rawValue }

    var nativeName: String {
        switch self {
        case .en: return "English"
        case .zhHans: return "简体中文"
        case .zhHant: return "繁體中文"
        case .ja: return "日本語"
        case .ko: return "한국어"
        case .fr: return "Français"
        case .de: return "Deutsch"
        case .es: return "Español"
        }
    }

    var foundationLocale: Locale {
        Locale(identifier: rawValue)
    }

    static func parseTag(_ raw: String) -> LumenLocale? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let norm = trimmed.replacingOccurrences(of: "_", with: "-").lowercased()
        if norm == "system" || norm == "auto" { return nil }
        if norm.hasPrefix("zh") {
            if norm.contains("hant") || norm.contains("-tw") || norm.contains("-hk") || norm.contains("-mo") {
                return .zhHant
            }
            return .zhHans
        }
        if norm.hasPrefix("ja") { return .ja }
        if norm.hasPrefix("ko") { return .ko }
        if norm.hasPrefix("fr") { return .fr }
        if norm.hasPrefix("de") { return .de }
        if norm.hasPrefix("es") { return .es }
        if norm.hasPrefix("en") { return .en }
        return nil
    }

    static func normalizeSetting(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty || trimmed.lowercased() == "system" {
            return "system"
        }
        return parseTag(trimmed)?.rawValue ?? "system"
    }

    static func resolve(
        setting: String,
        preferredLanguages: [String] = Locale.preferredLanguages
    ) -> LumenLocale {
        let trimmed = setting.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty && trimmed.lowercased() != "system" {
            return parseTag(trimmed) ?? .en
        }
        for candidate in preferredLanguages {
            if let matched = parseTag(candidate) {
                return matched
            }
        }
        return .en
    }
}

final class L10n {
    private struct LoadedCatalog {
        let byKey: [String: String]
        let byEnglish: [String: String]
    }

    private static let lock = NSLock()
    private static var currentLocale: LumenLocale = LumenLocale.resolve(setting: "system")
    private static var enByKeyCache: [String: String]?
    private static var catalogs: [LumenLocale: LoadedCatalog] = [:]

    static var current: LumenLocale {
        lock.lock()
        defer { lock.unlock() }
        return currentLocale
    }

    static func setCurrent(_ locale: LumenLocale) {
        lock.lock()
        currentLocale = locale
        lock.unlock()
    }

    static func setSetting(_ setting: String, preferredLanguages: [String] = Locale.preferredLanguages) {
        setCurrent(LumenLocale.resolve(setting: setting, preferredLanguages: preferredLanguages))
    }

    static func t(_ key: String, locale: LumenLocale? = nil, _ args: [String: String] = [:]) -> String {
        let target = locale ?? current
        let catalog = catalogFor(target)
        let enMap = englishByKey()
        var text = catalog.byKey[key] ?? enMap[key] ?? key
        if !args.isEmpty {
            for (name, value) in args {
                text = text.replacingOccurrences(of: "{\(name)}", with: value)
            }
        }
        return text
    }

    static func pick(_ zh: String, _ en: String, locale: LumenLocale? = nil) -> String {
        let target = locale ?? current
        switch target {
        case .zhHans:
            return zh
        case .en:
            return en
        default:
            let catalog = catalogFor(target)
            return catalog.byEnglish[en] ?? en
        }
    }

    static func pick(_ zh: String, _ en: String, chinese: Bool) -> String {
        let target = current
        switch target {
        case .en, .zhHans:
            return chinese ? zh : en
        default:
            return pick(zh, en, locale: target)
        }
    }

    private static func localesDirectory() -> URL? {
        if let res = Bundle.main.resourceURL?.appendingPathComponent("locales", isDirectory: true),
           FileManager.default.fileExists(atPath: res.appendingPathComponent("en.json").path) {
            return res
        }
        let cwdLocales = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
            .appendingPathComponent("locales", isDirectory: true)
        if FileManager.default.fileExists(atPath: cwdLocales.appendingPathComponent("en.json").path) {
            return cwdLocales
        }
        return nil
    }

    private static func loadJSON(_ locale: LumenLocale) -> [String: String] {
        guard let dir = localesDirectory() else { return [:] }
        let file = dir.appendingPathComponent("\(locale.rawValue).json")
        guard let data = try? Data(contentsOf: file),
              let decoded = try? JSONDecoder().decode([String: String].self, from: data) else {
            return [:]
        }
        return decoded
    }

    private static func englishByKey() -> [String: String] {
        lock.lock()
        if let cached = enByKeyCache {
            lock.unlock()
            return cached
        }
        lock.unlock()
        let loaded = loadJSON(.en)
        lock.lock()
        enByKeyCache = loaded
        lock.unlock()
        return loaded
    }

    private static func catalogFor(_ locale: LumenLocale) -> LoadedCatalog {
        lock.lock()
        if let cached = catalogs[locale] {
            lock.unlock()
            return cached
        }
        lock.unlock()

        let enMap = englishByKey()
        let targetMap = locale == .en ? enMap : loadJSON(locale)
        var byEn: [String: String] = [:]
        if locale != .en {
            byEn.reserveCapacity(enMap.count)
            for (key, enText) in enMap {
                if let translated = targetMap[key], !translated.isEmpty {
                    byEn[enText] = translated
                }
            }
        }
        let built = LoadedCatalog(byKey: targetMap, byEnglish: byEn)
        lock.lock()
        catalogs[locale] = built
        lock.unlock()
        return built
    }
}
