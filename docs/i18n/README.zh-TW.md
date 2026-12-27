<p align="center">
  <img src="../../assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>毫秒級全盤檔案搜尋、開啟/儲存對話方塊秒切與免費離線本機 AI（<code>macOS 14+</code> · <code>Windows 10/11</code>，MIT 開源）。</strong><br>
  1.67M 實盤檔案 <strong>0.79 ms</strong> 命中 · 記憶體佔用 macOS <strong>70.1 MiB</strong> / Windows <strong>42.6 MiB</strong> · <strong>$0</strong> 永久免費，零 Electron。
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
  <a href="https://surfire.github.io/Lumen/"><strong>官方網站</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/wiki"><strong>使用指南 Wiki</strong></a> &nbsp;·&nbsp;
  <a href="../../SKILL.md"><strong>SKILL.md</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/releases"><strong>Releases 下載</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/discussions"><strong>社群討論</strong></a>
</p>

<p align="center">
  <sub>
    <a href="../../README.md">English</a> ·
    <a href="README.zh-CN.md">简体中文</a> ·
    <b>繁體中文</b> ·
    <a href="README.ja.md">日本語</a> ·
    <a href="README.ko.md">한국어</a> ·
    <a href="README.de.md">Deutsch</a> ·
    <a href="README.fr.md">Français</a> ·
    <a href="README.es.md">Español</a> ·
    <a href="README.pt-BR.md">Português</a>
  </sub>
</p>

<p align="center">
  <a href="#demo">20s 實機演示</a> ·
  <a href="#quick-start">快速上手</a> ·
  <a href="#benchmarks">實測基準</a> ·
  <a href="#architecture-privacy">架構與隱私</a> ·
  <a href="#workflows">核心工作流</a> ·
  <a href="#comparison">對比與取捨</a> ·
  <a href="#also-from-surfire">同系列專案</a>
</p>

> Spotlight 對剛建立的新檔案經常延遲漏搜，也不支援拼音首字母或本機文件內文；Raycast 把 AI 鎖在月費訂閱後；Everything 僅支援 Windows，且缺乏文件預覽與離線問答。
>
> **Lumen 將這些高頻工作流整合進單一原生 Rust 啟動器**（Windows 安裝檔僅 `6.37 MB`，MIT 開源 `$0`，零遙測）。若日常已重度依賴 Raycast 或 Alfred，不需移除——將它們留在 `⌘Space` 執行 SaaS 外掛，把 Lumen 綁定為 `⌥Space`，Windows 端更支援單按 `Win` 鍵喚醒。

---

<a id="demo"></a>
## 實機演示

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-quick-switch.gif" width="100%" alt="實機錄影：開啟/儲存對話方塊 Quick Switch 跳轉資料夾且保留原檔名"><br>
      <sub><b>對話方塊秒切（Quick Switch）</b>：在 Chrome、通訊軟體或系統「開啟/儲存」視窗內呼出，釘選目前 Finder/檔案總管路徑或模糊直達全盤目錄，另存檔名絲毫不動。</sub>
    </td>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-selection-context.gif" width="100%" alt="實機錄影：跨應用選取文字翻譯並透過 Command+Return 原位替換"><br>
      <sub><b>跨應用選取直通與原位替換</b>：抓取原生程式、瀏覽器及 Electron/VS Code 選取文字，輸入 <code>tr</code> 翻譯後按 <code>⌘↵</code> / <code>Ctrl+↵</code> 原位替換原文。</sub>
    </td>
  </tr>
</table>

---

<a id="quick-start"></a>
## 快速上手

直接交給你的 AI 代理程式自動安裝：

```text
Read https://surfire.github.io/Lumen/SKILL.md and set up Lumen on this machine.
```

亦可手動安裝（每個發行版本均附有 `SHA256SUMS.txt` 校驗清單）：

### macOS（`macOS 14 Sonoma+` · Universal 通用包 `arm64` + `x86_64`）

- **Homebrew Cask（推薦）**：
  ```sh
  brew install --cask --no-quarantine surfire/tap/lumen
  ```
- **直接下載**：從 [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) 下載 **`Lumen-macos-universal.dmg`**（或 `.zip`）並拖入 `/Applications`。（註：`v0.12.1+` 提供 Universal 通用包，主力支援 Apple Silicon 並透過 `macos-15-intel` CI 支援 Intel `x86_64`；`v0.12.0` 僅含 `arm64`。）

