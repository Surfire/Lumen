<p align="center">
  <img src="assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>Millisecond whole-disk search, Open/Save dialog Quick Switch, selection pass-through, and private local AI for macOS.</strong><br>
  Built natively in Rust and AppKit/SwiftUI—unifying million-file instant lookup, matched-page PDF highlighting, permanent Snippets, and adaptive window tiling.
</p>

<p align="center">
  <a href="https://github.com/Surfire/Lumen/releases/latest"><img src="https://img.shields.io/github/v/release/Surfire/Lumen?style=flat-square&color=e11d48&label=Release" alt="Latest Release"></a>
  <a href="https://github.com/Surfire/Lumen/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Surfire/Lumen/ci.yml?branch=main&style=flat-square&label=CI" alt="CI Status"></a>
  <img src="https://img.shields.io/badge/Platform-Apple_Silicon_%7C_macOS_14%2B-1e293b?style=flat-square" alt="Platform">
  <img src="https://img.shields.io/badge/Engine-Rust_%2B_AppKit%2FSwiftUI-0f172a?style=flat-square" alt="Stack">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-10b981?style=flat-square" alt="MIT License"></a>
</p>

<p align="center">
  <a href="#see-it-in-action">Live Demos</a> ·
  <a href="#try-it-in-30-seconds">30-Second Tour</a> ·
  <a href="#why-replace-spotlight-with-lumen">Core Capabilities</a> ·
  <a href="#interface-gallery">Gallery</a> ·
  <a href="#verified-performance-and-comparison">Benchmarks &amp; Comparison</a> ·
  <a href="#privacy-and-safety-guarantees">Privacy</a> ·
  <a href="#quick-install-and-docs">Install &amp; Setup</a> ·
  <a href="README.md">简体中文</a>
</p>

<p align="center">
  <img src="assets/readme/lumen-hero-en.png" width="100%" alt="Lumen for macOS: instant whole-disk search, Open/Save Quick Switch, selection pass-through, and local AI">
</p>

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
| Type `Q4 plan pdf`, `xiangmu`, or `vsc` | Multi-keyword search + extension filter, `"exact phrases"`, built-in Chinese pinyin/initials, and app abbreviations |
| Summon Lumen inside an Open / Save dialog | **Quick Switch**: Pins active Finder folders and lets you fuzzy-jump to any folder without overwriting the Save filename |
| Select text anywhere &amp; type `tr` or `qa` | Auto-attaches active selection (native / browser / Electron &amp; Antigravity) or **60s-fresh** clipboard text; `⌘↵` replaces in-place, `⌘⇧⌫` clears context |
| Press `Tab` on a folder or type `kh quote` | Drill down multi-level folder breadcrumbs (space-safe) or filter by project alias; `⌘K` copies real files or opens in Terminal |
| Type a snippet alias (`ribao` / `sig`) | Dedicated permanent Snippets expand `{{date}}`, `{{time}}`, `{{datetime}}`, and `{{clipboard}}` and paste instantly |
| Type `win`, `cb`, or `img sailboat` | Orientation-aware window tiling with batch restore, private clipboard history with rich previews, and 100% offline image search |

<details>
<summary>Expand Full Command &amp; Shortcut Cheat Sheet</summary>

| Command / Shortcut | Action |
| :--- | :--- |
| **`⌘Y`** | Toggle **Inline Preview** inside the right pane (Markdown, Word/RTF, multi-sheet Excel tabs, code, matched-page PDF amber highlight) |
| **`Space`** (while browsing results) | Toggle standalone **Floating Preview Window** auto-scaled to content crop boxes and aspect ratios |
| **`⌘K`** | Open Context Actions menu (Copy File, Open in Terminal, Open With, Search in Folder, Linked Media from subtitles) |
| **`tr:zh Text`** / bare **`tr`** with selection | Streaming inline translation; `↩` copies result, and **`⌘↵`** replaces editable frontmost text in place |
| **`qa Question`** / bare **`qa`** with context | Prompt-only local or custom AI Q&amp;A; press `Esc` anytime to cancel immediately |
| **`⌘⇧⌫`** / Click **`×`** on banner | Strip attached context while keeping typed text intact (marked handled so the same clipboard copy never resurrects) |
| **`img query`** | Explicit cross-modal offline image &amp; semantic document search (top image matches also surface automatically from the main bar) |
| **`$100 to cny`** / `50 eur in usd` | 0 ms cached FX currency conversion and unit math using daily-refreshed offline rates |
| **Type a standalone word** | Prefix-free macOS System Dictionary definition summary (type a space to resume file search) |
| **`?`** | Browse all built-in commands, quicklink aliases, and window tiling presets |

