# Lumen macOS 与 Windows 功能对齐矩阵（Parity Matrix）

> 基线版本：**macOS `v0.7.2`（`5ee4eac`）** ↔ **Windows 11 目标范围：Phase 0–4（`v0.8.0-alpha` → `v1.0.0`）**。  
> 口径说明：区分 **已验收**（已在真实 Windows 11 环境或双端 CI 完成回归验证，附合并提交）、**已实现 / 待实机验收**（代码、UI 与单元测试已就绪，待 `surfire-server` 实机与安装测试后放行）、**等价替代（同语义不同 OS API）** 与 **暂不移植 / 不适用**。

相关文档：[Windows 演进路线图](WINDOWS_ROADMAP.md) · [核心架构决策](../ARCHITECTURE.md) · [兼容性说明](../COMPATIBILITY.md)

---

## 0. 阶段交付与验收总览

| 阶段 | 版本目标 | 当前状态 | 验收锚点提交 | 说明 |
| :--- | :--- | :--- | :--- | :--- |
| **Phase 0** | `v0.8.0-alpha` 前置 | **已验收** | `316cf60` | Rust 核心跨平台抽象、云盘属性位底层守卫、双端 CI |
| **Phase 1** | `v0.8.0-alpha` | **已验收** | `f17248c` | Windows 本地卷枚举、`ReadDirectoryChangesW` / USN 增量监听、真实 OneDrive 零下载 |
| **Phase 2** | `v0.8.0` | **已验收** | `b802202` | `lumen-win` Win32/WebView2 启动器 MVP、统一离线预览与 Quick Switch |
| **Phase 3** | `v0.9.0` | **已验收** | `024ecfd` | UIA 划词、60s 剪贴板、短语库、`win` 分屏、FX、书签、词典、脚本、AI 与设置页 |
| **Phase 4** | `v1.0.0` | **已验收（`surfire-server` 实机通过）** | 合入 `main`（`surfire-server` 实机验收） | Gemma 2 Vulkan（RTX 4070 Ti SUPER）/AVX2 探测与 loopback HTTP + Job Object 托管（865 MB 权重与 `llama-server.exe` 为按需下载，已测 SHA-256 校验与托管流程，自动化 smoke 未联网下载权重）、WinRT `Windows.Media.Ocr`（`en-US` / `zh-Hans-CN`）、WIC 缩略图、可选 MFT 回退（4 NTFS 卷）、Inno Setup 6.7.3 静默安装/升级/卸载 + Winget 1.6.0 + SHA-256 自更新 |

---

## 1. 核心功能逐项对比

### 1.1 搜索、拼音与范围策略

| 能力项 | macOS（`v0.7.2` 状态） | Windows 目标阶段 | Windows 当前状态 | Windows 实现策略与接口对照 |
| :--- | :--- | :--- | :--- | :--- |
| 百万级 SoA 内存热索引（`name_soa` / `name_fast`） | **已实现**（<1 ms 热查询） | **Phase 0 共享 / Phase 2 GUI** | **已验收**（`316cf60` · `b802202`） | 100% 共享 `src/` 纯 Rust SoA 引擎；Phase 0 解决路径分隔与盘符规范化 |
| 汉字、全拼、首字母与多音字匹配 | **已实现**（`src/pinyin.rs`） | **Phase 0 共享** | **已验收**（`316cf60`） | 100% 共享 `src/pinyin.rs` 与高亮区间算法 |
| 多词、`kind:`、`ext:`、路径前缀与 FTS5 全文（Office / PDF / 源码 / HTML） | **已实现** | **Phase 0 共享 / Phase 1–2 PDF** | **已验收**（`316cf60` · `b802202`） | 共享 `docx.rs`、`legacy_office.rs`、`content.rs` 与 SQLite FTS5；PDF 通过既有 `pdf_helper` 协议接入 Windows 提取器 |
| 默认范围策略 `scope_policy_v6`（14 类 Coding Harness + IM 接收文件 + 显式隐藏目录） | **已实现**（`src/scope_paths.rs`） | **Phase 0–1** | **已验收**（`316cf60` · `f17248c`） | 共享策略逻辑与凭据硬拦截；适配 `USERPROFILE`、Windows 系统排除路径（`C:\Windows`、`$Recycle.Bin`、`System Volume Information`）及桌面端微信/企微/QQ/钉钉/飞书默认目录 |
| 文件夹 `Tab` 多层作用域面包屑与目录别名 | **已实现**（`v0.7.0`） | **Phase 2** | **已验收**（`b802202`） | WebView2 顶部搜索栏复用同一 `scope` 请求模型，兼容驱动器盘符与目录别名过滤 |
| 应用搜索与系统动作 | **已实现**（`.app` + 1 级符号链接 + `NSWorkspace` 图标） | **Phase 2–3** | **已验收**（`b802202` · `024ecfd`） | 枚举开始菜单 `.lnk`、桌面快捷方式与 `AppsFolder` / UWP 应用并提取原生图标；接入锁屏、休眠、清空回收站等 Win32 系统动作 |
| 文件默认动作切换（「直接打开」/「在文件管理器中显示」） | **已实现**（`v0.6.4`） | **Phase 2** | **已验收**（`b802202`） | `ShellExecuteExW` 直接打开；`SHOpenFolderAndSelectItems` 在资源管理器打开并选中文件 |

