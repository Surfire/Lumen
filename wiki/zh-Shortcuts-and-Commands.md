> [← 返回首页](Home) · [English Version](en-Shortcuts-and-Commands)

# 全平台快捷键、指令与双端对照表

建议收藏本页作为日常高频速查卡片。

---

## 一、macOS ↔ Windows 快捷键对照表

### 1. 呼出、导航与窗口控制
| 功能 | macOS | Windows | 说明 |
| :--- | :--- | :--- | :--- |
| **全局呼出 / 隐藏 Lumen** | `⌥Space`（默认，可改 `⌘Space` 等） | `Alt+Space`（默认，可改单键 `Win` / `RWin`、`Ctrl+Space` 等） | 在设置 → 通用中自定义录制；Windows 单键 `Win` 完整保留 `Win+*` 系统组合键 |
| **打开设置窗口** | `⌘,` | `Ctrl+,` | 随当前场景自动定位对应设置页 |
| **聚焦并全选搜索框** | — | `Ctrl+L` | 快速重新输入新查询 |
| **上下移动选中项** | `↑` / `↓` | `↑` / `↓` | 组字期间尊重中文输入法，不误触 |
| **列表快速翻页（8 行）** | `PgUp` / `PgDn` | `PgUp` / `PgDn` | 同样适用于长回答、脚本输出与 PDF 翻页 |
| **跳转首项 / 末项** | `Home` / `End` | `Home` / `End` | Windows 输入态亦支持 `Ctrl+Home` / `Ctrl+End` |
| **钻入目录作用域 / 补全命令** | `Tab` | `Tab` | 在文件夹上进入面包屑作用域；在 `?` 或命令提示上补全前缀 |
| **退出一级目录作用域** | `Backspace`（空搜索词时） | `Backspace`（空搜索词时） | 逐级向上回退父目录 |
| **分级取消 / 返回 / 关闭** | `Esc`（二级菜单亦可用 `←` 返回） | `Esc`（二级菜单亦可用 `←` 返回） | 依次关闭：浮窗预览 → 二级菜单返回 → 右键菜单 → 内嵌预览 → 卡片/中止 AI → 清空搜索词 → 退出目录作用域 → 隐藏面板 |
| **搜索框自由拖动与归位** | 拖动顶部空白 / 双击顶部空白归位 | 拖动顶部非交互区 / 双击归位 | 双端均按不同显示器独立保存记忆，双击仅归位当前屏幕 |

### 2. 文件操作、预览与上下文
| 功能 | macOS | Windows | 说明 |
| :--- | :--- | :--- | :--- |
| **执行默认动作** | `↩` | `↩` | 打开文件/应用/链接、粘贴短语、提交或复制 `tr`/`qa` 结果、执行 Quick Switch |
| **执行备用动作 / 翻译原位替换** | `⌘↩` | `Ctrl+↩` | 普通文件互换「打开 ↔ 在访达/资源管理器中显示」；`tr` 译文完成后原位替换原文 |
| **展开上下文动作菜单** | `⌘K` | `Ctrl+K` 或 `Alt+↩` | **在 AI 工具中打开…（桌面端 & CLI）**、复制文件实体、终端打开、打开方式、所在目录搜索、置顶应用等 |
| **以管理员身份运行** | — | `Ctrl+Shift+↩` | Windows 按需提权启动应用与本地可执行文件/脚本（Lumen 保持零 UAC，拦截纯云端占位） |
| **直接拖出文件到外部应用** | 拖动结果行 | 拖动结果行（`>=6px`） | 双端常驻本地文件均可直接拖入聊天/邮件/IDE（严守云占位零回源） |
| **开关右侧内嵌预览** | `⌘Y` | `Ctrl+Y` | macOS 开启后锁定 `960pt` `40/60` 无缝玻璃预览并随选中项自动跟随 |
| **多选文件 / 文件夹用于 AI 问答** | `⇧↓` / `⇧↑` / 点击勾选框 | `Shift+↓` / `Shift+↑` / `Ctrl+点击` / `Shift+点击` / `Ctrl+Space` / 勾选框 | 批量勾选多个本地文件或文件夹（严守云占位拦截） |
| **将已选文件送入 AI 助手窗口** | `⇧⌘A` | `Ctrl+Shift+A` | 自动带入 `@filename` 草稿与文件上下文进入持久 AI 窗口 |
| **划词 / 选文件空态快捷动作** | `⌘1`–`⌘4` | `Ctrl+1`–`Ctrl+4` | 呼出空态一键触发翻译 / 问 AI / 总结要点 / 存为短语（或用选中文件问 AI/总结） |
| **开关独立悬浮预览窗** | `空格`（浏览列表时） | `空格`（浏览列表时） / `F4` / `Ctrl+Shift+Space` | 打字时空格正常上屏，浏览列表时触发预览 |
| **资源管理器直接按空格预览** | macOS 系统原生 | `空格`（桌面 / 文件资源管理器） | Windows 独享，设置中可一键开关 |
| **PDF 预览缩放（Windows）** | 捏合 / 窗口自适应 | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | 连续多页滚动 PDF 预览缩放 |
| **剥离附带的划词/剪贴板横幅** | `⌘⇧⌫` | `Ctrl+Shift+Backspace` | 保留搜索框已输文字，且该次剪贴板不再复活 |
| **复制文件名** | `⌘⇧C` | `Ctrl+Shift+C` | 直接复制当前选中项名称 |
| **复制完整路径** | `⌘⌥C` | `Ctrl+Alt+C` | 直接复制当前选中项完整路径 |
| **剪贴板 / 短语快捷操作** | `⇧↩`（`cb` 中打开动作菜单） | `Shift+↩`（仅复制剪贴板/短语而不粘贴） | 快速复用历史内容 |

