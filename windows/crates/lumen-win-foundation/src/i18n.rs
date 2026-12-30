//! Unified 8-language localization runtime for `lumen-win` (shared `locales/*.json` SSOT).

use std::collections::HashMap;
use std::sync::OnceLock;

const EN_JSON: &str = include_str!("../../../../locales/en.json");
const ZH_HANS_JSON: &str = include_str!("../../../../locales/zh-Hans.json");
const ZH_HANT_JSON: &str = include_str!("../../../../locales/zh-Hant.json");
const JA_JSON: &str = include_str!("../../../../locales/ja.json");
const KO_JSON: &str = include_str!("../../../../locales/ko.json");
const FR_JSON: &str = include_str!("../../../../locales/fr.json");
const DE_JSON: &str = include_str!("../../../../locales/de.json");
const ES_JSON: &str = include_str!("../../../../locales/es.json");

const EN_JS: &str = concat!(
    "(window.__LUMEN_LOCALES__=window.__LUMEN_LOCALES__||{})[\"en\"]=",
    include_str!("../../../../locales/en.json"),
    ";\n"
);
const ZH_HANS_JS: &str = concat!(
    "(window.__LUMEN_LOCALES__=window.__LUMEN_LOCALES__||{})[\"zh-Hans\"]=",
    include_str!("../../../../locales/zh-Hans.json"),
    ";\n"
);
const ZH_HANT_JS: &str = concat!(
    "(window.__LUMEN_LOCALES__=window.__LUMEN_LOCALES__||{})[\"zh-Hant\"]=",
    include_str!("../../../../locales/zh-Hant.json"),
    ";\n"
);
const JA_JS: &str = concat!(
    "(window.__LUMEN_LOCALES__=window.__LUMEN_LOCALES__||{})[\"ja\"]=",
    include_str!("../../../../locales/ja.json"),
    ";\n"
);
const KO_JS: &str = concat!(
    "(window.__LUMEN_LOCALES__=window.__LUMEN_LOCALES__||{})[\"ko\"]=",
    include_str!("../../../../locales/ko.json"),
    ";\n"
);
const FR_JS: &str = concat!(
    "(window.__LUMEN_LOCALES__=window.__LUMEN_LOCALES__||{})[\"fr\"]=",
    include_str!("../../../../locales/fr.json"),
    ";\n"
);
const DE_JS: &str = concat!(
    "(window.__LUMEN_LOCALES__=window.__LUMEN_LOCALES__||{})[\"de\"]=",
    include_str!("../../../../locales/de.json"),
    ";\n"
);
const ES_JS: &str = concat!(
    "(window.__LUMEN_LOCALES__=window.__LUMEN_LOCALES__||{})[\"es\"]=",
    include_str!("../../../../locales/es.json"),
    ";\n"
);

/// Supported Lumen UI locales (canonical BCP-47 tags aligned with macOS `LumenLocale`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppLocale {
    En,
    ZhHans,
    ZhHant,
    Ja,
    Ko,
    Fr,
    De,
    Es,
}

