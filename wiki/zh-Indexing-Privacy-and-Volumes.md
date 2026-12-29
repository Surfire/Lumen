> [← 返回首页](Home) · [English Version](en-Indexing-Privacy-and-Volumes)

# 索引范围、外置盘/NAS 与隐私安全边界

Lumen 把**文件名秒搜**、**正文全文/语义索引**、**外置盘/网络共享**以及**隐私防线**彻底解耦，让你既能全盘秒搜，又不怕扫进垃圾缓存、不怕偷拉云盘流量、更不怕误读私密凭据。

---

## 一、三层递进索引模型：文件名 → 正文全文（零 AI）→ 语义向量（可选 AI）

| 索引层 | 默认范围与触发方式 | 是否需要 AI 模型 | 作用与特点 |
| :--- | :--- | :--- | :--- |
| **1. 文件名索引（Name Index）** | 自动覆盖用户目录与已安装应用（智能排除开发缓存与系统噪音） | **不需要** | 驻留紧凑 SoA 内存结构，`8 GB` 低配档 50 万文件仅占 **`70.1 MiB`**（Windows **`42.6 MiB`**），167 万实盘文件约 **`144.7 MiB`**，~1 ms 全盘秒搜 |
| **2. 文档正文索引（Content / FTS5）** | 在 **设置 → 索引** 添加内容目录并保存后**自动后台提取，并随文件增删改实时增量更新** | **不需要** | 纯本地解析 PDF（≤24 MiB）/ 新旧 Office（`.docx`/`.xlsx`/`.pptx`/`.doc`/`.xls`/`.ppt`/`.rtf`）/ 字幕（`.srt`/`.vtt`）/ Markdown / 纯文本（≤2 MiB，代码 ≤256 KiB）及可选代码与离线图片 OCR，支持精准关键词与短语全文检索 |
| **3. 语义向量索引（Semantic，可选）** | **建立在「文档正文索引」之上**；需先有内容目录，再在 **设置 → AI 与模型** 按需启用 | **需要**（内置离线 **EmbeddingGemma 2** 或本机 **Ollama / oMLX**） | 自动对自然语言文档按段落切块（约 512 字/块，跳过代码与 `.log`/`.csv`/`.tsv`）并转成向量；主搜索框输入自然语言时先返回字面命中，命中较少时自动异步补入意思相近的文档段落，目录 `qa` 问答同步享受全文 + 语义混合召回 |

> **关键区别**：**内容索引完全不依赖 Gemma 2 或任何 AI 模型**——只要把目录加入内容索引列表并保存，里面的文档就能自动全文搜索；**语义索引是可选的 AI 增强层**，用于“记不清原词，只记得大概意思”的模糊语义匹配。

### 正文索引的精细过滤（设置 → 索引）
- **源码开关（`enable_code`）**：默认关闭，避免海量工程源码稀释文档全文结果；需要搜代码内容时可一键开启（支持 30+ 常见编程语言与配置文件格式）。
- **按类型与扩展名筛选**：可独立开关 PDF、Office、纯文本/Markdown、图片 OCR，或自定义允许/排除扩展名与排除子目录。
- **噪音目录智能识别**：扫描前自动提示 `ai_runtime`、`sequential_frames`、`image_dump` 等高噪子目录建议排除，同时主动保护小于 5,000 项的 `Obsidian`、`Notes`、`Vault`、`Wiki`、`Knowledge` 个人知识库目录。
- **实时变更追踪与电池模式低功耗（v0.9.0 深度优化）**：
  - **macOS**：原生 `FSEvents` 低功耗合并监听（`0.6s` 合并、`QOS_CLASS_UTILITY`）+ `WatchStop` 0Hz 空闲等待 + 零轮询 `PowerStateMonitor`；对受限不可读目录改为定向指数退避重试（AC 最长 30 分钟 / 电池最长 60 分钟），根除全盘对账循环，实测后台空闲 CPU 降低约 **`265×`**（稳态 `0%`）、`IDLEW` 降 **97%**（`491 → 14`），20 GB 实盘库冷 `status` 加速 `2.27×`（`3.10s → 1.37s`）。
  - **Windows**：多线程 `FindFirstFileExW` + `ReadDirectoryChangesW` 增量监听与 USN 追平，配合 `WM_POWERBROADCAST` + `EcoQoS` 实现稳态 **`0%`** 空闲 CPU。

---

## 二、统一过滤策略（`src/filter_policy.rs` · `scope_policy_v7`）、Schema v6 与隐藏目录

### 1. 自动排除的开发与瞬态噪音
Lumen 默认跳过以下目录与临时文件，防止磁盘爆刷或搜索结果被垃圾淹没：
- 开发构建与依赖缓存：`node_modules`、`target`、Python 虚拟环境（通过 PEP 405 `pyvenv.cfg` 与 `*venv*` / `site-packages` 精准识别）、`.git` 等 VCS 目录、应用包内部文件；
- 系统排除目录：macOS `/Users/Deleted Users` 等，Windows `C:\Windows`、`$Recycle.Bin`、`System Volume Information` 等；
- 瞬态临时文件：`-wal`、`-shm`、`-journal`、`.heartbeat`、`.part`、`.crdownload`、`~$*` 等。

