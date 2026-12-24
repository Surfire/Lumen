> [← Back to Home](Home) · [简体中文](zh-Preview-and-QuickLook)

# Unified Document Previews & Windows Explorer QuickLook

Inspect documents, spreadsheets, slides, HTML pages, code, images, and PDFs **before opening another app**—using the exact same two-tier preview model on macOS and Windows, plus native **File Explorer Spacebar QuickLook** on Windows.

<p align="center">
  <img src="https://raw.githubusercontent.com/Surfire/Lumen/main/assets/readme/search-light.png" width="94%" alt="Lumen inline preview with matched-page PDF amber highlight">
</p>

---

## 1. Two Preview Modes

| Mode | macOS Shortcut | Windows Shortcut | Best For |
| :--- | :--- | :--- | :--- |
| **Inline Right-Pane Preview** | **`⌘Y`** | **`Ctrl+Y`** | Rapidly comparing several files while keeping focus in the search bar |
| **Standalone Floating Window** | **`Space`** (while browsing results) | **`Space`** (while browsing), **`F4`**, or **`Ctrl+Shift+Space`** | Full-size images, long PDFs, wide HTML pages, or streaming audio/video |
| **File Explorer QuickLook** | Native macOS Spacebar | **`Space`** on Desktop or in File Explorer | Instant previewing outside Lumen, just like macOS |

> **Typing-Safe Spacebar**: While typing in the search input, `Space` inserts normal spaces. Once you navigate results with arrow keys, pressing `Space` toggles the floating preview window. Press **`Esc`** to dismiss preview layers before closing the launcher.

### Persistent Jitter-Free `⌘Y` Preview on macOS (v0.8.0)
- Turning on `⌘Y` locks the panel to a steady `860pt` width so stepping across files (or passing non-previewable app/command rows) never causes layout bounce.
- The right pane automatically follows your selection until you toggle `⌘Y` off or press `Esc`.

---

## 2. Offline Rich-Format Rendering

All HTML/document previews render inside a **zero-network sandbox** (`script-src 'none'`, `connect-src 'none'`), preventing external images or remote scripts from stalling or leaking data.

| Format | Extensions | Preview Highlights |
| :--- | :--- | :--- |
| **PDF** | `.pdf` | **Jumps to and amber-highlights matched pages**; Windows v0.8.0 features a WinRT `Windows.Data.Pdf` **continuous scrollable multi-page viewer** with zoom (`Ctrl+=`, `Ctrl+-`, `Ctrl+0`) and `PgUp`/`PgDn` paging |
| **Markdown** | `.md`, `.markdown`, `.mdx` | Instant offline typography with light/dark adaptation; loads local relative images & `<picture>` tags safely while turning remote `http(s)` badges into offline placeholders |
| **Standalone HTML** | `.html`, `.htm` | JavaScript disabled at the engine level with strict offline CSP; auto-detects UTF-8 / UTF-16 / GB18030, loads local sibling CSS/images/fonts safely, scales wide pages, and highlights query terms |
| **Word & RTF** | `.docx`, `.rtf` | Preserves document layout; Windows uses lock-free debounced cancellable rendering so fast arrow-key flipping stays responsive |
| **Excel & Tables** | `.xlsx`, `.csv`, `.tsv` | **Multi-sheet tabs** preserve original sheet names (including CJK) and automatically switch to, center, and highlight matched cells |
| **PowerPoint** | `.pptx` | macOS renders via Quick Look with a pinned highlighted snippet banner for content hits; Windows QuickLook previews up to 200 slides |
| **Code & Plain Text** | 60+ extensions (`.rs`, `.py`, `.ts`, `.swift`, `.json`, `.yaml`, `.sql`, `.srt`, `.vtt`, `README`, `Dockerfile`, etc.) | Line-numbered syntax reading view scrolling straight to matched lines |
| **Images** | `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`, `.heic`, `.heif`, `.bmp`, `.ico`, `.svg` | Aspect-ratio-accurate sizing without premature vertical cropping; sanitized offline SVG rendering |
| **Audio & Video (Windows QuickLook)** | `.mp4`, `.m4v`, `.mov`, `.webm`, `.mkv`, `.mp3`, `.wav`, `.m4a`, `.ogg`, `.flac` | Smooth HTTP `206 Partial Content` byte-range streaming (up to 64 MiB) |
| **Folders & Archives (Windows QuickLook)** | Folders, `.zip`, `.url`/`.webloc` | Instant folder listing (up to 40 entries) and `.zip` contents browser (up to 200 entries) |

---

## 3. Windows-Exclusive: File Explorer Spacebar QuickLook

On **Windows 10 / 11**, Lumen includes a lightweight keyboard hook enabled by default so you can preview files directly from **File Explorer** (including **Windows 11 multi-tab windows**) and the **Desktop**:

1. Click any file on the Desktop or inside File Explorer.
2. Press **`Space`** to pop open the adaptive floating preview window; press **`Space`** again or **`Esc`** to close it.
3. **Zero accidental intercepts**: Never hijacks `Space` while renaming a file, typing in the address bar, search box, navigation tree, or an open menu.
4. **Remote Desktop (RDP) ready**: Recognizes both standard `VK_SPACE` and RDP/IME `VK_PACKET` space events.
5. **1-click toggle**: Turn it off anytime under **Settings (`Ctrl+,`) → General → Explorer Space QuickLook** if you already use another QuickLook utility.

If you switch Explorer tabs, press `Esc` or reopen the launcher before a preview arrives, Lumen discards the pending result. Select a file in the new tab and press Space again to preview it.

---

## 4. Zero Silent Cloud Downloads (iCloud / OneDrive / Dropbox / Google Drive)

- **Passive safety during browsing**: Online-only placeholders (`SF_DATALESS` on macOS; `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` / `RECALL_ON_OPEN` / `OFFLINE` and cloud reparse tags on Windows) **never trigger background hydration**. Lumen displays a clean cloud-placeholder card instead.
- **Explicit on-demand hydration only**:
  - **macOS**: Confirm explicitly via `⌘Y` to download with a live circular progress ring (press `Esc` anytime to cancel).
  - **Windows**: Hydrates only after you explicitly confirm on the placeholder card.

---

**Next Guide**: [Open/Save Quick Switch & Selection Pass-Through →](en-Quick-Switch-and-Selection)
