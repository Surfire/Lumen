<p align="center">
  <img src="../../assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>ミリ秒単位の全ディスク高速検索、保存ダイアログの瞬時切替、完全オフラインローカル AI（<code>macOS 14+</code> · <code>Windows 10/11</code>、MIT）。</strong><br>
  1.67M ファイルで <strong>0.79 ms</strong> · メモリ使用量 macOS <strong>70.1 MiB</strong> / Windows <strong>42.6 MiB</strong> · ずっと <strong>$0</strong>、Electron 非使用。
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
  <a href="https://surfire.github.io/Lumen/"><strong>公式サイト</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/wiki"><strong>Wiki ドキュメント</strong></a> &nbsp;·&nbsp;
  <a href="../../SKILL.md"><strong>SKILL.md</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/releases"><strong>Releases</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/discussions"><strong>Discussions</strong></a>
</p>

<p align="center">
  <sub>
    <a href="../../README.md">English</a> ·
    <a href="README.zh-CN.md">简体中文</a> ·
    <a href="README.zh-TW.md">繁體中文</a> ·
    <b>日本語</b> ·
    <a href="README.ko.md">한국어</a> ·
    <a href="README.de.md">Deutsch</a> ·
    <a href="README.fr.md">Français</a> ·
    <a href="README.es.md">Español</a> ·
    <a href="README.pt-BR.md">Português</a>
  </sub>
</p>

<p align="center">
  <a href="#demo">20秒デモ</a> ·
  <a href="#quick-start">クイックスタート</a> ·
  <a href="#benchmarks">実測ベンチマーク</a> ·
  <a href="#architecture-privacy">設計とプライバシー</a> ·
  <a href="#workflows">主要ワークフロー</a> ·
  <a href="#comparison">率直な比較</a> ·
  <a href="#also-from-surfire">Surfire の関連プロジェクト</a>
</p>

> Spotlight は新しく作ったファイルを見落とすことがあり、ピンイン略称やドキュメント本文の中身までは拾えません。Raycast は AI 機能を月額サブスクリプションの壁の向こうに置いています。Everything は Windows 専用で、ファイルプレビューもローカル RAG もありません。
>
> **Lumen はそれらを 1 つのネイティブ Rust ランチャーに統合しました**（Windows 版インストーラーはわずか `6.37 MB`、MIT `$0`、テレメトリなし）。すでに Raycast や Alfred をお使いならアンインストール不要です。SaaS プラグイン用に `⌘Space` に残したまま、Lumen を `⌥Space`（Windows では単一 `Win` キーも可）に割り当てて併用できます。

---

<a id="demo"></a>
## 実機デモ

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-quick-switch.gif" width="100%" alt="実機キャプチャ：開く/保存ダイアログで Quick Switch を使い、ファイル名を維持したままフォルダへジャンプ"><br>
      <sub><b>開く／保存ダイアログ Quick Switch</b>：Chrome やチャット、各種「保存」シートから呼び出し、開いている Finder/エクスプローラーのパスや任意のフォルダへ瞬時に移動。入力済みの保存ファイル名はそのまま保持されます。</sub>
    </td>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-selection-context.gif" width="100%" alt="実機キャプチャ：アプリ横断の選択テキスト翻訳と Command+Return によるインプレース置換"><br>
      <sub><b>選択テキスト連携とインプレース置換</b>：ネイティブアプリ、ブラウザ、Electron/VS Code 上の選択文字列を取得し、<code>tr</code> で翻訳して <code>⌘↵</code> / <code>Ctrl+↵</code> でそのまま置き換えられます。</sub>
    </td>
  </tr>
</table>

---

<a id="quick-start"></a>
## クイックスタート

お使いの AI エージェントにそのままセットアップを任せることもできます：

```text
Read https://surfire.github.io/Lumen/SKILL.md and set up Lumen on this machine.
```

手動でインストールする場合（すべてのリリースに検証用 `SHA256SUMS.txt` が同梱されています）：

### macOS（`macOS 14 Sonoma+` · Universal `arm64` + `x86_64`）

- **Homebrew Cask（推奨）**：
  ```sh
  brew install --cask --no-quarantine surfire/tap/lumen
  ```
- **直接ダウンロード**：[GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) から **`Lumen-macos-universal.dmg`**（または `.zip`）を取得し、**`Lumen.app`** を `/Applications` にドラッグします。（`v0.12.1+` は Apple Silicon を主力としつつ `macos-15-intel` CI 検証済みの Universal バイナリを提供、`v0.12.0` は `arm64` のみです。）

