# Lumen 跨平台功能对齐矩阵（Parity Matrix）

> **基线版本**：**`v0.15.0` 正式版（build 94，`main`）**。  
> **严格分层口径**（绝不将 CI 绿灯等同于真实桌面验收）：
> - **CI 自动化门禁**：代码已合入主干，并通过 macOS (`verify` / `verify-macos-intel`)、Windows (`verify-windows`) 与 Linux Phase 0 核心 CI、Rust 单测、Swift 属性集 / `node --test` 自动化回归。
> - **目标系统实机验收**：在真实 macOS（Apple Silicon 主力）与真实 Windows 11 桌面/RDP 环境中完成交互、云盘零下载或安装升级实测；若仅完成自动化验证尚未实机点测，则明确标为 **待实机验收**。

相关文档：[Windows 演进路线图](WINDOWS_ROADMAP.md) · [插件命令协议](PLUGIN_PROTOCOL.md) · [核心架构说明](../ARCHITECTURE.md) · [性能基准协议](../BENCHMARK.md) · [兼容性说明](../COMPATIBILITY.md)

---

## 0. 版本里程碑总览

| 里程碑 | 范围摘要 | CI 自动化门禁 | 目标系统实机验收 (macOS / Windows 11) |
| :--- | :--- | :--- | :--- |
| **`v0.8.0` – `v0.9.0`** | 共享 Rust SoA 引擎、Windows Win32/WebView2 启动器、统一预览、Quick Switch、UIA 划词、短语与分屏 | 已通过 | macOS & Windows 11 实机已验收 |
| **`v0.10.0` – `v0.11.0`** | `crates/lumen-*` 共享域 crate、mmap 冷启动、Personal Agent 2.0、8 语种、独立 `Win` 键唤醒、Explorer 空格 QuickLook、ECDSA P-256 签名自更新 | 已通过 | macOS & Windows 11 实机已验收（含双卷 USN 恢复实机基准） |
| **`v0.12.0` – `v0.12.1`** | 剪贴板默认关闭与迁移、frecency 哈希化、共享词法融合、中文双字索引、macOS Universal（`arm64` + `x86_64`）、全量自定义快捷键、文件名排除过滤、一键导出脱敏诊断报告、WinHTTP 代理容错与 RDP 剪贴板零竞争 | 已通过（含 `verify-macos-intel`） | macOS & Windows 11 正式版装机已验收 |
| **`v0.13.0` – `v0.14.2`** | `PowerPolicy` 电池治理、`scope_policy_v7` + Schema v6 外置 FTS5、双击修饰键唤醒、opt-in 局域网 HTTP、剪贴板多选/编辑/合并、一键卸载本地 Gemma 2、Windows WebView2 空闲挂起与 5 段唤醒遥测、生产级 NTFS MFT 首建与 USN 交接、便携 ZIP 双制品自更新与 Authenticode 校验、**双端「启用文件索引」独立总开关**、右键一键填入 Open/Save 对话框 | 已通过 | macOS & Windows 11 正式版实机已验收（Win11 空闲内存 `75.3 MiB`、关闭文件索引后工作集 `7.0 MB`） |
| **`v0.15.0`（build 94）** | **解耦式本地 AI 搜图**（纯文本塔省 555 MB、`48 → 240` 动态滚底扩容、文本/图片细锁与双队列解耦、64 KB 流式侧车峰值 RSS `-69%`）、**opt-in Tailscale 家用模型 HTTP 接入**、双端空搜索结果防挤扁与网页回退修复、**Windows Agent `@`/拖拽/重命名/中文 IME/8 语补齐**、**Arke 快速切换**与混合 HiDPI/QuickLook 加固、**NTFS MFT 硬链接与并发对账加固**、**Linux Phase 0 核心与 CLI**、**GitHub SLSA Provenance v1** | **双端 + Linux Phase 0 全绿** | `v0.15.0` 已完成 macOS（27.8 GB 真实库并发搜图 `69.6 ms`）与 Windows 11 正式版发布验收 |

