> [← Back to Home](Home) · [简体中文](zh-Shortcuts-and-Commands)

# Cross-Platform Shortcuts, Commands & Parity Reference

Bookmark this page as a compact daily cheat sheet for both **macOS** and **Windows**.

---

## 1. macOS ↔ Windows Keyboard Shortcuts

### Summon, Navigation & Window Control
| Action | macOS | Windows | Notes |
| :--- | :--- | :--- | :--- |
| **Summon / Hide Lumen** | `⌥Space` (default; customizable e.g. `⌘Space`) | `Alt+Space` (default; customizable e.g. `Ctrl+Space`) | Record any custom shortcut in Settings → General |
| **Open Settings** | `⌘,` | `Ctrl+,` | Opens contextually to the relevant tab |
| **Focus & Select Search Input** | — | `Ctrl+L` | Quickly start a new query |
| **Move Selection** | `↑` / `↓` | `↑` / `↓` | Fully IME-safe during CJK composition |
| **Page Up / Page Down (8 rows)** | `PgUp` / `PgDn` | `PgUp` / `PgDn` | Also scrolls Q&A / script output / PDF previews |
| **Jump to First / Last Row** | `Home` / `End` | `Home` / `End` | Windows also supports `Ctrl+Home` / `Ctrl+End` while typing |
| **Enter Folder Scope / Complete Command** | `Tab` | `Tab` | Drills into highlighted folders or fills command prefixes |
| **Pop Folder Scope Level** | `Backspace` (empty query) | `Backspace` (empty query) | Steps up one breadcrumb level |
| **Layered Dismiss / Back / Cancel** | `Esc` (`←` goes back in submenus) | `Esc` (`←` goes back in submenus) | Floating preview → submenu back → context menu → inline preview → card / cancel AI → clear query → pop scope → hide panel |
| **Movable Panel & Per-Monitor Reset** | Drag header / double-click header margin | Drag non-interactive header / double-click margin | Per-display independent position memory; double-click resets only the active monitor |

### File Actions, Previews & Context
| Action | macOS | Windows | Notes |
| :--- | :--- | :--- | :--- |
| **Primary Action** | `↩` | `↩` | Open/reveal file, launch app, paste snippet, submit/copy `tr`/`qa`, run Quick Switch |
| **Secondary Action / Replace Text** | `⌘↩` | `Ctrl+↩` | Swaps Open ↔ Reveal for regular files; replaces editable source text after `tr` |
| **Context Actions Menu** | `⌘K` | `Ctrl+K` or `Alt+↩` | **Open in AI Tool… (Desktop & CLI)**, Copy File, Open in Terminal, Open With, Search in Folder, Pin App |
| **Run as Administrator** | — | `Ctrl+Shift+↩` | Elevated on-demand launch for apps & local executables/scripts on Windows (Lumen stays zero-UAC; cloud placeholders blocked) |
| **Drag Resident Files Out** | Drag result row | Drag result row (`>=6px`) | Drag resident local files directly into chat, mail, Explorer, or IDEs (zero cloud hydration) |
| **Toggle Inline Right-Pane Preview** | `⌘Y` | `Ctrl+Y` | macOS locks panel at steady `860pt` and follows selection |
| **Toggle Standalone Floating Preview** | `Space` (while browsing) | `Space` (while browsing) / `F4` / `Ctrl+Shift+Space` | Never interrupts typing inside the search input |
| **File Explorer Spacebar QuickLook** | Native macOS Spacebar | `Space` (Desktop / File Explorer) | Windows-exclusive; toggleable in Settings → General |
| **PDF Preview Zoom (Windows)** | Pinch / window fit | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Continuous scrollable multi-page PDF viewer |
| **Strip Attached Context Banner** | `⌘⇧⌫` | `Ctrl+Shift+Backspace` | Preserves typed text; suppresses that clipboard copy from resurrecting |
| **Copy File Name** | `⌘⇧C` | `Ctrl+Shift+C` | Copies selected item filename |
| **Copy Full Path** | `⌘⌥C` | `Ctrl+Alt+C` | Copies selected item path |
| **Clipboard / Snippet Alternate** | `⇧↩` (opens actions in `cb`) | `Shift+↩` (copy clipboard/snippet without pasting) | Fast reuse without auto-paste |

---

## 2. Built-In Commands & Search Prefixes