> **macOS Gatekeeper 対策（`.dmg` 直接ダウンロード時は重要）**  
> コミュニティビルドには有償の Apple Developer ID 公証がまだ付いていないため、手動ドラッグ後の初回起動がブロックされる場合があります。ターミナルで一度だけ以下を実行してください：
> ```sh
> xattr -dr com.apple.quarantine "/Applications/Lumen.app"
> ```
> アプリ内自動アップデート後もアクセシビリティやフォルダ権限を永続化したい場合は、ローカル署名スクリプトを一度実行できます：`sh scripts/setup-local-signing.sh /Applications/Lumen.app`

### Windows（`Windows 10 / 11 x64` · Edge WebView2 Runtime）

- **管理者権限不要インストーラー（`6.37 MB`）**：`Lumen-<version>-win64-setup.exe` —— **UAC プロンプトなし**でユーザー単位インストール可能。ECDSA P-256 署名検証付き自動アップデート、オプションの **単一 `Win` / `RWin` キー起動**（スタートメニューを出さずに起動し、`Win+E/D/L/V/Shift+S/Tab` はそのまま維持）、切り替え可能な **エクスプローラー `Space` クイックルック**に対応。
- **ポータブル版（`6.67 MB`）**：`Lumen-<version>-win64-portable.zip` —— 解凍するだけで起動し、`portable.flag` によりインデックス・設定・モデルをローカル `data/` に保持（レジストリ書き込みゼロ）。

<details>
<summary>初回 60 秒クイックツアー＆主要ショートカット</summary>

| Lumen で試してみる操作 | 実行される動作 |
| :--- | :--- |
| `Q4 plan pdf`、`nf`、`docment`、`report s:>10mb m:week` | 複数キーワード、キャメルケース略称、1 文字タイプミス許容、`0.13–0.29 ms` のリアルタイム差分更新、サブミリ秒の `s:` / `m:` / `kind:` / `ext:` フィルタ |
| `⌘Y` / `Ctrl+Y` または `Space` | インラインプレビューまたはアスペクト比自動調整のフローティング表示（Markdown、Word/RTF、複数シートの Excel、コード、一致ページをハイライト表示する PDF。Windows エクスプローラーでも `Space` で起動） |
| 開く / 保存ダイアログ内で呼び出す | **Quick Switch** が開いている Finder / エクスプローラーのフォルダをピン留めし、保存ファイル名を上書きせずに別ディレクトリへジャンプ |
| `ai summarize these files`（`qa` 互換） | `[1] P.12` で PDF 該当ページへ直接ジャンプできるインライン Q&amp;A。`⌘↵` やファイル変更・シェル実行を伴う場合は承認用 Diff カードへ昇格 |
| 検索結果を複数選択（`⇧↓` / `Ctrl+Click`）→ `⇧⌘A` / `Ctrl+Shift+A` | 検索結果から複数のローカルファイルやフォルダを直接選び、`@filename` コンテキストとして AI アシスタントへ送信 |
| どこでもテキストを選択 → `tr` → `⌘↵` / `Ctrl+↵` | ストリーミング翻訳して編集中の文字列をインプレース置換（空欄時の一発アクション `⌘1`–`⌘4` にも対応） |
| `ribao` / `sig` / `win 21` / `cb` / `img sailboat` | 永続スニペット（`{{date}}`、`{{clipboard}}`）、画面向き連動ウィンドウ分割、プライベートクリップボード履歴、オフライン画像検索 |

</details>

---

<a id="benchmarks"></a>
## 実測ベンチマーク

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/benchmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/benchmark-light.svg">
  <img src="../assets/benchmark-light.svg" width="920" alt="Lumen 実測ベンチマーク：同レイヤー Cold CLI で Spotlight mdfind 比 p95 6.00 倍高速、50 万ファイル 8GB 枠で macOS 70.1 MiB (0.36 ms) / Windows 42.6 MiB (0.93 ms)、定常アイドル CPU 0.0%">
</picture>
</div>

[docs/BENCHMARK.md](../BENCHMARK.md) に従い、**CLI 実行時間と常駐インメモリエンジンの計測は厳密に分離**しています。コールド起動 `lumen query` は同レイヤーの `mdfind` CLI と直接比較し（p95 で `6.00×` 高速）、常駐 `lumen serve` と `500k` / `1.67M` エンジン数値は別レイヤーとして報告しています。

