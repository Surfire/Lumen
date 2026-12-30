<p align="center">
  <img src="../../assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>毫秒级全盘文件搜索、打开/保存弹窗秒切与免费离线本地 AI（<code>macOS 14+</code> · <code>Windows 10/11</code>，MIT 开源）。</strong><br>
  1.67M 真实文件 <strong>0.79 ms</strong> 命中 · 内存占用 macOS <strong>70.1 MiB</strong> / Windows <strong>42.6 MiB</strong> · <strong>$0</strong> 永久免费，零 Electron。
</p>

<p align="center">
  <a href="https://github.com/Surfire/Lumen/releases/latest"><img src="https://img.shields.io/github/v/release/Surfire/Lumen?style=flat-square&color=0284c7&label=Release" alt="Latest Release"></a>
  <a href="https://github.com/Surfire/Lumen/stargazers"><img src="https://img.shields.io/github/stars/Surfire/Lumen?style=flat-square&color=ef3426&label=Stars" alt="GitHub Stars"></a>
  <a href="https://github.com/Surfire/Lumen/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Surfire/Lumen/ci.yml?branch=main&style=flat-square&label=CI" alt="CI Status"></a>
  <a href="https://github.com/Surfire/Lumen/stargazers"><img src="https://img.shields.io/github/stars/Surfire/Lumen?style=flat-square&color=ef3426&label=Stars" alt="GitHub Stars"></a>
  <img src="https://img.shields.io/badge/Platform-macOS_14%2B_Universal_%7C_Windows_10%2F11_x64-1e293b?style=flat-square" alt="Platform">
  <img src="https://img.shields.io/badge/Engine-Rust_%2B_AppKit%2FSwiftUI_%2B_Win32%2FWebView2-0f172a?style=flat-square" alt="Stack">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-16a34a?style=flat-square" alt="MIT License"></a>
</p>

<p align="center">
  <a href="https://surfire.github.io/Lumen/"><strong>官网主页</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/wiki"><strong>使用指南 Wiki</strong></a> &nbsp;·&nbsp;
  <a href="../../SKILL.md"><strong>SKILL.md</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/releases"><strong>Releases 下载</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/discussions"><strong>社区讨论</strong></a>
</p>

<p align="center">
  <sub>
    <a href="../../README.md">English</a> ·
    <b>简体中文</b> ·
    <a href="README.zh-TW.md">繁體中文</a> ·
    <a href="README.ja.md">日本語</a> ·
    <a href="README.ko.md">한국어</a> ·
    <a href="README.de.md">Deutsch</a> ·
    <a href="README.fr.md">Français</a> ·
    <a href="README.es.md">Español</a> ·
    <a href="README.pt-BR.md">Português</a>
  </sub>
</p>

<p align="center">
  <a href="#demo">20s 演示</a> ·
  <a href="#quick-start">快速上手</a> ·
  <a href="#benchmarks">性能实测</a> ·
  <a href="#architecture-privacy">架构与隐私</a> ·
  <a href="#workflows">核心工作流</a> ·
  <a href="#comparison">对比与取舍</a> ·
  <a href="#also-from-surfire">同系列项目</a>
</p>

> Spotlight 对刚新建的文件经常搜不到，也不懂中文拼音首字母和文档正文；Raycast 把 AI 锁在按月订阅里；Everything 只能在 Windows 上跑，还不带文件预览和本地问答。
>
> **Lumen 把这些高频操作收进一个纯原生 Rust 启动器**（`v0.17.1` · Windows 安装包仅 `6.37 MB`，MIT 开源 `$0`，零遥测）。如果平时已经用惯 Raycast 或 Alfred，不用卸载——把它们留在 `⌘Space` 跑 SaaS 插件，把 Lumen 绑成 `⌥Space`，或使用双击修饰键 / Windows 单按 `Win` 唤醒。

---

<a id="demo"></a>
## 实机演示

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-quick-switch.gif" width="100%" alt="实机录屏：打开/保存弹窗 Quick Switch 跳转目录并保留原文件名"><br>
      <sub><b>文件弹窗秒切（Quick Switch）</b>：右键搜索结果就能填入「打开」窗口。「另存为」只切换目录，保留原文件名。后台弹窗不会接管回车。</sub>
    </td>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-selection-context.gif" width="100%" alt="实机录屏：跨应用划词翻译与 Command+Return 原位替换"><br>
      <sub><b>划词直通与原位替换</b>：支持原生应用、浏览器和 Electron/VS Code 选区，敲 <code>tr</code> 翻译后按 <code>⌘↵</code> / <code>Ctrl+↵</code> 直接替换原文。</sub>
    </td>
  </tr>
