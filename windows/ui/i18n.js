// Unified 8-language frontend i18n helper served from UI_ORIGIN (/i18n.js).
(function () {
  "use strict";

  const SUPPORTED = ["en", "zh-Hans", "zh-Hant", "ja", "ko", "fr", "de", "es"];
  const catalogCache = new Map(); // locale -> { byKey }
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

  async function ensureCatalog(locale) {
    if (catalogCache.has(locale)) return catalogCache.get(locale);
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
    const entry = { byKey: byKey || {} };
    catalogCache.set(locale, entry);
    return entry;
  }

  function getCatalogSync(locale) {
    let cat = catalogCache.get(locale);
    if (!cat && window.__LUMEN_LOCALES__ && window.__LUMEN_LOCALES__[locale]) {
      cat = { byKey: window.__LUMEN_LOCALES__[locale] };
      catalogCache.set(locale, cat);
    }
    if (!enByKey && window.__LUMEN_LOCALES__ && window.__LUMEN_LOCALES__.en) {
      enByKey = window.__LUMEN_LOCALES__.en;
    }
    return cat;
  }

  function tKey(key, vars) {
    const cat = getCatalogSync(activeLocale);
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
  }

  function setLocale(raw, onReady) {
    const resolved = resolveLocale(raw);
    activeLocale = resolved;
    if (document.documentElement) {
      document.documentElement.lang = resolved;
    }
    if (getCatalogSync(resolved)) {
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
    tKey,
    applyToDocument,
  };
})();
