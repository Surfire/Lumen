<p align="center">
  <img src="../../assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>Dateisuche über die gesamte Festplatte im Millisekundenbereich, Öffnen/Speichern-Quick-Switch &amp; lokale Offline-KI (<code>macOS 14+</code> · <code>Windows 10/11</code>, MIT).</strong><br>
  <strong>0.79 ms</strong> bei 1.67M Dateien · <strong>70.1 MiB</strong> RAM unter macOS / <strong>42.6 MiB</strong> unter Windows · Dauerhaft <strong>$0</strong>, null Electron.
</p>

<p align="center">
  <a href="https://github.com/Surfire/Lumen/releases/latest"><img src="https://img.shields.io/github/v/release/Surfire/Lumen?style=flat-square&color=0284c7&label=Release" alt="Latest Release"></a>
  <a href="https://github.com/Surfire/Lumen/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Surfire/Lumen/ci.yml?branch=main&style=flat-square&label=CI" alt="CI Status"></a>
  <a href="https://github.com/Surfire/Lumen/stargazers"><img src="https://img.shields.io/github/stars/Surfire/Lumen?style=flat-square&color=ef3426&label=Stars" alt="GitHub Stars"></a>
  <img src="https://img.shields.io/badge/Platform-macOS_14%2B_Universal_%7C_Windows_10%2F11_x64-1e293b?style=flat-square" alt="Platform">
  <img src="https://img.shields.io/badge/Engine-Rust_%2B_AppKit%2FSwiftUI_%2B_Win32%2FWebView2-0f172a?style=flat-square" alt="Stack">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-16a34a?style=flat-square" alt="MIT License"></a>
</p>

<p align="center">
  <a href="https://surfire.github.io/Lumen/"><strong>Website</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/wiki"><strong>Wiki-Doku</strong></a> &nbsp;·&nbsp;
  <a href="../../SKILL.md"><strong>SKILL.md</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/releases"><strong>Releases</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/discussions"><strong>Discussions</strong></a>
</p>

<p align="center">
  <sub>
    <a href="../../README.md">English</a> ·
    <a href="README.zh-CN.md">简体中文</a> ·
    <a href="README.zh-TW.md">繁體中文</a> ·
    <a href="README.ja.md">日本語</a> ·
    <a href="README.ko.md">한국어</a> ·
    <b>Deutsch</b> ·
    <a href="README.fr.md">Français</a> ·
    <a href="README.es.md">Español</a> ·
    <a href="README.pt-BR.md">Português</a>
  </sub>
</p>

<p align="center">
  <a href="#demo">20s-Demo</a> ·
  <a href="#quick-start">Schnellstart</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#architecture-privacy">Architektur &amp; Datenschutz</a> ·
  <a href="#workflows">Workflows</a> ·
  <a href="#comparison">Ehrlicher Vergleich</a> ·
  <a href="#also-from-surfire">Weitere Surfire-Projekte</a>
</p>

> Spotlight hakt bei frisch erstellten Dateien und ignoriert Pinyin-Initialen sowie lokale Dokumentinhalte. Raycast sperrt KI-Funktionen hinter monatliche Abos. Everything läuft nur unter Windows — ohne Dokumentvorschau und ohne lokales RAG.
>
> **Lumen vereint diese Aufgaben in einem nativen Rust-Launcher** (`6.37 MB` Installer unter Windows, MIT `$0`, null Telemetrie). Wer bereits Raycast oder Alfred nutzt, muss nichts deinstallieren: SaaS-Erweiterungen bleiben auf `⌘Space`, während Lumen auf `⌥Space` (oder unter Windows per einzelnem Druck auf die `Win`-Taste) arbeitet.

---

