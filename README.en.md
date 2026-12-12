<p align="center">
  <img src="assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>Everything-speed whole-disk search + Personal AI Agent (v0.12.0) — 100% open source on macOS &amp; Windows.</strong><br>
  One shared Rust incremental, <code>mmap</code> &amp; unified lexical/RRF fusion core wrapped in true native OS shells (AppKit/SwiftUI on macOS, Win32/WebView2 on Windows)—unifying non-blocking hotkey panel wake, zero-rebuild 2-char CJK bigram acceleration &amp; interruptible search, O(1) recent files, hardened <code>ai</code> Personal Agent (approval-first Quick Ask writes, direct-exec L0, persistent MCP pool), Windows opt-in clipboard &amp; standalone <code>Win</code> key wake, and rollback-proof signed auto-updates with zero subscriptions.
</p>

<p align="center">
  <a href="https://github.com/Surfire/Lumen/releases/latest"><img src="https://img.shields.io/github/v/release/Surfire/Lumen?style=flat-square&color=e11d48&label=Release" alt="Latest Release"></a>
  <a href="https://github.com/Surfire/Lumen/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Surfire/Lumen/ci.yml?branch=main&style=flat-square&label=CI" alt="CI Status"></a>
  <img src="https://img.shields.io/badge/Platform-macOS_14%2B_%7C_Windows_11%2F10_x64-1e293b?style=flat-square" alt="Platform">
  <img src="https://img.shields.io/badge/Engine-Rust_%2B_AppKit%2FSwiftUI_%2B_Win32%2FWebView2-0f172a?style=flat-square" alt="Stack">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-10b981?style=flat-square" alt="MIT License"></a>
</p>

<p align="center">
  <strong>English</strong> ·
  <a href="README.md">简体中文</a> ·
  <a href="https://github.com/Surfire/Lumen/wiki">Wiki Docs</a> ·
  <a href="https://surfire.github.io/Lumen/">Website</a> ·
  <a href="https://github.com/Surfire/Lumen/discussions">Discussions</a>
</p>

<p align="center">
  <a href="#see-it-in-action">Live Demos</a> ·
  <a href="#try-it-in-30-seconds">30-Second Tour</a> ·
  <a href="#six-everyday-workflows-solved-in-one-bar">Core Workflows</a> ·
  <a href="#interface-gallery">Gallery</a> ·
  <a href="#head-to-head-comparison">Comparison</a> ·
  <a href="#verified-benchmarks">Benchmarks</a> ·
  <a href="#four-hard-privacy-and-safety-boundaries">Privacy</a> ·
  <a href="#quick-install-and-docs">Install &amp; Setup</a>
</p>

<p align="center">
  <img src="assets/readme/lumen-hero-en.png" width="100%" alt="Lumen for macOS: instant whole-disk search, Open/Save Quick Switch, selection pass-through, and local AI">
</p>

| **0.79 ms** · Pinyin &amp; keystroke hits | **70.1 MiB** · 500K files on 8GB tier | **8 Locales · MIT** · $0 open source | **0 silent pulls** · Battery-quiet idle |
| :---: | :---: | :---: | :---: |
| 6×+ faster p95 than `mdfind`; 1.67M in 144.7 MiB | Just 42.6 MiB on Windows x64 (AVX2 SIMD) | 8 native languages &amp; installers, zero paywalls | Strict cloud boundaries; ~265× lower idle CPU |

---

## See It in Action

<table>
  <tr>
    <td width="50%" align="center">
      <img src="assets/readme/demo-quick-switch.gif" width="100%" alt="Real macOS recording: Open/Save Dialog Quick Switch demo"><br>
      <sub><b>Real Screen Capture · Dialog Quick Switch</b>: Summon inside any Open/Save panel to pin active Finder windows or fuzzy-jump folders—preserving Save-As filenames with zero clipboard pollution.</sub>
    </td>
    <td width="50%" align="center">
      <img src="assets/readme/demo-selection-context.gif" width="100%" alt="Real macOS recording: cross-app text selection pass-through, translation, and in-place replacement demo"><br>
      <sub><b>Real Screen Capture · Selection &amp; In-Place Replace</b>: Captures selection across native apps, browsers, and Electron/Antigravity, pipes into <code>tr</code>/<code>qa</code>, replaces via <code>⌘↵</code>, and keeps clipboard fallback restrained to 60s.</sub>
    </td>
  </tr>
