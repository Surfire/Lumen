> [← 返回首页](Home) · [English Version](en-Shortcuts-and-Commands)

# 全平台快捷键、指令与双端对照表

建议收藏本页作为日常高频速查卡片。

---

## 一、macOS ↔ Windows 快捷键对照表

### 1. 呼出、导航与窗口控制
| 功能 | macOS | Windows | 说明 |
| :--- | :--- | :--- | :--- |
| **全局呼出 / 隐藏 Lumen** | `⌥Space`（默认，可改 `⌘Space` 等） | `Alt+Space`（默认，可改 `Ctrl+Space` 等） | 在设置 → 通用中自定义录制 |
| **打开设置窗口** | `⌘,` | `Ctrl+,` | 随当前场景自动定位对应设置页 |
| **聚焦并全选搜索框** | — | `Ctrl+L` | 快速重新输入新查询 |
| **上下移动选中项** | `↑` / `↓` | `↑` / `↓` | 组字期间尊重中文输入法，不误触 |
| **列表快速翻页（8 行）** | `PgUp` / `PgDn` | `PgUp` / `PgDn` | 同样适用于长回答、脚本输出与 PDF 翻页 |
| **跳转首项 / 末项** | `Home` / `End` | `Home` / `End` | Windows 输入态亦支持 `Ctrl+Home` / `Ctrl+End` |
| **钻入目录作用域 / 补全命令** | `Tab` | `Tab` | 在文件夹上进入面包屑作用域；在 `?` 或命令提示上补全前缀 |
| **退出一级目录作用域** | `Backspace`（空搜索词时） | `Backspace`（空搜索词时） | 逐级向上回退父目录 |
| **分级取消 / 关闭** | `Esc` | `Esc` | 依次关闭：浮窗预览 → 右键菜单 → 内嵌预览 → 卡片/中止 AI → 清空搜索/作用域 → 隐藏面板 |

### 2. 文件操作、预览与上下文
| 功能 | macOS | Windows | 说明 |
| :--- | :--- | :--- | :--- |
| **执行默认动作** | `↩` | `↩` | 打开文件/应用/链接、粘贴短语、提交或复制 `tr`/`qa` 结果、执行 Quick Switch |
| **执行备用动作 / 翻译原位替换** | `⌘↩` | `Ctrl+↩` | 普通文件互换「打开 ↔ 在访达/资源管理器中显示」；`tr` 译文完成后原位替换原文 |
| **展开上下文动作菜单** | `⌘K` | `Ctrl+K` 或 `Alt+↩` | 复制文件实体、终端打开、打开方式、所在目录搜索、关联音视频等 |
| **开关右侧内嵌预览** | `⌘Y` | `Ctrl+Y` | macOS 开启后锁定 `860pt` 宽度并随选中项自动跟随 |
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
| **`?`** | 浏览全部内置指令、快捷链接与分屏动作 | `?` |
| **`tr` / `译` / `translate` / `翻译`** | 流式翻译（自动中英互译或指定 12 种语言） | `tr:en 产品发布`、`译日 早上好`、划词后直敲 `tr` |
| **`qa`** | 即时流式问答 & **本地目录 RAG 溯源问答**（Markdown 排版 + `[1]` 直跳 PDF 原页） | `qa 用 Rust 怎么写原子写入`、`Tab` 进文件夹后输 `qa 违约金怎么算？` |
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

## 三、macOS 与 Windows 双端能力对照（v0.9.0）

| 能力模块 | macOS (`v0.9.0`) | Windows (`v0.9.0`) |
| :--- | :--- | :--- |
| Rust SoA 全盘/拼音秒搜 & 8 GB 低内存档 | ✅ 50 万仅 `70.1 MiB`（`0.36 ms`） | ✅ 50 万仅 `42.6 MiB`（`0.93 ms`，AVX2 SIMD） |
| `Tab` 多层目录作用域、`s:`/`m:` 亚毫秒过滤补全 & 项目别名 | ✅ 支持（`0.28–0.42 ms`） | ✅ 支持（`0.28–0.42 ms`） |
| 零云端本地目录 RAG `qa`、Markdown 渲染 & `[1]` PDF 直跳 | ✅ 原生 `NSTextView` Markdown + 扫描件清单兜底 | ✅ WebView2 纯 DOM Markdown + 扫描件清单兜底 |
| 8 语原生界面 & Alfred / Raycast 一键搬家 | ✅ 8 语零回退 + 预览确认迁移 | ✅ 8 语界面 + 8 语安装向导 + 无密钥包迁移 |
| 电池模式静音降耗（`0%` 稳态空闲 CPU） | ✅ 零轮询 `PowerStateMonitor`（空闲 CPU 降 ~265×） | ✅ `WM_POWERBROADCAST` + `EcoQoS`（稳态 `0%`） |
| 内嵌预览 (`⌘Y`/`Ctrl+Y`) & 独立悬浮预览 | ✅ 持续 `860pt` 无抖动预览 + PDFKit / WebKit | ✅ WebView2 沙盒 + 连续滚动缩放 PDF + 无锁 Word |
| 文件管理器空格 QuickLook | 系统原生自带 | ✅ **Windows 独享**（含 Win11 标签页 & RDP 兼容） |
| 打开/保存文件弹窗 Quick Switch | ✅ 支持（含沙盒文件弹窗） | ✅ 支持（`IFileDialog` / `#32770` + Win11 标签页） |
| 划词直通（含 Electron）& 60s 剪贴板 & 原位替换 | ✅ AX 辅助树 + `⌘↩` 原位替换 | ✅ UIA + Chromium 唤醒 + `Ctrl+↩` 原位替换 |
| 独立常用短语库（含 `{{date}}` 等变量） | ✅ 支持 | ✅ 支持 |
| 私密剪贴板历史（`cb`） | ✅ 支持 | ✅ 支持（含图片缩略图与文件列表） |
| 智能分屏 `win` 与自定义比例 | ✅ 支持 | ✅ 支持（每显示器 DPI + UIPI 安全跳过） |
| 翻译 `tr` / 本地 Gemma 2 & `oMLX`/`Ollama` | ✅ Metal GPU + 温控节流 + 地区自动选源 | ✅ Vulkan GPU / CPU AVX2 + 硬件推荐 + 离线导入 |
| 本地离线图像 OCR | ✅ Apple Vision OCR | ✅ WinRT `Windows.Media.Ocr` |
| 多浏览器书签检索 | Chrome / Canary / Edge / Brave / Arc / Vivaldi / Dia / **Safari** | Chrome / Canary / Edge / Brave / Arc / Vivaldi / **Firefox** |
| 本地可执行脚本（`@lumen.*`） | ✅ 任意可执行脚本 | ✅ `.ps1` / `.cmd` / `.bat` |
| 平台专属扩展 | **Apple 快捷指令**、**条件式完全磁盘权限引导**、**通讯录 / 日历 / 提醒事项**（默认关闭） | **免注册表便携版**（`portable.flag`）、**默认零 UAC NTFS MFT 加速**、**资源管理器空格 QuickLook** |

---

**下一步推荐阅读**：[常见问题排查与 CLI 进阶 →](zh-FAQ-and-Troubleshooting)
