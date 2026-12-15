# Lumen 架构说明：先返回文件名，再补充正文与语义

本文记录 Lumen（`v0.11+`）现行跨平台架构的模块边界、状态归属与核心不变量。**Lumen 不 fork 第三方启动器，不依赖运行中的其他搜索软件，不使用 Spotlight 或 Windows Search 作为主要索引的隐形替代。**

---

## 一、当前模块调用关系与状态归属表（现行架构）

| 模块 / 路径 | 唯一职责与状态归属 | 明确禁止承担的职责 |
| :--- | :--- | :--- |
| **`crates/lumen-domain/`** | 跨平台纯 Rust 领域算法：词法多通道结果融合（`search_fusion.rs`，消除名称占满挤掉正文命中）、更新签名信封与 SemVer 2.0.0（`update_envelope.rs`）、严模式 Base64 / 加密辅助（`crypto.rs`） | 不引入平台 GUI、磁盘 I/O 或网络调用 |
| **`crates/lumen-net/`** & **`crates/lumen-preview/`** | 共享安全网络校验（回环/HTTPS 边界）与离线 HTML/文档净化渲染原语 | 不绕过宿主零外联 CSP 边界 |
| **`src/`（共享 Rust 核心与 FFI）** | 卷发现、范围策略（`scope_paths.rs`）、云占位零下载读取闸门、增量监听（macOS `FSEvents` / Windows `ReadDirectoryChangesW` + 按卷 USN 恢复）、`NameSoA` + `mmap` 内存热索引与 O(1) 最近文件缓存、FTS5 + 零重建 `content_cjk_bigram` 边表、亚毫秒级查询可中断（`InterruptHandle` / `progress_handler`）、语义/图像向量检索（`CoarseIvf`）、Personal Agent 权限策略单一真源（`agent/policy.rs`，快答 `LauncherQuick` 强制 `Ask` 首次写审批）、静态 C FFI（`ffi.rs` + `include/lumen_core.h`） | 不直接管理原生窗口焦点、IME 或托盘 UI |
| **`app/`（macOS 原生壳，AppKit / SwiftUI）** | 面板生命周期、Carbon 全局热键、IME 组字守卫、`CoreSearchConnection` 双通道调用（`nameLane` 含 `recent` 与 `name`，`textLane` 支持 `lumen_session_interrupt`）、离线内嵌/悬浮预览、Quick Switch 弹窗直切、划词与 60s 剪贴板、多语言动态切换（`LumenLocaleState`）与设置界面；生产与属性测试共用 `scripts/swift-sources.txt` | 不复制 Rust 搜索融合排序或 Agent 写入放行裁决 |
| **`windows/`（Windows 原生壳，Win32 + WebView2）** | Win32 无闪烁唤醒、全局热键（含独立 `Win` 键）、Explorer 空格 QuickLook、独立线程索引调度与状态解耦、UIA 划词、默认关闭的剪贴板历史 + 一次性迁移横幅、SHA-256 哈希化 `frecency.json`、`HostCore` + WebView2 代次一致协议（`query_gen` / `results_gen` / `expected_id`）、`Arc` CoW 逐键瘦身与结构化 `SearchDiagnostic` | 不在 UI 线程执行阻塞 SQLite 查询或用字符串队列覆盖输入框 |
| **`scripts/` & `.github/workflows/`** | 双端 CI 门禁（`verify` / `verify-windows`）、Swift 清单一致性校验、Node UI 行为测试、i18n 校验、ECDSA P-256 发布签名强制 fail-fast、`publish` 串行并发锁与线性 `update-feed` 发布校验 | 不允许缺签名静默绿灯或拿 CI 替代实机桌面验收 |

```text
macOS (AppKit/SwiftUI · C FFI)        Windows (Win32 + WebView2 · Rust in-process)
            │                                             │
            └──────────────┬──────────────────────────────┘
                           ▼
             共享 Rust 引擎 (`src/` + `crates/lumen-*`)
             ├─ 名称 / 路径 / 拼音 / 最近文件 O(1)  ←─ NameSoA + mmap + item_delta
             ├─ 词法融合去重与强弱分层             ←─ crates/lumen-domain/search_fusion
             ├─ 中文双字/多字全文 + 亚毫秒可中断    ←─ content_cjk_bigram + FTS5 + InterruptHandle
             ├─ 本地文本/图像语义与 Personal Agent  ←─ CoarseIvf + AgentRuntime (统一策略)
             └─ 卷发现 → 范围规则 → 增量监听(FSEvents / RDCW+按卷USN) → 安全读取闸门
```

---

## 二、核心架构不变量

### A. 扫描什么，拒绝什么