</table>

---

## Try It in 30 Seconds

| Try doing this | What Lumen does immediately |
| :--- | :--- |
| Type `Q4 plan pdf`, `nf`, `docment`, or `report s:>10mb m:week` | Multi-keyword, pinyin/initials, camelCase acronyms, 1-char typo tolerance, **0.13–0.29 ms** live incremental index patching, and `s:`/`m:` autocomplete filters |
| Type `ai summarize these files` or ask a natural question | **Built-in Personal Agent 2.0 (`qa` compatible)**: Fast inline Markdown Q&amp;A with clickable `[1] P.12` PDF jumps; press `⌘↵` / `Ctrl+↵` or trigger file edits/shell commands to escalate into the persistent AI window with Sessions, `MEMORY.md`, `SKILL.md`, and pure-Rust MCP tools |
| Multi-select search hits (`⇧↓` / `Ctrl+Click`) → `⇧⌘A` / `Ctrl+Shift+A` | Pick multiple local files or folders directly from search results and hand them straight to the AI Assistant window as `@filename` context |
| Select text or files anywhere &amp; press your hotkey | Empty bar surfaces **`⌘1`–`⌘4` / `Ctrl+1`–`Ctrl+4`** quick action pills (Translate / Ask AI / Summarize / Save Snippet, or Ask/Summarize selected files) across native apps, browsers, and Antigravity / VS Code; `⌘↵` / `Ctrl+↵` replaces editable text in place |
| Summon Lumen inside an Open / Save dialog | **Quick Switch**: Pins active Finder / Explorer folders and lets you fuzzy-jump to any folder without overwriting the Save filename |
| Press `Tab` on a folder or type `kh quote` | Drill down multi-level folder breadcrumbs (space-safe) or filter by project alias; `⌘K` / `Ctrl+K` supports **Open in AI Tools (Desktop &amp; CLI)**, copying/dragging out resident files, Terminal, and Windows `Ctrl+Shift+Enter` Run as Admin |
| Press `Space` in Windows File Explorer | **Windows-Exclusive QuickLook** (toggleable): macOS-style instant Space preview for images, streaming video, code, Office docs, and continuous PDFs |
| Type a snippet alias (`ribao` / `sig`) | Dedicated permanent Snippets expand `{{date}}`, `{{time}}`, `{{datetime}}`, and `{{clipboard}}`; **1-click preview import** from Alfred &amp; Raycast |
| Type `win`, `cb`, or `img sailboat` | Orientation-aware window tiling with batch restore, private image/file clipboard history with rich previews, and 100% offline image search |

<details>
<summary>Expand Full Command &amp; Shortcut Cheat Sheet (macOS / Windows)</summary>

