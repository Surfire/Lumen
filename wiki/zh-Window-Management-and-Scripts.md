> [← 返回首页](Home) · [English Version](en-Window-Management-and-Scripts)

# 智能分屏 `win`、快捷链接与本地脚本

本页介绍 Lumen 的三类进阶效率工作流：**自适应智能分屏 `win`**、**网页与目录快捷链接（Quicklinks）**，以及 **本地可执行脚本与 Apple 快捷指令**。

---

## 一、智能分屏与自定义比例：`win`

输入 **`win`**（Windows 端亦支持输入 **`分屏`** 或 **`窗口`**）即可管理当前前台窗口或一键自动排版多个窗口，支持横屏与竖屏显示器自适应、防重叠计算与批量恢复。

### 1. 常用预设布局
输入 `win` 后继续输入关键词即可筛选：

| 指令示例 | 布局效果 |
| :--- | :--- |
| `win auto` | **自适应智能分屏**：自动感知当前显示器横竖屏方向，防重叠平铺最近活跃窗口 |
| `win restore` | **一键恢复**：将刚才分屏调整过的窗口批量还原到原始位置和大小 |
| `win left` / `win right` | 左半屏 / 右半屏 |
| `win top` / `win bottom` | 上半屏 / 下半屏 |
| `win top third` / `win middle third` / `win bottom third` | 上 / 中 / 下三分之一（竖屏超好用） |
| `win top 2/3` / `win bottom 2/3` | 上三分之二 / 下三分之二 |
| `win max` / `win almost` | 最大化 / 留白近似最大化 |
| `win center` / `win reasonable` | 居中 / 舒适阅读尺寸（macOS） |
| `win next` / `win prev` | 移动到下一个 / 上一个显示器 |

### 2. 自定义比例分屏（v0.7.2+ / v0.8.0）
不需要被固定 1:1 束缚！`win` 支持 **2 至 4 段任意自定义比例**（每段权重 `1–99`，最小段占比不低于总和的 10%）：

| 写法风格 | 示例 | 实际效果 |
| :--- | :--- | :--- |
| 紧凑数字简写 | `win 21`、`win 12`、`win 73`、`win 121`、`win 1111` | `2:1`、`1:2`、`7:3`、`1:2:1`、`1:1:1:1` |
| 冒号分隔（中英文冒号均可） | `win 2:1`、`win 2：1`、`win 70:30`、`win 1:2:1` | 精确按比例分配横屏（左→右）或竖屏（上→下） |
| 空格分隔 | `win 70 30`、`win 2 5 3` | 同冒号写法（注意：不支持斜杠 `/`） |

- **自动生成反向选项**：输入非对称比例（如 `win 21` 或 `win 70:30`）时，列表会实时预览对应比例，并同时贴心附上反向布局选项（如 `1:2` / `30:70`）。
- **单窗与多窗表现**：有多个窗口时按空间顺序（横屏左→右、竖屏上→下）分配，并针对应用最小窗口宽度做二次 `reflow`；当前仅单个窗口时默认靠左按首段占比停靠。
- **权限与安全边界**：
  - **macOS**：依赖「辅助功能」权限，对不支持无障碍树的应用安全跳过不卡死。
  - **Windows**：按每显示器 DPI 与工作区坐标排版，严格遵守 Windows **UIPI** 权限隔离（若目标窗口为管理员提权进程，会明确提示跳过而绝不强行注入）。

---

## 二、快捷链接（Quicklinks）：网页直搜与目录别名

前往 **设置 → 快捷链接**，你可以把常用网页搜索、高频项目文件夹和常用应用统一管理起来。

### 1. 内置网页快捷搜索
- **`g <关键词>`**：默认开启，按回车直接用默认浏览器发起 Google 搜索（支持直接接管划词或 60 秒新鲜剪贴板）。
- **按需开启的内置链接**：在设置页勾选后即可解锁：
  - **`gh <关键词>`**：搜索 GitHub
  - **`wiki <关键词>`**：搜索维基百科（随语言自动匹配中/英文站）
  - **`map <关键词>`**：搜索 Google Maps

