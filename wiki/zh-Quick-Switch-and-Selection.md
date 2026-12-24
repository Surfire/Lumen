> [← 返回首页](Home) · [English Version](en-Quick-Switch-and-Selection)

# 文件弹窗秒切（Quick Switch）与划词直通

这两个功能是很多用户从 Spotlight / Everything / Listary 切换到 Lumen 后最离不开的日常高频工作流。

<table>
  <tr>
    <td width="50%" align="center">
      <img src="https://raw.githubusercontent.com/Surfire/Lumen/main/assets/readme/demo-quick-switch.gif" width="100%" alt="Quick Switch 实机演示"><br>
      <sub><b>文件弹窗秒切 (Quick Switch)</b>：在打开/保存弹窗中一键跳至目标目录，不覆盖原文件名。</sub>
    </td>
    <td width="50%" align="center">
      <img src="https://raw.githubusercontent.com/Surfire/Lumen/main/assets/readme/demo-selection-context.gif" width="100%" alt="划词直通与原位替换演示"><br>
      <sub><b>划词即用与原位替换</b>：选中文本直敲 <code>tr</code> 翻译，按 <code>⌘↵</code> / <code>Ctrl+↵</code> 一键替换原文。</sub>
    </td>
  </tr>
</table>

---

## 一、文件弹窗秒切（Quick Switch）

每次在浏览器上传附件、微信发文件、或者软件里点「另存为」时，不需要在狭小的文件弹窗里一层层点文件夹，也不用把文件夹拖进弹窗：

### 使用步骤
1. 在任意应用的 **「打开」或「保存 / 另存为」系统文件弹窗** 弹出状态下（macOS 支持含沙盒 `openAndSavePanelService` 的 Chrome/Edge/微信/文本编辑/预览等；Windows 支持标准 `IFileDialog` / `#32770` 文件对话框），按下 Lumen 全局快捷键（macOS `⌥Space` / Windows `Alt+Space`）。
2. Lumen 会自动识别你正处于文件弹窗中，顶部切换为 **Quick Switch 模式**，并自动**置顶当前已打开的访达 / Windows 文件资源管理器（含 Win11 标签页）目录** 以及你固定的常用目录。
3. 你可以：
   - 直接按回车切入置顶的已打开目录；
   - 或直接打字全盘模糊搜索任意文件夹 / 文件，按回车瞬间跳转。

如果对话框在后台，普通回车仍按默认方式打开或定位文件。需要填入时，右键点击结果，核对菜单中的应用名，再选择填入操作。

### 在 Windows 上使用 Arke

在 Arke 中启用「用 Arke 打开文件夹」，并保持至少一个主窗口打开。对搜索结果执行「在文件夹中显示」时，Lumen 会请求 Arke 打开父目录并选中该项。打开或保存对话框的快速切换列表还会显示 Arke 活动标签页、活动窗格中的本地目录。压缩包内部、网络共享、映射网络驱动器和仅联机目录不会作为 Arke 候选。

关闭 Arke 或请求超时后，Lumen 会改用 Windows 原生方式，仍可选择资源管理器中的目录。若 Arke 已收到请求但回复超时，可能出现两个窗口。

### 贴心的安全与细节保证
- **保存弹窗绝不覆盖文件名**：在「另存为 / 保存」弹窗中跳转目录时，Lumen **只切换路径，严格保留你原本填好的保存文件名**，且不会擅自替你点击“保存”按钮。
- **打开弹窗直达文件**：在「打开」弹窗中直接选中某个具体文件按回车，会自动切到目录并帮你选中该文件。
- **零剪贴板污染**：全过程不改写、不破坏你的剪贴板内容。
- **焦点防误触**：如果切换期间你的焦点离开了文件弹窗，Lumen 会安全中止操作，绝不把快捷键乱发到宿主软件主窗口。

> **权限提示**：macOS 首次使用 Quick Switch 需要授予「辅助功能」权限；Windows 开箱即用无需提权。

---

