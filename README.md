<p align="center">
  <img src="assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>Millisecond whole-disk file search, Open/Save Quick Switch &amp; offline AI (<code>macOS 14+</code> · <code>Windows 10/11</code>, MIT).</strong><br>
  <strong>0.79 ms</strong> across 1.67M files · <strong>70.1 MiB</strong> RAM on macOS / <strong>42.6 MiB</strong> on Windows · <strong>$0</strong> forever, zero Electron.
</p>

<p align="center">
  <a href="https://github.com/Surfire/Lumen/releases/latest"><img src="https://img.shields.io/github/v/release/Surfire/Lumen?style=flat-square&color=0284c7&label=Release" alt="Latest Release"></a>
  <a href="https://github.com/Surfire/Lumen/stargazers"><img src="https://img.shields.io/github/stars/Surfire/Lumen?style=flat-square&color=ef3426&label=Stars" alt="GitHub Stars"></a>
  <a href="https://github.com/Surfire/Lumen/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Surfire/Lumen/ci.yml?branch=main&style=flat-square&label=CI" alt="CI Status"></a>
  <a href="https://github.com/Surfire/Lumen/stargazers"><img src="https://img.shields.io/github/stars/Surfire/Lumen?style=flat-square&color=ef3426&label=Stars" alt="GitHub Stars"></a>
  <img src="https://img.shields.io/badge/Platform-macOS_14%2B_Universal_%7C_Windows_10%2F11_x64-1e293b?style=flat-square" alt="Platform">
  <img src="https://img.shields.io/badge/Engine-Rust_%2B_AppKit%2FSwiftUI_%2B_Win32%2FWebView2-0f172a?style=flat-square" alt="Stack">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-16a34a?style=flat-square" alt="MIT License"></a>
</p>

<p align="center">
  <a href="https://surfire.github.io/Lumen/"><strong>Website</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/wiki"><strong>Wiki Docs</strong></a> &nbsp;·&nbsp;
  <a href="SKILL.md"><strong>SKILL.md</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/releases"><strong>Releases</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/discussions"><strong>Discussions</strong></a>
</p>

<p align="center">
  <sub>
    <b>English</b> ·
    <a href="docs/i18n/README.zh-CN.md">简体中文</a> ·
    <a href="docs/i18n/README.zh-TW.md">繁體中文</a> ·
    <a href="docs/i18n/README.ja.md">日本語</a> ·
    <a href="docs/i18n/README.ko.md">한국어</a> ·
    <a href="docs/i18n/README.de.md">Deutsch</a> ·
    <a href="docs/i18n/README.fr.md">Français</a> ·
    <a href="docs/i18n/README.es.md">Español</a> ·
    <a href="docs/i18n/README.pt-BR.md">Português</a>
  </sub>
</p>

<p align="center">
  <a href="#see-it-in-action">20s Demo</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#verified-benchmarks">Benchmarks</a> ·
  <a href="#architecture--four-hard-privacy-boundaries">Architecture &amp; Privacy</a> ·
  <a href="#core-workflows">Workflows</a> ·
  <a href="#honest-comparison">Comparison</a> ·
  <a href="#also-from-surfire">Also from Surfire</a>
</p>

> Spotlight stalls on fresh files and ignores pinyin initials or local document bodies. Raycast locks AI behind monthly subscriptions. Everything is Windows-only with no document preview or offline RAG.
>
> **Lumen puts them into one native Rust launcher** (`v0.17.0` · `6.37 MB` installer on Windows, MIT `$0`, zero telemetry). Already on Raycast or Alfred? Keep them on `⌘Space` for SaaS extensions and bind Lumen to `⌥Space`—or single-tap `Win` / double-tap modifier keys.

---

## See It in Action

<!-- Slot: 20s 16:9 real-machine demo capture -->

<table>
  <tr>
    <td width="50%" align="center">
      <img src="assets/readme/demo-quick-switch.gif" width="100%" alt="Real screen capture: Open/Save Dialog Quick Switch jumping to a folder while keeping the filename intact"><br>
      <sub><b>Open/Save Dialog Quick Switch</b>: Right-click a result to send it to an Open dialog. In Save As, Lumen switches folders and keeps the filename. A background dialog never takes over Return.</sub>
    </td>
    <td width="50%" align="center">
      <img src="assets/readme/demo-selection-context.gif" width="100%" alt="Real screen capture: Cross-app selection translation and Command+Return in-place replacement"><br>
      <sub><b>Selection Pass-Through &amp; In-Place Replace</b>: Grab selected text across native apps, browsers, or Electron/VS Code, type <code>tr</code> to translate, and hit <code>⌘↵</code> / <code>Ctrl+↵</code> to replace in place.</sub>
    </td>
  </tr>
