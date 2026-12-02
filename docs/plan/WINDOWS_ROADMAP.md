# Lumen Windows 端跨平台演进路线图（Phase 0–4）

> 本文档锚定于 **`v0.7.2`**（提交 `5ee4eac`），阐述 Lumen 从 macOS 单平台走向 **macOS + Windows 11 双端共享内核** 的工程策略、环境基线与分阶段里程碑。所有规划严格区分 **已验收、已实现 / 待实机验收、目标**（参见 [兼容性说明](../COMPATIBILITY.md) 与 [功能对齐矩阵](PARITY_MATRIX.md)）。

相关文档：[功能对齐矩阵](PARITY_MATRIX.md) · [核心架构决策](../ARCHITECTURE.md) · [性能与质量协议](../BENCHMARK.md) · [macOS v0.4 路线图](ROADMAP.md) · [macOS v0.5 路线图](ROADMAP-v0.5.md)

---

## 1. Monorepo 单仓战略与技术选型

Lumen 采用 **单仓库 Monorepo + 共享 Rust 内核** 演进，拒绝维护独立分支或复制核心算法代码：

```text
Lumen/
├── src/        # 跨平台共享核心（lumen CLI / 静态库 ffi / NameSoA / 拼音 / FTS5 / 范围策略 / 语义）
├── app/        # macOS 专属宿主（Swift / AppKit / SwiftUI），完整保留且零性能/体积回退
└── windows/    # Windows 11 专属原生宿主（Rust windows-rs Win32/COM/UIA/WinRT + 系统 Evergreen WebView2）
```

- **原生薄壳原则**：`windows/` 采用纯原生 `windows-rs` 承载窗口管理、高 DPI 坐标、全局热键、IME 保护、UIA 与 WinRT OCR，界面渲染复用系统内置 **Evergreen WebView2**，**不引入 Electron、Node.js 或第三方扩展商店运行时**。
- **核心边界最小化**：所有平台差异严格收口在 `#[cfg(unix)]` / `#[cfg(target_os = "macos")]` / `#[cfg(windows)]` 及各端宿主层，查询语义、JSON 输出与错误码保持双端一致。
- **6 条反过度防御红线延续**：遵循 [AGENTS.md](../../AGENTS.md) 规范，不在热路径（按击键检索、结果点击）增加派生子进程或冗余校验；仅守卫真实 OS 安全与云盘零下载边界。

---

## 2. 已验证的 Windows 11 开发主机基线

所有 Windows 阶段编译、硬件加速与实机冒烟测试均以下述已验证开发机为准：

| 项目 | 已验证配置 |
| :--- | :--- |
| 主机与工作区 | `surfire-server`（`C:\Projects\Lumen`） |
| 操作系统 | Windows 11（Build `26200`） |
| 处理器与内存 | AMD Ryzen 7 5800X · 64 GB RAM |
| 显卡（Phase 4 Vulkan） | NVIDIA GeForce RTX 4070 Ti SUPER |
| 编译工具链与 SDK | MSVC `14.44` · Windows SDK `10.0.26100.0` |
| WebView2 运行时 | Evergreen WebView2 `158.0.4370.45` |
| Rust 工具链 | Rust `1.100.1`（`x86_64-pc-windows-msvc`） |

---

## 3. 版本里程碑与双端同步节奏

### 里程碑总览

