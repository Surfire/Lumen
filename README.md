<p align="center">
  <img src="assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>macOS 与 Windows 统一原生极速搜索 —— 秒搜全盘、弹窗秒切，还免费送你本地 AI。</strong><br>
  共享自研 Rust 毫秒级索引核，把百万文件秒搜、打开/保存弹窗秒切、Windows 资源管理器空格 QuickLook、连续滚动 PDF/Word 预览、划词翻译、永久短语与离线搜图，塞进一个零订阅的原生热键里。
</p>

<p align="center">
  <a href="https://github.com/Surfire/Lumen/releases/latest"><img src="https://img.shields.io/github/v/release/Surfire/Lumen?style=flat-square&color=e11d48&label=Release" alt="Latest Release"></a>
  <a href="https://github.com/Surfire/Lumen/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Surfire/Lumen/ci.yml?branch=main&style=flat-square&label=CI" alt="CI Status"></a>
  <img src="https://img.shields.io/badge/Platform-macOS_14%2B_%7C_Windows_11%2F10_x64-1e293b?style=flat-square" alt="Platform">
  <img src="https://img.shields.io/badge/Engine-Rust_%2B_AppKit%2FSwiftUI_%2B_Win32%2FWebView2-0f172a?style=flat-square" alt="Stack">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-10b981?style=flat-square" alt="MIT License"></a>
</p>

<p align="center">
  <strong>简体中文</strong> ·
  <a href="README.en.md">English</a> ·
  <a href="https://github.com/Surfire/Lumen/wiki">使用指南 Wiki</a> ·
  <a href="https://surfire.github.io/Lumen/">官网主页</a> ·
  <a href="https://github.com/Surfire/Lumen/discussions">社区讨论 Discussions</a>
</p>

<p align="center">
  <a href="#高频效率动图演示">动图演示</a> ·
  <a href="#30-秒快速上手">30 秒上手</a> ·
  <a href="#六大核心痛点一次搞定">核心能力</a> ·
  <a href="#界面与工作流预览">界面预览</a> ·
  <a href="#竞品横向对比">竞品对比</a> ·
  <a href="#实测性能表现">性能实测</a> ·
  <a href="#4-条硬性隐私与安全底线">隐私底线</a> ·
  <a href="#快速安装与文档">安装与文档</a>
</p>

<p align="center">
  <img src="assets/readme/lumen-hero-zh.png" width="100%" alt="Lumen：macOS 原生极速检索、文件弹窗 Quick Switch、划词直通与本地 AI">
</p>

| **0.79 ms** · 拼音首字母秒出结果 | **144.7 MiB** · 扛住 167 万全盘文件 | **0 元 · MIT** · 开源零订阅永久白嫖 | **0 次偷下载** · 云盘在线文件绝不乱拉 |
| :---: | :---: | :---: | :---: |
| 比 Spotlight CLI 快 6 倍+，不卡不漏 | 常驻低内存占用，越用越顺手 | 无 Pro 付费墙，无账号与遥测绑架 | iCloud / OneDrive 安安静静不占硬盘 |

---

## 高频效率动图演示

<table>
  <tr>
    <td width="50%" align="center">
      <img src="assets/readme/demo-quick-switch.gif" width="100%" alt="打开/保存弹窗 Quick Switch 秒切目标目录实机录屏"><br>
      <sub><b>实机录屏 · 文件弹窗秒切 (Quick Switch)</b>：保存/打开弹窗内呼出，直接切入访达开着的路径或全盘模糊直达，严格保留原文件名且零剪贴板污染。</sub>
    </td>
    <td width="50%" align="center">
      <img src="assets/readme/demo-selection-context.gif" width="100%" alt="划词感知、即时翻译与 Command+Return 原位替换实机录屏"><br>
      <sub><b>实机录屏 · 划词即用 &amp; 原位替换</b>：支持原生、浏览器与 Electron 应用选区，直敲 <code>tr</code> 翻译后按 <code>⌘↵</code> 替换原文；剪贴板仅采纳 60s 新复制，克制不打扰。</sub>
    </td>
  </tr>
</table>

---

## 30 秒快速上手