impl AppLocale {
    pub const ALL: [Self; 8] = [
        Self::En,
        Self::ZhHans,
        Self::ZhHant,
        Self::Ja,
        Self::Ko,
        Self::Fr,
        Self::De,
        Self::Es,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::En => 0,
            Self::ZhHans => 1,
            Self::ZhHant => 2,
            Self::Ja => 3,
            Self::Ko => 4,
            Self::Fr => 5,
            Self::De => 6,
            Self::Es => 7,
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::ZhHans => "zh-Hans",
            Self::ZhHant => "zh-Hant",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Fr => "fr",
            Self::De => "de",
            Self::Es => "es",
        }
    }

    pub const fn html_lang(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::ZhHans => "zh-CN",
            Self::ZhHant => "zh-TW",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Fr => "fr",
            Self::De => "de",
            Self::Es => "es",
        }
    }

    pub const fn bcp47_region(self) -> &'static str {
        match self {
            Self::En => "en-US",
            Self::ZhHans => "zh-CN",
            Self::ZhHant => "zh-Hant",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Fr => "fr",
            Self::De => "de",
            Self::Es => "es",
        }
    }

    pub const fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::ZhHans => "简体中文",
            Self::ZhHant => "繁體中文",
            Self::Ja => "日本語",
            Self::Ko => "한국어",
            Self::Fr => "Français",
            Self::De => "Deutsch",
            Self::Es => "Español",
        }
    }

    pub const fn raw_json(self) -> &'static str {
        match self {
            Self::En => EN_JSON,
            Self::ZhHans => ZH_HANS_JSON,
            Self::ZhHant => ZH_HANT_JSON,
            Self::Ja => JA_JSON,
            Self::Ko => KO_JSON,
            Self::Fr => FR_JSON,
            Self::De => DE_JSON,
            Self::Es => ES_JSON,
        }
    }

    pub const fn raw_js(self) -> &'static str {
        match self {
            Self::En => EN_JS,
            Self::ZhHans => ZH_HANS_JS,
            Self::ZhHant => ZH_HANT_JS,
            Self::Ja => JA_JS,
            Self::Ko => KO_JS,
            Self::Fr => FR_JS,
            Self::De => DE_JS,
            Self::Es => ES_JS,
        }
    }

    pub fn parse_tag(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let norm = trimmed.replace('_', "-").to_ascii_lowercase();
        if norm == "system" || norm == "auto" {
            return None;
        }
        if norm.starts_with("zh") {
            if norm.contains("hant")
                || norm.contains("-tw")
                || norm.contains("-hk")
                || norm.contains("-mo")
            {
                return Some(Self::ZhHant);
            }
            return Some(Self::ZhHans);
        }
        if norm.starts_with("ja") {
            return Some(Self::Ja);
        }
        if norm.starts_with("ko") {
            return Some(Self::Ko);
        }
        if norm.starts_with("fr") {
            return Some(Self::Fr);
        }
        if norm.starts_with("de") {
            return Some(Self::De);
        }
        if norm.starts_with("es") {
            return Some(Self::Es);
        }
        if norm.starts_with("en") {
            return Some(Self::En);
        }
        None
    }

    pub fn from_locale_str(raw: &str) -> Self {
        Self::parse_tag(raw).unwrap_or(Self::En)
    }

    pub fn resolve(setting: Option<&str>, system_locale: &str) -> Self {
        if let Some(raw) = setting
            && let Some(explicit) = Self::parse_tag(raw)
        {
            return explicit;
        }
        Self::parse_tag(system_locale).unwrap_or(Self::En)
    }
}

struct ExtraTranslation {
    en: &'static str,
    zh_hans: &'static str,
    zh_hant: &'static str,
    ja: &'static str,
    ko: &'static str,
    fr: &'static str,
    de: &'static str,
    es: &'static str,
}

const V17_EXTRA_TRANSLATIONS: &[ExtraTranslation] = &[
    ExtraTranslation {
        en: "Locate in Explorer",
        zh_hans: "在当前资源管理器中定位",
        zh_hant: "在目前檔案總管中定位",
        ja: "現在のエクスプローラーで位置を表示",
        ko: "현재 탐색기에서 위치 찾기",
        fr: "Localiser dans l'Explorateur",
        de: "Im aktuellen Explorer anzeigen",
        es: "Ubicar en el Explorador",
    },
    ExtraTranslation {
        en: "Enabled Explorer Find-As-You-Type",
        zh_hans: "已启用资源管理器直接打字搜索",
        zh_hant: "已啟用檔案總管直接打字搜尋",
        ja: "エクスプローラー直接入力検索を有効にしました",
        ko: "탐색기 입력 즉시 검색을 활성화했습니다",
        fr: "Recherche directe dans l'Explorateur activée",
        de: "Explorer-Direktsuche aktiviert",
        es: "Búsqueda al escribir en el Explorador activada",
    },
    ExtraTranslation {
        en: "Disabled Explorer Find-As-You-Type",
        zh_hans: "已禁用资源管理器直接打字搜索",
        zh_hant: "已停用檔案總管直接打字搜尋",
        ja: "エクスプローラー直接入力検索を無効にしました",
        ko: "탐색기 입력 즉시 검색을 비활성화했습니다",
        fr: "Recherche directe dans l'Explorateur désactivée",
        de: "Explorer-Direktsuche deaktiviert",
        es: "Búsqueda al escribir en el Explorador desactivada",
    },
    ExtraTranslation {
        en: "Updated translation style and prompt",
        zh_hans: "已更新翻译风格与提示词",
        zh_hant: "已更新翻譯風格與提示詞",
        ja: "翻訳スタイルとプロンプトを更新しました",
        ko: "번역 스타일과 프롬프트를 업데이트했습니다",
        fr: "Style et prompt de traduction mis à jour",
        de: "Übersetzungsstil und Prompt aktualisiert",
        es: "Estilo y prompt de traducción actualizados",
    },
    ExtraTranslation {
        en: "Added folder to index scope",
        zh_hans: "已将该目录加入索引范围",
        zh_hant: "已將此資料夾加入索引範圍",
        ja: "フォルダをインデックス対象に追加しました",
        ko: "폴더를 인덱스 범위에 추가했습니다",
        fr: "Dossier ajouté à la portée d'indexation",
        de: "Ordner zum Indexbereich hinzugefügt",
        es: "Carpeta añadida al alcance del índice",
    },
];

