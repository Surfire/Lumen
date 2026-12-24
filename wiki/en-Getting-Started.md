> [← Back to Home](Home) · [简体中文](zh-Getting-Started)

# Installation & 1-Minute Setup

This guide covers installing **Lumen v0.15.0** on **macOS** and **Windows**, live 8-language UI switching, the 3-step first-run onboarding card, macOS System Permissions center, double-tap modifier & Windows standalone `Win`/`RWin` wake hotkeys, dedicated clipboard hotkey, 1-click migration, rollback-proof signed auto-updates, and preserving macOS permissions across upgrades.

---

## 1. System Requirements

| Platform | Minimum OS | Architecture & Native Stack |
| :--- | :--- | :--- |
| **macOS** | **macOS 14 Sonoma** or later | Universal (Apple Silicon arm64 primary + Intel x86_64 community support) · Rust core + native AppKit / SwiftUI |
| **Windows** | **Windows 10 (1809+) / Windows 11** | x64 · Rust core + native Win32 / Microsoft Edge WebView2 Evergreen Runtime |

---

## 2. Installation

### macOS

#### Option A: Direct Download (Recommended)
1. Download **`Lumen-macos-universal.dmg`** (or `.zip`) from [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest).
2. Optional checksum verification using `SHA256SUMS.txt` from the same release:
   ```sh
   shasum -a 256 -c SHA256SUMS.txt
   ```
3. Open the disk image and drag **`Lumen.app`** into `/Applications` (or `~/Applications`).

> **First-Launch Gatekeeper Note**: Community open-source builds do not carry paid Apple Developer ID notarization. If macOS says the app cannot be verified, clear the quarantine flag once in Terminal:
> ```sh
> xattr -dr com.apple.quarantine /Applications/Lumen.app
> ```

#### Option B: Homebrew Cask
```sh
brew install --cask --no-quarantine surfire/tap/lumen
```
- Upgrade later: `brew upgrade --cask --no-quarantine surfire/tap/lumen`
- Full uninstall (including local indexes and preferences): `brew uninstall --cask --zap surfire/tap/lumen`

---

### Windows

Download either build from [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) (verify with `SHA256SUMS.txt` if desired):

#### Option A: 8-Language Per-User Installer (Recommended)
- File: `Lumen-<version>-win64-setup.exe`
- **8 Native Languages Out of the Box**: Both the installer and the app natively ship in English, Simplified Chinese, Traditional Chinese, Japanese, Korean, French, German, and Spanish—auto-matching your OS language (or switch anytime under **Settings → General → Language**).
- **Zero UAC / No Admin Required**: Installs per-user under `%LOCALAPPDATA%\Programs\Lumen`.
- **Window appearance.** Windows 11 22H2 and later support native Acrylic / Mica effects when system transparency is enabled.
- **Multiple displays.** Drag the title bar to position the panel. Lumen remembers its location on each display and keeps it within the work area after a resolution or scaling change. Double-click the title bar to reset.
- **First scan.** Lumen tries to read the file table on local NTFS volumes. If access is denied, it falls back to a standard scan. [Index settings](en-Indexing-Privacy-and-Volumes) show the reason.
- Supports optional desktop shortcut and launch-at-login (`HKCU\...\Run` starting `lumen-win.exe --background`), plus silent switches (`/SILENT /CURRENTUSER` or `/VERYSILENT /CURRENTUSER`).
- Stores index, settings, snippets, clipboard history, scripts, and models in `%LOCALAPPDATA%\Lumen`.
- If Microsoft Edge WebView2 Runtime is missing, the installer alerts you; you can also install it via:
  ```powershell
  winget install Microsoft.EdgeWebView2Runtime
  ```