<a id="demo"></a>
## Praxis-Demo

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-quick-switch.gif" width="100%" alt="Echte Bildschirmaufnahme: Öffnen/Speichern-Quick-Switch springt in den Zielordner, ohne den Dateinamen zu überschreiben"><br>
      <sub><b>Öffnen/Speichern-Quick-Switch</b>: Direkt in Chrome, Messengern oder jedem Speichern-Dialog aufrufen, geöffnete Finder-/Explorer-Ordner anheften oder unscharf über die Platte springen — der Dateiname bleibt unangetastet.</sub>
    </td>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-selection-context.gif" width="100%" alt="Echte Bildschirmaufnahme: App-übergreifende Textauswahl, Übersetzung und direktes Ersetzen per Command+Return"><br>
      <sub><b>Textauswahl &amp; direktes Ersetzen</b>: Markierten Text aus nativen Apps, Browsern oder Electron/VS Code übernehmen, mit <code>tr</code> übersetzen und per <code>⌘↵</code> / <code>Ctrl+↵</code> direkt an Ort und Stelle ersetzen.</sub>
    </td>
  </tr>
</table>

---

<a id="quick-start"></a>
## Schnellstart

Lass deinen KI-Agenten Lumen direkt einrichten:

```text
Read https://surfire.github.io/Lumen/SKILL.md and set up Lumen on this machine.
```

Oder manuell installieren (jedes Release enthält `SHA256SUMS.txt` zur Prüfung):

### macOS (`macOS 14 Sonoma+` · Universal `arm64` + `x86_64`)

- **Homebrew Cask (empfohlen)**:
  ```sh
  brew install --cask --no-quarantine surfire/tap/lumen
  ```
- **Direktdownload**: **`Lumen-macos-universal.dmg`** (oder `.zip`) aus den [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) laden und **`Lumen.app`** nach `/Applications` ziehen. *(Hinweis: Ab `v0.12.1+` erscheinen Universal-Binaries mit Apple Silicon primär und via `macos-15-intel` CI verifiziertem Intel-`x86_64`-Support; `v0.12.0` ist `arm64`-only.)*

> **macOS-Gatekeeper-Hinweis (wichtig bei direktem `.dmg`-Download)**  
> Community-Builds besitzen noch keine kostenpflichtige Apple-Developer-ID-Notarisierung. Falls macOS den ersten Start nach dem manuellen Kopieren blockiert, einmal im Terminal ausführen:
> ```sh
> xattr -dr com.apple.quarantine "/Applications/Lumen.app"
> ```
> Damit Bedienungshilfen- und Ordnerberechtigungen über In-App-Updates hinweg erhalten bleiben, kann optional einmalig lokal signiert werden: `sh scripts/setup-local-signing.sh /Applications/Lumen.app`

### Windows (`Windows 10 / 11 x64` · Edge WebView2 Runtime)

- **Installer ohne UAC (`6.37 MB`)**: `Lumen-<version>-win64-setup.exe` — Installation pro Benutzer **ohne Admin- oder UAC-Abfrage**, inklusive ECDSA-P-256-signierter Auto-Updates, optionalem **Einzel-`Win`/`RWin`-Tastenaufruf** (unterdrückt das Startmenü bei sauberem Kurzdruck und erhält `Win+E/D/L/V/Shift+S/Tab`) sowie umschaltbarem **Explorer-`Space`-QuickLook**.
- **Portables Archiv (`6.67 MB`)**: `Lumen-<version>-win64-portable.zip` — entpacken und starten; `portable.flag` speichert Index, Einstellungen und Modelle lokal in `data/` ohne Registry-Einträge.

<details>
<summary>60-Sekunden-Einstieg &amp; wichtigste Tastenkürzel</summary>