</table>

---

<a id="quick-start"></a>
## 快速上手

直接让你的 AI 编程助手帮你装好：

```text
Read https://surfire.github.io/Lumen/SKILL.md and set up Lumen on this machine.
```

也可以手动安装（所有发行版均附带 `SHA256SUMS.txt` 校验清单）：

### macOS（`macOS 14 Sonoma+` · Universal 通用包 `arm64` + `x86_64`）

- **Homebrew Cask（推荐）**：
  ```sh
  brew install --cask --no-quarantine surfire/tap/lumen
  ```
- **直接下载**：从 [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) 下载 **`Lumen-macos-universal.dmg`**（或 `.zip`），拖入 `/Applications`。（注：`v0.12.1+` 提供 Universal 通用包，主力支持 Apple Silicon 并通过 `macos-15-intel` CI 兼容 Intel `x86_64`；`v0.12.0` 仅含 `arm64`。）

> **macOS Gatekeeper 提示（手动下载 `.dmg` 必看）**  
> 社区版暂未购买付费 Apple 开发者公证，直接从 `.dmg` 拖入启动可能会被系统拦截。在终端执行一次解除隔离即可：
> ```sh
> xattr -dr com.apple.quarantine "/Applications/Lumen.app"
> ```
> 如需在后续 App 内自动更新后长期保留辅助功能与文件夹权限，可本地运行一次签名脚本：`sh scripts/setup-local-signing.sh /Applications/Lumen.app`

### Windows（`Windows 10 / 11 x64` · 内置 Edge WebView2 运行时）

- **免管理员单用户安装版（`6.37 MB`）**：`Lumen-<version>-win64-setup.exe` —— **零 UAC 弹窗**安装，支持 ECDSA P-256 验签自动更新、可选 **单按 `Win` / `RWin` 唤醒**（短按屏蔽开始菜单，同时保留 `Win+E/D/L/V/Shift+S/Tab` 全部系统键），以及可开关的 **资源管理器空格 QuickLook 预览**。
- **免安装绿色便携版（`6.67 MB`）**：`Lumen-<version>-win64-portable.zip` —— 解压即用；通过 `portable.flag` 将索引、配置和模型留在本地 `data/`，不写注册表。

<details>
<summary>首次使用 60 秒速览与核心快捷键</summary>

| 在 Lumen 里试试这样敲 | 立即发生什么 |
| :--- | :--- |
| `Q4 plan pdf`、`nf`、`docment`、`report s:>10mb time:desc` | 多关键词、驼峰缩写、1 字符拼写容错、`0.13–0.29 ms` 实时增量热更新，以及亚毫秒 `s:` / `m:` / `time:` / `kind:` / `ext:` 过滤与全局按时间/大小排序（`big`/`small`/`new`/`old`） |
| `⌘Y` / `Ctrl+Y` 或 `Space` | 内联预览或按比例缩放的独立悬浮预览（Markdown、Word/RTF、多表 Excel、代码，以及命中页琥珀色高亮的 PDF；Windows 资源管理器也支持按 `Space` 直接预览） |
| 在「打开 / 保存」弹窗中呼出 | **Quick Switch** 自动置顶已打开的访达/资源管理器目录或模糊直达任意路径，已填好的保存文件名原封不动 |
| `ai 总结这几个文件`（兼容 `qa`） | 内联快答附带可点击的 `[1] P.12` PDF 页码直跳；按 `⌘↵` 或触发改文件/跑命令时自动升窗停在 Diff 审批卡 |
| 多选结果（`⇧↓` / `Ctrl+Click`）→ `⇧⌘A` / `Ctrl+Shift+A` | 从搜索结果直接多选本地文件或文件夹，作为 `@filename` 上下文送入 AI 助手窗口 |
| 任意应用划词 → `tr` → `⌘↵` / `Ctrl+↵` | 流式翻译并原位替换可编辑文本（空搜索框还会浮现 `⌘1`–`⌘4` 一键动作） |
| `ribao` / `tab 文档` / `win swap` / `cb` / `img sailboat` | 永久常用短语（支持 `{{date}}` / `{{clipboard}}`）、零插件浏览器标签页搜索直跳、窗口互换/轮换分屏、离线 OCR 剪贴板与离线以文搜图 |

</details>

---

