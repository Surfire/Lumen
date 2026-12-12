# Lumen macOS 与 Windows 功能对齐矩阵（Parity Matrix）

> **基线版本**：**`v0.12.0` 正式版（`main`）**。  
> **严格分层口径**（绝不将 CI 绿灯等同于真实桌面验收）：
> - **CI 自动化门禁**：代码已合入主干，并通过 macOS (`verify`) + Windows (`verify-windows`) CI、Rust 单测、Swift 属性集 / `node --test` 自动化回归。
> - **目标系统实机验收**：在真实 macOS Apple Silicon 与真实 Windows 11 桌面/RDP 环境中完成交互、云盘零下载或安装升级实测；若仅完成自动化验证尚未实机点测，则明确标为 **待实机验收**。

相关文档：[Windows 演进路线图](WINDOWS_ROADMAP.md) · [核心架构说明](../ARCHITECTURE.md) · [性能基准协议](../BENCHMARK.md) · [兼容性说明](../COMPATIBILITY.md)

---

## 0. 版本里程碑总览

| 里程碑 | 范围摘要 | CI 自动化门禁 | 目标系统实机验收 (macOS / Windows 11) |
| :--- | :--- | :--- | :--- |
| **`v0.8.0` – `v0.9.0`** | 共享 Rust SoA 引擎、Windows Win32/WebView2 启动器、统一预览、Quick Switch、UIA 划词、短语与分屏 | 已通过 | macOS & Windows 11 实机已验收 |
| **`v0.10.0` – `v0.11.0`** | `crates/lumen-*` 共享域 crate、mmap 冷启动、Personal Agent 2.0、8 语种、独立 `Win` 键唤醒、Explorer 空格 QuickLook、ECDSA P-256 签名自更新 | 已通过 | macOS & Windows 11 实机已验收（含 `v0.11.0` GA 发版与双卷 USN 恢复实机基准） |
| **`v0.12.0` 工程治理（Phase 0–4）** | Windows 剪贴板默认关闭与迁移横幅、frecency 哈希化、快答首次写审批、共享 Rust 词法融合、Windows `query_gen`/`expected_id` 防错位、O(1) 最近文件与零重建双字中文索引、唤醒/Markdown 瘦身、发布签名 fail-fast、诊断分层与 macOS 动态多语言 | **Phase 0–4 全部合入全绿（PR #63–#77）** | `v0.12.0-rc.1` / `v0.12.0-rc.2` 已双端安装并通过维护者放行进入 `v0.12.0` 正式版 |

---

## 1. 核心功能逐项对比（CI 与实机分列）

### 1.1 搜索、排序与性能优化

| 能力项 | macOS 实现 | Windows 实现 | CI 自动化门禁 | 目标系统实机验收 |
| :--- | :--- | :--- | :--- | :--- |
| 百万级 `NameSoA` + `mmap` 内存热索引与拼音/首字母 | `src/name_soa.rs` + C FFI | `src/name_soa.rs`（进程内） | 双端通过 | macOS & Windows 11 实机已验收 |
| 词法多通道融合（名称占满不挤掉正文命中） | `crates/lumen-domain/src/search_fusion.rs`（FFI） | `crates/lumen-domain/src/search_fusion.rs` | 双端通过（PR #68） | macOS & Windows 11 自动化通过；桌面体感待 `rc.2` 复核 |
| 最近文件 O(1) 缓存与本地可用性一致 | `nameLane` + `NameFast::recent_cache` | 非阻塞唤醒 + `ShowProbeJob` 异步补齐 | 双端通过（PR #71） | 100k 受控基准通过；桌面冷/热开窗待 `rc.2` 实测 |
| 中文 2 字全文检索与亚毫秒级查询可中断 | `content_cjk_bigram` + `lumen_session_interrupt` | `content_cjk_bigram` + `search_cancellable` | 双端通过（PR #72） | 8,072 篇受控基准通过；连续打字中断与真实语料体积待 `rc.2` 实测 |
| 查询代次防旧回包覆盖与回车防误开 | `LauncherModel` 代次校验 | `query_gen` / `results_gen` / `expected_id` + `node --test` | 双端通过（PR #69） | 15 项 JS 时序单测通过；Windows 实机 IME 连打待复测 |
| 搜索状态分层（无匹配 / 建库中 / 范围受限 / 引擎异常）与同名父目录消歧 | `LauncherViews` `!canSearch` + 最短消歧父目录 | `SearchDiagnostic` + 最短消歧父目录 + `[第 N 页 · ]` 摘要 | 双端通过（PR #76，Swift 15 套 + Win 275 项 + Node 15 项） | `v0.12.0-rc.2` 已双端装机验收放行 |

### 1.2 索引可靠性与云盘防隐式下载