| Eingabe in Lumen | Direkte Wirkung |
| :--- | :--- |
| `Q4 plan pdf`, `nf`, `docment`, `report s:>10mb m:week` | Mehrwortsuche, CamelCase-Kürzel, 1-Zeichen-Tippfehlertoleranz, inkrementelles Live-Patching in `0.13–0.29 ms` und `s:` / `m:` / `kind:` / `ext:`-Filter im Sub-Millisekundenbereich |
| `⌘Y` / `Ctrl+Y` oder `Space` | Inline-Vorschau oder skaliertes Schwebefenster (Markdown, Word/RTF, Multi-Sheet-Excel, Code sowie PDFs mit bernsteinfarben hervorgehobenen Trefferseiten; funktioniert auch per `Space` im Windows Explorer) |
| Aufruf im Öffnen-/Speichern-Dialog | **Quick Switch** pinnt aktive Finder-/Explorer-Ordner oder springt per Fuzzy-Suche zum Zielpfad, ohne den Dateinamen zu löschen |
| `ai summarize these files` (`qa`-kompatibel) | Inline-Q&amp;A mit klickbaren `[1] P.12`-PDF-Seitensprüngen; `⌘↵` oder Dateischreib-/Shell-Aktionen wechseln in den persistenten KI-Arbeitsbereich mit Diff-Freigabe |
| Mehrfachauswahl (`⇧↓` / `Ctrl+Click`) → `⇧⌘A` / `Ctrl+Shift+A` | Lokale Dateien oder Ordner direkt aus den Suchtreffern als `@filename`-Kontext an den KI-Assistenten übergeben |
| Text irgendwo markieren → `tr` → `⌘↵` / `Ctrl+↵` | Streaming-Übersetzung mit direktem Ersetzen vor Ort (inklusive `⌘1`–`⌘4`-Schnellaktionen bei leerer Leiste) |
| `ribao` / `sig` / `win 21` / `cb` / `img sailboat` | Dauerhafte Snippets (`{{date}}`, `{{clipboard}}`), orientierungsabhängiges Window-Tiling, private Zwischenablage-Historie und Offline-Bildsuche |

</details>

---

<a id="benchmarks"></a>
## Verifizierte Benchmarks

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/benchmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/benchmark-light.svg">
  <img src="../assets/benchmark-light.svg" width="920" alt="Verifizierte Lumen-Benchmarks: 6.00x schnelleres p95 beim Cold CLI vs. Spotlight mdfind, 0.36 ms macOS / 0.93 ms Windows Engine-Latenz für 500k Dateien innerhalb 70.1 / 42.6 MiB RAM, 0.0% Leerlauf-CPU">
</picture>
</div>

Gemäß [docs/BENCHMARK.md](../BENCHMARK.md) werden **CLI-Messungen und In-Memory-Engine-Zeiten strikt getrennt** ausgewiesen: Ein kalter `lumen query`-Aufruf tritt auf derselben Ebene gegen `mdfind` CLI an (`6.00×` schnelleres p95), während `lumen serve` und `500k` / `1.67M`-Engine-Werte separat dokumentiert sind.

<details>
<summary>Exakte Messwerte &amp; Befehle zur lokalen Reproduktion</summary>

### 1. Gleiche-Ebene CLI vs. macOS Spotlight ([`benchmarks/v0.5.1-spotlight.md`](../../benchmarks/v0.5.1-spotlight.md))
Gemessen auf Apple M5 Max (`128 GiB` RAM, `macOS 27.0.1`, `150` verschachtelte Abfragen über `50` verifizierte Repo-Dateien):

| Engine &amp; Ebene | p50 | p95 | p99 | Max | Hinweis |
| :--- | ---: | ---: | ---: | ---: | :--- |
| **Spotlight (`mdfind` CLI)** | 42.782 ms | 46.508 ms | 50.077 ms | 60.000 ms | OS-Metadaten-CLI-Basis |
| **Lumen (`lumen query` CLI)** | **6.431 ms** | **7.756 ms** | **9.902 ms** | **10.127 ms** | Kaltstart-CLI gleicher Ebene (**6.00× schnelleres p95**) |
| **Lumen (`lumen serve` Daemon)** | **0.013 ms** | **0.031 ms** | **0.057 ms** | **0.078 ms** | Persistenter JSONL-Daemon (`10.59 MiB` RSS, separat) |

### 2. Plattformübergreifende `8gb`-Low-RAM-Matrix ([`benchmarks/v0.9-matrix.md`](../../benchmarks/v0.9-matrix.md))
`500,000` Dateien unter `LUMEN_RAM_TIER_GIB=8` (`128 MiB` `NameSoA`-Limit) bei gleichzeitigen Erstellungen/Umbenennungen/Löschungen (`100%` Top-20-Recall):