### 1.2 云盘防下载护栏与磁盘变更监听

| 能力项 | macOS（`v0.7.2` 状态） | Windows 目标阶段 | Windows 当前状态 | Windows 实现策略与接口对照 |
| :--- | :--- | :--- | :--- | :--- |
| 云盘按需占位检测（零隐式下载） | **已实现**（`SF_DATALESS` + `IOPOL_VFS_MATERIALIZE_DATALESS_FILES_OFF`） | **Phase 0（底层）/ Phase 1（实机）** | **已验收**（`316cf60` · `f17248c`） | 基于 `MetadataExt::file_attributes()` 检测 `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`（`0x0040_0000`）、`FILE_ATTRIBUTE_RECALL_ON_OPEN`（`0x0004_0000`）与 `FILE_ATTRIBUTE_OFFLINE`（`0x0000_1000`），覆盖 OneDrive / iCloud for Windows / Dropbox / Google Drive |
| 符号链接与重解析点安全读取（`open_local_checked`） | **已实现**（`O_NOFOLLOW_ANY` + 打开后 `fstat` 核验） | **Phase 0** | **已验收**（`316cf60`） | 打开前检查 `symlink_metadata` 拒绝未授权 `FILE_ATTRIBUTE_REPARSE_POINT`（`0x0000_0400`）与占位属性，打开后复验文件大小/修改时间/属性戳防止 TOCTOU 竞态 |
| 本地卷发现与文件身份标识 | **已实现**（APFS 系统/Data 视图去重） | **Phase 1** | **已验收**（`f17248c`） | 枚举本地固定盘与可移除卷（排除网络共享默认全扫与系统伪卷），采用卷序列号 + `FILE_ID_INFO` 标识文件 |
| 实时文件系统变更监听 | **已实现**（`FSEvents` + `kqueue` 孤儿防护） | **Phase 1（基础）/ Phase 4（MFT 可选）** | Phase 1 **已验收**（`f17248c`）<br>Phase 4 MFT **已验收（`surfire-server` 实机通过）** | Phase 1 采用 `ReadDirectoryChangesW` + 溢出后子树重扫与 USN 游标追平；Phase 4 提供可选零 UAC NTFS MFT 提速与自动回退（实机枚举 4 卷并验证回退） |

### 1.3 统一预览与离线渲染

