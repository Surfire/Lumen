> [← 返回首页](Home) · [English Version](en-Preview-and-QuickLook)

# 统一文档预览与 Windows 空格 QuickLook

找文件时最烦人的不是搜不到，而是名字太像、不得不一个个打开 Word/PDF/Excel 才能确认是不是那份。Lumen 在 macOS 与 Windows 上统一了「**内嵌预览**」和「**悬浮预览**」双通道，并在 Windows 上补齐了原生级 **文件资源管理器空格 QuickLook**。

<p align="center">
  <img src="https://raw.githubusercontent.com/Surfire/Lumen/main/assets/readme/search-light.png" width="94%" alt="Lumen 内嵌预览与 PDF 命中页高亮">
</p>

---

## 一、双通道预览怎么触发

| 预览方式 | macOS 快捷键 | Windows 快捷键 | 适合场景 |
| :--- | :--- | :--- | :--- |
| **右侧内嵌预览** | **`⌘Y`** | **`Ctrl+Y`** | 连续翻看多份文档时快速对比内容，不离开搜索框 |
| **独立悬浮预览窗** | **`空格`**（浏览列表时） | **`空格`**（浏览列表时）、**`F4`** 或 **`Ctrl+Shift+Space`** | 看大图、长 PDF、完整 HTML 网页或试播音视频 |
| **资源管理器 QuickLook** | macOS 系统自带空格 | **桌面 / 资源管理器选中文件按 `空格`** | 不呼出 Lumen 也能像 macOS 一样随时按空格看文件 |

> **打字不误触**：当焦点在搜索输入框正常打字时，按 `空格` 照常输入空格分隔多词；按方向键浏览列表后，再按 `空格` 才会弹出独立预览窗。随时按 **`Esc`** 优先关闭预览窗，不会直接关掉主搜索面板。

### macOS `⌘Y` 持续零抖动预览（v0.8.0 升级）
- 开启 `⌘Y` 后，Lumen 面板会自动锁住稳定宽度（`860pt`），你用 `↑` / `↓` 连续浏览不同文件（甚至经过不可预览的系统命令或应用行）时，面板**不会忽宽忽窄跳动**，右侧预览区会自动跟随当前选中项实时刷新。
- 再次按 `⌘Y` 或 `Esc` 退出持续预览模式。

---

## 二、全格式离线渲染能力

Lumen 的离线渲染内核运行在**零网络沙盒环境**中（禁用页面脚本与外连请求 `script-src 'none'` / `connect-src 'none'`），既安全又秒开，外链图片不会拖慢渲染转圈。

| 文件格式 | 支持的扩展名 | 预览亮点 |
| :--- | :--- | :--- |
| **PDF** | `.pdf` | **自动定位并琥珀色高亮搜索命中页**；Windows 端升级为基于 WinRT `Windows.Data.Pdf` 的**连续滚动多页阅读器**，支持 `Ctrl+=` / `Ctrl+-` / `Ctrl+0` 缩放及 `PgUp` / `PgDn` 翻页 |
| **Markdown** | `.md`, `.markdown`, `.mdx` | 毫秒级离线排版与深浅色自适应；安全加载同目录本地相对路径图片与 `<picture>`，外链徽章静默离线化不卡顿 |
| **离线 HTML** | `.html`, `.htm` | 引擎层强制关闭 JavaScript 与网络请求，自动识别 UTF-8 / UTF-16 / GB18030 编码，白名单加载同目录本地 CSS/图片/字体，支持宽页自适应缩放与关键词高亮 |
| **Word 与 RTF** | `.docx`, `.rtf` | 保留纸张排版与图文结构；Windows 端采用无锁防抖可取消渲染，高速连切多份 Word 不再长时间白屏卡顿 |
| **Excel 与表格** | `.xlsx`, `.csv`, `.tsv` | **多工作表标签页**真实还原中文 Sheet 名；当通过正文命中某个单元格时，自动切换到对应工作表、滚动居中并高亮命中单元格 |
| **PowerPoint** | `.pptx` | macOS 通过 Quick Look 渲染并在正文命中时于顶部固定展示高亮上下文摘录条；Windows QuickLook 支持逐页预览（最多 200 页幻灯片） |
| **代码与纯文本** | `.rs`, `.py`, `.ts`, `.swift`, `.json`, `.yaml`, `.sql`, `.srt`, `.vtt`, `README`, `Dockerfile` 等 60+ 格式 | 保留行号与语法阅读视图，并自动滚动高亮命中行 |
| **图片** | `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`, `.heic`, `.heif`, `.bmp`, `.ico`, `.svg` | 按真实像素纵横比贴合窗口，不截断、不拉伸；SVG 经严格离线净化渲染 |
| **音视频（Windows QuickLook）** | `.mp4`, `.m4v`, `.mov`, `.webm`, `.mkv`, `.mp3`, `.wav`, `.m4a`, `.ogg`, `.flac` | 支持 HTTP `206 Partial Content` 流式分段拖拽播放（上限 64 MiB） |
| **文件夹与压缩包（Windows QuickLook）** | 文件夹、`.zip`、`.url`/`.webloc` | 直接预览文件夹内容列表（最多 40 项）与 ZIP 压缩包目录（最多 200 项） |

---

## 三、Windows 独享：文件资源管理器空格 QuickLook

在 **Windows 10 / 11** 上，Lumen 默认启用了轻量级全局键盘钩子，让你在 **Windows 文件资源管理器** 和 **桌面** 也能获得近似 macOS 的空格预览体验：

1. 在桌面或文件资源管理器（完美兼容 **Windows 11 多标签页**）中单击选中任意文件。
2. 按下 **`空格`** 立即弹出自适应独立预览窗；再次按 **`空格`** 或 **`Esc`** 立即关闭。
3. **防误触设计**：当光标位于重命名输入框、地址栏、搜索框、左侧导航树或右键菜单时，空格键绝不会被拦截。
4. **远程桌面（RDP）兼容**：已专门兼容 RDP / 输入法发送的 `VK_PACKET` 空格键码，远程连接 Windows 主机同样顺滑可用。
5. **一键开关**：如果你已安装了其他 QuickLook 工具，可在 **设置（`Ctrl+,`）→ 通用** 中一键关闭「资源管理器空格 QuickLook」。

如果按下空格后立即切换资源管理器标签页、按 `Esc` 或重新呼出搜索框，旧选区的预览结果会被丢弃。要查看新标签页的文件，请选中它再按一次空格。

---

## 四、云盘文件零偷下载保护（iCloud / OneDrive / Dropbox / Google Drive）

预览是最容易不小心把几十 GB 云盘文件全部拉到本地的场景。Lumen 在双端都设置了硬性保护：

- **被动路径零隐式下载（索引、搜索、排序、浏览列表与自动跟随预览）**：遇到云端“仅在线”占位文件（macOS `SF_DATALESS` + `IOPOL_VFS_MATERIALIZE_DATALESS_FILES_OFF`，Windows `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` / `RECALL_ON_OPEN` / `OFFLINE`），Lumen **绝对不会静默触发下载**，而是立即展示云盘占位信息卡片。
- **仅当用户显式主动确认取回时**：
  - **macOS**：按 `⌘Y` 显式确认后才按需同步，并在面板内显示实时圆形同步进度环，随时按 `Esc` 中止。
  - **Windows**：在占位卡片中显式点击确认后才按需拉取，杜绝误点耗尽硬盘与流量。

---

**下一步推荐阅读**：[文件弹窗秒切（Quick Switch）与划词直通 →](zh-Quick-Switch-and-Selection)