> **macOS Gatekeeper 排除提示（手動下載 `.dmg` 必看）**  
> 社群建置版本尚未購買付費 Apple Developer ID 公證，手動拖入後初次開啟可能遭系統攔截。於終端機執行一次即可：
> ```sh
> xattr -dr com.apple.quarantine "/Applications/Lumen.app"
> ```
> 若希望 App 內自動更新後永久保留「輔助使用」與資料夾權限，可執行一次本機簽章腳本：`sh scripts/setup-local-signing.sh /Applications/Lumen.app`

### Windows（`Windows 10 / 11 x64` · 內建 Edge WebView2 Runtime）

- **免系統管理員安裝版（`6.37 MB`）**：`Lumen-<version>-win64-setup.exe` —— **零 UAC 提示**完成單一使用者安裝，含 ECDSA P-256 驗簽自動更新、可選 **單按 `Win` / `RWin` 喚醒**（短按隱藏開始功能表並完整保留 `Win+E/D/L/V/Shift+S/Tab` 組合鍵），以及可切換的 **檔案總管空白鍵 QuickLook 預覽**。
- **免安裝可攜版（`6.67 MB`）**：`Lumen-<version>-win64-portable.zip` —— 解壓即用；透過 `portable.flag` 將索引、設定與模型存於本機 `data/`，不寫入登錄檔。

<details>
<summary>首次使用 60 秒導覽與核心快捷鍵</summary>

| 在 Lumen 中輸入 | 立即執行動作 |
| :--- | :--- |
| `Q4 plan pdf`、`nf`、`docment`、`report s:>10mb m:week` | 多關鍵字、駝峰縮寫、1 字元拼寫容錯、`0.13–0.29 ms` 即時增量熱修補，以及亞毫秒 `s:` / `m:` / `kind:` / `ext:` 篩選 |
| `⌘Y` / `Ctrl+Y` 或 `Space` | 內嵌預覽或依比例縮放的獨立懸浮預覽視窗（Markdown、Word/RTF、多工作表 Excel、程式碼，以及命中頁琥珀色標記的 PDF；Windows 檔案總管亦可按 `Space` 即時預覽） |
| 於「開啟 / 儲存」對話方塊中呼出 | **Quick Switch** 釘選目前 Finder/檔案總管資料夾或模糊跳轉全盤目錄，已填寫的儲存檔名完全不受影響 |
| `ai 摘要這些檔案`（相容 `qa`） | 快速內嵌問答並附帶可點擊跳頁的 `[1] P.12` PDF 引用；按 `⌘↵` 或觸發寫入/指令時升窗停在 Diff 審批卡片 |
| 多選搜尋結果（`⇧↓` / `Ctrl+Click`）→ `⇧⌘A` / `Ctrl+Shift+A` | 直接從搜尋結果挑選多個本機檔案或資料夾，作為 `@filename` 上下文傳入 AI 助理視窗 |
| 任意程式選取文字 → `tr` → `⌘↵` / `Ctrl+↵` | 串流翻譯並原位替換可編輯文字（空搜尋列亦支援 `⌘1`–`⌘4` 單鍵快捷動作） |
| `ribao` / `sig` / `win 21` / `cb` / `img sailboat` | 永久常用片段（支援 `{{date}}` / `{{clipboard}}`）、橫直向自適應視窗排列、私密剪貼簿歷史與離線以文搜圖 |

</details>

---

<a id="benchmarks"></a>
## 實測效能基準

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/benchmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/benchmark-light.svg">
  <img src="../assets/benchmark-light.svg" width="920" alt="Lumen 實測基準：同層冷 CLI 對比 Spotlight mdfind p95 快 6.00 倍，50 萬檔案 8GB 檔位 macOS 70.1 MiB (0.36 ms) / Windows 42.6 MiB (0.93 ms)，穩態閒置 CPU 0.0%">
</picture>
</div>

遵循 [基準測試協議](../BENCHMARK.md)，**命令列冷啟動耗時與常駐記憶體引擎耗時嚴格分層揭露**：冷啟動 `lumen query` 於同一層對標 `mdfind` CLI（p95 快 `6.00×`），而常駐 `lumen serve` 與 `500k` / `1.67M` 引擎數據則各自獨立呈報。

<details>
<summary>展開完整實測數據與本機重現指令</summary>