| 版本目标 | 对应阶段 | 当前状态 | 验收提交 / 基线 | 核心交付范围 | 放行门禁 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`v0.7.2`** | 基线锚点 | **已验收（macOS）** | `5ee4eac` | macOS 全量能力基线（`scope_policy_v6`、离线 HTML 预览、`win` 自定义比例分屏、Quick Switch、60s 剪贴板、Electron 划词、独立短语库、Gemma 2 / Vision OCR） | macOS CI 全绿 + 本地冒烟/视觉检查 |
| **`v0.8.0-alpha`** | **Phase 0 + Phase 1** | **已验收** | Phase 0 `316cf60`<br>Phase 1 `f17248c` | 跨平台 Rust 核心硬化、GitHub Actions Windows CI、Windows 卷发现 / 增量监听（`ReadDirectoryChangesW` / USN 变更感知）与云盘占位符防线 | `macos-15` + `windows-latest` 双 CI 全绿；`surfire-server` 真实 OneDrive 零下载通过 |
| **`v0.8.0`** | **Phase 2** | **已验收** | `b802202` | `windows/` Win32 + WebView2 启动器 MVP、统一离线预览分流（`Ctrl+Y` / `空格`）与标准文件弹窗 Quick Switch | Windows 首帧响应 < 100 ms、IME/多屏 DPI/预览隔离/Quick Switch 实机通过 |
| **`v0.9.0`** | **Phase 3** | **已验收** | `024ecfd` | 划词/Explorer 选中直通（含 Electron/Chromium UIA）、60 秒剪贴板防复活、独立动态短语库、自定义比例智能分屏 `win`、本地汇率（FX）、多浏览器书签与 7 标签页设置窗 | 端到端效率工作流实机回归 + 敏感输入零泄露验证 |
| **`v1.0.0`** | **Phase 4** | **已验收（`surfire-server` 实机通过）** | 合入 `main`（`surfire-server` 实机验收） | Vulkan + CPU AVX2/SIMD 本地 Gemma 2（`tr`/`qa` + `img` 以文搜图）、`Windows.Media.Ocr`、WIC 缩略图、可选 MFT 提速服务、Inno Setup 安装包、Winget 与 SHA-256 自更新 | 实机通过 Vulkan/AVX2 探测、WinRT OCR/WIC、OneDrive 零下载、MFT 回退、Inno Setup 6.7.3 干净安装/升级/卸载（865 MB 权重与 `llama-server.exe` 保留按需下载） |

### 双端同步节奏（Sync Cadence）

1. **同源核心单轨推进**：凡涉及 `src/` 的新格式解析、排序策略、`scope_policy` 规则及 CLI/FFI 协议更新，必须在同一提交周期内同时通过 `.github/workflows/ci.yml` 的 `verify`（`macos-15`）与 `verify-windows`（`windows-latest`）。
2. **macOS 与 Windows 版本号协同**：共享同一版本号序列，macOS `app/` 在 Phase 0–4 期间继续演进与缺陷修复，不因 Windows 适配冻结主线质量。
3. **先内核后外壳、先边界后扩展**：Phase 1 先于 Phase 2 验证真实磁盘与云盘边界，Phase 3 补齐高频交互效率闭环，Phase 4 再引入 GPU 向量、WinRT OCR 与可选提速服务；未在 `surfire-server` 实机验收的能力不提前宣称已验收。

---

## 4. 分阶段实施细节

### Phase 0：跨平台核心硬化与双端 CI（`v0.8.0-alpha` 前置）— **已验收**（`316cf60`）

- **OS 符号隔离**：将 `src/` 中所有 `libc`、`std::os::unix::*`、`FSEvents`、`kqueue`、`UnixStream`/`UnixListener`、`getfsstat` 与 `sysctlbyname` 精确收口至 `#[cfg(unix)]` / `#[cfg(target_os = "macos")]`，消除 `x86_64-pc-windows-msvc` 下的编译报错与静态检查警告。
- **Windows 云盘与写锁底层适配**：
  - 在 `src/platform.rs` 实现基于 Windows 文件属性位（`FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` `0x0040_0000`、`FILE_ATTRIBUTE_RECALL_ON_OPEN` `0x0004_0000`、`FILE_ATTRIBUTE_OFFLINE` `0x0000_1000`）的占位符判定及 `open_local_checked` 先验+复验安全读取，拒绝未授权重解析点（`FILE_ATTRIBUTE_REPARSE_POINT` `0x0000_0400`）。
  - 在 `src/lib.rs` 基于 Rust 标准库 `File::try_lock()` 实现 Windows 索引写锁租约，保持与 Unix `flock` 一致的争用错误语义；在 `src/scope_paths.rs` 兼容 `USERPROFILE`、盘符路径及 Windows 系统噪声目录过滤（如 `C:\Windows`、`$Recycle.Bin`、`System Volume Information`）。
  - 保留 `src/local_openai.rs` 本机 HTTP 回环（`127.0.0.1` / `localhost` / `[::1]`）原生可用；将 `src/gemma.rs` Windows 默认资产路径映射至 `%LOCALAPPDATA%\Lumen\Gemma2`；修复 FFI/CLI 测试中的 Unix 临时目录与 Shell 夹具依赖。