---

## 1. 核心功能逐项对比（CI 与实机分列）

### 1.1 搜索、唤醒交互与性能优化

| 能力项 | macOS 实现 | Windows 实现 | CI 自动化门禁 | 目标系统实机验收 |
| :--- | :--- | :--- | :--- | :--- |
| 百万级 `NameSoA` + `mmap` 热索引、拼音/首字母与多语言应用发现 | `src/name_soa.rs` + C FFI + 本地化 `.lproj` / Finder Alias 解析 | `src/name_soa.rs` + `offline_pinyin_with_spans` UTF-16 汉字精准高亮 | 双端通过 | macOS & Windows 11 实机已验收 |
| 词法多通道融合、最近文件 O(1) 缓存与中文 2 字全文检索 | `search_fusion.rs` + `NameFast::recent_cache` + Schema v6 外置 `content_fts` | `search_fusion.rs` + `ShowProbeJob` + Schema v6 外置 `content_fts` | 双端通过 | macOS & Windows 11 实机已验收 |
| 全局热键、独立 `Win` 键与双击修饰键唤醒 | Carbon `RegisterEventHotKey` + 共享 `DoubleTapState`（双击 `Ctrl/Option/Shift/Cmd`） | `RegisterHotKey` + 独立 `Win` 钩子 + 共享 `DoubleTapState`（双击 `Ctrl/Alt/Shift/Win`）+ `acquire_launcher_foreground` 零点击直打 | 双端通过 | macOS & Windows 11 实机已验收 |
| 面板毫秒级弹出与空闲内存/CPU 治理 | 同步直出面板（`-O` 弹出 `1.49 ms`）+ 移除悬停布局重入 | `WebViewIdleLifecycle` 预热/挂起 + 5 段唤醒计时遥测 | 双端通过 | macOS & Windows 11 实机已验收（Win11 空闲内存 `75.3 MiB`、稳态 CPU `0.00%`） |
| 搜索状态分层、72pt/76px 空结果防挤扁与零结果网页搜索回退 | `PanelGeometry.emptyResultsHeight = 72pt` + 零结果网页搜索行 | 横排 `.empty-state`（`72px`/`76px`）+ 受保护 NTFS 目录不压掉网页搜索回退 | 双端通过（#130 / #158 / #159） | `v0.15.0` 双端已验收 |

### 1.2 索引可靠性、NTFS MFT、总开关与云盘防隐式下载

| 能力项 | macOS 实现 | Windows 实现 | CI 自动化门禁 | 目标系统实机验收 |
| :--- | :--- | :--- | :--- | :--- |
| 云盘仅在线占位保护（被动零下载 + 显式确认取回） | `SF_DATALESS` + `IOPOL_VFS_MATERIALIZE_DATALESS_FILES_OFF` + `O_NOFOLLOW_ANY` | `FILE_ATTRIBUTE_RECALL_*` / `OFFLINE` + `is_disallowed_windows_reparse`（允许已水化 OneDrive `cldflt.sys` 目录钻取） | 双端通过 | macOS iCloud & Windows 11 OneDrive 实机已验收 |
| 生产级首建索引、实时监听与离线恢复 | `FSEvents` 设备级相对流 + 增量对账 | **生产级 NTFS MFT 多线程首建**（硬链接补齐、祖先权限缓存、零 UAC 逐卷回退、有界 2 次启动重试）+ **原子 USN 检查点交接** + `ReadDirectoryChangesW` | 双端通过（#111 / #142） | macOS & Windows 11 双盘 MFT/USN 实机已验收 |
| **「启用文件索引」独立持久化总开关** | `UserDefaults` + 关闭时 `lumen_session_close` 停监听释内存（保留 `.sqlite` 与目录规则） | `WinSettings.file_indexing_enabled` + 热释放内存会话与工作集回收（保留 `.sqlite` 与目录规则） | 双端通过（8 语全绿） | macOS & Windows 11 实机已验收（Win11 热关闭工作集 `138.4 MB → 7.0 MB`） |
| 统一过滤策略（`scope_policy_v7`）、文件名排除与电池节流 | `src/filter_policy.rs` + 自定义目录/扩展名排除 + `PowerPolicy` E-core 节流 | `src/filter_policy.rs` + 自定义目录/扩展名排除 + `PowerPolicy` EcoQoS / `BatterySaver` 抢占 | 双端通过 | macOS & Windows 11 实机已验收 |