| Plattform &amp; CPU | Warm RAM | `name` p50 | `name` p95 / p99 | `pinyin` p50 | Top-20-Recall |
| :--- | ---: | ---: | ---: | ---: | ---: |
| **macOS `arm64`** (M5 Max `8gb`-Profil) | **70.1 MiB** RSS | **0.360 ms** | 0.475 / 0.547 ms | **0.364 ms** | 2,000 / 2,000 (100%) |
| **Windows 11 `x64`** (Ryzen 7 5800X AVX2, `8gb`) | **42.6 MiB** WS | **0.937 ms** | 1.125 / 1.200 ms | **0.933 ms** | 4,000 / 4,000 (100%) |

### 3. Weitere verifizierte Subsystem-Kennzahlen
- **Realer Bestand `1,667,692` Einträge**: Pinyin-Initialen **0.79 ms**, 2-Zeichen-CJK **0.85–0.93 ms**, **144.7 MiB** RAM.
- **Inkrementelles Live-Delta-Patching**: **0.13–0.29 ms** bei Dateiänderungen (`disk_fallbacks == 0`).
- **CJK-Bigram ohne Neuaufbau &amp; SoA-Filter**: **395×–3,399×** schnellere 2-Zeichen-Inhaltssuche; `s:`/`m:`-Filter **0.282–0.423 ms** p50 ohne `stat()`.
- **Quantisierte Hybrid-Vektoren &amp; Leerlauf**: **872 B/Vektor** (`768d` 1-Bit + `i8`, **43.2% weniger RAM** als `f16`, `>= 98%` Top-10-Recall); Leerlauf-CPU von `lumen watch` um **~265×** gesenkt (**`0.0%`** stabil auf beiden Systemen, `IDLEW` `491 → 14`).

```sh
cargo build --release --locked
python3 scripts/benchmark.py --entries 500000 --profile 8gb
```

</details>

---

<a id="architecture-privacy"></a>
## Architektur &amp; vier harte Datenschutzgrenzen

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/architecture-privacy-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/architecture-privacy-light.svg">
  <img src="../assets/architecture-privacy-light.svg" width="920" alt="Gemeinsame Rust-Architektur von Lumen und vier feste Datenschutzgrenzen">
</picture>
</div>

1. **Null Telemetrie &amp; gehashte Häufigkeit**: Keine Analysen, Konten oder Hintergrund-Uploads. Frecency-Werte liegen ausschließlich als unumkehrbare `SHA-256`-Hashes vor — niemals als Klartextpfade. KI-Anfragen verlassen den Rechner nur bei explizitem `tr` / `ai`-Aufruf an einen von dir konfigurierten Endpunkt.
2. **Kein stilles Nachladen aus der Cloud**: Reine Online-Platzhalter in iCloud Drive und OneDrive (`SF_DATALESS` + `O_NOFOLLOW_ANY` unter macOS; `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` unter Windows) werden strikt nur anhand von Metadaten indiziert, ohne Downloads auszulösen.
3. **Passwortfeld-Abbruch &amp; deaktivierte Zwischenablage**: Bei Passwortfeldern sowie 5 Passwortmanager-Markierungen bricht Lumen vor jedem Zugriff hart ab. Die Zwischenablage-Historie ist auf beiden OS **standardmäßig aus**, überspringt RDP-Brücken (`rdpclip.exe`, Microsoft Remote Desktop) und trennt die 60-Sekunden-Schnellübernahme sauber vom Datenträger.
4. **Minimale Rechte &amp; signierte Updates**: Suche, Vorschau, Snippets, Wörterbuch und Währungsumrechnung benötigen keine Bedienungshilfen. Auto-Updates prüfen `ECDSA P-256 + SHA-256` mit Rollback-Schutz, und ab `v0.12.1+` entfernt ein **Ein-Klick-Diagnoseexport** automatisch Benutzernamen, Token, Suchbegriffe und Dateipfade.

---

<a id="workflows"></a>
## Zentrale Workflows