| 试着这样做 | 立即完成什么 |
| :--- | :--- |
| `xiangmu` / `xm` / `年报 复盘 pdf` | 中文全拼、首字母与常用应用缩写（`vsc` / `wx` / `ps`）瞬时命中；支持 `"精确短语"` 与真实扩展名过滤 |
| 在「打开 / 保存」弹窗内呼出 Lumen | **Quick Switch**：置顶当前访达 / 资源管理器窗口目录，全盘搜目录回车直切弹窗路径，不覆盖保存文件名 |
| 划词 / 选文件后直敲 `tr` 或 `qa` | 自动带入选中文本（支持原生、Edge/Chrome、Antigravity / VS Code）或 **60 秒内**新复制文本；`⌘↵` / `Ctrl+↵` 原位替换，`⌘⇧⌫` 剥离 |
| 选中文件夹按 `Tab` / `kh 报价` | 多层目录作用域下钻（带空格路径也稳）与项目别名限定检索；`⌘K` / `Ctrl+K` 支持复制真实文件、复制路径/名称、终端打开 |
| Windows 资源管理器选中文件按 `空格` | **Windows 独有 QuickLook**（设置可开关）：类 macOS 空格秒看图片、视频流、代码、Office 与连续滚动 PDF |
| 输入短语别名 `ribao` / `sig` | 独立常用短语库自动展开 `{{date}}`、`{{time}}`、`{{datetime}}`、`{{clipboard}}` 并一键粘贴 |
| `win` / `cb` / `img 帆船` | 横竖屏自适应分屏与一键恢复、私密图文剪贴板即时预览、以及 100% 离线以文搜图 |

<details>
<summary>展开完整指令与快捷键速查表（macOS / Windows）</summary>

| 指令 / 快捷键 | 用途说明 |
| :--- | :--- |
| **`⌘Y` / `Ctrl+Y`** | 在搜索面板右侧打开 / 关闭**面板内嵌预览**（Markdown / 无锁防抖 Word / 多表 Excel / 代码 / 连续滚动或命中页高亮 PDF） |
| **`空格`**（浏览列表 / Win 资源管理器） | 打开 / 关闭按比例自适应缩放的**独立悬浮预览窗**（Windows 支持在文件资源管理器直接按空格 QuickLook） |
| **`⌘K` / `Ctrl+K`** | 打开右键上下文动作菜单（复制文件实体、复制路径/文件名、在终端中打开、打开方式、在所在目录搜索、关联音视频） |
| **`tr:en 文本`** / 划词后只输 **`tr`** | 输入框内流式翻译；`↩` 复制译文，可编辑选区完成后 **`⌘↵` / `Ctrl+↵`** 一键原位替换原文 |
| **`qa 问题`** / 划词后只输 **`qa`** | 本地或自定义大模型即时问答；随时按 `Esc` 中断 |
| **`⌘⇧⌫` / `Ctrl+Shift+Backspace`** | 保留搜索框已输指令，一键剥离附带的选中/剪贴板上下文且下次不再复活 |
| **`img 关键词`** | 显式本地以文搜图与语义文档召回（主框输入高频词也会自动召回高相关本地图片） |
| **`$100 to cny`** / `100美元换人民币` | 基于本地日更缓存的 0ms 汇率与单位换算（离线可用） |
| **直接输中英文单词**（macOS） | 无前缀调用 macOS 系统词典展示释义卡片（继续敲空格恢复普通搜索） |
| **`?`** | 浏览全部内置效率指令、快速链接别名与分屏动作（支持 `Tab` 快捷补全） |

</details>

---

## 六大核心痛点一次搞定