---

## 二、全部内置命令与检索前缀速查

| 前缀 / 写法 | 用途说明 | 示例 |
| :--- | :--- | :--- |
| **`?` / `？`** | 浏览全部内置指令、`s:`/`m:`/`kind:`/`ext:` 筛选入口、自定义快捷链接与分屏动作（空面板底栏可直点） | `?`、`？` |
| **`tr` / `译` / `translate` / `翻译`** | 流式翻译（自动中英互译或指定 12 种语言） | `tr:en 产品发布`、`译日 早上好`、划词后直敲 `tr` |
| **`ai` / `qa` / `问`** | **个人 AI 助手（Personal Agent 2.0）与本地目录 RAG**（只读快答留在卡片、`⌘↩`/`Ctrl+↩` 升入持久化 AI 窗口，支持会话/记忆/技能/MCP 与审批 Diff） | `ai 帮我总结这个目录`、`qa 用 Rust 怎么写原子写入`、`Tab` 进文件夹后输 `ai 违约金怎么算？` |
| **`img`** | 100% 离线自然语言以文搜图 | `img 红色帆船`、`img 白板架构图` |
| **`cb` / `clip`** | 打开私密剪贴板历史（支持关键词过滤） | `cb`、`cb 合同` |
| **`win`**（Windows 亦支持 `分屏`/`窗口`） | 自适应分屏、自定义比例分屏与一键恢复 | `win auto`、`win 21`、`win 70:30`、`win restore` |
| **`g`** | Google 搜索（默认启用） | `g rust soa` |
| **`gh` / `wiki` / `map`** | GitHub / 维基百科 / Google Maps（设置 → 快捷链接按需启用） | `gh Surfire/Lumen`、`wiki 贝叶斯` |
| **`s:` / `size:`** | 按文件大小亚毫秒过滤（带实时补全提示，`Tab` 采纳） | `report s:>10mb`、`s:1mb..50mb pdf` |
| **`m:` / `modified:`** | 按修改时间亚毫秒过滤（带实时补全提示，`Tab` 采纳） | `m:today`、`合同 m:week`、`m:>2026-01-01` |
| **`kind:`** | 按文件大类过滤（`doc`/`image`/`video`/`audio`/`code`/`archive`/`folder`/`app`） | `kind:doc 年报`、`kind:folder 项目` |
| **`ext:` / `.ext`** | 按真实扩展名过滤 | `ext:pdf 方案`、`.xlsx 预算`、`方案 pdf` |
| **`path:` / `/...` / `~/...`** | 按目录路径前缀过滤 | `path:~/Work/ 架构` |
| **`"..."` / `“...”`** | 精确短语匹配 | `"Q4 复盘"` |
| **`define` / `定义` / `查词`**（或直接输单词） | 词典查词卡片 | `ephemeral`、`define resilience` |
| **算式 / 单位 / 货币** | 实时计算器、单位换算与 31 币种 0ms 汇率 | `(120+80)*1.13`、`5 km to mi`、`$100 to cny` |

---

## 三、macOS 与 Windows 双端能力对照（v0.12.0）