| 能力项 | macOS（`v0.7.2` 状态） | Windows 目标阶段 | Windows 当前状态 | Windows 实现策略与接口对照 |
| :--- | :--- | :--- | :--- | :--- |
| 统一预览分流（`⌘Y` / `Ctrl+Y` 内嵌 + `空格` 独立浮窗） | **已实现**（`v0.6.5`） | **Phase 2** | **已验收**（`b802202`） | 对齐预览状态机：`Ctrl+Y` 切换右侧内嵌预览，浏览态 `空格` 打开自适应独立预览窗 |
| 离线 Markdown / HTML / Word / 多表 Excel / 代码 / PDF 高亮预览 | **已实现**（无网 WebKit + 随机 CSP + `lumen-local://`） | **Phase 2** | **已验收**（`b802202`） | 复用 Rust 解析与渲染数据，在 WebView2 隔离环境禁用外部网络请求、注入严格离线 CSP（`script-src 'none'`、`connect-src 'none'`）与本地受控资源映射，保持相同高亮与表页定位 |
| 图片与媒体预览自适应 | **已实现**（Quick Look + 真实像素纵横比贴合） | **Phase 2（预览）/ Phase 4（WIC 缩略图）** | Phase 2 **已验收**（`b802202`）<br>Phase 4 WIC **已验收（`surfire-server` 实机通过）** | WebView2 离线渲染（严守零云盘拉取）并按像素纵横比计算初始视口高度；Phase 4 增加 `src/image_decode.rs` Win32 WIC 原生缩略图编码（实机 smoke 验证通过） |

### 1.4 文件弹窗快速切换（Quick Switch）

| 能力项 | macOS（`v0.7.2` 状态） | Windows 目标阶段 | Windows 当前状态 | Windows 实现策略与接口对照 |
| :--- | :--- | :--- | :--- | :--- |
| 打开/保存对话框识别与目录秒切 | **已实现**（`FileDialogBridge`，支持沙盒 `openAndSavePanelService`、零 `osascript`、零剪贴板污染） | **Phase 2** | **已验收**（`b802202`） | 探测前台标准 `IFileDialog` / Win32 `#32770` 打开与保存窗口，置顶当前 Explorer 窗口路径与固定目录；Open 模式直达并选中文件，Save 模式仅切换目录不改写原文件名，焦点移出弹窗时安全中止 |

### 1.5 划词上下文、60s 剪贴板与常用短语

| 能力项 | macOS（`v0.7.2` 状态） | Windows 目标阶段 | Windows 当前状态 | Windows 实现策略与接口对照 |
| :--- | :--- | :--- | :--- | :--- |
| 划词与文件管理器选中直通（含 Electron/Chromium） | **已实现**（`SelectionContextBridge` + `AXManualAccessibility` 16 层回溯 + `AXWebArea`） | **Phase 3** | **已验收**（`024ecfd`） | Windows `IUIAutomation` 按需抓取选区（支持 Electron/Chromium 按需开启 UIA 树），聚焦 `IsPassword` 时在探测前硬中止；通过 Shell COM 读取 Explorer 选中文件；支持 `Ctrl+Shift+Backspace` 一键剥离 |
| 60 秒剪贴板智能新鲜度与消费防复活 | **已实现**（`v0.7.1` 基线追踪 + 60s 窗口 + 跳过敏感标记/自身写入） | **Phase 3** | **已验收**（`024ecfd`） | `AddClipboardFormatListener` 仅记变更序号不后台静默读正文；过滤 `ExcludeClipboardContentFromMonitorProcessing` 等敏感标记；消费或主动剥离后抑制当前序号防复活 |
| 独立「常用短语」库与动态变量模板 | **已实现**（`SnippetLibrary`：`0o700`/`0o600`、`{{date}}`/`{{time}}`/`{{datetime}}`/`{{clipboard}}`） | **Phase 3** | **已验收**（`024ecfd`） | `%LOCALAPPDATA%\Lumen\Snippets\snippets.json`（当前用户独占 DACL + 原子写入），共享单遍非递归变量展开规则与主页置顶能力 |

### 1.6 智能分屏、效率扩展与热键/输入法