### 01 · 全盘百万文件秒搜，不用再求着 Spotlight 干活
- **167 万实盘 ~1 ms 秒出结果**：自研 Rust 常驻引擎摆脱系统 `mds` 假死与漏搜。在 **1,667,692 条真实磁盘文件** 上仅占 **144.7 MiB** 内存，拼音首字母 **0.79 ms**、中文双字 **0.85–0.93 ms**，无结果查询 **1.75 ms** 立即排空，怎么打都不卡。
- **天生懂中文与个人记忆**：开箱即用全拼、首字母与 `vsc` / `wx` / `ps` 等缩写黑话；仅以本地不可逆哈希记住你高频打开的对应偏好，常用工作文件优先置顶，老旧归档和备份目录自动靠后。
- **看啥不用打开就能精读**：双端按 **`⌘Y` / `Ctrl+Y`** 开面板内嵌预览，按 **`空格`** 弹自适应独立浮窗——离线秒开 Markdown（含本地插图与深浅图，外链零转圈）、无锁防抖 Word/RTF（长文档高速连切零空白卡顿）、多工作表 Excel（自动跳到匹配 Sheet）、源码与 PDF（macOS 命中页琥珀色高亮 / Windows **连续滚动可缩放多页渲染**）；Windows 还额外内置**文件资源管理器空格 QuickLook**（支持图片、视频流、网页、Office 与 PDF，设置页可一键开关）。
- **双端统一原生外壳，告别 Electron**：macOS 采用 `AppKit / SwiftUI` + `FSEvents`；Windows 11/10 采用 `Win32 + WebView2` + `ReadDirectoryChangesW`（支持多盘符与可选 NTFS MFT 加速、便携版 `portable.flag`）。

### 02 · 弹窗秒切 & Tab 钻取：终于不用一遍遍拖文件夹了
- **文件弹窗秒切（Quick Switch）**：在 Chrome、Edge、微信、文本编辑的「打开 / 另存为」弹窗里呼出 Lumen，置顶访达开着的目录或全盘模糊直搜——回车立刻切入目标路径，另存为严格保留原文件名，不碰剪贴板，焦点离开就中止。
- **`Tab` 目录作用域 & 项目别名**：选定任意文件夹按 **`Tab`** 就能锁进紧凑面包屑小范围搜（带空格路径也稳，`Backspace` 退一级、`Esc` 退出）；给项目绑个短别名，输入 `kh 报价` 只搜这一堆文件。
- **`⌘K` 顺手动作补全**：复制真实文件实体（未下载云盘文件严禁误复制）、在 Ghostty / Warp / iTerm2 / WezTerm / Alacritty / Terminal 中一键打开、调用「打开方式」或在所在目录再搜一遍。

### 03 · 划词直通 + 60 秒新鲜剪贴板：想翻哪段就翻哪段
- **全应用覆盖（含 Electron / Antigravity）**：呼出瞬间按需抓取选中文字或访达选中文件（最多 32 个，绝不偷读文件内容），同时覆盖原生应用、浏览器和 **Antigravity、VS Code 等 Electron 应用**；直敲 `tr` 翻译，编辑区完成按 **`⌘↵`** 直接原位替换原文。
- **拿掉陈年剪贴板的骚扰**：后台绝不偷读正文，只接管 Lumen 运行期间、**最近 60 秒内**新复制的非敏感纯文本；一旦用于翻译/问答/网页搜索/脚本，或按下 **`⌘⇧⌫`** 剥离，旧剪贴板就绝不再复活烦你。

### 04 · 独立「常用短语」库：常用模板永不被历史刷没
- **独立持久化，不和剪贴板挤着被冲走**：在「设置 → 常用短语」集中管理周报模板、常用回复、邮件签名、命令行模板，独立存储并兼容旧版自动迁移。
- **短别名 + 动态变量**：输入 `ribao` / `sig` 等短别名实时展开右侧预览，支持空搜索框可选置顶及 `{{date}}`、`{{time}}`、`{{datetime}}`、`{{clipboard}}` 动态变量一键粘贴。

### 05 · 免费本地 AI & 以文搜图：断网也能问答、靠描述找截图
- **内置 Gemma 2 + 本机 `oMLX` / `Ollama` 自由搭**：设置页一键下载校验内置 **Gemma 2** 文本与搜图模型（支持 macOS Metal 与 Windows Vulkan/AVX2、HuggingFace 与 **HF-Mirror** 国内镜像及离线导入），也可把文本语义和 `tr` / `qa` 问答接到本机回环上的 **oMLX / Ollama** 服务，并独立保留本地以文搜图。
- **记不清文件名也能找截图**：输 `img 关键词` 或自然语言描述直接搜局部图片画面或文字（高频词从主搜索框也能自动召回高相关图片）；机身变热或用电池时后台自动降速静音，默认跳过 `node_modules`、`target`、`venv` 等开发目录，同时主动保留 `Obsidian`、`Notes`、`Wiki` 个人知识库。