- **01 · Plattenweite Rust-Suche &amp; Universalvorschau**: Das gemeinsame `crates/lumen-domain` verschmilzt Dateinamen, Pinyin, CamelCase-Kürzel, 1-Zeichen-Tippfehler, `content_cjk_bigram` und semantische Vektoren per RRF, ohne dass Ordnernamen exakte Inhaltstreffer verdrängen. `⌘Y` / `Ctrl+Y` oder `Space` öffnen Markdown, Word/RTF, Excel mit mehreren Blättern, Code und PDFs mit markierten Trefferseiten.
- **02 · Öffnen/Speichern-Quick-Switch &amp; `Tab`-Navigation**: Aktive Finder-/Explorer-Ordner im Speichern-Dialog anheften oder plattenweit anspringen, während der Dateiname erhalten bleibt. Mit `Tab` lassen sich Unterordner (auch mit Leerzeichen) durchsuchen; `⌘K` / `Ctrl+K` bietet KI-Tool-Übergabe, Terminal, Dateikopie und `Ctrl+Shift+Enter` (Als Administrator ausführen).
- **03 · Doppeltipp-Modifikatortaste, Einzel-`Win` &amp; freie Kürzel (`v0.13.0`)**: Die gemeinsame Rust-Zustandsmaschine `DoubleTapState` ermöglicht Doppeltipp-Wecken auf macOS (`Ctrl`/`Option`/`Shift`/`Cmd`) und Windows (`Ctrl`/`Alt`/`Shift`/`Win`) plus Einzel-`Win`/`RWin` sowie frei belegbare Panel-Aktionen mit Live-Konflikterkennung.
- **04 · Auswahl-Übergabe, Snippets &amp; erweiterte Zwischenablage (`v0.13.0`)**: Text oder bis zu 32 Dateien erfassen und per `tr` + `⌘↵`/`Ctrl+↵` direkt ersetzen; dauerhafte Bausteine (`{{date}}`/`{{clipboard}}`). Die Zwischenablage (`#87` / PR `#98`) bietet eigenen Hotkey ohne Präfix, exakten `image`/`图片`-Filter, `Shift`/`⌘`/`Ctrl`- &amp; nummerierte Mehrfachauswahl, Inline-Bearbeitung &amp; Zusammenführen, Rich-Paste (RTFD/`CF_HTML`), `⌘/Ctrl+↵` Einfügen &amp; Zurück, Löschbestätigung sowie Alter×Typ-Bereinigung.
- **05 · Personal Agent 2.0, parallele Sessions &amp; Opt-in-LAN-HTTP (`v0.13.0`)**: `ai`/`qa`-Antworten mit klickbarem `[1] file.pdf · P.12`-Sprung und Diff-Freigabekarten (inkl. Backup). Windows unterstützt jetzt **parallele Agent-Sitzungen** wie macOS. Kompatibel mit **Gemma 2**, lokalem **oMLX/Ollama**, **Opt-in-LAN-/Privatnetz-HTTP** (Standard: Loopback, `#93`), `MEMORY.md`, `SKILL.md` und reinem Rust-MCP.
- **06 · Akku-orientiertes Schema v6, Import &amp; 8 Sprachen (`v0.13.0`)**: `PowerPolicy` + E-core/EcoQoS pausiert rechenintensive Vektor-/Bildindizierung im Akkubetrieb; Schema v6 (`content_fts` extern, `scope_policy_v7`) eliminiert doppelte Textspeicherung und liefert O(1)-Abdeckung. Vorschau-Import aus Alfred/Raycast, `win 21`-Tiling, Offline-Kurse und 8 UI-Sprachen.

---

<a id="comparison"></a>
## Ehrlicher Vergleich

