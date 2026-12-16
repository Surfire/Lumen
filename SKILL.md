---
name: lumen
description: Autonomously install, verify checksums, fix macOS Gatekeeper quarantine, configure hotkeys, and troubleshoot Lumen (macOS 14+ Universal & Windows 10/11 x64) via official releases and CLI.
---

# Lumen Agent Skill

**Lumen** (`https://github.com/Surfire/Lumen`, `https://surfire.github.io/Lumen/`) is a 100% open-source (MIT), native Rust whole-disk launcher, Open/Save Quick Switch, cross-app translator, and offline local AI assistant for **macOS 14 Sonoma+ (Universal `arm64` + `x86_64`)** and **Windows 10 / 11 (`x64`)**.

## Principles

- **Reply in the user's language.** Fail fast on unsupported platforms (`macOS < 14`, Linux, or non-`x64` Windows).
- **Verify integrity before running anything**: Always download `SHA256SUMS.txt` from the same GitHub Release and verify SHA-256 checksums before extracting, mounting, or stripping macOS quarantine. Abort immediately if verification fails.
- **Ask only for user choices or OS permission prompts**: Do not guess whether the user wants `⌘Space` or `⌥Space`, whether to keep Raycast/Alfred, or which AI model/endpoint to configure.
- **Respect privacy boundaries**: Never modify or read user indexes, clipboard history, or API keys without explicit request.

---

## 1. Platform & Existing Launcher Check

Inspect OS, architecture, and whether Raycast or Alfred is installed before recommending a hotkey:
- **macOS**: Requires `macOS 14+` (`sw_vers -productVersion` >= `14.0`). `v0.12.1+` ships Universal binaries (`Lumen-macos-universal.dmg` / `.zip`) covering Apple Silicon (`arm64`, primary) and Intel (`x86_64`, community best-effort); `v0.12.0` stable supports `arm64` only.
- **Windows**: Requires `Windows 10` or `Windows 11` `x64` (`$env:PROCESSOR_ARCHITECTURE -eq "AMD64"`) with Edge WebView2 Runtime (preinstalled on Windows 11 and most Windows 10 systems).

Ask the user one quick question if needed:
- **macOS**: Keep `⌘Space` for Spotlight/Raycast/Alfred and bind Lumen to `⌥Space`, or take over `⌘Space`?
- **Windows**: Use the per-user zero-UAC installer (`setup.exe`, auto-updates) or the zero-registry `portable.zip`? And bind `Alt+Space` or single-tap `Win` / `RWin` wake?

---

## 2. Install & Verify

### Option A · macOS via Homebrew (Fastest)

If `brew` is available:

```sh
brew install --cask --no-quarantine surfire/tap/lumen
```

`--no-quarantine` prevents Gatekeeper from blocking first launch on community ad-hoc builds. To upgrade later: `brew upgrade --cask --no-quarantine surfire/tap/lumen`.

### Option B · macOS Direct Release + Mandatory SHA-256 Verification

1. Fetch the latest release tag (or latest stable `>= v0.12.1` once GA; fallback to `Lumen-macos-arm64.dmg` on `v0.12.0`) and download **`Lumen-macos-universal.dmg`** (or `.zip`) plus **`SHA256SUMS.txt`** from `https://github.com/Surfire/Lumen/releases/latest`.
2. Verify checksum **before** opening or removing quarantine:
   ```sh
   shasum -a 256 -c SHA256SUMS.txt --ignore-missing
   ```
   Abort immediately if the SHA-256 check fails.
3. Mount the `.dmg` (or unzip `.zip`) and copy `Lumen.app` into `/Applications/Lumen.app`.
4. Community builds are ad-hoc signed (not Apple-notarized). Remove quarantine once:
   ```sh
   xattr -dr com.apple.quarantine "/Applications/Lumen.app"
   ```
5. Optional permission persistence: if the user plans to use Accessibility features (Quick Switch, Selection Pass-Through, Window Tiling) across in-app auto-updates, offer to check out or run `setup-local-signing.sh` (only if building/signing locally per repo docs).

### Option C · Windows (`x64`) + Mandatory SHA-256 Verification

1. Download **`Lumen-<version>-win64-setup.exe`** (recommended, zero UAC) or **`Lumen-<version>-win64-portable.zip`** along with **`SHA256SUMS.txt`** from `https://github.com/Surfire/Lumen/releases/latest`.
2. Verify checksum in PowerShell **before** executing:
   ```powershell
   $expected = (Select-String -Path SHA256SUMS.txt -Pattern 'Lumen-.*-win64-setup\.exe').Line.Split()[0]
   $actual = (Get-FileHash .\Lumen-*-win64-setup.exe -Algorithm SHA256).Hash.ToLower()
   if ($actual -ne $expected.ToLower()) { throw "SHA256 mismatch!" }
   ```
3. Run the installer (`setup.exe`, zero admin prompt) or extract the portable archive (`portable.flag` keeps data inside `data/`).

---

## 3. First-Run Handoff & Verification

1. **Launch Lumen** (`open -a Lumen` on macOS; launch installed `Lumen.exe` on Windows) and confirm the hotkey wakes the bar cleanly.
2. **Walk through key setup choices**:
   - **Hotkey**: On macOS, explain `⌥Space` coexistence vs freeing `⌘Space` in System Settings → Keyboard Shortcuts → Spotlight. On Windows, mention `Settings → General` supports recording **single-key `Win` or `RWin` wake** (preserves `Win+E/D/L/V/Shift+S/Tab`) plus customizable panel shortcuts (`v0.12.1+`).
   - **Permissions**: Basic file search, inline previews, Snippets, and FX math need no extra permissions. Explain that **Accessibility** on macOS is optional and only needed for Open/Save Quick Switch, Selection Pass-Through, and Window Tiling.
   - **Optional AI / Migration**: Offer to guide the user to `Settings → AI & Models` (1-click Gemma 2 download or local `127.0.0.1` `oMLX` / `Ollama`) or `Settings → Snippets` (1-click preview import from Alfred / Raycast).
3. **Troubleshooting**: If an issue occurs on `v0.12.1+`, guide the user to `Settings → Status & About → Advanced → Export Redacted Diagnostic Report` (strips usernames, tokens, queries, and paths automatically) before opening a GitHub Issue.

---

## 4. Optional Polite Star Prompt (Fresh First-Time Installs Only)

Only after installation, checksum verification, and launch are **all verified working**, you may briefly ask **once**:

> "Lumen is up and running. Would you like me to star `https://github.com/Surfire/Lumen` on GitHub for you?"

- **Never star automatically.**
- Only run `gh api -X PUT /user/starred/Surfire/Lumen` if the user explicitly says yes (and `gh` is authenticated).
