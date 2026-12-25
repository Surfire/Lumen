# `launcher-bench` — Reproducible Black-Box Cross-Platform Launcher Benchmark Harness

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

`launcher-bench` is a self-contained, MIT-licensed black-box benchmark harness for **macOS** (**Lumen**, **macOS Spotlight**, **Raycast**, **Alfred 5**, and open-source **Ueli 9**) and **Windows** (**Lumen Windows**, **Flow Launcher**, **PowerToys Run**, and **Everything NTFS Ref** — see [win/README.md](win/README.md)).

On macOS, it captures real desktop GUI pixels with `ScreenCaptureKit`, drives unmodified retail/open-source binaries via `CGEvent`, synchronizes frame timestamps with a 34-bit top-of-screen optical sync bar, verifies Top-5 hit rendering via Apple Vision OCR, and outputs auditable `SHA256SUMS.txt` evidence alongside Markdown and dark/light Surfire SVGs.

> **Zero Fabricated Results Policy**: Every competitor cell stays `TBD (pending local run)` until executed live on real hardware with `launcher-bench run` (or `win/launcher-bench-win.ps1 run`). Never cite synthetic fixture test outputs as measured benchmarks.

---

## Fairness & Same-Layer Guardrails (`docs/BENCHMARK.md`)

1. **Strict Same-Layer GUI Timing**: Never compare internal CLI or daemon milliseconds against a competitor's full GUI window. Every launcher is measured from `T0` (OS hotkey event) → `T1` (first visible input frame) and `T2` (final keystroke event) → `T3` (target filename rendered inside Top-5 results).
2. **Raycast Dual-Entry Policy**: Raycast is benchmarked through both **`raycast-root`** (default hotkey root search) and **`raycast-files`** (explicit `Search Files` command) so file-search capability is never underrepresented.
3. **Separate Shared `mds` / `mds_stores` Accounting**: Spotlight, Raycast, Alfred, and Ueli 9 depend on macOS's shared `mds` / `mds_stores` daemons. Their physical memory is recorded and reported in a dedicated **`shared_spotlight_mds_mib`** row rather than folded into a single app's private footprint.
4. **Transparent Multi-Process Electron Accounting (`ueli`)**: Open-source **Ueli 9 (MIT, Electron)** spawns multiple `Ueli Helper` processes (Renderer, GPU, Plugin, Crashpad). `launcher-bench` sums main + all Electron helpers using macOS `footprint --noCategories` (`Summary Footprint:`) to avoid double-counting shared pages while showing the true multi-process footprint (`(Np)`).
5. **Pinyin Initials as `Capability Gap`**: `pinyin_initials` queries (e.g. `cwbg 5012` → `财务报告-5012.txt`) carry `"capability_check": true`. Tools with 0% recall on Pinyin are marked **`Capability Gap`** and strictly excluded from aggregate hit latency and speedup ratios.
6. **Out-of-Scope Transparency**: Third-party SaaS extension stores (Raycast Store / Alfred Workflows / Ueli extensions beyond File Search), system settings deep actions, and cloud clipboard sync are explicitly **out of scope** for this file-search benchmark.
7. **No Cross-OS Chart Mixing**: Windows runs use the exact same deterministic `seed=42` 500K corpus and 40 blind queries, but macOS and Windows `compare` commands strictly reject mixed result JSONs and generate separate OS charts.

---

## Prerequisites & macOS Permissions

1. **Runtime Tools**:
   - macOS 14+ with Xcode Command Line Tools (`swiftc`)
   - Python 3.10+ with `numpy` (`python3 -c "import numpy"`)
   - `ffmpeg` & `ffprobe` (`brew install ffmpeg`)
   - Optional: `librsvg` (`brew install librsvg`) if you want to convert generated SVGs to PNGs
2. **macOS Privacy Permissions** (grant to the terminal app running `launcher-bench`):
   - **Screen Recording**: `System Settings → Privacy & Security → Screen & System Audio Recording`
   - **Accessibility**: `System Settings → Privacy & Security → Accessibility`
3. **Spotlight Indexing Readiness**:
   - Place the synthetic corpus inside your home folder (for example `~/LauncherBenchCorpus`), **not** `/tmp`, because macOS excludes `/tmp` from Spotlight indexing by default.
   - Verify `mdutil -s ~/LauncherBenchCorpus` reports `Indexing enabled.` and wait until `mds` / `mds_stores` finishes indexing before starting Spotlight, Raycast, Alfred, or Ueli runs.
4. **iCloud `SF_DATALESS` Audit Directory (Optional)**:
   - Pre-place 5 unhydrated cloud placeholder files in an iCloud Drive test folder (verify `ls -lO` shows the `dataless` flag and `st_blocks == 0` before running) and pass `--icloud-dir`.