| Command / Shortcut | Action |
| :--- | :--- |
| **`⌘Y` / `Ctrl+Y`** | Toggle **Inline Preview** inside the right pane (Markdown, lock-free Word/RTF, multi-sheet Excel tabs, code, continuous or matched-page PDF) |
| **`Space`** (results / Win Explorer) | Toggle standalone **Floating Preview Window** auto-scaled to content aspect ratios (also triggers Windows Explorer QuickLook) |
| **`⌘K` / `Ctrl+K`** | Open Context Actions menu (**Open in AI Tool…**, Copy File, Copy Path/Name, Open in Terminal, Open With, Search in Folder, Linked Media; `Esc`/`←` navigates back from submenus) |
| **`Ctrl+Shift+Enter`** (Windows) | **Run as Administrator** on demand for apps and local executables/scripts (Lumen stays zero-UAC; cloud placeholders blocked) |
| **Drag Header / Double-Click Reset** | Drag the search bar on both macOS & Windows with **per-monitor position memory**, double-click header margin to reset the active display, and drag resident file rows directly into other apps |
| **`tr:zh Text`** / bare **`tr`** with selection | Streaming inline translation; `↩` copies result, and **`⌘↵` / `Ctrl+↵`** replaces editable frontmost text in place |
| **`ai Question`** (`qa` / `问` alias) | **Personal Agent 2.0 &amp; Local RAG**: Fast inline block Markdown with clickable `[1] P.12` PDF jumps; **`⌘↩` / `Ctrl+↩`** promotes to persistent AI window (Sessions, `MEMORY.md`, `SKILL.md`, MCP &amp; diff approvals) |
| **`⇧↓`/`Shift+↑↓` · `Ctrl+Click` · `⇧⌘A`/`Ctrl+Shift+A`** | Multi-select local files/folders in search results (Windows also supports `Shift+Click` &amp; `Ctrl+Space`) and send directly to the AI Assistant window |
| **`⌘1`–`⌘4` / `Ctrl+1`–`Ctrl+4`** | One-key empty-bar context actions when text or files are captured (Translate / Ask AI / Summarize / Save Snippet, or Ask/Summarize files) |
| **`s:>10mb`** / **`m:week`** | Sub-millisecond in-memory file size (`size:`) and modified-time (`modified:today/week/7d`) filters with `Tab`-completable hint pills |
| **`⌘⇧⌫` / `Ctrl+Shift+Backspace`** | Strip attached context while keeping typed text intact (marked handled so the same clipboard copy never resurrects) |
| **`img query`** | Explicit cross-modal offline image &amp; semantic document search (top image matches also surface automatically from the main bar) |
| **`$100 to cny`** / `50 eur in usd` | 0 ms cached FX currency conversion and unit math using daily-refreshed offline rates |
| **Type a standalone word** (macOS) | Prefix-free macOS System Dictionary definition summary (type a space to resume file search) |
| **`?` / `？`** | Browse all built-in commands, **`s:`/`m:`/`kind:`/`ext:` filter shortcuts**, custom quicklinks & window presets (clickable from empty-panel footer) |

</details>

---

## Six Everyday Workflows Solved in One Bar

### 01 · Whole-Disk ~1 ms Engine Lookup, Unified Fusion, CJK Bigram Speedup &amp; Non-Blocking Wake (v0.12.0)
- **~1 ms Engine Lookup Across 1.67M Files, `mmap` Cold Start &amp; 0.13–0.29 ms Live Patching**: Shared Rust core crates (`lumen-domain`/`lumen-net`/`lumen-preview`) add a read-only `mmap` flat cache (`<db>-names.soa` with CRC32 + `scope_hash`), SQLite `item_delta` live patching (`disk_fallbacks == 0`), a persistent `SearchPool`, camelCase/underscore acronym hits, 1-char Myers typo tolerance, **2.51× faster** binary FFI, and non-blocking hotkey panel wake on both OSes (zero synchronous UIA/COM probes before `ShowWindow`/`orderFront`; cold/warm/idle-suspend GUI first-frame wake is measured end-to-end against the `p95 ≤ 100 ms` gate in [Benchmark Protocol](docs/BENCHMARK.md)). **500K files fit inside 70.1 MiB (0.36 ms in-memory engine p50)** on macOS and **42.6 MiB (0.93 ms in-memory engine p50)** on Windows 11, while 1,667,692 real disk items fit in **144.7 MiB** (engine pinyin initials **0.79 ms**).
- **Sub-Millisecond Structured Filters &amp; Built-In Pinyin**: Zero extra `stat()` calls power **0.28–0.42 ms** `s:` / `m:` filtering with autocomplete hints, paired with full pinyin/initials, shorthand aliases (`vsc`, `ps`, `wx`), and hashed local usage affinity.
- **Inspect Any Format Before Opening It**: Press **`⌘Y` / `Ctrl+Y`** for inline preview or **`Space`** for an adaptive floating window—rendering offline Markdown (local images &amp; light/dark media, never hanging on external badges), lock-free cancellable Word/RTF (zero blank stalls on rapid switching), multi-sheet Excel tabs, code, and PDFs (amber-highlighted match pages on macOS, **continuous scrollable &amp; zoomable viewer** on Windows). Windows also brings **Explorer Space QuickLook** (images, streaming video, code, Office, PDF—toggleable in Settings).
- **True Native Shells &amp; 8 Native Languages (Zero Electron)**: `AppKit / SwiftUI` + `FSEvents` on macOS 14+; `Win32 + WebView2` + `ReadDirectoryChangesW` (auto zero-UAC NTFS MFT acceleration + portable `portable.flag`) on Windows 11/10. Ships in **English, Simplified/Traditional Chinese, Japanese, Korean, French, German, and Spanish** across UI and Windows installer.