### 1.3 预览、Quick Switch / Arke、划词、剪贴板与隐私

| 能力项 | macOS 实现 | Windows 实现 | CI 自动化门禁 | 目标系统实机验收 |
| :--- | :--- | :--- | :--- | :--- |
| 双通道离线预览（`⌘Y`/`Ctrl+Y` 内嵌 + `空格` 浮窗） | 零网络 WebKit + 随机 CSP + PDF 批量偏移页码高亮 | WebView2 隔离网关 + `PreviewSession` 多选上下键连续浏览 + **切 Explorer 标签页句柄校验防旧预览** + **混合 HiDPI `rcWork` 逻辑锚点** | 双端通过（#110 / #138 / #143） | macOS & Windows 11 多屏混合 DPI 实机已验收 |
| 文件弹窗秒切（Quick Switch）、右键一键填入与 **Arke 适配** | `FileDialogBridge` + 后台 `CGWindowList` 探活 + 右键/`⌘K` 一键填入（Save 保原文件名） | `IFileDialog` / `#32770` Z-order 探活 + 右键/`Ctrl+K` 一键填入 + **已运行 Arke 快速切换/显示目标（`100 ms` `WM_COPYDATA`，无感回退 Explorer）** | 双端通过（#110 / #143） | macOS & Windows 11 实机已验收 |
| 剪贴板历史（默认关闭）、独立热键、多选编辑合并与 RDP 防护 | 原生 `ClipboardRowClickView` 多选、行内编辑/合并、忽略应用名单、远程桌面采集跳过 | 独立热键、多选编辑/合并、`CF_HTML` 富文本、忽略应用名单、120ms 防抖避让 `rdpclip.exe` | 双端通过（#87 / #92 / #98 / #127） | macOS & Windows 11（含 RDP）实机已验收 |
| Frecency 哈希化与一键导出脱敏诊断报告 | 本地哈希键 + `crates/lumen-domain/src/diagnostics.rs` 零 PII 环形缓冲导出 | `frecency.json` SHA-256 + `diagnostics.rs` 脱敏报告（含 `llama-server` 4 KiB 脱敏 stderr 尾部） | 双端通过（#85） | macOS & Windows 11 实机已验收 |

### 1.4 Personal Agent、解耦 AI 搜图、Tailscale 网络、多语言与跨平台分发