struct LocaleCatalog {
    by_key: HashMap<String, String>,
    by_en: HashMap<String, String>,
}

struct CatalogStore {
    catalogs: [LocaleCatalog; 8],
}

static STORE: OnceLock<CatalogStore> = OnceLock::new();

fn store() -> &'static CatalogStore {
    STORE.get_or_init(|| {
        let en_map: HashMap<String, String> =
            serde_json::from_str(EN_JSON).expect("embedded locales/en.json must be valid JSON");
        let build = |locale: AppLocale| -> LocaleCatalog {
            let by_key: HashMap<String, String> = if locale == AppLocale::En {
                en_map.clone()
            } else {
                serde_json::from_str(locale.raw_json())
                    .expect("embedded locale catalog must be valid JSON")
            };
            let mut by_en = HashMap::new();
            if locale != AppLocale::En {
                by_en.reserve(en_map.len() + V17_EXTRA_TRANSLATIONS.len());
                for (key, en_val) in &en_map {
                    if let Some(localized) = by_key.get(key)
                        && !localized.is_empty()
                    {
                        by_en.insert(en_val.clone(), localized.clone());
                    }
                }
                for entry in V17_EXTRA_TRANSLATIONS {
                    let localized = match locale {
                        AppLocale::ZhHans => entry.zh_hans,
                        AppLocale::ZhHant => entry.zh_hant,
                        AppLocale::Ja => entry.ja,
                        AppLocale::Ko => entry.ko,
                        AppLocale::Fr => entry.fr,
                        AppLocale::De => entry.de,
                        AppLocale::Es => entry.es,
                        AppLocale::En => entry.en,
                    };
                    if !localized.is_empty() {
                        by_en.insert(entry.en.to_string(), localized.to_string());
                    }
                }
            }
            LocaleCatalog { by_key, by_en }
        };
        CatalogStore {
            catalogs: [
                build(AppLocale::En),
                build(AppLocale::ZhHans),
                build(AppLocale::ZhHant),
                build(AppLocale::Ja),
                build(AppLocale::Ko),
                build(AppLocale::Fr),
                build(AppLocale::De),
                build(AppLocale::Es),
            ],
        }
    })
}

/// Normalizes a user-selected locale setting to a canonical BCP-47 code (`None` means Follow System).
pub fn normalize_setting(raw: Option<&str>) -> Option<String> {
    raw.and_then(AppLocale::parse_tag)
        .map(|loc| loc.code().to_string())
}

/// Looks up a canonical translation key for `locale`, falling back to `en` then `key`.
pub fn t<'a>(locale: &str, key: &'a str) -> &'a str {
    let resolved = AppLocale::from_locale_str(locale);
    let s = store();
    if let Some(val) = s.catalogs[resolved.index()].by_key.get(key) {
        return val.as_str();
    }
    if let Some(val) = s.catalogs[AppLocale::En.index()].by_key.get(key) {
        return val.as_str();
    }
    key
}