</table>

---

## Quick Start

Ask your AI agent to set it up:

```text
Read https://surfire.github.io/Lumen/SKILL.md and set up Lumen on this machine.
```

Or install manually (verified against `SHA256SUMS.txt` on every release):

### macOS (`macOS 14 Sonoma+` · Universal `arm64` + `x86_64`)

- **Homebrew Cask (Recommended)**:
  ```sh
  brew install --cask --no-quarantine surfire/tap/lumen
  ```
- **Direct Download**: Grab **`Lumen-macos-universal.dmg`** (or `.zip`) from [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) and drag **`Lumen.app`** to `/Applications`. *(Note: `v0.12.1+` ships Universal binaries with Apple Silicon primary and best-effort Intel `x86_64` CI-verified support; `v0.12.0` is `arm64`-only.)*

> **macOS Gatekeeper Fix (Important for Direct `.dmg` Downloads)**  
> Community builds do not yet carry paid Apple Developer ID notarization, so macOS may block first launch if dragged manually. Run once in Terminal:
> ```sh
> xattr -dr com.apple.quarantine "/Applications/Lumen.app"
> ```
> To preserve Accessibility & folder permissions across in-app auto-updates permanently, optionally sign once locally: `sh scripts/setup-local-signing.sh /Applications/Lumen.app`

### Windows (`Windows 10 / 11 x64` · Edge WebView2 Runtime)

- **Zero-UAC Per-User Installer (`6.37 MB`)**: `Lumen-<version>-win64-setup.exe` — installs with **zero admin / UAC prompt**, includes ECDSA P-256 verified auto-updates, optional **single-key `Win` / `RWin` wake** (clean tap suppresses Start Menu while preserving `Win+E/D/L/V/Shift+S/Tab`), and toggleable **File Explorer `Space` QuickLook**.
- **Portable Archive (`6.67 MB`)**: `Lumen-<version>-win64-portable.zip` — unzip anywhere; `portable.flag` keeps index, settings, and models inside local `data/` with zero registry writes.

<details>
<summary>First-run 60-second setup &amp; core shortcuts</summary>

| Try in Lumen | What happens |
| :--- | :--- |
| `Q4 plan pdf`, `nf`, `docment`, `report s:>10mb time:desc` | Multi-keyword, camelCase initials, 1-char typo tolerance, `0.13–0.29 ms` live index patches, sub-millisecond `s:` / `m:` / `time:` / `kind:` / `ext:` filters &amp; global time/size sorting (`big`/`small`/`new`/`old`) |
| `⌘Y` / `Ctrl+Y` or `Space` | Inline preview or auto-scaled floating viewer (Markdown, Word/RTF, multi-sheet Excel, code, and PDFs with amber-highlighted match pages; also works on `Space` in Windows Explorer) |
| Summon inside Open / Save dialog | **Quick Switch** pins active Finder / Explorer paths or fuzzy-jumps without wiping your Save filename |
| `ai summarize these files` (`qa` compatible) | Fast inline Q&amp;A with clickable `[1] P.12` PDF page jumps; `⌘↵` / file edits promote to the persistent AI workspace with approval diffs |
| Multi-select hits (`⇧↓` / `Ctrl+Click`) → `⇧⌘A` / `Ctrl+Shift+A` | Attach local files straight to the AI Assistant as `@filename` context |
| Select text anywhere → `tr` → `⌘↵` / `Ctrl+↵` | Streaming translation with in-place replacement (also works with empty-bar `⌘1`–`⌘4` quick actions) |
| `ribao` / `tab docs` / `win swap` / `cb` / `img sailboat` | Permanent Snippets (`{{date}}`, `{{clipboard}}`), zero-extension browser tab search &amp; jump, window tiling/swap/rotate, offline OCR clipboard, and offline image search |

</details>

---

## Verified Benchmarks

