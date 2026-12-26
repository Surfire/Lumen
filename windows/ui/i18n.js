// Unified 8-language frontend i18n helper served from UI_ORIGIN (/i18n.js).
(function () {
  "use strict";

  const SUPPORTED = ["en", "zh-Hans", "zh-Hant", "ja", "ko", "fr", "de", "es"];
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