<details>
<summary>詳細な実測値とローカル再現コマンドを開く</summary>

### 1. 同レイヤー CLI vs. macOS Spotlight（[`benchmarks/v0.5.1-spotlight.md`](../../benchmarks/v0.5.1-spotlight.md)）
計測環境：Apple M5 Max（`128 GiB` RAM、`macOS 27.0.1`、公開リポジトリ内の検証済み `50` ファイルを対象に交互順で `150` クエリ実行）：

| エンジン＆レイヤー | p50 | p95 | p99 | Max | 備考 |
| :--- | ---: | ---: | ---: | ---: | :--- |
| **Spotlight（`mdfind` CLI）** | 42.782 ms | 46.508 ms | 50.077 ms | 60.000 ms | OS メタデータ CLI ベースライン |
| **Lumen（`lumen query` CLI）** | **6.431 ms** | **7.756 ms** | **9.902 ms** | **10.127 ms** | 同レイヤーコールド CLI（**p95 6.00× 高速**） |
| **Lumen（`lumen serve` 常駐デーモン）** | **0.013 ms** | **0.031 ms** | **0.057 ms** | **0.078 ms** | 常駐 JSONL デーモン（`10.59 MiB` RSS、別掲） |

### 2. クロスプラットフォーム `8gb` 低メモリプロファイル（[`benchmarks/v0.9-matrix.md`](../../benchmarks/v0.9-matrix.md)）
`500,000` ファイル・`LUMEN_RAM_TIER_GIB=8`（`NameSoA` 上限 `128 MiB`）環境下で作成・リネーム・削除を同時実行（Top-20 再現率 `100%`）：

| プラットフォーム＆CPU | 常駐メモリ | `name` p50 | `name` p95 / p99 | `pinyin` p50 | Top-20 再現率 |
| :--- | ---: | ---: | ---: | ---: | ---: |
| **macOS `arm64`**（M5 Max `8gb` 枠） | **70.1 MiB** RSS | **0.360 ms** | 0.475 / 0.547 ms | **0.364 ms** | 2,000 / 2,000 (100%) |
| **Windows 11 `x64`**（Ryzen 7 5800X AVX2、`8gb` 枠） | **42.6 MiB** WS | **0.937 ms** | 1.125 / 1.200 ms | **0.933 ms** | 4,000 / 4,000 (100%) |

### 3. その他の検証済みサブシステム指標
- **実ディスク `1,667,692` 項目**：ピンイン頭文字 **0.79 ms**、漢字 2 文字 **0.85–0.93 ms**、常駐メモリ **144.7 MiB**。
- **リアルタイム差分パッチ**：作成／リネーム／削除を **0.13–0.29 ms** でインプレース反映（`disk_fallbacks == 0`）。
- **再構築不要の 2 文字 CJK Bigram＆SoA フィルタ**：2 文字中国語本文検索が **395×–3,399×** 高速化；`s:`/`m:` フィルタは追加 `stat()` なしで **0.282–0.423 ms** p50。
- **量子化ハイブリッドベクトル＆待機消費電力**：768 次元を **872 B/vector**（`f16` 比 **43.2%** 省メモリ、Top-10 再現率 `>= 98%`）に圧縮；`lumen watch` のアイドル CPU は **~265×** 削減（両 OS で定常 **`0.0%`**、`IDLEW` `491 → 14`）。

```sh
cargo build --release --locked
python3 scripts/benchmark.py --entries 500000 --profile 8gb
```

</details>

---

<a id="architecture-privacy"></a>
## アーキテクチャと 4 つの厳格なプライバシー境界

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/architecture-privacy-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/architecture-privacy-light.svg">
  <img src="../assets/architecture-privacy-light.svg" width="920" alt="Lumen 共通 Rust コア設計と 4 つのプライバシー境界">
</picture>
</div>