### 500K Same-Layer GUI Black-Box Shootout (`v0.15.0` · Reproducible via [`benchmarks/launcher-bench/`](benchmarks/launcher-bench/))

Measured via unmodified retail binaries with pixel-level 120fps `ScreenCaptureKit` / `BitBlt` + 34-bit optical sync bar (`docs/BENCHMARK.md` same-layer GUI rules; sampled on `v0.15.0-rc.3` build 93, strictly separated by OS):

- **macOS (`Apple M5 Max · macOS 27.0.1 · 500,000 APFS Files`)** — [`benchmarks/v0.15-macos-shootout.md`](benchmarks/v0.15-macos-shootout.md):
  - **GUI Wake `p95`**: **24.0 ms** (`p50 8.0 ms`) — **2.7× faster** than Spotlight (`64.0 ms`) and **20× faster** than Raycast Root (`479.0 ms`).
  - **File Hit `p95` &amp; Recall**: **14.0 ms** with **100.0%** Top-5 recall (`90/90`) + **100%** Pinyin initials (`30/30`, `9.0 ms`, Capability Gap on Spotlight/Raycast); **New-File Searchable `p95`: 1.22 s** (**3× faster** than Raycast `3.73 s`), with zero dependence on macOS's `2,068.6 MiB` shared `mds`/`mds_stores`.

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/bench-shootout-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/bench-shootout-light.svg">
  <img src="docs/assets/bench-shootout-light.svg" width="920" alt="macOS 500K Black-Box Launcher Shootout: Lumen 24 ms wake / 14 ms hit / 1.22 s new-file searchable vs Spotlight and Raycast">
</picture>
</div>