### 1. 同層 CLI 對比 macOS Spotlight（[`benchmarks/v0.5.1-spotlight.md`](../../benchmarks/v0.5.1-spotlight.md)）
測試機型：Apple M5 Max（`128 GiB` 記憶體，`macOS 27.0.1`），對公開程式庫內 `50` 個已驗證檔案交錯執行 `150` 次查詢：

| 引擎與測試層 | p50 | p95 | p99 | Max | 備註 |
| :--- | ---: | ---: | ---: | ---: | :--- |
| **Spotlight（`mdfind` CLI）** | 42.782 ms | 46.508 ms | 50.077 ms | 60.000 ms | 系統中繼資料 CLI 同層基準 |
| **Lumen（`lumen query` CLI）** | **6.431 ms** | **7.756 ms** | **9.902 ms** | **10.127 ms** | 同層冷啟動 CLI（**p95 快 6.00×**） |
| **Lumen（`lumen serve` 常駐程序）** | **0.013 ms** | **0.031 ms** | **0.057 ms** | **0.078 ms** | 常駐 JSONL 背景程序（`10.59 MiB` RSS；獨立揭露） |

### 2. 跨平台 `8gb` 低記憶體檔位矩陣（[`benchmarks/v0.9-matrix.md`](../../benchmarks/v0.9-matrix.md)）
`500,000` 個檔案於 `LUMEN_RAM_TIER_GIB=8`（`NameSoA` 上限 `128 MiB`）併發增刪改名下的實測（Top-20 召回率 `100%`）：

| 平台與處理器 | 常駐記憶體 | `name` p50 | `name` p95 / p99 | `pinyin` p50 | Top-20 召回 |
| :--- | ---: | ---: | ---: | ---: | ---: |
| **macOS `arm64`**（M5 Max `8gb` 檔位） | **70.1 MiB** RSS | **0.360 ms** | 0.475 / 0.547 ms | **0.364 ms** | 2,000 / 2,000 (100%) |
| **Windows 11 `x64`**（Ryzen 7 5800X AVX2，`8gb` 檔位） | **42.6 MiB** WS | **0.937 ms** | 1.125 / 1.200 ms | **0.933 ms** | 4,000 / 4,000 (100%) |

### 3. 其他已驗證子系統指標
- **1,667,692 實盤全盤項目**：拼音首字母 **0.79 ms**，中文 2 字詞 **0.85–0.93 ms**，常駐記憶體 **144.7 MiB**。
- **即時增量修補**：增刪改名於 **0.13–0.29 ms** 內原位生效（`disk_fallbacks == 0`）。
- **免重建中文 2 字 Bigram 與 SoA 篩選**：2 字中文內文檢索提速 **395×–3,399×**；`s:`/`m:` 記憶體篩選 **0.282–0.423 ms** p50，零額外 `stat()`。
- **量化混合向量與閒置功耗**：768 維向量壓縮至 **872 B/向量**（較 `f16` 節省 **43.2%** 記憶體，Top-10 召回 `>= 98%`）；`lumen watch` 閒置 CPU 降低 **~265×**（雙平台穩態 **`0.0%`**，閒置喚醒 `IDLEW` 自 `491 → 14`）。

```sh
cargo build --release --locked
python3 scripts/benchmark.py --entries 500000 --profile 8gb
```

</details>

---

<a id="architecture-privacy"></a>
## 架構與四條硬性隱私邊界

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/architecture-privacy-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/architecture-privacy-light.svg">
  <img src="../assets/architecture-privacy-light.svg" width="920" alt="Lumen 共用 Rust 核心架構與四條隱私邊界">
</picture>
</div>

1. **零遙測與不可逆雜湊**：無分析埋點、無帳號系統、無背景上傳。使用頻率偏好以不可逆 `SHA-256` 雜湊儲存，絕不寫入明文路徑；AI 請求僅在你明確送出 `tr` / `ai` 至自訂遠端端點時才會離開本機。
2. **零靜默雲端下載**：iCloud Drive（`SF_DATALESS` + `O_NOFOLLOW_ANY`）與 OneDrive（`FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`）的僅線上佔位檔案只索引中繼資料，被動掃描與搜尋時絕不觸發下載。
3. **密碼欄硬中止與剪貼簿預設關閉**：焦點位於密碼輸入欄或 5 類密碼管理器標記時立即硬中止；雙平台剪貼簿歷史**預設關閉**，略過 `rdpclip.exe` 等遠端桌面橋接程序，並將 60 秒記憶體暫存快取與磁碟儲存完全隔離。
4. **最小權限與驗簽更新**：搜尋、預覽、常用片段、字典與匯率換算無需「輔助使用」權限；自動更新強制驗證 `ECDSA P-256 + SHA-256` 簽章與單調防降級保護；`v0.12.1+` 另提供一鍵 **匯出脫敏診斷報告**（自動遮罩使用者名稱、金鑰、搜尋詞與路徑）。