### 02 · Dialog Quick Switch & Tab Folder Scope: Stop Dragging Folders Around
- **Open / Save Quick Switch**: Summon Lumen inside Chrome, Edge, WeChat, TextEdit, or any macOS file sheet to pin open Finder windows or search folders across your disk—switching paths instantly while keeping your Save filename intact and your clipboard untouched.
- **`Tab` Folder Scoping & Project Aliases**: Hit **`Tab`** on any directory to lock search into space-safe breadcrumbs (`Backspace` pops up, `Esc` exits), or bind short aliases like `kh quote` to jump straight to one project.
- **`⌘K` Complete File Toolkit**: Copy real file objects (blocked for online-only cloud files), open in Ghostty / Warp / iTerm2 / WezTerm / Alacritty / Terminal, launch via lazy-loaded **Open With**, or search inside the enclosing folder.

### 03 · Selection Pass-Through & 60s-Fresh Clipboard: Context Without Clutter
- **Native, Browser & Electron Selection**: Captures up to 32 selected Finder items or frontmost text on summon without reading file contents—spanning native macOS apps, browsers, and **Electron / Chromium apps (Antigravity, VS Code)**. Type `tr` to translate and hit **`⌘↵`** to replace editable text in place.
- **Zero Stale-Clipboard Nagging**: Background checks inspect only change counters, never silently reading text. Only new external plain-text copies within **60 seconds** trigger the context banner, and once used (`tr` / `qa` / quicklink / script) or stripped with **`⌘⇧⌫`**, old clipboard items stay silent.

### 04 · Dedicated Permanent Snippets: Keep Templates Out of Clipboard Eviction
- **Stored Safely Apart From Clipboard History**: Manage daily updates, email signatures, SQL snippets, and boilerplate replies inside **Settings → Snippets**, saved independently with automatic legacy migration.
- **Aliases, Live Previews & Dynamic Variables**: Trigger by short alias (`ribao`, `sig`), preview expanded output inline, optionally pin top snippets on an empty bar, and inject single-pass `{{date}}`, `{{time}}`, `{{datetime}}`, and `{{clipboard}}` variables.

### 05 · Personal Agent 2.0, Quantized Hybrid RAG &amp; Battery-Quiet Engine
- **Cross-Platform Personal Agent 2.0 (`ai`, `qa`-compatible)**: Persistent standalone AI window (FTS5 Sessions + editable `MEMORY.md` + portable `SKILL.md` + pure-Rust Stdio/HTTP MCP bridge), tiered approvals (`Auto Safe` / `Auto All` / `Ask`) with per-risk `AllowSession`, automatic file backups + 1-click restore, `sudo`/UAC terminal handoff, Anthropic/OpenAI Prompt Caching, thinking-level selector, and multi-file handoff straight from search results.
- **Quantized ANN Hybrid RRF + Zero-Cloud Local RAG**: Two-stage `QuantizedMatrix` vectors (**872 B/vector**, **43.2% less RAM** than `f16`, **`>= 98%` Top-10 recall**) power hybrid BM25 + Dense RRF fusion across `Mode::All` and local folder RAG, rendered as native block syntax-highlighted Markdown with clickable `[1] file.pdf · P.12` PDF jumps while enforcing `SF_DATALESS` and credential boundaries.
- **1-Click Gemma 2, Local `oMLX`/`Ollama` &amp; Signed Mirror Auto-Updates**: Region-aware mirror setup (HuggingFace / **HF-Mirror**), local `127.0.0.1` **oMLX / Ollama** support, and ECDSA P-256 + SHA-256 verified auto-updates with automatic CDN mirror fallback—while zero-polling power/thermal monitors and EcoQoS cut idle watcher CPU by **~265×** (`0%` steady idle on both OSes).

