// Unified 8-language frontend i18n helper served from UI_ORIGIN (/i18n.js).
(function () {
  "use strict";

  const SUPPORTED = ["en", "zh-Hans", "zh-Hant", "ja", "ko", "fr", "de", "es"];

  // v0.17.0 8-language overlay for new Windows UI strings (en -> {zh-Hant, ja, ko, fr, de, es})
  const V17_OVERLAY_BY_EN = {
    "Window Size": {
      "zh-Hant": "視窗尺寸",
      ja: "ウィンドウサイズ",
      ko: "창 크기",
      fr: "Taille de la fenêtre",
      de: "Fenstergröße",
      es: "Tamaño de ventana",
    },
    "Switch launcher and clipboard density; automatically clamped to monitor work area on HiDPI displays.": {
      "zh-Hant": "切換啟動器與剪貼簿面板的顯示密度，高解析度螢幕下會自動限制在安全可視區域內。",
      ja: "ランチャーとクリップボードの表示密度を切り替えます。HiDPI環境では安全領域内に自動収容されます。",
      ko: "런처와 클립보드 표시 밀도를 전환합니다. HiDPI 화면에서는 작업 영역 내에 자동으로 맞춰집니다.",
      fr: "Change la densité du lanceur et du presse-papiers ; s'adapte automatiquement aux écrans HiDPI.",
      de: "Wechselt die Dichte von Launcher und Zwischenablage; wird auf HiDPI-Bildschirmen automatisch begrenzt.",
      es: "Cambia la densidad del lanzador y portapapeles; se ajusta automáticamente al área visible en HiDPI.",
    },
    "Compact": {
      "zh-Hant": "精簡",
      ja: "コンパクト",
      ko: "컴팩트",
      fr: "Compact",
      de: "Kompakt",
      es: "Compacto",
    },
    "Standard": {
      "zh-Hant": "標準",
      ja: "標準",
      ko: "표준",
      fr: "Standard",
      de: "Standard",
      es: "Estándar",
    },
    "Custom Panel Width": {
      "zh-Hant": "自訂面板寬度",
      ja: "パネル幅のカスタマイズ",
      ko: "사용자 지정 패널 너비",
      fr: "Largeur personnalisée du panneau",
      de: "Benutzerdefinierte Panelbreite",
      es: "Ancho de panel personalizado",
    },
    "Auto": {
      "zh-Hant": "自動",
      ja: "自動",
      ko: "자동",
      fr: "Auto",
      de: "Auto",
      es: "Auto",
    },
    "Explorer Find-As-You-Type Folder Search": {
      "zh-Hant": "檔案總管直接打字搜尋目前資料夾",
      ja: "エクスプローラー直接入力フォルダ検索",
      ko: "탐색기 입력 즉시 폴더 검색",
      fr: "Recherche directe dans l'Explorateur",
      de: "Explorer-Direktsuche im aktuellen Ordner",
      es: "Búsqueda al escribir en el Explorador",
    },
    "Type letters or digits in File Explorer file lists to search the active folder in Lumen (overrides Windows native prefix-jump; never interferes with rename or search inputs).": {
      "zh-Hant": "在檔案總管檔案清單中直接輸入字母或數字即可喚出 Lumen 搜尋目前資料夾（會取代系統原生字首跳轉；絕不干擾重新命名或搜尋框）。",
      ja: "エクスプローラーのファイル一覧で文字や数字を直接入力すると現在のフォルダを検索します（標準の先頭文字ジャンプを上書き；名前変更や検索欄には干渉しません）。",
      ko: "파일 탐색기 목록에서 문자나 숫자를 바로 입력해 현재 폴더를 검색합니다(Windows 기본 접두사 이동을 대체하며 이름 바꾸기나 검색창에는 간섭하지 않습니다).",
      fr: "Saisissez des lettres ou chiffres dans l'Explorateur pour rechercher dans le dossier actif (remplace le saut natif ; n'interfère jamais avec le renommage ou la recherche).",
      de: "Tippen Sie im Explorer direkt Buchstaben oder Ziffern, um den aktuellen Ordner zu durchsuchen (ersetzt den Windows-Präfixsprung; stört nie beim Umbenennen oder Suchen).",
      es: "Escriba letras o números en el Explorador para buscar en la carpeta activa (reemplaza el salto por prefijo nativo; nunca interfiere al renombrar o buscar).",
    },
    "Folder not indexed — using quick scan": {
      "zh-Hant": "目前資料夾未建立索引，已啟用臨時掃描",
      ja: "未インデックスのフォルダ — クイックスキャン中",
      ko: "인덱싱되지 않은 폴더 — 빠른 스캔 사용 중",
      fr: "Dossier non indexé — analyse rapide active",
      de: "Ordner nicht indiziert — Schnellscan aktiv",
      es: "Carpeta no indexada — escaneo rápido activo",
    },
    "Add Folder to Index": {
      "zh-Hant": "將此資料夾加入索引",
      ja: "このフォルダをインデックスに追加",
      ko: "이 폴더를 인덱스에 추가",
      fr: "Ajouter ce dossier à l'index",
      de: "Ordner zum Index hinzufügen",
      es: "Añadir carpeta al índice",
    },
    "Locate in Explorer": {
      "zh-Hant": "在目前檔案總管中定位",
      ja: "現在のエクスプローラーで位置を表示",
      ko: "현재 탐색기에서 위치 찾기",
      fr: "Localiser dans l'Explorateur",
      de: "Im aktuellen Explorer anzeigen",
      es: "Ubicar en el Explorador",
    },
    "Translation Style": {
      "zh-Hant": "翻譯風格",
      ja: "翻訳スタイル",
      ko: "번역 스타일",
      fr: "Style de traduction",
      de: "Übersetzungsstil",
      es: "Estilo de traducción",
    },
    "All translations strip reasoning tags and keep strict source boundaries; choose a style preset.": {
      "zh-Hant": "所有翻譯皆自動過濾推理思考標籤並嚴守原文邊界，可依情境切換譯文風格。",
      ja: "すべての翻訳で思考タグを自動除去し原文境界を厳守します。用途に合わせてスタイルを選べます。",
      ko: "모든 번역은 추론 태그를 자동 제거하고 원문 경계를 엄격히 유지합니다. 용도에 맞는 스타일을 선택하세요.",
      fr: "Toutes les traductions filtrent les balises de raisonnement et respectent le texte source ; choisissez un style.",
      de: "Alle Übersetzungen entfernen Denk-Tags und wahren strenge Textgrenzen; wählen Sie einen Stil.",
      es: "Todas las traducciones eliminan etiquetas de razonamiento y respetan el texto fuente; elija un estilo.",
    },
    "Technical": {
      "zh-Hant": "技術文件",
      ja: "技術文書",
      ko: "기술 문서",
      fr: "Technique",
      de: "Technisch",
      es: "Técnico",
    },
    "Polished": {
      "zh-Hant": "潤飾",
      ja: "推敲",
      ko: "윤문",
      fr: "Soigné",
      de: "Ausgefeilt",
      es: "Pulido",
    },
    "Custom Translation Prompt (Advanced)": {
      "zh-Hant": "自訂翻譯提示詞（進階）",
      ja: "カスタム翻訳プロンプト（詳細）",
      ko: "사용자 지정 번역 프롬프트 (고급)",
      fr: "Prompt de traduction personnalisé (Avancé)",
      de: "Eigener Übersetzungs-Prompt (Erweitert)",
      es: "Prompt de traducción personalizado (Avanzado)",
    },
    "Optional extra preference (max 600 chars, e.g. glossary or tone; still outputs translation only)": {
      "zh-Hant": "選填附加偏好（最多 600 字，例如術語表或語氣要求；仍僅輸出譯文）",
      ja: "任意の追加指定（最大600文字、用語集や文体など。訳文のみ出力されます）",
      ko: "선택 추가 지침 (최대 600자, 용어집·어조 등; 여전히 번역문만 출력)",
      fr: "Préférence facultative (600 car. max, ex. glossaire ou ton ; renvoie uniquement la traduction)",
      de: "Optionale Vorgabe (max. 600 Zeichen, z. B. Glossar oder Tonfall; gibt weiterhin nur die Übersetzung aus)",
      es: "Preferencia opcional (máx. 600 caracteres, p. ej. glosario o tono; solo devuelve la traducción)",
    },
    "Reset": {
      "zh-Hant": "重設",
      ja: "リセット",
      ko: "초기화",
      fr: "Réinitialiser",
      de: "Zurücksetzen",
      es: "Restablecer",
    },
    "Save Prompt": {
      "zh-Hant": "儲存提示詞",
      ja: "プロンプトを保存",
      ko: "프롬프트 저장",
      fr: "Enregistrer le prompt",
      de: "Prompt speichern",
      es: "Guardar prompt",
    },
  };

  const catalogCache = new Map(); // locale -> { byKey, byEn }
  const pendingScripts = new Map(); // locale -> Promise<object>
  let enByKey =
    (window.__LUMEN_LOCALES__ && window.__LUMEN_LOCALES__.en) || null;
  let activeLocale = "en";
  let loadListeners = [];

  function parseTag(raw) {
    const trimmed = String(raw || "").trim();
    if (!trimmed) return null;
    const norm = trimmed.replace(/_/g, "-").toLowerCase();
    if (norm === "system" || norm === "auto") return null;
    if (norm.startsWith("zh")) {
      if (
        norm.includes("hant") ||
        norm.includes("-tw") ||
        norm.includes("-hk") ||
        norm.includes("-mo")
      ) {
        return "zh-Hant";
      }
      return "zh-Hans";
    }
    if (norm.startsWith("ja")) return "ja";
    if (norm.startsWith("ko")) return "ko";
    if (norm.startsWith("fr")) return "fr";
    if (norm.startsWith("de")) return "de";
    if (norm.startsWith("es")) return "es";
    if (norm.startsWith("en")) return "en";
    return null;
  }

  function resolveLocale(raw) {
    return parseTag(raw) || parseTag(navigator.language) || "en";
  }

  function loadLocaleScript(locale) {
    if (window.__LUMEN_LOCALES__ && window.__LUMEN_LOCALES__[locale]) {
      return Promise.resolve(window.__LUMEN_LOCALES__[locale]);
    }
    if (pendingScripts.has(locale)) {
      return pendingScripts.get(locale);
    }
    const promise = new Promise((resolve) => {
      const script = document.createElement("script");
      script.src = `/locales/${locale}.js`;
      script.async = false;
      script.onload = () => {
        pendingScripts.delete(locale);
        resolve((window.__LUMEN_LOCALES__ && window.__LUMEN_LOCALES__[locale]) || {});
      };
      script.onerror = () => {
        pendingScripts.delete(locale);
        resolve({});
      };
      (document.head || document.documentElement).appendChild(script);
    });
    pendingScripts.set(locale, promise);
    return promise;
  }

  function buildCatalogEntry(locale, byKey) {
    const byEn = Object.create(null);
    if (locale !== "en" && enByKey && byKey) {
      for (const key of Object.keys(enByKey)) {
        const enVal = enByKey[key];
        const locVal = byKey[key];
        if (typeof enVal === "string" && typeof locVal === "string" && locVal.length > 0) {
          byEn[enVal] = locVal;
        }
      }
    }
    const entry = { byKey: byKey || {}, byEn };
    catalogCache.set(locale, entry);
    return entry;
  }

  function hydrateSyncCatalog(locale) {
    if (catalogCache.has(locale)) return true;
    const preloaded = window.__LUMEN_LOCALES__;
    if (!preloaded) return false;
    if (!enByKey && preloaded.en) {
      enByKey = preloaded.en;
    }
    if (locale === "en") {
      if (!enByKey) return false;
      buildCatalogEntry("en", enByKey);
      return true;
    }
    const loc = preloaded[locale];
    if (loc && Object.keys(loc).length > 0 && enByKey) {
      buildCatalogEntry(locale, loc);
      return true;
    }
    return false;
  }

  async function ensureCatalog(locale) {
    if (hydrateSyncCatalog(locale)) return catalogCache.get(locale);
    if (!enByKey) {
      enByKey = await loadLocaleScript("en");
    }
    let byKey = enByKey;
    if (locale !== "en") {
      const loaded = await loadLocaleScript(locale);
      if (loaded && Object.keys(loaded).length > 0) {
        byKey = loaded;
      }
    }
    return buildCatalogEntry(locale, byKey);
  }

  function t(zhText, enText) {
    if (activeLocale === "zh-Hans") return zhText;
    if (activeLocale === "en") return enText;
    const overlay = V17_OVERLAY_BY_EN[enText];
    if (overlay && typeof overlay[activeLocale] === "string") {
      return overlay[activeLocale];
    }
    const cat = catalogCache.get(activeLocale);
    if (cat && cat.byEn && typeof cat.byEn[enText] === "string") {
      return cat.byEn[enText];
    }
    return enText;
  }

  function tKey(key, vars) {
    const cat = catalogCache.get(activeLocale);
    let text =
      (cat && cat.byKey && cat.byKey[key]) ||
      (enByKey && enByKey[key]) ||
      key;
    if (vars && typeof vars === "object") {
      for (const [k, v] of Object.entries(vars)) {
        text = text.split(`{${k}}`).join(String(v));
      }
    }
    return text;
  }

  function applyToDocument(doc) {
    const root = doc || document;
    if (root.documentElement) {
      root.documentElement.lang = activeLocale;
    }
    root.querySelectorAll("[data-i18n]").forEach((el) => {
      const key = el.getAttribute("data-i18n");
      if (key) el.textContent = tKey(key);
    });
    root.querySelectorAll("[data-i18n-aria]").forEach((el) => {
      const key = el.getAttribute("data-i18n-aria");
      if (key) el.setAttribute("aria-label", tKey(key));
    });
    root.querySelectorAll("[data-i18n-title]").forEach((el) => {
      const key = el.getAttribute("data-i18n-title");
      if (key) el.setAttribute("title", tKey(key));
    });
    root.querySelectorAll("[data-i18n-placeholder]").forEach((el) => {
      const key = el.getAttribute("data-i18n-placeholder");
      if (key) el.setAttribute("placeholder", tKey(key));
    });
    root.querySelectorAll("[data-i18n-zh], [data-i18n-en]").forEach((el) => {
      const zh = el.getAttribute("data-i18n-zh") || "";
      const en = el.getAttribute("data-i18n-en") || zh;
      el.textContent = t(zh, en);
    });
    root.querySelectorAll("[data-aria-zh], [data-aria-en]").forEach((el) => {
      const zh = el.getAttribute("data-aria-zh") || "";
      const en = el.getAttribute("data-aria-en") || zh;
      const val = t(zh, en);
      if (val) el.setAttribute("aria-label", val);
    });
    root.querySelectorAll("[data-placeholder-zh], [data-placeholder-en]").forEach((el) => {
      const zh = el.getAttribute("data-placeholder-zh") || "";
      const en = el.getAttribute("data-placeholder-en") || zh;
      const val = t(zh, en);
      if (val) el.setAttribute("placeholder", val);
    });
    root.querySelectorAll("[data-title-zh], [data-title-en]").forEach((el) => {
      const zh = el.getAttribute("data-title-zh") || "";
      const en = el.getAttribute("data-title-en") || zh;
      const val = t(zh, en);
      if (val) el.setAttribute("title", val);
    });
  }

  function setLocale(raw, onReady) {
    const resolved = resolveLocale(raw);
    activeLocale = resolved;
    if (document.documentElement) {
      document.documentElement.lang = resolved;
    }
    if (hydrateSyncCatalog(resolved)) {
      applyToDocument(document);
      if (typeof onReady === "function") onReady(resolved);
      return Promise.resolve(resolved);
    }
    return ensureCatalog(resolved).then(() => {
      if (activeLocale === resolved) {
        applyToDocument(document);
        for (const fn of loadListeners) {
          try {
            fn(resolved);
          } catch (_) {}
        }
        if (typeof onReady === "function") onReady(resolved);
      }
      return resolved;
    });
  }

  function onCatalogReady(fn) {
    if (typeof fn === "function") loadListeners.push(fn);
  }

  window.LumenI18n = {
    SUPPORTED,
    parseTag,
    resolveLocale,
    getLocale: () => activeLocale,
    isZhHans: () => activeLocale === "zh-Hans",
    setLocale,
    onCatalogReady,
    t,
    tKey,
    applyToDocument,
  };
})();