### 2. 添加自定义网页快捷搜索
1. 在 **设置 → 快捷链接** 点击新建网页链接。
2. 填入 **名称**、**短别名**（如 `bd`、`npm`、`mdn`、`jira`）、**HTTPS 基础网址**（不含查询字符串和 `#` 片段）以及 **查询参数名**（如 `q`、`wd`）。
3. 保存后，在主搜索框输入 `别名 搜索词` 回车即可直达目标搜索页。

### 3. 置顶常用项目目录与绑定短别名
- 将常用项目目录添加到快捷链接并绑定短别名（例如把 `~/Work/ClientA` 设为 `kh`）：
  - 输入 **`kh 报价`**：只在 `ClientA` 目录内搜「报价」；
  - 输入 **`kh`** 后按 **`Tab`**：直接进入该目录的 `Tab` 作用域面包屑；
  - 勾选置顶后，空搜索框或 Quick Switch 文件弹窗里也会优先置顶该目录。

---

## 三、本地脚本与 Apple 快捷指令

### 1. 本地可执行脚本（macOS & Windows 双端支持）
在 **设置 → 脚本与指令** 中开启并指定一个本地脚本目录（Windows 默认支持 `%LOCALAPPDATA%\Lumen\Scripts` 或便携版 `data\Scripts`，也可自定义目录；仅扫描该目录顶层，不递归且严守零云盘下载/不穿透符号链接）。

- **支持格式**：
  - **macOS**：任意具有可执行权限（`chmod +x`）的脚本文件（Shell / Python / Ruby / Node 等）。
  - **Windows**：`.ps1`（通过 `powershell.exe -NoProfile -ExecutionPolicy Bypass -File` 无弹窗静默拉起）、`.cmd`、`.bat`。
- **元数据注释头（`@lumen.*`）**：在脚本前 `8 KiB` 内用注释声明名称、别名、展示模式与参数（macOS 用 `#` 或 `//`；Windows `.ps1` 用 `#`，`.cmd`/`.bat` 用 `REM` 或 `::`）：

#### macOS Shell 脚本示例 (`flush-dns.sh`)
```sh
#!/bin/sh
# @lumen.title 刷新本机 DNS
# @lumen.alias dns
# @lumen.description 清理 macOS DNS 缓存并输出状态
# @lumen.mode compact
# @lumen.argument1 domain

echo "Checked target: ${1:-all}"
```

#### Windows PowerShell 脚本示例 (`flush-dns.ps1`)
```powershell
# @lumen.title 刷新本机 DNS
# @lumen.alias dns
# @lumen.description 清理本地 DNS 缓存
# @lumen.mode fullOutput
# @lumen.argument1 domain

param([string]$Target)
ipconfig /flushdns
if ($Target) { Write-Output "Target: $Target" }
```

#### `@lumen.mode` 展示模式说明
| 模式值 | 行为 |
| :--- | :--- |
| `compact`（默认） | 在面板底部紧凑展示简短执行结果 |
| `fullOutput` | 在结果卡片中展开完整标准输出（支持 `PgUp`/`PgDn` 翻阅） |
| `inline` | 单行轻量展示输出 |
| `silent` | 后台静默执行，仅在失败时提示 |

> **安全边界**：脚本默认设 **30 秒**超时与 **256 KiB** 输出上限，不会把搜索面板卡死；设置 `@lumen.argument1` 后，支持在面板输入参数或自动接管你当前划选的文字/文件。

### 2. Apple 快捷指令（macOS 专属）
在 macOS 的 **设置 → 脚本与指令** 中开启「Apple 快捷指令」开关后，Lumen 会读取系统「快捷指令（Shortcuts）」列表（`/usr/bin/shortcuts`），你可以像搜索普通命令一样直接输入快捷指令名称回车触发。

---

**下一步推荐阅读**：[索引范围、外置盘/NAS 与隐私安全边界 →](zh-Indexing-Privacy-and-Volumes)
