# Lumen 内置 Rust Pi-Style Personal Agent 架构设计文档

> **目标版本**：`v0.10.0`（分支 `rust_pi_agent_integration`）  
> **设计哲学**：**Pi 极简 Agent 内核** × **Lumen 本地索引护城河** × **零新增重型依赖** × **双端 100% 同源**  
> **状态**：已确认（Phase 1–3 全量推进）

---

## 1. 产品定位与统一入口模型

### 1.1 单一入口 `ai`（兼容 `qa` 别名）+ 智能自动升级

为降低用户心智负担，不再拆分多个入口词——将原 `qa` 升级为统一入口 **`ai`**（完整保留 `qa` 以及 Windows 侧 `?` / `问` 作为向后兼容别名），由 Agent 内核根据实际任务需要自动决定展示形态：

| 使用方式 | 窗口形态与行为 | 工具与审批 | 持久化策略 |
| :--- | :--- | :--- | :--- |
| **`ai`（空参回车）** 或菜单栏/托盘「AI 助手」 | 直接打开**独立可驻留 AI 窗口**（失焦不隐藏） | 完整 L0/L1/L2 工具 + 分级审批 | 独立私有库 `agent.db`（历史会话列表、全文搜索、审计轨迹） |
| **`ai <问题>`（只读问答/跨文档检索）** | 悬浮启动器内直接流式作答（3 秒快答 + L0 只读工具自动检索/引用，不打扰焦点） | 仅 **L0 只读工具**（自动放行，无弹窗） | 默认轻量不留垃圾历史；按 **`⌘↩` / `Ctrl+Enter`** 一键升级并持久化入 AI 窗口 |
| **`ai <执行任务>`（写代码/改文件/跑命令/装软件）** | Agent 一旦发起任意 **L1/L2 工具调用**，**自动无损升级**：将当前轮次持久化至 `agent.db` 并拉起独立 AI 窗口直接呈现审批卡片 | **L1  Diff 确认 / L2 Shell 强审批**（Rust `Condvar` 物理阻塞，人工点击才执行） | 自动持久化至 `agent.db`，长耗时任务（如 `brew`/`winget`）在独立窗口持续运行 |
| **本地 Personal Agent 层** | AI 窗口内置「记忆与技能」侧边面板 | `update_memory` / `save_workflow` 走 **L1 确认** | 纯本地可编辑 `<lumen_data>/agent/MEMORY.md` + `skills/*.md` + 可一键导出为 Lumen 脚本命令 |

### 1.2 明确的非目标（Non-Goals for v1）

- **不做 7×24 远程 IM Bot**（不内置 Telegram / 微信 / 飞书长连接或无人值守定时 `shell`）：内核保持纯 Headless Event-Driven，为未来扩展预留抽象，但 v1 严守「人在电脑前审批」的安全红线。
- **不整包引入第三方 Rust `pi` 仓库**：避免许可证冲突、nightly 依赖、async/TLS 依赖膨胀以及绕过 Lumen 云盘防下载与凭据隔离红线。
- **不做黑盒向量记忆库**：个人记忆坚持可读可编辑的 `MEMORY.md`。
- **不做静默提权**：`sudo` / UAC 场景提供「在终端中打开执行」+「执行后自动验收」。

---

## 2. 零新增重型依赖的共享 Rust 内核（`src/agent/`）

### 2.1 技术选型

- **零新增 Rust crate**：沿用 [Cargo.toml](../../Cargo.toml) 既有 9 个轻量 crate（`rusqlite`、`serde`、`serde_json`、`anyhow` 等），不引入 `tokio`、`reqwest`、`rustls`。
- **原生 OS HTTP 注入（`HttpTransport` trait）**：
  - 本地回环（`http://127.0.0.1` / `[::1]` / `localhost` / `unix://`）：Rust 纯 `std` 流式 HTTP 内置支持；
  - macOS 远端 HTTPS：Swift 注入 `URLSession` 回调（自动尊重系统代理、PAC、Keychain 根证书与 ATS）；
  - Windows 远端 HTTPS：`lumen-win` 注入现有 Win32 `WinHTTP` 流式实现（自动尊重 Windows 系统代理与证书存储）。
- **并发与取消**：每次运行使用独立后台 `std::thread` + `Arc<AtomicBool>` 取消标记 + `Mutex/Condvar` 审批门控，确定性极强、零 async runtime 开销。
- **模型协议与供应商复用**：复用现有 AI Provider 与密钥存储，支持 `openai_chat`（默认，兼容 OpenAI/DeepSeek/Qwen/Gemini OpenAI-compat/OpenRouter/oMLX/Ollama）与 `anthropic_messages` 两种流式协议。

### 2.2 模块布局

