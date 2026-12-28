<p align="center">
  <img src="https://raw.githubusercontent.com/Surfire/Lumen/main/assets/readme/lumen-logo.png" width="64" alt="Lumen Logo">
</p>

<h1 align="center">Lumen Wiki (v0.17.0)</h1>

<p align="center">
  <strong>简体中文使用文档</strong> · <strong>English Documentation</strong><br>
  macOS (Universal arm64 + x86_64 · macOS 14+) &amp; Windows (Windows 10 / 11 x64) · 8 语原生极速检索、本地文件 RAG 与 Personal Agent 2.0 个人 AI 助手
</p>

<p align="center">
  <a href="#-简体中文文档导航">简体中文导航</a> ·
  <a href="#-english-documentation">English Guide</a> ·
  <a href="zh-Shortcuts-and-Commands">快捷键速查 (中文)</a> ·
  <a href="en-Shortcuts-and-Commands">Shortcuts (EN)</a> ·
  <a href="https://github.com/Surfire/Lumen/releases/latest">Releases</a> ·
  <a href="https://github.com/Surfire/Lumen/discussions">Discussions</a>
</p>

---

## 🇨🇳 简体中文文档导航

欢迎使用 **Lumen v0.17.0**！如果你刚安装好 Lumen，建议先花 1 分钟浏览 **快速安装与上手**，然后按需查阅各项效率功能：

