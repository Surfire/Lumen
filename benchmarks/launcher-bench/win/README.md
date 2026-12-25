# `launcher-bench` (Windows) — Reproducible Black-Box Windows Launcher Benchmark Harness

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](../LICENSE)

Self-contained Windows black-box benchmark harness built with **pure-stdlib Python 3.10+**, **PowerShell 5.1 / 7+**, and a classic **C# 5.0 Win32 helper** (`helper/LauncherBenchWinHelper.cs`) compiled on-the-fly via `Add-Type` — **no Visual Studio, C++ Build Tools, or external Python packages (`numpy`, etc.) required**.

Supported Windows targets:

- **`lumen-win`** — Surfire **Lumen Windows** (native Rust + WebView2, MIT)
- **`flow-launcher`** — **Flow Launcher** (open-source MIT, .NET/WPF)
- **`powertoys-run`** — **Microsoft PowerToys Run** (open-source MIT, .NET/WPF)
- **`everything`** — **Voidtools Everything** (closed-source Win32 NTFS MFT pure filename search reference ONLY — no launcher workflow, Quick Switch, AI, or file preview)

> **Zero Fabricated Results Policy**: Every competitor cell stays `TBD` until executed live on real Windows 10/11 hardware with `launcher-bench-win.ps1 run`. Never cite synthetic test fixtures as measured benchmark results.

---

## Fairness & Accounting Guardrails

1. **Strict Same-Layer GUI Timing**: Every target is driven unmodified via Win32 `SendInput` (`KEYEVENTF_UNICODE` for CJK) and captured via GDI `BitBlt` with a 34-bit top-of-screen optical sync bar (`T0→T1` hotkey-to-visible-frame wake latency, `T2→T3` last-keystroke-to-Top-5 render latency).
2. **Transparent Main + Helper Private Working Set RAM**: Measured via Windows CIM (`Win32_Process` + `Win32_PerfFormattedData_PerfProc_Process.WorkingSetPrivate`):
   - `lumen-win`: `lumen-win.exe` **+** descendant / Lumen `--user-data-dir` `msedgewebview2.exe` processes (unrelated Edge/WebView2 instances are excluded).
   - `flow-launcher`: `Flow.Launcher.exe` **+** descendants and helper binaries under the `FlowLauncher` install directory (e.g. bundled `Everything.exe`, plugin hosts).
   - `powertoys-run`: `PowerToys.PowerLauncher.exe` **+** required `PowerToys.exe` host runner. Unrelated modules such as `PowerToys.FancyZones.exe` are **excluded** and surfaced as a warning — disable unused modules for the cleanest run.
   - `everything`: user GUI `Everything.exe` (`SessionId > 0`) **+** `Everything` background service (`SessionId == 0` / `-svc`).
   - Shared OS/external backends (`SearchIndexer.exe`, external `Everything.exe` during Flow Launcher runs) are reported **separately** rather than folded into another app's total.
3. **Pinyin Initials as `Capability Gap`**: `pinyin_initials` queries carry `"capability_check": true`. Tools with 0% recall are recorded as **`Capability Gap`** and excluded from aggregate latency and speedup ratios.
4. **Everything Reference Boundary**: `Everything (NTFS Ref)` is clearly labeled as a pure NTFS MFT filename search reference without launcher actions, Quick Switch, AI, or file preview.
5. **No Cross-OS Chart Mixing**: Windows runs (`platform: "windows"`) and macOS runs (`platform: "macos"`) use the exact same deterministic `seed=42` 500K corpus and 40 blind queries, but **`compare` rejects mixed JSON directories** and never plots macOS and Windows latencies on the same SVG chart.

---

## Prerequisites (Windows 10 / 11)

1. **Built-in OS Tools**:
   - Windows 10 (1809+) or Windows 11 with **Windows PowerShell 5.1** or **PowerShell 7+**
   - **Python 3.10+** on `PATH` (stdlib only — zero `pip install` needed!)
   - **No Visual Studio / MSBuild / Rust / C++ toolchain needed** — `LauncherBenchWinHelper.cs` compiles cleanly in memory via `Add-Type`.