### 06 · 1-Click Migration &amp; Built-In Daily Utilities
- **Migrate From Alfred &amp; Raycast With Preview Confirmation**: Built-in `src/migrate.rs` parses Alfred `.alfredsnippets`/Web Searches, Raycast Snippets/Quicklinks/Scripts, and secret-free `LumenConfigBundle` exports—previewing exact item counts before importing.
- **Orientation-Aware Tiling (`win`) &amp; Everyday Kit**: Anti-overlap landscape/portrait tiling with batch restore, private image/file clipboard history (`cb`), prefix-free macOS Dictionary, 0 ms cached FX &amp; unit math (`$100 to cny`), multi-browser bookmarks, opt-in Contacts/Calendar/Reminders, and verified in-place auto-updates (**Stable / Prerelease channels**).

---

## Interface Gallery

### Visual-First Search & Unified Document Previews (Light & Dark)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/search-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/readme/search-light.png">
    <img src="assets/readme/search-light.png" width="96%" alt="Lumen visual-first search, Tab folder scope, and matched-page PDF preview showcase">
  </picture>
</p>

### Flagship Workflows Overview (Quick Switch · Selection & 60s Clipboard · Snippets · Tiling)

<p align="center">
  <img src="assets/readme/workflows-showcase-en.png" width="96%" alt="Lumen workflows showcase: Quick Switch, selection and 60s clipboard pass-through, dedicated Snippets, and adaptive tiling">
</p>

### Native Settings Center & Dedicated Snippets Tab (Light & Dark Real Captures)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/settings-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/readme/settings-light.png">
    <img src="assets/readme/settings-light.png" width="96%" alt="Lumen native Settings experience showing the Snippets tab in Light and Dark mode">
  </picture>
</p>

---

## Head-to-Head Comparison

<p align="center">
  <img src="assets/readme/comparison-en.png" width="96%" alt="Visual comparison of Lumen vs Spotlight, Raycast, Alfred, and Oil Find across core workflows">
</p>

- **👉 Pick Lumen** if you want a **100% MIT open-source, $0/mo, zero-telemetry native bar** uniting ~1 ms whole-disk search, Open/Save Quick Switch, cross-app translation, permanent Snippets, offline AI, and adaptive tiling.
- **Pick Raycast / Alfred** if your daily work depends heavily on hundreds of third-party SaaS integrations (Linear, Jira, Notion, Figma).
- **Pick Oil Find / DigUp** if you strictly want a minimal filename-only locator (Oil Find) or a dedicated multimodal research tool (DigUp).
- **Coexists with Raycast / Alfred**: Keep Raycast or Alfred on `⌘Space` for SaaS plugins—bind Lumen to `⌥Space` for whole-disk files, Open/Save Quick Switch, matched-page document previews, and private offline AI.

<details>
<summary>Expand Searchable Comparison Matrix (incl. DigUp)</summary>

| Dimension | **Lumen** | **Spotlight** | **Raycast** | **Alfred** | **Oil Find** | **DigUp** |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Filename Engine** | **Custom native in-memory index** (no Spotlight dependency) | OS `mds` | Relies on Spotlight | Relies on Spotlight | Custom C native scan | Passage-focused lookup |
| **Million-File RAM &amp; Pinyin** | **~138–145 MiB**, built-in pinyin/initials/aliases | OS daemons | Community extensions | Third-party workflows | Minimal RAM + built-in pinyin | Scales with vectors/models |
| **Local AI &amp; PDF Page Jump** | **Free built-in** Office/subtitles + Gemma 2/oMLX, **highlighted PDF jump** | Keywords + basic preview | Paid Pro cloud AI | Paid Powerpack | Pro tier for content/images | **Free open-source** multimodal search |
| **Dialog Quick Switch &amp; `Tab` Scope** | **Built-in** (zero clipboard side effects, filename safe) | No | Partial via extensions | Via workflows | No | No |
| **Selection (60s Fresh) &amp; Snippets** | **Native + Browser + Electron**, `⌘↵` replace, `⌘⇧⌫` dismiss, dedicated Snippets | No | Built-in snippets | Requires Powerpack | No | No |
| **Cloud Safety &amp; Tiling/Clipboard** | **Zero silent cloud downloads**, USB/NAS separation, `win` tiling, `cb` history | OS defaults | Huge extension store | Mature Workflows | Focus on file locating | Focus on deep retrieval |
| **License &amp; Pricing** | **100% Free MIT Open Source ($0)** | Proprietary | Free core / Pro subscription | Free core / Paid Powerpack | File index MIT / Pro paid | **Free Open Source** |