> **官方视频导览（3 分钟上手）**：
> - [**▶ Lumen v0.15.0 3 分钟实机导览（B 站 · 最新功能全景）**](https://www.bilibili.com/video/BV1KMS7zvEh6/) — 覆盖毫秒级全盘检索、文件弹窗秒切、离线以文搜图 `img` 与 Personal Agent 2.0 核心工作流。
> - [**▶ Lumen v0.9.1 官方新手导览视频（B 站 · 作者原声）**](https://www.bilibili.com/video/BV1r3koznEvo/) — 23 秒全景速览 + 8 章手把手实操，看完只记 3 个键（热键 · `?` · `Tab`），也可在 [官网主页](https://surfire.github.io/Lumen/#demos) 免登录直接播放。

| 主题分类 | 文档页面 | 你将了解 |
| :--- | :--- | :--- |
| **入门必读** | [快速安装与 1 分钟上手](zh-Getting-Started) | macOS / Windows（8 语安装版与便携版）、8 语界面、Alfred/Raycast 一键搬家、完全磁盘权限引导与自动更新 |
| **核心检索** | [全盘检索、拼音与目录作用域](zh-Search-and-Scope) | 全拼/首字母/应用缩写、`s:`/`m:`/`kind:`/`ext:`/`path:` 实时过滤补全、`Tab` 面包屑钻取与 `⌘K`/`Ctrl+K` 动作 |
| **极速预览** | [统一文档预览与 Windows 空格 QuickLook](zh-Preview-and-QuickLook) | `⌘Y`/`Ctrl+Y` 持续无抖动内嵌预览、`空格` 浮窗、Windows 资源管理器空格 QuickLook、PDF/Word/Excel/HTML 渲染 |
| **弹窗与划词** | [文件弹窗秒切与划词直通](zh-Quick-Switch-and-Selection) | 打开/保存弹窗 Quick Switch、原生/浏览器/Electron 划词、60 秒剪贴板新鲜度与原位替换 |
| **本地 AI 与 Agent** | [个人 AI 助手 `ai`、翻译 `tr`、目录 RAG `qa` 与搜图 `img`](zh-AI-Translation-and-Image-Search) | 内置 Personal Agent 2.0（独立 AI 窗口/记忆/技能/MCP/审批 Diff）、量化 ANN 混合 RRF 本地 RAG（Markdown + `[1]` 直跳 PDF 原页）、12 语翻译、多选文件问 AI 与内置 Gemma 2 |
| **效率工具** | [常用短语、剪贴板历史与日常工具](zh-Snippets-Clipboard-and-Utilities) | 永久短语库与 `{{date}}`/`{{clipboard}}` 变量、`cb` 图文剪贴板、汇率单位换算、词典、多浏览器书签与个人数据 |
| **窗口与扩展** | [智能分屏 `win`、快捷链接与本地脚本](zh-Window-Management-and-Scripts) | 横竖屏分屏、`win 21`/`70:30`/`121` 自定义比例、网页快捷搜索、`@lumen.*` 本地脚本与 Apple 快捷指令 |
| **范围、能耗与安全** | [索引范围、外置盘/NAS 与隐私安全](zh-Indexing-Privacy-and-Volumes) | 三档内存预算（70.1 / 42.6 MiB）、默认 NTFS MFT 加速、Schema v6 外置 FTS5、电池优先节流（稳态 `0%`）、`scope_policy_v7`、云盘零下载与密码框隔离 |
| **速查手册** | [全平台快捷键、指令与双端对照表](zh-Shortcuts-and-Commands) | macOS ↔ Windows 完整快捷键映射（含双击修饰键唤醒、单键 `Win`/`RWin`、剪贴板热键与多选拖出/粘贴、`⌘1`–`⌘4`/`Ctrl+1`–`4`）、全部内置命令（含 `tab`、`win swap`/`rotate` 与 `time:`/`size:` 排序）与 v0.17.0 双端能力对照 |
| **排障进阶** | [常见问题排查与 CLI 进阶](zh-FAQ-and-Troubleshooting) | 首次打开放行、电池耗电/完全磁盘权限、图像增量索引进度、高级维护单文件诊断、一键迁移与 `lumen` CLI |

> 💡 **高频入门提示**：随时在 Lumen 搜索框输入 **`?`**，即可交互式浏览所有内置指令与快捷链接别名；按 **`Tab`** 可快速补全命令或钻入选中目录。

---

## 🇺🇸 English Documentation

Welcome to the **Lumen v0.17.0** Wiki! Start with **Installation & 1-Minute Setup**, then dive into the workflows you use every day across **macOS** and **Windows**:

> **Featured Video Walkthroughs (3-Minute Tours)**:
> - [**▶ Lumen v0.15.0 3-Minute Walkthrough (Bilibili)**](https://www.bilibili.com/video/BV1KMS7zvEh6/) — Live walkthrough of millisecond whole-disk search, Open/Save Quick Switch, offline image search (`img`), and Personal Agent 2.0.
> - [**▶ Lumen v0.9.1 Beginner Onboarding Tour (Bilibili · Creator Voiceover)**](https://www.bilibili.com/video/BV1r3koznEvo/) — 23-second overview + 8 hands-on chapters built around 3 keys (Hotkey · `?` · `Tab`), also playable without login on the [official website](https://surfire.github.io/Lumen/#demos).

| Category | Guide | What You Will Learn |
| :--- | :--- | :--- |
| **Start Here** | [Installation & 1-Minute Setup](en-Getting-Started) | macOS & Windows (8-language Installer / Portable), 8 native UI locales, 1-click Alfred/Raycast migration, Full Disk Access guide & updates |
| **Core Search** | [Whole-Disk Search, Pinyin & Folder Scoping](en-Search-and-Scope) | Multi-keyword search, pinyin/initials/aliases, live `s:`/`m:`/`kind:`/`ext:`/`path:` filter autocomplete, `Tab` breadcrumbs & context actions |
| **Previews** | [Unified Document Previews & Explorer QuickLook](en-Preview-and-QuickLook) | Persistent `⌘Y`/`Ctrl+Y` inline preview, `Space` floating window, Windows Explorer Space QuickLook & rich formats |
| **Context Flow** | [Open/Save Quick Switch & Selection Pass-Through](en-Quick-Switch-and-Selection) | Instant Open/Save folder jumping, native/browser/Electron text capture, 60s clipboard freshness & in-place replace |
| **Local AI & Agent** | [Personal Agent (`ai`), Translation (`tr`), Local RAG (`qa`) & Image Search (`img`)](en-AI-Translation-and-Image-Search) | Built-in Personal Agent 2.0 (persistent AI window, Memory, Skills, MCP & diff approvals), quantized hybrid RRF folder RAG (Markdown + clickable `[1]` PDF jumps), multi-file AI handoff, 12-lang `tr` & Gemma 2 |
| **Daily Kit** | [Snippets, Clipboard History & Daily Utilities](en-Snippets-Clipboard-and-Utilities) | Permanent Snippets with `{{date}}`/`{{clipboard}}`, `cb` rich clipboard, FX & unit math, Dictionary, bookmarks & personal data |
| **Power Flow** | [Window Tiling (`win`), Quicklinks & Local Scripts](en-Window-Management-and-Scripts) | Adaptive tiling, custom split ratios (`win 21`, `70:30`, `121`), web quicklinks, `@lumen.*` scripts & Apple Shortcuts |
| **Scope, Power & Safety** | [Indexing Scope, External Volumes & Privacy](en-Indexing-Privacy-and-Volumes) | 3-tier RAM budgets (70.1 / 42.6 MiB), default zero-UAC NTFS MFT, Schema v6 external FTS5, battery-first throttling (`0%` steady), `scope_policy_v7`, zero cloud downloads & privacy guards |
| **Cheat Sheet** | [Cross-Platform Shortcuts, Commands & Parity](en-Shortcuts-and-Commands) | Side-by-side macOS ↔ Windows shortcut map (incl. double-tap modifiers, standalone `Win`/`RWin`, clipboard hotkey & multi-select drag/paste, `⌘1`–`⌘4`/`Ctrl+1`–`4`), all prefixes incl. `tab`, `win swap`/`rotate`, `s:`/`m:`/`time:` filters &amp; sorting, and v0.17.0 parity matrix |
| **Help & CLI** | [FAQ, Troubleshooting & CLI Reference](en-FAQ-and-Troubleshooting) | Gatekeeper & signing, battery & Full Disk Access guidance, incremental image progress, Advanced Maintenance diagnostics, migration & `lumen` CLI |

> 💡 **Quick Tip**: Type **`?`** in the Lumen bar at any time to browse all built-in commands and aliases interactively; press **`Tab`** to complete a command or drill down into a selected folder.