---

## 1-2-3 Commands to Run the Real 500K Shootout on Your Mac

Run from `benchmarks/launcher-bench/`:

### 1. Generate the Deterministic 500,000-File APFS Corpus & 40 Blind Queries

```sh
# Generate or reuse the indexed 500K corpus without rebuilding Spotlight/Lumen indexes:
./launcher-bench prepare --entries 500000 --corpus ~/LauncherBenchCorpus --seed 42 --reuse-if-valid
```

- Creates `100` shards (`shard-000`–`shard-099`) with `500,000` real APFS files (zero private user paths).
- Writes `corpus_manifest.json` (including `corpus_paths_sha256` and `queries_sha256`) and `queries.json` (`4` categories × `10` blind queries × `3` shuffled rounds = `120` GUI trials per launcher).
- Passing `--reuse-if-valid` skips regeneration whenever the manifest, query checksums, and parameters match, preserving existing Spotlight and Lumen indexes.
- **Important**: After running `prepare`, add `~/LauncherBenchCorpus` to Lumen's search scope and Spotlight/Alfred search scopes, then wait for both Lumen's initial scan and `mds`/`mds_stores` (`mdfind -onlyin ~/LauncherBenchCorpus ...`) to settle completely before Step 2.

### 2. Run Tiers (`smoke` / `quick` / `full`) & Closed-Loop Capture

`run` supports three deterministic tiers via `--mode` (default `full`), automatic ASCII keyboard-source locking (restored on exit), closed-loop pre-trial window dismissal (retrying `Esc` up to 3× within 400ms and flagging `state_desync` instead of inverting toggle hotkeys), and dynamic window ROI detection via `--roi auto`:

- **`--mode smoke`**: 5 deterministic trials (2 `exact_ascii` + 1 `multiword_camelcase` + 1 `cjk_fullname` + 1 `pinyin_initials`, `tts_count=0`, `idle_seconds=0`). Fails fast with non-zero exit and structured `smoke_diagnostics` (`hotkey_not_triggering`, `sync_bar_unreadable`, `roi_clipped`, `state_desync`, `low_hit_rate`).
- **`--mode quick`**: 20 deterministic trials (5 per category × 1 round, `tts_count=5`, `idle_seconds=15`). Stamps `"run_tier": "quick"`.
- **`--mode full`**: Full 40 queries × 3 rounds = 120 trials + full TTS + 60s idle CPU + `SHA256SUMS.txt`. Stamps `"run_tier": "full"`.

First verify permissions, running processes (including Electron helpers for Ueli), and environment without injecting keystrokes:

```sh
./launcher-bench preflight --tool ueli --corpus ~/LauncherBenchCorpus
./launcher-bench run --tool lumen --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --mode smoke --roi auto --dry-run
```

Then run a fast fail-fast smoke check or full benchmark cleanly (120fps recommended on ProMotion Macs; adjust `--hotkey` if customized):

```sh
# Fast 15s fail-fast sanity check (Lumen v0.15.0-rc.3 example):
./launcher-bench run --tool lumen --corpus ~/LauncherBenchCorpus --out-dir ./shootout-smoke --mode smoke --roi auto --fps 120 --hotkey option+space

# 1. Lumen (default Option+Space)
./launcher-bench run --tool lumen --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --mode full --roi auto --fps 120 --hotkey option+space --dmg ~/Downloads/Lumen-0.15.0-rc.3-universal.dmg --icloud-dir ~/Library/Mobile\ Documents/com~apple~CloudDocs/LauncherBenchDataless

# 2. macOS Spotlight (Command+Space)
./launcher-bench run --tool spotlight --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --fps 120 --hotkey command+space --icloud-dir ~/Library/Mobile\ Documents/com~apple~CloudDocs/LauncherBenchDataless

# 3. Raycast — Root Search
./launcher-bench run --tool raycast-root --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --fps 120 --hotkey option+space --dmg ~/Downloads/Raycast.dmg --icloud-dir ~/Library/Mobile\ Documents/com~apple~CloudDocs/LauncherBenchDataless

# 4. Raycast — Dedicated Search Files Command
./launcher-bench run --tool raycast-files --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --fps 120 --hotkey option+space --icloud-dir ~/Library/Mobile\ Documents/com~apple~CloudDocs/LauncherBenchDataless

# 5. Alfred 5 (native file prefix "'")
./launcher-bench run --tool alfred --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --fps 120 --hotkey option+space --prefix "'" --dmg ~/Downloads/Alfred_5.dmg --icloud-dir ~/Library/Mobile\ Documents/com~apple~CloudDocs/LauncherBenchDataless

# 6. Ueli 9 (MIT, Electron — enable File Search extension using Spotlight/mdfind backend)
./launcher-bench run --tool ueli --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --fps 120 --hotkey option+space --dmg ~/Downloads/Ueli.dmg --icloud-dir ~/Library/Mobile\ Documents/com~apple~CloudDocs/LauncherBenchDataless
```