</details>

---

## Verified Benchmarks

> **Reproducible Benchmarks**: Metrics below were recorded on Apple Silicon (M5 Max · 128 GiB) and Windows 11 (AMD Ryzen 7 5800X · 64 GiB · RTX 4070 Ti SUPER) using repository benchmark scripts. Per [Benchmark Protocol](docs/BENCHMARK.md), timing layers are reported separately: (1) **In-memory engine filename search** (query enters warm index → sorted Top-K ready, `0.36–0.93 ms` below); (2) **Non-blocking hotkey UI dispatch** (hotkey callback → `ShowWindow`/`orderFront` return, zero sync UIA/COM); (3) **GUI first-frame wake** (hotkey press → cold/warm/idle-suspend interactive first frame, warm gate `p95 ≤ 100 ms`); (4) **Input-to-first-actionable-result** (final keystroke → rendered actionable hits). Full methodology: [v0.9 Multi-Profile Low-RAM Matrix](benchmarks/v0.9-matrix.md), [Benchmark Protocol](docs/BENCHMARK.md), [Spotlight Comparison](benchmarks/v0.5.1-spotlight.md), and [1M-File Baseline](benchmarks/v0.4-baseline.md).
>
> **Memory Note for 8GB–24GB Machines**: v0.9 introduces 3 adaptive tiers (`Low <=10 GiB`, `Balanced`, `High`). Pure filename search, Quick Switch, previews, and Snippets load zero AI models—fitting **500K files inside 70.1 MiB on macOS / 42.6 MiB on Windows** (`8gb` tier) and 1.67M real files in **144.7 MiB**. Optional offline vector caches scale to host RAM (`64 MiB` text / `32 MiB` image on `8gb` tier; `256 / 128 MiB` on `16gb` tier), automatically unload when idle, and throttle silently on battery.

<p align="center">
  <img src="assets/readme/benchmark-chart-en.png" width="96%" alt="Lumen vs Spotlight verified Log10 latency and linear RAM scaling chart">
</p>

### 1. Same-Machine Comparison: Lumen vs. macOS Spotlight (`mdfind`)

| Engine &amp; Layer (150 Interleaved Queries) | p50 Latency | p95 Latency | p99 Latency | Memory &amp; Notes |
| :--- | ---: | ---: | ---: | :--- |
| **macOS Spotlight (`mdfind` CLI)** | 42.78 ms | 46.51 ms | 50.08 ms | Built-in OS metadata CLI query |
| **Lumen CLI (`lumen query` cold start)** | **6.43 ms** | **7.76 ms** | **9.90 ms** | Fresh process per call (**6.0× faster p95 than Spotlight**) |
| **Lumen Persistent Service (GUI path)** | **0.013 ms** | **0.031 ms** | **0.057 ms** | **10.59 MiB** RSS; 120 new files indexed in **14.5 ms** |

### 2. Million-File Scale &amp; Local AI Summary

