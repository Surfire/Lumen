<p align="center">
  <img src="assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>在 macOS 上同时补齐毫秒级全盘搜索、文件弹窗秒切、划词直通与免费离线 AI。</strong><br>
  原生 Rust + AppKit/SwiftUI 构建，一个快捷键覆盖百万文件检索、PDF 命中页高亮、独立短语库与自适应分屏。
</p>

<p align="center">
  <a href="https://github.com/Surfire/Lumen/releases/latest"><img src="https://img.shields.io/github/v/release/Surfire/Lumen?style=flat-square&color=e11d48&label=Release" alt="Latest Release"></a>
  <a href="https://github.com/Surfire/Lumen/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Surfire/Lumen/ci.yml?branch=main&style=flat-square&label=CI" alt="CI Status"></a>
  <img src="https://img.shields.io/badge/Platform-Apple_Silicon_%7C_macOS_14%2B-1e293b?style=flat-square" alt="Platform">
  <img src="https://img.shields.io/badge/Engine-Rust_%2B_AppKit%2FSwiftUI-0f172a?style=flat-square" alt="Stack">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-10b981?style=flat-square" alt="MIT License"></a>
</p>

<p align="center">
  <a href="#高频效率动图演示">动图演示</a> ·
  <a href="#30-秒快速上手">30 秒上手</a> ·
  <a href="#为什么换掉-spotlight">核心能力</a> ·
  <a href="#界面与工作流预览">界面预览</a> ·
  <a href="#实测性能与同类对比">性能与对比</a> ·
  <a href="#隐私与安全边界">隐私边界</a> ·
  <a href="#快速安装与文档">安装与上手</a> ·
  <a href="README.en.md">English</a>
</p>

<p align="center">
  <img src="assets/readme/lumen-hero-zh.png" width="100%" alt="Lumen：macOS 原生极速检索、文件弹窗 Quick Switch、划词直通与本地 AI">
</p>

---

## 高频效率动图演示

<table>
  <tr>
    <td width="50%" align="center">
      <img src="assets/readme/demo-quick-switch.gif" width="100%" alt="打开/保存弹窗 Quick Switch 秒切目标目录实机录屏"><br>
      <sub><b>实机录屏 · 文件弹窗秒切 (Quick Switch)</b>：保存/打开弹窗内呼出，直接切入访达窗口目录或全盘模糊直达，保留原文件名且零剪贴板污染。</sub>
    </td>
    <td width="50%" align="center">
      <img src="assets/readme/demo-selection-context.gif" width="100%" alt="划词感知、即时翻译与 Command+Return 原位替换实机录屏"><br>
      <sub><b>实机录屏 · 划词即用 &amp; 原位替换</b>：感知原生/浏览器/Electron 选区，直敲 <code>tr</code> 翻译后按 <code>⌘↵</code> 替换原文；剪贴板仅采纳 60s 新复制，克制不打扰。</sub>
    </td>
  </tr>
</table>

---

## 30 秒快速上手

| 试着这样做 | 立即完成什么 |
| :--- | :--- |
| `xiangmu` / `xm` / `年报 复盘 pdf` | 中文全拼、首字母与常用应用缩写（`vsc` / `wx` / `ps`）瞬时命中；支持 `"精确短语"` 与真实扩展名过滤 |
| 在「打开 / 保存」弹窗内呼出 Lumen | **Quick Switch**：置顶当前访达窗口目录，全盘搜目录回车直切弹窗路径，不覆盖保存文件名 |
| 划词 / 选文件后直敲 `tr` 或 `qa` | 自动带入选中文本（支持原生、浏览器、Antigravity/VS Code）或 **60 秒内**新复制文本；`⌘↵` 原位替换，`⌘⇧⌫` 剥离 |
| 选中文件夹按 `Tab` / `kh 报价` | 多层目录作用域下钻（兼容空格路径）与项目别名限定检索；`⌘K` 支持复制文件、终端打开、打开方式 |
| 输入短语别名 `ribao` / `sig` | 独立常用短语库自动展开 `{{date}}`、`{{time}}`、`{{datetime}}`、`{{clipboard}}` 并一键粘贴 |
| `win` / `cb` / `img 帆船` | 横竖屏自适应分屏与一键恢复、私密剪贴板即时预览、以及 100% 离线跨模态语义搜图 |

<details>
<summary>展开完整指令与快捷键速查表</summary>