```text
src/agent/
├── mod.rs              # AgentRuntime, AgentConfig, RunRequest, AgentEvent, ApprovalDecision, Rpc 处理
├── types.rs            # 跨平台稳定 serde 契约（macOS FFI 与 Windows WebView2 100% 一致）
├── store.rs            # 独立私有 agent.db（sessions / messages / tool_runs / messages_fts / Markdown 导出）
├── memory.rs           # MEMORY.md / skills/*.md / backups/ 安全读写与 Lumen 脚本导出
├── provider.rs         # HttpTransport trait + Pure-Std Loopback + OpenAI Chat / Anthropic Messages SSE 解析
├── compaction.rs       # 单次工具输出截断（16 KiB）+ 历史轮次工具结果折叠
├── policy.rs           # L0/L1/L2 分级策略、路径/凭据/云盘防下载校验、审批 Condvar 状态机
├── loop_engine.rs      # Pi-Style 多步推理与工具执行状态机（含启动器 L1/L2 自动升级信号）
├── shell.rs            # 跨平台受控命令执行（macOS setiopolicy_np + pgid；Windows Job Object + CREATE_NO_WINDOW）
└── tools/
    ├── mod.rs          # Tool trait、JSON Schema 注册表、<untrusted_local_content> 防注入包装
    ├── search.rs       # lumen_search（毫秒级 SoA 名称 + FTS5 全文）
    ├── fs.rs           # read_file（文本/代码/Office/PDF 统一安全读取）、list_dir、write_file、edit_file
    ├── system.rs       # system_inspect（只读 OS/架构/包管理器/工具链探测）
    └── personal.rs     # update_memory、save_workflow（Skill / Lumen 脚本导出）
```

---

## 3. 存储与安全红线

### 3.1 独立私有数据库 `agent.db`

- macOS：`~/Library/Application Support/Lumen/agent/agent.db`（目录 `0o700`，文件 `0o600`，`O_NOFOLLOW_ANY`）
- Windows：`%LOCALAPPDATA%\Lumen\agent\agent.db`（用户独占权限，拒绝重解析点）
- `src/scope_paths.rs` 硬排除 `<lumen_data>/agent/`，避免历史对话被索引进文件搜索 `index.sqlite`。
- 表结构：`sessions`、`messages`、`tool_runs`（含 `diff_preview` 与 `backup_path` 支持一键回滚）、`messages_fts`（FTS5 `trigram` 全文检索）。

### 3.2 四条内核级安全边界

1. **硬门控审批**：`read_file` / `lumen_search` 返回均包裹 `<untrusted_local_content>` 边界；L1/L2 工具在 Rust `Condvar` 强制阻塞直至收到 UI 提交的匹配 `approval_id` 决策。
2. **云盘零拉取**：内置文件工具走 `open_local_checked` + `availability() != "placeholder"`；macOS `run_shell` 在 `pre_exec` 设置 `setiopolicy_np(IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES, IOPOL_SCOPE_PROCESS, IOPOL_MATERIALIZE_DATALESS_FILES_OFF)`；Windows 预检目标路径与 `cwd` 占位属性。
3. **凭据隔离**：文件读写工具强制复用凭据黑名单（`.ssh`/`.aws`/`.gnupg`/`Keychains`/`.env*`/`provider-keys.json`/`agent.db`/`*.pem`/`*.key`）；`run_shell` 剥离 Lumen 敏感环境变量且永不向子进程注入模型 API Key。
4. **进程围栏**：macOS `setpgid` 进程组连坐终止；Windows `CREATE_NO_WINDOW` + Win32 Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`），默认 30s 超时（安装类可扩展至 300s），单命令 64 KiB 捕获上限。

---

## 4. 软件安装与配置协议（Phase 3）

1. **只读探测**：先调 `system_inspect`（L0）检测 OS/架构、`brew`/`winget`/`scoop`/`choco`/`git`/`python3`/`uv`/`node`/`cargo` 与 shell 配置位置。
2. **计划与无交互执行**：优先非交互参数（`HOMEBREW_NO_AUTO_UPDATE=1 brew install ...`、`winget install --accept-package-agreements --accept-source-agreements ...`）；配置文件修改强制走 `edit_file` 并自动备份至 `backups/` 支持一键回滚。
3. **透明终端交接**：检测到 `sudo` / UAC / 交互登录时，审批卡片提供「在终端中打开执行」按钮，执行后点「继续验证」由 Agent 自动验活。

---

## 5. 双端集成接口

- **macOS**：`include/lumen_core.h` + `src/ffi.rs` 暴露 6 个 C 符号（`lumen_agent_open`、`lumen_agent_rpc_json`、`lumen_agent_start_run_json`、`lumen_agent_approve_json`、`lumen_agent_cancel_run`、`lumen_agent_close`）；新增 `app/AgentBridge.swift`、`app/AgentStore.swift`、`app/AgentWindow.swift`。
- **Windows**：新增 `windows/src/agent_window.rs` 与离线 WebView2 资源 `windows/ui/agent.{html,css,js}`，复用 `WinHTTP` 传输与 `protocol.rs` 消息通道。
- **i18n**：同步维护 8 种语言目录（`en`、`zh-Hans`、`zh-Hant`、`ja`、`ko`、`fr`、`de`、`es`），通过 `scripts/check-i18n.py` 强校验。

---

## 6. MIT Axiomatic Design 评审结论

- **Verdict**：`Uncoupled`（单一入口 `ai` + 自动升级进一步降低用户 Information Content，同时在运行态保持只读快答与有副作用执行的严格隔离；`agent.db` 与 `index.sqlite` 解耦；零新增重型依赖与零热路径税）。