| Workload | Corpus Scale | Measured Result | Real-World Feel |
| :--- | :--- | :--- | :--- |
| **Whole-Disk Filename Lookup** | **1,667,692 real disk items** | Pinyin initials **0.79 ms** · Chinese 2-char **0.85–0.93 ms** · Empty miss **1.75 ms** | Instant keystroke response inside **144.7 MiB** RAM |
| **v0.9 8GB Low-RAM Cross-OS** | **500,000 files (`8gb` tier)** | macOS **70.1 MiB / 0.36 ms** · Windows 11 `x64` **42.6 MiB / 0.93 ms** (AVX2) | 100% Top-20 recall on 8GB laptops |
| **Structured Filters &amp; Local RAG** | **100K files / 200 bilingual docs** | `s:`/`m:` filters **0.28–0.42 ms** · Local RAG recall **0.11–0.22 ms** | Zero `stat()`, zero cloud pulls |
| **v0.10 Live Incremental Patch &amp; Binary FFI** | **1M+ hot index / IPC hot path** | In-place delta patch **0.13–0.29 ms** (`disk_fallbacks == 0`); binary FFI **2.51× faster** | Zero write stalls; camelCase &amp; 1-char typo hits |
| **v0.10 Quantized ANN Hybrid Vectors** | **768d vectors (1-bit + i8)** | **872 B/vector** (**43.2% less RAM** vs `f16`), **`>= 98%`** Top-10 recall + BM25/Dense RRF | `1.76×–3.5×` more semantic capacity in same RAM |
| **Large-Scale Vector Scoring** | **699,050 × 768 vectors** | **5.65 ms** median (**38× faster**), vector RAM halved to **1,024 MiB** | Millisecond semantic recall at scale |
| **v0.9 Battery &amp; Idle Efficiency** | **20 GB / 1.7M-item live DB** | Watcher idle CPU cut **~265×** (`0%` steady); `IDLEW` `491 → 14`; cold `status` **1.37s** | Silent `0%` steady idle on macOS &amp; Windows |

---

## Four Hard Privacy and Safety Boundaries

1. **100% Local-First & Zero Telemetry**: Zero analytics, tracking, or background uploads. Query affinity uses irreversible local hashes, and AI requests only leave your Mac when you explicitly submit `tr`/`qa` to an endpoint you configured.
2. **Never Silently Downloads Cloud Files & Zero Stored NAS Passwords**: Online-only files in iCloud Drive and OneDrive are indexed strictly by metadata without triggering downloads (explicit preview opens a live cancellable progress ring). Physical drives stay separated from SMB/NFS/AFP/WebDAV shares without saving credentials.
3. **Hard Password-Field & Clipboard Boundaries**: Focused password fields and 5 password-manager markers hard-abort before touching selection or clipboard fallback. Background clipboard monitoring tracks only change counters and pasteboard types—never reading text contents silently—and obeys the **60-second freshness** + post-use suppression rules.
4. **Minimal Permissions**: Search, previews, Snippets, Dictionary, and FX conversions work immediately without extra permissions. Accessibility is used only for Quick Switch, selection pass-through, and window tiling; Contacts/Calendar/Reminders remain opt-in and off by default.

---

## Quick Install and Docs

### 1. Direct Download (Recommended · macOS &amp; Windows)

#### macOS (Apple Silicon M1+ · macOS 14 Sonoma+)

1. Download **`Lumen-macos-arm64.dmg`** (or `.zip`) from [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest).
2. Drag **`Lumen.app`** into `/Applications` (optionally verify via `shasum -a 256 -c SHA256SUMS.txt`).

> **First-Launch &amp; Permission Persistence Notes**:
> - If Gatekeeper blocks first launch on a community build, run once in Terminal: `xattr -dr com.apple.quarantine /Applications/Lumen.app`
> - Supports verified **in-place auto-updates** (no duplicate app copies, with Stable/Prerelease channel selection). To permanently preserve Accessibility and folder permissions across future in-app updates, run once:
> ```sh
> sh scripts/setup-local-signing.sh /Applications/Lumen.app
> ```

#### Windows (Windows 11 / 10 x64 · Edge WebView2 Runtime)

Download either package from [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) (verified against `SHA256SUMS.txt`):

- **Per-User Installer (Recommended)**: `Lumen-<version>-win64-setup.exe` — installs with **zero UAC / admin prompt**, with built-in Stable/Prerelease auto-update checks.
- **Portable Archive**: `Lumen-<version>-win64-portable.zip` — unzip and run anywhere (`portable.flag` keeps index, settings, and models inside local `data/`).