- 默认自动发现本机可访问的本地卷，从规范化根集合开始。没有白名单时不是“无目录”；配置白名单后限制扫描范围，用户黑名单优先。系统伪卷、递归别名、外部网络挂载、应用私密索引与显式敏感位置不在普通默认扫描中，不因列表优先级意外重新纳入。维护拒绝原因计数，而非向用户展示其他账户的文件名。
- 文件名排除规则（`Scope.filename_filter`）独立于正文过滤，可在双端「设置 → 索引 → 文件名搜索范围 → 高级排除规则…」直接配置，也可在退出写入应用后通过 CLI `lumen index --filename-filter-json '{"deny_extensions":["meta","byte"],"deny_folders":["generated-cache"]}'` 配置（传 `{}` 清空，`lumen status --include-scope` 查看）。扩展名仅匹配文件的最后一个扩展名，目录名按扫描根目录以下的完整路径段匹配（不会因扫描根目录自身同名误杀整个索引），均忽略 ASCII 大小写，原有隐私规则仍然生效。
- macOS 不把 APFS 系统卷与 Data 视图重复计数；Windows 枚举本地固定卷并按卷独立保存和回放 USN 变更日志（单卷日志失效不拖累其他卷全扫）。文件身份采用卷 + 文件标识 + 代际元信息，展示路径是成员关系，不把路径规范化当成跟随符号链接的授权。
- 事件通知用于调度，不能当成完整操作日志。`FSEvents` / `ReadDirectoryChangesW` 丢失、目录掉线或游标失效后，对受影响范围重扫并按批次提交，不能将暂时不可读当作已删除。

### B. 为什么不触发云文件隐式下载

名字与文件字节走不同入口。OneDrive、iCloud Drive、Dropbox、Google Drive 等云盘目录允许索引 OS 已公开的名字，但名字可见不是文件已下载的证明。

| 判断 | 枚举和结果 | 正文、预览、哈希、向量 |
| :--- | :--- | :--- |
| 可见的仅在线占位文件 | 保存名称与占位状态 | **被动路径禁止打开**，不取缩略图，不令解析子进程另行打开 |
| 不能安全展开的目录 | 保存目录本身，并计覆盖缺口 | 不强制遍历，不猜测其子文件 |
| 确认本地且受内核属性守卫 | 可搜索名称 | 在大小、格式和权限预算内解析；云文件被逐出时立即退回仅名称 |
| 提供商状态未知，或系统保护不可用 | 可证明安全的元数据仍可索引 | **保守跳过**；不以路径名、大小、扩展名或“打开试试”推断可读 |

- **macOS**：`SF_DATALESS` + `IOPOL_VFS_MATERIALIZE_DATALESS_FILES_OFF` + `O_NOFOLLOW_ANY` + 打开后 `fstat` 核验。
- **Windows**：`FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` / `FILE_ATTRIBUTE_RECALL_ON_OPEN` / `FILE_ATTRIBUTE_OFFLINE` + `symlink_metadata` 重解析点检查 + 打开后时间戳/大小复验。
- **被动 vs 显式取回**：上述保护覆盖所有被动路径（索引、搜索、排序、自动跟随预览）；只有当用户显式主动确认取回或打开时，才由系统/用户确认流程按需同步。

### C. 从输入到结果

- **名称与最近文件**：原路径用于打开，归一化键用于比较；预先构建拼音全拼/首字母与 SoA 内存热索引，并在 `(generation, delta_seq, scope_hash)` 上缓存 Top-50 最近文件。
- **全文与中文双字检索**：3+ 字符走 `content_fts`，2 字符中文走零重建增量维护的 `content_cjk_bigram` 边表（老库后台分批回填，未完成前无缝回退保 100% 召回），所有慢查询支持新代次到来时亚毫秒级中断。
- **融合与一致性**：名称、正文、语义统一经 `crates/lumen-domain/src/search_fusion.rs` 融合，强名称与正文命中不被弱父路径结果挤出；查询代次（`query_gen` / `results_gen` / `expected_id`）防止旧回包覆盖新输入或导致回车误开；同名文件按最短可区分父目录展示；引擎异常、建库中与范围受限状态与“无匹配”明确区分。

### D. 后台运行、隐私与安全边界

- 优先级：用户输入 > 返回结果/打开 > 元数据更新 > 正文 > 向量。写入批量提交，读连接使用一致 WAL 视图；索引调度与设置页刷新解耦，省电模式下主动抢占重计算并保留待处理队列。
- 索引、短语、历史与密钥留在当前用户私密目录（macOS `0o700`/`0o600`，Windows 当前用户独占 DACL）；剪贴板历史默认关闭；`frecency` 仅存 SHA-256 哈希键不落盘明文路径；本地 AI 严格回环隔离；Personal Agent 的实际权限裁决由共享 Rust `AgentRuntime` 统一执行，UI 准确呈现。