### 06 · 顺手又好用的日常效率套件：装这一个顶好几个插件
- **横竖屏自适应分屏（`win`）**：自动感知屏幕方向与边界防重叠排版，排错了一键批量恢复原状。
- **日常原生小工具一次齐备**：私密图文剪贴板历史自动预览（`cb`）、无前缀系统词典（macOS）、基于本地日更缓存的 0ms 汇率与单位换算、Chrome/Edge/Arc/Brave/Safari 多浏览器书签、按需开启的通讯录/日历（一键入会）/提醒事项，以及支持**正式版 / 测试版双通道**与校验回滚保护的原位自动更新。

---

## 界面与工作流预览

### 视觉优先搜索 & 全格式预览（深浅色自适应）

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/search-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/readme/search-light.png">
    <img src="assets/readme/search-light.png" width="96%" alt="Lumen 全格式统一视觉预览与 PDF 命中页高亮展示">
  </picture>
</p>

### 核心效率工作流全景（Quick Switch · 划词与 60s 新鲜度 · 常用短语 · 智能分屏）

<p align="center">
  <img src="assets/readme/workflows-showcase-zh.png" width="96%" alt="Lumen 文件弹窗秒切、划词与 60 秒新鲜剪贴板直通、独立短语库及智能分屏展示">
</p>

### 原生设置中心与「常用短语」管理（深浅色自适应 · 实机截图）

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/settings-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/readme/settings-light.png">
    <img src="assets/readme/settings-light.png" width="96%" alt="Lumen 原生设置中心与独立常用短语管理界面（深浅色实机截图）">
  </picture>
</p>

---

## 竞品横向对比

<p align="center">
  <img src="assets/readme/comparison-zh.png" width="96%" alt="Lumen 与 Spotlight、Raycast、Alfred、Oil Find 核心高频体验一图横向对比">
</p>

- **👉 什么时候直接选 Lumen？**：想要 **100% MIT 免费开源、0 订阅、零上传**，在一个原生入口里同时搞定「毫秒全盘秒搜 + 弹窗秒切 + 划词翻译/问答 + 独立短语 + 离线 AI + 智能分屏」。
- **何时选 Raycast / Alfred？**：你的工作流重度依赖 Linear、Jira、Notion、Figma 等数百个第三方 SaaS 扩展生态。
- **何时选 Oil Find / DigUp？**：只需要极简纯文件名查找器（Oil Find），或专攻多模态复杂文档深搜研究（DigUp）。
- **与 Raycast / Alfred 共存**：不需要推翻顺手的 SaaS 插件习惯——保留 Raycast / Alfred 处理云端扩展，将 Lumen 绑定为 `⌥Space`，专注承担百万级全盘与拼音秒搜、文件弹窗 Quick Switch、Office/PDF 原页预览与本地免费 AI。

<details>
<summary>展开可检索对比明细表（含 DigUp）</summary>