| 指令 / 快捷键 | 用途说明 |
| :--- | :--- |
| **`⌘Y`** | 在搜索面板右侧打开 / 关闭**面板内嵌预览**（Markdown / Word / 多表 Excel / 代码 / PDF 匹配页高亮） |
| **`空格`**（浏览列表时） | 打开 / 关闭按比例自适应缩放的**独立悬浮预览窗**（输入打字时空格正常上屏） |
| **`⌘K`** | 打开右键上下文动作菜单（复制文件实体、在终端中打开、打开方式、在所在目录搜索、关联音视频） |
| **`tr:en 文本`** / 划词后只输 **`tr`** | 输入框内流式翻译；`↩` 复制译文，可编辑选区完成后 **`⌘↵`** 一键原位替换原文 |
| **`qa 问题`** / 划词后只输 **`qa`** | 本地或自定义大模型即时问答；随时按 `Esc` 中断 |
| **`⌘⇧⌫`** / 点横幅 **`×`** | 保留搜索框已输指令，一键剥离附带的选中/剪贴板上下文且下次不再复活 |
| **`img 关键词`** | 显式跨模态本地以文搜图与语义文档召回（主框输入高频词也会自动召回高相关本地图片） |
| **`$100 to cny`** / `100美元换人民币` | 基于本地日更缓存的 0ms 汇率与单位换算（离线可用） |
| **直接输中英文单词** | 无前缀调用 macOS 系统词典展示释义卡片（继续敲空格恢复普通搜索） |
| **`?`** | 浏览全部内置效率指令、快速链接别名与分屏动作 |

</details>

---

## 为什么换掉 Spotlight

### 1. 全盘百万文件 ~1 ms 秒搜，命中即直达预览
- **自研常驻内存引擎**：摆脱系统 `mds` 索引卡顿与漏搜，在 **1,667,692 条真实磁盘文件** 上仅占 **144.7 MiB** 内存，拼音首字母 **0.79 ms**、中文双字 **0.85–0.93 ms**，无结果查询 **1.75 ms** 立即排空绝不卡顿。
- **原生汉语拼音与私密记忆**：内建全拼、首字母与常见应用缩写；仅以本地不可逆哈希记住“查询词 → 目标”偏好，优先呈现实用工作文件并自动降权旧归档与备份目录。
- **全格式统一视觉预览**：任意文件按 **`⌘Y`** 面板内嵌预览、按 **`空格`** 悬浮独立精读，离线瞬时渲染 Markdown（含本地相对插图与深浅色图片，外链零转圈）、Word/RTF、多工作表 Excel（自动定位匹配 Sheet）、源码与 **PDF 命中页琥珀色高亮**；命中 `.srt` / `.vtt` 字幕时还可一键关联打开同目录音视频。

### 2. 专治 macOS 找文件与切目录的真正痛点
- **文件弹窗秒切（Quick Switch）**：在 Chrome、Edge、微信、文本编辑等应用的「打开 / 保存」弹窗中呼出 Lumen，自动识别访达活跃目录并支持全盘模糊跳目录——选文件自动定位、另存为严格保留原文件名，不占用也不污染剪贴板，焦点离开弹窗时安全中止。
- **`Tab` 目录作用域与项目别名**：在任意文件夹按 **`Tab`** 即可缩进为紧凑面包屑作用域（兼容带空格路径，`Backspace` 逐级退回、`Esc` 退出）；为项目路径绑短别名后，输入 `kh 报价` 只搜该项目目录。
- **`⌘K` 文件动作补全**：直接复制真实文件对象（严格阻断云盘未下载文件误复制）、在 Ghostty / Warp / iTerm2 / WezTerm / Alacritty / Terminal 中一键打开、调用「打开方式」或在所在目录继续搜索。

### 3. 划词即用、60 秒新鲜剪贴板与独立短语库
- **全应用划词 & Electron 兼容**：呼出瞬间按需抓取选中文字与访达选中文件（最多 32 个，绝不偷读文件内容）；通过懒激活无障碍树与多策略读取，同时覆盖原生应用、浏览器以及 **Electron / Chromium 应用（Antigravity、VS Code 等）**。
- **克制的 60 秒剪贴板新鲜度**：仅将 Lumen 运行期间、**60 秒内**外部新复制的非敏感纯文本代入上下文横幅；一旦用于翻译/问答/网页搜索/脚本，或按下 **`⌘⇧⌫`** 取消，以及超过 60 秒无新复制，旧剪贴板内容都不会再次打扰你。
- **永不被历史冲掉的「常用短语」**：在「设置 → 常用短语」集中管理固定模板，采用独立持久化存储并兼容旧版平滑迁移，支持短别名、实时展开预览、空搜索框可选置顶及 `{{date}}`、`{{time}}`、`{{datetime}}`、`{{clipboard}}` 动态变量。

