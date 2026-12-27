<p align="center">
  <img src="../../assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>Recherche disque à la milliseconde, Quick Switch Ouvrir/Enregistrer et IA locale hors ligne (<code>macOS 14+</code> · <code>Windows 10/11</code>, MIT).</strong><br>
  <strong>0.79 ms</strong> sur 1.67M fichiers · <strong>70.1 MiB</strong> de RAM sur macOS / <strong>42.6 MiB</strong> sur Windows · <strong>$0</strong> à vie, zéro Electron.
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
  <a href="https://surfire.github.io/Lumen/"><strong>Site web</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/wiki"><strong>Documentation Wiki</strong></a> &nbsp;·&nbsp;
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
    <a href="README.de.md">Deutsch</a> ·
    <b>Français</b> ·
    <a href="README.es.md">Español</a> ·
    <a href="README.pt-BR.md">Português</a>
  </sub>
</p>

<p align="center">
  <a href="#demo">Démo 20s</a> ·
  <a href="#quick-start">Démarrage rapide</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#architecture-privacy">Architecture &amp; Confidentialité</a> ·
  <a href="#workflows">Flux de travail</a> ·
  <a href="#comparison">Comparatif honnête</a> ·
  <a href="#also-from-surfire">Aussi chez Surfire</a>
</p>

> Spotlight patine sur les fichiers tout juste créés et ignore le pinyin comme le contenu local de vos documents. Raycast enferme l'IA derrière des abonnements mensuels. Everything reste limité à Windows, sans aperçu ni RAG hors ligne.
>
> **Lumen réunit tout cela dans un lanceur Rust natif** (installeur Windows de `6.37 MB`, licence MIT à `$0`, zéro télémétrie). Vous utilisez déjà Raycast ou Alfred ? Gardez-les sur `⌘Space` pour leurs extensions SaaS et placez Lumen sur `⌥Space` — ou sur la touche `Win` seule sous Windows.

---

<a id="demo"></a>
## Démonstration réelle

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-quick-switch.gif" width="100%" alt="Capture réelle : Quick Switch dans une fenêtre Ouvrir/Enregistrer sans modifier le nom du fichier"><br>
      <sub><b>Quick Switch (Ouvrir/Enregistrer)</b> : Invoquez Lumen dans Chrome, votre messagerie ou tout panneau Enregistrer pour épingler les dossiers Finder/Explorateur ouverts ou sauter par recherche floue — votre nom de fichier reste intact.</sub>
    </td>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-selection-context.gif" width="100%" alt="Capture réelle : traduction de texte sélectionné et remplacement sur place par Command+Return"><br>
      <sub><b>Capture de sélection &amp; remplacement sur place</b> : Récupère le texte sélectionné dans les apps natives, navigateurs ou Electron/VS Code, traduit via <code>tr</code> puis remplace sur place avec <code>⌘↵</code> / <code>Ctrl+↵</code>.</sub>
    </td>
  </tr>
</table>

---

<a id="quick-start"></a>
## Démarrage rapide

Confiez l'installation directement à votre agent IA :

```text
Read https://surfire.github.io/Lumen/SKILL.md and set up Lumen on this machine.
```

Ou installez manuellement (chaque version fournit `SHA256SUMS.txt` pour vérification) :

### macOS (`macOS 14 Sonoma+` · Universel `arm64` + `x86_64`)

- **Homebrew Cask (recommandé)** :
  ```sh
  brew install --cask --no-quarantine surfire/tap/lumen
  ```
- **Téléchargement direct** : Récupérez **`Lumen-macos-universal.dmg`** (ou `.zip`) depuis [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) et glissez **`Lumen.app`** dans `/Applications`. *(Note : `v0.12.1+` livre des binaires universels avec prise en charge principale Apple Silicon et support Intel `x86_64` testé sur CI `macos-15-intel` ; `v0.12.0` est `arm64` uniquement.)*

> **Correctif macOS Gatekeeper (important pour les `.dmg` directs)**  
> Les builds communautaires ne disposent pas encore de notarisation Apple Developer ID payante ; macOS peut donc bloquer le premier lancement après glisser-déposer. Exécutez une seule fois dans le Terminal :
> ```sh
> xattr -dr com.apple.quarantine "/Applications/Lumen.app"
> ```
> Pour conserver durablement les autorisations d'Accessibilité et de dossiers lors des mises à jour internes, vous pouvez signer une fois localement : `sh scripts/setup-local-signing.sh /Applications/Lumen.app`