| 维度 | **Lumen** | **Spotlight** | **Raycast** | **Alfred** | **Oil Find** | **DigUp** |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **全盘文件名引擎** | **自研原生内存引擎**（不依赖 Spotlight） | 系统 `mds` | 依赖 Spotlight | 依赖 Spotlight | 自研 C 极速扫描 | 侧重内容切片检索 |
| **百万文件内存 & 拼音** | **~138–145 MiB**，原生全拼/首字母/缩写 | 系统守护进程 | 需社区扩展 | 需第三方工作流 | 极低内存 + 原生拼音 | 随向量与模型规模变化 |
| **本地 AI & PDF 原页高亮** | **免费内置**新老 Office/字幕 + Gemma 2/oMLX，**PDF 原页高亮跳转** | 仅关键词与打开文件 | AI 需付费 Pro 订阅 | 需付费 Powerpack | 正文/搜图需付费 Pro | **免费开源**多模态深搜 |
| **弹窗 Quick Switch & `Tab` 作用域** | **原生支持**（零剪贴板污染、不覆盖文件名） | 不支持 | 仅部分扩展变通 | 仅通过插件工作流 | 不支持 | 不支持 |
| **划词直通（60s 新鲜度）& 短语库** | **原生 + 浏览器 + Electron**，`⌘↵` 替换、`⌘⇧⌫` 剥离、独立短语库 | 不支持 | Snippets 需内置入口 | Snippets 需 Powerpack | 不支持 | 不支持 |
| **云盘防误下载 & 分屏/剪贴板** | **零静默下载** + 外置/NAS + 自适应分屏 + 私密剪贴板 | 依赖系统默认 | 插件生态极强 | Workflows 生态成熟 | 专注找文件，防云占位 | 专注文档解析 |
| **开源与费用** | **MIT 100% 免费开源（0 订阅）** | 闭源系统组件 | 基础免费 / Pro 订阅 | 基础免费 / Powerpack 付费 | 文件名开源 / Pro 收费 | **免费开源** |

</details>

---

## 实测性能表现

> **可复现基准说明**：以下数据均在 Apple Silicon（M5 Max · 128 GiB）实机通过仓库公开基准脚本测量。详见 [基准协议](docs/BENCHMARK.md)、[Spotlight 对照报告](benchmarks/v0.5.1-spotlight.md) 与 [百万文件基线](benchmarks/v0.4-baseline.md)。
>
> **16GB / 24GB Apple Silicon 机型内存说明**：仅使用核心全盘文件名秒搜、弹窗 Quick Switch、预览与常用短语时**无需加载任何 AI 模型**，167 万真实文件仅占 **144.7 MiB** 内存（`< 64 GiB` 机型名称索引硬上限 `256 MiB`），16GB 机型轻松常驻；开启可选离线语义与以文搜图后，向量缓存按本机物理内存自动按比例封顶（文本向量上限为物理内存 **2.5%**——16GB 约 `410 MiB` / 24GB 约 `614 MiB`，最高 `1,024 MiB`；图像向量上限 **1%**——16GB 约 `164 MiB` / 24GB 约 `246 MiB`，最高 `512 MiB`）。

<p align="center">
  <img src="assets/readme/benchmark-chart-zh.png" width="96%" alt="Lumen 与 Spotlight 实测检索耗时（Log10 对数刻度）及百万文件线性内存图表">
</p>

### 1. 同机同目录对照：Lumen vs macOS Spotlight（`mdfind`）

| 检索方式（150 次随机交错查询） | p50 耗时 | p95 耗时 | p99 耗时 | 常驻内存 / 备注 |
| :--- | ---: | ---: | ---: | :--- |
| **macOS Spotlight（`mdfind` CLI）** | 42.78 ms | 46.51 ms | 50.08 ms | 系统后台索引 CLI 查询 |
| **Lumen CLI（`lumen query` 冷启动）** | **6.43 ms** | **7.76 ms** | **9.90 ms** | 每次全新启动进程，**p95 比 Spotlight 快 6 倍** |
| **Lumen 常驻服务（GUI 实际通道）** | **0.013 ms** | **0.031 ms** | **0.057 ms** | 常驻内存 **10.59 MiB**；新建 120 文件 **14.5 ms** 可查 |

### 2. 百万级全盘与本地 AI 实测摘要

| 实测场景 | 数据规模 | 实测结果 | 真实体验 |
| :--- | :--- | :--- | :--- |
| **真实磁盘全盘文件名检索** | **1,667,692 个文件** | 拼音首字母 **0.79 ms** · 中文双字 **0.85–0.93 ms** · 空查询排空 **1.75 ms** | 常驻 **144.7 MiB**，按键即出结果 |
| **标准 APFS 合成基准** | **100,000 / 1,000,000 文件** | 10 万 p95 **<= 0.18 ms**（**31.4 MiB**）· 100 万 p95 **<= 1.20 ms**（**137.6 MiB**） | 4,000 次热查 Top-20 准确率 **100%** |
| **大规模本地语义向量评分** | **699,050 × 768 维向量** | 单次评分 **5.65 ms**（较上代提速 **38×**），向量内存减半至 **1,024 MiB** | 近 70 万片段毫秒级语义召回 |
| **大体积 Office 与静音索引** | **21 MB `.pptx` / 1.67M 库** | 21 MB 演示文稿提取 **11.8 ms**（峰值 **10.7 MiB**）；模型内存降低 **>50%** | 大文档秒入库，后台索引安静不发热 |