<a id="benchmarks"></a>
## 实测性能表现

### 50 万文件同层 GUI 120fps 黑盒横评（`v0.15.0` · 开源可复现 [`benchmarks/launcher-bench/`](../../benchmarks/launcher-bench/)）

严格遵循 [基准测试协议](../BENCHMARK.md) 同层 GUI 规则，基于未修改的正式版二进制、`ScreenCaptureKit`/`BitBlt` 像素录屏与 34-bit 光学同步条实测（采样自 `v0.15.0-rc.3` build 93，macOS 与 Windows 严格分表不混比）：

- **macOS 4 强黑盒横评（`Apple M5 Max · macOS 27.0.1 · 50 万 APFS 文件`）** — [`benchmarks/v0.15-macos-shootout.md`](../../benchmarks/v0.15-macos-shootout.md)：
  - **唤起延迟 `p95`**：**`24.0 ms`**（`p50 8.0 ms`），较 Spotlight（`64.0 ms`）快 **2.7×**，较 Raycast Root（`479.0 ms`）快 **20×**。
  - **搜索出屏 `p95` 与召回**：**`14.0 ms`**、非拼音 Top-5 召回 **`100.0%`**（`90/90`）、拼音首字母 **`30/30`（`9.0 ms`）**（Spotlight 与 Raycast 均为 `0/30`）；**新文件可搜 `p95` 仅 `1.22 s`**（较 Raycast `3.73 s` 快 **3×**），且完全独立于 macOS 系统共享进程 `mds/mds_stores`（本机实测达 **`2,068.6 MiB`**）。

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/bench-shootout-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/bench-shootout-light.svg">
  <img src="../assets/bench-shootout-light.svg" width="920" alt="macOS 50 万文件黑盒横评：Lumen 24 ms 唤起 / 14 ms 命中 / 1.22 s 新文件可搜对比 Spotlight 与 Raycast">
</picture>
</div>

- **Windows 11 同机黑盒横评（`Ryzen 7 5800X · Windows 11 26300 · 50 万 NTFS 文件`）** — [`benchmarks/v0.15-windows-shootout.md`](../../benchmarks/v0.15-windows-shootout.md)：
  - **唤起延迟 `p95`**：**`44.1 ms`**，快于 Everything `1.4`（`57.2 ms`，快 **22.8%**）；非拼音 Top-5 召回 **`100.0%`**（`90/90`），拼音首字母 **`30/30`（`66.8 ms`）**。
  - **常驻内存（Private WS）**：Lumen 核心仅 **`87.7 MiB`**（较 Everything `342.2 MiB` 省 **74.4%**），即使同时开启本地离线 AI（`llama-server`）总计 **`183.3 MiB`** 仍省 **46.4%**。（*诚实边界：Everything 为纯 NTFS 文件名检索参考，不含启动器/预览/AI，其纯文件名搜索 `p95 37.4 ms` 快于 Lumen 的 `54.9 ms`。*）

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/bench-win-shootout-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/bench-win-shootout-light.svg">
  <img src="../assets/bench-win-shootout-light.svg" width="920" alt="Windows 11 50 万文件黑盒横评：Lumen 44.1 ms 唤起 / 100% 召回 / 87.7-183.3 MiB 内存对比 Everything">
</picture>
</div>

### 同层 CLI 与内存引擎基准

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/benchmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/benchmark-light.svg">
  <img src="../assets/benchmark-light.svg" width="920" alt="Lumen 实测基准：同层冷 CLI 对比 Spotlight mdfind p95 快 6.00 倍，50 万文件 8GB 档 macOS 70.1 MiB (0.36 ms) / Windows 42.6 MiB (0.93 ms)，稳态空闲 CPU 0.0%">
</picture>
</div>

严格遵循 [基准测试协议](../BENCHMARK.md)，**命令行冷启耗时与常驻内存引擎耗时分层报告**：冷启动 `lumen query` 在同一层对标 `mdfind` CLI（p95 快 `6.00×`），而常驻 `lumen serve` 与 `500k` / `1.67M` 引擎实测则单独列出，绝不跨层混比。

<details>
<summary>展开完整实测数据与本地复现命令</summary>

### 1. 同层 CLI 对比 macOS Spotlight（[`benchmarks/v0.5.1-spotlight.md`](../../benchmarks/v0.5.1-spotlight.md)）
测试环境：Apple M5 Max（`128 GiB` 内存，`macOS 27.0.1`），对公开仓库 `50` 个已核验文件交错执行 `150` 次查询：