| 能力项 | macOS（`v0.7.2` 状态） | Windows 目标阶段 | Windows 当前状态 | Windows 实现策略与接口对照 |
| :--- | :--- | :--- | :--- | :--- |
| 自定义比例智能分屏 `win` | **已实现**（`win 21`/`12`/`73`/`121`/`2:1`/`70:30`/`restore` + 二次 `reflow`） | **Phase 3** | **已验收**（`024ecfd`） | 共享比例语法解析器；Win32 `GetMonitorInfoW` 工作区坐标 + 每显示器 DPI 适配 + `SetWindowPos`；严守 UIPI 跨越权限边界拦截 |
| 全局热键注册与冲突检测 | **已实现**（Carbon 实测注册，不硬编码禁用 `⌘Space`） | **Phase 2** | **已验收**（`b802202`） | Win32 `RegisterHotKey` 实测占用并给出清晰状态提示，不预先硬编码封杀组合键 |
| 中文 IME 组字防误触 | **已实现**（`!hasMarkedText()`） | **Phase 2** | **已验收**（`b802202`） | Win32 `WM_IME_*` 与 WebView2 `compositionstart` / `compositionend` 双向守卫 |
| 本地汇率换算 `CurrencyRateStore` | **已实现**（31 币种 0ms 本地算，遵循系统代理） | **Phase 3** | **已验收**（`024ecfd`） | 复用汇率引擎与按日静态更新，WinHTTP 自动继承 Windows 系统代理 |
| 本地多浏览器书签检索 | **已实现**（Chrome/Edge/Brave/Arc/Vivaldi/Dia/Safari） | **Phase 3** | **已验收**（`024ecfd`） | 索引 Chrome / Edge / Brave / Vivaldi / Arc / Firefox 本地书签文件（按 `mtime` 增量更新），无 Safari |
| 词典释义、计算器与内置网页快捷搜索（`g`/`gh`/`wiki`/`map`） | **已实现** | **Phase 2–3** | **已验收**（`b802202` · `024ecfd`） | 网页快捷搜索与离线数学计算随 Phase 2 交付；系统词典在 Windows 改为本地离线词典数据源（Phase 3） |
| 本地脚本命令与系统自动化 | **已实现**（独立脚本目录 + Apple Shortcuts） | **Phase 3（脚本）/ 不适用（Shortcuts）** | Phase 3 脚本 **已验收**（`024ecfd`）<br>Shortcuts **不适用** | Windows 支持用户授权脚本目录（`.ps1`/`.cmd`/`.bat` 有界超时与输出卡片）；Apple Shortcuts 为 macOS 专属能力 |
| 通讯录 / 日历 / 提醒事项按需检索 | **已实现**（默认关闭 + TCC） | **暂不移植** | **暂不移植** | 属 macOS 原生系统隐私数据库能力，Windows 端暂不纳入规划 |

### 1.7 本地 AI、多模态 OCR 与分发

| 能力项 | macOS（`v0.7.2` 状态） | Windows 目标阶段 | Windows 当前状态 | Windows 实现策略与接口对照 |
| :--- | :--- | :--- | :--- | :--- |
| 翻译 `tr` / 问答 `qa`（本地回环 OpenAI + 远端 HTTPS + SSE + 原位替换） | **已实现**（`127.0.0.1`/`::1`/`localhost`/Unix Socket） | **Phase 0（核心）/ Phase 3（UI+替换）** | **已验收**（`316cf60` · `024ecfd`） | `src/local_openai.rs` 原生支持 Windows HTTP 回环（仅显式传入 Unix Socket 路径时返回明确错误）；Phase 3 接入面板与 UIA 文本原位替换 |
| 内置 Gemma 2 文本语义与 `img` 以文搜图 | **已实现**（Metal + `f16` 矩阵缓存 + z-score） | **Phase 4** | **已验收（`surfire-server` 实机通过）** | Windows `llama.cpp` 采用 **Vulkan GPU + CPU AVX2/SIMD** 双后端（Job Object 生命周期托管 + loopback TCP + Bearer 认证）；实机通过 RTX 4070 Ti SUPER Vulkan/AVX2 探测、SHA-256 校验与 loopback 托管测试（865 MB GGUF 权重与 `llama-server.exe` 支持按需下载至 `%LOCALAPPDATA%\Lumen\Gemma2`，自动化 smoke 未联网下载完整权重） |
| 本地离线图像 OCR | **已实现**（Apple Vision OCR） | **Phase 4** | **已验收（`surfire-server` 实机通过）** | 调用 WinRT `Windows.Media.Ocr`（`src/ocr_windows.rs`）提取本地图片文字进 `content_fts`，实机验证 `en-US` 与 `zh-Hans-CN` 语言包及往返识别，严守零云盘下载 |
| 安装包分发与自更新 | **已实现**（DMG / ZIP + Homebrew Cask + 签名自更新） | **Phase 4** | **已验收（`surfire-server` 实机通过）** | Inno Setup 6.7.3 每用户无 UAC 安装包（`windows/installer/lumen.iss`）实机通过静默安装、覆盖升级、卸载及安装后 `--smoke`，配合 Winget 1.6.0 包清单与 `updater.rs` SHA-256 自更新校验流 |

