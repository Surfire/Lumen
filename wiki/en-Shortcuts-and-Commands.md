> [← Back to Home](Home) · [简体中文](zh-Shortcuts-and-Commands)

# Cross-Platform Shortcuts, Commands & Parity Reference

Bookmark this page as a compact daily cheat sheet for both **macOS** and **Windows**.

---

## 1. macOS ↔ Windows Keyboard Shortcuts

> **Customizable Recording**: Aside from locked core navigation and text-editing keys (`Esc`, `Enter`, `Tab`, `↑`/`↓`, `PgUp`/`PgDn`, copy/paste/undo, and OS-reserved lifecycle chords), all in-panel command shortcuts below (inline/floating preview, context menu, alternate action, copy name/path, send to AI, strip context, settings, focus search, Windows Run as Admin, and quick actions `1`–`4`) can be recorded, unbound, one-click swapped on conflict, or reset in **Settings → General → Startup & Shortcut → Customize Panel Shortcuts** on both macOS and Windows. Footer, context menu, and menu bar keycaps update live.

### Summon, Navigation & Window Control
| Action | macOS | Windows | Notes |
| :--- | :--- | :--- | :--- |
| **Summon / Hide Lumen** | `⌥Space` (default; supports `⌘Space` or double-tap `Ctrl`/`Option`/`Shift`/`Cmd`) | `Alt+Space` (default; supports standalone `Win`/`RWin` or double-tap `Ctrl`/`Alt`/`Shift`/`Win`) | Customize under Settings → General; tap state machines preserve all OS chords |
| **Direct Clipboard History (Prefix-Free)** | Dedicated clipboard hotkey (unset by default) | Dedicated clipboard hotkey (unset by default) | Opens empty filter box for direct typing; reverse conflict detection vs. main hotkey |
| **Open Settings** | `⌘,` (customizable) | `Ctrl+,` (customizable) | Opens contextually to the relevant tab; macOS syncs menu bar key equivalent |
| **Focus & Select Search Input** | `⌘L` (customizable) | `Ctrl+L` (customizable) | Quickly start a new query |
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
| **Fill a file dialog** | Right-click or `⌘K` | Right-click or `Ctrl+K` | Choose the action for the intended app. Save As keeps the filename. Background dialogs require an explicit menu action. |
| **Secondary Action / Replace Text** | `⌘↩` | `Ctrl+↩` | Swaps Open ↔ Reveal for regular files; replaces editable source text after `tr` |
| **Context Actions Menu** | `⌘K` or `→` at end of input | `Ctrl+K`, `Alt+↩`, or `→` at end of input | **Sort Results…**, **Open in AI Tool… (Desktop & CLI)**, Copy File, Open in Terminal, Open With, Search in Folder, Pin App; press `←` on root menu to return |
| **Run as Administrator** | — | `Ctrl+Shift+↩` | Elevated on-demand launch for apps & local executables/scripts on Windows (Lumen stays zero-UAC; cloud placeholders blocked) |
| **Drag Multi-Selected Files Out** | Drag selected row or multi-select bar (up to 32) | Drag selected row or multi-select bar (`>=6px`, up to 32) | Drag resident search hits, `img` results, or `cb` screenshots/files into chat, mail, browsers, or IDEs (zero cloud hydration) |
| **Toggle Inline Right-Pane Preview** | `⌘Y` | `Ctrl+Y` | macOS opens a steady `960pt` `40/60` seamless glass split pane; `tab` search opens split preview by default |
| **Multi-Select Files / Folders (Drag or AI)** | `⇧↓` / `⇧↑` / `⌘+Click` / `⇧+Click` / checkbox | `Shift+↓` / `Shift+↑` / `Ctrl+Click` / `Shift+Click` / `Ctrl+Space` / checkbox | Select multiple resident local files/folders (cloud placeholders blocked) |
| **Send Selected Files to AI Window** | `⇧⌘A` | `Ctrl+Shift+A` | Opens persistent AI window with `@filename` draft & attached files |
| **Empty-Bar Context Quick Actions** | `⌘1`–`⌘4` | `Ctrl+1`–`Ctrl+4` | One-key Translate / Ask AI / Summarize / Save Snippet (or Ask/Summarize selected files) |
| **Toggle Standalone Floating Preview** | `Space` (while browsing) | `Space` (while browsing) / `F4` / `Ctrl+Shift+Space` | Never interrupts typing inside the search input |
| **File Explorer Spacebar QuickLook** | Native macOS Spacebar | `Space` (Desktop / File Explorer) | Windows-exclusive; toggleable in Settings → General |
| **PDF Preview Zoom (Windows)** | Pinch / window fit | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Continuous scrollable multi-page PDF viewer |
| **Strip Attached Context Banner** | `⌘⇧⌫` | `Ctrl+Shift+Backspace` | Preserves typed text; suppresses that clipboard copy from resurrecting |
| **Copy File Name** | `⌘⇧C` | `Ctrl+Shift+C` | Copies selected item filename |
| **Copy Full Path** | `⌘⌥C` | `Ctrl+Alt+C` | Copies selected item path |
| **Clipboard / Snippet Actions** | `⇧↩` (actions menu in `cb`); `Shift+↑↓`/`⌘+Click` multi-select; `⌘/Ctrl+↩` paste & return; `⌫` edits query, `⌦` / `⌘⌫` deletes item | `Shift+↩` (copy without paste); `Shift+↑↓`/`Ctrl+Click` multi-select; `Ctrl+↩` paste & return; `Backspace` edits query, `Delete` deletes item | Supports full-body search, background offline OCR, type chips & `Tab` filter/sort, inline edit, custom-separator merge, mixed RTFD/`CF_HTML` paste & age×type cleanup |

