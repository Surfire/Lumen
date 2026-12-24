> [← 返回首页](Home) · [English Version](en-Getting-Started)

# 快速安装与 1 分钟上手

本指南涵盖 **macOS** 与 **Windows** 双平台的安装方式、8 语实时动态切换界面、3 步首次启动轻引导、系统权限中心、双击修饰键与 Windows 单键 `Win`/`RWin` 唤醒、独立剪贴板热键、一键迁移以及防回滚 ECDSA P-256 签名自动更新说明，适用于 **Lumen v0.15.0**。

> **更喜欢看视频上手？** 推荐先看 3 分钟作者原声导览：[**▶ Lumen v0.9.1 官方新手导览视频（B 站）**](https://www.bilibili.com/video/BV1r3koznEvo/)（或在 [官网主页](https://surfire.github.io/Lumen/#demos) 免登录直接播放）——23 秒全景速览 + 8 章手把手拆解全部高频快捷键，看完只记 3 个键（热键 · `?` · `Tab`）。

---

## 一、系统要求

| 平台 | 最低要求 | 架构与运行栈 |
| :--- | :--- | :--- |
| **macOS** | **macOS 14 Sonoma** 及以上 | Universal（Apple Silicon `arm64` 主力 + Intel `x86_64` 社区支持）· Rust 核心 + 原生 AppKit / SwiftUI |
| **Windows** | **Windows 10（1809+） / Windows 11** | x64 · Rust 核心 + 原生 Win32 / Edge WebView2 Evergreen Runtime |

---

## 二、安装方式

### 1. macOS 安装

#### 方式 A：直接下载 DMG / ZIP（推荐）
1. 前往 [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) 下载 **`Lumen-macos-universal.dmg`**（或 `.zip`）。
2. 可选：使用同页的 `SHA256SUMS.txt` 校验完整性：
   ```sh
   shasum -a 256 -c SHA256SUMS.txt
   ```
3. 打开镜像，将 **`Lumen.app`** 拖入 `/Applications`（或 `~/Applications`）。

> **首次打开放行说明**：开源社区构建未使用付费 Apple Developer ID 公证。若系统提示“无法验证开发者”或“已损坏”，在终端执行一次以下命令解除隔离标记即可：
> ```sh
> xattr -dr com.apple.quarantine /Applications/Lumen.app
> ```

#### 方式 B：Homebrew Cask
```sh
brew install --cask --no-quarantine surfire/tap/lumen
```
- 后续升级：`brew upgrade --cask --no-quarantine surfire/tap/lumen`
- 完全卸载（含清理本地索引与偏好设置）：`brew uninstall --cask --zap surfire/tap/lumen`

---

### 2. Windows 安装

前往 [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) 下载以下任一版本：

#### 方式 A：8 语安装版（推荐）
- 文件名：`Lumen-<version>-win64-setup.exe`
- **8 种母语自动匹配**：安装向导与主程序统一内置 English、简体中文、繁體中文、日本語、한국어、Français、Deutsch、Español 8 语，默认随系统语言自动切换（可在 **设置 → 通用 → 语言** 手动覆写）。
- **免 UAC / 无需管理员权限**：采用每用户安装，默认安装至 `%LOCALAPPDATA%\Programs\Lumen`。
- **窗口外观**　在 Windows 11 22H2 及以上版本打开系统透明效果后，可显示原生 Acrylic / Mica 材质。
- **多屏定位**　拖动标题栏可调整搜索面板位置。Lumen 会分别记住各台显示器上的位置，分辨率或缩放比例变化后会把面板放在可见工作区内。双击标题栏可归位。
- **首次索引**　Lumen 会尝试读取本地 NTFS 卷的文件表。若权限不足，会自动改用标准扫描。可在[索引设置](zh-Indexing-Privacy-and-Volumes)查看原因。
- 支持可选桌面快捷方式与登录自动启动（写入当前用户 `HKCU\...\Run` 后台静默启动）。
- 数据、索引与配置存放在 `%LOCALAPPDATA%\Lumen`。
- 如系统未安装 Microsoft Edge WebView2 Runtime，安装向导会给出提示，也可通过终端安装：
  ```powershell
  winget install Microsoft.EdgeWebView2Runtime
  ```

#### 方式 B：绿色便携版（Portable）
- 文件名：`Lumen-<version>-win64-portable.zip`
- 解压至任意本地目录后直接运行 `lumen-win.exe`，**不写注册表**。
- 压缩包内置 `portable.flag` 标记文件（亦识别 `lumen.portable`），存在该标记时，索引数据库、设置、短语、剪贴板历史、脚本与本地模型会全部保存在程序同级的 `data\` 目录下。

---

## 三、推荐的 3 步首次配置（约 1 分钟）

### 第 1 步：确认或修改全局呼出快捷键
- **macOS 默认快捷键**：`⌥Space`（Option + 空格）
- **Windows 默认快捷键**：`Alt+Space`

如果你想在 macOS 上用 Lumen 接管系统的 `⌘Space`：
1. 打开 macOS **系统设置 → 键盘 → 键盘快捷键 → 聚焦（Spotlight）**，取消勾选「显示聚焦搜索」。
2. 打开 Lumen 设置（`⌘,`）→ **通用 → 全局快捷键**，点击「录制…」并按下 `⌘Space`。
3. Lumen 直接向系统注册热键验证是否真实可用，不会提前硬编码封禁 `⌘Space`。

> **双击修饰键与独立剪贴板热键（`v0.13.0`）**：macOS 可选双击 **`Ctrl` / `Option` / `Shift` / `Cmd`**（需辅助功能权限），Windows 可选双击 **`Ctrl` / `Alt` / `Shift` / `Win`** 或单按左 `Win` / 右 `RWin`（均采用纯 Rust 严格短按状态机，不吞键不卡键，完整保留 `Ctrl+C`/`Ctrl+V`、`Win+E`/`D`/`L`/`V`/`Shift+S`/`Tab` 等全部系统组合键）。另可在 **设置 → 通用 → 剪贴板历史** 单独录制剪贴板快捷键实现无前缀直达。

### 第 2 步：在「系统权限」卡片按需授权（macOS）
Lumen 遵循**最小权限原则**，核心文件搜索、文档预览、常用短语、系统词典与汇率计算**无需额外权限**即可使用。在 **设置（`⌘,`）→ 通用** 顶部的「系统权限」卡片可实时查看状态并一键跳转授权（返回前台自动刷新）：
- **辅助功能（Accessibility）**：用于 **Quick Switch 文件弹窗秒切**、**跨应用划词与原位替换**（含 Antigravity / VS Code / Chrome）、**智能分屏 `win`**、**常用短语自动粘贴**与锁屏操作。
- **完全磁盘访问权限（可选）**：仅在你索引受 macOS TCC 保护目录或希望彻底消除文件夹弹窗时按需授权。
- **通讯录 / 日历 / 提醒事项**：默认全部关闭、不主动弹窗；如需搜索，可在 **设置 → 通用 → 搜索来源与汇率** 中按需开启。

### 第 3 步：熟悉首次索引、一键搬家与快捷能力
- 首次启动后，Lumen 会在后台建立本地文件名索引，通常数秒至数十秒完成，期间即可边建边搜。
- **从 Alfred / Raycast 一键搬家**：在 **设置 → 通用 / 导入与迁移** 中可直接选择 Alfred 或 Raycast 配置（或跨平台无密钥配置包），**先预览拟导入条目确认无误后再写入**（涵盖短语、快捷链接、目录别名与本地脚本，绝不复制任何 API 密钥或私密凭据）。
- 想立即体验高频能力，可以打开 Lumen 试试下面几条：
  - 输入文件拼音首字母（如 `xm`）、格式过滤（如 `年报 pdf`）或 `s:>10mb m:week` 结构化过滤（带实时补全提示条）
  - 选中任意文件夹按 **`Tab`**，再输 **`qa 总结一下目录内容`** 体验零云端本地目录 RAG 问答与 Markdown 排版
  - 选中任意文件按 **`⌘Y`**（Windows 为 **`Ctrl+Y`**）内嵌预览，或按 **`空格`** 弹出独立预览窗
  - 输入 **`?`** 浏览全部内置命令
  - 输入 **`$100 to cny`** 或 **`100美元换人民币`** 体验 0ms 汇率换算
  - 前往 **设置 → 常用短语** 添加 1 条日报或邮件签名模板；前往 **设置 → AI 与模型** 按需开启本地 Gemma 2 或接入本机 `oMLX` / `Ollama`

---

## 四、自动更新与跨版本免重授权

### 1. 免代理自动回退更新与 ECDSA P-256 密码学验签
- 在 **设置 → 状态与关于** 中可手动检查更新，支持 24 小时自动检测；直连 GitHub 失败/超时时自动静默回退至多线 CDN 签名镜像，全程强制校验 **ECDSA P-256 签名 + SHA-256**，国内无需代理即可稳定一键升级。
- 支持选择更新通道：
  - **仅正式版（Stable）**：适合日常稳定使用
  - **包含测试版（Prerelease / RC / Beta）**：提前体验新特性
- **macOS**：支持原位自动替换升级并重启，避免出现双份 `Lumen.app`。
- **Windows**：自动下载安装包并校验精确体积与 SHA-256 后拉起升级。

### 2. macOS 跨版本永久保留「辅助功能」权限
开源社区下载的临时签名（ad-hoc）包在每次更新后，macOS 可能会要求重新勾选辅助功能与目录权限。只需在终端运行一次仓库内的本地签名脚本，为本机创建并自动信任固定代码签名证书 `Lumen Local Code Signing`（系统会弹出一次 Touch ID / 密码确认信任）：

```sh
sh scripts/setup-local-signing.sh /Applications/Lumen.app
```

配置一次后，后续自动更新或从源码更新（配合 `LUMEN_SIGN_IDENTITY="Lumen Local Code Signing"`）将复用同一受信任签名身份，无需再反复重授辅助功能或磁盘权限。

---

**下一步推荐阅读**：[全盘检索、拼音与目录作用域 →](zh-Search-and-Scope)