| 引擎与测试层 | p50 | p95 | p99 | Max | 说明 |
| :--- | ---: | ---: | ---: | ---: | :--- |
| **Spotlight（`mdfind` CLI）** | 42.782 ms | 46.508 ms | 50.077 ms | 60.000 ms | 系统元数据 CLI 同层基线 |
| **Lumen（`lumen query` CLI）** | **6.431 ms** | **7.756 ms** | **9.902 ms** | **10.127 ms** | 同层冷启 CLI（**p95 快 6.00×**） |
| **Lumen（`lumen serve` 常驻进程）** | **0.013 ms** | **0.031 ms** | **0.057 ms** | **0.078 ms** | 常驻 JSONL 守护进程（`10.59 MiB` RSS；单列不混比） |

### 2. 双端 `8gb` 低内存档位矩阵（[`benchmarks/v0.9-matrix.md`](../../benchmarks/v0.9-matrix.md)）
`500,000` 个文件在 `LUMEN_RAM_TIER_GIB=8`（`NameSoA` 上限 `128 MiB`）且并发增删改下的表现（Top-20 召回率 `100%`）：

| 平台与硬件 | 常驻内存 | `name` p50 | `name` p95 / p99 | `pinyin` p50 | Top-20 召回 |
| :--- | ---: | ---: | ---: | ---: | ---: |
| **macOS `arm64`**（M5 Max `8gb` 档） | **70.1 MiB** RSS | **0.360 ms** | 0.475 / 0.547 ms | **0.364 ms** | 2,000 / 2,000 (100%) |
| **Windows 11 `x64`**（Ryzen 7 5800X AVX2，`8gb` 档） | **42.6 MiB** WS | **0.937 ms** | 1.125 / 1.200 ms | **0.933 ms** | 4,000 / 4,000 (100%) |

### 3. 其他核心子系统实测
- **1,667,692 真实全盘文件**：拼音首字母 **0.79 ms**，中文 2 字词 **0.85–0.93 ms**，总常驻内存 **144.7 MiB**。
- **实时增量补丁**：文件增删改在 **0.13–0.29 ms** 内原地生效（`disk_fallbacks == 0`）。
- **零重建中文 2 字 Bigram 与 SoA 过滤**：2 字中文正文提速 **395×–3,399×**；`s:`/`m:` 内存过滤 **0.282–0.423 ms** p50，零额外 `stat()`。
- **量化混合向量与待机能耗**：768 维向量压缩至 **872 B/条**（较 `f16` 省 **43.2%** 内存，Top-10 召回 `>= 98%`）；`lumen watch` 空闲 CPU 降低 **~265×**（双端稳态 **`0.0%`**，空闲唤醒 `IDLEW` 从 `491 → 14`）。

```sh
cargo build --release --locked
python3 scripts/benchmark.py --entries 500000 --profile 8gb
```

</details>

---

<a id="architecture-privacy"></a>
## 架构设计与四条硬性隐私边界

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/architecture-privacy-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/architecture-privacy-light.svg">
  <img src="../assets/architecture-privacy-light.svg" width="920" alt="Lumen 共享 Rust 内核架构与四条隐私边界">
</picture>
</div>

1. **零遥测与不可逆哈希**：无统计埋点、无账号体系、无后台上传。使用频率偏好仅存不可逆 `SHA-256` 哈希，不存明文路径；只有当你主动按回车提交 `tr` / `ai` 至自己配置的远端端点时才发出请求。
2. **绝不静默下载云盘文件**：对 iCloud Drive（`SF_DATALESS` + `O_NOFOLLOW_ANY`）与 OneDrive（`FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`）的仅在线占位文件仅索引元数据，绝不在被动扫描或搜索时触发下载。
3. **密码框硬中止与剪贴板默认关闭**：焦点处于密码输入框或 5 类密码管理器标记时硬中止读取选区和剪贴板；双端剪贴板历史均**默认关闭**，跳过 `rdpclip.exe` 等远程桌面剪贴板桥接，并把 60 秒内存临时取用与硬盘落盘彻底隔离。
4. **最小权限、验签更新与 SLSA 来源证明**：基础搜索、预览、短语、词典和汇率无需辅助功能权限；自动更新强制校验 `ECDSA P-256 + SHA-256` 信封并防降级回滚，发行资产附带 **GitHub SLSA Provenance v1** 构建来源证明，支持一键 **导出脱敏诊断报告**（自动剔除用户名、密钥、搜索词与路径）。