### 2. 默认免配置覆盖：主流 IM 接收文件 & Coding Harness 产物
平时微信、钉钉、飞书收到的合同，或者 AI 编程工具生成的文档和技能文件藏在隐藏目录/`Library` 里很难找？Lumen `scope_policy_v7`（通过 `src/filter_policy.rs` 统一扫描、索引与诊断逻辑，并配合 Schema v6 外置 `content_fts` 消除双倍正文存储与触发器 O(1) 语义覆盖率查询）默认精准纳入：
- **主流 IM 接收文件目录**：微信 4.x（`xwechat_files`）/ 3.x、企业微信、QQ、钉钉、飞书（Lark）的接收文档目录（同时**硬阻断**内部 `db_storage` 数据库目录）。
- **14 类 Coding Harness 精准产物目录**：`~/.codex`、`~/.claude`、`~/.gemini`、`~/.cursor`、`~/.windsurf`（含 `~/.codeium/windsurf`）、`~/.continue`、`~/.roo`、`~/.kiro`、`~/.config/opencode`、`~/.orca/bots`、`~/.dsh`、`~/.agents/skills`、`~/.openclaw/skills` 等非敏感产物子目录。
- **手动添加隐藏目录**：你也可以在 **设置 → 索引** 中手动把非敏感的隐藏目录或 `~/Library` 子目录加入检索或正文范围，添加后立即触发增量扫描。
- **敏感凭据硬阻断**：无论怎么配置，`.ssh`、`.gnupg`、`.aws`、`.kube`、`.env`、`Keychains`、`Cookies`、`Caches` 以及隐藏/Library 路径内的 `auth.json`、`oauth_creds.json`、`mcp-oauth-tokens*` 等凭据文件都会被全链路硬拦截。

---

## 三、外置硬盘、U 盘与 NAS 网络共享

在 **设置 → 索引 → 外置与网络卷** 中独立管理，不与本机内置盘混在一起导致卡顿：
- **外置移动盘 / U 盘**：支持按需手动索引名称、一键刷新或「忘记该卷」。
- **NAS / 网络共享（SMB / NFS / AFP / WebDAV）**：**默认不自动全盘扫描**，仅在你明确点击索引该卷后执行纯文件名索引，且 **绝不落盘保存任何网络共享账号或密码**。
- **Windows 默认零 UAC NTFS MFT 加速（v0.9.0 默认启用）**：在 Windows **设置 → 索引** 中默认自动开启。Lumen 会在**不触发 UAC 提权弹窗**的前提下探测固定 NTFS 卷并尝试通过 `FSCTL_ENUM_USN_DATA` 加速扫描；若普通权限下不可读 MFT，自动静默回退到多线程并行扫描（结合 `x86_64` AVX2 SIMD）。

---

## 四、4 条工程级隐私与安全底线

| 隐私与安全边界 | macOS 底层实现 | Windows 底层实现 |
| :--- | :--- | :--- |
| **1. 云盘零静默下载** | `SF_DATALESS` 标记检测 + `IOPOL_VFS_MATERIALIZE_DATALESS_FILES_OFF` 线程策略 | 检测 `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` / `RECALL_ON_OPEN` / `OFFLINE` 及云盘重解析标签（OneDrive / iCloud / Dropbox / Google Drive） |
| **2. 拒绝符号链接穿透与 TOCTOU 竞态** | `O_NOFOLLOW_ANY` + `lstat`/`fstat` 打开前后身份校验（仅允许 1 级 `.app` 软链应用） | `symlink_metadata` 拒绝未授权 `FILE_ATTRIBUTE_REPARSE_POINT` + 读写前后文件戳复验 |
| **3. 密码框与剪贴板硬隔离** | 命中 `AXSecureTextField` 或 5 类密码管理器隐私标记立即硬中止；后台只看剪贴板变化计数 | 命中 UIA `IsPassword` 或 `ExcludeClipboardContentFromMonitorProcessing` 等敏感标记立即硬中止 |
| **4. 本地数据私密存储与零遥测** | 零埋点上报；短语/密钥/剪贴板/索引采用 `0700` 目录 + `0600` 文件原子写入；查询偏好仅存不可逆哈希 | 零埋点上报；`%LOCALAPPDATA%\Lumen`（或便携 `data\`）采用当前用户独占 DACL + 原子替换写入；AI 本机嵌入严格限定回环地址 |

### 权限清单（按需申请，绝不乱弹）
- **无需额外权限即可使用**：全盘文件秒搜、文档/图片/PDF 预览、常用短语编辑、系统词典、汇率与单位换算、多浏览器书签、本地 AI 语义与搜图。
- **macOS 辅助功能（Accessibility）**：仅用于 Quick Switch 文件弹窗秒切、跨应用划词与原位替换、智能分屏 `win`、常用短语自动粘贴、锁屏。
- **macOS 完全磁盘访问权限（条件式引导）**：非必需；仅当扫描遇到受系统保护的不可读目录时，在「索引」与「状态与关于」弹出引导横幅一键直达系统设置。
- **macOS 通讯录 / 日历 / 提醒事项**：默认全部关闭，仅在你主动打开对应开关时才会请求系统授权。

---

**下一步推荐阅读**：[全平台快捷键、指令与双端对照表 →](zh-Shortcuts-and-Commands)