- **双端持续集成**：`.github/workflows/ci.yml` 保留 macOS `verify` 作业并新增 `verify-windows`（`windows-latest`），强制执行 `cargo fmt --check`、`cargo clippy --locked --all-targets -- -D warnings` 与 `cargo test --locked`。

### Phase 1：Windows 磁盘卷枚举、增量监听与云盘实测（`v0.8.0-alpha`）— **已验收**（`f17248c`）

- **卷拓扑与文件身份**：枚举本地固定卷与可移除卷，基于卷序列号与 `FILE_ID_INFO` 建立稳定文件身份与展示路径规范化；默认排除系统目录、网络映射盘及伪卷。
- **实时变更与 USN 增量感知**：实现 `ReadDirectoryChangesW` 异步目录监听与队列溢出安全重扫机制（结合卷 USN 变更游标校正断线期间增删改），确保目录树改名或队列溢出时只对受影响子树重扫而不误删已有索引与向量。
- **真实云盘守卫验收**：在 `surfire-server` 上使用真实 OneDrive 按需文件（Files On-Demand）与 iCloud for Windows 验证「仅索引文件名、零字节拉取、云端逐出后即时回退占位态」。

### Phase 2：Win32/WebView2 启动器 MVP、统一预览与 Quick Switch（`v0.8.0`）— **已验收**（`b802202`）

- **原生启动器壳体**：在 `windows/` 基于 `windows-rs` 构建无边框高 DPI 浮窗、全局热键注册（支持系统冲突实测而不硬编码禁用常用组合键）、中英文 IME 组字防误触以及进程内 FFI / 常驻 `lumen` 检索接入。
- **搜索闭环对齐**：WebView2 界面完整支持名称/拼音/正文/目录 `Tab` 作用域面包屑、目录别名、`Ctrl+K` 动作菜单、开始菜单/UWP 应用启动、本地文件「直接打开 / 在资源管理器中显示」切换以及常规内置计算与网页快捷搜索。
- **统一离线预览分流**：对齐 `Ctrl+Y`（内嵌预览）与 `空格`（浏览态独立浮窗）；复用 Rust 离线文档解析能力，在严禁外网请求且注入严格 CSP（`script-src 'none'`、`connect-src 'none'`）的本地隔离 WebView2 视图中渲染 Markdown、HTML、Word、多工作表 Excel 高亮、代码与 PDF 全文定位，图片按真实像素纵横比自适应面板。
- **文件弹窗快速切换（Quick Switch）**：识别标准 `IFileDialog` 与经典 `#32770` 打开/保存对话框，置顶当前打开的资源管理器目录与固定目录；Open 弹窗直达并选中目标文件，Save 弹窗仅切换目录且绝不覆盖已有文件名，全程零剪贴板污染且焦点转移时安全中止。

### Phase 3：核心效率工作流全量对齐（`v0.9.0`）— **已验收**（`024ecfd`）

