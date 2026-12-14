// Shared O(1) keybinding codec & runtime lookup table for Lumen Windows WebView2 UI.
// Authoritative defaults, validation, and conflict resolution live in Rust (`lumen-domain::keybindings`);
// this module provides zero-IPC per-keystroke matching and dynamic keycap formatting.
(() => {
  "use strict";

  const MOD_BIT_CTRL = 1;
  const MOD_BIT_ALT = 2;
  const MOD_BIT_SHIFT = 4;
  const MOD_BIT_META = 8;

  const CODE_TO_TOKEN = {
    Space: "Space",
    Enter: "Enter",
    NumpadEnter: "Enter",
    Backspace: "Backspace",
    Delete: "Delete",
    Comma: ",",
    Period: ".",
    Slash: "/",
    Minus: "-",
    Equal: "=",
    Backquote: "`",
    BracketLeft: "[",
    BracketRight: "]",
    Semicolon: ";",
    Quote: "'",
    Backslash: "\\",
  };

  const SUPPORTED_PUNCT = new Set([",", ".", "/", "-", "=", "`", "[", "]", ";", "'", "\\"]);

  // Mirrors `lumen_domain::keybindings::ShortcutActionId::default_chord(Platform::Windows)`
  // solely as initial cold-boot defaults before the first host StateUpdate arrives.
  const DEFAULT_WINDOWS_ENTRIES = [
    { action_id: "panel.open_settings", category: "window_nav", default_canonical: "Ctrl+,", default_label: "Ctrl+,", current_canonical: "Ctrl+,", current_label: "Ctrl+,", current_keycaps: ["Ctrl", ","], match_key: "1:,", is_customized: false, is_disabled: false },
    { action_id: "panel.focus_search", category: "window_nav", default_canonical: "Ctrl+L", default_label: "Ctrl+L", current_canonical: "Ctrl+L", current_label: "Ctrl+L", current_keycaps: ["Ctrl", "L"], match_key: "1:L", is_customized: false, is_disabled: false },
    { action_id: "panel.toggle_inline_preview", category: "preview_actions", default_canonical: "Ctrl+Y", default_label: "Ctrl+Y", current_canonical: "Ctrl+Y", current_label: "Ctrl+Y", current_keycaps: ["Ctrl", "Y"], match_key: "1:Y", is_customized: false, is_disabled: false },
    { action_id: "panel.toggle_floating_preview", category: "preview_actions", default_canonical: "F4", default_label: "F4", current_canonical: "F4", current_label: "F4", current_keycaps: ["F4"], match_key: "0:F4", is_customized: false, is_disabled: false },
    { action_id: "panel.toggle_context_menu", category: "preview_actions", default_canonical: "Ctrl+K", default_label: "Ctrl+K", current_canonical: "Ctrl+K", current_label: "Ctrl+K", current_keycaps: ["Ctrl", "K"], match_key: "1:K", is_customized: false, is_disabled: false },
    { action_id: "panel.alternate_action", category: "preview_actions", default_canonical: "Ctrl+Enter", default_label: "Ctrl+Enter", current_canonical: "Ctrl+Enter", current_label: "Ctrl+Enter", current_keycaps: ["Ctrl", "Enter"], match_key: "1:Enter", is_customized: false, is_disabled: false },
    { action_id: "panel.run_as_admin", category: "preview_actions", default_canonical: "Ctrl+Shift+Enter", default_label: "Ctrl+Shift+Enter", current_canonical: "Ctrl+Shift+Enter", current_label: "Ctrl+Shift+Enter", current_keycaps: ["Ctrl", "Shift", "Enter"], match_key: "5:Enter", is_customized: false, is_disabled: false },
    { action_id: "panel.copy_name", category: "copy_clipboard", default_canonical: "Ctrl+Shift+C", default_label: "Ctrl+Shift+C", current_canonical: "Ctrl+Shift+C", current_label: "Ctrl+Shift+C", current_keycaps: ["Ctrl", "Shift", "C"], match_key: "5:C", is_customized: false, is_disabled: false },
    { action_id: "panel.copy_path", category: "copy_clipboard", default_canonical: "Ctrl+Alt+C", default_label: "Ctrl+Alt+C", current_canonical: "Ctrl+Alt+C", current_label: "Ctrl+Alt+C", current_keycaps: ["Ctrl", "Alt", "C"], match_key: "3:C", is_customized: false, is_disabled: false },
    { action_id: "panel.clipboard_quick_action", category: "copy_clipboard", default_canonical: "Shift+Enter", default_label: "Shift+Enter", current_canonical: "Shift+Enter", current_label: "Shift+Enter", current_keycaps: ["Shift", "Enter"], match_key: "4:Enter", is_customized: false, is_disabled: false },
    { action_id: "panel.ask_ai_selected", category: "ai_context", default_canonical: "Ctrl+Shift+A", default_label: "Ctrl+Shift+A", current_canonical: "Ctrl+Shift+A", current_label: "Ctrl+Shift+A", current_keycaps: ["Ctrl", "Shift", "A"], match_key: "5:A", is_customized: false, is_disabled: false },
    { action_id: "panel.strip_context", category: "ai_context", default_canonical: "Ctrl+Shift+Backspace", default_label: "Ctrl+Shift+Backspace", current_canonical: "Ctrl+Shift+Backspace", current_label: "Ctrl+Shift+Backspace", current_keycaps: ["Ctrl", "Shift", "Backspace"], match_key: "5:Backspace", is_customized: false, is_disabled: false },
    { action_id: "panel.quick_action_1", category: "quick_actions", default_canonical: "Ctrl+1", default_label: "Ctrl+1", current_canonical: "Ctrl+1", current_label: "Ctrl+1", current_keycaps: ["Ctrl", "1"], match_key: "1:1", is_customized: false, is_disabled: false },
    { action_id: "panel.quick_action_2", category: "quick_actions", default_canonical: "Ctrl+2", default_label: "Ctrl+2", current_canonical: "Ctrl+2", current_label: "Ctrl+2", current_keycaps: ["Ctrl", "2"], match_key: "1:2", is_customized: false, is_disabled: false },
    { action_id: "panel.quick_action_3", category: "quick_actions", default_canonical: "Ctrl+3", default_label: "Ctrl+3", current_canonical: "Ctrl+3", current_label: "Ctrl+3", current_keycaps: ["Ctrl", "3"], match_key: "1:3", is_customized: false, is_disabled: false },
    { action_id: "panel.quick_action_4", category: "quick_actions", default_canonical: "Ctrl+4", default_label: "Ctrl+4", current_canonical: "Ctrl+4", current_label: "Ctrl+4", current_keycaps: ["Ctrl", "4"], match_key: "1:4", is_customized: false, is_disabled: false },
  ];

  const CATEGORY_META = {
    window_nav: { zh: "窗口与导航", en: "Window & Navigation" },
    preview_actions: { zh: "预览与操作", en: "Preview & Actions" },
    copy_clipboard: { zh: "复制与剪贴板", en: "Copy & Clipboard" },
    ai_context: { zh: "AI 与上下文", en: "AI & Context" },
    quick_actions: { zh: "上下文快捷动作", en: "Context Quick Actions" },
  };

  const ACTION_META = {
    "panel.open_settings": { zh: "打开偏好设置", en: "Open Settings" },
    "panel.focus_search": { zh: "聚焦并全选搜索框", en: "Focus & Select Search" },
    "panel.toggle_inline_preview": { zh: "开关右侧内嵌预览", en: "Toggle Inline Preview" },
    "panel.toggle_floating_preview": { zh: "开关独立悬浮预览", en: "Toggle Floating Preview" },
    "panel.toggle_context_menu": { zh: "展开上下文动作菜单", en: "Toggle Action Menu" },
    "panel.alternate_action": { zh: "备选动作 / 翻译原位替换", en: "Alternate Action / Replace Selection" },
    "panel.run_as_admin": { zh: "以管理员身份运行", en: "Run as Administrator" },
    "panel.copy_name": { zh: "复制文件名", en: "Copy File Name" },
    "panel.copy_path": { zh: "复制完整路径", en: "Copy Full Path" },
    "panel.clipboard_quick_action": { zh: "剪贴板 / 短语仅复制", en: "Copy Clipboard / Snippet Only" },
    "panel.ask_ai_selected": { zh: "已选文件送入 AI 助手", en: "Ask AI with Selected Files" },
    "panel.strip_context": { zh: "清除划词 / 剪贴板横幅", en: "Strip Captured Context" },
    "panel.quick_action_1": { zh: "上下文快捷动作 1", en: "Context Quick Action 1" },
    "panel.quick_action_2": { zh: "上下文快捷动作 2", en: "Context Quick Action 2" },
    "panel.quick_action_3": { zh: "上下文快捷动作 3", en: "Context Quick Action 3" },
    "panel.quick_action_4": { zh: "上下文快捷动作 4", en: "Context Quick Action 4" },
  };

  function eventToCanonicalKey(e) {
    if (!e) return null;
    const code = String(e.code || "");
    if (code && Object.prototype.hasOwnProperty.call(CODE_TO_TOKEN, code)) {
      return CODE_TO_TOKEN[code];
    }
    if (code.startsWith("Key") && code.length === 4) {
      const ch = code.charAt(3).toUpperCase();
      if (ch >= "A" && ch <= "Z") return ch;
    }
    if (code.startsWith("Digit") && code.length === 6) {
      const ch = code.charAt(5);
      if (ch >= "0" && ch <= "9") return ch;
    }
    if (/^F([1-9]|1[0-2])$/.test(code)) {
      return code;
    }
    const key = String(e.key || "");
    if (key === " ") return "Space";
    if (key === "Enter") return "Enter";
    if (key === "Backspace") return "Backspace";
    if (key === "Delete") return "Delete";
    if (/^F([1-9]|1[0-2])$/i.test(key)) {
      return key.toUpperCase();
    }
    if (key.length === 1) {
      const upper = key.toUpperCase();
      if ((upper >= "A" && upper <= "Z") || (upper >= "0" && upper <= "9")) {
        return upper;
      }
      if (SUPPORTED_PUNCT.has(key)) {
        return key;
      }
    }
    return null;
  }

  function eventModifierBits(e) {
    let bits = 0;
    if (e.ctrlKey) bits |= MOD_BIT_CTRL;
    if (e.altKey) bits |= MOD_BIT_ALT;
    if (e.shiftKey) bits |= MOD_BIT_SHIFT;
    if (e.metaKey) bits |= MOD_BIT_META;
    return bits;
  }

  function eventToMatchKey(e) {
    const token = eventToCanonicalKey(e);
    if (!token) return null;
    return `${eventModifierBits(e)}:${token}`;
  }

  function eventToCanonicalSpec(e) {
    const token = eventToCanonicalKey(e);
    if (!token) return null;
    const parts = [];
    if (e.ctrlKey) parts.push("Ctrl");
    if (e.altKey) parts.push("Alt");
    if (e.shiftKey) parts.push("Shift");
    if (e.metaKey) parts.push("Win");
    parts.push(token);
    return parts.join("+");
  }

  function createRegistry(initialEntries) {
    let entries = [];
    const byId = new Map();
    const byMatchKey = new Map();
    let signature = "";

    function update(list) {
      const source = Array.isArray(list) && list.length > 0 ? list : DEFAULT_WINDOWS_ENTRIES;
      entries = source.map((item) => ({ ...item }));
      byId.clear();
      byMatchKey.clear();
      const sigParts = [];
      for (const item of entries) {
        if (!item || !item.action_id) continue;
        byId.set(item.action_id, item);
        if (item.match_key) {
          byMatchKey.set(item.match_key, item.action_id);
        }
        sigParts.push(`${item.action_id}=${item.current_canonical || ""}`);
      }
      signature = sigParts.join("|");
    }

    update(initialEntries);

    return {
      update,
      all() {
        return entries;
      },
      get(actionId) {
        return byId.get(actionId) || null;
      },
      label(actionId) {
        const entry = byId.get(actionId);
        return entry && entry.current_label ? entry.current_label : null;
      },
      canonical(actionId) {
        const entry = byId.get(actionId);
        return entry && entry.current_canonical ? entry.current_canonical : null;
      },
      matchEvent(e) {
        const mk = eventToMatchKey(e);
        if (!mk) return null;
        return byMatchKey.get(mk) || null;
      },
      customizedCount() {
        let count = 0;
        for (const item of entries) {
          if (item.is_customized) count += 1;
        }
        return count;
      },
      signature() {
        return signature;
      },
    };
  }

  function actionLabel(actionId, translate) {
    const meta = ACTION_META[actionId];
    if (!meta) return actionId;
    return typeof translate === "function" ? translate(meta.zh, meta.en) : meta.en;
  }

  function categoryLabel(category, translate) {
    const meta = CATEGORY_META[category];
    if (!meta) return category;
    return typeof translate === "function" ? translate(meta.zh, meta.en) : meta.en;
  }

  window.LumenKeybindings = {
    DEFAULT_WINDOWS_ENTRIES,
    PRIMARY_CATEGORIES: ["window_nav", "preview_actions", "copy_clipboard", "ai_context"],
    QUICK_ACTIONS_CATEGORY: "quick_actions",
    eventToCanonicalKey,
    eventModifierBits,
    eventToMatchKey,
    eventToCanonicalSpec,
    createRegistry,
    actionLabel,
    categoryLabel,
  };
})();