| 能力模块 | macOS (`v0.12.0`) | Windows (`v0.12.0`) |
| :--- | :--- | :--- |
| Rust `mmap` 冷启、O(1) 最近文件、中文 2 字 Bigram 与零阻塞唤起 | ✅ `<db>-names.soa` + 二进制 FFI + 统一词法融合 + 可中断正文检索 | ✅ `<db>-names.soa` + 统一词法融合 + `query_gen`/`expected_id` 防错位 + 单键 `Win`/`RWin` |
| Personal Agent 2.0（`ai` 独立窗口 / 快答首次写审批 / MCP） | ✅ 原生 SwiftUI 窗口 + MRU 流式 Markdown + 快答首次改文件必先审批 | ✅ 共享 WebView2 窗口 + O(1) 流式 Markdown + 审批自动唤窗 + 持久 MCP 池 |
| 满血 `CoarseIvf` ANN 混合 RRF 本地 RAG & 多选直通 AI | ✅ `872 B/条` 粗召回重排 + `1..=5` 文件 `<5ms` 预装配 + `⌘1`–`⌘4` | ✅ `872 B/条` 粗召回重排 + `Ctrl/Shift+点击`/`Ctrl+Shift+A` + `Ctrl+1`–`4` |
| 全新安装 3 步轻引导、微动效与原生质感 | ✅ `LumenTheme`/`LumenMotion` + `960pt` 40/60 玻璃预览 | ✅ `tokens.css` 统一微动效 + Win11 Acrylic/Mica + 5s 空闲休眠 |
| 在 AI 工具中打开（桌面端 & CLI）& 直接拖出文件 | ✅ 懒加载二级菜单 + `.onDrag` 文件拖出 | ✅ 懒加载二级菜单（`-EncodedCommand`）+ OLE `DoDragDrop` 拖出 |
| 自定义 Web 快捷链接、置顶应用 & 配置包迁移 | ✅ 完整支持 + 预览确认迁移 | ✅ **完整支持** + 跨端 `quicklinks` 双向迁移 |
| `Tab` 多层目录作用域、`s:`/`m:` 亚毫秒过滤补全 & 项目别名 | ✅ 支持（`0.28–0.42 ms`） | ✅ 支持（`0.28–0.42 ms`） |
| 8 语实时动态界面 & 免代理 ECDSA P-256 签名镜像更新 | ✅ `LumenLocaleState` 实时热切 + `CryptoKit.P256` + `setup-local-signing.sh` | ✅ `windows/ui/i18n.js` + Win32 CNG `BCryptVerifySignature` + 8 语零 UAC 安装向导 |
| 电池模式静音降耗（`0%` 稳态空闲 CPU） | ✅ 零轮询 `PowerStateMonitor`（空闲 CPU 降 ~265×） | ✅ `WM_POWERBROADCAST` + `EcoQoS`（稳态 `0%`） |
| 内嵌预览 (`⌘Y`/`Ctrl+Y`) & 独立悬浮预览 | ✅ `960pt` 无抖动预览 + 统一 `lumen_preview_*` / PDFKit | ✅ WebView2 沙盒 + 后台 MTA 异步光栅化 PDF + LRU 缓存 + 零拷贝媒体 |
| 文件管理器空格 QuickLook | 系统原生自带 | ✅ **Windows 独享**（含 Win11 标签页 & RDP 兼容） |
| 打开/保存文件弹窗 Quick Switch | ✅ 支持（含沙盒文件弹窗） | ✅ 支持（`IFileDialog` / `#32770` + Win11 标签页） |
| 划词直通（含 Electron/Antigravity）& 60s 剪贴板 & 原位替换 | ✅ AX 双属性唤醒 + `SystemWide` + 深度 BFS + `⌘↩` 替换 | ✅ UIA 64 跳 + `FindAll` 嵌套 WebView 文档 + `Ctrl+↩` 替换 |
| 独立常用短语库（含 `{{date}}` 等变量） | ✅ 支持 | ✅ 支持 |
| 私密剪贴板历史（`cb`，默认关闭） | ✅ 默认关闭 + 按需开启 | ✅ 默认关闭 + 老用户无损迁移横幅 + 异步落盘 |
| 智能分屏 `win` 与自定义比例 | ✅ 支持 | ✅ 支持（每显示器 DPI + UIPI 安全跳过） |
| 翻译 `tr` / 本地 Gemma 2 & `oMLX`/`Ollama` | ✅ Metal GPU + 温控节流 + 地区自动选源 | ✅ Vulkan GPU / CPU AVX2 + 硬件推荐 + 离线导入 |
| 本地离线图像 OCR | ✅ Apple Vision OCR（常驻 `--batch` 池） | ✅ WinRT `Windows.Media.Ocr` |
| 多浏览器书签检索 | Chrome / Canary / Edge / Brave / Arc / Vivaldi / Dia / **Safari** | Chrome / Canary / Edge / Brave / Arc / Vivaldi / **Firefox** |
| 本地可执行脚本（`@lumen.*`） | ✅ 任意可执行脚本 | ✅ `.ps1` / `.cmd` / `.bat` |
| 平台专属扩展 | **Apple 快捷指令**、**通用设置系统权限中心**、**通讯录 / 日历 / 提醒事项**（默认关闭） | **单键 `Win`/`RWin` 唤醒**、**以管理员身份运行**（`Ctrl+Shift+↩`）、**免注册表便携版**（`portable.flag`）、**默认零 UAC NTFS MFT 加速**、**资源管理器空格 QuickLook** |

---

**下一步推荐阅读**：[常见问题排查与 CLI 进阶 →](zh-FAQ-and-Troubleshooting)