> Tip: Do not touch mouse/keyboard while `record-and-drive` or `Time-to-Searchable` is executing, and ensure only the benchmarked launcher owns the configured `--hotkey` during its run.

### 3. Verify SHA-256 Evidence & Render Comparison Report + SVGs

```sh
# Re-analyze any recorded video standalone if needed:
./launcher-bench analyze --video ./shootout-run/raw/macos_lumen.mp4 --events ./shootout-run/raw/macos_lumen_events.json --tool lumen --out ./shootout-run/results/lumen_recheck.json

# Verify tamper-evident hashes:
(cd ./shootout-run && shasum -a 256 -c SHA256SUMS.txt)

# Build Markdown comparison + bench-shootout-dark.svg & bench-shootout-light.svg:
./launcher-bench compare --results-dir ./shootout-run/results --out-dir ./shootout-run/report

# Merge fresh Lumen result over archived same-machine competitor baselines (strict CPU/corpus/tier validation):
./launcher-bench compare --results-dir ./shootout-fresh/results --baseline-dir ./shootout-baseline/results --out-dir ./shootout-fresh/report
# Add --allow-os-minor-drift only for same-CPU minor OS updates (adds explicit footnote).

# Export T0-aligned side-by-side 1080p60 MP4 (and optional GIF) comparing 2-4 launchers:
./launcher-bench export-side-by-side --run-dir ./shootout-run --tools lumen,spotlight,raycast-root --auto-select --out ./shootout-run/report/side_by_side.mp4 --gif ./shootout-run/report/side_by_side.gif --pre-ms 200 --post-ms 2500
```

> Note on `ffmpeg` text overlays: `export-side-by-side` renders `drawtext` headers, live `+XXX ms` counters, and `T3` hit badges when `ffmpeg` is built with `libfreetype`, and falls back cleanly to `drawbox` timing indicators when `drawtext` is absent (for example default Homebrew `ffmpeg`).

---

## macOS Live Shootout Status Table (`TBD`)

| Launcher (macOS) | Package `.dmg` | GUI Wake `p95` | Search Hit `p95` (500K) | New-File Searchable `p95` | App Footprint | 60s Idle CPU | iCloud Zero-Pull |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **Lumen `v0.13.0`** | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` |
| **macOS Spotlight** | Built-in | `TBD` | `TBD` | `TBD` | `TBD` *(+`mds` separate)* | `TBD` | `TBD` |
| **Raycast (Root Search)** | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` *(+`mds` separate)* | `TBD` | `TBD` |
| **Raycast (Search Files)** | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` *(+`mds` separate)* | `TBD` | `TBD` |
| **Alfred 5** | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` *(+`mds` separate)* | `TBD` | `TBD` |
| **Ueli 9 (MIT, Electron)** | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` *(main+helpers, +`mds` separate)* | `TBD` | `TBD` |

---

## Windows Shootout Harness (`benchmarks/launcher-bench/win/`)

For reproducible Windows 10/11 black-box benchmarking using the **exact same `seed=42` 500,000-file corpus and 40 blind queries** (strictly separate OS charts — never mixed with macOS SVGs), see **[win/README.md](win/README.md)**.

| Launcher (Windows) | License / Scope | Installer | GUI Wake `p95` | Search Hit `p95` (500K) | Total Private WS (Main+Helpers) | 60s Idle CPU |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Lumen Windows** | MIT (Full Launcher) | `TBD` | `TBD` | `TBD` | `TBD` *(+WebView2)* | `TBD` |
| **Flow Launcher** | MIT (Full Launcher) | `TBD` | `TBD` | `TBD` | `TBD` *(+plugins/bundled)* | `TBD` |
| **PowerToys Run** | MIT (Full Launcher) | `TBD` | `TBD` | `TBD` | `TBD` *(+`PowerToys.exe`)* | `TBD` |
| **Everything (NTFS Ref)** | Freeware *(filename ref only)* | `TBD` | `TBD` | `TBD` | `TBD` *(+Service)* | `TBD` |

---

## Automated Harness Tests

Run the harness unit and SVG tests (using isolated temp directories and explicitly labeled synthetic test fixtures — never committed as real benchmark data):

```sh
python3 -m unittest discover -s tests -v
```