---

## 4 条硬性隐私与安全底线

Lumen 把隐私克制与系统稳定性做成工程硬边界，而不是一纸免责声明：

1. **100% 本地优先，零遥测上报**：不收集任何埋点与搜索记录；查询偏好只在本地以不可逆哈希存储；AI 翻译/问答只有你主动回车时才会发往你配置的本地或自定义接口。
2. **云盘零偷下载，NAS 不存密码**：对 iCloud Drive、OneDrive 里的“仅在线”占位文件绝不静默拉取下载（仅主动点击预览才可带进度取消下载）；外置盘与 SMB/NFS/AFP/WebDAV 共享独立管理，不落盘保存网络共享凭据。
3. **密码框与剪贴板硬隔离**：焦点命中密码输入框或 5 类主流密码管理器敏感标记时立即硬中止，不读取屏幕也不碰剪贴板；后台只看剪贴板变化计数，绝不静默偷读正文，且严守 **60 秒新鲜度 + 消费后屏蔽**。
4. **权限最小化，按需才要**：找文件、预览、常用短语、系统词典和汇率换算开箱即用；只有「弹窗秒切、划词直通、分屏」会请求一次「辅助功能」；通讯录 / 日历 / 提醒事项默认关闭、零主动权限弹窗。

---

## 快速安装与文档

### 1. 直接下载（推荐 · macOS & Windows）

#### macOS（Apple Silicon M1+ · macOS 14 Sonoma+）

1. 前往 [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) 下载 **`Lumen-macos-arm64.dmg`**（或 `.zip`）。
2. 将 **`Lumen.app`** 拖入 `/Applications`（可用 `shasum -a 256 -c SHA256SUMS.txt` 校验）。

> **首次打开与免重授权说明**：
> - 若首次打开提示“无法验证开发者”，在终端执行一次：`xattr -dr com.apple.quarantine /Applications/Lumen.app`
> - 支持在设置中直接**原位自动更新**（不产生双份 App，支持切换正式版/测试版通道）。若希望跨版本自动更新后**永久保留辅助功能与目录权限**，在终端运行一次：
> ```sh
> sh scripts/setup-local-signing.sh /Applications/Lumen.app
> ```

#### Windows（Windows 11 / 10 x64 · 内置 Edge WebView2 Runtime）

前往 [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) 下载以下任一产物（可用 `SHA256SUMS.txt` 校验）：

- **安装版（推荐）**：`Lumen-<version>-win64-setup.exe` —— 每用户静默安装，**无需管理员/UAC 权限**，内置自动更新与正式版/测试版通道切换。
- **便携版**：`Lumen-<version>-win64-portable.zip` —— 解压即用（内置 `portable.flag`），索引、配置与模型全部保存在程序目录 `data/` 下，不写系统注册表。

> 默认全局热键为 `Alt+Space`（可在设置中修改）；Windows 独有的**资源管理器空格 QuickLook** 默认开启，也可在设置页一键开关。

### 2. Homebrew Cask（macOS）

```sh
brew install --cask --no-quarantine surfire/tap/lumen
```

升级可执行 `brew upgrade --cask --no-quarantine surfire/tap/lumen`（完全卸载可加 `--zap` 清理索引与配置）；仓库内模板 [`packaging/homebrew/Casks/lumen.rb`](packaging/homebrew/Casks/lumen.rb) 随发版与 `Surfire/homebrew-tap` 自动同步。

### 3. 推荐的 3 步首次上手配置（约 1 分钟）