2. **Windows Media OCR Language Packs & Theme-Fair Verification**:
   - Install **English (US)** and **Simplified Chinese** OCR capabilities (`Settings → Time & Language → Language & region → Language options → Optical character recognition`) so offline WinRT OCR verifies both ASCII and CJK Top-5 results cleanly.
   - **Blind contrast-normalized OCR**: For every captured frame across **all** launchers equally (never peeking at the expected filename), `win-driver.ps1` auto-detects dark vs. light polarity, preserves colored accent highlights, stretches contrast with a background margin (`p80 - 16`, `gamma 1.25`), upscales up to `3×` clamped to `OcrEngine.MaxImageDimension`, and applies a mild unsharp mask (`0.4`) before running WinRT OCR offline after capture.
   - **Optional bounded UIA fallback (`--ocr-mode both`, default)**: During Phase 4 (`T2→T3` results polling only, never wake), a bounded foreground UI Automation tree walk (`≤64` nodes, `≤35 ms` budget, `≥120 ms` debounce) emits separate `source: "uia"` observations honestly timestamped **after** traversal returns. Use `--ocr-mode ocr` for pure pixel OCR only.
3. **Hotkey & Display Hygiene**:
   - Ensure only the benchmarked launcher owns the configured `--hotkey` (default `Alt+Space`) during its run.
   - For **Everything**, configure a global toggle hotkey (e.g. `Alt+Space`) in `Tools → Options → General → Keyboard`; default `--dismiss-mode` for `everything` is `hotkey`.
   - For **PowerToys Run**, close unused modules in PowerToys Settings to avoid unrelated background load (any still-running `PowerToys.*` modules are excluded from the RAM sum and flagged in warnings).
   - For **DPI scaling** (`125%`, `150%`, `200%`), the helper calls `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)`; verify `preflight` output and adjust `--roi x,y,w,h` if a launcher opens off-center.

---

## 1-2-3 Commands to Run the Real 500K Windows Shootout

Run from `benchmarks\launcher-bench\win\` in PowerShell:

### 1. Generate the Deterministic 500,000-File NTFS Corpus & 40 Blind Queries

```powershell
# Generate or reuse the indexed 500K corpus without rebuilding Everything/Windows Search indexes:
.\launcher-bench-win.ps1 prepare --entries 500000 --corpus C:\LauncherBenchCorpus --seed 42 --reuse-if-valid
```

- Produces the **exact same `corpus_paths_sha256`, `queries_sha256`, and 40 blind queries** (4 categories × 10 queries × 3 shuffled rounds = 120 GUI trials) as macOS `./launcher-bench prepare --entries 500000 --seed 42`.
- Passing `--reuse-if-valid` skips regeneration cleanly when manifests, checksums, and parameters match.
- Add `C:\LauncherBenchCorpus` to Lumen Windows' search scope (and verify Windows Search / Flow Launcher / PowerToys Run / Everything have finished indexing before Step 2).

### 2. Run Preflight & Each Launcher (`smoke` / `quick` / `full`, `--roi auto`)

Windows `run` supports `--mode smoke|quick|full` (default `full`), closed-loop pre-trial visible-window dismissal (up to 3× within 400ms, flagging `state_desync` instead of inverting toggle hotkeys), and DPI-aware dynamic window ROI detection via `--roi auto`.

First run preflight (checks OS, CPU, RAM, DPI scaling, Windows Search service, WinRT OCR languages, UIA, installed binaries, and running helper processes):

```powershell
.\launcher-bench-win.ps1 preflight --corpus C:\LauncherBenchCorpus
```

Optional dry-run smoke check (no GUI injection, writes `environment.json`, `dry_run_lumen-win.json`, and `SHA256SUMS.txt`):

```powershell
.\launcher-bench-win.ps1 run --launcher lumen-win --corpus C:\LauncherBenchCorpus --out-dir .\shootout-win --mode smoke --roi auto --dry-run
```

Then run each unmodified Windows binary one at a time (do not touch mouse/keyboard during capture):

```powershell
# Fast fail-fast smoke check (5 deterministic trials):
.\launcher-bench-win.ps1 run --launcher lumen-win --corpus C:\LauncherBenchCorpus --out-dir .\shootout-win-smoke --mode smoke --roi auto --hotkey alt+space