| 能力项 | macOS 实现 | Windows 实现 | CI 自动化门禁 | 目标系统实机验收 |
| :--- | :--- | :--- | :--- | :--- |
| Personal Agent 2.0 并行多会话与交互对齐 | 共享 `AgentRuntime` + 并行多会话 + 快答首次写审批 + 结构化错误恢复卡片 | 共享 `AgentRuntime` + 并行多会话 + **原生拖拽附件、`@` 异步检索已索引文件、会话重命名、回到底部、中文 IME 组合态保护、按会话独立草稿与完整 8 语本地化** | 双端通过（#131 / #133 / #149） | macOS & Windows 11 实机已验收 |
| **解耦式本地 AI 搜图（`48 → 240` 动态扩容）**、离线 OCR 与模型卸载 | 纯文本塔收口（省 555 MB）+ **`GemmaSearchSession` 三细锁与 `textQueue`/`imageQueue` 解耦** + **64 KB 流式侧车（峰值 RSS `-69%`）** + `48 → 96 → 160 → 240` 零重编码滚底扩容 + Vision OCR + 一键安全卸载 | 纯文本塔 + **`GemmaSearchSession` 三细锁解耦** + **64 KB 流式侧车** + `48 → 96 → 160 → 240` 动态滚底扩容 + WinRT OCR + `uninstall_gemma_assets` 一键安全卸载 | 双端通过（#106 / #141 / #151 / #152） | macOS（29.6k 图库 & 27.8 GB 真实库并发 `69.6 ms`）与 Windows 11（RTX 4070 Ti SUPER）实机已验收 |
| **Opt-in 局域网与 Tailscale 家用 AI 模型 HTTP 接入** | `crates/lumen-net` 默认 `LoopbackOnly`；显式勾选后放行私网/mDNS 及 **Tailscale CGNAT（`100.64.0.0/10`）、Tailscale IPv6 ULA（`fd7a:115c:a1e0::/48`）与 `*.ts.net` MagicDNS（防 DNS 重绑定）** + ATS `ts.net` 定向例外 | 同一 `crates/lumen-net` `LocalHttpPolicy` + WinHTTP 对私网/`.local`/`*.ts.net` 及 Tailscale 网段自动直连绕过系统代理 + 8 语设置说明 | 双端通过（#93 / #157 / #159） | macOS & Windows 11 实机已验收 |
| 8 种界面语言与运行时动态切换 | `LumenLocaleState` 动态热切（含已打开 AI 窗口）+ 8 语 README | `windows/ui/i18n.js` + Inno Setup 6.5+ 8 语安装包 | 双端通过（`check-i18n.py` 全绿） | macOS & Windows 11 实机已验收 |
| 签名自更新、**SLSA Provenance v1** 与安装包分发 | **Universal（`arm64` + `x86_64`）** DMG / ZIP + Homebrew Cask + ECDSA P-256 `.sig` + **GitHub SLSA Provenance v1** | 免 UAC 安装包 + **Portable ZIP 双制品签名自更新** + Authenticode 校验 + ECDSA P-256 `.sig` + **GitHub SLSA Provenance v1**；**WinGet 仍暂缓**（核实非冲突 `PackageIdentifier` 前统一走 GitHub Releases） | 双端通过（#110 / #113 / #145） | `v0.15.0` 密码学验签、SLSA 来源证明、`update-feed` 与双端安装均已通过 |
| **Linux Phase 0（共享核心与 CLI）** | 共享 `crates/lumen-{domain,net,preview}` + `src/` 核心与 `lumen` CLI 在 Linux `x86_64` 原生编译测试（原生桌面 GUI 启动器属后续阶段） | 同共享纯 Rust 核心契约 | Linux `x86_64` CI 已通过（#126） | CLI / 核心层 CI 已通过；Linux 桌面 GUI 尚未纳入当前范围 |

---

## 2. 防分叉工程规则（Anti-Divergence Rules）

1. **核心算法与网络/安全策略单点维护**：查询融合（`crates/lumen-domain`）、双击唤醒状态机、脱敏诊断、局域网/Tailscale HTTP 边界（`crates/lumen-net`）、拼音与 `NameSoA`、Schema v6 FTS5/`content_cjk_bigram`、`scope_policy_v7` 过滤策略、`GemmaSearchSession` 解耦检索与 Agent 审批策略全部沉淀在共享 Rust 层，严禁在 `app/` 与 `windows/` 各自维护行为分叉的副本。
2. **构建与测试共用真源**：macOS 应用构建与 Swift 属性测试统一读取 `scripts/swift-sources.txt`；Windows UI 行为统一覆盖于 `node --test windows/ui/tests/*.test.mjs`；发布签名契约统一由 `scripts/check-release-readiness.py` 与 `scripts/test_release_publish_gate.py` 强制门禁校验。
3. **三层验证分列记录**：编译/静态门禁、自动化行为与受控基准、目标系统实机验收必须分开记录；严禁用 CI 绿灯或交叉编译替代真实 macOS / Windows 11 桌面验证。
