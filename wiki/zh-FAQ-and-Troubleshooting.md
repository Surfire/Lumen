> [← 返回首页](Home) · [English Version](en-FAQ-and-Troubleshooting)

# 常见问题排查与 CLI 进阶

---

## 一、安装、权限与快捷键常见问题

### Q1：macOS 首次打开提示“无法验证开发者”或“应用已损坏”怎么办？
因为社区开源版本未使用付费 Apple Developer ID 公证，在终端执行一次解除隔离属性命令即可正常打开：
```sh
xattr -dr com.apple.quarantine /Applications/Lumen.app
```
若通过 Homebrew 安装，使用 `brew install --cask --no-quarantine surfire/tap/lumen` 可一步跳过隔离弹窗。

### Q2：macOS 每次更新后都要重新勾一遍「辅助功能」权限，能一劳永逸吗？
可以！在终端运行一次仓库内置的本地签名脚本，为本机生成并应用固定本地证书 `Lumen Local Code Signing`：
```sh
sh scripts/setup-local-signing.sh /Applications/Lumen.app
```
完成后，后续自动原位更新会复用同一签名身份，跨版本保留辅助功能与目录权限。

### Q3：为什么在 macOS 上绑定 `⌘Space` 提示冲突？
请先打开 **系统设置 → 键盘 → 键盘快捷键 → 聚焦（Spotlight）**，取消勾选「显示聚焦搜索（`⌘Space`）」（以及按需关闭访达搜索窗口 `⌥⌘Space`）。关闭后再回到 Lumen **设置 → 通用 → 全局快捷键** 录制 `⌘Space` 即可接管。如果依然提示冲突，说明有第三方应用（如 Raycast、Alfred 或输入法）正在占用该热键。