# 1. Lumen Windows (native Rust + WebView2)
.\launcher-bench-win.ps1 run --launcher lumen-win --corpus C:\LauncherBenchCorpus --out-dir .\shootout-win --mode full --roi auto --hotkey alt+space --installer C:\Downloads\Lumen-0.15.0-win64-setup.exe

# 2. Flow Launcher (MIT, .NET/WPF)
.\launcher-bench-win.ps1 run --launcher flow-launcher --corpus C:\LauncherBenchCorpus --out-dir .\shootout-win --hotkey alt+space --installer C:\Downloads\Flow-Launcher-Setup.exe

# 3. PowerToys Run (MIT, .NET/WPF)
.\launcher-bench-win.ps1 run --launcher powertoys-run --corpus C:\LauncherBenchCorpus --out-dir .\shootout-win --hotkey alt+space --installer C:\Downloads\PowerToysUserSetup.exe

# 4. Everything (Closed-source NTFS MFT pure filename search reference ONLY)
.\launcher-bench-win.ps1 run --launcher everything --corpus C:\LauncherBenchCorpus --out-dir .\shootout-win --hotkey alt+space --dismiss-mode hotkey --installer C:\Downloads\Everything-Setup.exe
```

> Use `--exe-path <path>` for portable installs or `--roi x,y,w,h` to fine-tune the capture crop for your display layout.

### 3. Verify SHA-256 Evidence & Render Windows Report + Dark/Light SVGs

```powershell
# Verify tamper-evident checksums (using Git Bash / coreutils sha256sum or PowerShell Get-FileHash):
Get-Content .\shootout-win\SHA256SUMS.txt | ForEach-Object {
    $parts = $_ -split '  ', 2
    $actual = (Get-FileHash (Join-Path .\shootout-win $parts[1]) -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $parts[0].ToLower()) { throw "Checksum mismatch: $($parts[1])" }
}
"OK: all SHA256SUMS verified."

# Generate comparison-win.md, bench-win-shootout-dark.svg, and bench-win-shootout-light.svg:
.\launcher-bench-win.ps1 compare --results-dir .\shootout-win\results --out-dir .\shootout-win\report

# Merge fresh Lumen Windows result over archived same-machine competitor baselines:
.\launcher-bench-win.ps1 compare --results-dir .\shootout-win-fresh\results --baseline-dir .\shootout-win-baseline\results --out-dir .\shootout-win-fresh\report

# Optional: include a separate read-only macOS reference table (NEVER mixed into Windows SVG charts):
.\launcher-bench-win.ps1 compare --results-dir .\shootout-win\results --macos-results-dir ..\shootout-run\results --out-dir .\shootout-win\report

# Optional: export T0-aligned side-by-side comparison video (requires ffmpeg):
.\launcher-bench-win.ps1 export-side-by-side --raw-spec lumen-win=.\lumen.mp4:.\lumen_events.json --raw-spec flow-launcher=.\flow.mp4:.\flow_events.json --auto-select --out .\shootout-win\report\side_by_side_win.mp4
```

---

## Windows Live Shootout Status Table (`TBD`)

| Launcher (Windows) | License / Scope | Installer | GUI Wake `p95` | Search Hit `p95` (500K) | Pinyin Initials | Main RAM | Helper RAM | Total Private WS | 60s Idle CPU |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **Lumen Windows** | MIT (Full Launcher) | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` *(WebView2)* | `TBD` | `TBD` |
| **Flow Launcher** | MIT (Full Launcher) | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` *(plugins/bundled)* | `TBD` | `TBD` |
| **PowerToys Run** | MIT (Full Launcher) | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` *(`PowerToys.exe`)* | `TBD` | `TBD` |
| **Everything (NTFS Ref)** | Freeware *(filename ref only)* | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` | `TBD` *(Service)* | `TBD` | `TBD` |

---

## Automated Unit Tests (Cross-Platform)

Run from `benchmarks/launcher-bench/` on macOS, Linux, or Windows:

```sh
python3 -m unittest discover -s tests -v
```