</details>

---

## Why Replace Spotlight with Lumen

### 1. ~1 ms Whole-Disk Search &amp; Matched-Page Visual Preview
- **Custom In-Memory Rust Engine**: Independent of Spotlight's `mds` daemon lag. Across **1,667,692 real disk items**, lookups stay in **144.7 MiB** of RAM—returning pinyin initials in **0.79 ms**, Chinese 2-char queries in **0.85–0.93 ms**, and clearing empty misses in **1.75 ms**.
- **Native Pinyin &amp; Private Affinity**: Built-in full pinyin, initials, and app abbreviations (`vsc`, `ps`, `wx`) work out of the box, paired with hashed local query learning (zero plaintext queries or paths persisted) that boosts installed apps and active work over old archives.
- **Unified Multi-Format Preview**: Press **`⌘Y`** for inline preview or **`Space`** for an adaptive floating window—instantly rendering offline Markdown (local relative images &amp; light/dark media, never spinning on external network badges), Word/RTF, multi-sheet Excel (auto-jumping to the matching worksheet), source code, and **amber-highlighted PDF pages**. Matches inside `.srt`/`.vtt` subtitles can jump straight to the sibling video or audio file.

### 2. Built Specifically to Fix macOS File Pain Points
- **Open/Save Dialog Quick Switch**: Summon Lumen inside Chrome, Edge, WeChat, TextEdit, or any macOS Open/Save panel to pin open Finder folders or search whole-disk directories on the fly—highlighting targets in Open mode and switching folders without overwriting your filename in Save mode, with zero clipboard side effects.
- **`Tab` Folder Scoping &amp; Project Aliases**: Press **`Tab`** on any directory to lock search into compact, space-safe breadcrumbs (`Backspace` pops up a level, `Esc` clears), or bind short aliases like `kh quote` to jump straight into a client workspace.
- **`⌘K` Complete File Toolkit**: Copy real file objects onto the pasteboard (strictly blocked for non-downloaded cloud placeholders), open in Ghostty / Warp / iTerm2 / WezTerm / Alacritty / Terminal, launch via lazy-loaded **Open With**, or narrow search into the enclosing folder.

### 3. Selection Pass-Through, 60s-Fresh Clipboard &amp; Permanent Snippets
- **Cross-App Selection Incl. Electron / Antigravity**: Captures frontmost selected text or up to 32 Finder items on summon without touching file contents—supporting native macOS controls, web browsers, and Electron/Chromium apps (including Antigravity and VS Code) via lazy one-time accessibility wake-up and multi-strategy hierarchy extraction.
- **Restrained 60-Second Clipboard Freshness**: Only new external plain-text copies made within the last **60 seconds** qualify for clipboard context fallback—ignoring pre-existing clipboard contents on startup/wake and never resurrecting a copy once consumed (`tr` / `qa` / quicklink / script) or stripped with **`⌘⇧⌫`**.
- **Dedicated Snippets Library (`Settings → Snippets`)**: Stores permanent phrase templates safely outside clipboard history eviction (`snippets.json`), with short alias triggers, live previews, optional empty-bar pinning, and single-pass `{{date}}`, `{{time}}`, `{{datetime}}`, and `{{clipboard}}` variables.

### 4. Free Offline AI &amp; Everyday Native Toolkit
- **1-Click Built-In Gemma 2 or Local oMLX / Ollama**: Download and verify built-in **Gemma 2** text and multimodal image search models directly in Settings (supporting HuggingFace and **HF-Mirror**), or point Lumen at local `127.0.0.1` **oMLX / Ollama** endpoints for text embeddings and `tr`/`qa` while keeping Gemma 2 image search independent.
- **Thermal Pacing &amp; Noise Suppression**: Automatically paces background AI work around Mac thermal state and battery power, skips noisy dev/runtime folders (`node_modules`, `target`, Python `venv`, local model caches), and protects personal note vaults (`Obsidian`, `Notes`, `Wiki`).
- **Complete Native Suite**: Orientation-aware window tiling (`win`) with anti-overlap reflow and batch restore, opt-in clipboard history (`cb`), `⌘Space` takeover (after disabling OS Spotlight shortcut), prefix-free Dictionary, 0 ms cached FX &amp; unit conversions, multi-browser bookmarks, opt-in Contacts/Calendar/Reminders, and signed 24-hour auto-updates with rollback.