- **Windows 11 (`Ryzen 7 5800X · Windows 11 26300 · 500,000 NTFS Files`)** — [`benchmarks/v0.15-windows-shootout.md`](benchmarks/v0.15-windows-shootout.md):
  - **GUI Wake `p95`**: **44.1 ms** vs. Everything `1.4` (`57.2 ms`, **22.8% faster**), **100.0%** Top-5 recall (`90/90`) + **100%** Pinyin initials (`30/30`, `66.8 ms`).
  - **RAM**: Lumen core Private WS is **87.7 MiB** (**74.4% less** than Everything `342.2 MiB`), or **183.3 MiB** with local `llama-server` AI active (**46.4% less**). *(Honest boundary: Everything is a pure NTFS filename reference without launcher/AI/previews and reaches `37.4 ms` hit `p95` vs. Lumen's `54.9 ms`.)*

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/bench-win-shootout-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/bench-win-shootout-light.svg">
  <img src="docs/assets/bench-win-shootout-light.svg" width="920" alt="Windows 11 500K Black-Box Launcher Shootout: Lumen 44.1 ms wake / 100% recall / 87.7-183.3 MiB Private WS vs Everything NTFS reference">
</picture>
</div>

### Same-Layer CLI &amp; In-Memory Engine Benchmarks

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/benchmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/benchmark-light.svg">
  <img src="docs/assets/benchmark-light.svg" width="920" alt="Lumen verified benchmarks: 6.00x faster p95 cold CLI vs Spotlight mdfind, 0.36 ms macOS / 0.93 ms Windows 500K-file engine latency inside 70.1 / 42.6 MiB RAM, and 0.0% steady idle CPU">
</picture>
</div>

Following [docs/BENCHMARK.md](docs/BENCHMARK.md), **CLI timing and in-memory engine timing are strictly separated**—cold `lumen query` is compared head-to-head against same-layer `mdfind` CLI (`6.00×` faster p95), while warm `lumen serve` and `500k` / `1.67M` engine figures are reported on their own layer.

<details>
<summary>Expand exact benchmark numbers &amp; local reproduction commands</summary>

### 1. Same-Layer CLI vs. macOS Spotlight (`benchmarks/v0.5.1-spotlight.md`)
Measured on Apple M5 Max (`128 GiB` RAM, `macOS 27.0.1`, `150` interleaved queries across `50` verified public repo files):

| Engine &amp; Layer | p50 | p95 | p99 | Max | Notes |
| :--- | ---: | ---: | ---: | ---: | :--- |
| **Spotlight (`mdfind` CLI)** | 42.782 ms | 46.508 ms | 50.077 ms | 60.000 ms | OS metadata CLI baseline |
| **Lumen (`lumen query` CLI)** | **6.431 ms** | **7.756 ms** | **9.902 ms** | **10.127 ms** | Same-layer cold CLI (**6.00× faster p95**) |
| **Lumen (`lumen serve` daemon)** | **0.013 ms** | **0.031 ms** | **0.057 ms** | **0.078 ms** | Persistent JSONL daemon (`10.59 MiB` RSS; reported separately) |

### 2. Cross-OS `8gb` Low-RAM Matrix (`benchmarks/v0.9-matrix.md`)
`500,000` files under `LUMEN_RAM_TIER_GIB=8` (`128 MiB` `NameSoA` cap) with concurrent creates/renames/deletes (`100%` Top-20 recall):

| Platform &amp; CPU | Warm RAM | `name` p50 | `name` p95 / p99 | `pinyin` p50 | Top-20 Recall |
| :--- | ---: | ---: | ---: | ---: | ---: |
| **macOS `arm64`** (M5 Max `8gb` tier) | **70.1 MiB** RSS | **0.360 ms** | 0.475 / 0.547 ms | **0.364 ms** | 2,000 / 2,000 (100%) |
| **Windows 11 `x64`** (Ryzen 7 5800X AVX2, `8gb` tier) | **42.6 MiB** WS | **0.937 ms** | 1.125 / 1.200 ms | **0.933 ms** | 4,000 / 4,000 (100%) |

### 3. Additional Verified Subsystem Metrics
- **Real Disk `1,667,692` Items**: Pinyin initials **0.79 ms**, 2-char Chinese **0.85–0.93 ms**, **144.7 MiB** RAM (`README`).
- **Live Incremental Delta Patch**: **0.13–0.29 ms** on creates/renames/deletes (`disk_fallbacks == 0`).
- **Zero-Rebuild 2-Char CJK Bigram &amp; SoA Filters**: **395×–3,399×** faster 2-char Chinese content hits; `s:`/`m:` filters **0.282–0.423 ms** p50 with zero `stat()`.
- **Quantized Hybrid Vectors &amp; Idle Efficiency**: **872 B/vector** (`768d` 1-bit + `i8`, **43.2% less RAM** vs `f16`, **`>= 98%`** Top-10 recall); `lumen watch` idle CPU cut **~265×** (`0.0%` steady idle on both OSes, `IDLEW` `491 → 14`).

```sh
cargo build --release --locked
python3 scripts/benchmark.py --entries 500000 --profile 8gb
```

</details>

---

## Architecture &amp; Four Hard Privacy Boundaries

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/architecture-privacy-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/architecture-privacy-light.svg">
  <img src="docs/assets/architecture-privacy-light.svg" width="920" alt="Lumen shared Rust architecture (lumen-domain, NameSoA mmap, hybrid FTS5+ANN RAG, native macOS AppKit/SwiftUI and Windows Win32/WebView2 shells) with four hard privacy boundaries">
</picture>
</div>

1. **Zero Telemetry &amp; Hashed Affinity**: No analytics, accounts, or background uploads. Frecency is stored as irreversible `SHA-256` hashes—never plaintext paths. AI requests leave your machine only when you explicitly invoke `tr` / `ai` toward a remote endpoint you configured.
2. **Zero Silent Cloud Hydration**: Online-only placeholders in iCloud Drive and OneDrive (`SF_DATALESS` + `O_NOFOLLOW_ANY` on macOS; `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` on Windows) are indexed strictly by metadata without triggering downloads.
3. **Hard Password &amp; Clipboard Guardrails**: Focused password fields and 5 password-manager markers hard-abort before touching selection or clipboard fallback. Clipboard history is **off by default** on both OSes, skips remote-desktop bridges (`rdpclip.exe`, Microsoft Remote Desktop), and keeps 60-second ephemeral quick-pick separate from disk storage.
4. **Minimal Permissions, Signed Updates &amp; SLSA Provenance**: Search, previews, Snippets, Dictionary, and FX math work without Accessibility. Auto-updates verify `ECDSA P-256 + SHA-256` envelopes with monotonic rollback protection, releases ship **GitHub SLSA Provenance v1** build attestations, and one-click **redacted diagnostic export** strips usernames, tokens, search terms, and file paths.

---

## Core Workflows

- **01 · Whole-Disk Rust Search, Global Time/Size Sorting, Browser Tabs (`tab`) &amp; Multi-File Drag-Out (`v0.17.0`)**: Shared `crates/lumen-domain` fuses filename, pinyin/initials, camelCase acronyms, 1-char typos, `content_cjk_bigram`, and semantic vectors via RRF, with global Top-K sorting by modified time or file size (`time:desc`, `size:desc`, `big`/`small`/`new`/`old`, footer sort pill &amp; `⌘K`/`Ctrl+K` sort submenu—zero extra index or cloud hydration). Search open browser tabs (`tab`, zero extensions, split preview &amp; direct jump), inspect Markdown/Word/Excel/code/PDFs via `⌘Y` / `Ctrl+Y` or `Space`, use compact density / 520–820px width &amp; Windows Explorer FAYT, and drag up to 32 multi-selected local files, images, or clipboard captures straight into chat apps or browsers.
- **02 · Open/Save Dialog Quick Switch, Right-Click Fill &amp; Arke Support**: Right-click any hit to send it straight into an active Open/Save dialog (Save keeps your filename intact and background dialogs never hijack Return), with Windows Explorer &amp; third-party **Arke** file-manager support. Hit `Tab` on any directory for space-safe breadcrumb drilling or `⌘K` / `Ctrl+K` for AI tools, Terminal, or Windows Admin launch.
- **03 · Double-Tap Modifier Wake, Single-Key `Win` &amp; Custom Keybindings**: Bind double-tap `Ctrl` / `Option` / `Shift` / `Cmd` (macOS) or `Ctrl` / `Alt` / `Shift` / `Win` (Windows) via a shared pure-Rust `DoubleTapState` machine, single-tap `Win` / `RWin` on Windows, and full custom panel action shortcuts with live OS conflict detection and one-click swap/reset.
- **04 · Selection Pass-Through, Translation Styles, Snippets &amp; Smart Clipboard (`v0.17.0`)**: Capture selected text or up to 32 files across native apps, browsers, and Electron/VS Code (`tr` + `⌘↵` / `Ctrl+↵` in-place replace, with `<think>` stripping and Standard/Tech/Polish prompt styles); keep `{{date}}`/`{{clipboard}}` templates in permanent Snippets. Opt-in clipboard history adds full-body search, background offline screenshot OCR &amp; vector backfill, type filter chips &amp; `Tab` autocomplete (`kind:`/`size:`/`time:`/`app:`/`img` + time sorting), source app icons &amp; thumbnails, 90s sensitive-item auto-expiry (pinned exempt), quieter default feedback, `Backspace`/`Del` key separation, inline edit/merge, and mixed RTFD/`CF_HTML` paste.
- **05 · Millisecond Offline Image Search (`img`), Personal Agent 2.0, Mira &amp; Headless CLI (`v0.17.0`)**: Explicit `img <query>` runs on a shared 310 MB text tower (**-555 MB RAM**) with decoupled text/image semantic lanes (`69.6 ms` concurrent on a 27.8 GB / 30K-image real DB, peak RSS **-69%**) and progressive `48 → 240` scroll loading. Personal Agent 2.0 shares Lumen's unified `Mode::All` search fusion with local modified timestamps/sizes &amp; date-aware prompting, adds 1-click **Mira** local discovery, unlimited model switcher, opt-in SSRF-hardened `web_search`/`web_fetch`, headless JSON CLI (`lumen search --json` / `lumen agent run --json`), `@` file search, drag attachments, `MEMORY.md`, `SKILL.md`, pure-Rust MCP, and opt-in **Private LAN &amp; Tailscale HTTP**.
- **06 · Window Tiling (`win swap`/`rotate`), Battery-First Schema v6 &amp; 8 Native Languages**: Toggle **Enable File Indexing** off anytime to drop Windows RAM by **95%** while keeping apps, calculator, clipboard, and AI intact. `win swap`/`rotate` + 6 optional global tiling hotkeys, categorized `?` command palette &amp; 30-second Quick Tour, `PowerPolicy` + E-core / EcoQoS, Schema v6 + NTFS MFT acceleration, Alfred/Raycast import, offline FX math, and 8 native UI languages come built in.

---

## Honest Comparison

| Capability | **Lumen** | Spotlight | Raycast | Alfred | Everything (Win) |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **Platform** | **macOS 14+ &amp; Win 10/11** | macOS only | macOS + Win (beta/paid) | macOS only | Windows only |
| **License &amp; Cost** | **MIT · $0 forever** | Built-in OS | Free core / Paid Pro &amp; AI | Paid Powerpack | Freeware (closed) |
| **Whole-disk speed &amp; RAM** | **0.36–0.93 ms** (`42.6–70.1 MiB` @ 500k) | Often slow on fresh/CJK | Spotlight/basic index | Spotlight-backed | **Sub-ms NTFS MFT** |
| **Open/Save Quick Switch** | **Built-in** | No | No | No | Via Listary/3rd-party |
| **Offline Local / LAN / Tailscale AI &amp; Image Search** | **Built-in (Gemma 2 / Ollama / LAN &amp; Tailscale)** | Cloud/OS-tied | Paid subscription / BYOK | Workflows only | No |
| **Rich Multi-Select Clipboard** | **Built-in (Opt-in · RTFD/`CF_HTML`)** | No | Basic / Pro history | Paid Powerpack | No |
| **Explorer `Space` QuickLook** | **Built-in (Windows)** | macOS Finder only | No | No | Via external QuickLook |
| **Native Chinese Pinyin/Bigram** | **Built-in** | Partial | Basic | Via plugins | External plugins |
| **500+ SaaS Integrations** | **No** (MCP &amp; Quicklinks) | No | **Best-in-class** | **Extensive workflows** | No |

**Tradeoffs &amp; when to pick something else:**
- **Pick Raycast or Alfred** if your workflow revolves around hundreds of third-party SaaS extensions (Linear, Jira, Figma, Notion). Lumen can stay peacefully on `⌥Space` right beside them.
- **macOS Code Signing**: Community builds are ad-hoc signed rather than Apple-notarized (use `--no-quarantine` or one-time `xattr`).
- **Linux Desktop**: Shared Rust core &amp; CLI compile and pass CI on Linux `x86_64` (Phase 0); native Linux GUI is not shipped yet (`macOS 14+` and `Windows 10/11 x64` desktop apps).

---

## Also from Surfire

- **[Surfire/Vela](https://github.com/Surfire/Vela)** — Open-source (AGPL-3.0 + MIT Protocol) non-blackout 120Hz second display &amp; zero-VPN remote desktop across **macOS, Windows &amp; Android** (including a native Desktop Viewer), with adaptive HiDPI virtual displays, Chinese IME Unicode bridge, biometric unlock, and QUIC/`iroh` P2P + USB-C transport.

---

## Build from Source &amp; Docs

<details>
<summary>Expand build commands, verification gates &amp; documentation index</summary>

```sh
# macOS (Rust + Swift 5.10+ / Xcode Command Line Tools)
scripts/build-app.sh
open target/Lumen.app

# Windows (PowerShell + Rust + WebView2)
cargo test --manifest-path windows/Cargo.toml --locked
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-win-installer.ps1
```

- **Docs**: [Architecture](docs/ARCHITECTURE.md) · [Benchmark Protocol](docs/BENCHMARK.md) · [Compatibility](docs/COMPATIBILITY.md) · [Offline Gemma 2](docs/offline-gemma.md) · [Multimodal Image Search](docs/offline-image-search.md) · [Upgrading &amp; Rollback](docs/UPGRADING.md) · [Changelog](CHANGELOG.md) · [Wiki](https://github.com/Surfire/Lumen/wiki)

</details>

## Star History

<a href="https://www.star-history.com/#Surfire/Lumen&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
 </picture>
</a>

## License &amp; Trademark Notice

- **Source Code**: Released under the [MIT License](LICENSE). Independently built with inspiration from Tinycast, Oil Find, DigUp, and Luminator Index.
- **Name &amp; Official Icon**: The Lumen name and official origami deer logo are reserved trademarks of Surfire. The MIT License grants no trademark rights. Forks must not imply official origin or endorsement. (Official assets include `app/Assets/`, `windows/assets/`, and `assets/readme/lumen-logo.png`.)

## Star History

<a href="https://www.star-history.com/#Surfire/Lumen&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
    <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
  </picture>
</a>