> Default global hotkey is `Alt+Space`, and Settings also supports recording standalone **`Win` / `RWin`** single-tap wake (clean tap suppresses Start Menu while preserving `Win+E`/`D`/`L`/`V`/`Shift+S`/`Tab` combos). Windows-exclusive **File Explorer Space QuickLook** is enabled by default and toggleable in Settings.

### 2. Homebrew Cask (macOS)

```sh
brew install --cask --no-quarantine surfire/tap/lumen
```

Upgrade with `brew upgrade --cask --no-quarantine surfire/tap/lumen` (pass `--zap` on uninstall to clean indexes and preferences). The in-repo template at [`packaging/homebrew/Casks/lumen.rb`](packaging/homebrew/Casks/lumen.rb) stays synced with `Surfire/homebrew-tap` on release.

### 3. Recommended 3-Step First-Run Setup (~1 Minute)

1. **Take over `⌘Space`** (optional): Disable macOS Spotlight's `⌘Space` shortcut in System Settings → Keyboard Shortcuts → Spotlight, then bind `⌘Space` inside Lumen Settings → General.
2. **Grant Accessibility once** (for power features): Approve Lumen when using Quick Switch, Selection Pass-Through, or Window Tiling. Source builders can sign with a persistent local certificate so upgrades preserve permissions.
3. **Personalize Snippets & AI**: Add a template under **Settings → Snippets** (`{{date}}`, `{{clipboard}}`), and optionally download **Gemma 2** or configure local **oMLX / Ollama** under **Settings → AI & Models**.

### 4. Build from Source

```sh
# macOS: 1. Quick development build & run
scripts/build-app.sh
open target/Lumen.app

# macOS: 2. One-time local signing (preserves Accessibility & folder permissions across in-app updates)
sh scripts/setup-local-signing.sh /Applications/Lumen.app

# macOS: 3. Source build with persistent local signing identity
LUMEN_SIGN_IDENTITY="Lumen Local Code Signing" scripts/build-app.sh
python3 scripts/install-app.py install target/Lumen.app

# Windows (PowerShell): Run tests & package installer / portable ZIP
cargo test --manifest-path windows/Cargo.toml --locked
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-win-installer.ps1
```

### 5. Further Documentation & Verification Gates

- **Site & Community**: [Landing Page](https://surfire.github.io/Lumen/) · [GitHub Discussions](https://github.com/Surfire/Lumen/discussions) · [Contributing Guide](CONTRIBUTING.md) · [Security Policy](SECURITY.md)
- **User Guides**: [Full User Wiki](https://github.com/Surfire/Lumen/wiki) ([in-repo source](wiki/Home.md)) · [Offline Semantics](docs/offline-gemma.md) · [Multimodal Image Search](docs/offline-image-search.md) · [Translation & Q&A Providers](docs/TRANSLATION.md) · [Upgrading & Rollback](docs/UPGRADING.md)
- **Engineering & Benchmarks**: [Architecture](docs/ARCHITECTURE.md) · [Benchmark Protocol](docs/BENCHMARK.md) · [Compatibility](docs/COMPATIBILITY.md) · [Releasing Guide](docs/RELEASING.md) · [Changelog](CHANGELOG.md) · [Third-Party Licenses](THIRD_PARTY.md)

<details>
<summary>Expand local lint, unit test, and GUI smoke verification commands</summary>

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
scripts/build-app.sh
LUMEN_SMOKE=1 scripts/build-app.sh
python3 scripts/smoke-app.py
python3 scripts/smoke-launcher.py
python3 scripts/smoke-relaunch.py target/Lumen.app
python3 scripts/smoke-translation.py
python3 scripts/smoke-updater.py
python3 scripts/smoke-install-app.py
```

</details>

## License & Trademark Notice

- **Source Code**: Released under the [MIT License](LICENSE). Independently built with inspiration from Tinycast, Oil Find, DigUp, and Luminator Index.
- **Name & Official Icon**: The MIT License applies to the source code and does not grant trademark or branding rights. The **Lumen** name and official application icon/logo assets (including `app/Assets/`, `windows/assets/`, and `assets/readme/lumen-logo.png`) are reserved for official releases published from `Surfire/Lumen`. Third-party forks, redistributions, or commercial derivatives must use a distinct name and icon and must not imply official endorsement.