---

## 2. 跨平台安全边界对照

| 安全与隐私红线 | macOS 实现机制 | Windows 等价防线 |
| :--- | :--- | :--- |
| **禁止触发云盘隐式下载** | `SF_DATALESS` + `IOPOL_VFS_MATERIALIZE_DATALESS_FILES_OFF` | `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` / `RECALL_ON_OPEN` / `OFFLINE` 先验及打开后复验 |
| **禁止符号链接/重解析点穿透** | `O_NOFOLLOW_ANY` + `lstat`/`fstat` 身份比对 | `symlink_metadata` 拒绝 `FILE_ATTRIBUTE_REPARSE_POINT`（`0x0000_0400`，除非显式许可的重解析点） |
| **本地 AI 回环隔离** | `127.0.0.1` / `[::1]` / `localhost` / 私有 Unix Socket | `127.0.0.1` / `[::1]` / `localhost`（禁止非回环明文 HTTP；明确拒绝 Windows 上未支持的 Unix Socket 地址） |
| **本地私密存储权限** | `0o700` 目录 + `0o600` 文件（索引、密钥、短语、剪贴板） | `%LOCALAPPDATA%\Lumen` 下设置当前用户独占 DACL 权限 + 原子替换写入 |
| **敏感输入与密码框防泄密** | `AXSecureTextField` 硬阻断 + `nspasteboard` 隐私标记过滤 | UIA `IsPassword` 硬阻断 + Windows 剪贴板敏感/排除历史标记过滤 |
| **跨进程窗口控制边界** | `AXIsProcessTrusted` 显式授权 + `AXUIElementSetMessagingTimeout` | 遵守 UIPI 隔离（不向提权/系统进程注入操作）+ 非阻塞窗口句柄检查 |

---

## 3. 防分叉工程规则（Anti-Divergence Rules）

1. **核心算法单点维护**：名称分词、拼音与多音字、`NameSoA` 压缩索引、FTS5 检索、`scope_policy` 规则、`win` 比例解析、模板变量展开等全部沉淀在 `src/` 或共享契约中，严禁在 `windows/` 与 `app/` 各写一套独立实现。
2. **协议与错误语义双端一致**：`lumen` CLI、`serve` JSONL 与 `ffi` 静态接口返回结构体、字段名和机器可读错误码保持完全一致，不随 UI 语言变化，也不为平台差异擅自改名字段。
3. **双平台 CI 强门禁**：主干任何修改必须同时通过 `.github/workflows/ci.yml` 的 `verify`（`macos-15`）与 `verify-windows`（`windows-latest`），严格执行 `cargo fmt --check`、`cargo clippy --locked --all-targets -- -D warnings` 与 `cargo test --locked`。
4. **精准 `#[cfg(...)]` 边界隔离**：平台专属 API 必须就近收敛到平台模块或最小 `#[cfg(...)]` 区块，禁止用全文件 `#[allow(dead_code)]` 掩盖架构泄漏；严禁在 `app/` 引入 Windows 条件代码，也不在 `windows/` 耦合 macOS 概念。
5. **实机验收为准（不虚标进度）**：`cargo test` 通过仅代表核心与可移植契约就绪；凡涉及云盘占位、WebView2 渲染、Quick Switch、UIA 划词、分屏、Vulkan/OCR 与 Inno Setup 安装包的条目，必须在 `surfire-server` 等真实 Windows 11 环境完成实机回归验证后，才允许升级为「已验收」。