#### Option B: Portable Archive
- File: `Lumen-<version>-win64-portable.zip`
- Extract anywhere and run `lumen-win.exe` — writes **nothing to the Windows Registry**.
- Ships with `portable.flag` (also recognizes `lumen.portable`) next to the executable, storing the SQLite index, settings, snippets, clipboard history, scripts, and local AI models inside `<exe_dir>\data\`.

---

## 3. Recommended 3-Step First-Run Setup (~1 Minute)

### Step 1: Confirm or Customize Your Global Hotkey
- **macOS default**: `⌥Space` (`Option + Space`)
- **Windows default**: `Alt+Space`

To take over **`⌘Space`** from Spotlight on macOS:
1. Open **System Settings → Keyboard → Keyboard Shortcuts → Spotlight** and uncheck **Show Spotlight search**.
2. Open Lumen Settings (`⌘,`) → **General → Global Hotkey**, click **Record…**, and press `⌘Space`.
3. Lumen tests real shortcut registration directly with macOS without pre-banning `⌘Space`.

> **Double-Tap Modifier Wake & Dedicated Clipboard Hotkey (`v0.13.0`)**: On macOS choose double-tap **`Ctrl` / `Option` / `Shift` / `Cmd`** (requires Accessibility), and on Windows choose double-tap **`Ctrl` / `Alt` / `Shift` / `Win`** or a standalone **`Win` / `RWin`** tap (driven by a shared pure-Rust tap state machine that never breaks `Ctrl+C`/`Ctrl+V` or `Win+E`/`D`/`L`/`V`/`Shift+S`/`Tab`). You can also bind a separate **Clipboard Hotkey** under **Settings → General → Clipboard History** for direct prefix-free access.

### Step 2: Manage Permissions via the System Permissions Card (macOS)
Lumen follows a **minimal-permission design**. Whole-disk search, previews, Snippets, Dictionary, bookmarks, and currency math work immediately with zero extra permissions. Open **Settings (`⌘,`) → General** to see live status badges and 1-click grant buttons in the **System Permissions** card (auto-refreshes when returning to Lumen):
- **Accessibility**: Requested only for **Quick Switch** (Open/Save dialogs), **cross-app Selection Pass-Through & in-place replacement** (including Antigravity / VS Code / Chrome), **Window Tiling (`win`)**, **Snippet auto-paste**, and **Lock Screen**.
- **Full Disk Access (Optional)**: Grant only if you index macOS TCC-protected folders or want zero repeated folder prompts.
- **Contacts / Calendar / Reminders**: All **off by default** with zero unsolicited prompts; opt in under **Settings → General → Search Sources & Currency**.

### Step 3: Migrate & Try the Core Workflows Immediately
Lumen builds your filename index in the background within seconds—you can start searching immediately:
- **1-Click Migration from Alfred / Raycast**: Import snippets, quicklinks, folder aliases, and local scripts—or transfer a secret-free Lumen config bundle between macOS and Windows—with **preview confirmation before writing** (zero API keys or secrets copied).
- Try these everyday queries right away:
  - Type multi-keyword queries, pinyin initials (`Q4 plan pdf`, `xiangmu`, `vsc`), or structured filters like `report s:>10mb m:week` (with live Tab autocomplete hints)
  - Highlight any folder, press **`Tab`**, and type **`qa summarize this folder`** for zero-cloud local folder RAG rendered in Markdown with clickable `[1]` citations
  - Select any file and press **`⌘Y`** (Windows: **`Ctrl+Y`**) for inline preview, or **`Space`** for a floating preview window
  - Type **`?`** to explore every built-in command
  - Type **`$100 to cny`** or **`5 km to mi`** for instant 0 ms cached FX & unit math
  - Add a template under **Settings → Snippets**, or optionally enable **Gemma 2** / local **oMLX / Ollama** under **Settings → AI & Models**

---

## 4. Auto-Updates & Preserving macOS Permissions

### 1. In-App Updates, ECDSA P-256 Verification & Mirror Fallback
- Check manually or let Lumen check every 24 hours under **Settings → Status & About**. Direct GitHub checks silently fall back to signed multi-CDN mirrors on timeout or rate limit, enforcing **ECDSA P-256 signature + SHA-256** verification end to end.
- Choose your channel:
  - **Stable Only**: recommended for daily stability
  - **Include Pre-releases (RC / Beta)**: try upcoming features early
- **macOS**: Verified **in-place update** replaces the running bundle cleanly without leaving duplicate `Lumen.app` copies.
- **Windows**: Verifies HTTPS download size and SHA-256 checksum before launching the per-user installer upgrade.

### 2. Keep macOS Accessibility Permissions Permanently Across Updates
Ad-hoc signed community builds can prompt macOS to re-authorize Accessibility after an update. Run the bundled local signing helper once in Terminal to create and trust a persistent local code-signing certificate (`Lumen Local Code Signing`; macOS prompts once for Touch ID/password):

```sh
sh scripts/setup-local-signing.sh /Applications/Lumen.app
```

Future in-app updates (and source builds using `LUMEN_SIGN_IDENTITY="Lumen Local Code Signing"`) will reuse that trusted signing identity and preserve your Accessibility and Full Disk Access grants automatically.

---

**Next Guide**: [Whole-Disk Search, Pinyin & Folder Scoping →](en-Search-and-Scope)