### 4. 免费离线本地 AI 与日常原生工具箱
- **Gemma 2 一键内置 + 本机 oMLX / Ollama 解耦接入**：支持在设置页一键下载校验内置 **Gemma 2** 文本与多模态搜图模型（可选 HuggingFace 或 **HF-Mirror** 国内镜像），或连接本机回环上的 **oMLX / Ollama** 服务提供文本语义与 `tr`/`qa` 问答，且独立保留本地以文搜图。
- **静音温控与智能降噪**：依据机身温控与电池状态动态节流索引；默认跳过 `node_modules`、`target`、Python 虚拟环境与本地大模型目录，并主动豁免 `Obsidian`、`Notes`、`Wiki` 等个人知识库。
- **一站式原生套件**：横竖屏感知防重叠分屏与一键批量恢复（`win`）、私密剪贴板历史预览（`cb`）、无前缀系统词典、0ms 本地缓存汇率/单位换算、Chrome/Edge/Arc/Brave/Safari 多浏览器书签、按需授权的通讯录/日历（一键入会）/提醒事项，以及带签名校验和回滚保护的 24 小时自动更新。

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

## 实测性能与同类对比

> **可复现基准说明**：以下数据均在 Apple Silicon（M5 Max · 128 GiB）实机通过仓库公开基准脚本测量。详见 [基准协议](docs/BENCHMARK.md)、[Spotlight 对照报告](benchmarks/v0.5.1-spotlight.md) 与 [百万文件基线](benchmarks/v0.4-baseline.md)。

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

### 3. 同类工具横向对比

| 维度 | **Lumen** | **Spotlight** | **Raycast** | **Alfred** | **Oil Find** | **DigUp** |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **全盘文件名引擎** | **自研原生内存引擎**（不依赖 Spotlight） | 系统 `mds` | 依赖 Spotlight | 依赖 Spotlight | 自研 C 极速扫描 | 侧重内容切片检索 |
| **百万文件内存 & 拼音** | **~138–145 MiB**，原生全拼/首字母/缩写 | 系统守护进程 | 需社区扩展 | 需第三方工作流 | 极低内存 + 原生拼音 | 随向量与模型规模变化 |
| **本地 AI & PDF 原页高亮** | **免费内置**新老 Office/字幕 + Gemma 2/oMLX，**PDF 原页高亮跳转** | 仅关键词与打开文件 | AI 需付费 Pro 订阅 | 需付费 Powerpack | 正文/搜图需付费 Pro | **免费开源**多模态深搜 |
| **弹窗 Quick Switch & `Tab` 作用域** | **原生支持**（零剪贴板污染、不覆盖文件名） | 不支持 | 仅部分扩展变通 | 仅通过插件工作流 | 不支持 | 不支持 |
| **划词直通（60s 新鲜度）& 短语库** | **原生 + 浏览器 + Electron**，`⌘↵` 替换、`⌘⇧⌫` 剥离、独立短语库 | 不支持 | Snippets 需内置入口 | Snippets 需 Powerpack | 不支持 | 不支持 |
| **云盘防误下载 & 分屏/剪贴板** | **零静默下载** + 外置/NAS + 自适应分屏 + 私密剪贴板 | 依赖系统默认 | 插件生态极强 | Workflows 生态成熟 | 专注找文件，防云占位 | 专注文档解析 |
| **开源与费用** | **MIT 100% 免费开源** | 闭源系统组件 | 基础免费 / Pro 订阅 | 基础免费 / Powerpack 付费 | 文件名开源 / Pro 闭源 | **免费开源** |

- **适合选 Lumen**：你需要一个**纯开源、零云端上传、极简低占用**的原生入口，把“百万文件秒搜 + 弹窗快速切目录 + 划词翻译/问答 + 独立短语库 + 免费离线 AI + 智能分屏”一次配齐。
- **适合选 Raycast / Alfred**：你的日常流程重度绑定 Linear、Jira、Notion、Figma 等数百个第三方 SaaS 扩展生态。
- **适合选 Oil Find / DigUp**：你只想保留极简纯文件名检索（Oil Find）或专攻复杂多模态文档深搜研究（DigUp）。