## 二、跨应用划词直通 & 文件选中透传

无论你正在看网页、写文档、读 PDF，还是在 **Antigravity、VS Code 等 Electron / Chromium 应用** 里，选中一段文字或几个文件后直接呼出 Lumen，上下文会自动附着在搜索框顶部横幅中。

### 1. 自动识别优先级
呼出瞬间按需抓取（后台零轮询，不偷读文件内容）：
1. **前台选中文本**：自动覆盖原生应用、浏览器以及 Electron / Chromium（macOS 通过按 PID 懒激活一次 `AXManualAccessibility` 与三层文本读取；Windows 通过 UIA `TextPattern` / `ValuePattern` 与 Chromium 辅助树唤醒）。
2. **文件管理器选中文件**：在访达（最多 32 个）或 Windows 资源管理器/桌面（最多 50 个）选中文件后呼出，直接透传文件路径（绝不读取文件内容）。
3. **60 秒新鲜剪贴板文本**：当没有选中文本或文件时，仅采纳最近 60 秒内新复制的非敏感纯文本（详见下文）。

### 2. 附带上下文后能直接做什么？
无需再次粘贴，直接敲指令即可：
- **`tr`**（或 `tr:en` / `tr:ja` 等）：直接翻译选中的文本；如果原文来自可编辑文本框，翻译完成后按 **`⌘↩`**（Windows 为 **`Ctrl+↩`**）即可**一键原位替换原文**！按 **`↩`** 则复制译文。
- **`qa`**（或 `qa 总结这段要点`）：把选中文本直接作为问题或上下文发给 AI 问答。
- **`g`** / **`gh`** / **`wiki`** / 自定义网页快捷搜索：直接搜索选中词。
- **带参数的本地脚本 / Apple 快捷指令**：把选中文字或文件作为参数传给脚本执行。

### 3. 一键剥离上下文（`⌘⇧⌫` / `Ctrl+Shift+Backspace`）
如果你只是想正常搜文件，不想带着刚才选中的文字或剪贴板横幅：
- 按 **`⌘⇧⌫`**（macOS）或 **`Ctrl+Shift+Backspace`**（Windows），或直接点击横幅右侧的 **`×`**。
- **保留已输入内容**：搜索框里你正在打的字不会被清空，只剥离顶部上下文横幅。
- **不再复活**：被剥离或已被 `tr`/`qa`/搜索消费过的那次剪贴板复制会被标记为已处理，下次呼出不会再反复弹出来打扰你。

---

## 三、60 秒剪贴板新鲜度与密码框硬隔离

传统启动器要么从不自动带入剪贴板，要么每次呼出都把半小时前复制的废话弹出来烦人。Lumen 的设计极度克制：

1. **后台绝不偷读正文**：后台只监听系统剪贴板变更序号与格式类型，不静默读取剪贴板里的文字。
2. **启动基线不打扰**：启动 Lumen 之前或锁屏解锁之前剪贴板里原本的内容记为基线，绝不自动带入。
3. **仅 60 秒窗口有效**：只有你在其他软件里**刚刚新复制、且在 60 秒以内**的非敏感纯文本才会出现在顶部横幅中；超过 60 秒自动保持安静。
4. **消费即沉默**：一旦你在 Lumen 中用它做了翻译、问答、搜索或主动按 `⌘⇧⌫` / `Ctrl+Shift+Backspace` 剥离，该次复制便不再重复弹出，直到你产生下一次新的复制。
5. **密码框与密码管理器硬隔离**：当焦点位于密码输入框（macOS `AXSecureTextField` / Windows UIA `IsPassword`）或检测到主流密码管理器敏感剪贴板标记（如 1Password、Bitwarden、KeePass 等标记的 Concealed / Transient / ExcludeFromMonitor 数据）时，立即硬中止，绝不读取选区也不碰剪贴板。

---

**下一步推荐阅读**：[翻译 `tr`、问答 `qa`、本地语义与离线以文搜图 `img` →](zh-AI-Translation-and-Image-Search)