---

<a id="workflows"></a>
## 核心工作流

- **01 · 全盤 Rust 秒搜與萬用預覽**：共用 `crates/lumen-domain` 透過 RRF 統一融合檔名、拼音/首字母、駝峰縮寫、1 字元容錯、`content_cjk_bigram` 與語意向量，避免資料夾名稱擠掉唯一的內文命中。按 `⌘Y` / `Ctrl+Y` 或 `Space` 預覽 Markdown、Word/RTF、多工作表 Excel、程式碼與高亮頁碼 PDF。
- **02 · 開啟/儲存對話方塊 Quick Switch 與 `Tab` 目錄鑽取**：在任意開啟或儲存對話方塊中釘選目前 Finder/檔案總管目錄或跨盤跳轉，完整保留儲存檔名；於資料夾按下 `Tab` 進行無空白路徑問題的階層瀏覽，或按 `⌘K` / `Ctrl+K` 開啟 AI 工具、終端機、複製檔案或 Windows 系統管理員執行（`Ctrl+Shift+Enter`）。
- **03 · 雙擊修飾鍵喚醒、單鍵 `Win` 與全量自訂快捷鍵（`v0.13.0`）**：共用純 Rust `DoubleTapState` 狀態機，支援 macOS 雙擊 `Ctrl`/`Option`/`Shift`/`Cmd` 與 Windows 雙擊 `Ctrl`/`Alt`/`Shift`/`Win`（及單敲 `Win`/`RWin`），並開放全量面板動作快捷鍵自訂、即時系統熱鍵衝突偵測與一鍵互換/重設。
- **04 · 跨應用選取直通、永久片段與剪貼簿歷史增強（`v0.13.0`）**：於原生軟體、瀏覽器與 Electron/VS Code 擷取選取文字或最多 32 個檔案（`tr` + `⌘↵` / `Ctrl+↵` 原位替換）；常用片段支援 `{{date}}`/`{{clipboard}}` 變數。剪貼簿歷史增強（`#87` / PR `#98`）新增獨立熱鍵無前綴直達、精確 `圖片`/`image` 篩選、原生 `Shift`/`⌘`/`Ctrl` 與序號多選、行內編輯與自訂分隔符號合併、圖文混選富文字貼上（RTFD/`CF_HTML`）、`⌘/Ctrl+↵` 貼上並返回、刪除確認對話方塊及依時間×類型清理。
- **05 · Personal Agent 2.0、並行多會話與可選區域網路 HTTP（`v0.13.0`）**：行內 `ai` / `qa` 回答提供 `[1] file.pdf · P.12` 點擊跳頁與互動式 Diff 審批卡片（自動備份一鍵還原）。Windows 新增**並行多會話 Agent** 對齊 macOS。支援一鍵取得 **Gemma 2**、本機 **oMLX / Ollama**（`127.0.0.1`）與**預設關閉、按需開啟的區域網路/私網 HTTP**（`192.168.x.x` / `*.local`，`#93`）、`MEMORY.md`、`SKILL.md` 及純 Rust MCP 工具。
- **06 · 電池優先 Schema v6、一鍵匯入與 8 國語系（`v0.13.0`）**：`PowerPolicy` + E-core / EcoQoS 於電池模式下自動延後重型向量/圖像建置，Schema v6 外置 `content_fts` 與 `scope_policy_v7` 消除雙倍內文儲存並提供 O(1) 語意覆蓋率查詢；支援從 Alfred/Raycast 無金鑰預覽匯入、`win 21` 視窗排列、`$100 to cny` 離線匯率換算與 8 種原生介面語言。

---

<a id="comparison"></a>
## 誠實對比與取捨