---

## 隐私与安全边界

Lumen 把隐私克制与系统稳定性做成工程硬边界，而不是一纸免责声明：

1. **100% 本地优先、零遥测上报**：不收集埋点与搜索记录；查询偏好仅在本地存储不可逆哈希；AI 翻译/问答仅在你主动按回车提交时向你配置的本地或自定义接口发送当前内容。
2. **云盘零静默下载 & NAS 零密码落盘**：对 iCloud Drive、OneDrive 中的“仅在线”占位文件绝不自动拉取下载；外置移动硬盘与 SMB/NFS/AFP/WebDAV 共享独立管理，不在本地落盘保存网络共享凭据。
3. **密码与剪贴板隐私硬隔离**：焦点命中密码输入框（包括多层嵌套子元素）或 5 类主流密码管理器敏感标记时立即硬中止，不激活无障碍树也不回退剪贴板；后台仅检查剪贴板变更计数与类型，绝不后台静默读取正文，且采用 **60 秒新鲜度 + 消费后屏蔽** 防残留打扰。
4. **权限最小化、按需开启**：文件检索、快捷预览、短语模板、系统词典与汇率计算开箱即用；仅「弹窗 Quick Switch、划词直通、窗口分屏」需要「辅助功能」权限；通讯录 / 日历 / 提醒事项默认关闭、零主动权限弹窗。

---

## 快速安装与文档

### 1. 直接下载（推荐）

适用环境：**Apple Silicon Mac（M1 及以上）** · **macOS 14 Sonoma 及更高版本**。

1. 前往 [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) 下载 **`Lumen-macos-arm64.dmg`**（或 `.zip`）。
2. 将 **`Lumen.app`** 拖入 `/Applications`（可用 `shasum -a 256 -c SHA256SUMS.txt` 校验）。

> **首次打开说明**：开源社区构建未使用付费 Apple 开发者公证账号。若系统提示“无法验证开发者”，在终端执行一次以下命令即可放行：
> ```sh
> xattr -dr com.apple.quarantine /Applications/Lumen.app
> ```

### 2. Homebrew Cask

仓库提供 [`packaging/homebrew/Casks/lumen.rb`](packaging/homebrew/Casks/lumen.rb)（升级可执行 `brew upgrade --cask lumen`，完全卸载可加 `--zap` 清理索引与配置）。

### 3. 推荐的 3 步首次上手配置（约 1 分钟）

1. **停用系统 Spotlight `⌘Space` 并接管**（可选）：在系统设置「键盘 → 键盘快捷键 → 聚焦」取消勾选显示聚焦搜索后，在 Lumen「通用」设置绑定 `⌘Space`。
2. **授权一次「辅助功能」**（解锁完全体）：在 Lumen 中使用弹窗秒切、划词直通或分屏时按系统引导勾选 Lumen；长期从源码自用建议使用固定本地证书签名，跨版本升级无需重新授权。
3. **开启你想要的快捷能力**：在「设置 → 常用短语」添加 1 条日报/签名模板；若需语义全文或搜图，前往「设置 → AI 与模型」一键下载内置 **Gemma 2**（支持 HF-Mirror）或填写本机 `oMLX` / `Ollama` 地址。

### 4. 从源码编译安装

```sh
# 1. 快速开发构建与试跑
scripts/build-app.sh
open target/Lumen.app

# 2. 长期自用：固定本地签名证书安装（跨版本保留辅助功能与目录权限）
LUMEN_SIGN_IDENTITY="Lumen Local Code Signing" scripts/build-app.sh
python3 scripts/install-app.py install target/Lumen.app
open -a "$HOME/Applications/Lumen.app"
```

### 5. 进阶文档与开发验证门禁

- **使用与配置**：[离线语义配置](docs/offline-gemma.md) · [多模态以文搜图](docs/offline-image-search.md) · [翻译与问答配置](docs/TRANSLATION.md) · [升级与回滚](docs/UPGRADING.md)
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

源码基于 [MIT License](LICENSE) 开源。产品与工程灵感致敬 Tinycast、Oil Find、DigUp 与 Luminator Index。
