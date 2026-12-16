# `launcher-bench` — Reproducible Black-Box macOS Launcher Benchmark Harness

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

`launcher-bench` is a self-contained, MIT-licensed black-box benchmark harness for macOS file launchers (**Lumen**, **macOS Spotlight**, **Raycast**, and **Alfred 5**). It captures real desktop GUI pixels with `ScreenCaptureKit`, drives unmodified retail/open-source binaries via `CGEvent`, synchronizes frame timestamps with a 34-bit top-of-screen optical sync bar, verifies Top-5 hit rendering via Apple Vision OCR, and outputs auditable `SHA256SUMS.txt` evidence alongside Markdown and dark/light Surfire SVGs.

> **Zero Fabricated Results Policy**: Every competitor cell stays `TBD (pending local run)` until executed live on real hardware with `launcher-bench run`. Never cite synthetic fixture test outputs as measured benchmarks.

---

## Fairness & Same-Layer Guardrails (`docs/BENCHMARK.md`)

1. **Strict Same-Layer GUI Timing**: Never compare internal CLI or daemon milliseconds against a competitor's full GUI window. Every launcher is measured from `T0` (OS hotkey event) → `T1` (first visible input frame) and `T2` (final keystroke event) → `T3` (target filename rendered inside Top-5 results).
2. **Raycast Dual-Entry Policy**: Raycast is benchmarked through both **`raycast-root`** (default hotkey root search) and **`raycast-files`** (explicit `Search Files` command) so file-search capability is never underrepresented.
3. **Separate Shared `mds` / `mds_stores` Accounting**: Spotlight, Raycast, and Alfred depend on macOS's shared `mds` / `mds_stores` daemons. Their physical memory is recorded and reported in a dedicated **`shared_spotlight_mds_mib`** row rather than folded into a single app's private footprint.
4. **Pinyin Initials as `Capability Gap`**: `pinyin_initials` queries (e.g. `cwbg 5012` → `财务报告-5012.txt`) carry `"capability_check": true`. Tools with 0% recall on Pinyin are marked **`Capability Gap`** and strictly excluded from aggregate hit latency and speedup ratios.
5. **Out-of-Scope Transparency**: Third-party SaaS extension stores (Raycast Store / Alfred Workflows), system settings deep actions, and cloud clipboard sync are explicitly **out of scope** for this file-search benchmark.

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
   - Verify `mdutil -s ~/LauncherBenchCorpus` reports `Indexing enabled.` and wait until `mds` / `mds_stores` finishes indexing before starting Spotlight, Raycast, or Alfred runs.
4. **iCloud `SF_DATALESS` Audit Directory (Optional)**:
   - Pre-place 5 unhydrated cloud placeholder files in an iCloud Drive test folder (verify `ls -lO` shows the `dataless` flag and `st_blocks == 0` before running) and pass `--icloud-dir`.

---

## 1-2-3 Commands to Run the Real 500K Shootout on Your Mac

Run from `benchmarks/launcher-bench/`:

### 1. Generate the Deterministic 500,000-File APFS Corpus & 40 Blind Queries

```sh
./launcher-bench prepare --entries 500000 --corpus ~/LauncherBenchCorpus --seed 42
```

- Creates `100` shards (`shard-000`–`shard-099`) with `500,000` real APFS files (zero private user paths).
- Writes `corpus_manifest.json` and `queries.json` (`4` categories × `10` blind queries × `3` shuffled rounds = `120` GUI trials per launcher).
- **Important**: After running `prepare`, add `~/LauncherBenchCorpus` to Lumen's search scope and Spotlight/Alfred search scopes, then wait for both Lumen's initial scan and `mds`/`mds_stores` (`mdfind -onlyin ~/LauncherBenchCorpus ...`) to settle completely before Step 2.

### 2. Run Each Launcher One by One (Black-Box, Unmodified Binaries)

First verify permissions and environment without injecting keystrokes:

```sh
./launcher-bench run --tool lumen --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --dry-run
```

Then run each launcher cleanly (120fps recommended on ProMotion Macs; adjust `--hotkey` if customized):

```sh
# 1. Lumen v0.12.1 (default Option+Space)
./launcher-bench run --tool lumen --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --fps 120 --hotkey option+space --dmg ~/Downloads/Lumen-0.12.1-universal.dmg --icloud-dir ~/Library/Mobile\ Documents/com~apple~CloudDocs/LauncherBenchDataless

# 2. macOS Spotlight (Command+Space)
./launcher-bench run --tool spotlight --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --fps 120 --hotkey command+space --icloud-dir ~/Library/Mobile\ Documents/com~apple~CloudDocs/LauncherBenchDataless

# 3. Raycast — Root Search
./launcher-bench run --tool raycast-root --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --fps 120 --hotkey option+space --dmg ~/Downloads/Raycast.dmg --icloud-dir ~/Library/Mobile\ Documents/com~apple~CloudDocs/LauncherBenchDataless

# 4. Raycast — Dedicated Search Files Command
./launcher-bench run --tool raycast-files --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --fps 120 --hotkey option+space --icloud-dir ~/Library/Mobile\ Documents/com~apple~CloudDocs/LauncherBenchDataless

# 5. Alfred 5 (native file prefix "'")
./launcher-bench run --tool alfred --corpus ~/LauncherBenchCorpus --out-dir ./shootout-run --fps 120 --hotkey option+space --prefix "'" --dmg ~/Downloads/Alfred_5.dmg --icloud-dir ~/Library/Mobile\ Documents/com~apple~CloudDocs/LauncherBenchDataless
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
```

---

## Live Shootout Status Table (`TBD`)

| Launcher (macOS) | Package `.dmg` | GUI Wake `p95` | Search Hit `p95` (500K) | New-File Searchable `p95` | App Footprint | 60s Idle CPU | iCloud Zero-Pull |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **Lumen `v0.12.1`** | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` |
| **macOS Spotlight** | Built-in | `TBD` | `TBD` | `TBD` | `TBD` *(+`mds` separate)* | `TBD` | `TBD` |
| **Raycast (Root Search)** | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` *(+`mds` separate)* | `TBD` | `TBD` |
| **Raycast (Search Files)** | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` *(+`mds` separate)* | `TBD` | `TBD` |
| **Alfred 5** | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` *(+`mds` separate)* | `TBD` | `TBD` |

---

## Automated Harness Tests

Run the harness unit and SVG tests (using isolated temp directories and explicitly labeled synthetic test fixtures — never committed as real benchmark data):

```sh
python3 -m unittest discover -s tests -v
```