---

## Interface Gallery

### Visual-First Search &amp; Unified Document Previews (Light &amp; Dark)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/search-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/readme/search-light.png">
    <img src="assets/readme/search-light.png" width="96%" alt="Lumen visual-first search, Tab folder scope, and matched-page PDF preview showcase">
  </picture>
</p>

### Flagship Workflows Overview (Quick Switch · Selection &amp; 60s Clipboard · Snippets · Tiling)

<p align="center">
  <img src="assets/readme/workflows-showcase-en.png" width="96%" alt="Lumen workflows showcase: Quick Switch, selection and 60s clipboard pass-through, dedicated Snippets, and adaptive tiling">
</p>

### Native Settings Center &amp; Dedicated Snippets Tab (Light &amp; Dark Real Captures)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/settings-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/readme/settings-light.png">
    <img src="assets/readme/settings-light.png" width="96%" alt="Lumen native Settings experience showing the Snippets tab in Light and Dark mode">
  </picture>
</p>

---

## Verified Performance and Comparison

> **Reproducible Benchmarks**: All metrics below were recorded on Apple Silicon (M5 Max · 128 GiB) using repository benchmark scripts. Full methodology: [Benchmark Protocol](docs/BENCHMARK.md), [Spotlight Comparison](benchmarks/v0.5.1-spotlight.md), and [1M-File Baseline](benchmarks/v0.4-baseline.md).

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
| **Synthetic APFS Baselines** | **100,000 / 1,000,000 files** | 100K p95 **<= 0.18 ms** (**31.4 MiB**) · 1M p95 **<= 1.20 ms** (**137.6 MiB**) | **100%** Top-20 accuracy across 4,000 queries |
| **Large-Scale Vector Scoring** | **699,050 × 768 vectors** | **5.65 ms** median (**38× faster**), vector RAM halved to **1,024 MiB** | Millisecond semantic recall at scale |
| **Large Office &amp; Quiet Indexing** | **21 MB `.pptx` / 1.67M corpus** | 21 MB deck extracted in **11.8 ms** (**10.7 MiB** peak RAM); model RAM cut **>50%** | Fast deck ingestion, quiet background pacing |

### 3. Detailed Comparison

| Dimension | **Lumen** | **Spotlight** | **Raycast** | **Alfred** | **Oil Find** | **DigUp** |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Filename Engine** | **Custom native in-memory index** (no Spotlight dependency) | OS `mds` | Relies on Spotlight | Relies on Spotlight | Custom C native scan | Passage-focused lookup |
| **Million-File RAM &amp; Pinyin** | **~138–145 MiB**, built-in pinyin/initials/aliases | OS daemons | Community extensions | Third-party workflows | Minimal RAM + built-in pinyin | Scales with vectors/models |
| **Local AI &amp; PDF Page Jump** | **Free built-in** Office/subtitles + Gemma 2/oMLX, **highlighted PDF jump** | Keywords + basic preview | Paid Pro cloud AI | Paid Powerpack | Pro tier for content/images | **Free open-source** multimodal search |
| **Dialog Quick Switch &amp; `Tab` Scope** | **Built-in** (zero clipboard side effects, filename safe) | No | Partial via extensions | Via workflows | No | No |
| **Selection (60s Fresh) &amp; Snippets** | **Native + Browser + Electron**, `⌘↵` replace, `⌘⇧⌫` dismiss, dedicated Snippets | No | Built-in snippets | Requires Powerpack | No | No |
| **Cloud Safety &amp; Tiling/Clipboard** | **Zero silent cloud downloads**, USB/NAS separation, `win` tiling, `cb` history | OS defaults | Huge extension store | Mature Workflows | Focus on file locating | Focus on deep retrieval |
| **License &amp; Pricing** | **100% Free MIT Open Source** | Proprietary | Free core / Pro subscription | Free core / Paid Powerpack | File index MIT / Pro paid | **Free Open Source** |

- **Pick Lumen** if you want a **100% open-source, private, lightweight native launcher** uniting ~1 ms whole-disk search, Open/Save Quick Switch, smart selection pass-through + dedicated Snippets, free offline AI &amp; matched-page PDF highlighting, and adaptive tiling.
- **Pick Raycast / Alfred** if your daily workflow depends heavily on hundreds of third-party SaaS integrations (Linear, Jira, Notion, Figma).
- **Pick Oil Find / DigUp** if you strictly want a minimal file-only locator (Oil Find) or a dedicated multimodal research tool (DigUp).