| 能力项 | macOS 实现 | Windows 实现 | CI 自动化门禁 | 目标系统实机验收 |
| :--- | :--- | :--- | :--- | :--- |
| 云盘仅在线占位保护（被动零下载 + 显式确认取回） | `SF_DATALESS` + `IOPOL_VFS_MATERIALIZE_DATALESS_FILES_OFF` + `O_NOFOLLOW_ANY` | `FILE_ATTRIBUTE_RECALL_*` / `OFFLINE` + `symlink_metadata` 重解析点拦截 | 双端通过 | macOS iCloud & Windows OneDrive 实机已验收 |
| 实时变更监听与离线重启恢复 | `FSEvents` + 增量对账 | `ReadDirectoryChangesW` + 按卷 USN 独立恢复 + 索引调度与设置刷新解耦 | 双端通过（PR #63） | Windows 11 双盘重启与双连保存实机已验收 |
| 低电量 / 省电模式抢占后台向量计算 | 热压/电源节流退避 | `BatterySaver` 立即中断并保留 `pending` 队列 | 双端通过（PR #67） | 自动化回归通过；Windows 笔记本真省电模式待实测 |

### 1.3 预览、Quick Switch、划词、剪贴板与隐私

| 能力项 | macOS 实现 | Windows 实现 | CI 自动化门禁 | 目标系统实机验收 |
| :--- | :--- | :--- | :--- | :--- |
| 双通道离线预览（`⌘Y`/`Ctrl+Y` 内嵌 + `空格` 浮窗） | 零网络 WebKit + 随机 CSP + PDF 命中页高亮 | WebView2 隔离网关 + 连续滚动 PDF + Explorer 空格 QuickLook | 双端通过 | macOS & Windows 11 实机已验收 |
| 文件弹窗秒切（Quick Switch） | `FileDialogBridge`（支持沙盒弹窗） | `IFileDialog` / `#32770` + Explorer 当前窗口路径 | 双端通过 | macOS & Windows 11 实机已验收 |
| 划词上下文与 60s 新鲜剪贴板直通 | `SelectionContextBridge` + 60s 剪贴板（独立于持久化历史） | UIA 划词 + 60s 新鲜剪贴板与持久化历史解耦 | 双端通过（PR #65） | macOS 实机已验收；Windows 实机 `rc.1` 装机验证配置迁移 |
| 剪贴板历史默认关闭与无损升级迁移 | 默认关闭 + `0o700`/`0o600` | 默认关闭 + `v0.11.0` 老用户一次性迁移横幅 + 异步合并写盘 | 双端通过（PR #65） | Windows 11 `rc.1` 升级实测配置状态已核验；横幅点击交互待实机点测 |
| 本地使用频率（Frecency）隐私存储 | 仅本地哈希键 | `frecency.json` SHA-256 哈希化 + 历史明文一次性迁移清理 | 双端通过（PR #66） | Windows 11 `rc.1` 升级实测 5/5 条目全哈希 |

### 1.4 Personal Agent、多模态 AI、多语言与分发

| 能力项 | macOS 实现 | Windows 实现 | CI 自动化门禁 | 目标系统实机验收 |
| :--- | :--- | :--- | :--- | :--- |
| Personal Agent 2.0 与快答首次写审批（`LauncherQuick` → `Ask`） | 共享 `AgentRuntime` + 独立 AI 窗口 + 流式 Markdown MRU 缓存 | 共享 `AgentRuntime` + 独立 WebView2 AI 窗口 | 双端通过（PR #67 / #73） | 引擎单测与流式基准通过；真实模型端到端审批流待实测 |
| 本地 Gemma 2 语义、以文搜图与离线 OCR | Metal + `CoarseIvf` + Apple Vision OCR | Vulkan/AVX2 + `CoarseIvf` + WinRT `Windows.Media.Ocr` + WIC | 双端通过 | macOS & Windows 11（RTX 4070 Ti SUPER）实机已验收 |
| 8 种界面语言与运行时动态切换 | `LumenLocaleState` 隔离与动态热切（含已开 AI 窗口） | `windows/ui/i18n.js` + 8 语种安装包 | 双端通过（PR #76，Swift 15 套 & i18n 全绿） | `v0.12.0-rc.2` 已双端装机验收放行 |
| 签名自更新与安装包分发 | DMG / ZIP + Homebrew Cask + ECDSA P-256 `.sig`（fail-fast） | Inno Setup 6.5+ 无 UAC 安装包 / Portable ZIP + ECDSA P-256 `.sig`（fail-fast）；**WinGet 暂缓**（因既有 ID 被其他应用占用，核实新 `PackageIdentifier` 前继续使用 GitHub 安装包） | 双端通过（PR #74） | `v0.11.0` / `v0.12.0-rc.1` / `v0.12.0-rc.2` 实机密码学验签、线性 `update-feed` 与双端安装均已通过 |

---

## 2. 防分叉工程规则（Anti-Divergence Rules）

1. **核心算法单点维护**：查询融合（`crates/lumen-domain`）、拼音与 `NameSoA`、FTS5/`content_cjk_bigram`、范围策略与 Agent 审批策略全部沉淀在共享 Rust 层，严禁在 `app/` 与 `windows/` 各自维护一份行为分叉的实现。
2. **构建与测试共用真源**：macOS 应用构建与 Swift 属性测试统一读取 `scripts/swift-sources.txt`；Windows UI 行为统一覆盖于 `node --test windows/ui/tests/*.test.mjs`。
3. **三层验证分列记录**：编译/静态门禁、自动化行为与受控基准、目标系统实机验收必须分开记录；严禁用 CI 绿灯或交叉编译替代真实 macOS / Windows 11 桌面验证。