/// Looks up a canonical translation key and interpolates `{name}` placeholders.
pub fn t_fmt(locale: &str, key: &str, vars: &[(&str, &str)]) -> String {
    let mut out = t(locale, key).to_string();
    for (name, value) in vars {
        let token = format!("{{{name}}}");
        out = out.replace(&token, value);
    }
    out
}

/// Resolves a bilingual `(zh_hans, en)` literal into all 8 supported locales using the shared catalog.
pub fn pick<'a>(locale: &str, zh: &'a str, en: &'a str) -> &'a str {
    let resolved = AppLocale::from_locale_str(locale);
    match resolved {
        AppLocale::ZhHans => zh,
        AppLocale::En => en,
        other => store().catalogs[other.index()]
            .by_en
            .get(en)
            .map(String::as_str)
            .unwrap_or(en),
    }
}

/// Returns the embedded JSON bytes for a locale file served over `UI_ORIGIN` (`/locales/<tag>.json`).
pub fn serve_locale_json(filename: &str) -> Option<&'static [u8]> {
    let stem = filename.strip_suffix(".json")?;
    let loc = AppLocale::parse_tag(stem)?;
    Some(loc.raw_json().as_bytes())
}

/// Returns a same-origin JS catalog wrapper served over `UI_ORIGIN` (`/locales/<tag>.js`)
/// so WebView2 loads all 8 locales cleanly under `script-src 'self'; connect-src 'none'`.
pub fn serve_locale_js(filename: &str) -> Option<&'static [u8]> {
    let stem = filename.strip_suffix(".js")?;
    let loc = AppLocale::parse_tag(stem)?;
    Some(loc.raw_js().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bcp47_resolution_handles_all_8_locales_and_fallbacks() {
        assert_eq!(AppLocale::resolve(None, "zh-CN"), AppLocale::ZhHans);
        assert_eq!(AppLocale::resolve(None, "zh-SG"), AppLocale::ZhHans);
        assert_eq!(AppLocale::resolve(None, "zh-Hans-CN"), AppLocale::ZhHans);
        assert_eq!(AppLocale::resolve(None, "zh-TW"), AppLocale::ZhHant);
        assert_eq!(AppLocale::resolve(None, "zh-HK"), AppLocale::ZhHant);
        assert_eq!(AppLocale::resolve(None, "zh-Hant-MO"), AppLocale::ZhHant);
        assert_eq!(AppLocale::resolve(None, "ja-JP"), AppLocale::Ja);
        assert_eq!(AppLocale::resolve(None, "ko-KR"), AppLocale::Ko);
        assert_eq!(AppLocale::resolve(None, "fr-CA"), AppLocale::Fr);
        assert_eq!(AppLocale::resolve(None, "de-AT"), AppLocale::De);
        assert_eq!(AppLocale::resolve(None, "es-MX"), AppLocale::Es);
        assert_eq!(AppLocale::resolve(None, "ru-RU"), AppLocale::En);
        assert_eq!(AppLocale::resolve(Some("ja"), "zh-CN"), AppLocale::Ja);
        assert_eq!(AppLocale::resolve(Some("system"), "ko-KR"), AppLocale::Ko);
    }

    #[test]
    fn embedded_catalogs_resolve_keys_and_bilingual_pick_across_all_locales() {
        for loc in AppLocale::ALL {
            let code = loc.code();
            let title = t(code, "settings.language.title");
            assert!(
                !title.is_empty(),
                "empty settings.language.title for {code}"
            );
            assert_ne!(title, "settings.language.title");
            let picked = pick(code, "打开设置…", "Open Settings…");
            assert!(!picked.is_empty());
            assert!(serve_locale_json(&format!("{code}.json")).is_some());
            let js = serve_locale_js(&format!("{code}.js")).expect("js catalog exists");
            let js_str = std::str::from_utf8(js).expect("valid utf-8 js");
            assert!(js_str.starts_with("(window.__LUMEN_LOCALES__="));
            assert!(js_str.contains(&format!("\"{code}\"")));
        }
        assert_eq!(pick("zh-Hans", "打开设置…", "Open Settings…"), "打开设置…");
        assert_eq!(pick("en", "打开设置…", "Open Settings…"), "Open Settings…");
        let fmt = t_fmt("en", "rag.page_label", &[("page", "12")]);
        assert_eq!(fmt, "P.12");
    }
}