### Q4：Windows 安装版和便携版有什么区别？数据存在哪里？
- **安装版（`*-win64-setup.exe`）**：免 UAC 安装到 `%LOCALAPPDATA%\Programs\Lumen`，索引、设置、短语、剪贴板历史、脚本与 Gemma 模型均保存在 **`%LOCALAPPDATA%\Lumen`**。
- **便携版（`*-win64-portable.zip`）**：程序旁带 `portable.flag`（或 `lumen.portable`），不写注册表，全部数据与模型保存在 **`<程序目录>\data\`**，可直接放移动硬盘或同步盘带走（注意：请勿将正在运行中的 SQLite 索引放入会频繁锁文件的实时云同步目录）。

### Q5：Windows 远程桌面（RDP）中快捷键或空格 QuickLook 失效怎么办？
- 全局热键如 `Alt+Space` 被本机或 RDP 客户端拦截时，在 **设置 → 通用** 改绑 `Ctrl+Space` 或 `Alt+Q`。
- Windows 资源管理器空格 QuickLook 已内置对 RDP `VK_PACKET` 键码的兼容；若与其他 QuickLook 软件冲突，可在 **设置 → 通用** 关闭「资源管理器空格 QuickLook」。

---

## 二、搜索、索引与预览常见问题

### Q6：为什么某个文件搜不到，或者搜到了文件名却搜不到正文？
1. **先用内置单文件排查诊断定位原因**：打开 **设置 → 状态与关于 → 高级维护 → 单文件排查诊断**（v0.9.0 已收纳进高级维护折叠区），拖入或选择该文件，Lumen 会明确告诉你它是被范围规则排除、属于云盘占位、超出正文大小上限，还是尚未加入正文目录。
2. **区分名称索引与正文索引**：文件名默认全盘覆盖；**正文全文与语义索引需要你在「设置 → 索引」中显式添加对应的文档目录**。
3. **检查源码开关**：`.rs` / `.py` / `.ts` / `.json` 等源码正文索引默认关闭，如需检索代码正文请在「设置 → 索引」开启「包含源代码」。
4. **微信/钉钉/飞书或隐藏目录**：默认纳入主流 IM 接收目录与 14 类 Coding Harness 产物目录；若文件位于其他自定义隐藏目录，可在「设置 → 索引」手动添加该目录并立即触发增量扫描。

### Q6.5：内容索引和语义索引是什么关系？内容索引需要 Gemma 2 吗？能模糊语义搜文档内容吗？
1. **上下游两层关系**：**内容索引（FTS5 全文索引）**负责把你选定目录内的文档提取出纯文本，用于精确关键词搜正文；**语义索引**完全建立在内容索引之上，是对已提取正文的可选 AI 向量增强层（没有内容索引就没有文档语义索引，但可以只开内容索引、不开语义索引）。
2. **添加目录后会自动索引吗？**：**会。** 在 **设置 → 索引** 添加内容目录并应用后（Windows 保持「启用文档正文内容索引」开启），Lumen 会自动在后台提取 PDF（≤24 MiB）、Office、Markdown、纯文本、字幕等正文，后续文件新增或修改会通过系统文件监听自动增量更新。源码与离线图片 OCR 默认关闭（按需勾选），纯云端占位文件绝不静默下载。
3. **内容索引需要 Gemma 2 模型吗？**：**不需要。** 内容索引 100% 不依赖任何 AI 模型，零显存/模型下载门槛。只有当你开启「语义索引」或离线「以文搜图 `img`」时，才需要内置 **EmbeddingGemma 2**（或接入本机 `Ollama` / `oMLX` 向量服务）。
4. **语义索引如何工作 & 能否模糊语义匹配正文？**：**可以。** 开启语义索引后，Lumen 会把已提取的自然语言文档按段落切块（约 512 字/块，自动跳过代码和 `.log`/`.csv`/`.tsv`）并离线转成向量存入本地。你直接在主搜索框用自然语言描述意思即可（无需特殊命令）：Lumen 会先毫秒级返回文件名和正文精确命中，当字面命中较少时自动异步补入意思相近的文档段落；在目录内使用 `qa` 本地问答时也会自动融合全文与语义混合召回。

### Q7：索引占多少内存？8 GB / 16 GB 内存和电池模式能流畅安静常驻吗？
可以非常轻松安静地常驻（v0.9.0 针对低内存与电池模式做了专项优化）：
- **三档自适应内存预算**：仅用核心全盘文件秒搜、预览、Quick Switch、常用短语与分屏时，**不需要加载任何 AI 模型**——`8 GB` 低配档 50 万文件热态常驻仅 **`70.1 MiB`**（macOS）/ **`42.6 MiB`**（Windows），167 万实盘文件仅约 **`144.7 MiB`**。
- **电池模式静音**：零轮询电源/温控监听 + 受限目录定向退避 + `EcoQoS` 让双端后台空闲 CPU 均降至 **`0%`** 稳态（macOS 较旧版平均降低约 **265×**）；若 macOS 遇到受保护目录导致无法读取，点击设置内横幅一键授予「完全磁盘访问权限」即可彻底消除重试。
- 开启本地语义与以文搜图后，向量内存按物理内存自动封顶并在闲置时自动卸载回收。

### Q7.5：更新版本后看到「以文搜图」在运行索引，之前的向量库丢了吗？
**没有丢失！** 重启后 Lumen 只会对新出现或有变更的图片执行增量检查与补建；v0.9.0 已在设置页明确显示 **`已索引 N 张 · 本轮新增 +M 张`**，已有数万张视觉向量全部保留在本地 SQLite 中不会清空重跑。

### Q8：iCloud Drive / OneDrive 里的文件会被 Lumen 偷偷下载占满硬盘吗？
**绝对不会。** Lumen 在 macOS（`SF_DATALESS` + `IOPOL_VFS_MATERIALIZE_DATALESS_FILES_OFF`）和 Windows（`FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` / `RECALL_ON_OPEN` / `OFFLINE`）均设置了内核级防物化边界。只有当你自己主动点击/按 `⌘Y` 确认预览某个云端占位文件时，才会按需同步并允许随时按 `Esc` 取消。

### Q9：划词翻译完按 `⌘↩` / `Ctrl+↩` 没替换原文，只复制了译文？
原位替换仅在来源控件为**可编辑文本区**（如输入框、编辑器、聊天框）时生效；如果原文是从网页正文、PDF 阅读器等**只读区域**划选的，Lumen 会自动标记为不可原位替换，按 `↩` 复制译文即可。另外在 macOS 上请确认已授予「辅助功能」权限。

---

## 三、本地 AI 模型常见问题

### Q10：下载内置 Gemma 2 很慢或连不上 HuggingFace 怎么办？
- 在 **设置 → AI 与模型** 中将下载源切换为 **HF-Mirror**（中国大陆时区默认已自动选中）。
- Windows 端还支持在设置中直接**离线导入**提前下载好的 `embeddinggemma-2-Q8_0.gguf` 与 `mmproj-embeddinggemma-2-Q8_0.gguf`（自动校验体积与 SHA-256）。

### Q11：本机 `oMLX` / `Ollama` 服务关掉后，Lumen 还能正常搜索吗？
完全正常！Lumen 在启动时已将本地索引就绪状态与外部向量服务彻底解耦：即便停止 `oMLX` / `Ollama`，文件名搜索、FTS5 正文搜索、文件监听以及内置 Gemma 2 以文搜图都能继续离线工作。

### Q12：为什么不能把远程公网地址填进「本地文本向量服务」？
出于离线隐私保护，文本向量服务仅允许本机回环地址（`127.0.0.1`、`[::1]`、`localhost`，macOS 额外支持 `unix:///...` Socket），防止文档正文片段在后台静默上传到远程服务器。而 **`tr` 翻译与 `qa` 问答** 仅在你主动按回车提交时触发，因此支持填写任意合规的远程 HTTPS OpenAI 兼容端点。

