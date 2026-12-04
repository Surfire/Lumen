<p align="center">
  <img src="https://raw.githubusercontent.com/Surfire/Lumen/main/assets/readme/lumen-logo.png" width="64" alt="Lumen Logo">
</p>

<h1 align="center">Lumen Wiki (v0.8.0)</h1>

<p align="center">
  <strong>简体中文使用文档</strong> · <strong>English Documentation</strong><br>
  macOS (Apple Silicon · macOS 14+) &amp; Windows (Windows 10 / 11 x64) 原生极速检索与本地 AI 效率中枢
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

欢迎使用 **Lumen v0.8.0**！如果你刚安装好 Lumen，建议先花 1 分钟浏览 **快速安装与上手**，然后按需查阅各项效率功能：

| 主题分类 | 文档页面 | 你将了解 |
| :--- | :--- | :--- |
| **入门必读** | [快速安装与 1 分钟上手](zh-Getting-Started) | macOS / Windows（安装版与便携版）安装、首次热键与权限配置、自动更新与免重授权 |
| **核心检索** | [全盘检索、拼音与目录作用域](zh-Search-and-Scope) | 全拼/首字母/应用缩写、`kind:`/`ext:`/`path:`/引号语法、`Tab` 面包屑钻取与 `⌘K`/`Ctrl+K` 动作 |
| **极速预览** | [统一文档预览与 Windows 空格 QuickLook](zh-Preview-and-QuickLook) | `⌘Y`/`Ctrl+Y` 持续无抖动内嵌预览、`空格` 浮窗、Windows 资源管理器空格 QuickLook、PDF/Word/Excel/HTML 渲染 |
| **弹窗与划词** | [文件弹窗秒切与划词直通](zh-Quick-Switch-and-Selection) | 打开/保存弹窗 Quick Switch、原生/浏览器/Electron 划词、60 秒剪贴板新鲜度与原位替换 |
| **本地 AI** | [翻译 `tr`、问答 `qa` 与离线以文搜图 `img`](zh-AI-Translation-and-Image-Search) | 12 语种翻译、流式问答、内置 Gemma 2（含 HF-Mirror 与离线导入）、接入 `oMLX`/`Ollama` 与本地 OCR |
| **效率工具** | [常用短语、剪贴板历史与日常工具](zh-Snippets-Clipboard-and-Utilities) | 永久短语库与 `{{date}}`/`{{clipboard}}` 变量、`cb` 图文剪贴板、汇率单位换算、词典、多浏览器书签与个人数据 |
| **窗口与扩展** | [智能分屏 `win`、快捷链接与本地脚本](zh-Window-Management-and-Scripts) | 横竖屏分屏、`win 21`/`70:30`/`121` 自定义比例、网页快捷搜索、`@lumen.*` 本地脚本与 Apple 快捷指令 |
| **范围与安全** | [索引范围、外置盘/NAS 与隐私安全](zh-Indexing-Privacy-and-Volumes) | 默认索引策略（含 Coding Harness 与微信/企微/钉钉/飞书目录）、隐藏目录、外置盘、云盘零下载与密码框隔离 |
| **速查手册** | [全平台快捷键、指令与双端对照表](zh-Shortcuts-and-Commands) | macOS ↔ Windows 完整快捷键映射、全部内置命令前缀与双平台能力对照 |
| **排障进阶** | [常见问题排查与 CLI 进阶](zh-FAQ-and-Troubleshooting) | 首次打开放行、`⌘Space` 绑定、权限重置、索引诊断、模型连接排查与 `lumen` CLI 常用命令 |

> 💡 **高频入门提示**：随时在 Lumen 搜索框输入 **`?`**，即可交互式浏览所有内置指令与快捷链接别名；按 **`Tab`** 可快速补全命令或钻入选中目录。

---

## 🇺🇸 English Documentation

Welcome to the **Lumen v0.8.0** Wiki! Start with **Installation & 1-Minute Setup**, then dive into the workflows you use every day across **macOS** and **Windows**:

| Category | Guide | What You Will Learn |
| :--- | :--- | :--- |
| **Start Here** | [Installation & 1-Minute Setup](en-Getting-Started) | macOS & Windows (Installer / Portable) setup, global hotkey, permissions, updates & local signing |
| **Core Search** | [Whole-Disk Search, Pinyin & Folder Scoping](en-Search-and-Scope) | Multi-keyword search, pinyin/initials/app aliases, `kind:`/`ext:`/`path:`/quotes, `Tab` breadcrumbs & context actions |
| **Previews** | [Unified Document Previews & Explorer QuickLook](en-Preview-and-QuickLook) | Persistent `⌘Y`/`Ctrl+Y` inline preview, `Space` floating window, Windows Explorer Space QuickLook & rich formats |
| **Context Flow** | [Open/Save Quick Switch & Selection Pass-Through](en-Quick-Switch-and-Selection) | Instant Open/Save folder jumping, native/browser/Electron text capture, 60s clipboard freshness & in-place replace |
| **Local AI** | [Translation (`tr`), Q&A (`qa`) & Image Search (`img`)](en-AI-Translation-and-Image-Search) | 12-language translation, streaming Q&A, built-in Gemma 2 (HF-Mirror & offline import), local `oMLX`/`Ollama` & OCR |
| **Daily Kit** | [Snippets, Clipboard History & Daily Utilities](en-Snippets-Clipboard-and-Utilities) | Permanent Snippets with `{{date}}`/`{{clipboard}}`, `cb` rich clipboard, FX & unit math, Dictionary, bookmarks & personal data |
| **Power Flow** | [Window Tiling (`win`), Quicklinks & Local Scripts](en-Window-Management-and-Scripts) | Adaptive tiling, custom split ratios (`win 21`, `70:30`, `121`), web quicklinks, `@lumen.*` scripts & Apple Shortcuts |
| **Scope & Safety** | [Indexing Scope, External Volumes & Privacy](en-Indexing-Privacy-and-Volumes) | Default `scope_policy_v6` (Coding Harnesses & IM folders), hidden folders, USB/NAS, zero cloud downloads & password isolation |
| **Cheat Sheet** | [Cross-Platform Shortcuts, Commands & Parity](en-Shortcuts-and-Commands) | Side-by-side macOS ↔ Windows shortcut map, all built-in prefixes, and platform parity matrix |
| **Help & CLI** | [FAQ, Troubleshooting & CLI Reference](en-FAQ-and-Troubleshooting) | Gatekeeper & signing, `⌘Space` takeover, WebView2/Portable tips, diagnostics, local AI checks & `lumen` CLI commands |

> 💡 **Quick Tip**: Type **`?`** in the Lumen bar at any time to browse all built-in commands and aliases interactively; press **`Tab`** to complete a command or drill down into a selected folder.