1. **停用系统 Spotlight `⌘Space` 并接管**（可选）：在系统设置「键盘 → 键盘快捷键 → 聚焦」取消勾选显示聚焦搜索后，在 Lumen「通用」设置绑定 `⌘Space`。
2. **授权一次「辅助功能」**（解锁完全体）：在 Lumen 中使用弹窗秒切、划词直通或分屏时按系统引导勾选 Lumen；长期从源码自用建议使用固定本地证书签名，跨版本升级无需重新授权。
3. **开启你想要的快捷能力**：在「设置 → 常用短语」添加 1 条日报/签名模板；若需语义全文或搜图，前往「设置 → AI 与模型」一键下载内置 **Gemma 2**（支持 HF-Mirror）或填写本机 `oMLX` / `Ollama` 地址。

### 4. 从源码编译安装

```sh
# macOS：1. 快速开发构建与试跑
scripts/build-app.sh
open target/Lumen.app

# macOS：2. 一次性本地签名（跨版本原位自动更新保留辅助功能与目录权限）
sh scripts/setup-local-signing.sh /Applications/Lumen.app

# macOS：3. 从源码指定固定本地签名构建安装
LUMEN_SIGN_IDENTITY="Lumen Local Code Signing" scripts/build-app.sh
python3 scripts/install-app.py install target/Lumen.app

# Windows (PowerShell)：构建与打包安装版 / 便携版
cargo test --manifest-path windows/Cargo.toml --locked
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-win-installer.ps1
```

### 5. 进阶文档与开发验证门禁

- **主页与开源协作**：[Lumen 官网主页](https://surfire.github.io/Lumen/) · [社区讨论 Discussions](https://github.com/Surfire/Lumen/discussions) · [贡献指南 CONTRIBUTING](CONTRIBUTING.md) · [安全策略 SECURITY](SECURITY.md)
- **使用与配置**：[完整使用指南 Wiki](https://github.com/Surfire/Lumen/wiki)（[仓库源码](wiki/Home.md)） · [离线语义配置](docs/offline-gemma.md) · [多模态以文搜图](docs/offline-image-search.md) · [翻译与问答配置](docs/TRANSLATION.md) · [升级与回滚](docs/UPGRADING.md)
- **架构与基准**：[系统架构设计](docs/ARCHITECTURE.md) · [性能基准协议](docs/BENCHMARK.md) · [兼容性说明](docs/COMPATIBILITY.md) · [发布指南](docs/RELEASING.md) · [更新日志](CHANGELOG.md) · [第三方许可](THIRD_PARTY.md)

<details>
<summary>展开本地 lint、单元测试与 GUI smoke 验证命令</summary>

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
scripts/build-app.sh
LUMEN_SMOKE=1 scripts/build-app.sh
python3 scripts/smoke-app.py
python3 scripts/smoke-launcher.py
python3 scripts/smoke-relaunch.py target/Lumen.app
python3 scripts/smoke-translation.py
python3 scripts/smoke-updater.py
python3 scripts/smoke-install-app.py
```

</details>

<details>
<summary>分享与宣传长图打包（欢迎在微信群 / 社区安利 Lumen）</summary>

如果你喜欢 Lumen，欢迎直接保存下面 3 张带二维码的高清长图发给同样被 Spotlight 折磨的 Mac 朋友或技术交流群：

- [微信群推荐海报（实机细节对比 + 二维码）](assets/promo/lumen-wechat-poster-zh.png)
- [全功能亮点一图流长图（6 大痛点模块 + 性能 + 隐私底线）](assets/promo/lumen-features-overview-zh.png)
- [五款工具横向对比图（高清表格 + 选型建议 + 二维码）](assets/promo/lumen-comparison-zh.png)

</details>

## 开源协议与商标声明

- **源代码许可**：本仓库源代码基于 [MIT License](LICENSE) 开源。产品与工程灵感致敬 Tinycast、Oil Find、DigUp 与 Luminator Index。
- **名称与图标保留（Trademark Notice）**：MIT 协议仅授权源代码使用，不包含商标或品牌授权。**“Lumen”** 名称及官方应用图标/Logo 资产（包括 `app/Assets/`、`windows/assets/`、`assets/readme/lumen-logo.png` 等）仅限本仓库（`Surfire/Lumen`）的官方发行版使用。任何第三方分发、修改版或商业衍生版本均应使用独立的软件名称与图标，不得暗示由原作者官方出品或背书。