1. **テレメトリ完全ゼロ＆ハッシュ化学習**：利用統計・アカウント登録・バックグラウンド送信は一切ありません。検索頻度（Frecency）も平文パスではなく不可逆 `SHA-256` ハッシュで保存し、`tr` / `ai` を設定済みリモート先へ明示送信したときのみ外部通信を行います。
2. **クラウドファイルの勝手なダウンロード禁止**：iCloud Drive（`SF_DATALESS` + `O_NOFOLLOW_ANY`）および OneDrive（`FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`）のオンライン専用ファイルはメタデータのみインデックス化し、検索やプレビュー巡回中に実体をダウンロードしません。
3. **パスワード欄での強制中断＆クリップボード履歴デフォルト無効**：パスワード入力欄や 5 種類のパスワードマネージャ識別子を検知すると選択・クリップボード取得を即座に中止。クリップボード履歴は両 OS とも**デフォルトオフ**で、`rdpclip.exe` 等のリモートデスクトップ経路を除外し、60 秒限りの一時取得を永続ストレージから分離しています。
4. **最小権限＆署名検証済みアップデート**：検索・プレビュー・スニペット・辞書・為替計算はアクセシビリティ権限なしで動作。自動更新は `ECDSA P-256 + SHA-256` でダウングレードを防止し、`v0.12.1+` ではユーザー名・トークン・検索語・ファイルパスを自動マスクする **ワンクリック匿名化診断レポート出力**も搭載しました。

---

<a id="workflows"></a>
## 主要ワークフロー

- **01 · 全ディスク Rust 検索＆統合プレビュー**：共有 `crates/lumen-domain` がファイル名・ピンイン・キャメルケース・1 文字タイプミス・`content_cjk_bigram`・セマンティックベクトルを RRF で融合し、ディレクトリ名の一致で本文ヒットが埋もれるのを防ぎます。`⌘Y` / `Ctrl+Y` または `Space` で Markdown、Word/RTF、複数シート Excel、コード、ハイライト付き PDF を即座に確認できます。
- **02 · 開く/保存ダイアログ Quick Switch＆`Tab` 階層ドリル**：保存シート内で開いている Finder/エクスプローラーのフォルダを固定表示または全ディスクからあいまいジャンプし、入力済みファイル名を保持。フォルダ上で `Tab` を押すとスペースを含むパスでも安全に掘り下げられ、`⌘K` / `Ctrl+K` から AI ツール連携・ターミナル・ファイルコピー・Windows 管理者実行（`Ctrl+Shift+Enter`）へ直結します。
- **03 · ダブルタップ修飾キー起動・単一 `Win` キー・自由カスタマイズ（`v0.13.0`）**：共有純 Rust `DoubleTapState` により macOS（`Ctrl`/`Option`/`Shift`/`Cmd`）・Windows（`Ctrl`/`Alt`/`Shift`/`Win`）のダブルタップ起動および単打 `Win` / `RWin` 起動に対応し、全パネルアクションキーの自由変更と競合検知も備えます。
- **04 · アプリ横断選択連携・永続スニペット・強化クリップボード（`v0.13.0`）**：ネイティブアプリ、ブラウザ、Electron/VS Code からテキストや最大 32 件のファイルを取得し `tr` + `⌘↵` / `Ctrl+↵` で置換。強化クリップボード履歴（`#87` / PR `#98`）は専用ホットキーによるプレフィックスなし直接検索、`画像`/`image` 絞り込み、`Shift`/`⌘`/`Ctrl`＆番号付き複数選択、インライン編集＆結合、画像＋テキストのリッチ貼付（RTFD/`CF_HTML`）、`⌘/Ctrl+↵` 連続貼付復帰、削除確認と期間×種別クリーンアップに対応します。
- **05 · Personal Agent 2.0・並列マルチセッション・オプトイン LAN HTTP（`v0.13.0`）**：`ai` / `qa` 回答の `[1] file.pdf · P.12` クリックで該当ページへ直行し、ファイル編集は Diff 承認カード＋自動バックアップで停止。Windows も macOS と揃った**並列マルチセッション Agent**に対応。**Gemma 2**・ローカル **oMLX / Ollama**・**オプトイン LAN / プライベート HTTP**（既定ループバック、`#93`）・`MEMORY.md`・`SKILL.md`・純 Rust MCP を収録。
- **06 · バッテリー優先 Schema v6・移行・8 言語ネイティブ UI（`v0.13.0`）**：`PowerPolicy`＋E-core / EcoQoS がバッテリー時の重いベクトル/画像構築を自動延期し、Schema v6 外部コンテンツ `content_fts` と `scope_policy_v7` が重複テキスト保存を排除し O(1) カバレッジを実現。Alfred/Raycast 移行、`win 21` 整列、オフライン為替計算、8 言語 UI に対応。

---

<a id="comparison"></a>
## 率直な比較とトレードオフ