---

## 四、进阶用户：`lumen` CLI 常用命令速查

核心 Rust 引擎自带完整的命令行工具 `lumen`，适合排查问题、自动化脚本或性能压测：

| 命令 | 用途说明 |
| :--- | :--- |
| `lumen index --root <目录>` | 对指定目录建立或更新本地索引 |
| `lumen watch` | 启动文件系统实时增量监听服务 |
| `lumen query "<查询词>"` | 从命令行执行名称/正文/语义检索（支持 `s:`/`m:`/`kind:`、`--mode semantic`、`--gemma` 等参数） |
| `lumen status` | 查看索引规模、监听状态、正文与 Gemma 向量覆盖率 |
| `lumen diagnose <文件路径>` | 诊断单个文件为何被纳入或排除、以及其正文/云盘占位状态 |
| `lumen content-scope` / `preview-content-scope` | 管理或只读预览正文索引范围与噪音子目录分析 |
| `lumen embed --gemma --max 32` | 手动分批回填 Gemma 2 文本语义向量 |
| `lumen model-status --gemma --verify` / `gemma-status --verify` | 校验本地 Gemma 运行时、权重哈希与离线双语召回自检 |
| `lumen image-scope` / `image-status` / `image-index` | 管理离线以文搜图目录、查看覆盖率与手动分批建库 |
| `lumen volumes` / `index-volume` / `forget-volume` | 查看、索引或移除外置硬盘与网络共享卷 |
| `lumen serve` / `semantic-serve` / `image-serve` | 启动标准输入输出的常驻 NDJSON 检索服务会话 |

---

## 五、还有问题或功能建议？

- **交流使用技巧与提问**：[GitHub Discussions](https://github.com/Surfire/Lumen/discussions)
- **提交 Bug 或需求**：[GitHub Issues](https://github.com/Surfire/Lumen/issues)
- **安全漏洞上报**：请参阅仓库根目录 [`SECURITY.md`](https://github.com/Surfire/Lumen/blob/main/SECURITY.md)
