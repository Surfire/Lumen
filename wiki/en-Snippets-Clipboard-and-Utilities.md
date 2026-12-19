> [← Back to Home](Home) · [简体中文](zh-Snippets-Clipboard-and-Utilities)

# Permanent Snippets, Clipboard History & Daily Utilities

Lumen bundles everyday desktop utilities directly into the same fast bar—zero extra plugins or background bloat.

---

## 1. Permanent Snippets Library

Store daily report templates, email signatures, canned replies, and CLI/SQL templates in a **dedicated permanent store** that is never evicted by clipboard history limits or clears.

<p align="center">
  <img src="https://raw.githubusercontent.com/Surfire/Lumen/main/assets/readme/settings-light.png" width="94%" alt="Lumen Native Settings Center and Snippets Tab">
</p>

### Creating & Organizing Snippets
- Open **Settings → Snippets** and add a **Title**, short **Alias** (e.g., `standup`, `sig`, `addr`), and **Body** (up to `32 KiB` per snippet).
- You can also promote any item from Clipboard History (`cb`) via `⌘K` / `Ctrl+K` → **Save as Snippet…**.
- Enable **Pin to Empty Bar** on top snippets so they appear immediately whenever you summon Lumen.
- Avoid reserved command verbs as aliases (`qa`, `tr`, `translate`, `img`, `cb`, `clip`, `win`).

### Dynamic Template Variables (Single-Pass, Non-Recursive)
Preview expanded output live in the right pane as you type:

| Variable | Example Expansion | Description |
| :--- | :--- | :--- |
| `{{date}}` | `2026-12-04` | Current date (`yyyy-MM-dd`) |
| `{{time}}` | `15:30` | Current time (`HH:mm`) |
| `{{datetime}}` | `2026-12-04 15:30` | Current date and time |
| `{{clipboard}}` | Current plain-text clipboard | Inserts current clipboard text (capped at `16 KiB`), expanded once without recursion |

**Example Snippet (alias `standup`)**:
```text
[Daily Update · {{date}}]
- Done:
- Next:
- Context: {{clipboard}}
```

### Triggering & Storage Paths
- Type the alias (`standup`) or title in the main bar, then press **`↩`** to expand and paste into your frontmost app (on Windows, press **`Shift+↩`** to copy without pasting).
- **macOS**: `~/Library/Application Support/Lumen/Snippets/snippets.json` (`0700`/`0600` atomic writes)
- **Windows**: `%LOCALAPPDATA%\Lumen\Snippets\snippets.json` (or `<exe_dir>\data\Snippets\snippets.json` in portable mode, user-exclusive DACL)

---

## 2. Private Clipboard History: `cb` / `clip` (Enhanced in `v0.13.0`)

Local clipboard history is **off by default**. Turn it on under **Settings → General → Clipboard History**, pick your retention cap (macOS: `50 / 100 / 200 / 500`; Windows: `20–1000`, default `200`), or clear everything in one click.

- **Dedicated Global Hotkey & Prefix-Free Search**: Bind a dedicated clipboard shortcut under Settings (with reverse conflict detection vs. the main hotkey; double-tap modifiers disallowed). Summoning opens an empty filter box ready for direct typing. Typing **`image`** or **`图片`** filters strictly to image clips (never mixing in files whose names contain "image"). `cb` / `clip` continue to work from the main bar.
- **Native & Numbered Multi-Select**: Use **`Shift+↑↓`** range select, **`⌘/Ctrl+Click`** toggle select, or the **Select** button for numbered order. The right pane shows the combined multi-clip preview and hides single-item action buttons automatically.
- **Inline Editing & Merge & Copy**: Edit text clips inline (**`⌘/Ctrl+↵`** saves; **`Esc`** cancels without closing the panel), or merge 2+ selected text clips in click order with a chosen separator (newline / blank line / space / comma).
- **Mixed Rich Paste & Paste-and-Return**:
  - `↩`: Paste/copy the selection; mixed text+image and multi-image selections write rich formats (macOS RTFD/HTML/plain, Windows `CF_HTML`/plain, 32 MiB image budget) without leaking internal media paths.
  - `⌘/Ctrl+↵`: **Paste and return** to history preserving your filter and selection (macOS keeps selection and prompts manual `⌘V` if Accessibility is revoked).
  - `Space`: Preview a single image or file clip (suppressed during multi-select without inserting a space).
  - `⌘K` (macOS) / `Ctrl+K` (Windows) or `⇧↩` (macOS): Open item actions; on Windows `Shift+↩` copies without pasting.