| Prefix / Syntax | Purpose | Examples |
| :--- | :--- | :--- |
| **`?` / `？`** | Browse all built-in commands, `s:`/`m:`/`kind:`/`ext:` filters, custom quicklinks & window presets (clickable footer) | `?`, `？` |
| **`tr` / `translate` / `译` / `翻译`** | Streaming translation (auto `zh`↔`en` or 12 target languages) | `tr:zh Launch notes`, `tr:ja Good morning`, bare `tr` with selection |
| **`qa`** | Streaming Q&A & **Zero-Cloud Local Folder RAG** (Markdown + clickable `[1]` PDF jumps) | `qa Explain Rust atomics`, `Tab` into folder → `qa late fee?` |
| **`img`** | 100% offline natural-language image search | `img red sailboat`, `img architecture whiteboard` |
| **`cb` / `clip`** | Private clipboard history (with instant filtering) | `cb`, `cb invoice` |
| **`win`** (also `分屏` / `窗口` on Win) | Adaptive window tiling, custom ratios & batch restore | `win auto`, `win 21`, `win 70:30`, `win restore` |
| **`g`** | Google Search (enabled by default) | `g rust soa` |
| **`gh` / `wiki` / `map`** | GitHub / Wikipedia / Google Maps (opt-in under Settings → Quicklinks) | `gh Surfire/Lumen`, `wiki Bayes` |
| **`s:` / `size:`** | Sub-ms file size filter (with live Tab autocomplete) | `report s:>10mb`, `s:1mb..50mb pdf` |
| **`m:` / `modified:`** | Sub-ms modified time filter (with live Tab autocomplete) | `m:today`, `contract m:week`, `m:>2026-01-01` |
| **`kind:`** | Filter by category (`doc`, `image`, `video`, `audio`, `code`, `archive`, `folder`, `app`) | `kind:doc invoice`, `kind:folder design` |
| **`ext:` / `.ext`** | Filter by extension | `ext:pdf proposal`, `.xlsx budget`, `proposal pdf` |
| **`path:` / `/...` / `~/...`** | Filter by path prefix | `path:~/Work/ spec` |
| **`"..."` / `“...”`** | Exact phrase matching | `"Q4 review"` |
| **`define`** (or bare word) | Dictionary lookup card (Windows also accepts `dict`) | `ephemeral`, `define resilience` |
| **Math / Units / FX** | Instant calculator, unit math & 31-currency 0 ms FX | `(120+80)*1.13`, `5 km to mi`, `$100 to cny` |

---

## 3. macOS vs. Windows Feature Parity (v0.9.1)

| Feature | macOS (`v0.9.1`) | Windows (`v0.9.1`) |
| :--- | :--- | :--- |
| Shared Rust SoA search & 8 GB Low-RAM tier | ✅ `70.1 MiB` for 500K (`0.36 ms`) | ✅ `42.6 MiB` for 500K (`0.93 ms`, AVX2 SIMD) |
| Movable panel, per-display memory & native backdrop | ✅ `NSVisualEffectView` + per-display memory & reset | ✅ **Win11 Acrylic / Mica** + per-display memory & reset |
| Open in AI Tools (Desktop & CLI) & File Drag-Out | ✅ Lazy submenu + `.onDrag` resident file drag | ✅ Lazy submenu (`-EncodedCommand`) + OLE `DoDragDrop` |
| Custom Web Quicklinks, Pinned Apps & Migration | ✅ Supported + preview-confirmed import | ✅ **Full parity** + cross-platform `quicklinks` bundle sync |
| Multi-level `Tab` scope, live `s:`/`m:` autocomplete & aliases | ✅ Supported (`0.28–0.42 ms`) | ✅ Supported (`0.28–0.42 ms`) |
| Zero-cloud local folder RAG `qa`, Markdown & `[1]` PDF jumps | ✅ Native `NSTextView` Markdown + scanned inventory fallback | ✅ Pure-DOM WebView2 Markdown + scanned inventory fallback |
| 8 Native Languages & 1-Click Alfred / Raycast Migration | ✅ Zero-fallback 8 locales + preview-confirmed import | ✅ 8 UI locales + 8-language installer + secret-free bundle |
| Battery-Quiet Power Mode (`0%` steady idle CPU) | ✅ Zero-polling `PowerStateMonitor` (~265× lower idle CPU) | ✅ `WM_POWERBROADCAST` + `EcoQoS` (`0%` steady idle) |
| Inline (`⌘Y`/`Ctrl+Y`) & Floating previews | ✅ Persistent `860pt` jitter-free + PDFKit / WebKit | ✅ Sandboxed WebView2 + continuous zoomable PDF + non-blocking Word |
| File Explorer Spacebar QuickLook | Native macOS feature | ✅ **Windows-exclusive** (incl. Win11 tabs & RDP support) |
| Open/Save Dialog Quick Switch | ✅ Supported (incl. sandboxed sheets) | ✅ Supported (`IFileDialog` / `#32770` + Win11 tabs) |
| Selection Pass-Through (incl. Electron), 60s clipboard & replace | ✅ AX + `⌘↩` in-place replace | ✅ UIA + Chromium wake + `Ctrl+↩` in-place replace |
| Dedicated Permanent Snippets (`{{date}}`, `{{clipboard}}`) | ✅ Supported | ✅ Supported |
| Private Clipboard History (`cb`) | ✅ Supported | ✅ Supported (with image thumbnails & file lists) |
| Adaptive Window Tiling `win` & custom ratios | ✅ Supported | ✅ Supported (per-monitor DPI + UIPI-safe skip) |
| `tr` / Built-In Gemma 2 & local `oMLX`/`Ollama` | ✅ Metal GPU + thermal pacing + region-aware mirror | ✅ Vulkan GPU / CPU AVX2 + hardware advice + offline import |
| Local Offline Image OCR | ✅ Apple Vision OCR | ✅ WinRT `Windows.Media.Ocr` |
| Multi-Browser Bookmarks | Chrome / Canary / Edge / Brave / Arc / Vivaldi / Dia / **Safari** | Chrome / Canary / Edge / Brave / Arc / Vivaldi / **Firefox** |
| Local Executable Scripts (`@lumen.*`) | ✅ Any executable script | ✅ `.ps1` / `.cmd` / `.bat` |
| Platform-Specific Extras | **Apple Shortcuts**, **guided Full Disk Access**, opt-in **Contacts / Calendar / Reminders** | **Run as Administrator** (`Ctrl+Shift+↩`), **Portable mode** (`portable.flag`), **default zero-UAC NTFS MFT**, **Explorer Spacebar QuickLook** |

---

**Next Guide**: [FAQ, Troubleshooting & CLI Reference →](en-FAQ-and-Troubleshooting)