| Merkmal | **Lumen** | Spotlight | Raycast | Alfred | Everything (Win) |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **Plattform** | **macOS 14+ &amp; Win 10/11** | nur macOS | macOS + Win (Beta/Bezahlt) | nur macOS | nur Windows |
| **Lizenz &amp; Preis** | **MIT · dauerhaft $0** | OS-Bestandteil | Basis frei / Pro &amp; KI Abo | Powerpack bezahlt | Freeware (Closed) |
| **Tempo &amp; RAM** | **0.36–0.93 ms** (`42.6–70.1 MiB` @ 500k) | oft träge bei neuen Dateien/CJK | Spotlight-/Basis-Index | Spotlight-gestützt | **Sub-ms NTFS MFT** |
| **Öffnen/Speichern-Quick-Switch** | **Integriert** | Nein | Nein | Nein | Nur über Listary o. ä. |
| **Lokale Offline-/LAN-KI &amp; PDF-RAG** | **Integriert (Gemma 2 / Ollama / LAN)** | System-/Cloud-gebunden | Abo oder BYOK | Nur per Workflows | Nein |
| **Rich-Mehrfachauswahl-Zwischenablage** | **Integriert (Opt-in · RTFD/`CF_HTML`)** | Nein | Basis / Pro-Verlauf | Powerpack bezahlt | Nein |
| **Explorer-`Space`-QuickLook** | **Integriert (Windows)** | nur macOS Finder | Nein | Nein | Externes QuickLook nötig |
| **500+ SaaS-Erweiterungen** | **Nein** (MCP &amp; Quicklinks) | Nein | **Marktführend** | **Umfangreiche Workflows** | Nein |

**Kompromisse &amp; wann du bei deinem Tool bleiben solltest:**
- **Hunderte SaaS-Plugins (Linear, Jira, Figma, Notion)**: Lass Raycast oder Alfred einfach auf `⌘Space` und lege Lumen für Suche, Quick Switch und lokales RAG auf `⌥Space`.
- **macOS-Signierung**: Community-Builds sind ad-hoc signiert, nicht notarisiert (`--no-quarantine` oder einmaliges `xattr` nötig).
- **Linux-Host**: Noch nicht unterstützt (nur `macOS 14+` und `Windows 10/11 x64`).

---

<a id="also-from-surfire"></a>
## Weitere Projekte von Surfire

- **[Surfire/Vela](https://github.com/Surfire/Vela)** — Open-Source-Lösung (AGPL-3.0 + MIT Protocol) für ein unterbrechungsfreies 120-Hz-Zweitdisplay ohne Hauptbildschirm-Verdunkelung und Zero-VPN-Remote-Desktop über **macOS, Windows &amp; Android** (inklusive nativem Desktop Viewer), mit adaptiven HiDPI-Virtual-Displays, Unicode-IME-Bridge, biometrischem Entsperren sowie QUIC/`iroh`-P2P und USB-C.

---

## Aus dem Quellcode bauen &amp; Dokumentation

<details>
<summary>Build-Befehle, Prüfungen &amp; Dokumentationsindex öffnen</summary>

```sh
# macOS (Rust + Swift 5.10+ / Xcode Command Line Tools)
scripts/build-app.sh
open target/Lumen.app

# Windows (PowerShell + Rust + WebView2)
cargo test --manifest-path windows/Cargo.toml --locked
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-win-installer.ps1
```

- **Dokumentation**: [Architektur](../ARCHITECTURE.md) · [Benchmark-Protokoll](../BENCHMARK.md) · [Kompatibilität](../COMPATIBILITY.md) · [Offline Gemma 2](../offline-gemma.md) · [Multimodale Bildsuche](../offline-image-search.md) · [Upgrade &amp; Rollback](../UPGRADING.md) · [Changelog](../../CHANGELOG.md) · [Wiki](https://github.com/Surfire/Lumen/wiki)

</details>

## Star History

<a href="https://www.star-history.com/#Surfire/Lumen&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
 </picture>
</a>

## Lizenz &amp; Markenhinweis

- **Quellcode**: Veröffentlicht unter der [MIT-Lizenz](../../LICENSE). Unabhängig entwickelt mit Inspiration durch Tinycast, Oil Find, DigUp und Luminator Index.
- **Name &amp; offizielles Symbol**: Der Name Lumen und das offizielle Origami-Hirsch-Logo sind vorbehaltene Marken von Surfire. Die MIT-Lizenz gewährt keine Markenrechte. Forks dürfen keine offizielle Herkunft oder Empfehlung suggerieren. (Zu den offiziellen Ressourcen gehören `app/Assets/`, `windows/assets/` und `assets/readme/lumen-logo.png`.)