---

## Privacy and Safety Guarantees

1. **100% Local-First &amp; Zero Telemetry**: Zero analytics, tracking, or background uploads. Query affinity uses irreversible local hashes, and AI requests only leave your Mac when you explicitly submit `tr`/`qa` to an endpoint you configured.
2. **Never Silently Downloads Cloud Files &amp; Zero Stored NAS Passwords**: Online-only files in iCloud Drive and OneDrive are indexed strictly by metadata without triggering downloads (explicit preview opens a live cancellable progress ring). Physical drives stay separated from SMB/NFS/AFP/WebDAV shares without saving credentials.
3. **Hard Password-Field &amp; Clipboard Boundaries**: Focused password fields (including nested nodes) and 5 password-manager markers hard-abort before touching AX trees or clipboard fallback. Background clipboard monitoring tracks only `changeCount` and pasteboard type metadata—never reading text contents silently—and obeys the **60-second freshness** + post-use suppression rules.
4. **Minimal Permissions**: Search, previews, Snippets, Dictionary, and FX conversions work immediately without extra permissions. Accessibility is used only for Quick Switch, selection pass-through, and window tiling; Contacts/Calendar/Reminders remain opt-in and off by default.

---

## Quick Install and Docs

### 1. Direct Download (Recommended)

Requires **Apple Silicon (M1 or newer)** and **macOS 14 Sonoma+**.

1. Download **`Lumen-macos-arm64.dmg`** (or `.zip`) from [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest).
2. Drag **`Lumen.app`** into `/Applications` (optionally verify via `shasum -a 256 -c SHA256SUMS.txt`).

> **First-Launch Note**: Community builds do not carry a paid Apple Developer ID notarization. If Gatekeeper blocks first launch, run once in Terminal:
> ```sh
> xattr -dr com.apple.quarantine /Applications/Lumen.app
> ```

### 2. Homebrew Cask

Formula at [`packaging/homebrew/Casks/lumen.rb`](packaging/homebrew/Casks/lumen.rb) (`brew upgrade --cask lumen`; pass `--zap` on uninstall to clean indexes and preferences).

### 3. Recommended 3-Step First-Run Setup (~1 Minute)

1. **Take over `⌘Space`** (optional): Disable macOS Spotlight's `⌘Space` shortcut in System Settings → Keyboard Shortcuts → Spotlight, then bind `⌘Space` inside Lumen Settings → General.
2. **Grant Accessibility once** (for power features): Approve Lumen when using Quick Switch, Selection Pass-Through, or Window Tiling. Source builders can sign with a persistent local certificate so upgrades preserve permissions.
3. **Personalize Snippets &amp; AI**: Add a template under **Settings → Snippets** (`{{date}}`, `{{clipboard}}`), and optionally download **Gemma 2** or configure local **oMLX / Ollama** under **Settings → AI &amp; Models**.

### 4. Build from Source

```sh
# 1. Quick development build & run
scripts/build-app.sh
open target/Lumen.app

# 2. Persistent local signing (preserves Accessibility & folder permissions across upgrades)
LUMEN_SIGN_IDENTITY="Lumen Local Code Signing" scripts/build-app.sh
python3 scripts/install-app.py install target/Lumen.app
open -a "$HOME/Applications/Lumen.app"
```

### 5. Further Documentation &amp; Verification Gates

- **User Guides**: [Offline Semantics](docs/offline-gemma.md) · [Multimodal Image Search](docs/offline-image-search.md) · [Translation &amp; Q&amp;A Providers](docs/TRANSLATION.md) · [Upgrading &amp; Rollback](docs/UPGRADING.md)
- **Engineering &amp; Benchmarks**: [Architecture](docs/ARCHITECTURE.md) · [Benchmark Protocol](docs/BENCHMARK.md) · [Compatibility](docs/COMPATIBILITY.md) · [Releasing Guide](docs/RELEASING.md) · [Changelog](CHANGELOG.md) · [Third-Party Licenses](THIRD_PARTY.md)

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

Released under the [MIT License](LICENSE). Independently built with inspiration from Tinycast, Oil Find, DigUp, and Luminator Index.