---

## 2. Built-In Commands & Search Prefixes

| Prefix / Syntax | Purpose | Examples |
| :--- | :--- | :--- |
| **`?` / `？`** | Browse all built-in commands, `s:`/`m:`/`kind:`/`ext:` filters, custom quicklinks & window presets (clickable footer) | `?`, `？` |
| **`tr` / `translate` / `译` / `翻译`** | Streaming translation (auto `zh`↔`en` or 12 target languages) | `tr:zh Launch notes`, `tr:ja Good morning`, bare `tr` with selection |
| **`ai` / `qa` / `问`** | **Personal Agent 2.0 & Local Folder RAG** (fast inline block Markdown; `⌘↩`/`Ctrl+↩` escalates to persistent AI window with Sessions, `MEMORY.md`, `SKILL.md`, MCP & diff approvals) | `ai summarize this folder`, `qa Explain Rust atomics`, `Tab` into folder → `ai late fee?` |
| **`tab` / `标签页`** | Zero-extension cross-browser tab search (default split preview + direct jump; `⌘K`/`Ctrl+K` to close or copy Markdown link) | `tab github`, `tab docs` |
| **`img`** | 100% offline natural-language image search | `img red sailboat`, `img architecture whiteboard` |
| **`cb` / `clip`** | Private clipboard history (instant filtering, on-demand offline screenshot OCR & 90s sensitive auto-expiry) | `cb`, `cb invoice` |
| **`win`** (also `分屏` / `窗口` on Win) | Adaptive tiling, custom ratios, swap/rotate & batch restore (+ 6 optional global tiling hotkeys in Settings) | `win auto`, `win 21`, `win swap`, `win rotate`, `win restore` |
| **`g`** | Google Search (enabled by default) | `g rust soa` |
| **`gh` / `wiki` / `map`** | GitHub / Wikipedia / Google Maps (opt-in under Settings → Quicklinks) | `gh Surfire/Lumen`, `wiki Bayes` |
| **`s:` / `size:`** | Sub-ms file size filter or global sort (`Tab` autocomplete; also bare `big`/`small`) | `report s:>10mb`, `s:desc pdf`, `ext:pdf big` |
| **`m:` / `modified:` / `time:`** | Sub-ms modified time filter or global sort (`Tab` autocomplete; also bare `new`/`old` & clipboard) | `m:today`, `contract time:desc`, `m:7d s:desc`, `cb new` |
| **`kind:`** | Filter by category (`doc`, `image`, `video`, `audio`, `code`, `archive`, `folder`, `app`) | `kind:doc invoice`, `kind:folder design` |
| **`ext:` / `.ext`** | Filter by extension | `ext:pdf proposal`, `.xlsx budget`, `proposal pdf` |
| **`path:` / `/...` / `~/...`** | Filter by path prefix | `path:~/Work/ spec` |
| **`"..."` / `“...”`** | Exact phrase matching | `"Q4 review"` |
| **`define`** (or bare word) | Dictionary lookup card (Windows also accepts `dict`) | `ephemeral`, `define resilience` |
| **Math / Units / FX** | Instant calculator, unit math & 31-currency 0 ms FX | `(120+80)*1.13`, `5 km to mi`, `$100 to cny` |

---

## 3. macOS vs. Windows Feature Parity (v0.17.1)