### Windows (`Windows 10 / 11 x64` · Edge WebView2 Runtime)

- **Installeur par utilisateur sans UAC (`6.37 MB`)** : `Lumen-<version>-win64-setup.exe` — s'installe **sans invite administrateur / UAC**, avec mises à jour automatiques vérifiées par ECDSA P-256, réveil optionnel par **touche `Win` / `RWin` seule** (masque le menu Démarrer sur appui court tout en préservant `Win+E/D/L/V/Shift+S/Tab`) et **QuickLook par `Space` dans l'Explorateur**.
- **Archive portable (`6.67 MB`)** : `Lumen-<version>-win64-portable.zip` — décompressez et lancez ; `portable.flag` conserve index, réglages et modèles dans `data/` sans toucher au registre.

<details>
<summary>Prise en main en 60 secondes &amp; raccourcis essentiels</summary>

| Essayez dans Lumen | Ce qui se passe |
| :--- | :--- |
| `Q4 plan pdf`, `nf`, `docment`, `report s:>10mb m:week` | Mots-clés multiples, initiales camelCase, tolérance de frappe à 1 caractère, correctifs d'index en `0.13–0.29 ms` et filtres `s:` / `m:` / `kind:` / `ext:` sous la milliseconde |
| `⌘Y` / `Ctrl+Y` ou `Space` | Aperçu intégré ou fenêtre flottante proportionnée (Markdown, Word/RTF, Excel multi-onglets, code et PDF avec pages correspondantes surlignées ; aussi déclenché par `Space` dans l'Explorateur Windows) |
| Appel dans une boîte Ouvrir / Enregistrer | **Quick Switch** épingle les fenêtres Finder / Explorateur ouvertes ou saute vers un dossier sans effacer le nom du fichier à enregistrer |
| `ai summarize these files` (compatible `qa`) | Réponses en ligne avec renvois cliquables `[1] P.12` vers la page PDF ; `⌘↵` ou toute écriture/commande bascule vers la fenêtre IA avec validation par diff |
| Sélection multiple (`⇧↓` / `Ctrl+Click`) → `⇧⌘A` / `Ctrl+Shift+A` | Sélectionnez plusieurs fichiers ou dossiers locaux et envoyez-les directement à l'assistant IA en contexte `@filename` |
| Sélectionner du texte → `tr` → `⌘↵` / `Ctrl+↵` | Traduction en streaming et remplacement sur place (avec raccourcis rapides `⌘1`–`⌘4` lorsque la barre est vide) |
| `ribao` / `sig` / `win 21` / `cb` / `img sailboat` | Extraits permanents (`{{date}}`, `{{clipboard}}`), pavage adaptatif des fenêtres, historique privé du presse-papiers et recherche d'images hors ligne |

</details>

---

<a id="benchmarks"></a>
## Benchmarks vérifiés

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/benchmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/benchmark-light.svg">
  <img src="../assets/benchmark-light.svg" width="920" alt="Benchmarks vérifiés de Lumen : CLI à froid 6.00x plus rapide en p95 que Spotlight mdfind, latence moteur 0.36 ms macOS / 0.93 ms Windows sur 500k fichiers dans 70.1 / 42.6 MiB de RAM, CPU au repos 0.0%">
</picture>
</div>

Conformément à [docs/BENCHMARK.md](../BENCHMARK.md), **les mesures CLI et les mesures du moteur en mémoire sont strictement séparées** : `lumen query` à froid affronte `mdfind` CLI au même niveau (`6.00×` plus rapide en p95), tandis que le démon `lumen serve` et les chiffres `500k` / `1.67M` sont rapportés sur leur propre couche.

<details>
<summary>Afficher les chiffres exacts &amp; commandes de reproduction locale</summary>

### 1. CLI à niveau égal vs. macOS Spotlight ([`benchmarks/v0.5.1-spotlight.md`](../../benchmarks/v0.5.1-spotlight.md))
Mesuré sur Apple M5 Max (`128 GiB` de RAM, `macOS 27.0.1`, `150` requêtes entrelacées sur `50` fichiers vérifiés du dépôt public) :

| Moteur &amp; Couche | p50 | p95 | p99 | Max | Notes |
| :--- | ---: | ---: | ---: | ---: | :--- |
| **Spotlight (`mdfind` CLI)** | 42.782 ms | 46.508 ms | 50.077 ms | 60.000 ms | Référence CLI métadonnées OS |
| **Lumen (`lumen query` CLI)** | **6.431 ms** | **7.756 ms** | **9.902 ms** | **10.127 ms** | CLI à froid même niveau (**6.00× plus rapide p95**) |
| **Lumen (`lumen serve` daemon)** | **0.013 ms** | **0.031 ms** | **0.057 ms** | **0.078 ms** | Démon JSONL persistant (`10.59 MiB` RSS, rapporté séparément) |

### 2. Matrice multi-OS `8gb` basse RAM ([`benchmarks/v0.9-matrix.md`](../../benchmarks/v0.9-matrix.md))
`500,000` fichiers sous `LUMEN_RAM_TIER_GIB=8` (plafond `NameSoA` à `128 MiB`) avec créations/renommages/suppressions simultanés (`100%` de rappel Top-20) :

| Plateforme &amp; CPU | RAM à chaud | `name` p50 | `name` p95 / p99 | `pinyin` p50 | Rappel Top-20 |
| :--- | ---: | ---: | ---: | ---: | ---: |
| **macOS `arm64`** (M5 Max profil `8gb`) | **70.1 MiB** RSS | **0.360 ms** | 0.475 / 0.547 ms | **0.364 ms** | 2,000 / 2,000 (100%) |
| **Windows 11 `x64`** (Ryzen 7 5800X AVX2, `8gb`) | **42.6 MiB** WS | **0.937 ms** | 1.125 / 1.200 ms | **0.933 ms** | 4,000 / 4,000 (100%) |

### 3. Autres métriques vérifiées des sous-systèmes
- **Disque réel `1,667,692` éléments** : initiales pinyin **0.79 ms**, chinois 2 caractères **0.85–0.93 ms**, **144.7 MiB** RAM.
- **Patch delta incrémental en direct** : **0.13–0.29 ms** sur ajouts/renommages/suppressions (`disk_fallbacks == 0`).
- **Bigram CJK sans réindexation &amp; filtres SoA** : requêtes CJK 2 caractères **395×–3,399×** plus rapides ; filtres `s:`/`m:` en **0.282–0.423 ms** p50 sans `stat()`.
- **Vecteurs hybrides quantifiés &amp; repos** : **872 B/vecteur** (`768d` 1-bit + `i8`, **43.2% de RAM en moins** vs `f16`, rappel Top-10 `>= 98%`) ; CPU au repos de `lumen watch` réduit de **~265×** (**`0.0%`** constant sur les deux OS, `IDLEW` `491 → 14`).

```sh
cargo build --release --locked
python3 scripts/benchmark.py --entries 500000 --profile 8gb
```

</details>

---

<a id="architecture-privacy"></a>
## Architecture &amp; quatre frontières strictes de confidentialité

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/architecture-privacy-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/architecture-privacy-light.svg">
  <img src="../assets/architecture-privacy-light.svg" width="920" alt="Architecture Rust partagée de Lumen et quatre limites de confidentialité">
</picture>
</div>

1. **Zéro télémétrie &amp; affinité hachée** : Aucun suivi analytique, compte ou envoi en arrière-plan. La fréquence d'utilisation est stockée sous forme de hachages `SHA-256` irréversibles — jamais en chemins en clair. Les requêtes IA ne sortent de la machine que lorsque vous validez explicitement `tr` / `ai` vers votre point d'accès configuré.
2. **Zéro téléchargement cloud silencieux** : Les fichiers uniquement en ligne dans iCloud Drive et OneDrive (`SF_DATALESS` + `O_NOFOLLOW_ANY` sur macOS ; `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` sur Windows) ne sont indexés que par leurs métadonnées, sans jamais déclencher de rapatriement.
3. **Garde-fous mots de passe &amp; presse-papiers** : Les champs mot de passe actifs et 5 marqueurs de gestionnaires de mots de passe provoquent un arrêt immédiat avant toute lecture. L'historique du presse-papiers est **désactivé par défaut** sur les deux OS, ignore les ponts Bureau à distance (`rdpclip.exe`, Microsoft Remote Desktop) et sépare la capture éphémère de 60 s du stockage disque.
4. **Permissions minimales &amp; mises à jour signées** : Recherche, aperçus, extraits, dictionnaire et conversions de devises fonctionnent sans Accessibilité. Les mises à jour vérifient les enveloppes `ECDSA P-256 + SHA-256` contre tout rollback, et `v0.12.1+` ajoute un **export de diagnostic anonymisé en un clic** (supprimant noms d'utilisateur, jetons, requêtes et chemins).

---

<a id="workflows"></a>
## Flux de travail clés

- **01 · Recherche Rust globale &amp; aperçus universels** : `crates/lumen-domain` fusionne nom de fichier, pinyin, acronymes camelCase, fautes de frappe (1 car.), `content_cjk_bigram` et vecteurs sémantiques par RRF sans laisser les noms de dossiers éclipser une correspondance exacte de contenu. Affichez Markdown, Word/RTF, Excel multi-feuilles, code et PDF surlignés via `⌘Y` / `Ctrl+Y` ou `Space`.
- **02 · Quick Switch Ouvrir/Enregistrer &amp; navigation `Tab`** : Épinglez les dossiers Finder/Explorateur ouverts ou sautez sur le disque depuis n'importe quelle boîte Enregistrer tout en gardant le nom de fichier intact. Appuyez sur `Tab` sur un dossier pour naviguer dans l'arborescence, ou `⌘K` / `Ctrl+K` pour ouvrir dans un outil IA, un Terminal, copier le fichier ou lancer en administrateur (`Ctrl+Shift+Enter`).
- **03 · Double-appui modificateur, touche `Win` &amp; raccourcis personnalisables (`v0.13.0`)** : La machine d'état Rust `DoubleTapState` active le double-appui sur macOS (`Ctrl`/`Option`/`Shift`/`Cmd`) et Windows (`Ctrl`/`Alt`/`Shift`/`Win`), plus l'appui simple `Win`/`RWin`, avec détection en direct des conflits système.
- **04 · Sélection inter-apps, extraits &amp; presse-papiers enrichi (`v0.13.0`)** : Capturez du texte ou jusqu'à 32 fichiers (`tr` + `⌘↵`/`Ctrl+↵` pour remplacer) et vos modèles (`{{date}}`/`{{clipboard}}`). L'historique enrichi (`#87` / PR `#98`) ajoute raccourci dédié sans préfixe, filtre exact `image`/`图片`, multi-sélection `Shift`/`⌘`/`Ctrl` et numérotée, édition/fusion en ligne, collage riche mixte texte+image (RTFD/`CF_HTML`), `⌘/Ctrl+↵` coller-et-revenir, confirmation de suppression et nettoyage par âge×type.
- **05 · Personal Agent 2.0, sessions parallèles &amp; HTTP LAN opt-in (`v0.13.0`)** : Réponses `ai`/`qa` avec liens cliquables `[1] file.pdf · P.12` et cartes de diff (sauvegarde auto). Windows gère désormais les **sessions Agent parallèles** comme macOS. Compatible **Gemma 2**, **oMLX/Ollama**, **HTTP LAN/privé opt-in** (loopback par défaut, `#93`), `MEMORY.md`, `SKILL.md` et MCP pur Rust.
- **06 · Schema v6 batterie, migration &amp; 8 langues (`v0.13.0`)** : `PowerPolicy` + E-core/EcoQoS diffère l'indexation lourde sur batterie ; Schema v6 (`content_fts` externe, `scope_policy_v7`) supprime le stockage dupliqué avec couverture O(1). Import Alfred/Raycast sans secrets, `win 21`, devises hors ligne et 8 langues natives.

---

<a id="comparison"></a>
## Comparatif honnête

| Capacité | **Lumen** | Spotlight | Raycast | Alfred | Everything (Win) |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **Plateforme** | **macOS 14+ &amp; Win 10/11** | macOS uniquement | macOS + Win (bêta/payant) | macOS uniquement | Windows uniquement |
| **Licence &amp; Coût** | **MIT · $0 à vie** | Intégré à l'OS | Base gratuite / Pro &amp; IA payants | Powerpack payant | Freeware (fermé) |
| **Vitesse &amp; RAM** | **0.36–0.93 ms** (`42.6–70.1 MiB` @ 500k) | Souvent lent sur fichiers neufs/CJK | Index Spotlight/basique | Basé sur Spotlight | **NTFS MFT sous la ms** |
| **Quick Switch Ouvrir/Enregistrer** | **Intégré** | Non | Non | Non | Via Listary / tiers |
| **IA locale / LAN hors ligne &amp; RAG PDF** | **Intégré (Gemma 2 / Ollama / LAN)** | Lié OS/Cloud | Abonnement payant ou BYOK | Workflows uniquement | Non |
| **Presse-papiers multi-sélection riche** | **Intégré (Opt-in · RTFD/`CF_HTML`)** | Non | Historique base / Pro | Powerpack payant | Non |
| **QuickLook `Space` Explorateur** | **Intégré (Windows)** | macOS Finder uniquement | Non | Non | QuickLook externe requis |
| **500+ extensions SaaS** | **Non** (MCP &amp; Quicklinks) | Non | **Référence du marché** | **Riches workflows** | Non |

**Compromis &amp; quand choisir un autre outil :**
- **Si votre quotidien dépend de centaines d'extensions SaaS** (Linear, Jira, Figma, Notion) : gardez Raycast ou Alfred sur `⌘Space` et assignez Lumen à `⌥Space`.
- **Signature macOS** : Les builds communautaires sont signés ad-hoc plutôt que notarisés Apple (`--no-quarantine` ou `xattr` requis une fois).
- **Hôte Linux** : Pas encore pris en charge (`macOS 14+` et `Windows 10/11 x64` uniquement).

---

<a id="also-from-surfire"></a>
## Aussi chez Surfire

- **[Surfire/Vela](https://github.com/Surfire/Vela)** — Logiciel open source (AGPL-3.0 + MIT Protocol) d'écran secondaire natif 120 Hz sans mise au noir de l'écran principal et de bureau à distance sans VPN sur **macOS, Windows et Android** (avec Desktop Viewer natif), incluant affichages virtuels HiDPI adaptatifs, pont Unicode pour méthodes de saisie chinoises, déverrouillage biométrique et transport QUIC/`iroh` P2P + USB-C.

---

## Compiler depuis les sources &amp; Documentation

<details>
<summary>Commandes de build, vérifications &amp; index documentaire</summary>

```sh
# macOS (Rust + Swift 5.10+ / Xcode Command Line Tools)
scripts/build-app.sh
open target/Lumen.app

# Windows (PowerShell + Rust + WebView2)
cargo test --manifest-path windows/Cargo.toml --locked
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-win-installer.ps1
```

- **Documentation** : [Architecture](../ARCHITECTURE.md) · [Protocole Benchmark](../BENCHMARK.md) · [Compatibilité](../COMPATIBILITY.md) · [Gemma 2 hors ligne](../offline-gemma.md) · [Recherche d'images multimodale](../offline-image-search.md) · [Mise à niveau &amp; Rollback](../UPGRADING.md) · [Changelog](../../CHANGELOG.md) · [Wiki](https://github.com/Surfire/Lumen/wiki)

</details>

## Star History

<a href="https://www.star-history.com/#Surfire/Lumen&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
 </picture>
</a>

## Licence &amp; Avis sur la marque

- **Code source** : Publié sous licence [MIT](../../LICENSE). Conçu indépendamment en s'inspirant de Tinycast, Oil Find, DigUp et Luminator Index.
- **Nom &amp; icône officielle** : Le nom Lumen et le logo officiel du cerf en origami sont des marques réservées de Surfire. La licence MIT n'accorde aucun droit de marque. Les forks ne doivent pas suggérer une origine ou une approbation officielle. (Les ressources officielles incluent `app/Assets/`, `windows/assets/` et `assets/readme/lumen-logo.png`.)