---

<a id="workflows"></a>
## 核心工作流

- **01 · 全盘 Rust 秒搜、全局时间/大小排序、浏览器标签页（`tab`）与多选原生拖出（`v0.17.0`）**：共享 `crates/lumen-domain` 将文件名、拼音全拼/首字母、驼峰缩写、1 字符拼写容错、`content_cjk_bigram` 与语义向量通过 RRF 统一融合，支持零新前缀全局 Top-K 按时间/大小排序（`time:desc`、`size:desc`、`big`/`small`/`new`/`old`、底栏排序胶囊与 `⌘K`/`Ctrl+K` 排序二级菜单，零水合）。内置零插件跨浏览器标签页搜索（`tab`，默认内嵌预览直跳）、紧凑模式/自定义宽度与 Windows 资源管理器 FAYT、全格式文档预览（`⌘Y`/`Ctrl+Y`/`Space`），并支持多选最多 32 个本地文件、搜图或剪贴板截图直拖入聊天框与浏览器。
- **02 · 文件弹窗 Quick Switch、右键秒填与 Arke 适配**：搜索结果右键一键填入当前「打开/保存」文件对话框（另存为严格保留文件名、后台弹窗不抢回车），Windows 同步支持原生资源管理器与第三方 **Arke** 文件管理器。对目录按 `Tab` 稳定下钻，按 `⌘K` / `Ctrl+K` 直达 AI 工具、终端或管理员启动。
- **03 · 双击修饰键唤醒、单键 `Win` 与全量自定义快捷键**：共享纯 Rust `DoubleTapState` 状态机，支持 macOS 双击 `Ctrl`/`Option`/`Shift`/`Cmd` 与 Windows 双击 `Ctrl`/`Alt`/`Shift`/`Win`（以及单敲 `Win`/`RWin`），开放全量面板动作快捷键自定义、实时系统冲突检测与一键互换/重置。
- **04 · 划词直通、翻译风格定制、永久短语与智能剪贴板（`v0.17.0`）**：跨原生应用、浏览器及 Electron/VS Code 抓取选区文本或最多 32 个文件（`tr` + `⌘↵` / `Ctrl+↵` 原位替换，自动清洗 `<think>` 并支持标准/技术文档/润色预设与自定义提示词）；永久短语支持 `{{date}}`/`{{clipboard}}` 变量。剪贴板升级全文检索、后台离线截图 OCR 与存量自动回填、顶部类型筛选条与 `kind:`/`size:`/`time:`/`app:` `Tab` 补全、中文单字搜图与自动语义搜索、时间排序、来源应用图标与缩略图、90s 敏感自动过期（置顶豁免）、默认关闭提示音与轻提示降噪、`Backspace`/`Del` 职责分离，以及多选合并与图文混贴（RTFD/`CF_HTML`）。
- **05 · 毫秒离线 AI 搜图（`img`）、Personal Agent 2.0、Mira 与无头 CLI（`v0.17.0`）**：显式 `img <关键词>` 收口至 310 MB 纯文本塔（**省 555 MB 内存**）并解耦文本/图片语义通道（27.8 GB / 3 万图实库并发 **`69.6 ms`** 返 48 条，峰值内存降 **69%**），支持滚底动态扩容 `48 → 240`。Agent 2.0 复用核心 `Mode::All` 融合排序并透出本地修改时间/大小与当前日期上下文、内置 **Mira 一键自动发现**与无限模型切换、opt-in SSRF 隔离 `web_search`/`web_fetch`、无头 JSON CLI（`lumen search --json` / `lumen agent run --json`）、`@` 搜文件与拖拽附件，以及可选 **局域网与 Tailscale HTTP**。
- **06 · 窗口互换轮换（`win swap`/`rotate`）、电池优先 Schema v6 与 8 国原生界面**：支持随时关闭「启用文件索引」总开关将 Windows 内存直降 **95%**；新增 `win swap`/`rotate` 与 6 组可选全局分屏热键、5 大分类 `?` 命令面板与 30 秒动效速览，集成 `PowerPolicy` + E-core / EcoQoS、Schema v6 / NTFS MFT 加速、Alfred/Raycast 导入与 8 国原生界面。

---

<a id="comparison"></a>
## 诚实对比与取舍