| Feature | macOS (`v0.17.1`) | Windows (`v0.17.1`) |
| :--- | :--- | :--- |
| Rust `mmap` cold start, global time/size sort, 2-char CJK bigram & non-blocking wake | ✅ `<db>-names.soa` + FFI v2 mtime/size + unified fusion & sort pill/menu | ✅ `<db>-names.soa` + unified fusion & sort pill/menu + Explorer FAYT + standalone `Win`/`RWin` |
| Personal Agent 2.0 (`ai` window, parallel sessions, approvals, MCP) | ✅ Native SwiftUI + MRU streaming Markdown + approval-first Quick Ask writes | ✅ Shared WebView2 + **parallel multi-session runs** + O(1) streaming Markdown + MCP pool |
| Active `CoarseIvf` ANN hybrid RRF RAG & multi-file AI | ✅ `872 B/vec` shortlist + `<5ms` 1..=5 file pre-assembly + `⌘1`–`⌘4` | ✅ `872 B/vec` shortlist + `Ctrl/Shift+Click`/`Ctrl+Shift+A` + `Ctrl+1`–`4` |
| 3-step first-run onboarding, micro-motion & native surfaces | ✅ `LumenTheme`/`LumenMotion` + `960pt` 40/60 glass preview | ✅ `tokens.css` motion + Win11 Acrylic/Mica + 5s idle suspend |
| Open in AI Tools (Desktop & CLI) & Multi-File Drag-Out (up to 32) | ✅ Lazy submenu + AppKit `NSDraggingSession` multi-file/`img`/`cb` drag | ✅ Lazy submenu + OLE `DoDragDrop` (cross-folder `CF_HDROP` hardened) |
| Zero-Extension Browser Tab Search (`tab`) & Split Preview Jump | ✅ 7 browsers via silent AppleScript check + unified permissions card + default preview | ✅ Native `IUIAutomation` (zero debug ports) + default preview jump |
| Custom Web Quicklinks, Pinned Apps & Migration | ✅ Supported + preview-confirmed import | ✅ **Full parity** + cross-platform `quicklinks` bundle sync |
| Multi-level `Tab` scope, live `s:`/`m:` autocomplete & aliases | ✅ Supported (`0.28–0.42 ms`) | ✅ Supported (`0.28–0.42 ms`) |
| Live 8-Language UI & ECDSA P-256 Signed Mirror Updates | ✅ Live `LumenLocaleState` hot-switch + `CryptoKit.P256` + `setup-local-signing.sh` | ✅ `windows/ui/i18n.js` + Win32 CNG `BCryptVerifySignature` + 8-lang zero-UAC installer |
| Battery-First Power Mode & Schema v6 | ✅ `PowerPolicy` + E-core QoS + external `content_fts` + O(1) coverage (`0%` steady) | ✅ `PowerPolicy` + `EcoQoS` + external `content_fts` + O(1) coverage (`0%` steady) |
| Inline (`⌘Y`/`Ctrl+Y`) & Floating previews | ✅ `960pt` jitter-free glass split + shared `lumen_preview_*` / PDFKit | ✅ Sandboxed WebView2 + async MTA PDF rasterization + LRU + zero-copy media |
| File Explorer Spacebar QuickLook | Native macOS feature | ✅ **Windows-exclusive** (incl. Win11 tabs & RDP support) |
| Open/Save Dialog Quick Switch | ✅ Supported (incl. sandboxed sheets) | ✅ Supported (`IFileDialog` / `#32770` + Win11 tabs) |
| Selection Pass-Through (incl. Electron/AGY), 60s clipboard & replace | ✅ Dual AX wake + `SystemWide` + deep BFS + `⌘↩` replace | ✅ UIA 64-hop + `FindAll` nested WebView docs + `Ctrl+↩` replace |
| Dedicated Permanent Snippets (`{{date}}`, `{{clipboard}}`) | ✅ Supported | ✅ Supported |
| Private Clipboard History (`cb`, off by default, v0.17.0 upgrade) | ✅ Full-body & background offline Vision OCR/vector backfill + type chips & `Tab` filter/time sort + source app icons + quieter defaults + `Del`/`⌘⌫` delete + RTFD | ✅ Full-body & background offline WinRT OCR/vector backfill + type chips & `Tab` filter/time sort + source app icons + quieter defaults + `Delete` delete + `CF_HTML` |
| Adaptive Window Tiling `win`, Swap/Rotate & 6 Optional Global Hotkeys | ✅ `win swap`/`rotate`/`rotate-ccw` + 6 optional global tiling hotkeys | ✅ `win swap`/`rotate`/`rotate-ccw` + 6 optional global tiling hotkeys (UIPI-safe skip) |
| `tr` / Gemma 2, 1-Click Mira Discovery, Web Search & Headless CLI | ✅ Metal GPU + Mira discovery + opt-in `web_search`/`web_fetch` + `lumen search/agent --json` | ✅ Vulkan/AVX2 + Mira discovery + opt-in `web_search`/`web_fetch` + bundled `lumen.exe` |
| Local Offline Image OCR | ✅ Apple Vision OCR (persistent `--batch` pool) | ✅ WinRT `Windows.Media.Ocr` |
| Multi-Browser Bookmarks | Chrome / Canary / Edge / Brave / Arc / Vivaldi / Dia / **Safari** | Chrome / Canary / Edge / Brave / Arc / Vivaldi / **Firefox** |
| Local Executable Scripts (`@lumen.*`) | ✅ Any executable script | ✅ `.ps1` / `.cmd` / `.bat` |
| Platform-Specific Extras | **Apple Shortcuts**, **General Settings System Permissions card**, opt-in **Contacts / Calendar / Reminders** | **Standalone `Win`/`RWin` wake**, **Run as Administrator** (`Ctrl+Shift+↩`), **Portable mode** (`portable.flag`), **default zero-UAC NTFS MFT**, **Explorer Spacebar QuickLook** |

---

**Next Guide**: [FAQ, Troubleshooting & CLI Reference →](en-FAQ-and-Troubleshooting)