- **Delete Confirmation & Age × Type Cleanup**: Deleting prompts for confirmation (with synced "Don't ask again" toggle; Cancel preserves multi-select). Settings includes manual cleanup by age (7d / 15d / 1m / All) × type (All / Images / Text / Files) tracked by persisted `last_pasted`—always keeping pinned clips and original disk files intact.
- **Privacy**: Automatically ignores 5 password-manager concealed/transient markers and skips remote-desktop clipboard bridges (`rdpclip.exe`, Microsoft Remote Desktop).

---

## 3. Instant Calculator, Unit Converter & 0 ms FX Currency Math

Type directly into the main bar and press **`↩`** to copy the result:

### Calculator
- Supports `+`, `-`, `*` (`×`), `/` (`÷`), `^`, `%`, parentheses, unary `+/-`, thousands separators, and an optional leading `=`.
- Examples: `(1280 + 450) * 1.13`, `2^16`, `=1999 * 0.85`.

### Unit Conversion
Uses `to` or `in` (plus Chinese connectors):
- **Length**: `km`, `m`, `cm`, `mm`, `mi`, `ft`, `in` (`5 km to mi`, `180 cm to ft`)
- **Mass**: `kg`, `g`, `mg`, `lb`, `oz` (`70 kg to lb`)
- **Volume**: `L`, `mL`, `gal` (`2 gal to L`)
- **Time**: `s`, `min`, `h` (`2.5 h to min`)
- **Temperature**: `°C`, `°F`, `K` (`37 C to F`)

### 31-Currency 0 ms FX Conversion
- **Examples**: `$100 to cny`, `50 eur in usd`, `¥5000 to usd`, `100 gbp to jpy`
- **31 Built-In Currencies**: USD, CNY, HKD, TWD, MOP, JPY, EUR, GBP, KRW, SGD, AUD, CAD, CHF, NZD, INR, THB, MYR, VND, PHP, IDR, RUB, BRL, MXN, SEK, NOK, DKK, PLN, TRY, ZAR, AED, SAR.
- **Offline-first**: Uses built-in fallback rates refreshed once daily in the background (respecting system proxy settings)—never making per-keystroke network requests.

---

## 4. Prefix-Free System Dictionary

- **Bare-word lookup**: Type any standalone word (no spaces or math operators, e.g. `ephemeral`) to display a concise inline definition below direct file/app matches; press **`↩`** to open the full definition card and copy. Typing a space immediately resumes normal multi-word search.
- **Explicit prefixes**: `define <word>` (Windows also accepts `dict <word>`).
- **Backends**: macOS uses native System Dictionary (`DCSCopyTextDefinition`); Windows uses a zero-disk-I/O embedded offline EN↔ZH and technical dictionary.

---

## 5. Multi-Browser Bookmarks

Enable **Browser Bookmarks** under **Settings → General → Search Sources** to search local bookmarks incrementally by `mtime` (never hydrating cloud files). Press **`↩`** to open or **`⌘K` / `Ctrl+K`** to copy the URL.

- **macOS**: Chrome, Chrome Canary, Edge, Brave, Arc, Vivaldi, Dia, **Safari**
- **Windows**: Chrome, Chrome Canary, Edge, Brave, Vivaldi, Arc (Desktop & Store), **Firefox**

---

## 6. Opt-In Personal Data (macOS) & Built-In System Actions

### Opt-In Personal Sources (macOS Only, Off by Default)
Under **Settings → General → Search Sources & Currency**, these remain **disabled by default with zero unsolicited TCC prompts**:
- **Contacts**: Search contacts and copy phone numbers or emails.
- **Calendar**: View upcoming events and **1-click join** meeting links.
- **Reminders**: View reminders and mark them complete directly from Lumen.

### System Actions
Type the action name in the main bar:
- **Both platforms**: `Lock Screen`, `Sleep`, `Empty Trash / Recycle Bin` (with confirmation), `Mute Audio` / `Unmute Audio`, `Settings`.
- **macOS extras**: `Toggle Dark Mode`, `Eject External Volume`, plus 14 direct System Settings panels (Wi-Fi, Bluetooth, Network, Displays, Sound, Keyboard, Trackpad, Notifications, Appearance, Privacy & Security, Accessibility, Software Update, Storage).

---

**Next Guide**: [Adaptive Window Tiling (`win`), Quicklinks & Local Scripts →](en-Window-Management-and-Scripts)