- **划词 / 选文件上下文与 60 秒剪贴板**：通过 Windows UI Automation（`IUIAutomation`）按需读取前台选区（含 Electron / Chromium 按需无障碍激活与 `IsPassword` 硬阻断）及 Explorer 选中文件；接入 `AddClipboardFormatListener` 零轮询监听剪贴板变更计数，实现 60 秒新鲜度窗口、敏感标记过滤、消费防复活及 `Ctrl+Shift+Backspace` 一键剥离上下文。
- **独立私密常用短语库**：在 `%LOCALAPPDATA%\Lumen\Snippets\snippets.json`（当前用户私有 ACL + 原子写入）保存永久短语，支持短别名、单遍非递归变量展开（`{{date}}`、`{{time}}`、`{{datetime}}`、`{{clipboard}}`）与主页置顶。
- **自定义比例智能分屏 `win`**：共享 `win 21` / `win 12` / `win 73` / `win 121` / `win 2:1` / `win 70:30` / `win restore` 比例语法，按 `GetMonitorInfoW` 工作区矩形与每显示器 DPI 执行 `SetWindowPos` 及最小窗口宽度二次 `reflow`，严守 UIPI 权限边界。
- **扩展工具对齐**：移植本地缓存汇率换算（`CurrencyRateStore` 0ms 本地计算并继承系统代理）、多浏览器书签（Chrome / Edge / Brave / Vivaldi / Arc / Firefox）按 `mtime` 增量索引、本地词典释义、本地受控脚本命令以及 7 标签页原生设置窗口。

### Phase 4：本地多模态 AI、可选 MFT 服务与正式发布（`v1.0.0`）— **已验收（`surfire-server` 实机通过 · 合入 `main`）**

- **本地 Gemma 2 Vulkan + CPU 推理**：在 `src/gemma.rs` 实现跨平台 loopback TCP + Bearer 认证与 Job Object 托管 `llama-server.exe`（Vulkan GPU 与 CPU AVX2 自动回退），在 `windows/src/gemma_runtime.rs` 实现硬件探测、固定 SHA-256 资产校验与 WinHTTP 断点/取消下载；复用 `f16` 矩阵缓存与 z-score 自适应门控，交付文本语义检索与 `img <关键词>` 离线以文搜图（`surfire-server` 实机验证 RTX 4070 Ti SUPER Vulkan / AVX2 探测、SHA-256 校验与 loopback 托管测试；865 MB 权重与 `llama-server.exe` 为用户设置页按需下载，自动化 smoke 未实际联网拉取完整权重）。
- **离线图像 OCR 与 WIC 缩略图**：在 `src/ocr_windows.rs` 调用 WinRT `Windows.Media.Ocr` 异步抽取本地图片文字写入 `content_fts`，在 `src/image_decode.rs` 接入 Win32 WIC 原生缩略图编码，严守零云端占位下载并在设置页提供开关与语言包状态（`surfire-server` 实机验证 `en-US`/`zh-Hans-CN` 往返 OCR 与 WIC 缩略图编码）。
- **可选 MFT 提速服务（Opt-in）**：在 `windows/src/mft.rs` 提供面向固定 NTFS 卷的可选零 UAC MFT/USN 枚举，未启用或权限不足时无感回退至 Phase 1 标准用户态枚举与监听；并在设置页以折叠高级面板呈现各卷状态（`surfire-server` 实机验证 4 卷枚举与回退，OneDrive 示例样本 `4194336 -> 4194336` 零水合）。
- **安装、分发与自更新**：构建 **Inno Setup** 安装程序（`windows/installer/lumen.iss`，默认每用户无 UAC 安装、WebView2 检测、开机自启与干净卸载）、**Winget `1.6.0`** 清单与 `scripts/build-win-installer.ps1`；通过 `windows/src/updater.rs` 与设置页「软件更新」卡片提供 HTTPS 清单检查与 SHA-256 校验安装流（已在 `surfire-server` 完成 Inno Setup `6.7.3` 安装包构建及静默安装/升级/卸载与安装包 `--smoke` 验证，并完成安装后 4 项截图视觉 QA）。