| 能力维度 | **Lumen** | Spotlight | Raycast | Alfred | Everything (Win) |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **支持平台** | **macOS 14+ &amp; Win 10/11** | 仅 macOS | macOS + Win（测试/付费） | 仅 macOS | 仅 Windows |
| **协议与费用** | **MIT · 永久免费 $0** | 系统内置 | 基础免费 / Pro &amp; AI 付费 | Powerpack 付费 | 闭源免费软件 |
| **全盘速度与内存** | **0.36–0.93 ms**（50 万文件 `42.6–70.1 MiB`） | 新建/中文索引常偏慢 | 依赖 Spotlight/基础索引 | 依赖 Spotlight | **亚毫秒 NTFS MFT** |
| **打开/保存弹窗秒切** | **原生内置** | 无 | 无 | 无 | 需配 Listary 等第三方 |
| **离线本地 / 局域网 / Tailscale AI 与搜图** | **内置（Gemma 2 / Ollama / LAN 与 Tailscale）** | 绑定系统/云端 | 需付费订阅或 BYOK | 仅靠工作流扩展 | 无 |
| **图文多选剪贴板历史** | **内置（默认关闭 · RTFD/`CF_HTML`）** | 无 | 基础 / Pro 历史 | Powerpack 付费 | 无 |
| **资源管理器空格 QuickLook** | **原生内置（Windows）** | 仅 macOS 访达 | 无 | 无 | 需装第三方 QuickLook |
| **原生中文拼音/双字加速** | **原生内置** | 部分支持 | 基础支持 | 需装扩展 | 需装外挂插件 |
| **500+ SaaS 插件商店** | **无**（支持 MCP 与快链） | 无 | **生态最全** | **海量工作流** | 无 |

**什么时候不该换掉你手里的工具？**
- **重度依赖 Raycast / Alfred 的数百个第三方 SaaS 扩展**（Linear、Jira、Figma、Notion）：完全不需要卸载，把它们留在 `⌘Space`，把 Lumen 绑成 `⌥Space` 共存即可。
- **macOS 代码签名现状**：社区版目前为自签名，未购买 Apple 付费公证，首次安装需要使用 `--no-quarantine` 或执行一次 `xattr`。
- **Linux 桌面**：共享 Rust 核心与 CLI 已通过 Linux `x86_64` CI（Phase 0），原生 Linux GUI 桌面端尚未发布（桌面应用目前支持 `macOS 14+` 与 `Windows 10/11 x64`）。

---

<a id="also-from-surfire"></a>
## 同系列开源项目（Also from Surfire）

- **[Surfire/Vela](https://github.com/Surfire/Vela)** — 开源（AGPL-3.0 + MIT Protocol）不黑屏 120Hz 原生虚拟副屏与零 VPN 远程桌面，覆盖 **macOS、Windows 与 Android**（含原生 Desktop Viewer 桌面查看端），支持自适应 HiDPI 虚拟副屏、中文输入法 Unicode 桥接、生物识别远程解锁，以及 QUIC/`iroh` P2P 与 USB-C 直连。

---

## 从源码构建与相关文档

<details>
<summary>展开本地构建命令、测试入口与完整文档索引</summary>

```sh
# macOS (Rust + Swift 5.10+ / Xcode Command Line Tools)
scripts/build-app.sh
open target/Lumen.app

# Windows (PowerShell + Rust + WebView2)
cargo test --manifest-path windows/Cargo.toml --locked
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-win-installer.ps1
```

- **工程与使用文档**：[系统架构](../ARCHITECTURE.md) · [基准协议](../BENCHMARK.md) · [兼容说明](../COMPATIBILITY.md) · [离线 Gemma 2](../offline-gemma.md) · [多模态搜图](../offline-image-search.md) · [升级与回滚](../UPGRADING.md) · [更新日志](../../CHANGELOG.md) · [Wiki 文档](https://github.com/Surfire/Lumen/wiki)

</details>

## Star History

<a href="https://www.star-history.com/#Surfire/Lumen&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
 </picture>
</a>

## 开源协议与商标声明

- **源代码**：采用 [MIT License](../../LICENSE) 开源。项目在早期独立构建时曾受到 Tinycast、Oil Find、DigUp 与 Luminator Index 的启发。
- **名称与官方图标**：Lumen 名称及官方折纸鹿图标为 Surfire 保留商标。MIT 许可证不授予商标使用权，第三方不得暗示官方来源或背书。（官方资产含 `app/Assets/`、`windows/assets/` 与 `assets/readme/lumen-logo.png`。）

## 星标趋势（Star History）

<a href="https://www.star-history.com/#Surfire/Lumen&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
    <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
  </picture>
</a>