| 能力項目 | **Lumen** | Spotlight | Raycast | Alfred | Everything (Win) |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **支援平台** | **macOS 14+ &amp; Win 10/11** | 僅 macOS | macOS + Win（測試/付費） | 僅 macOS | 僅 Windows |
| **授權與費用** | **MIT · 永久免費 $0** | 系統內建 | 核心免費 / Pro &amp; AI 付費 | Powerpack 付費 | 閉源免費軟體 |
| **全盤速度與記憶體** | **0.36–0.93 ms**（50 萬檔案 `42.6–70.1 MiB`） | 新建或中文常較慢 | 依賴 Spotlight/基礎索引 | 依賴 Spotlight | **亞毫秒 NTFS MFT** |
| **開啟/儲存對話方塊秒切** | **原生內建** | 無 | 無 | 無 | 需搭配 Listary 等工具 |
| **離線本機 / 區域網路 AI 與 PDF RAG** | **內建（Gemma 2 / Ollama / 可選 LAN）** | 綁定系統/雲端 | 需付費訂閱或 BYOK | 僅靠工作流延伸 | 無 |
| **圖文多選剪貼簿歷史** | **內建（預設關閉 · RTFD/`CF_HTML`）** | 無 | 基礎 / Pro 歷史 | Powerpack 付費 | 無 |
| **檔案總管空白鍵 QuickLook** | **原生內建（Windows）** | 僅 macOS Finder | 無 | 無 | 需額外安裝 QuickLook |
| **原生中文拼音/雙字加速** | **原生內建** | 部分支援 | 基礎支援 | 需外掛工作流 | 需外掛延伸 |
| **500+ SaaS 外掛市集** | **無**（提供 MCP 與快鏈） | 無 | **生態最完整** | **豐富工作流** | 無 |

**何時應保留現有工具？**
- **重度依賴數百個 Raycast / Alfred 第三方 SaaS 外掛**（Linear、Jira、Figma、Notion）：可繼續將它們留在 `⌘Space`，把 Lumen 綁在 `⌥Space` 共存使用。
- **macOS 程式碼簽章現況**：社群建置版採 ad-hoc 簽章而非 Apple 付費公證，初次安裝請使用 `--no-quarantine` 或執行一次 `xattr`。
- **Linux 桌面環境**：目前尚未支援（僅支援 `macOS 14+` 與 `Windows 10/11 x64`）。

---

<a id="also-from-surfire"></a>
## 同系列開源專案（Also from Surfire）

- **[Surfire/Vela](https://github.com/Surfire/Vela)** — 開源（AGPL-3.0 + MIT Protocol）不黑屏 120Hz 原生虛擬副屏與零 VPN 遠端桌面，橫跨 **macOS、Windows 與 Android**（含原生 Desktop Viewer 桌面檢視端），具備自適應 HiDPI 虛擬螢幕、中文輸入法 Unicode 橋接、生物辨識解鎖，以及 QUIC/`iroh` P2P 與 USB-C 傳輸。

---

## 從原始碼建置與相關文件

<details>
<summary>展開建置指令、驗證測試與文件索引</summary>

```sh
# macOS (Rust + Swift 5.10+ / Xcode Command Line Tools)
scripts/build-app.sh
open target/Lumen.app

# Windows (PowerShell + Rust + WebView2)
cargo test --manifest-path windows/Cargo.toml --locked
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-win-installer.ps1
```

- **文件索引**：[系統架構](../ARCHITECTURE.md) · [基準測試協議](../BENCHMARK.md) · [相容性說明](../COMPATIBILITY.md) · [離線 Gemma 2](../offline-gemma.md) · [多模態搜圖](../offline-image-search.md) · [升級與回滾](../UPGRADING.md) · [更新日誌](../../CHANGELOG.md) · [Wiki 文件](https://github.com/Surfire/Lumen/wiki)

</details>

## Star History

<a href="https://www.star-history.com/#Surfire/Lumen&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
 </picture>
</a>

## 授權與商標聲明

- **原始碼**：採用 [MIT License](../../LICENSE) 釋出。專案早期獨立開發時曾受 Tinycast、Oil Find、DigUp 與 Luminator Index 啟發。
- **名稱與官方圖示**：Lumen 名稱及官方摺紙鹿圖示為 Surfire 保留商標。MIT 授權條款不授予商標使用權，第三方不得暗示官方來源或背書。（官方資產包含 `app/Assets/`、`windows/assets/` 與 `assets/readme/lumen-logo.png`。）