| 項目 | **Lumen** | Spotlight | Raycast | Alfred | Everything (Win) |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **対応 OS** | **macOS 14+ &amp; Win 10/11** | macOS のみ | macOS + Win（ベータ/有料） | macOS のみ | Windows のみ |
| **ライセンス＆費用** | **MIT · ずっと $0** | OS 標準 | 基本無料 / Pro・AI 有料 | Powerpack 有料 | クローズド無料 |
| **全ディスク速度＆メモリ** | **0.36–0.93 ms**（50 万件 `42.6–70.1 MiB`） | 新規ファイルや CJK で遅延しがち | Spotlight / 基本インデックス依存 | Spotlight 依存 | **サブミリ秒 NTFS MFT** |
| **開く/保存ダイアログジャンプ** | **標準内蔵** | なし | なし | なし | Listary 等が必要 |
| **オフラインローカル / LAN AI＆PDF RAG** | **内蔵（Gemma 2 / Ollama / LAN）** | OS/クラウド連携 | 有料プランまたは BYOK | ワークフローのみ | なし |
| **リッチ複数選択クリップボード** | **内蔵（既定オフ · RTFD/`CF_HTML`）** | なし | 基本 / Pro 履歴 | Powerpack 有料 | なし |
| **エクスプローラー `Space` プレビュー** | **標準内蔵（Windows）** | macOS Finder のみ | なし | なし | 外部 QuickLook が必要 |
| **500+ SaaS 拡張ストア** | **なし**（MCP＆Quicklinks） | なし | **圧倒的な拡張数** | **豊富なワークフロー** | なし |

**乗り換えずに併用・他製品を選ぶべきケース：**
- **Raycast や Alfred の数百種類の SaaS プラグインが業務の中心にある場合**：無理に乗り換える必要はありません。それらを `⌘Space` に残し、Lumen を `⌥Space` に入れて全ディスク検索・保存ダイアログジャンプ・ローカル RAG 担当として併用できます。
- **macOS コード署名について**：コミュニティビルドは Apple 公証ではなく ad-hoc 署名のため、初回のみ `--no-quarantine` または `xattr` が必要です。
- **Linux ホスト**：現時点では未対応です（`macOS 14+` と `Windows 10/11 x64` のみ）。

---

<a id="also-from-surfire"></a>
## Surfire の関連プロジェクト（Also from Surfire）

- **[Surfire/Vela](https://github.com/Surfire/Vela)** — AGPL-3.0 + MIT Protocol オープンソースの非暗転 120Hz ネイティブ仮想サブディスプレイ＆ゼロ VPN リモートデスクトップ。**macOS・Windows・Android**（ネイティブ Desktop Viewer 含む）に対応し、適応型 HiDPI 仮想ディスプレイ、中国語 IME Unicode ブリッジ、生体認証ロック解除、QUIC/`iroh` P2P および USB-C 接続をサポートします。

---

## ソースからのビルド＆ドキュメント

<details>
<summary>ローカルビルド・テストコマンドとドキュメント一覧を開く</summary>

```sh
# macOS (Rust + Swift 5.10+ / Xcode Command Line Tools)
scripts/build-app.sh
open target/Lumen.app

# Windows (PowerShell + Rust + WebView2)
cargo test --manifest-path windows/Cargo.toml --locked
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-win-installer.ps1
```

- **ドキュメント**：[アーキテクチャ](../ARCHITECTURE.md) · [ベンチマーク規約](../BENCHMARK.md) · [互換性](../COMPATIBILITY.md) · [オフライン Gemma 2](../offline-gemma.md) · [マルチモーダル画像検索](../offline-image-search.md) · [アップグレード＆ロールバック](../UPGRADING.md) · [変更履歴](../../CHANGELOG.md) · [Wiki](https://github.com/Surfire/Lumen/wiki)

</details>

## Star History

<a href="https://www.star-history.com/#Surfire/Lumen&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
 </picture>
</a>

## ライセンスと商標について

- **ソースコード**：[MIT License](../../LICENSE) の下で公開されています。Tinycast、Oil Find、DigUp、Luminator Index から着想を得て独立開発されました。
- **名称と公式アイコン**：Lumen の名称および公式の折り紙の鹿のロゴは Surfire の留保商標です。MIT ライセンスは商標権を許諾しません。フォークは公式の由来や推奨を示唆してはなりません。（公式素材には `app/Assets/`、`windows/assets/`、`assets/readme/lumen-logo.png` が含まれます。）
