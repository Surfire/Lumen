# 更新记录

## 0.17.1（build 102）

> 维护优化版：彻底修复 Windows 字体/1px 边框发糊与 HiDPI 图标清晰度（纯 Rust 嵌入 `PerMonitorV2` 清单、设置与 Agent 窗口及滚动层恢复原生 DirectWrite ClearType、浅/深色原生滚动条对齐、窄宽分段按钮防溢出）；修复 Windows 开启语义索引且存在待回填剪贴板历史时的 P0 启动 `RefCell` 崩溃；双端设置页、引导与双语 Wiki 明确区分「文件名 → 正文全文（零 AI）→ 语义向量（可选 AI）」三层索引并补齐未添加目录引导。

- **Windows 字体/边框清晰度、原生 DirectWrite ClearType 与 HiDPI 图标修复（#187、#188、#190，Windows）**：
  - `windows/build.rs` 纯 Rust 写入 `RT_MANIFEST`（`PerMonitorV2`、`true/pm`、`asInvoker` 与 Windows 10/11 兼容 GUID），升级 `enable_per_monitor_dpi()` 分级回退，并将设置窗口无 owner 时的初始 DPI 改为读取鼠标所在屏幕；WebView2 显式启用 `COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS` 与 `SetShouldDetectMonitorScaleChanges(true)`。
  - 移除 Windows 全部 4 份样式表中的 macOS 专用 `-webkit-font-smoothing: antialiased`，调深浅色三级文本对比度（`#78716c` → `#6b6560`，满足 WCAG AA）；将高密度阅读窗口（偏好设置 / Personal Agent）切为不透明表面（`A = 255`，保留 Windows 11 原生圆角与浅/深色标题栏）并为 `.settings-scroll` / `.sidebar-nav` / `.timeline` 等合成滚动层声明显式不透明背景，在 Windows 11 默认开启系统透明效果下实测恢复原生 DirectWrite ClearType 子像素抗锯齿（0.0% → 38.4%–44.5%）。
  - 升级 Windows 品牌图标至 128×128、系统图标改用 `GetSystemMetricsForDpi`、文件/目录图标升级 48×48 `SHIL_EXTRALARGE` 与驻留可执行文件 64×64 `IShellItemImageFactory`（零云端水合）；补齐强制浅/深色 `color-scheme` 修正原生滚动条配色，并为 `.segmented` 补充 `flex-shrink: 0; flex-wrap: wrap` 避免 640px 最小宽度下按钮溢出卡片边框。
- **修复 Windows 启动剪贴板回填 P0 `RefCell` 崩溃（#190，Windows）**：
  - 修复开启 `gemma_semantic_enabled` 且存在未建向量剪贴板历史时，`windows/src/shell/runtime.rs` 启动阶段在 `if let` 作用域内持有 `RefMut<HostCore>` 调用 `execute_effects` → `spawn_clipboard_backfill` 导致的 `RefCell already mutably borrowed` 闪退，并同步收紧 `pending_fayt` / WebView 关闭路径的临时借用生命周期与回归测试。
- **三层索引体系清晰化与未添加目录引导（#189，macOS / Windows / 共享域 / Wiki）**：
  - 双端设置页（索引 / AI 与模型）、首次启动引导、共享 `?` 帮助目录与 4 篇双语 Wiki/FAQ 统一明确「文件名索引 → 文档正文索引（零 AI、自动后台提取并实时更新）→ 语义向量索引（可选 AI 增强层）」三层递进关系；当尚未配置内容目录或关闭正文开关时，在「AI 与模型」内联提示并提供一键跳转「索引」添加目录按钮。
- **CI macOS Runner 对齐（#190）**：
  - `.github/workflows/ci.yml` 同步将 `verify` 与 `verify-macos-intel` 升级至 `macos-26` / `macos-26-intel`，与 `release.yml` 保持一致。

## 0.17.0（build 101）

> 正式版：文件搜索全局 Top-K 按时间/大小排序（零新前缀复用 `size:`/`s:` 与 `modified:`/`m:`/`time:`、`big`/`small`/`new`/`old` `Tab` 补全、底栏零增高排序胶囊与 `⌘K`/`Ctrl+K` 排序二级菜单）及剪贴板按时间排序；剪贴板全面升级（全文检索、后台离线截图 OCR 与存量自动回填、类型筛选条与 `Tab` 结构化补全、中文单字以文搜图与自动语义搜索、来源应用图标与默认降噪、`Backspace`/`Del` 职责分离）；紧凑模式与可调节窗口宽度、Windows 资源管理器直接键入搜索（FAYT）与 `→`/`←` 动作菜单、翻译防跑偏提示词与风格定制，以及 Agent `lumen_search` 融合排序、本地修改时间透出与防全盘 `find` 加固。

- **文件搜索全局 Top-K 按时间/大小排序与剪贴板按时间排序（#181，macOS / Windows / 共享核心）**：
  - 共享 `lumen-domain::SearchSort` 与 Rust 核心引擎（`NameIndex` mmap、SQLite、`Mode::All` 归并、外接磁盘 sidecar）在 `LIMIT` 截断前完成全局 Top-K 排序，严格双向 `NULLS LAST`（目录与未知大小/时间永不抢占首位），零 Schema 变更、零新索引、零 `stat()`、零云占位符水合；零拷贝二进制 FFI 升级 `LUMEN_BIN_VERSION = 2`（88 字节 `LumenBinHitRecord`）直接透传 `mtime` 与 `size_bytes`，结果行右侧等宽数字直出修改时间或大小。
  - 零新前缀复用 `size:`/`s:`（`:desc`/`:asc`/`:big`/`:small`）与 `modified:`/`m:`/`time:`（`:desc`/`:asc`/`:new`/`:old`，主搜索同步支持 `time:` 筛选），支持冒号与裸词 `big`/`small`/`new`/`old` `Tab` 补全（静默兼容 `sort:`）；双端底栏新增零增高临时排序胶囊（关闭/清空自动复位），`⌘K`/`Ctrl+K` 动作菜单新增「排序方式…」二级菜单；剪贴板同步支持「默认 / 最新 / 最早」排序切换与 `time:desc`/`new`/`old` 检索。
- **剪贴板全文、离线 OCR 自动回填、类型/结构化筛选、语义搜图与交互打磨（#179、#180，macOS / Windows / 共享核心）**：
  - 新增顶部类型筛选条（`全部 / 文本 / 图片 / 文件 / 置顶`）与文件搜索同款 `Tab` 结构化筛选补全（`kind:`/`size:`/`time:`/`app:`）及 `img <关键词>` 写法；文本升级多词全文匹配，已复制文件只读命中已索引正文与向量（零磁盘读、零云水合）。
  - 开启索引时自动后台离线 OCR 截图并持久化，启动后自动增量回填存量历史 OCR 与文本/视觉向量（单字搜图 `cb img 人` + EmbeddingGemma 2 余弦精标 + 512px Retina 大图预处理，跑完释放 `mmproj` 零常驻，敏感/删除/过期原子清理向量）。
  - 新增来源应用图标与微缩略图（#173）；「复制与粘贴提示音」与「右下角轻提示」默认关闭降噪；分离 `Backspace`（专注编辑搜索词）与 `Del` / `⌘⌫`（删除选中条目）职责，避免上下浏览时误删。
- **紧凑模式、自定义宽度、Windows 资源管理器 FAYT、`→`/`←` 菜单与翻译定制（#179，macOS / Windows / 共享域）**：
  - 共享 `lumen-domain::panel_layout` 新增「标准 / 紧凑」密度与 `520–820px` 窗口宽度滑块，按工作区与混合 HiDPI 自动安全钳制（#175）。
  - Windows 新增默认关闭、可在设置启用的资源管理器直接键入搜索（FAYT，守护焦点/Win11 24H2 XAML/UIPI，支持当前目录搜索与未索引目录快扫及排序）；双端支持搜索框末尾按 `→` 打开动作菜单、`←` 返回（#174）。
  - 翻译升级 `<source_text>` 防碰撞定界符忠实直译、流式过滤 `<think>...</think>`、推理模型跳过温度参数，并新增「标准 / 技术文档 / 润色」预设与自定义翻译提示词（#178）。
- **Personal Agent `lumen_search` 融合排序、时间元数据与防全盘 `find` 加固（#182，macOS / Windows / Linux）**：
  - `lumen_search` 的 `mode="all"` 直接复用核心 `session.search(..., Mode::All, ...)`，消除正文命中截断丢弃文件名命中的问题；零磁盘 `stat()` 输出本地修改时间（Unix `localtime_r` / Windows `SystemTimeToTzSpecificLocalTime`）与人类可读文件大小；系统提示词注入当前本地日期与拆词/`time:24h`/`time:desc` 引导。
  - 工具描述与策略层（`is_readonly_find`）禁止在 `lumen_search` 旁并行发起无 `-maxdepth` 的全家目录 `find`，消除 30 秒级超时与云目录遍历风险；同步为超时测试辅助脚本替换 `exec sleep 30` 并设置循环上限，彻底消除外部中断测试时的孤儿进程隐患。

## 0.17.0-rc.3（build 100）

> Pre-release 候选版本：文件搜索全局 Top-K 按时间与按大小排序（复用 `size:`/`s:` 与 `modified:`/`m:`/`time:` 零新前缀学习成本、兼容 `big`/`small`/`new`/`old` 冒号与裸词 `Tab` 补全）、双端底部极简排序胶囊与 `⌘K` / `Ctrl+K`「排序方式…」二级菜单、索引直出零水合行内时间/大小展示，以及剪贴板关键词搜索按时间排序。

- **文件搜索全局 Top-K 按修改时间 / 文件大小排序（macOS / Windows / 共享核心）**：
  - 共享 `lumen-domain::SearchSort` 与 Rust 核心搜索引擎（`NameIndex` mmap 内存索引、SQLite 回退、`Mode::All` 正文归并及外接磁盘 sidecar）在 `LIMIT` 截断前完成全局 Top-K 排序，严格执行双向 `NULLS LAST`（目录、`SIZE_UNKNOWN` 与未知时间永不抢占首位），显式排序时关闭拼写容错噪声并保持直接命中优于弱父路径命中，零 Schema 变更、零新索引、零 `stat()` 与零云占位符水合。
  - 零拷贝二进制 FFI 升级 `LUMEN_BIN_VERSION = 2`（88 字节定长 `LumenBinHitRecord`），直接透传索引内的 `mtime` 与 `size_bytes`；双端在显式排序时跳过 `frecency` 与非文件混排噪声，按排序键单调归并文件名与正文命中（保留摘要与 PDF 页码），并在结果行右侧以等宽数字展示修改时间或文件大小。
- **零新前缀复用语法、`Tab` 补全与双端 UI / 动作菜单切换（macOS / Windows）**：
  - 复用已有 `size:`/`s:`（`:desc`/`:asc`/`:big`/`:small`/`:large`/`:max`/`:min`）与 `modified:`/`m:`/`time:`（`:desc`/`:asc`/`:new`/`:old`/`:latest`/`:recent`，主搜索同步支持 `time:` 时间筛选与剪贴板统一），可与范围条件自由组合（如 `m:7d s:desc`、`s:>10mb time:desc`、`ext:pdf big`），并静默兼容 `sort:time` / `sort:size`。
  - 现有 `FilterHintBar` 直接并排提示筛选与排序，支持 `s:b`/`s:sm`/`time:n`/`m:o` 以及裸词 `big`/`small`/`new`/`old` 的 `Tab` 一键补全；双端底部栏新增零增高临时排序胶囊（关闭窗口或清空搜索框自动复位，绝不写入持久设置；Windows 弹出菜单自动适配 HWND 高度防裁切），并在 `⌘K` / `Ctrl+K` 动作菜单新增「排序方式…」二级菜单（含勾选状态与 `←`/`Esc` 返回）；Windows 资源管理器未索引目录 FAYT 同步支持排序与时间/大小展示。
- **剪贴板按时间排序（macOS / Windows / 共享核心）**：
  - 剪贴板列表筛选条右侧新增紧凑「默认 / 最新 / 最早」排序切换，并在剪贴板 `⌘K` / `Ctrl+K` 动作菜单提供「排序方式…」二级菜单；支持 `cb time:desc` / `time:asc` / `time:new` / `time:old` 与裸词 `new`/`old` `Tab` 补全（手动 `cb s:desc` 同步兼容），且异步文件正文与语义召回结果均按所选排序单调归并。

## 0.17.0-rc.2（build 99）

> Pre-release 候选版本：剪贴板对齐文件搜索同款 `Tab` 结构化筛选补全（`kind:` / `size:` / `time:` / `app:`）、中文单字以文搜图（`img 人`）与 EmbeddingGemma 2 余弦阈值精标、存量历史自动后台 OCR/向量回填与 Retina 大图 512px 预处理，以及剪贴板退格键/删除键分离（`Backspace` 专注改搜索框、`Del` / `⌘⌫` 删除条目）。

- **剪贴板对齐文件搜索 `Tab` 筛选补全与统一语法（macOS / Windows / 共享核心）**：
  - 共享 `lumen-domain::clipboard_search` 扩展支持 `kind:` / `type:`、`size:` / `s:`、`time:` / `modified:` / `m:`（含本地时区 `today` / `yesterday` / `7d` / `30d` / ISO 日期）与 `app:`（来源应用）纯内存 O(1) 过滤（严格零云端水合），并在全部/图片视图下直接识别空格写法 `img <关键词>` / `图片 <关键词>`。
  - 双端剪贴板接入与主搜索同款的 `FilterHintBar`（动态推荐最近来源应用）：有筛选提示时按 `Tab` 一键补全，无提示时按 `Tab` / `Shift+Tab` 循环顶部类型条；同步修复 Windows 剪贴板提示条与紧凑模式窗口高度裁切。
- **剪贴板存量历史自动后台回填、中文单字以文搜图与精度标定（macOS / Windows / 共享核心）**：
  - 启动及能力就绪时自动在后台低优先级增量回填已有历史记录的离线 OCR（队列上限 256）与文本/视觉向量（16 文本 / 4 图片分批，跑完即释放 `mmproj` 零常驻，顶部提供轻量进度微标），补齐「仅剪贴板有向量」语义会话打开与事后 OCR 识别出敏感截图时的原子向量清除。
  - 修复中文单字查询门槛（`cb img 人` 走 `人的照片` 扩展），按 EmbeddingGemma 2 实测各向异性锥分布精标余弦阈值（视觉 `0.65` + `1.35σ` 自适应上限 `0.72`；文本 `0.78` + `2.2σ` 自适应；Local OpenAI `0.28`/`0.30` + `1.5σ`），显式 `img` 视觉搜图隔离 OCR 文本话题漂移（仅无 `mmproj` 时回退），并对超 2 MiB Retina 截图统一走 512px `image_decode::thumbnail` 预处理（macOS ImageIO / Windows WIC）。
- **剪贴板退格键与删除键职责分离（macOS / Windows）**：
  - 双端在剪贴板上下浏览条目后按退格键（`⌫` / `Backspace`）不再误触发删除确认，直接回到输入框编辑改词；删除选中条目统一使用 `Del`（macOS 支持 `⌦` / `Fn+Delete` 与 `⌘⌫`，Windows 使用 `Delete`）。

## 0.17.0-rc.1（build 98）

> Pre-release 候选版本：剪贴板全文/截图离线 OCR/类型筛选与自动语义搜索、剪贴板来源应用图标与微缩略图及反馈默认降噪、紧凑模式与可调节窗口宽度、Windows 资源管理器直接键入搜索（FAYT）与双端 `→` / `←` 动作菜单、翻译防跑偏提示词与 `<think>` 清洗及译文风格定制。

- **剪贴板正文检索、后台离线 OCR、类型筛选与自动语义搜索（macOS / Windows / 共享核心）**：
  - 剪贴板面板新增紧凑类型筛选条（`全部 / 文本 / 图片 / 文件 / 置顶`），支持 `Tab` / `Shift+Tab` 循环切换与 `type:img` / `图片:发票` / `文件:预算` 等结构化组合过滤；关闭或退出剪贴板模式自动复位。
  - 文本升级为多词分词全文匹配；开启索引时对新捕获的非敏感截图在后台低优先级执行系统原生离线 OCR（macOS Apple Vision / Windows `Windows.Media.Ocr`）并持久化入库，支持图内文字检索与展开复制；已复制文件通过只读查询 `index.sqlite` 直接命中已索引正文与向量，严格零磁盘读取、零云端水合。
  - 用户已加载向量模型（EmbeddingGemma 或 Local OpenAI/Mira）及视觉投影器且开启对应索引时自动启用剪贴板语义搜索与以文搜图（零新增冗余设置开关、复用现有空闲释放会话、私有 `0o600` + `secure_delete` f16 向量库）；敏感/自动过期条目严禁入库，删除/编辑去重/合并淘汰/过期时原子清理向量。
- **剪贴板来源应用图标、紧凑缩略图与反馈默认降噪（#173，macOS / Windows）**：
  - 剪贴板列表与预览头部展示来源应用图标（macOS 128 项 LRU 图标缓存，Windows 解析 UWP `ApplicationFrameHost` 真实子进程并优先使用 `AppCatalog` 图标）与图片行内微缩略图。
  - 剪贴板「复制与粘贴提示音」与「右下角轻提示」默认改为关闭（Windows 附带一次性平滑迁移，已有设置可在设置页随时重新开启）。
- **紧凑模式与可调节窗口宽度（#175，macOS / Windows / 共享域）**：
  - 共享 `lumen-domain::panel_layout` 新增「标准 / 紧凑」双档窗口密度与 520–820px 自定义宽度滑块，双端按当前屏幕可用工作区（92% 宽 / 85% 高）及混合 HiDPI 自动安全钳制。
- **Windows 资源管理器直接键入搜索（FAYT）与双端 `→` / `←` 动作菜单（#174，macOS / Windows）**：
  - Windows 新增默认关闭、可在设置中开启的资源管理器内直接键入搜索（严格守护输入焦点、Win11 24H2 `InputSiteWindowClass` / XAML 控件与 UIPI，支持当前目录限定搜索、未索引目录有界本地快扫 + 一键加入索引，以及回车在资源管理器内定位高亮，零云占位符水合）。
  - 双端支持在搜索框末尾按 `→` 打开上下文动作菜单、在根菜单按 `←` 返回结果列表。
- **翻译严格防跑偏提示词、`<think>` 清洗与译文风格定制（#178，macOS / Windows / 共享域）**：
  - 共享 `lumen-domain::translation_prompt` 采用防碰撞 `<source_text>` 定界符约束忠实直译、自动过滤流式 `<think>...</think>` 思考过程与定界符回显、跳过非采样推理模型（`o1`/`o3`/`o4`/`gpt-5`）自定义温度参数，并在双端提供「标准 / 技术文档 / 润色」风格预设与自定义翻译提示词。

## 0.16.0（build 97）

> 正式版：跨平台零插件浏览器标签页搜索（`tab`）与默认内嵌预览直跳、双端多选文件/AI 搜图/剪贴板原生拖出到外部软件（含 `⌘/⇧` 鼠标多选与跨目录 `CF_HDROP` 加固）、窗口平铺互换/轮换与 6 组可选全局分屏热键、剪贴板离线截图 OCR + 90s 敏感条目自动过期 + 复制/粘贴提示音与非抢焦轻提示 HUD、Mira 一键自动发现与无限模型切换器、opt-in 联网搜索/网页正文提取与无头 JSON CLI、5 大分类 `?` 命令面板与 30 秒动效速览。

- **跨平台零插件浏览器标签页搜索与默认预览直跳（#167、#172，macOS / Windows / 共享核心）**：
  - 新增 `tab <关键词>` / `标签页 <关键词>` 跨浏览器标签页搜索（支持 Safari / Chrome / Edge / Arc / Brave / Vivaldi / Firefox），默认展开浏览器标签页预览窗（展示域名、页面地址与快捷跳转按钮），回车、双击或点击按钮直接切换到目标窗口与标签页；`⌘K` / `Ctrl+K` 支持切换、关闭、复制链接与复制 Markdown 链接。
  - 默认开启主搜索低权重混排（高置信度最多 2 条，可在设置中关闭），后台异步 + 5s 短缓存、绝不持久化无痕/隐私窗口；macOS 新增「设置 → 通用 → 浏览器标签页与自动化权限」统一配置卡（`AEDeterminePermissionToAutomateTarget(..., false)` 静默探活，修复 AppleScript `tab` 关键字冲突），Windows 使用原生 `IUIAutomation` 零调试端口。
- **双端搜索结果、AI 搜图与剪贴板原生多文件拖出与鼠标多选（#172，macOS / Windows）**：
  - **多选批量拖出（上限 32 个）**：搜索列表、AI 搜图（`img`）与剪贴板（`cb`）支持键盘 `⇧↑↓` 与鼠标 `⌘/Ctrl+点击`、`⇧+点击` 连续范围多选；选中后可直接从任意选中行或底部多选操作栏拖入微信、飞书、钉钉、Slack、浏览器上传框、邮件或访达/资源管理器，严格过滤 `SF_DATALESS` / `FILE_ATTRIBUTE_RECALL_*` 云占位符，绝不隐式下载。
  - **双端原生拖拽加固**：macOS 新增 AppKit `FileDragSession.swift`（`NSDraggingSession` + 多项计数角标，修复 macOS 14+ `LazyVStack` `bounds.intersection(visibleRect)` 命中判定，拖出边缘自动淡化避让目标窗口）；Windows 升级 `SHCreateShellItemArrayFromIDLists` + 跨目录 `SHCreateDataObject` Unicode `CF_HDROP` 回退，确保跨文件夹多选文件拖入外部软件全部生效。
- **剪贴板离线截图 OCR、90s 敏感条目自动过期与复制/粘贴轻提示（#163、#164、#168、#172，macOS / Windows / 共享核心）**：
  - **纯按需离线 OCR 识图**：`cb` 截图条目支持一键离线提取文字并复制（macOS 原生 `Vision.framework`、Windows 复用 `Windows.Media.Ocr`，零额外模型体积，绝不后台静默跑图）。
  - **敏感条目自动过期**：共享 `lumen-domain` 识别强特征密钥（`sk-`/`ghp_`/`AKIA`/JWT/PEM/Bearer）与带验证码上下文的短码（不误伤普通 6 位数字），**默认开启 90s 自动过期**（可选 关闭 / 60s / 90s / 120s），已置顶条目永不自动过期。
  - **复制与粘贴反馈**：新增默认开启且相互独立的「复制与粘贴提示音」与「右下角轻提示」（macOS `.nonactivatingPanel` + `NSSound`，Windows 纯 Win32 `feedback_hud.rs` + `PlaySoundW`），400ms 防抖且绝不泄露正文，密码管理器 / 敏感标记 / 忽略应用零触发。
- **窗口平铺互换/轮换与 6 组可选全局平铺热键（#166、#172，macOS / Windows / 共享核心）**：
  - 共享 `lumen-domain` 新增 `win swap`（互换双窗保持比例）、`win rotate` / `win rotate-ccw`（2–4 窗顺/逆时针轮换），保留 `win restore` 批次撤销与 Windows UIPI 提权窗口跳过；设置页新增 6 组默认关闭、内置冲突检测的可选全局分屏热键（左半屏 / 右半屏 / 最大化 / 居中 / 互换 / 轮换）。
- **Mira 一键自动发现、opt-in 联网搜索/网页正文提取与无头 JSON CLI（#153、#155、#164，macOS / Windows / Linux / 核心层）**：
  - 共享 `crates/lumen-net` 新增 `discover_mira`（探测 `/.well-known/mira.json`，亚秒超时、禁重定向、同源校验），双端设置页一键接入 Mira 聚合模型；取消 macOS Agent 20 个模型上限，Windows Agent 新增模型下拉切换器与即时刷新按钮。
  - 新增纯 Rust `rustls` `PublicHttpClient`（IP-pinning + 逐跳 SSRF 复检 + 2 MiB 硬上限，拦截内网/回环/CGNAT/ULA/`169.254.169.254`），支持默认关闭的 `web_search`（DeepSeek Search / Tavily / Exa / SearXNG）与 `web_fetch`（HTML→Markdown + `<untrusted_web_content>` 注入隔离）。
  - 新增无头 JSON CLI：`lumen search "<query>" --json --limit N` 与 `lumen agent run --json --mode readonly|approve "<goal>"`（Windows 安装包与便携版内置独立 `lumen.exe`）。
- **可发现性、过滤器 `Tab` 补全与底层功耗加固（#164、#169、#170、#172，macOS / Windows / Docs）**：
  - `?` 命令面板重构为 5 大工作流分类与实时示例；双端重做 3 卡动效「30 秒功能速览」（macOS 点击「试一试」保持速览窗在侧便于连续体验，Windows 提供一键返回栏）；修复 macOS `AppleKeyboardUIMode = 1` 下 `ext:` / `ext：` 筛选提示 `Tab` 补全失效问题。
  - macOS `watch` 多根 FSEvents 精细化排除与 20s 游标节流落盘；Windows `resize_main_only` 几何短路与 `updater.rs` `CREATE_NO_WINDOW` 零闪框；`README.md` / `README.zh-CN.md` 新增朱红 Stars 徽章与双主题 Star History 图表。

## 0.16.0-rc.2（build 96）

> Pre-release 候选版本：双端无插件浏览器标签页搜索（`tab`）、窗口平铺互换/轮换与 6 组可选全局分屏热键、剪贴板离线截图 OCR 与敏感条目自动过期、双端多选文件/AI 搜图/剪贴板原生拖出到外部软件、5 大分类 `?` 命令面板与 30 秒速览卡片，以及 README 星标趋势与 Wiki 同步。

- **双端搜索结果、AI 搜图与剪贴板原生多文件拖出（macOS / Windows）**：
  - **多选批量拖出（上限 32 个）**：搜索列表与 AI 搜图（`img`）多选后可直接拖入微信、飞书、钉钉、Slack、浏览器上传框、邮件或 Finder/资源管理器；严格过滤 `SF_DATALESS` / `FILE_ATTRIBUTE_RECALL_*` 云占位符，绝不隐式下载。
  - **剪贴板（`cb`）图片与文件直拖**：剪贴板历史中的本地文件与截图（macOS 按需 `0600` 临时 PNG 落盘、Windows 复用私有 `clipboard-media/<id>.png`）均支持单选与多选直接拖出到外部应用。
  - **macOS 拖拽防遮挡与自动收起**：新增原生 AppKit `FileDragSession.swift`（`NSDraggingSession` + 多项图标计数角标），拖出面板边缘自动淡化避让目标聊天框，放手成功自动收起面板；Windows 升级为 `SHCreateShellItemArrayFromIDLists` 多项 Shell `IDataObject` 原生 `DoDragDrop`。
- **窗口平铺互换/轮换与 6 组可选全局平铺热键（#166，macOS / Windows / 共享核心）**：
  - 共享 `lumen-domain` 新增 `win swap`（互换双窗保持比例）、`win rotate` / `win rotate-ccw`（2–4 窗顺/逆时针轮换），保留 `win restore` 批次撤销与 Windows 严格 UIPI 提权窗口跳过。
  - 新增 6 组默认关闭、绝不抢占系统快捷键的可选全局分屏热键（左半屏 / 右半屏 / 最大化 / 居中 / 互换 / 轮换），收纳在设置页可折叠区域内并内置冲突检测。
- **跨平台零插件浏览器标签页搜索与切换（#167，macOS / Windows / 共享核心）**：
  - 新增 `tab <关键词>` / `标签页 <关键词>` 跨浏览器标签页搜索（支持 Safari / Chrome / Edge / Arc / Brave / Vivaldi / Firefox），回车直切目标窗口与标签页，`⌘K` / `Ctrl+K` 支持切换、关闭、复制链接与复制 Markdown 链接。
  - 默认开启主搜索低权重混排（高置信度最多 2 条，可在设置中关闭），后台异步 + 5s 短缓存、绝不持久化无痕/隐私窗口；macOS 主搜索混排采用 `AEDeterminePermissionToAutomateTarget(..., false)` 静默检测，绝不在普通搜文件时突兀弹自动化权限窗，Windows 使用原生 `IUIAutomation` 零调试端口。
- **剪贴板离线截图 OCR 与敏感条目自动过期（#168，macOS / Windows / 共享核心）**：
  - 为 `cb` 图片条目新增纯按需**离线 OCR 识图**（macOS 原生 `Vision.framework`、Windows 复用 `Windows.Media.Ocr`，零额外模型体积，绝不后台静默跑图），在 `⌘K` / `Ctrl+K` 与预览工具栏一键识别并复制提取文本。
  - 共享 `lumen-domain` 精准识别强特征密钥（`sk-`/`ghp_`/`AKIA`/JWT/PEM/Bearer）与带验证码上下文的短码（不误伤普通 6 位数字），**默认开启 90s 自动过期**（设置可选 关闭 / 60s / 90s / 120s），已置顶条目永不自动过期。
- **可发现性升级与文档同步（#169、#170，macOS / Windows / Docs）**：
  - `?` 命令面板重构为 5 大工作流分类，附带单行实时示例与回车预填；双端升级可跳过 3 卡「30 秒功能速览」并支持在设置页随时重新打开。
  - `README.md` / `README.zh-CN.md` 新增朱红 Stars 徽章与双主题 Star History 图表；`wiki/Home.md` 同步 `v0.15.0` 演示视频 `BV1KMS7zvEh6`。

## 0.16.0-rc.1（build 95）

> Pre-release 候选版本：Mira 一键自动发现与双端无限模型切换器、opt-in 联网搜索/网页正文提取与无头 JSON CLI、双端剪贴板复制/粘贴提示音与右下角非抢焦轻提示 HUD、macOS 多根 FSEvents 降噪与 Windows 热路径/更新器零闪框优化。

- **Mira 本机/私网一键自动发现与双端 Agent 多模型切换（#153、#164，macOS / Windows / 核心层）**：
  - 共享 `crates/lumen-net` 新增 `discover_mira`（探测 `GET /.well-known/mira.json`，严格亚秒级超时、禁止重定向、64 KiB 响应上限、同源防钓鱼校验）并暴露 C FFI `lumen_discover_mira_json`。
  - macOS 与 Windows 设置页新增「自动发现 Mira / 一键接入」，可自动拉取 `/v1/models` 聚合的本地与云端模型；取消 macOS Agent 20 个模型上限，并在 Windows Agent 新增模型切换下拉框与即时刷新按钮。
- **Agent 联网搜索 / 网页正文提取与无头 JSON CLI（#155、#164，macOS / Windows / Linux / 核心层）**：
  - 新增纯 Rust `rustls` `PublicHttpClient`（支持环境变量代理 `CONNECT`、直连 DNS 解析后校验并 IP-pinning、手动逐跳重定向复检 SSRF、流式 2 MiB 硬上限与总超时），严格拦截回环、RFC 1918 内网、CGNAT `100.64/10`、ULA 与云元数据 `169.254.169.254`。
  - 新增默认关闭的 `web_search`（支持 `WebSearchProvider` 抽象与 DeepSeek Search / Tavily / Exa / SearXNG 四个内置源，支持 `include_domains` 与 `time_range`: `day`/`week`/`month`/`year`，不支持过滤的后端显式报错不静默丢弃）与 `web_fetch`（HTML→Markdown 提取、PDF/二进制与客户端 JS 空壳页显式识别、`<untrusted_web_content>` 注入隔离壳）。
  - 新增无头 CLI：`lumen search "<query>" --json --limit N`（毫秒级复用本地索引，零 GUI、零云端水合）与 `lumen agent run --json --mode readonly|approve "<goal>"`（默认瞬态零 Keychain 弹窗，`readonly` 硬禁用 MCP 与 `run_shell`）；Windows 安装包与便携版同步内置独立 `lumen.exe`。
- **双端剪贴板复制/粘贴音效、右下角轻提示与连按去重加固（#163、#164，macOS / Windows）**：
  - 新增 2 个默认开启且相互独立的剪贴板设置开关：**「复制与粘贴提示音」**与**「右下角轻提示」**（8 语言完整本地化）；支持 400ms 多写应用事件防抖，且仅显示「已复制 / 已粘贴」状态胶囊（绝不展示剪贴板原文，密码管理器 / 敏感标记 / 忽略应用 / 内部写回零触发）。
  - **macOS**：新增 `ClipboardFeedbackHUD.swift`（原生 `NSSound` + `.nonactivatingPanel` 鼠标穿透右下角胶囊，1.2s 自动淡出，不抢焦点）。
  - **Windows**：新增纯 Win32 `feedback_hud.rs`（`WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED` 零 WebView2 内存开销 + 异步 `PlaySoundW`）；优化连续复制命中队首相同项（`AlreadyTop`）时跳过冗余 `clipboard-history.json` 落盘与前端刷屏；修复 `windows/ui/i18n.js` 同步水合预加载词典以消除首帧英文闪屏。
- **性能、后台功耗与发布工程加固（#164，macOS / Windows / CI）**：
  - macOS `watch` 多根 FSEvents 不再塌缩为整卷监控，新增 `<=8` 高噪目录内核级排除与 20s 无变动游标节流落盘；Windows `resize_main_only` 几何短路、热路径按脏标记跳过无效重绘、`updater.rs` 补齐 `CREATE_NO_WINDOW`；`package-release.sh` 增加 `hdiutil` 3 次重试，新增 `scripts/sync-homebrew-cask.py` 与更新 `PARITY_MATRIX.md`。

## 0.15.0（build 94）

> 正式版：本地 AI 搜图毫秒级响应与动态滚底扩容（`48 → 240`）、文本/图片语义通道彻底解耦与峰值内存直降 69%、opt-in Tailscale 家用模型支持、双端空搜索结果界面修复、Windows Agent 交互补齐、Arke 与混合 HiDPI/QuickLook 增强、NTFS MFT 并发对账加固、Linux 共享核心 Phase 0 与 SLSA 构建来源证明。

- **本地 AI 搜图毫秒级响应、动态扩容与双通道解耦（#141、#149、#151、#152，macOS / Windows / 核心层）**：
  - **纯文本塔收口与内存直降 555 MB**：实证 EmbeddingGemma 2 纯文本塔（310 MB）与带 `--mmproj`（865 MB）编码查询向量逐比特一致（余弦相似度 `1.0000000`）。macOS 显式 `img <关键词>` 收口至共享 `semanticLane`（120–300s 保活），不再额外拉起 865 MB 视觉进程；移除关闭面板/切换搜索时对搜图会话的误杀，新增输入 `img ` / `图 ` 异步预热与 O(1) `has_vectors()` 检查，单汉字搜图自动补充视觉上下文并支持增量断点续建。
  - **去硬编码动态滚底扩容（`48 → 96 → 160 → 240`）**：移除 macOS `5` 条与 Windows/Rust `20` 条硬截断，改为按语义相关性阈值驱动的动态滚底/键盘接近底部自动续载，并缓存最近查询向量实现 0 ms 零重编码扩容；普通混合搜索仍保持 2–3 条防刷屏。
  - **文本/图片语义通道彻底解耦与 64 KB 流式侧车**：`GemmaSearchSession` 拆分为三把非嵌套细锁，macOS 拆分为独立 `textQueue`/`imageQueue`，消除 709 MB 文本向量侧车重建对搜图的队头阻塞（真实 27.8 GB 索引库并发实测 `img 骑车` 仅 `69.6 ms` 返 48 条）；侧车读写改为 64 KB 流式缓冲，峰值 RSS 由 `3,495 MB` 降至 `1,078 MB`（-69%）；`rank_images` 跳过云端占位图并在不足 `limit` 时自动拓宽粗排候选池。
- **Tailscale 家用自建 AI 模型接入支持（#157、#159，macOS / Windows / 核心层）**：
  - 保持默认 `LoopbackOnly` 零放松，在显式勾选「允许私有局域网 HTTP」后放行 RFC 6598 CGNAT（`100.64.0.0/10`、`::ffff:100.64.0.0/106`）、Tailscale IPv6 ULA（`fd7a:115c:a1e0::/48`）及 `*.ts.net` MagicDNS（强制 DNS 解析 IP 落在 Tailscale 网段内防重绑定，继续严格拦截公网与 `169.254.169.254`）；同步补齐 macOS ATS `ts.net` 定向例外、Windows WinHTTP 自动直连绕过系统代理与 8 语设置说明。
- **双端空搜索结果界面防挤扁与 Windows 网页搜索回退修复（#158、#159，macOS / Windows）**：
  - **Windows**：将 `.empty-state` 重构为左右横排（左侧 `.empty-state-copy` + 右侧不挤压 `.empty-state-action` 按钮），将 `PanelGeometry::EMPTY_HEIGHT` 提升至 `72px`（含诊断按钮时 `76px`）；当索引库已有数据时不再因常规受保护 NTFS 目录触发 `ScopeRestricted` 压掉零结果网页搜索回退行。
  - **macOS**：将 `PanelGeometry.emptyResultsHeight` 由 `56pt` 提升至 `72pt` 并优化内边距与两行折行；修正 `!canSearch` 时面板主体塌缩与底栏拥挤，无选中项时隐藏无效 `↵ 打开` 提示。
- **Windows Agent 交互补齐、Arke 适配、混合 HiDPI 与 QuickLook 加固（#133、#143、#149，Windows）**：
  - Agent 支持原生拖拽附件、`@` 异步检索已索引文件、会话重命名、回到底部、中文 IME 保护、独立草稿与 8 语本地化；支持 Arke 在运行时作为显示/弹窗快速切换目标并无感回退原生资源管理器；改进多屏混合 DPI 定位与 QuickLook 跨标签页防旧预览。
- **NTFS MFT 并发对账、Linux 共享核心 Phase 0、插件协议原型与供应链加固（#122、#125、#126、#142、#144–#146、#149、#154、#156）**：
  - 修复 NTFS 首建硬链接与 USN 交接漏项并恢复多线程目录对账与有界启动重试；新增 Linux `x86_64` 共享核心与 CLI CI、插件命令协议 RFC（`docs/plan/PLUGIN_PROTOCOL.md`）与单次 MCP 示例；升级黑盒基准评测工具链 v2；工作流收紧最小权限，发布产物附带 GitHub SLSA Provenance v1 构建来源证明。

## 0.15.0-rc.3（build 93）

> Pre-release 候选版本：彻底消除大文档向量库（709 MB 文本侧车）加载/重建对 AI 搜图的队头阻塞与峰值内存暴涨，并修复云端占位图挤占搜图粗排候选导致提前截断的问题。

- **AI 搜图与文本语义检索锁/队列彻底解耦（macOS / Windows / 核心层）**：
  - `GemmaSearchSession` 重构为 `&self` 三把严格非嵌套细锁（`worker` 仅锁 ~4 ms HTTP 编码、`text_state` 与 `image_state` 各自独立只读连接与向量缓存），`LumenSemanticHandle` 与 Windows `EngineHandle` 释放外层锁后再执行检索。
  - macOS `CoreSemanticLane` / `CoreSemanticWorker` 拆分为独立的 `textQueue` 与 `imageQueue`，仍共享单个 310 MB 纯文本 `llama-server` 句柄（继续省 555 MB 内存）；即使后台或普通搜索正在重载数百 MB 文本向量库，显式 `img <关键词>` 与 `img ` 预热仍零排队毫秒直出。
- **向量侧车 64 KB 流式读写，砍掉 1.7+ GB 峰值内存暴涨（核心层）**：
  - 将 `src/vector.rs` 原本双重整块分配的侧车序列化与整文件读入改为 64 KB `BufWriter`/`BufReader` 流式读写与流式 FNV-1a 校验（保持 `0o600`、`O_NOFOLLOW_ANY` 与原子重命名边界），并在全量加载后调用 `shrink_to_fit()` 释放多余容量。
- **修复云端占位图挤占搜图粗排候选（核心层）**：
  - `rank_images` 在粗排与二阶段 SQLite 重排前直接跳过已知 `availability == "placeholder"` 云占位项；当本地 `local_stamp` 过滤掉已释放云文件导致结果不足 `limit` 时自动执行一次拓宽候选池重试（上限 512 / 1024），不再提前漏掉后面的本地真图。

## 0.15.0-rc.2（build 92）

> Pre-release 候选版本：在 `v0.15.0-rc.1` 基础上移除显式 `img` 搜图的 5 条/20 条硬截断，改为按语义相关性阈值驱动的动态滚底渐进扩容（双端对齐 `48 → 96 → 160 → 240`）与零重编码向量缓存。

- **显式 AI 搜图去硬编码与动态渐进加载（macOS / Windows / 核心层）**：
  - **相关性驱动召回与零重编码扩容**：Rust 共享核心将显式搜图安全上限由 `20` 放宽至 `240`（`MAX_IMAGE_RESULTS`），IVF 候选池按 `limit` 弹性缩放（`128–512`），并在 `GemmaSearchSession` 与 `ImageSearchSession` 新增 1 条查询向量缓存（同词滚底扩容直接跳过重复 LLM 编码）；普通混合搜索中的相关图片仍维持 2–3 条防刷屏。
  - **macOS & Windows 双端无感滚底扩容（`48 → 96 → 160 → 240`）**：移除 macOS 硬编码 `limit = 5` 与 `.prefix(5)`，双端首批统一展示最多 `48` 条过相关性阈值结果；滚动接近底部或键盘 `↓` / `PageDown` 接近末尾 6 行时自动无感拉取下一批，保持当前滚动位置与选中行不跳动；macOS 仅对新增尾段做非水合本地验活（`permitsDatalessLeaf: false`），`LazyVStack` 与 Windows 虚拟列表按视口懒加载渲染。

## 0.15.0-rc.1（build 91）

> Pre-release 候选版本：本地 AI 搜图毫秒级响应重构、单汉字视觉检索与增量断点续建、Windows Agent 交互补齐、Arke / 混合 HiDPI / QuickLook 异步增强、NTFS MFT 并发对账与硬链接/USN 修复、Linux 共享核心 Phase 0 与 SLSA 发布来源证明。Windows 提权真卷 MFT 基准与 Arke 实机验收留待 GA 前补齐。

- **本地 AI 搜图毫秒级响应与单汉字语义优化（#141、#149，macOS / Windows / 核心层）**：
  - **纯文本塔收口与内存直降 555 MB**：实证 EmbeddingGemma 2 纯文本塔（310 MB）与带 `--mmproj`（865 MB）编码查询向量逐比特一致（余弦相似度 `1.0000000`）。macOS 显式 `img <关键词>` 收口至共享 `semanticLane`（120–300s 自适应保活），不再额外拉起 865 MB 视觉进程；移除关闭面板/切换搜索/切目录时对搜图会话的误杀。
  - **消除冷启动与按键热路径扫描**：Rust 兼容路径与 Windows `image_search_ready()` 统一改用 O(1) `has_vectors()` 替代全表 `count_images()`；将冷启动 4 次双语推理自检（`worker.probe()`）收敛至 `model-status --verify`；新增 `mode: "warm"` 在输入 `img ` / `图 ` 时异步预热模型与图片向量缓存，macOS 防抖改为热态 `45 ms` / 冷态 `110 ms`。本机 29,602 张真实图库实测：`img ` 预热后 `15.4 ms`、连续改词 `6.1–7.7 ms`、重开 `13.2–52.1 ms`、纯冷启 `588.9 ms`。
  - **单汉字检索与增量续建**：显式搜图输入单汉字（如 `img 鹿`）自动补充视觉上下文；图片修改后自动重排向量；macOS 后台图片索引支持在文本嵌入批次间断点续建。
- **Windows Agent 交互体验补齐（#133、#149，Windows）**：
  - 支持原生拖入本地文件、`@` 异步检索已索引附件、会话重命名、回到底部按钮、中文 IME 组合态保护与 8 语本地化；切换会话按会话独立保留内存草稿与附件，新建会话保留默认工作目录，允许安全的本地符号链接附件并保持云占位符零水合与发送前实时校验。
- **Windows Arke 适配、混合 HiDPI 与 QuickLook 防旧预览（#143、#149，Windows）**：
  - 支持在 Arke 已注册且运行时作为「在文件夹中显示」与文件对话框快速切换候选目录（`WM_COPYDATA` 超时收紧至 `100 ms`），不可用时无感回退原生资源管理器；改进多屏混合 DPI 面板锚点定位；QuickLook 关联目标窗口/标签页句柄，切换 Explorer 标签自动丢弃过期结果。
- **Windows NTFS MFT 并发对账、硬链接与 USN 交接加固（#142、#149，Windows & 核心层）**：
  - 修复 NTFS 首建遗漏跨目录硬链接与启动期变更通知丢失对账；恢复多线程并发 MFT 目录对账与祖先权限缓存，移除无关目录/ADS 流触发的全卷回退，并将 `Ready` 前启动重试限制为有界 2 次以防高盘写入死循环；设置页展示实际回退原因与峰值内存。
- **Linux 共享核心 Phase 0、插件协议原型与发布供应链加固（#122、#125、#126、#144、#145、#146、#149）**：
  - 新增 Linux `x86_64` 共享核心与 CLI CI 构建测试；新增插件命令协议 RFC（`docs/plan/PLUGIN_PROTOCOL.md`）与可信单次 Rust MCP 示例；工作流按任务收紧最小权限、发布资产新增 GitHub SLSA 构建来源证明、新增可选 `.githooks/pre-commit`（复用工作区 `CARGO_TARGET_DIR`），并修正 Windows 打包清单默认构建号直接读取 `LUMEN_BUILD_NUMBER`（避免回退至 Git 提交数）。

## 0.14.2（build 90）

- **搜索结果右键一键填入当前「打开 / 另存为」文件对话框（macOS & Windows）**：
  - 双端右键菜单与键盘动作菜单（`Ctrl+K` / `⌘K`）检测到活动文件对话框时自动置顶填入动作，按「打开 / 另存为 × 文件 / 文件夹」精确区分语义并附宿主应用名（如「填入 Chrome 对话框」），同时修正下方「打开」的 `Enter` / `↵` 快捷键归属，并在 8 个语言包完整本地化；Open 对话框横幅/底栏补齐可发现性提示。
  - 新增非前台可见文件对话框只读兜底探活（Windows 沿 Z-order 扫描可见非最小化 `#32770` 对话框；macOS 在后台线程扫描 `CGWindowList` 常规应用与 `openAndSavePanelService`，SwiftUI `.contextMenu` 零主线程 AX IPC），即使弹窗弹出后误点桌面/托盘或手动关闭横幅，右键仍可一键填入。后台窗口只接受菜单中的显式操作，普通回车仍执行默认文件动作。
  - 加固 Windows `IFileOpenDialog` 填入流程（剥离 `\\?\` 路径前缀、`SendMessageTimeoutW` 防阻塞、回读输入框拦截 UIPI 提权静默失败、非阻塞 `PostMessageW(BM_CLICK)`），macOS 补齐导航失败本地化反馈；全程零剪贴板污染、拦截云占位符，**Save 对话框严格仅切换目录、保留原文件名、绝不自动保存**。
- **Windows 双击 `Ctrl` 呼出偶发闪退修复（#139，Windows）**：
  - 为 `show_panel_foreground()` 增加 `acquiring_foreground` 重入保护与 180ms 非点击 `WA_INACTIVE` 宽限期，消除双击 `Ctrl` 唤起瞬间系统/输入法焦点切换导致的误隐，同时保持面板外左键点击即时收起。
- **隐私、搜索、AI Agent 与核心性能综合升级（#127–#131、#134、#136–#138）**：
  - **剪贴板忽略应用名单与主线程脱钩（#127、#134）**：macOS 与 Windows 双端新增剪贴板历史「忽略应用」配置；macOS 将剪贴板存储读写与 32 MiB 富文本编码移出 `MainActor`，并修复 `clipboard.$items` 异步回放旧快照竞态。
  - **本地零结果网页搜索兜底（#130）**：本地无匹配时自动提供网页搜索兜底行，避免空白死胡同。
  - **AI Agent 结构化错误恢复卡片（#131）**：将报错升级为可区分「重试 / AI 设置」的恢复横幅（完整 8 语、可展开复制技术详情、重试不重复写入用户消息）。
  - **核心检索与 PDF/RAG 大幅提速（#136、#137、#138）**：目录限定 RAG 兜底查询下推至 SQL `document.normalized`（p50 1766ms → 113ms）；语义搜索与以图搜图二阶段重排改用 SQLite `json_each` 批量查询消除 N+1；PDF 命中页码定位改为偏移批量查找（100 → 2 次查询）。
  - **Windows UI 设计 Token 统一、官网语言收口与 CI/发布链加固（#121、#123、#124、#128、#129）**：统一 Windows 暗黑模式层级 Token 与防漂移测试；官网头部语言切换收口至完整译本并新增移动端抽屉导航；CI 取消策略限定在 PR、`release.yml` 改用环境变量传参、`check-release-readiness.py` 动态扫描全部 `windows/ui/*.js`。

## 0.14.1（build 89）

- **Windows 呼出搜索框零点击直打修复（P0，Windows）**：
  - 封装共享 `acquire_launcher_foreground(hwnd)`（同步覆盖主搜索面板与剪贴板面板）：常规 `WM_HOTKEY` 零额外开销，遇 `WH_KEYBOARD_LL` 双击修饰键（`Double+Ctrl` / `Alt` / `Shift` / 单击 `Win`）、托盘点击或异步冷启被前台锁拦截时，通过 RAII `ThreadAttachGuard` 安全完成前台交接（零合成 `VK_MENU` 误触）。
  - 补齐 `WM_ACTIVATE`（`WA_ACTIVE` / `WA_CLICKACTIVE`）聚焦回推、针对 `TrySuspend` 恢复 / 冷启的 30ms 有界单次焦点重试定时器（`FOCUS_RETRY_TIMER_ID`），以及 `HostToUi::FocusSearchInput` 与前端 `focusSearchInputIfEligible()`（保护弹窗、剪贴板编辑态、中文 IME 组合态与已有输入光标）。Windows 11 实机验证呼出后零鼠标点击即可直接输入中英文与算式。
- **macOS 中文与第三方应用发现修复（P1，macOS）**：
  - 遵循 LaunchServices 规范将缺省/空 `CFBundlePackageType` 视为合法 `APPL`（仍拒绝显式非 `APPL`），缺失 `CFBundleIdentifier` 时安全回退规范化路径标识，不再误丢国产/跨平台 `.app`。
  - 在 `IOPOL_MATERIALIZE_DATALESS_FILES_OFF` 与本地非软链非 `SF_DATALESS` 守卫下读取 `localizedInfoDictionary` 与 `Contents/Resources/{zh-Hans,zh-CN,zh_CN,zh-Hant,zh_TW,en}.lproj/InfoPlist.strings`，自动生成多语言显示名、别名与拼音简拼（如「贝锐向日葵 / 向日葵 / xrk / sunlogin」），并支持 1 级 `.localized` 子目录与 1 跳本地 Finder Alias（严格维持 2 跳软链拦截边界）。
- **双端新增「启用文件索引」持久化独立总开关（P2，macOS & Windows）**：
  - macOS（`UserDefaults`）与 Windows（`WinSettings.file_indexing_enabled`，默认 `true`）在「设置 → 索引」顶部新增总开关及全部 8 语文案。
  - 关闭后启动不加载 `SearchSession`/`NameFast`，运行时立即停掉监听与后台扫描并释放内存会话（macOS 调用 `lumen_session_close`，Windows 清空内存会话并执行工作集回收），**保留磁盘 `.sqlite` 索引与已配置目录规则**；文件搜索与最近文件 O(1) 短路返回空，应用启动器、计算器、剪贴板、书签、短语与 AI 照常工作，底栏温和显示「文件索引已关闭」无报错。Windows 11 实机（918 MB 索引库）实测热关闭后工作集由 `138.4 MB → 7.0 MB`（-95%），关闭态冷启私有内存仅 `8.9 MB`（-77%）。

## 0.14.0（build 88）

- **Windows 空闲 WebView2 预热与 5 段唤醒计时遥测（#109，Windows）**：
  - 为 `--background` / `--hidden` 启动新增单次空闲预热定时器（`PREWARM_TIMER_ID`，初始 10s），复用 `WebViewIdleLifecycle` 与 `show_generation`，结合空闲检测、无可见窗口检查与低内存压力监听异步预热隐藏 WebView2 控制器，零抢焦点且不触发隐藏态搜索。
  - 完善热键抢占晋升、重复唤醒去重、失败降级重试与 60s 驻留窗口；新增零 PII 五段唤醒计时环形缓冲（`cold` / `prewarmed` / `warm` / `resumed` × `search` / `clipboard`，Rust `Instant` 与 JS `performance.now()` 时钟域分离，支持 P50/P95/P99 汇总）。
- **Windows QuickLook 连续浏览、Open/Save 终态验证与 Save 文件名保护（#110，Windows）**：
  - `HostCore` 新增轻量 `PreviewSession`，将资源管理器选区解析移出窗口线程，复用 `lumen-win-show-probe` STA 线程独立 1-slot 异步队列；支持多选快照与 `NavigateFloatingPreview` 上下键连续浏览（PDF 保留左右/翻页不冲突，连续浏览/自动预览/历史候选严格 `allow_cloud_download=false`，Space/Esc 取消渲染与水合并校验前台/owner 防抢焦点）。
  - `DialogAdapter` 扩展 `read_current_folder()` 与 `HWND+PID` 身份校验、800ms 有界导航确认、Save 原文件名保留复读，且仅在成功回执后写入 frecency 与会话 MRU（≤8）；候选按「置顶 → Explorer 已打开 → 会话 MRU → 安全新鲜剪贴板目录」去重（≤12 项，零剪贴板写入）。
- **混合 HiDPI 逻辑锚点、中文 IME 保护与搜索拼音命中汉字精准高亮（#110，Windows & 核心层）**：
  - `SavedPanelPosition` 兼容旧 `{x,y}` 并升级为相对 `rcWork` 的逻辑 DIP 锚点与显示标识（支持负坐标多屏跨 DPI）；统一主窗/悬浮窗/Agent/设置页的 `WM_DPICHANGED` / `WM_DISPLAYCHANGE` / `WM_MOVE` 与 `NotifyParentWindowPositionChanged`。
  - 修复 `agent.js` 中文 IME 组合态 Enter 误提交并收紧 `preview.js` 守卫。
  - `src/pinyin.rs` 新增 `offline_pinyin_with_spans`（导出 `lumen::pinyin_key_map`），在 `windows/src/search.rs` 中将拼音命中区间精准回映至 UTF-16 汉字字符（如 `ht → 合同`），保持字面优先与原排序。
- **WebView2 引导、便携 ZIP 双制品签名自动更新与 Authenticode 校验门禁（#110，Windows & 发布链）**：
  - 8 语言安装器与启动失败弹窗提供微软官方 WebView2 Evergreen 下载入口；签名更新清单支持可选 `portable:{url,sha256,size}`（兼容旧 setup-only 清单），按 `paths::is_portable()` 强类型分流并拒绝便携模式启动安装器。
  - 便携 ZIP 解压严格校验路径穿越/绝对路径/驱动器前缀/`data/` 覆盖/符号链接/展开尺寸与根 `lumen-win.exe`，保留 `data/` 与便携标记并支持失败回滚；新增 `AuthenticodeStatus` / `verify_authenticode_signature` 校验区分 `SignedValid` / `DevUnsigned` / `Invalid`。
- **生产级 NTFS MFT 首建索引与原子 USN 检查点交接（#111，Windows & 核心层）**：
  - 共享核心导出 `MftVolumeProvider`、`WindowsInitialIndexPolicy`、`VolumeInitialScanTelemetry`、`scan_with_policy`、`watch_with_policy` 与 `index_is_complete`，接入生产索引与监听生命周期，提供运行时开关 `mft_enabled`、零 UAC 逐卷优雅回退、有界内存 FRN 重建及原子 USN 检查点交接。
  - 复用既有过滤、云占位（`FILE_FLAG_OPEN_NO_RECALL`）、重解析点与目录 ACL 安全边界，并在设置页与脱敏诊断报告中展示纯本地逐卷 MFT 状态遥测（零敏感路径泄漏）。
- **发布防呆安全门禁（#113，CI & 发布链）**：
  - 隔离 `release.yml` 中的 dry-run 与正式 `publish` 任务，顶层权限收紧为 `contents: read`（仅 `publish` 声明 `contents: write`），在首次 `gh release` 写入前强制执行 `check-release-readiness.py --assets-dir` 校验双端非空 `.sig` 签名、契约公钥与 `SHA256SUMS.txt` 并移除退出码 0 的无签名跳过路径；新增 `scripts/test_release_publish_gate.py` 回归测试套件。
- **包内 MIT / THIRD_PARTY 许可分发、折纸鹿商标说明与路径脱敏（#114，双端）**：
  - macOS `.app`（`Contents/Resources/`）与 Windows 安装包/便携包随附 `LICENSE` 与 `THIRD_PARTY.md`。
  - 统一 `README.md`、`CONTRIBUTING.md` 与 8 套本地化 README 的 Surfire 折纸鹿商标声明，并脱敏基准测试夹具中的本地路径。
- **双端开源黑盒基准评测套件与 CI 稳定性修复（#102 / #115 / #116）**：
  - 扩展 `benchmarks/launcher-bench` 支持 macOS Ueli 与 Windows 黑盒评测（Flow Launcher、PowerToys Run、Everything），含双语 WinRT OCR 预处理归一化、统计对比分析与 SVG 报告生成。
  - 消除 `src/watch.rs` 周期对账与 `WatchStop` 测试的 CI 时序抖动；将 Swift `searchToRender` 计时断言与 WindowServer 同步和 WebKit IPC 隔离。

## 0.14.0-rc.1（build 87）

> Pre-release 候选版本：聚焦 Windows 启动唤醒、文件预览/快速切换体验、中文输入与拼音高亮、便携更新信任链以及 NTFS MFT 初始索引。真机 Win11 性能横评与交互复测待本 RC 发布后执行。

- **Windows 空闲 WebView2 预热与 5 段唤醒计时遥测（PR #109，Windows）**：
  - 复用 `WebViewIdleLifecycle` 与 `show_generation` 为 `--background` / `--hidden` 启动新增单次空闲预热定时器（`PREWARM_TIMER_ID`，初始 10s），结合 `GetLastInputInfo` 空闲检测、无可见窗口检查与低内存压力监听异步初始化隐藏 WebView2 控制器，零抢焦点且不触发隐藏态搜索。
  - 完善热键抢占晋升、重复唤醒去重、失败降级重试与 60s 驻留窗口；新增零 PII 五段唤醒计时环形缓冲（`cold` / `prewarmed` / `warm` / `resumed` × `search` / `clipboard`，Rust `Instant` 与 JS `performance.now()` 时钟域分离，支持 P50/P95/P99 汇总）。
- **Windows QuickLook 连续浏览、Open/Save 终态验证、混合 HiDPI/IME/拼音高亮与便携 ZIP 更新链（PR #110，Windows）**：
  - **QuickLook 与 Quick Switch**：`HostCore` 新增轻量 `PreviewSession`，移除 `WM_APP_QUICKLOOK_TRIGGER` 在窗口线程同步解析 Explorer 选区，复用既有 `lumen-win-show-probe` STA 线程独立 1-slot 异步队列；支持多选快照与 `NavigateFloatingPreview` 上下键连续浏览（PDF 保留左右/翻页不冲突，连续浏览/自动预览/历史候选严格 `allow_cloud_download=false`，Space/Esc 取消渲染与水合并校验前台/owner 防抢焦点）。`DialogAdapter` 扩展 `read_current_folder()` 与 `HWND+PID` 身份校验、800ms 有界导航确认、Save 原文件名保留复读及仅在成功回执后写入 frecency 与会话 MRU（≤8）；候选严格按「置顶 → Explorer 已打开 → 会话 MRU → 安全新鲜剪贴板目录」去重（≤12 项，零剪贴板写入）。
  - **混合 HiDPI、中文 IME 与拼音汉字高亮**：`SavedPanelPosition` 兼容旧 `{x,y}` 并升级为相对 `rcWork` 逻辑 DIP 锚点与显示标识（支持负坐标多屏跨 DPI）；统一主窗/悬浮窗/Agent/设置页的 `WM_DPICHANGED`/`WM_DISPLAYCHANGE`/`WM_MOVE` 与 `NotifyParentWindowPositionChanged`；修复 `agent.js` 中文 IME 组合态 Enter 误提交并收紧 `preview.js` 守卫；`src/pinyin.rs` 新增 `offline_pinyin_with_spans`（导出 `lumen::pinyin_key_map`）并在 `windows/src/search.rs` 回映 UTF-16 高亮区间（如 `ht → 合同`），保持字面优先与原排序。
  - **WebView2 引导、便携 ZIP 双制品更新与 Authenticode 门禁**：安装器（全部 8 语言，静默安装不弹窗）与启动失败弹窗提供微软官方 WebView2 Evergreen 下载入口；签名清单支持可选 `portable:{url,sha256,size}`（兼容旧 setup-only 清单），按 `paths::is_portable()` 强类型分流并拒绝便携模式启动安装器；便携 ZIP 严格校验路径穿越/绝对路径/驱动器前缀/`data/` 覆盖/符号链接/展开尺寸与根 `lumen-win.exe`，保留 `data/` 与便携标记并支持失败回滚；新增 `AuthenticodeStatus` / `verify_authenticode_signature` 与发布门禁，区分 `SignedValid` / `DevUnsigned` / `Invalid`。
- **Windows 生产 NTFS MFT 首建索引与原子 USN 检查点交接（PR #111，Windows）**：
  - 在共享核心层导出 `MftVolumeProvider`、`WindowsInitialIndexPolicy`、`VolumeInitialScanTelemetry`、`scan_with_policy`、`watch_with_policy` 与 `index_is_complete`，将 NTFS MFT 初始索引接入生产索引与监听生命周期，提供运行时开关 `mft_enabled`、零 UAC 逐卷优雅回退、有界内存 FRN 重建及原子 USN 检查点交接。
  - 复用既有过滤、云占位（`FILE_FLAG_OPEN_NO_RECALL`）、重解析点与目录 ACL 安全边界，并在设置页与脱敏诊断报告中展示纯本地逐卷 MFT 状态遥测（零敏感路径泄漏）。

## 0.13.1（build 86）

- **macOS P0 悬停死循环修复与唤起/渲染提速（#105，macOS）**：
  - 修复 `v0.13.0` 悬停搜索结果触发的 SwiftUI 布局/悬停死循环（曾导致 `11.2–11.8 GiB` 内存飙升与 `99.5%` CPU）：移除 `ResultRowChrome` / `SearchWindow` 中的 `.onHover`、`@State hovered`、`@Namespace`/`.matchedGeometryEffect` 与 `selectionSpring`，稳定 `.scrollIndicators` 并为 `SettingsHelpButton.onHover` 加保护。
  - 面板弹出/缩放/收起改为同步直出并移除离屏 `continuousMaskLayer` 遮罩；探针与刷新延后至首帧 `CATransaction.flush()` 之后；右键菜单 AI 工具探测新增 60s TTL 缓存；`nameLane` 提升至 `.userInteractive` 并增加 ASCII 高亮快路径与 `disambiguatedParents` 缓存。
  - `-O` 基准实测：面板弹出 `87.62 ms → 1.49 ms`（约 58×），缩放 `102.19 ms → 0.26 ms`，收起 `119.06 ms → 7.67 ms`，`searchToRender` p50/p95 `13.60/69.56 ms → 8.16/12.85 ms`（`aiCache = 0.000 ms`）。
- **Windows WebView2 空闲内存与稳态 CPU 大幅下降（#103，Windows）**：
  - 精简 `CoreWebView2EnvironmentOptions` 参数并收紧 `ICoreWebView2Settings4/5/6/8`，关闭未使用的后台渲染器、缓存、组件更新、同步、扩展与防跟踪子系统。
  - 新增纯 Rust `WebViewIdleLifecycle` 状态机（8s 空闲延迟、隐藏期 IPC 抑制、带唤醒竞态保护的异步 `TrySuspend` 有界重试、自动释放隐藏设置窗/悬浮预览/空闲 Agent 窗并执行单次工作集回收）。
  - 调整 `ClosePanel` 副作用顺序（先 `StateUpdate` 后 `HidePanel`），用 Win32 单次 `SetTimer` 替代轮询线程，托盘提示去重，`Scope`/`Coverage` 先短路再判外置盘并缓存 `SystemDrive`（`OnceLock<u8>`）。实测 `SURFIRE-SERVER`（Windows 11）空闲内存较 `v0.13.0` 下降 `95.1%`（降至 `75.3 MiB`），稳态空闲 CPU 降至 `0.00%`。
- **Windows OneDrive 钻取、静默失败消除与 `D:\` 索引修复（#104，P0/P1，Windows）**：
  - **OneDrive / Cloud Files 目录遍历**：`can_descend_windows_directory` 与 `inspect_directory_for_walk` 改用 `is_disallowed_windows_reparse`，正常进入已水化的 Windows 11 OneDrive / `cldflt.sys` 目录（含已知文件夹桌面/文档/图片），同时继续拦截 NTFS 联接、符号链接、未知重解析标签与云端占位符。
  - **消除静默吞错与草稿回滚**：`ShellRuntime` 以位标志汇总 `EngineEvent` 并将 `ReindexFailed` 显示为本地化提示；失败时保留 `scopeDirty` 与用户未保存草稿、清理 `scan_progress` 且 `resume_watcher()` 不再冲掉错误状态；本地化卷根目录校验文案并消除 `--content-root` 原始参数泄漏。
  - **重索引按钮一致性与外置固定盘筛选**：顶部 `#index-reindex-btn` 在有未保存草稿时高亮并先应用当前草稿；主快速添加按钮过滤 `is_external` USB/SD/MMC 固定盘，引导至外置卷卡片。
  - **`D:\` 排序权重与冷扫描可取消**：用户显式添加的非系统固定盘（如 `D:\`）及子目录提升为 `USER_AREA`（仍排除 `Program Files`/`Windows`/`$Recycle.Bin` 及未配置的 `C:\` 系统子目录），`NameIndex::refresh_scope` 同步刷新；新增 `lumen::scan_with_control` 支持 `WatchStop` 取消长耗时冷扫描。
- **一键安全卸载本地 AI 模型（#100 / #106，macOS & Windows 双端）**：
  - **macOS**：在设置页内置 Gemma 2 模型行（含残留/孤立运行时）新增「卸载」操作与破坏性确认弹窗（显示预估回收空间与依赖级联提示）；异步停止 helper 与语义/图像工作进程，经 `lstat` 校验归属并拒绝符号链接后清理托管目录，保留外部 `localOpenAI` 配置。
  - **Windows**：新增 `uninstall_gemma_assets`（校验重解析点/符号链接、清除只读位、锁定文件有界重试）、`EngineHandle::begin_gemma_uninstall()` + RAII 守卫与「已安装本地模型」卡片内联二次确认，保留外部 `local_openai` 配置；补齐全部 8 套语言包 17 个 `gemma.*` 词条。

## 0.13.0（build 85）

- **电池功耗治理、统一过滤策略（`scope_policy_v7`）与 Schema v6 存储/状态瘦身（macOS & Windows 双端）**：
  - 核心层新增 `PowerPolicy`（`AcFull` / `BatteryConserve` / `LowPowerOrHot`），为 `embed` / `image-index` 施加后台 E-core / EcoQoS 优先级并在电池模式下自动延后重型向量、图像与离线模型任务（支持单次强制覆盖与状态提示）。
  - 收口扫描/索引/诊断过滤策略至 `src/filter_policy.rs`（`scope_policy_v7`），统一 IM 缓存/临时/库目录保护（保留企业微信文档例外）、构建产物与超大源码文档限制（`MAX_CODE_DOCUMENT = 256 KiB`）。
  - Schema v6 将 `content_fts` 迁移为外置内容表消除双倍正文存储，通过触发器实现 O(1) 语义覆盖率查询，代码/日志/CSV/TSV 仅做词法索引，`image_embedding` 改用单次 `CROSS JOIN` 计数，`SearchSession::status` 按 4 分片缓存。
- **跨平台双击修饰键全局唤醒（#94，macOS & Windows 双端）**：
  - 共享 `crates/lumen-domain` 新增纯 Rust `DoubleTapState` 状态机（64B POD + `lumen_double_tap_*` 零分配 C FFI），内置 300ms 按压上限、350ms 间隔上限与 250ms 冷却；任意组合键或鼠标点击即时取消，不影响 `Ctrl+C`/`Ctrl+V`/`Ctrl+Click`。
  - macOS 支持双击 `Ctrl`/`Option`/`Shift`/`Cmd`，Windows 支持双击 `Ctrl`/`Alt`/`Shift`/`Win`（`WH_KEYBOARD_LL` 始终透传零卡键）；非双击模式零全局监听。
- **可选局域网 / 私有网络 HTTP 端点支持（#93，macOS & Windows 双端）**：
  - `crates/lumen-net` 新增 `LocalHttpPolicy`（默认 `LoopbackOnly` 零行为变化）；用户显式开启「允许局域网/私有网络 HTTP」后可连接 RFC 1918 私网 IPv4、IPv6 ULA（`fc00::/7`）与 `*.local` mDNS 本地 AI / 嵌入服务，仍强制拦截公网 HTTP、`0.0.0.0`、`169.254.0.0/16`、`fe80::/10`、userinfo 与重定向。
  - 双端设置页统一单一 opt-in 开关并贯通翻译/快答、Personal Agent、本地嵌入与 CLI `--allow-lan-http`；macOS `Info.plist` 补齐 `NSAllowsLocalNetworking`，Windows WinHTTP 对私网/`.local` 自动直连绕过系统代理。
- **Windows 并行多会话 Personal Agent（对齐 macOS 体验）**：
  - 支持独立会话并行运行与流式输出隔离、运行态与待审批角标及启动前失败状态清理。
- **跨平台剪贴板历史完整增强（#87 / PR #92 & PR #98，感谢社区贡献者 `@nonpool`）与双端多选稳定性加固**：
  - **无前缀直达与独立热键**：支持录制独立剪贴板全局快捷键（含反向冲突检测与回滚，禁用双击修饰键），呼出后搜索框为空可直接输入筛选，`图片`/`image` 精确筛选图片记录不混入同名文件。
  - **原生多选、行内编辑与合并**：支持 `Shift+↑↓` 连选、`⌘/Ctrl+点击` 跳选及顶部「多选」带序号点选；保留文本行内编辑（`⌘/Ctrl+↵` 保存、`Esc` 取消不关窗）与自定义分隔符「合并并复制」，右侧实时多选预览并隐藏单条操作按钮。
  - **图文混选富文本粘贴与连续粘贴并返回**：`⌘/Ctrl+↵` 粘贴后自动返回历史并保留筛选与选区；图文混选与纯多图走富文本（macOS RTFD/HTML/plain、Windows `CF_HTML`/plain，附 32 MiB 图片预算），Windows 不再泄漏内部图片文件路径；macOS 辅助功能权限缺失时保留选区并提示手动粘贴。
  - **删除确认与按「时间 × 类型」手动清理**：支持删除前二次确认弹窗（「下次不再提示」与设置开关同步）、行内二次确认（Windows 设置页），以及基于持久化 `last_pasted` 的年龄×类型清理（保留固定项、不删磁盘原文件）；并补齐 8 套语言包 23 个新增词条。
  - **GA 发布前多选加固**：修复 macOS 非激活面板下 SwiftUI 手势丢修饰键（改用原生 `ClipboardRowClickView`）、多选 0 勾选误高亮/误删/右侧预览塌陷、取消勾选剩 1 条归一化、多选后 `Esc` 优先清选区、取消删除确认保留多选，以及 Windows `Ctrl+点击` 取消勾选焦点漂移、徽章不刷预览、批量删除绕过确认框等缺陷，并补齐双端回归测试。

## 0.13.0-rc.1（build 84）

- **电池功耗治理、过滤策略统一与 Schema v6 存储/状态瘦身（macOS & Windows 双端）**：
  - **电池优先重任务节流与 E-core QoS**：核心层新增 `PowerPolicy`（`AcFull` / `BatteryConserve` / `LowPowerOrHot`），对 `embed` / `image-index` 入口施加后台 E-core 优先级并在电池模式下限流 `llama-server` 并发与拉长流式休眠；macOS 与 Windows 同步落地电池模式自动延后向量/图像/离线模型重任务（并提供单次强制覆盖与状态提示）、macOS `statusLane` 独立隔离与流式批间让出，以及 Windows 后台子进程 EcoQoS 对齐。
  - **统一过滤策略（`src/filter_policy.rs`）与 `scope_policy_v7`**：收口扫描/索引/诊断三端过滤逻辑，确立 Gate 1 不可绕过 IM 缓存/临时/库目录保护（保留企业微信文档例外）、Gate 2A 无条件构建产物目录与带工程标记的 `target`/`build`/`dist`/`out`/`obj`/`.next`/`.nuxt`/`CACHEDIR.TAG` 过滤，以及 Gate 2B 缓存/三方依赖/超大或压缩源码文档跳过（`MAX_CODE_DOCUMENT = 256 KiB`）。
  - **Schema v6 外置 `content_fts`、O(1) 覆盖率与分片状态缓存**：`content_fts` 迁移为外置内容表（`content='document'`）消除双倍正文存储并移除冗余 `semantic_pending` 索引；`semantic_vector_count` 接入触发器维护实现 O(1) 语义覆盖率查询，代码/日志/CSV/TSV 仅做词法索引并与语义向量解耦（`MAX_DOCUMENT_CHUNKS = 128`）；`image_embedding` 改为单次 `CROSS JOIN` 计数，`SearchSession::status` 按 4 分片缓存与按内存档位自适应只读 PRAGMA。
- **可选局域网 / 私有网络 HTTP 端点支持（#93，macOS & Windows 双端）**：
  - 在共享 `crates/lumen-net` 新增 `LocalHttpPolicy`（默认 `LoopbackOnly` 零行为变化），支持用户在设置页显式开启「允许局域网/私有网络 HTTP」后连接 RFC 1918 私网 IPv4、IPv6 ULA（`fc00::/7`）与合法 `*.local` mDNS 本地 AI / 嵌入服务；连接期校验全部解析 IP 均为回环或私网，仍强制拦截公网 HTTP、`0.0.0.0`、`169.254.0.0/16`、`fe80::/10`、userinfo 与重定向，同步清理 `src/agent/provider.rs` 400+ 行重复回环代码。
  - 双端设置页统一提供单一 opt-in 开关并贯通翻译/快答、Personal Agent、本地嵌入与 CLI `--allow-lan-http`；macOS `Info.plist` 补齐 `NSAllowsLocalNetworking` 与 `NSLocalNetworkUsageDescription`，Windows WinHTTP 对私网/`.local` 自动直连绕过系统代理且保存配置零阻塞 DNS。
- **跨平台双击修饰键全局唤起快捷键（#94，macOS & Windows 双端）**：
  - 在共享 `crates/lumen-domain` 新增唯一纯 Rust `DoubleTapState` 状态机（64 字节 `#[repr(C)]` POD + `lumen_double_tap_*` 零分配 C FFI），内置 300ms 按压上限、350ms 间隔上限、250ms 冷却与任意非目标键/鼠标事件即时取消机制（不干扰 `Ctrl+C`/`Ctrl+V`、`Ctrl+Click`）。
  - macOS（`双击 Ctrl/Option/Shift/Cmd` + 辅助功能权限内联提示）与 Windows（`双击 Ctrl/Alt/Shift/Win`，`WH_KEYBOARD_LL` 始终透传不吞键零卡键）设置页同步提供触发方式切换，非双击模式零全局钩子/事件监听；同步补齐 8 套语言包新增词条。
- **Windows 并行多会话 Agent 与跨平台剪贴板热键/编辑/合并（PR #92）**：
  - **Windows 并行多会话 Personal Agent**：支持独立会话并行运行与流式输出隔离、运行态角标及启动前失败状态清理，对齐 macOS 多会话体验。
  - **跨平台剪贴板全局热键与批量编辑**：双端新增独立剪贴板历史全局唤起热键（含反向冲突检测、拒收/回退恢复，并禁止绑定双击修饰键）、文本条目行内编辑、多选合并与批量删除。

## 0.12.1（build 83）

- **全量自定义面板快捷键、设置项实时搜索与方向键选区稳定性（PR #80）**：共享 `crates/lumen-domain` 快捷键注册表与冲突互换引擎、OS 原生冲突探测（macOS `CopySymbolicHotKeys`/`RegisterEventHotKey`、Windows `RegisterHotKey`）、双端设置侧栏实时搜索（支持中英/全拼/首字母）与 `?` 说明气泡、搜索结果方向键首尾循环与防跳转修复。
- **Windows WinHTTP 代理容错、双端 Prerelease 镜像兜底与 RDP 剪贴板零竞争加固（PR #81）**：清洗 `socks=` 代理与回环直连并在可重试连接错误（如 `0x80072EFD`）时自动降级直连（严守 TLS 校验证书红线）；双端 Prerelease 通道接入 ECDSA P-256 签名镜像兜底；Windows 120ms 剪贴板合并防抖与双端远程桌面宿主（`rdpclip.exe` / Microsoft Remote Desktop）跳过后台采集，并新增可复制错误横幅与回归集成测试。
- **macOS Universal 通用包（Apple Silicon `arm64` + Intel `x86_64`）支持（PR #83 / #84）**：发布包统一切换为 `Lumen-macos-universal.dmg` / `.zip`（macOS 14 Sonoma+，Apple Silicon 主力 + Intel `x86_64` CI 验证社区支持），补齐 `macos_x86_64` Gemma 2 CPU/Accelerate 校验清单、Vision OCR `.fast` 自动回退及并行 `verify-macos-intel` CI 门禁。
- **跨平台一键「导出脱敏诊断报告」（PR #85）**：共享 `crates/lumen-domain` 环形缓冲与自动脱敏引擎（剥离用户名、URL 账密、`Authorization` 头与密钥前缀，绝不包含搜索词、文件路径/正文与剪贴板记录），新增 `llama-server` 启动失败 4 KiB 脱敏 stderr 尾部采集及双端设置页「高级维护 → 导出脱敏诊断报告」入口。
- **跨平台文件名排除过滤规则（PR #86）**：支持在 macOS / Windows 设置页「文件名搜索范围 → 高级文件名排除」与 CLI 持久化排除指定目录名与扩展名，严格限定于扫描根目录下方评估并在全量扫描、实时监听、1 级软链接与单文件诊断链路统一生效。
- **English-first 8 语种文档、`SKILL.md` 与官网改版（PR #88）**：主 `README.md` 升级为 English-first 展示门面，提供 8 语种本地化 README、面向 AI Agent 一键安装的 `SKILL.md` 与新版官网（`site/`）。
- **可复现黑盒 macOS 启动器基准评测框架（PR #89）**：新增 `benchmarks/launcher-bench` 可复现黑盒评测工具链（固定语料、iCloud 占位保护检测、同步信号测量与报告渲染，不含任何未经实测的竞品数据）。

## 0.12.1-rc.4（build 82）

- **跨平台一键「导出脱敏诊断报告」高级功能（macOS & Windows 双端）**：
  - 在共享 `crates/lumen-domain` 新增唯一诊断报告脱敏与排版引擎（`diagnostics.rs` + `lumen_domain_format_diagnostics_json` FFI）：采用固定上限内存环形缓冲（200 条 / 64 KiB，零热路径开销、零后台落盘线程），所有字段自动脱敏剔除用户主目录用户名（`/Users/<user>`、`/private/Users/<user>`、`/home/<user>`、`C:\Users\<user>`）、URL 账密、`Authorization: Bearer/Basic`、常见密钥参数及 `sk-`/`ghp_`/`AIza`/`AKIA` 前缀，且绝不包含搜索词、文件路径/名称、正文摘录与剪贴板记录。
  - `src/gemma.rs` 新增有界 `4 KiB` 异步 stderr 尾部采集器：仅在 `llama-server` 启动失败时保存脱敏尾部并附加至报错摘要（健康就绪后清空），便于快速定位 Intel Mac（CPU + Accelerate）或 Windows（Vulkan/AVX2）离线模型启动故障。
  - macOS 与 Windows 设置页「状态与关于 → 高级维护」折叠区新增「导出脱敏诊断报告 / 导出日志…」入口（支持设置搜索 `导出日志` / `诊断报告` / `rizhi` / `diagnostics` 直达展开）：按需采集版本/构建号、运行架构与 Rosetta 2 译码状态、CPU 型号与指令集（AVX2/F16C/FMA 或 NEON）、内存档位、GPU/Vulkan 状态、权限与热键状态、索引与外接卷/NTFS 计数、Gemma/更新状态、Windows 本地 `lumen-win-panic.log` 末尾 `4 KiB`（读取前执行非重解析/非云占位校验）及近期低频错误事件，原子保存为可直接附于 GitHub Issue 的纯文本报告。

## 0.12.1-rc.3（build 81）

- **macOS Universal 通用包（Apple Silicon `arm64` + Intel `x86_64`）支持（#83）**：
  - `scripts/build-app.sh` 新增 `LUMEN_ARCH=arm64|x86_64|universal`（本地默认仍仅编译宿主单架构，零日常开发耗时增量）；`universal` 模式分别编译 `arm64` 与 `x86_64` 切片并通过 `lipo` 合并全部 4 个 Mach-O 可执行文件（`Lumen`、`lumen`、`LumenPdfExtractor`、`LumenImageOcrExtractor`）。
  - `scripts/package-release.sh`、`.github/workflows/release.yml`、`scripts/check-release-readiness.py` 与 `packaging/homebrew/Casks/lumen.rb` 统一切换为 `Lumen-macos-universal.dmg` / `Lumen-macos-universal.zip`（最低系统版本仍为 macOS 14 Sonoma+，Intel Mac 以 Best-effort 社区方式支持）；打包脚本强制校验 4 个可执行文件同时具备双架构切片，老版本 App 内原位自动更新无缝兼容，且 GA 发布时自动迁移 Homebrew Tap 模板移除 `depends_on arch: :arm64`。
  - `.github/workflows/ci.yml` 接入 Universal 构建/打包校验，并新增并行 `verify-macos-intel`（`macos-15-intel`）真实 Intel macOS CI 作业运行 Rust 单测、原生编译、无头烟雾与 Swift 属性测试。
- **Intel Mac 离线 EmbeddingGemma 2 与图像 OCR 兼容加固（#83）**：
  - `scripts/gemma-assets.json` 新增 `macos_x86_64` 校验清单，固定 `llama-b11457-bin-macos-x64.tar.gz` 及 11 个 CPU + Accelerate BLAS 运行时成员 SHA-256；`src/gemma.rs`、`app/GemmaAssetManager.swift` 与 `scripts/install-local-gemma.py` 按 CPU 架构自动选用对应运行时并在 Intel Mac 上以 `--gpu-layers 0`（CPU/Accelerate）运行（Apple Silicon 维持 Metal 加速零改动）。
  - `app/ExtractImageOcr.swift` 在 Vision `.accurate` 抛错（常见于无 ANE/独显的 Intel VM 或 Rosetta 2）时自动回退 `.fast` CPU 识别，确保图像 OCR 与 CI 回归稳定通过。

## 0.12.1-rc.2（build 80）

- **Windows WinHTTP 代理容错与双端 Prerelease 镜像兜底（PR #81）**：
  - `windows/src/winhttp.rs` 新增系统 IE 代理与环境变量代理（`HTTPS_PROXY` / `HTTP_PROXY` / `NO_PROXY`）清洗管线，自动剔除 WinHTTP 不兼容的 `socks=` 段（常见于 Clash / Mihomo / v2rayN），对 `127.0.0.1` / `localhost` / `::1` 强制直连不走代理，并在代理返回可重试连接错误（`0x80072EFD` / `0x80072EE7` / `0x80072EE2` / `0x80072F78` / `0x80072F92`，绝不绕过 `0x80072F8F` TLS 证书校验错误）时自动降级直连（`WINHTTP_ACCESS_TYPE_NO_PROXY`），保留全链路诊断上下文。
  - Windows 与 macOS `Prerelease` 更新通道对齐 `Stable` 兜底策略：直连 GitHub API 与 jsDelivr CDN 均不可达时，自动通过 ECDSA P-256 验签的 GitHub 镜像拉取 `update-feed/{windows,macos}-prerelease.json`（及 `.sig`），继续严格校验抗回滚 `seq` 与官方 GitHub Releases 域名；中文错误提示对 `0x80072EFD` 等连接码给出系统代理排查指引。
- **Mac ↔ Windows RDP 剪贴板共享零竞争加固与可复制错误横幅（PR #81）**：
  - Windows `WM_CLIPBOARDUPDATE` 改为 120ms 合并防抖定时器（`ClipboardUpdateCoalescer`），在 `t=0ms` 让位给 `rdpclip.exe` 无竞争同步；关闭剪贴板历史时仅执行无锁敏感格式检查（0 次 `OpenClipboard`）；开启剪贴板历史时合并为单次 `OpenClipboard`，并识别 `rdpclip.exe` / `CLIPBRDWNDCLASS` / `vmtoolsd.exe` / `spice-vdagent.exe` 等远程桥接宿主跳过后台 `GetClipboardData` 防止 RDP 延迟渲染死锁。
  - macOS `ClipboardManager` 同步新增远程桌面客户端（Windows App / Microsoft Remote Desktop / Screen Sharing）与 `com.apple.is-remote-clipboard` 后台采集防护。
  - Windows 设置页 `.alert-banner` 启用文本自由选中，并在软件更新错误横幅下新增「复制错误信息 / Copy Error」一键按钮（走原生 `UiToHost::CopyText` 写入剪贴板并弹 Toast）。
- **用户可感知回归集成测试补齐（PR #81）**：
  - 新增 Windows 原生真实 `TcpListener` WinHTTP `0x80072EFD` 死代理自动降级集成测试、Prerelease 镜像验签与未锁定域名拒收测试、RDP 剪贴板策略与防抖合并测试、真实解析 `settings.html` + `settings.js` 的 DOM 集成测试套件（`windows/ui/tests/settings-integration.test.mjs`）、Windows 启动器 Lane-2 异步重排与 `expected_id` 定位测试，以及 macOS RDP 防护与更新镜像对齐属性测试。

## 0.12.1-rc.1（build 79）

- **全量自定义面板快捷键与实时冲突探测（macOS & Windows 双端）**：
  - 在共享 `crates/lumen-domain` 新增跨平台快捷键注册表、解析器、校验器、冲突互换与差分存储引擎（`keybindings.rs` + `lumen_domain_keybindings_json` FFI），覆盖预览、动作菜单、复制文件名/路径、备选动作、管理员运行（Windows）、划词 AI 与上下文快捷动作等全部面板快捷键；基础导航与文本编辑保护键保持锁定防误操作。
  - 双端设置页「通用 → 启动与快捷键」支持在线录制、清空禁用、冲突一键「互换 / 覆盖」与单项/全部恢复默认，主面板底栏、右键菜单、空态提示与 macOS 菜单栏 `keyEquivalent` 实时同步；「开关独立悬浮预览」默认展示真实键帽 `␣`（`浏览态`），并保留额外绑定输入态快捷键能力。
  - 配置包导出/导入（`src/migrate.rs`）支持按 `macos` / `windows` 独立分桶同步自定义快捷键；设置页展开或改键时通过 OS 原生 API（macOS `CopySymbolicHotKeys` + `RegisterEventHotKey` 独占瞬时试探，Windows `RegisterHotKey` 瞬时试探，零热路径开销）实时标出系统快捷键冲突与外部全局热键占用。
- **设置项实时搜索与复杂设置 `?` 引导气泡（macOS & Windows 双端）**：
  - 在 `crates/lumen-domain` 沉淀唯一设置目录与双语帮助词典（`settings_catalog.rs` + `lumen_domain_settings_catalog_json` FFI），按平台自动隔离 macOS（权限）与 Windows（MFT / OCR / 资源管理器空格预览）专属设置项。
  - 双端设置侧边栏新增实时搜索框（`⌘F` / `Ctrl+F` 聚焦，`↑`/`↓`/`↵`/`Esc` 键盘直达），支持中文、英文、全拼、拼音首字母与命令别名多词组合检索（如 `kjj`、`cb`、`gemma 镜像`、`1password`、`mft`、`诊断`），命中后自动切换标签页、展开折叠区、滚动居中并闪烁 1.6s 琥珀高亮描边。
  - 在双端 14 处（macOS）/ 16 处（Windows）复杂设置标题旁内联新增零纵向增高的 `?` 说明图标，点击弹出暖编辑风说明气泡与操作提示；Windows 端新增静态零断链校验测试确保目录锚点与帮助词条 100% 双向闭合。
- **搜索结果方向键选择稳定性与首尾循环修复（macOS & Windows 双端）**：
  - 修复 macOS 在输入/改词或异步正文、语义、书签结果到达时因保留旧 `selectedID` 导致选中项随条目沉底跳到下方甚至在末行卡死的问题：引入显式用户固定态（`selectionPinnedByUser`）与顶部滚动复位，未主动操作方向键前永远稳稳锚定第 1 条。
  - 双端搜索结果列表（及 macOS 剪贴板、窗口布局、命令速览与上下文动作菜单）单步 `↑`/`↓` 统一支持首尾循环：第 1 条按 `↑` 直接跳至最底下从底向上选，末条按 `↓` 回到第 1 条；`PageUp` / `PageDown` / `Home` / `End` 保持边界截断。

## 0.12.0（build 78 · 正式版）

- **用户信任、隐私边界与安全审批全面对齐（PR #65 / #66 / #67）**：
  - **Windows 剪贴板历史默认关闭 + 60s 临时取用解耦 + 后台异步落盘**：对齐 macOS 与文档承诺，新装与缺字段配置默认关闭剪贴板历史落盘；60s 内存临时快速取用独立于持久化历史；存量 `v0.11.0` 用户升级后保留已有 `clipboard-history.json` 不删、暂缓新采集并弹出一次性非阻塞迁移横幅；落盘移至后台合并写线程（`ClipboardAsyncWriter`），消除 `WM_CLIPBOARDUPDATE` 主界面线程阻塞。
  - **Windows 使用频率（Frecency）全量 SHA-256 不可逆哈希**：统一路径与条目键派生，启动自动一次性迁移清理旧明文 `frecency.json`。
  - **搜索框快答（`LauncherQuick`）首次改文件/跑命令必先审批**：Rust 策略层新增 `SessionApprovalState::for_run(mode, policy)`，凡从搜索框快答发起的写操作/命令一律升窗停在 Diff 审批卡片等待确认；同步修复 Windows 低电量切换丢队列更新与 `LocalOpenAI` 批内中止。
- **共享纯 Rust 搜索结果融合与 Windows 查询/回车一致性（PR #63 / #64 / #68 / #69）**：
  - **唯一纯 Rust 词法与 RRF 融合引擎**：在 `crates/lumen-domain` 统一 CLI、macOS（进程内 FFI）与 Windows 排序语义，按「强文件名/拼音 → 正文命中 → 弱路径补位」分层去重并合并摘要/PDF 页码，根治名称结果挤掉唯一正文命中的问题。
  - **Windows 全链路 `query_gen` / `results_gen` / `expected_id` 校验**：杜绝旧查询回包覆盖新输入或中文 IME 组字、迟到正文合并保持稳定选中项、回车/右键/拖拽防重排误开其他文件；同步修复 Windows 末次保存索引收敛与双盘按卷 USN v2 恢复，收敛 53 个 Swift 源码至 `scripts/swift-sources.txt` 并引入 15 项 `node --test` 前端时序行为测试。
- **高频中文短词、最近文件与唤醒/渲染提速（PR #71 / #72 / #73）**：
  - **零重建中文 2 字 Bigram 加速与慢查询即时打断**：增量兼容 `content_cjk_bigram` 辅助倒排索引（已有用户无需删库重建），受控基准下 2 字中文正文检索提速 395×–3,399× 且零漏召回；新增 `sqlite3_progress_handler` + 无锁 `lumen_session_interrupt` FFI 即时打断旧慢查询，Windows 正文阈值对齐至 `>= 2` 字符。
  - **最近文件 O(1) 缓存与无阻塞唤醒瘦身**：`NameIndex` 增量维护本地可用最近文件缓存（排除云端占位），macOS 接入专用 `nameLane`；Windows `show_panel()` 剥离前景探针至异步 `ShowProbeJob`、移除重复 `ResizePanel` IPC、延后内存目标调整并以 `Arc` 零拷贝共享只读状态；macOS `AgentMarkdownView` 引入 4 条 MRU 流式缓存与 33ms 布局合并节流。
- **双端交互诊断、PDF 页码摘要优先、实时多语言与发布安全加固（PR #74 / #75 / #76）**：
  - **清晰诊断、父目录消歧与实时 i18n**：Windows 首次引导单状态展示并直达聚焦热键录制按钮（`#hotkey-record-btn`）；双端以结构化搜索诊断（零额外 SQLite 查询）替代静默吞错；双端重名文件自动展示最短区分父路径（tooltip 保留全路径），Windows 透传并优先渲染 PDF `[第 N 页 · ]` 正文片段；macOS 通用设置权限排障卡片默认折叠降噪，新增独立 `LumenLocaleState` 实现切换语言时含已打开 AI 窗口在内的全局实时刷新。
  - **发布安全 fail-fast 与工程治理收敛**：`release.yml` 缺省签名密钥强制阻断、`publish` 启用串行锁、`update-feed` 线性提交禁止强推，`check-release-readiness.py` 补齐四端 ECDSA P-256 公钥一致性校验与 `--post-release` 实弹验签；对齐 `AGENTS.md`、架构文档、基准协议与三级验收口径。

## 0.12.0-rc.2（build 77）

- **高频搜索、最近文件与唤醒渲染性能优化（Phase 3，PR #71 / #72 / #73）**：
  - **最近文件 O(1) 缓存与无阻塞唤醒（PR #71）**：在 `NameIndex` 上增量维护最近文件前排缓存并统一过滤不可用云端占位（`PROVIDER`），百万级文件基准测试下最近文件查询显著提速；macOS 名称检索接入专用 `nameLane` 路由；Windows `show_panel()` 彻底剥离前景上下文探针至异步 `ShowProbeJob`，并修复本地回环测试服务器 Winsock2 非阻塞继承问题。
  - **中文双字零重建 Bigram 加速与慢查询即时打断（PR #72）**：新增可增量兼容的 `content_cjk_bigram` 辅助倒排索引（已有用户无需删库重建），实测 2 字中文正文搜索提速 395×–3,399× 且零漏召回；引入 `sqlite3_progress_handler` 与无锁 `lumen_session_interrupt` FFI，新按键即刻中断上一条未完成正文查询；Windows 正文检索阈值对齐至 `>= 2` 字符。
  - **Windows 唤醒减负、macOS 流式 Markdown 降噪与基准口径对齐（PR #73）**：移除 Windows 唤醒重复 `ResizePanel` IPC，将 `set_normal_memory_target` 延后至亮窗后并将 `HostCore` 只读状态切换为 `Arc` 零拷贝共享；macOS `AgentMarkdownView` 引入 4 条 MRU 流式缓存与 33ms 布局合并节流；`docs/BENCHMARK.md` 与双语 README 严格区分合成基准、引擎测量与桌面端到端指标。
- **发布安全加固、双端交互诊断、实时多语言与工程治理收敛（Phase 4，PR #74 / #75 / #76）**：
  - **更新签名 fail-fast、发布并发锁与密码学验收（PR #74）**：`release.yml` 缺省 `LUMEN_UPDATE_SIGNING_KEY_PEM` 时立即失败阻断（仅 `workflow_dispatch` 显式勾选 `allow_unsigned_update_feed` 例外）；`publish` 作业启用串行并发锁；`update-feed` 改为父提交线性追加并禁止强推；`check-release-readiness.py` 新增四端 ECDSA P-256 公钥一致性校验、`--post-release` 线上 `.sig` 实弹验签与 `--self-test`。
  - **引导清晰度、结构化诊断、PDF 摘要优先、同名目录消歧与 macOS 实时 i18n（PR #76）**：Windows 首次引导统一单一状态并支持直达聚焦热键录制按钮（`#hotkey-record-btn`）；双端以结构化诊断（复用缓存状态，零额外 SQLite 查询）替代静默吞错；双端同名文件自动展示最短区分父路径（tooltip 保留全路径），Windows 透传并优先渲染 PDF `[第 N 页 · ]` 正文片段；macOS 通用设置权限卡片默认折叠降噪；macOS 新增独立 `LumenLocaleState`，切换语言时包含已打开 AI 助手窗口在内的全部界面实时刷新且零主搜索热路径订阅税。
  - **治理文档与三级验收口径对齐（PR #75）**：对齐 `AGENTS.md`、`CONTRIBUTING.md`、PR 模板与架构四问，明确区分「CI 通过 / 自动化行为测试 / 目标系统真机实测」三级口径，更新 `docs/ARCHITECTURE.md`、`docs/PRODUCT.md`、`docs/plan/PARITY_MATRIX.md` 与 `wiki/zh-Preview-and-QuickLook.md`。

## 0.12.0-rc.1（build 76）

- **用户信任与隐私边界对齐（Phase 1，PR #65 / #66 / #67）**：
  - **Windows 剪贴板历史默认关闭 + 60s 临时取用解耦 + 后台异步落盘（PR #65）**：对齐 macOS 与文档承诺，新装及缺字段配置默认关闭剪贴板历史落盘；60s 内存临时快速取用解耦至 `selection_enabled`（默认关闭历史时仍可用，绝不落盘）；旧版 `v0.11.0` 自动写入 `"clipboard_enabled": true` 的存量用户升级后保留已有 `clipboard-history.json` 不删、先暂停新采集，并弹出一次性非阻塞横幅让用户自选「保持开启 / 关闭并清空 / 忽略」；历史落盘移至后台合并写线程（`ClipboardAsyncWriter`），消除 `WM_CLIPBOARDUPDATE` 主界面线程 `sync_all()` 阻塞。
  - **Windows 使用频率（Frecency）全量不可逆哈希（PR #66）**：复用 `lumen-domain` SHA-256，所有路径与条目（含文件、`app:lnk:`、`script:`、书签 URL）统一存为 `file:<64hex>` / `id:<64hex>`；启动加载自动一次性迁移并重写清理旧明文 `frecency.json`，对齐回车与右键菜单的键派生。
  - **搜索框快答（`LauncherQuick`）首次改文件必先审批（PR #67）**：Rust 策略层新增 `SessionApprovalState::for_run(mode, policy)`，凡从搜索框快答发起的任务，即使全局默认 `AutoSafe` 或 `AutoAll`，首次涉及 L1 改文件或 L2 命令一律升窗并停在 Diff 审批卡片等待人工确认（拒绝后文件零改动）；独立打开的 AI 工作区（`WorkspaceAgent`）继续保留既有 `AutoSafe` 体验；同步补齐英文文案与 `windows/src/engine.rs` 低电量切换不丢排队正文更新及 `LocalOpenAI` 低电量批内中止。
- **搜索结果融合统一与 Windows 查询/回车一致性（Phase 2，PR #68 / #69）**：
  - **共享纯 Rust 结果融合（PR #68）**：在 `crates/lumen-domain` 沉淀唯一 `fuse_lexical_lanes` 与 `fuse_rrf_keys`，统一 CLI/`serve`、Windows 后台合并与 macOS（经进程内 FFI 合并主搜索与静默刷新两套重复逻辑）的排序语义——按「强文件名/拼音 → 正文命中 → 弱路径补位」分层去重并合并同文件摘要/PDF 页码，彻底解决“目录名匹配挤掉唯一正文命中”问题；弱路径命中不再虚增计数压制语义召回。
  - **Windows 全链路查询代次与回车目标校验（PR #69）**：移除脆弱的 `pendingQueries` 字符串猜测，打通 `WebView2 <-> HostCore` 单调 `query_gen` / `results_gen` / `force_query_sync`，杜绝旧回包或后台空态覆盖新输入与中文输入法组字；迟到正文合并按稳定 `row.id` 保持方向键选中项；回车/右键/拖拽携带 `expected_id` 与 `results_gen`，列表重排自动重定位、目标失效安全忽略，杜绝误开其他文件。
- **Windows 索引可靠性与工程测试门禁加固（PR #63 / #64）**：
  - **Windows 末次保存必收敛 + 双盘按卷 USN v2 恢复 + WinGet 清理（PR #63）**：内容/向量/图像管道调度与节流 UI 状态刷新解耦，冷却期合并尾随补跑（空闲 0 线程）；NTFS USN 日志按卷持久化（`watch_win_usn_v2`，免全库重建平滑升级），单卷失效不再拖累健康卷全扫；移除被占用的 `Lumen.Lumen` WinGet 清单。
  - **统一 Swift 源码清单与真实前端行为测试（PR #64）**：53 个共享 `app/*.swift` 模块收敛至 `scripts/swift-sources.txt`，恢复 `scripts/run-swift-properties.sh` 接入 CI 并顺手修复 `MarkdownMediaPrepass` 一处 `O(N²)` 预览卡顿回归；新增零依赖 `node --test` Windows UI 行为测试套件；修复 CI 重命名漏检与多脚本 `sh -n` 漏检。

## 0.11.0（build 75 · 正式版）

- **Windows 新增单键 `Win` / `RWin` 全局唤醒快捷键（对齐 Raycast 习惯，PR #59）**：
  - 设置页「全局呼出快捷键」支持直接录制左 `Win`（`VK_LWIN`）或右 `RWin`（`VK_RWIN`）单键唤醒；默认组合键继续沿用 Win32 `RegisterHotKey` 零钩子开销，仅单键模式启用轻量 `WH_KEYBOARD_LL` 三态状态机，干净短按松开瞬间原子注入 `0xE8` + `Win UP` 屏蔽开始菜单（遇提权窗口 UIPI 拦截自动回退放行物理 `Win UP`，绝不卡键），100% 保留 `Win+E` / `Win+D` / `Win+L` / `Win+V` / `Win+Shift+S` / `Win+Tab` / `Win+方向键` 等全部系统组合键。
  - 录制期间自动暂挂旧热键并临时启用 `WinTapRecorderGuard`，单按 `Win` 录制不闪弹开始菜单；修复前端 `modifiers == 0` 显示回退 `Alt+` 的历史问题。
- **双端 `<5ms` 零阻塞热键瞬开、防回滚验签闭环与 O(1) 流式 Markdown 渲染（PR #57）**：
  - **热键瞬开**：macOS `showSearch()` 与 Windows `show_panel()` 仅快照前台应用即 `<1ms` 亮窗聚焦，将 AX/UIA 选区、Finder/Explorer 与文件弹窗探测迁入串行后台队列渐进点亮，移除被动开窗 `90ms` / `140ms` 阻塞等待。
  - **防降级回滚更新闭环**：双端接通共享 `lumen-domain` 签名信封校验，严禁 `.sig` 缺失/失败吞错放行并按通道持久化单调 `highest_seen_seq`。
  - **渲染与桌面专项提速**：双端落地 O(1) 块级冻结流式 Markdown（含未换行残行防碎裂保护）；macOS 接通二进制 FFI 搜索/最近列表、两段式 `trimIdle -> close`、统一 `lumen_preview_*` 净删 1,340+ 行冗余代码并补齐 1Password 剪贴板过滤与 `AgentBridge` 并发护栏；Windows 新增 `ICoreWebView2Deferral` 后台常驻 MTA 异步 PDF 光栅化 + `PdfDocument` LRU 缓存、零拷贝媒体 Range、轻量 `ResultsUpdate` IPC、按需流式剪贴板缩略图、审批自动唤醒隐藏/最小化 AI 窗口与退出显式 COM 清理。
- **核心引擎 `mmap` 零拷贝冷启、满血 `CoarseIvf` ANN 与跨端底层加固（PR #57）**：
  - 新增 `0o600` 8 字节对齐只读 `mmap` 平面缓存（`<db>-names.soa`，CRC32 + `scope_hash` 校验 + 内存 `item_delta` 叠加 + 运行期 Scope `NOISE` 热刷新），显著压缩百万文件冷启耗时。
  - 正式激活 `CoarseIvf` 两阶段粗召回 + 常驻 `VectorPool`（`<32k` 单线程 SIMD），`rag_retrieve` 直接复用持久化向量 Sidecar 消除全表读 BLOB 与现场 k-means；Windows 内容批处理 Worker 补齐 `ThreadedPipeTransport` 真实超时与 `WinJobObject`，修复 `src/ffi.rs` 并发锁与 `fsevents.rs` 静态属性误释放。
- **Personal Agent 2.0 安全边界封堵、多轮修复与 MCP/多文件提速（PR #57）**：
  - L0 只读命令改为 `Command::new(bin).args(argv)` 无解释器直调（Windows 禁止 PowerShell 降级 L0；Unix 移除 `awk` 并封堵 `=(...)`、`sysctl -w`/`=`、`sort -o`、双参 `uniq`、通配符/变量及粘连短参绕过）；`validate_write_path` 与 `restore_backup` 补齐祖先链软链接/重解析点/`SF_DATALESS` + `canonicalize` 复核。
  - MCP Stdio 补齐 2 MiB 读前硬上限、`-pgid` `SIGKILL` 孙进程清扫与 5 分钟 TTL 持久连接池；修复多轮 `context_json` 还原、Compaction 严格角色交替/摘要继承/真实 DB `seq` 游标与扫描 PDF 表名，多选 `1..=5` 个已索引本地文件 `<5ms` 预装配直出首轮流式回答。
- **CI 与双端发布流水线提速**：
  - CI 引入按变更路径精准分流（文档/官网/Wiki/包管理器清单 PR 免重编双端二进制，约 ~20 秒通过）与 PR 侧 Swift `-Onone` 编译提速；Release 流水线基于 Git 树哈希校验复用已通过 CI 的测试结果并增加 Windows Release 依赖缓存预热，大幅缩短每次发版等待时间。

## 0.11.0-rc.2（build 74）

- **Windows 新增单键 `Win` / `RWin` 全局唤醒快捷键（PR #59）**：
  - 支持在设置页「全局呼出快捷键」直接录制左 `Win`（`VK_LWIN`）或右 `RWin`（`VK_RWIN`）作为单键唤醒快捷键（对齐 Raycast for Windows 习惯），无需搭配修饰键。
  - 默认组合键继续沿用 Win32 `RegisterHotKey` 零钩子开销；配置为单键 `Win` / `RWin` 时自动启用轻量 `WH_KEYBOARD_LL` 三态状态机，仅在干净短按单敲（`<= 800ms` 且未按其他键或鼠标）松开瞬间原子注入未分配掩码键 `0xE8` + `Win UP` 屏蔽开始菜单并唤醒 Lumen（遇管理员提权窗口 UIPI 拦截自动回退放行物理 `Win UP`，绝不卡键），100% 保留 `Win+E`、`Win+D`、`Win+L`、`Win+V`、`Win+Shift+S`、`Win+Tab`、`Win+方向键` 等全部系统组合键。
  - 录制期间主机自动暂挂旧热键并临时启用 `WinTapRecorderGuard`，单按 `Win` 录制不闪弹开始菜单；关闭设置窗、失焦或按 `Esc` 自动退出录制并恢复热键；修复前端 `modifiers == 0` 快捷键显示回退 `Alt+` 的历史问题。

## 0.11.0-rc.1（build 73）

- **Personal Agent 2.0 安全边界全面封堵、多轮体验修复与 MCP/多文件提速（PR #57）**：
  - **L0 免审 Shell 去解释器直调与绕过封堵**：安全单段只读命令（`git`、`rg`、`ls`、`stat`、`wc`、`cat` 等）改为由 Rust `Command::new(bin).args(argv)` 直接执行，不经 PowerShell / zsh 解释器；Windows 禁止 PowerShell 命令降级为 L0；Unix 移出 `awk`、拦截 `=(...)`、`sysctl -w`/`=`、`sort -o`、双位置参数 `uniq`、非单引号通配符/变量及粘连短选项 `-f<敏感路径>`。
  - **父目录软链接逃逸封堵与备份恢复护栏**：`validate_write_path` 自根向叶逐级检查所有祖先 `symlink_metadata` / Windows Reparse Point / `SF_DATALESS` 并 `canonicalize` 二次复核；`restore_backup` RPC 统一按会话 `workspace_dir` 调 `resolve_tool_path` 与 `validate_write_path`。
  - **MCP 防 OOM、彻底清扫孙进程与持久连接池**：Stdio reader 改用 `take(2 MiB + 1).read_until` 在分配前硬拦截超长帧；Unix `terminate_process_tree` 兜底向 `-pgid` 补发 `SIGKILL`；`AgentRuntime` 内置 5 分钟 TTL `StdioMcpPool` 持久连接池与 `tools/list` 缓存。
  - **多轮上下文、Compaction 与多文件首包提速**：多轮追问完整还原首轮 `selected_text`/`selected_files`/`grounded_context`；修复 Compaction `user`/`assistant` 角色交替、上代摘要继承与真实 DB `seq` 游标；新增按 `session_id` 并发互斥守卫；修正扫描版 PDF `pdf_page` SQL 表名；多选 `1..=5` 个已索引常驻文件时 `<5ms` 预装配带页码锚点摘录直出首轮流式回答。
- **核心引擎 `mmap` 零拷贝冷启、满血 `CoarseIvf` ANN 与跨端底层加固**：
  - **只读 `mmap` 平面缓存（`<db>-names.soa`）**：全量扫描/压缩后原子落盘 `0o600` 8 字节对齐平面缓存（CRC32 + `scope_hash` 校验），冷启直接只读映射并叠加内存 `item_delta` 增量层，支持运行期 Scope 变更免重启刷新 `NOISE` 降权位。
  - **激活 `CoarseIvf` 两阶段 ANN 与共享向量 Sidecar**：`semantic.rs` / `image_search.rs` 启用 `matrix.shortlist()` 粗召回 + 精确重排与常驻 `VectorPool`（`<32k` 单线程 SIMD）；`rag_retrieve` 直接复用持久化向量 Sidecar，彻底消除查询期全表读 BLOB 与现场 k-means。
  - **跨端稳定性与 FFI 安全**：Windows 内容提取批处理 Worker 新增 `ThreadedPipeTransport` 真实生效超时防管道死锁与 `WinJobObject`；`src/ffi.rs` 补齐 `LumenSessionHandle`/`LumenSemanticHandle` 并发锁与 `limit` clamp；移除 `fsevents.rs` 误调静态队列属性 `dispatch_release`。
- **双端 `<5ms` 热键瞬开、防回滚验签闭环与 O(1) 流式 Markdown 渲染**：
  - **双端热键零阻塞秒开**：macOS `showSearch()` 与 Windows `show_panel()` 均仅快照前台应用后 `<1ms` 立即亮窗聚焦，将 AX/UIA 选区、Finder/Explorer 与文件对话框探测移入串行后台队列渐进点亮；取消被动开窗阶段的 `90ms`/`140ms` 死睡与强行唤醒，改为显式划词动作按需深唤醒。
  - **双端更新防回滚验签闭环**：macOS 社区版禁绝 `.sig` 缺失/失败吞错放行原地安装并接通 `lumen_domain_update_verify_json`；Windows 接通 `evaluate_signed_envelope` 并封堵生产无签名 `feed_override`；双端按通道持久化单调 `highest_seen_seq` 防降级重放。
  - **macOS 专项**：接通 `lumen_session_search_bin` / `recent_bin` 二进制 FFI 与两段式 `trimIdle -> close`；收敛 Markdown/HTML 预览至共享 `lumen_preview_*` 净删 1,340+ 行冗余 Swift；`ClipboardManager` 落盘过滤补齐 1Password 与 `storeQueue` 串行读缩略图；`AgentBridge` 补齐 `NSCondition` 在途调用计数锁；落地 O(1) 块级冻结流式 Markdown（含未换行残行防碎裂保护）。
  - **Windows 专项**：活跃 Agent run 跳过 `TrySuspend` 且审批自动唤醒隐藏/最小化 AI 窗口；退出显式销毁子窗口与 `pdf_deferral` TLS COM 句柄；PDF 翻页启用 `ICoreWebView2Deferral` 后台常驻 MTA 异步光栅化 + `PdfDocument` LRU 缓存与零拷贝媒体 Range；按键搜索热路径切换轻量 `ResultsUpdate` IPC，剪贴板截图改按需流式读取，双 JS 落地 O(1) 块级冻结流式 Markdown（含未换行残行防碎裂保护）。

## 0.10.0（build 72 · 正式版）

- **内置跨平台 Personal Agent 2.0（`ai` 统一入口 + 独立驻留 AI 窗口 + 纯 Rust MCP 桥接）**：
  - 原 `qa` 升级为统一入口 **`ai`**（完整兼容 `qa`、`问` 与 `?`）：只读问答留在悬浮搜索框极速流式作答（原生块级语法高亮 Markdown 与表格排版），按 **`⌘↩` / `Ctrl+Enter`** 或点击「AI 窗口」无损转入持久化会话；触发改文件或 Shell 命令时自动升窗审批。
  - **独立 AI 助手窗口（macOS 原生 SwiftUI + Windows 离线 WebView2，8 语言同步）**：内置「会话（独立私有 `agent.db` + FTS5 全文检索）/ 记忆（可编辑 `MEMORY.md`）/ 技能（Portable `SKILL.md` 与一键导出脚本）」三栏管理，支持窗口内切换服务商/模型与 5 档思考等级，折叠展示「思考与执行过程」。
  - **分级权限与内核级安全护栏**：智能放行 / 全部自动 / 每次确认三档策略，严格按风险级别隔离 `AllowSession`（L1 放行绝不跳过 L2 Shell），拦截 `git -c`/`--ext-diff`、`rg --pre`、`sed` `e`/`w` 绕过，修改文件自动备份与一键还原，`sudo`/UAC 透明终端交接；支持 Anthropic/OpenAI Prompt Caching、连续 L0 工具并发、本地图片与扫描 PDF 读取、多 hunk 原子 `edit_file`、`256 KiB` 滚动压缩检查点以及零重依赖 **Stdio/HTTP MCP 客户端桥**。
- **百万级增量热索引、容错检索、两阶段量化 ANN 向量与混合 RRF**：
  - `NameIndex` 引入 SQLite `item_delta` 增量日志与墓碑/尾区原地补丁，文件增删改在 **`0.13–0.29 ms`** 内即时生效且 **`disk_fallbacks == 0`**；新增常驻 `SearchPool`、驼峰/下划线缩写直达（`nf` 命中 `NameFast.rs`）与 Myers 1 字符拼写容错（`docment` 命中 `document.pdf`）。
  - 新增 `QuantizedMatrix`（1-bit 符号 + `i8` + NEON `sdot`/AVX2 + IVF 粗分区，768d 仅 **`872 B/条`**，较 `f16` 省 **43.2%** 内存、Top-10 召回 `>= 98%`）与 `0o600` 原子 Sidecar 热启动；主搜索与本地 RAG 升级为 **FTS5 + 语义向量混合 RRF 融合**；macOS `ExtractPdf`/`ExtractImageOcr` 升级常驻 `--batch` 长连接 Worker 池。
- **双端审美、微动效、多选 AI、划词与权限体验全面拉齐（严守既有品牌与折纸鹿标识）**：
  - **统一交互与微动效**：双端统一 `LumenTheme`/`LumenMotion` 与 `tokens.css` 缓动体系（全门控 Reduce Motion）；新增热键空态上下文快捷动作栏（`⌘1`–`⌘4` / `Ctrl+1`–`Ctrl+4` 覆盖文本与访达/资源管理器多文件）、搜索结果多选文件/文件夹直通 AI（`⇧↓` / `Shift+↑↓` / `Ctrl+点击` / `Shift+点击` / `Ctrl+Space` → `⇧⌘A` / `Ctrl+Shift+A`）、自然语言问句尾部 AI 推荐与全新安装 3 步紧凑首启轻引导。
  - **macOS 升级**：`960pt` `40/60` 无缝玻璃预览、通用设置顶部常驻「系统权限」状态卡片（辅助功能与完全磁盘访问一键直达 + 返回前台自动刷新）、Electron/Antigravity 深度划词唤醒修复、`Page Down` 长回答滚动修复及 `setup-local-signing.sh` 自动将本地证书写入钥匙串 `codeSign` 信任链杜绝升级掉权限。
  - **Windows 升级**：单一 `SharedWebViewEnvironment` + `--background` 延迟创建 + 5s 空闲 `TrySuspend` 低内存运行、AI 窗口原装折纸鹿窗口图标与 8 语词典修复、Win11 Acrylic/Mica 透明表面、Chromium/Electron 嵌套 `<webview>` UIA 多文档深度划词与真窗口虚拟列表。
- **跨端共享 Rust 架构收敛与国内免代理回退 ECDSA P-256 签名更新**：
  - 统一根 Workspace 并拆出 `lumen-domain`、`lumen-net`、`lumen-preview` 共享核心，新增零拷贝 `#[repr(C)]` 二进制 FFI 热路径（实测提速 **2.51×**）。
  - 双端升级直连 GitHub + 多线签名镜像自动回退更新链路（macOS `CryptoKit.P256` / Windows Win32 CNG `BCryptVerifySignature` + SHA-256 强制验签），国内免代理也能稳定一键升级。

## 0.10.0-rc.4（build 71）

- **Windows 端实机体验修复（PR #54）**：
  - **修复 AI 助手窗口图标与空白页原始键名**：`windows/src/agent_window.rs` 切换 `WNDCLASSEXW` 并调用 `load_embedded_app_icon` 设置大/小图标及 `WM_SETICON`（退出自动释放），并在侧边栏与欢迎页头部展示 Lumen 折纸鹿图标；修复 `windows/ui/agent.js` 中 `tKey()` 误调 `LumenI18n.t()` 导致中文下露出 `agent.welcome_title` / `agent.no_sessions` / `agent.suggest_*` 原始键名的问题，并新增静态回归断言。
  - **完善鼠标与快捷键多选体验**：新增搜索结果行 **`Ctrl+点击`**（逐个切换多选）与 **`Shift+点击`**（区间连续多选），防止按住修饰键或点击勾选框误触发拖拽/双击打开；放开本地文件夹与文件统一多选（严守云占位文件零拉取），将勾选框升级为高对比圆形样式并在多选模式下全行常驻显示；修复 `Shift+↑↓` 乐观选中更新以支持快速连续按键，并新增 **`Ctrl+Space`** 原地切换勾选快捷键。

## 0.10.0-rc.3（build 70）

- **双端交互体验、动效质感与 Electron/WebView 划词全面对齐**：
  - **Windows 端 5 项体验对齐 macOS**：
    - 补齐热键空态上下文快捷动作栏（选中文本时 `Ctrl+1` 翻译 / `Ctrl+2` 问 AI / `Ctrl+3` 总结要点 / `Ctrl+4` 存为短语；资源管理器选中文件时 `Ctrl+1` 用这些文件问 AI / `Ctrl+2` 总结这些文件）。
    - 新增文件搜索多选直通 AI 窗口（行复选框或 `Shift+↑↓` 连续勾选，`Ctrl+Shift+A` 或操作栏一键带入多文件 `@filename` 草稿与上下文附件）与自然语言问句尾部 AI 推荐行（`ai:nl-suggest`）。
    - 新增全新安装 3 步紧凑首启引导（快捷键检查 → 文档/桌面全文索引勾选 → 本地 AI 一键预设，老用户升级静默跳过）。
    - 全面绑定 `tokens.css` 统一微动效曲线（`--lumen-motion-fast` / `--lumen-motion-panel` / `--lumen-ease-spring`，含 `prefers-reduced-motion` 自动归零门控）至搜索行、预览分栏、AI 卡片、快捷胶囊与 Agent 窗口，并兼容 Win11 Acrylic/Mica 透明表面。
    - 强化 Chromium / Electron / Antigravity UIA 选区深度采集：祖先回溯上限提升至 `64` 跳，并由单文档 `FindFirst` 升级为遍历嵌套 `<webview>`/`<iframe>` 的 `FindAll`（上限 16 个文档，严守密码框零泄漏红线）。
  - **macOS 端划词、权限中心与签名体验修复**：
    - 增强 Electron / Antigravity Desktop 辅助功能划词采集：同时唤醒 `AXManualAccessibility` 与 `AXEnhancedUserInterface`，新增 `AXUIElementCreateSystemWide()` 跨 helper/OOPIF 回退并将窗口 BFS 深度/节点上限提升至 `18 / 320`（跳过叶节点直达嵌套 `AXWebArea`）。
    - 设置页「通用」顶部常驻「系统权限」状态卡片（实时检测辅助功能与完全磁盘访问权限、一键跳转授权并支持返回前台自动刷新，保留社区签名升级重新授权提示）；修复暖色调侧栏背景、悬浮 QA 回答 `Page Down` 滚动及 `setup-local-signing.sh` 自动将本地自签证书写入用户钥匙串 `codeSign` 信任链以杜绝重装掉权限。

## 0.10.0-rc.2（build 69）

- **百万级增量热索引、容错模糊/驼峰缩写与常驻线程池（`NameIndex` 全链路提速）**：
  - 新增 SQLite `item_delta` 增量日志与内存墓碑位图/尾区追加结构：单文件及批量文件变动在 **`0.13–0.29 ms`** 内原地增量补丁生效且 **`disk_fallbacks == 0`**，彻底消除后台写盘触发 1.2s 回落磁盘查询与全表重载的尾部卡顿，仅当墓碑占比 >15% 时后台静默压缩；同步开启有界 `PRAGMA mmap_size = 64 MiB` 与跨父目录全局突发合并 `BurstCoalescer`。
  - 内存检索引入常驻 `SearchPool` 线程池（消除每键动态起线程），新增 64 位词边界位图、驼峰/下划线缩写直达（如 `nf` 命中 `NameFast.rs`）与 Myers 位并行 1 字符拼写容错（如 `docment` 命中 `document.pdf`），严格排在精确/前缀/拼音命中之下。
- **两阶段量化 ANN 向量引擎、混合 BM25/Dense RRF 与常驻 PDF/OCR 加速**：
  - 新增 `QuantizedMatrix`（1-bit 符号签名 + 对称 `i8` + NEON `sdot`/AVX2 + 粗粒度 IVF 分区，768d 仅 **`872 B/条`**，较 `f16` 省 **43.2%** 内存、Top-10 召回 `>= 98%`），支持单调 `append_rows` 增量追加与私有 `0o600` 原子 Sidecar 热启动，同等内存档位语义容量提升约 `1.76×–3.5×`。
  - `Mode::All` 主搜索与 `rag::retrieve` 全面升级为 **FTS5 + 语义向量混合 RRF 融合**（精确文件名保持首位），修复摘录偏移为精准 UTF-8 字符边界映射；语义分块升级为 `512/96` 重叠滑窗，`pdf_text.rs` 超页/超字节优雅截断保留前序页，macOS `ExtractPdf`/`ExtractImageOcr` 新增兼容单次模式的常驻 `--batch` 长连接 Worker 池。
- **Personal Agent 2.0（安全加固、Prompt Caching、并发 L0、多模态与纯 Rust MCP 桥接）**：
  - 严防 `git -c`/`--ext-diff`、`rg --pre`、`sed` `e`/`w` 绕过 L0 审批，`AllowSession` 严格按风险级别隔离（L1 放行绝不跳过 L2 Shell），批工具取消自动补写 `cancelled` 响应杜绝会话 HTTP 400 损毁，补齐 `load_memory` 云占位硬拦截与 4KB 管道流式 UTF-8 拼接。
  - 接入 Anthropic `cache_control: ephemeral` + `thinking`/`signature_delta` 多轮保活、OpenAI `prompt_cache_key` + `stream_options.include_usage` + 非 2xx 错误体保留、连续 L0 工具并行执行与 `AgentStore` 持久连接池；解锁 `lumen_search` 语义/搜图、`read_file` 本地图片与扫描 PDF 回退、多 hunk 原子 `edit_file`、`256 KiB` 滚动持久化 `compaction` 检查点、Portable `SKILL.md`（`.agents`/`.claude`/`.codex`）以及零重依赖 **Stdio/HTTP MCP 客户端桥**。
- **跨端共享 Rust 架构收敛与零拷贝二进制 FFI**：
  - 统一根 Cargo Workspace 并新建 `crates/lumen-net`、`crates/lumen-domain`、`crates/lumen-preview` 共享核心（零重型依赖），移除 Windows 端 `unsafe` Rust→C FFI `lumen_preview_xlsx_json` 往返并将 1.6 万行 `shell.rs`、1.2 万行 `preview.rs` 及 4 套重复 WinHTTP 拆解收敛为模块化薄壳；新增零 JSON `#[repr(C)]` 二进制热路径 `lumen_session_search_bin`（release 实测提速 **2.51×**）与双端契约校验 `windows/ui/protocol.d.ts`。
- **双端交互审美与 Windows WebView2 性能革命（严格延续现有品牌与折纸鹿标识）**：
  - **macOS**：统一 `LumenTheme` / `LumenMotion`（Reduce Motion 全门控 `NSAnimationContext` 与 0.5pt 高光内描边），淘汰 `QaMarkdownRenderer` ASCII 字符画表格升级为分块增量语法高亮 Markdown，拓宽至 `960pt` `40/60` 透明无缝玻璃预览，清除常规文件 `[文件]` 胶囊与摘要 `**` 乱码，常驻 `?` 发现按钮；补齐 `s:`/`m:` 过滤识别、Agent 折叠侧栏交通灯避让与 `720pt` 阅读宽/`@file` 补全与拖拽、热键空态 `⌘1`–`⌘4` 上下文快捷动作、搜索多选直通 Agent、自然问句推荐与 3 步 60 秒首启轻引导；双端同步强化直连 GitHub ECDSA P-256 验签与已验签镜像回退。
  - **Windows**：全局共享单一 `SharedWebViewEnvironment` + `--background` 延迟创建 + 5s 空闲 `TrySuspend` 与低内存目标、64×64 虚拟图标端点、修复 `AgentWindow` 审批队列死锁与 `lumen-win-ai-cancel` 线程泄漏；前端统一接入 `tokens.css`、真 Mica、内联 SVG 替换 Emoji、rAF 增量流式 + 跨会话 `run_id` 隔离、`localeChanged` 防全页重刷与真窗口虚拟列表。
  - **官网**：延续既有品牌调性，首屏升级为可实时输入体验的 0.8ms 仿真搜索栏并补齐 Windows `winget`/`.exe` 直达安装入口。

## 0.10.0-rc.1（build 68）

- **内置跨平台共享 Rust Pi-Style Personal Agent（`src/agent/`，零新增 Rust crate）**：
  - 将原 `qa` 升级为统一入口 **`ai`**（完整兼容 `qa`、`问` 与 `?` 别名）：只读问答在悬浮搜索框内极速流式作答并支持按 **`⌘↩` / `Ctrl+Enter`** 或点击「AI 窗口」无损提升至持久化会话继续追问；一旦触发有副作用的文件写入或 Shell 命令，自动持久化并无缝升窗审批。
  - **独立可驻留 AI 窗口（macOS 原生 SwiftUI + Windows 离线 WebView2，8 语言同步）**：内置「会话（独立私有 `agent.db` + FTS5 全文检索）/ 记忆（可编辑 `MEMORY.md`）/ 技能（`skills/*.md` 与一键导出 Lumen 脚本）」三栏管理。
  - **分级权限与内核级安全护栏**：支持「智能放行（默认自动放行只读命令与工作区文件编辑，Shell 变更仍审批）/ 全部自动（提权命令仍强制拦截）/ 每次询问」三档默认策略及单轮「本轮自动放行」、文件修改自动备份与一键还原、`sudo`/UAC 透明终端交接，全链路严守 `SF_DATALESS`/云占位零拉取与凭据目录隔离；支持 OpenAI Chat Completions 与 Anthropic Messages 双流式协议，并在步数上限兜底执行无工具总结轮次确保持久化完整回答。
  - **原生块级 Markdown 排版、过程折叠与窗口内模型/思考等级切换**：macOS 新增原生块级 `AgentMarkdownView`（含原生 `Grid` 表格、悬挂缩进列表与一键复制代码块，Windows 端纯 DOM 同等对齐）；自动切分 `<think>`/`<thought>` 与 `reasoning` 字段，将多步思考与工具执行收拢为默认折叠的「思考与执行过程」卡片；底部输入栏支持一键切换多服务商/在线刷新 `/v1/models` 模型及 5 档思考等级（`自动 / 关闭 / 低 / 中 / 高`，本地回环同步透传 `chat_template_kwargs.enable_thinking`）。
- **国内免代理自动回退镜像更新与免费 ECDSA P-256 密码学验签（macOS & Windows 双端）**：
  - 新增 `scripts/publish-update-feed.py` 与 `release.yml` 签名发布链路：发版时使用免费 ECDSA P-256 私钥签发 64 字节原始 IEEE P1363 Base64 `.sig` 签名，并将轻量多端清单（`macos/windows-stable/prerelease.json` 与可热维护的 `mirrors.json`）同步至独立孤儿分支 `update-feed` 并刷新多线 CDN 缓存，彻底摆脱国内易超时/限流的 `api.github.com` 依赖。
  - macOS（`CryptoKit.P256`）与 Windows（Win32 CNG `BCryptVerifySignature`，零新增 crate）客户端内置公钥：检查更新与下载安装包默认短超时直连 GitHub，失败/超时/限流时自动静默回退至多线 CDN 与签名加速镜像，全链路强制校验 P-256 清单签名 + 安装包 SHA-256 与代码签名/体积完整性（防第三方镜像篡改），零新增用户配置开关。
- **关键体验修复**：
  - 修复从悬浮搜索框提升 `ai` 回答到 AI 窗口时 `groupConversationTurns` 将附带工具记录的最终回答误归为折叠中间过程的问题；
  - 修复 macOS / Windows 选区捕获放行 `U+FFFC` 对象替换符、零宽格式符（`Cf`）与控制字符（`Cc`）导致搜索框凭空出现幽灵「已选 1 字」，以及 macOS 唤起搜索框时误捕获 Lumen 自身窗口文本的问题。

## 0.9.1（build 67 · 正式版）

- **双端「在 AI 工具中打开（桌面端 & CLI）」（PR #42 / #45，感谢社区贡献者 `@dawangjiaowolaixunshan-dot`）**：
  - macOS（`⌘K` / 右键）与 Windows（`Ctrl+K` / 右键）统一新增懒加载「在 AI 工具中打开…」二级菜单与 `← 返回`（支持全部 8 语言，零热路径扫描开销），自动探测本机已安装的桌面端与命令行 AI 工具（Claude、Codex、Cursor、Windsurf、Antigravity、VS Code、Zed、DSH、Gemini CLI、OpenCode 等）。
  - 需复制目录路径的桌面端应用通过内部隔离剪贴板通道写入并提示（不污染剪贴板历史）；Windows CLI 启动采用 UTF-16LE Base64 `-EncodedCommand` 兼容 Windows Terminal（`wt.exe`）与 PowerShell，杜绝分号拆窗与特殊路径转义问题；双端二级菜单支持 `Esc` / `←` 返回上一级并拦截 `←` / `Backspace` 防止误改搜索框内容。
- **双端搜索框自由拖动、按显示器独立记忆与双击标题栏一键归位（PR #42 / #45）**：
  - macOS 与 Windows 双端支持拖动搜索框顶部非交互区域移动面板、**按不同显示器独立持久化位置**、双击顶部标题栏仅归位当前屏幕；修复 macOS 双屏交界缩放误吸回主屏、Windows 缩放强制回中与跨不同缩放比显示器首次唤起的异 DPI 跳变问题。
- **Windows 体验全面拉齐 macOS（PR #39 / #45 / #47）**：
  - **Windows 11 原生 Acrylic / Mica 半透明材质**：在 Win11 22H2+ 且开启系统透明效果时自动启用主面板 / 浮窗 Acrylic 与设置窗 Mica 及透明 WebView2 渲染，右键菜单打开时自动隐藏底层同级面板避免透字（Win10 或关闭透明效果时无缝回退至不透明表面）。
  - **自定义 Web 快捷链接、置顶应用与跨端配置包迁移**：设置页「快捷链接」支持增删改查自定义 `http(s)://` 模板（自动编码 `{query}`、`?` 发现与首页置顶）及管理已置顶应用，跨端配置包全面打通 `quicklinks` 双向同步。
  - **原生拖拽文件出面板（`DoDragDrop`）**：本地常驻文件支持直接拖入聊天软件、邮件或资源管理器，严守 OneDrive / iCloud 云占位符与 UNC 零回源拦截边界。
  - **以管理员身份运行（Issue #31 / PR #39）与分层 `Esc`**：新增右键 / `Ctrl+K` 及 **`Ctrl+Shift+Enter`** 按需提权启动应用与本地可执行文件/脚本（Lumen 本体保持零 UAC）；`Esc` 对齐 macOS 改为先清空输入（保留目录作用域）→ 再退出目录 → 最后关闭面板。
- **双端 `?` / `？` 筛选发现引导与关键修复（PR #40 / #41 / #44 / #47）**：
  - 双端 `?` / `？` 发现面板补齐 `s:` / `m:` / `kind:` / `ext:` 4 项筛选入口并升级空面板底栏为可点击的 **`? 命令与筛选`**（macOS 同步支持中文全角 `？`）；无结果时底栏收敛为干净的 `? 命令与筛选 · Esc 清空`。
  - 修复 Windows v0.9.0 主框输入无响应 P0 缺陷、前端 8 语键名透出与构建号被 GitHub Actions 运行号覆盖的问题；优化 CI / Release 缓存与打包流程（Windows 缓存瘦身 11×、双端发版提速至 ~7 分钟）。

## 0.9.1-rc.3（build 66）

- **Windows 搜索框自由拖动、按显示器独立记忆、双击归位与多屏异 DPI 修复（PR #45）**：
  - 支持拖动搜索栏非交互标题区域自由移动主窗口（`>=4px` 触发 `HTCAPTION` 系统拖动），按显示器独立保存 `saved_panel_positions`，双击标题栏空白区域仅归位当前屏幕，并在 `680 ↔ 860` 内嵌预览缩放时保留水平中心锚点而不再强行回中。
  - 修复跨不同缩放比显示器首次唤起误读隐藏窗口旧 DPI 导致的二段跳变问题（改用目标屏 `GetDpiForMonitor` 与 `WM_DPICHANGED` 精确缩放）。
- **Windows 自定义 Web 快捷链接、置顶应用与跨端配置包迁移（8 语言，PR #45）**：
  - 设置页「快捷链接」支持增删改查与置顶自定义 `http(s)://` 搜索模板（严格校验协议并自动编码 `{query}`，支持 `?` 发现与空面板置顶）以及管理已置顶应用（`Ctrl+K` / 右键可随时置顶或取消置顶）；配置包导入/导出全面打通 `quicklinks` 跨端双向同步。
- **Windows 搜索结果原生拖拽文件出面板与 Win11 Acrylic/Mica 毛玻璃（PR #45）**：
  - 新增 `windows/src/drag_drop.rs`（`DoDragDrop` + `IShellItem`），常驻本地文件行支持拖动 `>=6px` 直接拖入聊天/邮件/资源管理器等外部应用，严守 OneDrive/iCloud 纯云端占位符与 UNC 零回源阻断。
  - Win11 22H2+ 且开启系统透明效果时自动启用原生 Acrylic（主面板 / 浮窗）与 Mica（设置窗）半透明材质及透明 WebView2 渲染，Win10 或关闭透明效果时无缝回退至高对比不透明表面。
- **双端交互手感对齐与多屏边界修复（PR #45）**：
  - **Windows `Esc` 分层对齐 macOS**：有输入内容时先按 `Esc` 清空输入（保留当前目录作用域），再按退出目录作用域，最后关闭面板；AI 工具列表同步补齐 `Zed`。
  - **双端二级菜单键盘导航**：进入「在 AI 工具中打开…」或「打开方式…」二级菜单后，按 `Esc` / `←` 直接返回上一级菜单，并拦截 `←` / `Backspace` 避免穿透误改搜索框内容。
  - **macOS 多屏交界防误吸**：修复 `updateSearchPresentation()` 展开结果/预览时误用首屏相交判定导致搜索框被吸回主屏的问题，统一锚定到面板中心所在显示器。
- **CI / Release 构建提速优化（PR #44）**：
  - 统一 `Swatinem/rust-cache@v2`（共享 `lumen-cargo` 缓存键、Windows 缓存从 4.58 GiB 瘦身至 ~422 MiB），macOS 打包支持复用预构建 `target/Lumen.app` 消除单 job 重复 `swiftc` 编译，并优化发版时 `macos-15` 槽位争抢。

## 0.9.1-rc.2（build 65）

- **双端支持「在 AI 工具中打开」（桌面端 & CLI，PR #42，感谢 `@dawangjiaowolaixunshan-dot`）**：
  - 在 macOS（`⌘K` / 右键菜单）与 Windows（`Ctrl+K` / 右键菜单）对文件夹、文件（自动解析所属父目录）及 Quick Switch 目录项提供统一的「在 AI 工具中打开…」懒加载二级菜单与 `← 返回`，零热路径扫描开销，覆盖全部 8 语言本地化。
  - 自动探测本机已安装的桌面端与命令行 AI 工具（含 Claude / Codex / Cursor / Windsurf / Antigravity / VS Code / DSH / Gemini CLI / OpenCode 等）；对仅支持手动粘贴目录的桌面端自动通过内部安全写入复制目录路径（不污染剪贴板历史）并给出提示；Windows CLI 启动改用 UTF-16LE Base64 `-EncodedCommand` 兼容 Windows Terminal（`wt.exe`）与 PowerShell，杜绝分号拆窗与特殊路径转义问题。
- **macOS 搜索面板自由拖动、按屏独立记忆位置与双击标题栏一键归位（PR #42）**：
  - 支持拖动搜索框顶部背景调整位置，并按不同显示器独立保存记忆（切换外接屏/内置屏互不串位、单屏双击顶部 `56pt` 空白标题栏仅归位当前屏幕，且不误吞首行结果双击），同时仅对真实交互拖动去抖持久化，杜绝离屏或系统窗口重排误写。

## 0.9.1-rc.1（build 64）

- **修复 Windows 主框输入无响应 P0 回归、8 语键名透出与底栏点击防抖**：
  - 修复 `windows/ui/app.js` 筛选补全函数误调用未定义 `isClipboardMode()` 导致输入任意非空字符触发 `ReferenceError`、阻断 `query_changed` 发往后端的 P0 缺陷。
  - 修复 `windows/ui/preview.js`（`renderPreview` → `render`）、`windows/ui/settings.js`（`renderSnapshot` → `renderAll`）及 14 处误用 `LumenI18n.t("key")`（改为 `tKey`）导致的原始词条键名显示问题；缓存底栏签名避免后台扫描进度刷新吞掉点击事件，并在 `windows/src/ui.rs` 补齐静态防回归测试。
- **Windows 新增「以管理员身份运行」右键动作与 `Ctrl+Shift+Enter` 快捷键（Issue #31 / PR #39）**：
  - 在右键 / `Ctrl+K` 菜单及 `Ctrl+Shift+Enter` 快捷键中支持按需提权启动桌面应用、Windows Terminal（`wt.exe`）、PowerShell（`pwsh.exe`）与本地常驻可执行文件/脚本（`.exe` / `.lnk` / `.bat` / `.cmd` / `.ps1` / `.msi` / `.msc`，其中 `.ps1` / `.msi` 分别经 `powershell.exe` / `msiexec.exe` 提权，`.lnk` 保留自身工作目录）。
  - Lumen 本体继续保持零 UAC 普通权限运行，静默处理 UAC 取消（`ERROR_CANCELLED`），严格排除纯云端占位文件、文件夹、普通沙盒 UWP 与 ClickOnce 应用，覆盖全部 8 语言。
- **双端 `?` / `？` 发现面板补齐 v0.9 筛选引导与空面板底栏可点击入口（PR #40）**：
  - macOS 与 Windows 的 `?` / `？` 面板新增 `s:`（文件大小）、`m:`（修改时间）、`kind:`（文件类型）、`ext:`（扩展名）4 项筛选入口，回车 / `Tab` / 点击直填无尾空格前缀并即时弹出悬浮快捷补全条（macOS 同步支持中文全角 `？` 并将卡片高度展开至 `260pt`）。
  - 双端空面板底栏统一升级为可点击的 **`? 命令与筛选`** 入口；Windows `?` 快捷键说明行同步补齐 8 语 **`Ctrl+Shift+Enter 管理员运行`** 提示。

## 0.9.0（build 63 · 正式版）

- **零云端回源本地文件 RAG 问答 + Markdown 排版渲染 + 可点击引用跳转（macOS & Windows 双端）**：
  - 在 `Tab` 进入目录作用域或选中本地文件时直接输入 `qa <问题>`，共享 Rust 检索引擎 `src/rag.rs` 仅召回本地已索引正文（FTS5 + 中文双字，中位耗时 `0.11–0.22 ms`）或安全只读未建正文索引的本地文档（Markdown / 文本 / 代码 / Office / PDF 页码），严守 `SF_DATALESS` / OneDrive 占位符零云端回源与凭据文件硬阻断。
  - **支持扫描版 PDF / 图库目录清单兜底与概览补全**：当目标目录内无可读文档正文时，自动生成零云端下载、过滤凭据的结构化目录清单引用（`scope_inventory`），让 `qa 总结一下目录内容` 准确概括文件结构与类型；点击 `[1] 文件名 · P.12` 直接打开内嵌预览并跳转到对应 PDF 页码，点击目录引用胶囊直接打开该文件夹。
  - **`qa` 输出默认 Markdown 渲染（零 WebView 开销 / 零 `innerHTML`）**：macOS 在原生 `NSTextView`（`QaMarkdownRenderer`）实时渲染多级标题、粗斜体（含中英/Emoji 紧邻加粗）、分隔线、列表、引用块、代码块、表格与 `[1]` 溯源引用高亮；Windows WebView2 以纯 DOM 同等对齐并严守严格 CSP；`↵ 复制` 仍保留干净 Markdown 原文。
- **macOS & Windows 双端电池模式深度能耗优化**：
  - **彻底根除受限目录触发的 42 秒全盘对账死循环**：将 `entries_unreadable` 受限目录与事件流溢出解耦为微秒级定向退避重试（AC 最长 30 分钟 / 电池最长 60 分钟，退避期屏蔽子路径冗余 FSEvents）；优化 FSEvents 合并与 `WatchStop` 0Hz 空闲等待；真机实测 `lumen watch` 空闲 CPU 降低约 **265×**（`0.0%` 稳态，`NI=10`）、`Lumen.app` 空闲唤醒（`IDLEW`）下降 **97%**（`491 → 14`），Windows 活动 RDP 稳态空闲 CPU **`0%`**（EcoQoS + `BelowNormal`）。
  - **零轮询电源/温控自适应与 `status()` 提速 2.27×**：新增 macOS `PowerStateMonitor` 与 Windows `WM_POWERBROADCAST` 监听，在电池/低电量/机身偏热时自动收敛并发、暂缓重型向量/图像构建并收紧模型空闲卸载时长；新增 `item_unverified` 局部覆盖索引、`CROSS JOIN` 优化与代次缓存，20 GB 生产库冷 `status` 由 `3.10s` 降至 `1.37s`；macOS 设置页新增条件式「完全磁盘访问权限」一键引导。
- **8 GB 低内存三档硬件预算、`x86_64` AVX2 SIMD 与 Windows 默认 NTFS MFT 加速**：
  - 新增 `Low (<= 10 GiB)` / `Balanced` / `High` 三档自适应内存预算与闲置向量自动回收，补齐 `x86_64` 运行时探测 AVX2/SSE2/F16C/FMA SIMD 内核；实测 `8gb` 低配档 50 万文件热态常驻仅 **70.1 MiB**（macOS, p50 `0.36 ms`）/ **42.6 MiB**（Windows, p50 `0.93 ms`），详见 [`benchmarks/v0.9-matrix.md`](benchmarks/v0.9-matrix.md)。
  - Windows 合并扫描内核句柄打开并将并发提至 8 线程（`8gb` 档 4 线程），默认自动启用零 UAC 的 NTFS MFT 加速并在普通权限下静默回退至并行 `FindFirstFileExW`。
- **双端统一 8 语国际化与 8 语 Windows 安装器（Issue #26）**：
  - 建立单一事实源 `locales/*.json`（覆盖 English、简体中文、繁體中文、日本語、한국어、Français、Deutsch、Español 共 8 语，零回退）与 CI 门禁 `scripts/check-i18n.py`，同步上线 Windows 8 语自动匹配安装向导与 8 语 Winget 清单。
- **亚毫秒级 `s:` / `m:` 快捷过滤补全、Alfred/Raycast 一键迁移与设置体验打磨**：
  - 零额外 `stat` 采集文件大小，支持 `s:` / `size:` 与 `m:` / `modified:` 内存态过滤（p50 `0.28–0.42 ms`）与代码补全式悬浮提示条，以及可选空面板最近文件。
  - 新增共享迁移引擎 `src/migrate.rs`，支持导入前预览确认地一键迁移 Alfred / Raycast 短语、快捷链接与脚本及跨平台无密钥配置包。
  - 双端支持按地区自动选源（国内默认 `HF-Mirror`）与 Windows 硬件推荐、清晰展示图像增量索引总数（不归零）、并将「单文件排查诊断」统一收纳进「状态与关于 → 高级维护」。

## 0.9.0-rc.4（build 62）

- **macOS & Windows 双端电池模式深度能耗优化（P0/P1/P2）**：
  - **彻底根除受限目录触发的 42 秒全盘对账死循环**：在 `src/index.rs` 与 `src/watch.rs` 将无法访问的受限目录（如 TCC 保护容器）与事件流溢出解耦，改为微秒级定向退避重试（AC 最长 30 分钟 / 电池最长 60 分钟，退避期屏蔽子路径冗余 FSEvents）；移除 FSEvents `NO_DEFER`、将合并延迟提升至 `0.6s`、队列扩至 `32,768` 并降级至 `QOS_CLASS_UTILITY`；使用 `WatchStop` 条件变量替代轮询等待，实现空闲态 0Hz 唤醒与 `<1ms` 退出。
  - **电池 / 低电量模式 / 机身发热自适应降频与零轮询电源监听**：新增 macOS `PowerStateMonitor`（`IOPSNotification` + `Low Power Mode` + `thermalState` 零轮询监听）与 Windows `WM_POWERBROADCAST (PBT_APMPOWERSTATUSCHANGE)` + `EcoQoS`（`THREAD_PRIORITY_BELOW_NORMAL`）；在电池/低电量模式自动收敛后台扫描与正文提取并发、暂停重型语义/图像自动构建、收紧语义模型空闲卸载时长，并将剪贴板/上下文双 0.5s 定时器收敛为 `changeCount` 短路优先的单一自适应调度。
  - **修复 `gemma.limited` 误判持续刷库与 SQLite `status()` 加速 2.27×**：修复 `setupIncomplete` 在 `gemmaCoverage?.limited == true` 达到上限时持续触发后台 `status()` 的缺陷，新增 `item_unverified` 局部覆盖索引、`CROSS JOIN` 消除全表扫描，并在常驻 `SearchSession` 中按代次缓存 `status()` 结果。
  - **macOS 设置页条件式「完全磁盘访问权限」引导**：仅在检测到 `entries_unreadable > 0` 或 `unverified > 0` 时于「索引」与「状态与关于」展示引导横幅，一键直达系统设置 `Privacy_AllFiles`。
- **目录 RAG 问答升级（支持扫描版 PDF / 图片目录清单兜底与概览补全）**：
  - 升级 `src/rag.rs`：当目标目录内不存在可提取正文的文档（如全为无文本层扫描 PDF、证件照/图片或仅云端占位文件）时，安全生成零云端回源、硬阻断凭据文件的结构化目录清单引用（`scope_inventory`），让 `qa 总结一下目录内容` 能准确汇总目录结构、文件名与数量，点击目录引用胶囊直接打开对应文件夹；同时优化概览类提问在命中少量关键词时的多文档补全。
- **以文搜图增量进度提示清晰化与「单文件排查诊断」收纳**：
  - 修复 macOS 图像增量索引运行期间隐藏已有向量总数、从 `0` 显示“已处理 N 张”造成的“误以为清空重跑”问题，改为明确展示 `已索引 28,576 张 · 本轮新增 +N 张` / 检查新增状态。
  - 双端将「状态与关于」中的「单文件排查诊断」统一收纳至「高级维护」折叠区，并在触发文件诊断后自动展开展示结果。

## 0.9.0-rc.3（build 61）

- **全面修复并升级文件夹 RAG 问答端到端链路（macOS & Windows 双端）**：
  - **修复 macOS 输入 `qa` 时丢失文件夹作用域**：`Launcher.clear(preserveDirectoryScope:)` 在进入 `qa ` / `qa <问题>` 命令态时保留当前目录胶囊上下文，并在目录内直接支持 `qa ` 引导提示、展开更宽松的回答/引用卡片高度（`260pt`），以及「首次 `Esc` 清空问题但保留目录、二次 `Esc` 退出目录」的分层交互。
  - **修复 Windows 目录作用域内 `qa` 被屏蔽与引用点击报错**：放开 `Tab` 进入文件夹后对 `qa` / `问` / `?` 命令的识别并跳过 Lane 2 文件搜索干扰；修复 `windows/ui/app.js` 点击引用胶囊误调用未定义 `send()` 的缺陷（改为 `postToHost` 并新增静态防回归测试），并优化 `Esc` 先关引用预览再关问答卡的层级。
  - **支持总结类提问与任意未建正文索引目录的本地开箱即用**：升级 `src/rag.rs` 在关键词 0 命中时自动回退至该目录最近修改文档摘要（让 `qa 总结一下这个文件夹` 同样带引用胶囊），并对尚未开启正文索引的本地目录安全只读目录内本地文档（支持 Markdown / 文本 / 代码 / Office / 纯 Rust PDF 页码，严守 `SF_DATALESS` 零云端回源与凭据文件硬阻断）；无可读本地文档时双端明确展示原因提示，不再静默空聊。

## 0.9.0-rc.2（build 60）

- **Windows 扫描提速与默认自动启用 NTFS MFT 加速**：在 `src/index.rs` 与 `src/platform_windows.rs` 合并目录去重与遍历前的重复 `CreateFileW` / `GetFileInformationByHandleEx` 句柄打开（每目录内核打开次数减半），在 Balanced / High 档位将 Windows 扫描并发上限提升至 8 线程（`8gb` 低配档保持 4 线程），并取消独立的 MFT 加速开关、改为默认自动启用（仍坚持零 UAC 弹窗并在普通权限下静默回退至优化后的并行 `FindFirstFileExW`）。
- **结构化过滤简写（`s:` / `m:`）与代码补全式自动提示条（macOS & Windows 双端）**：支持 `s:` / `sz:`（`size:` 简写）与 `m:` / `mod:`（`modified:` 简写）并严格避让 Windows 盘符路径（`S:\` / `M:\`）；在搜索框输入 `s`、`m`、`k`、`e` 或 `size:` / `modified:` 等前缀时（支持位于关键词之后如 `report s`），即时浮现紧凑可点击且支持 `Tab` 补全的快捷筛选条。
- **一键迁移文案简化与导入前预览确认弹窗（macOS & Windows 双端）**：精简「迁移与配置同步」卡片说明与按钮文案（合并 macOS 重复的 Alfred/Raycast 入口），选择文件后先解析并弹出原生确认框展示将导入的短语、快捷链接、目录别名与脚本条目数，用户确认后再执行导入。
- **双端本地 Embedding 模型配置简化、自动按地区选源与 Windows 硬件智能推荐**：Windows 补齐基于系统地区/GeoID 的自动选源（中国大陆默认 `HF-Mirror`，其他地区默认 `Hugging Face`，与 macOS 对齐）；双端新增下载前确认提示、下载校验完成后自动配置并启用；将镜像源切换、离线导入与 `Ollama / oMLX` 收纳入折叠「高级配置」；Windows 新增基于独立显存与内存档位的硬件建议横幅（独显 ≥4 GB + 内存 ≥12 GB 推荐开启，核显/低内存建议保持关闭）。
- **修复 Windows WebView2 严格 CSP 下多语言加载与排版细节（PR #32）**：通过编译期同源 `/locales/<lang>.js` 脚本在严守 `connect-src 'none'` 的前提下彻底修复非中/英语种切换，并补全 8 语底栏、剪贴板计数、汇率更新时间及迁移卡片排版。

## 0.9.0-rc.1（build 59）

- **零云端回源本地文件 RAG 问答与可点击引用内嵌预览跳转**：在 `Tab` 深入目录作用域或选中本地文件时执行 `qa <问题>`，共享纯 Rust 检索模块 `src/rag.rs` 仅召回本地已索引正文（FTS5 + 中文双字）或显式选中的本地驻留文件，严守 `SF_DATALESS` / 云端占位符零隐式物化边界并按硬件内存档位动态限额（低配 8 KiB / 标准 12 KiB）；回答卡片底部展示可点击 `[1] 文件名 · P.12` 引用胶囊，点击直接在侧栏内嵌预览跳转到对应 PDF 页码并高亮（macOS 与 Windows 双端同步上线）。
- **低内存三档硬件预算、闲置向量缓存自动回收与 `x86_64` SIMD 加速**：新增 `Low (<= 10 GiB)` / `Balanced` / `High` 三档硬件自适应预算（8 GB 档位 `NameSoA` 上限 128 MiB、文本向量 64 MiB、图像向量 32 MiB、语义服务闲置 120s 自动卸载 `MatrixCache`），并为 `x86_64` 补齐运行时探测 AVX2/SSE2 `find_bytes` 与 AVX2+F16C+FMA `dot_f16_f32` SIMD 内核；实测 `8gb` 低配档 50 万文件热态常驻仅 **70.1 MiB**、中位延迟 **0.36 ms**（详见 `benchmarks/v0.9-matrix.md`）。
- **macOS & Windows 统一 8 语国际化与 Windows 8 语安装器（Issue #26）**：建立单一事实源 `locales/*.json`（覆盖 English、简体中文、繁體中文、日本語、한국어、Français、Deutsch、Español 共 8 语 × 1,037 key，零回退）与 CI 词表完整性门禁 `scripts/check-i18n.py`，全量接入 macOS 原生界面、Windows 原生托盘与 WebView2 界面；Windows Inno Setup 安装器按系统 UI 语言自动匹配 8 语向导（无前置弹窗，英文兜底）并同步补齐 8 语 Winget 清单。
- **亚毫秒级结构化搜索过滤（`modified:` / `size:`）、可选最近文件与一键迁移导入**：零额外 `stat` 系统调用采集文件大小（`item_size` 伴生表 + `NameSoA` 2 字节对数编码），支持 `modified:today/week/7d/YYYY-MM-DD` 与 `size:>50mb/<100kb/1mb..10mb` 内存态过滤（10 万文件实测 p50 **0.28–0.42 ms**）；新增默认关闭的空面板 Top-5 纯内存最近文件开关；新增共享迁移引擎 `src/migrate.rs`，支持一键导入 Alfred `.alfredsnippets`/Web Searches、Raycast Snippets/Quicklinks/Script Commands，以及无密钥跨平台 `LumenConfigBundle` 导入/导出。

## 0.8.0（build 58）

- **Windows 11 / 10 原生客户端上线（`Win32 + WebView2`，零 Electron）**：完整对齐 macOS 核心工作流——共享纯 Rust SoA 全盘/拼音秒搜核、`ReadDirectoryChangesW` 多盘符增量监听与可选 NTFS MFT 扫描加速、打开/保存弹窗 Quick Switch、划词直通与 `Ctrl+↵` 原位替换、独立永久常用短语库、私密图文剪贴板历史、比例分屏、`img` 本地以文搜图与本地 Gemma 2 / `oMLX` / `Ollama` 接入；提供免 UAC 每用户安装版（`setup.exe`）与不写注册表便携版（`portable.zip` + `portable.flag`）。
- **Windows 文件资源管理器空格 QuickLook 与流畅办公/PDF 预览**：在 Windows 资源管理器选中文件按 `空格` 即可触发自适应浮窗 QuickLook（支持图片、流式音视频、源码高亮、Office、Markdown 与 PDF，设置页可一键开关）；内置预览及悬浮预览全面升级为连续滚动可缩放 PDF（带搜索页/命中高亮）与无锁防抖可取消 Word/RTF 预览（高速连切不再长时间空白卡顿）。
- **目录 + 文件名协同检索、全键盘列表导航与 macOS `⌘Y` 持续零抖动预览**：拆分全路径查询中叶子文件名与全词联合评分等级，解决类似 `lumen social-preview.png` 与 `assets/readme/social-preview.png` 混合目录词+文件名命中排名落后于正文的问题（并按最近修改时间加权平局）；双端补全 `PgUp` / `PgDn` / `Home` / `End` 列表导航与 macOS 上下键/IME 焦点隔离；macOS 持续 `⌘Y` 预览模式升级为按 Selection 自动跟随且通过固定态/待机态统一容器锁住面板宽度（`860pt`），消除切换文件或经过非预览行时的尺寸跳动，并严格保留云端 `SF_DATALESS` 零隐式物化边界。
- **macOS 原位自动更新（支持 Stable / Prerelease 通道）与辅助功能署名统一**：下载新版后支持单实例原位升级替换、避免双份 `Lumen.app` 冲突，并在启用 `scripts/setup-local-signing.sh` 统一本地证书（`Lumen Local Code Signing`）后跨版本自动保留辅助功能（智能分屏 / Quick Switch / 划词）与目录权限；同步升级中英文 `README`、官网与社交卡片资产。

## 0.7.2（build 47）

- **默认免配置索引 Coding Harness 产物与主流 IM 接收文件（`scope_policy_v6`）及显式隐藏目录支持**：默认名索引 Codex、Antigravity、Claude Code、Orca、DSH 等 14 类开发代理工具的精准产物子目录，以及微信 4.x/3.x、企业微信、QQ、钉钉、飞书的接收文件目录；支持手动将非敏感隐藏目录或 `~/Library` 子目录加入检索/正文范围并立即触发增量扫描；全链路硬阻断 `.ssh`/`.aws`/VCS/缓存、`db_storage` 与隐藏/Library 路径内的敏感凭据文件（`auth.json`、`oauth_creds.json`、`mcp-oauth-tokens*` 等）；已有索引升级后执行一次性 `v6` 增量补扫，保留既有正文与向量。
- **离线独立 HTML 网页渲染预览与内嵌图片纵横比自适应**：`.html` / `.htm` 文件现接入 `⌘Y` 内嵌预览与 `空格` 独立浮窗（默认宽松网页阅读尺寸），WebKit 引擎层强制关闭页面 JavaScript 并注入严格离线 CSP（`script-src 'none'`、`connect-src 'none'`），支持 UTF-8/UTF-16/GB18030 自动解码、同目录 CSS/图片/字体离线白名单加载（严守 `SF_DATALESS` 零云盘拉取）、宽页自动缩放与命中关键词高亮；内嵌图片与 PDF 补白改按真实像素纵横比贴合面板，消除低高度早截断。
- **智能分屏 `win` 新增自定义比例参数**：支持 `win 21`、`win 12`、`win 73`、`win 121`、`win 2:1`、`win 70:30` 等简写、冒号与空格比例语法，下拉列表实时预览比例并附反向选项；双窗按固定空间顺序（横屏左→右 / 竖屏上→下）分配，单窗默认靠左按首段占比停靠，支持最小窗口宽度二次 `reflow` 与一键 `win restore` 还原。
- **修复根路径 FSEvents 非递归事件误清全盘索引及正文筛选全量重建**：修正 `Walk::visit` 非递归帧处理逻辑，防止根目录非递归事件误删未遍历子树与历史向量；修改正文过滤规则走 `contentOnly` 快路径，避免触发不必要的全盘文件名重建。
- **修复索引设置「应用并更新索引」按钮闪烁与「已暂停」状态错乱，新增关于页温情注脚**：解除「应用并更新索引」按钮与后台正文/向量索引状态的耦合，应用新范围时按代际安全取消旧后台任务；修正活跃扫描期间索引健康状态误报「已暂停」及恢复后语义暂停状态残留；在「关于 Lumen」新增 `用爱和 Gemini 打造` / `Built with love and Gemini` 注脚。

## 0.7.1（build 46）

- **剪贴板上下文 60 秒智能新鲜度与消费防复活**：`SelectionContextBridge` 后台仅跟踪剪贴板变更计数与类型元数据（绝不后台静默读取剪贴板正文）；启动前或锁屏恢复前的既有剪贴板内容记为基线不自动代入；外部新复制的非敏感纯文本保留 60 秒有效窗口，一旦被 `tr` / `qa` / 网页快捷搜索 / 带参脚本消耗，或经由 `⌘⇧⌫` / 点击 `×` 主动剥离，即抑制当前变更计数，下次呼出不再反复复活打扰，直至产生新的外部复制。
- **修复 Electron / Antigravity（AGY）等应用划词感知**：`NativeSelectionAXAdapter` 新增按 PID 懒激活一次 `AXManualAccessibility`（同进程后续呼出零额外延迟），支持三层文本读取（`kAXSelectedTextAttribute`、`AXSelectedTextMarkerRange`/`AXStringForTextMarkerRange`、`kAXSelectedTextRangeAttribute`/`AXStringForRangeParameterizedAttribute`）、最多 16 层祖先链回溯及有界焦点窗口 `AXWebArea` 查找（深度 8 / 节点 64），只读来源自动标记不可原位替换；聚焦于密码框或其嵌套子元素时在激活无障碍树或剪贴板回退前立即硬终止。
- **中英文 README 全面改版与实机截图/真机录屏升级**：采用倒金字塔结构重写 `README.md` 与 `README.en.md`，新增隐私与安全边界章节及 3 步首次上手配置引导，补齐 Quick Switch 文件弹窗秒切与划词翻译原位替换两支真机录屏 GIF，并将静态展示图全部替换为真实 `Lumen.app` 实机截图及标准 `Log10`/线性实测图表。

## 0.7.0（build 45）

- **macOS 文件弹窗快速切换（Quick Switch）**：在任意应用（Chrome / Edge / 微信 / 文本编辑 / 预览等）的「打开 / 保存」系统文件弹窗（含沙盒 `openAndSavePanelService`）中呼出 Lumen，顶部自动进入快速切换模式并置顶当前打开的访达窗口目录与固定目录；支持全盘毫秒搜目录/文件并按回车一键跳转，打开模式直达并选中文件，保存模式自动仅切目录、绝不覆盖原文件名；全程零剪贴板污染、零 `osascript` 子进程，并在焦点未回到弹窗时安全中止、绝不向宿主主窗口误发快捷键。
- **文件夹 `Tab` 多层作用域下钻、项目目录别名与 `⌘K` 文件动作补齐**：选中任意文件夹（含 `Mobile Documents` 等带空格路径及固定目录）按 `Tab` 生成紧凑面包屑作用域胶囊，支持多层下钻、`Backspace` 逐级退回与 `Esc` 退出作用域；为项目目录快捷方式设置短别名（如 `kh`）后支持 `kh 报价` 仅搜该项目或 `kh` + `Tab` 秒钻入；`⌘K` 菜单新增「复制文件」（写入真实文件对象并严守 `SF_DATALESS` 零误下载保护）、「在终端中打开」（自动探测 Ghostty / Warp / iTerm2 / WezTerm / Alacritty / Terminal）、「打开方式…」（按需懒加载系统应用列表）与「在所在文件夹中搜索」。
- **划词 / 访达选文件 / 剪贴板上下文直通与 `⌘⇧⌫` 一键剥离**：呼出瞬间按需抓取前台选中文本、访达选中文件（最多 32 个，不读文件内容）或非敏感剪贴板文本（硬性跳过 `AXSecureTextField` 密码框与密码管理器敏感标记，零后台轮询），直接透传给 `tr` 翻译（可编辑文本框支持翻译完成后 `⌘↵` 一键替换原文本）、`qa` 问答、`g`/`gh` 网页快捷搜索与本地脚本/Apple 快捷指令；输入中途随时按 **`⌘⇧⌫`** 剥离附带上下文且保留已输入文字。
- **独立「常用短语」设置页与动态变量模板**：在设置侧栏新增「常用短语」管理页，基于独立私密短语库（`~/Library/Application Support/Lumen/Snippets/snippets.json`，`0o700`/`0o600` 权限与原子写入，自动平滑迁移旧模板）永久保存，永不被剪贴板历史条数上限或清空操作冲掉；支持短别名触发、单遍非递归变量展开（`{{date}}`、`{{time}}`、`{{datetime}}`、`{{clipboard}}`）、实时展开预览与可选空搜索框首页置顶；`cb` 剪贴板面板提供「管理短语…」与「存为短语…」（含 `⌘K`）快捷入口。

## 0.6.6（build 44）

- **修复系统停用聚焦后 `⌘Space` 快捷键注册误报占用**：在 `hasDisabledSystemSymbolicEntry` 确认无启用态系统符号快捷键冲突且存在已停用同键位系统条目（如已关闭的系统聚焦 `⌘Space` / 访达搜索 `⌥⌘Space`）时，若 Carbon 独占注册返回 `eventHotKeyExistsErr`（`-9878`），自动回退一次非独占 `RegisterEventHotKey(..., 0, ...)`；同时保留对启用态系统快捷键与真实第三方冲突的拦截。
- **无前缀系统词典直显**：直接在主搜索框输入中英文单词（不含空白符或运算符；续打空格立即清空）后，经 `120 ms` 防抖于后台调用 macOS 系统词典（`DCSCopyTextDefinition`）展示单行释义摘要，排序稳妥位于直接命中的文件/应用之后；按回车展开完整释义卡片并可一键复制。
- **本地缓存汇率换算（0ms 本地计算）**：在实时计算引擎接入 `CurrencyRateStore`，支持 `$100 to cny`、`100 usd in rmb`、`100美元换人民币`、`50欧元转美元`、`¥5000 to usd` 等中英文及货币符号换算（保留 `"in"` 为英寸/介词）；内置 31 种常用货币离线基准汇率并默认按日从静态接口（`https://open.er-api.com/v6/latest/USD`）刷新本地缓存，继承系统代理且零逐字网络请求。
- **本地多浏览器书签检索**：自动索引本地 Chrome、Chrome Canary、Edge、Brave、Arc、Vivaldi、Dia（`Default` 与 `Profile *` JSON）及 Safari `Bookmarks.plist` 书签，后台按 `mtime` 增量缓存并严格处于 `SF_DATALESS` 零隐式物化边界内，回车浏览器打开并支持 `⌘K` 复制链接。
- **按需开启的通讯录 / 日历日程 / 提醒事项检索**：在「通用 → 搜索来源与汇率」卡片新增开关，`Contacts` / `Calendar` / `Reminders` **默认全部关闭且零主动 TCC 权限弹窗**，仅在用户主动开启并授权后本机检索，支持联系人电话/邮箱复制、日历会议链接一键入会、提醒事项直接标记完成与系统隐私设置直达跳转（同步补全 `Info.plist` 三项使用说明）。

## 0.6.5（build 43）

- **统一全格式预览分流（`⌘Y` 内嵌 + `空格` 独立浮窗）**：修正 `.docx` / `.xlsx` / `.pptx` 等办公文档与正文命中时 `⌘Y` 与 `空格` 行为分裂及退回纯文本片段的问题。现在所有常规文件按 **`⌘Y`** 均在搜索框右侧内嵌渲染预览，按 **`空格`** 打开自适应缩放独立预览窗，`⌘K` 右键动作菜单同步展示「内嵌预览」与「在窗口中预览」并保留动态快捷键提示（`· ↵` / `· ⌘↵`）。
- **离线极速文档渲染引擎与自动跳转高亮（Markdown / Word / 多表 Excel / 代码 / PDF）**：基于零网络沙盒 WebKit（随机 CSP nonce + 不可遍历 `lumen-local://` 资源网关，外链 `http(s)` 图片离线徽章化，Markdown 本地相对图片同样严格遵守 `SF_DATALESS` 零隐式物化边界）共享渲染引擎与 Rust 有界 `lumen_preview_xlsx_json` 解析能力：
  - **`.md` / `.markdown`**：毫秒级离线排版与深浅色自适应，`README.md` 本地 `assets/` 与 `<picture>` 正常加载且告别网络转圈；
  - **`.docx` / `.rtf` 与 `.xlsx` / `.csv` / `.tsv`**：Word 保留纸张图文排版，多工作表 Excel 真实还原中文表名并按搜索词自动激活对应 Sheet 标签页、滚动居中并高亮命中单元格；
  - **源码与 PDF**：代码/纯文本保留行号与语法阅读视图并跳转高亮；无页码记录的 PDF 文件命中也能全文检索跳转高亮；`.pptx` 等原生 Quick Look 文件正文命中时在预览顶部固定展示带高亮上下文摘录条。
- **合并社区 PR #8**：吸纳合并 [@dawangjiaowolaixunshan-dot](https://github.com/dawangjiaowolaixunshan-dot) 贡献的 [PR #8](https://github.com/Surfire/Lumen/pull/8) 提交历史与右键菜单快捷键后缀提示（保持 `v0.6.4` 已收敛的常规文件默认动作作用域），感谢支持与贡献。

## 0.6.4（build 42）

- **新增「文件默认动作」设置项（通用 → 外观与行为）**：支持在 **「直接打开」**（默认）与 **「在 Finder 中显示」** 之间切换。设为后者时，普通非 `.app` 文件按回车或双击直接在访达定位选中，**`⌘↵`**、底栏提示、`⌘K` 与鼠标右键菜单自动互换为「直接打开」；文件夹、`*.app`、快捷链接、系统动作与计算结果仍保持回车直接打开/执行，互不干扰。
- **修复访达定位后浮窗遮挡与记忆缺失**：无论处于哪种默认打开模式，执行「在 Finder 中显示」跳转定位后都会自动收起搜索框，并同步记录当前搜索词下的私密 Frecency 亲和记忆。

## 0.6.3（build 41）

- **冷启动索引就绪与本机向量端点完全解耦（#1）**：本地 Unix Socket 校验延迟至实际连接时触发，停止 `oMLX`/`Ollama` 或移除 `.sock` 时 `lumen status` 安全降级返回已有索引状态与覆盖率；App 启动直接读取本地 SQLite 就绪状态，确保文件名/正文检索与 `lumen watch` 文件监听离线可用。
- **消除同名模型维度 Split-Brain 与模型标识防碰撞（#2 方案 A）**：在线时短超时实时探测最新维度并立即刷新覆盖率与待重算状态，仅离线时回退历史分区；保留「模型名 + 维度」无端口分区键以便更换端口或连接方式时复用已有向量，对含特殊字符或超长模型名附加确定性短哈希防碰撞。
- **主搜索框以文搜图独立直连内置 `image-serve`（#3）**：本地 OpenAI 文本后端离线或正在验证时，主框 `.imageOnly` 仍直接按内置 Gemma 图像覆盖率与投影器独立召回图片，不再经由文本端 `semantic-serve` 中转或修改文本模型状态。
- **精细区分写锁争用与权限错误、旧版 `.xls` 数字单元格及发布保护（#4–#7）**：写锁退避与文案收窄至 `"cannot acquire index writer lease"`；为 `.xls` BIFF8 补充 `NUMBER`、`RK`、`MULRK` 与公式缓存浮点数值提取；修复 `.github/workflows/release.yml` 手动发布源 ref 与版本一致性校验及真实 Gemma v1 迁移测试夹具残留。

## 0.6.2（build 40）

- **内核级 `lumen watch` 孤儿进程防护**：在 `lumen watch` 经管道启动时通过 macOS `kqueue` 零开销监听 `stdout` 管道对端关闭，当主应用退出、重启更新或被终止时立即自动退出并释放 `index.sqlite-watch-lock` 写锁；同时 `Launcher.close()` 在退出前短暂等待活跃子进程回收，消除升级/重启交接撞锁。
- **写锁短暂冲突自动重试与一键「重新启动监听」**：遇到短暂 `index writer lease` 争用时按退避延迟自动重试最多 5 次并修正提示文案（不再误报访问权限问题）；若监听处于停止状态，在「状态与关于」卡片内提供「重新启动监听」按钮。

## 0.6.1（build 39）

- **支持严格本地回环 OpenAI 兼容文本向量服务（`oMLX` / `Ollama`）**：新增本地回环文本 Embedding 接入能力，仅允许 `127.0.0.1`、`[::1]`、`localhost` 或本地 Unix Socket（拒绝远程公网端点以保障离线隐私），支持通过环境变量读取 API Key；`semantic_vector` 按模型独立分区存储，切换或使用自定义文本向量服务时与内置 Gemma 2 本地以文搜图完全解耦、互不覆盖。
- **全新 Type4Me 风格原生设置界面与统一 Lumen 品牌**：重设计 macOS 原生设置中心，采用自适应浅色暖纸（Warm-Paper）与深色石墨（Dark-Graphite）视觉调色板、精炼双行图标导航侧栏与清晰的「AI 与模型」配置中枢，并全量统一为 **Lumen** 单一品牌标识。
- **重写中英文 README 产品首页**：将 `README.md` 与 `README.en.md` 重构为用户导向的清晰产品总览，提炼核心使用场景、实测数据与横向对比，移除底层开发符号及旧版 `"鹿鸣"` 品牌字样。

## 0.6.0（build 38）

- **向量检索内存减半 + AArch64 NEON/并行 38× 加速**：`src/vector.rs` 将 `Matrix<T>` 内存存储由解包 `Vec<f32>` 改为紧凑 IEEE-754 `f16`（`Vec<u16>`，兼容旧 `f32` Blob 导入），在 ARM64 上采用 NEON `fcvtl`/`fcvtl2` + `vfmaq_f32` 寄存器内转累加并在 `>= 4096` 行时多线程分片并行，同时服务文本与图片语义搜索。在 Apple M5 Max 实测 `699,050 × 768` 向量矩阵：常驻内存从 **`2048.0 MiB` 降至 `1024.0 MiB`（-50%）**，单次评分中位耗时从 **`215.23 ms` 降至 `5.65 ms`（实测加速 `38.07×`，最大误差 `1.05e-05`）**；正文提取并行度也改为按核心数动态伸缩 `(cpus * 2 / 3).clamp(4, 12)`。
- **流式 ZIP 解析百兆 `.pptx` + 跨分片解压防炸弹**：`src/platform.rs` 新增统一内核校验句柄 `open_local_checked`（持有 `NoMaterialization`、`SF_DATALESS == 0`、`O_NOFOLLOW_ANY` 与读写前后 stamp 校验），`src/docx.rs` 直接以 `Read + Seek` 流式读取 `ZipArchive` 并跳过 `ppt/media/*`，`.pptx` 支持上限提升至 **256 MiB**（`.docx`/`.xlsx` 为 **64 MiB**，隔离测试 21 MiB 含媒体 `.pptx` 仅 **11.8 ms** / 峰值 RSS **10.7 MiB**），并补齐跨 part 总解压 XML 预算 `32 MiB`。
- **零子进程纯 Rust 旧版 Office & 字幕支持**：新增 `src/legacy_office.rs`，在进程内通过纯 Rust OLE2/CFBF、Word 97–2003 FIB/`Clx`、Excel BIFF8 `SST`+`CONTINUE`、PowerPoint Atoms 与 CoreFoundation 代码页解码支持 **`.doc` / `.xls` / `.ppt` / `.rtf`** 全文提取（拒绝加密与环路畸形包）；同步支持 **`.srt` / `.vtt`** 干净字幕提取（保留 `.transcript.md` 过滤防噪），并在上下文操作中为命中字幕提供无感检测的「打开关联媒体（`.mp4`/`.m4a` 等）」快捷入口。
- **查询级哈希 Frecency + 应用首字母与高频别名**：扩展 `LauncherFrecency` 新增「查询词 + 目标」哈希亲和键（`q:<sha256>`，512 条 LRU 上限，偏好设置零明文路径/查询词）；`LaunchCatalog` 自动生成分词/驼峰首字母（`vsc`、`am`、`wc`、`st`、`it`）并内置常用别名（`ps`、`ai`、`pr`、`ae`、`wx`、`vscode` 等）。
- **AI 工作站 & 序列帧噪声智能标注 + FSEvents 突发合并**：`preview-content-scope` 保持纯目录 SQL 只读扫描并展示 `ai_runtime`、`sequential_frames`、`image_dump` 等局部降噪理由（`obsidian`/`notes`/`vault`/`wiki`/`knowledge` 等知识库目录 `< 5000` 项自动豁免）；`watch` 新增 `BurstCoalescer` 对单父目录 `> 64 events/s` 的高噪写入合并退避（3s 静默 / 10s 强制落盘，普通修改维持 `<= 300 ms` 且未落盘前绝不推进检查点）。

## 0.5.5（build 37）

- **默认噪音与 Python 虚拟环境精准过滤（`scope_policy_v5`）**：默认排除 `/Users/Deleted Users`、`site-packages`/`dist-packages` 与 `*venv*` 变体目录，并通过 PEP 405 `pyvenv.cfg` 真实文件系统标记停止下钻（对云占位目录豁免多余检测）。
- **瞬态文件前置过滤**：在 `Scope::excludes` 剔除 `-wal`/`-shm`/`-journal`/`.heartbeat`/`.part`/`.crdownload`/`~$*`，扫描与 FSEvents `watch` 同步止刷盘，保护内存快照稳定。
- **索引库瘦身（Schema v5）**：`name_fts` 改为关联 `item` 的外部内容表（消除冗余 `name_fts_content` 影子表；新建库即时生效，旧库在 `<= 4 GiB` 且大清理可回收空间 `>= 15%` / `64 MiB` 后自动 `VACUUM` 缩容，更大向量库由 SQLite freelist 复用，避免启动卡顿）。
- **应用与活文件排序校准**：`INSTALLED_APP` 优先匹配 `/Applications` / `/System/Applications` / `~/Applications` 正式应用（去 `.app` 精准命中）；将 `backups`/`retention`/`staging`/`archive`/`作废归档` 等归档目录自然降权让位于活文件。
- **零新增依赖 `.xlsx` / `.pptx` 全文解析**：复用 `zip` + `quick-xml` 支持 Excel 单元格与 PPTX（上限 64 MB）幻灯片及演讲备注提取，设置页统一标注 `Office`（支持 DOCX / XLSX / PPTX）；`>= 64 GB` Mac 内存名称索引预算自动放宽至 512 MiB；中国大陆时区默认选用 `HF-Mirror`。
- **后台语义进展与显存优化**：设置页后台生成语义向量时明确展示进度条与 `已完成 / 上限` 段数；精简文本 `llama-server` 双槽上下文（`--parallel 2 --ctx-size 4096`，保持 `--ubatch-size 2048` 匹配单槽上限并把 500 超长批错兜底映射为 `Unencodable`）并采用更温和的 2.0× 常温 GPU 冷却节流。

## 0.5.4（build 36）

- **后台静音温控与 GPU 占空比节流**：流式后台索引（`--stream`）基于 Darwin `com.apple.system.thermalpressurelevel` 与 IOKit 电源状态自动按批间耗时让出 GPU（交流电常温主动休眠冷却，低电量或温度升至 `Fair`/`Serious` 时进一步放慢或退避），并按 `50ms` 切片响应即时暂停。
- **$O(1)$ 待嵌队列与精简 `llama-server`**：新增触发器维护的 `gemma_pending_chunk` 物化表并采用 `CROSS JOIN` 驱动队列查询，将百倍膨胀库的 SQLite 队列扫描从 `82 ms` 降至 `0.05 ms`（兼容只读旧库回退）；移除无用的 Prompt Cache 与忙等轮询（`--cache-ram 0 --poll 0`），M5 Max 实测常驻内存从 `2.66 GB` 降至 `~1.2 GB`（减半以上）。
- **加速图像编码与图文公平调度**：不透明图片改用 JPEG `0.85` 缩略图传输（透明 PNG 保留 Alpha 通道），在保持每线程 `NoMaterialization` / `SF_DATALESS` / `O_NOFOLLOW_ANY` 安全边界下支持并发解码与双槽图像向量编码；正文（`100` 批）与图像（`16` 批）在后台单线公平轮转推进。

## 0.5.3（build 35）

- 冷启动后台语义索引时优先完成最多 `64` 张（`4` 批）最新图片的视觉向量预热，再继续长队列正文嵌入，让 `鹿` 等视觉检索数秒内即可命中新图。

## 0.5.2（build 34）

- **全自动按时间倒序图像索引与单字视觉召回**：移除强制手动点按前提，安装多模态投影器后按 `mtime DESC` 覆盖索引与 `image_skip` 防死循环跳过机制自动补齐图片向量；主搜索框支持单汉字（如 `鹿`）防抖后补位召回高相关视觉匹配并保留顶部直命中文件名结果。
- **硬件感知动态向量预算 & 社区版更新检测降级**：将固定文本/图像向量上限改为按物理内存比例动态伸缩；`LauncherUpdater` 在正式签名 `.cms` 清单返回 HTTP 404 时严格降级读取伴随 `lumen-update.json`（绝不绕过签名进行无签名原地覆盖）。

## 0.5.1（build 26）

- 修复无边框搜索面板四角阴影与毛玻璃露边，使用圆角连续裁剪与可拉伸圆角遮罩。
- 允许显式加入正文/语义范围的本地已下载云盘文件参与全文与语义索引（仍严格不误下载 `SF_DATALESS` 云端占位文件）；后台语义嵌入在低优先级下与正文提取交替自动续建。
- 取消 `⌘Y`（24 MiB）与空格 Quick Look（128 MiB）文件大小上限，改用原文件 URL 零拷贝/流式预览；支持显式 `⌘Y` 按需同步云端占位文件并显示圆形同步进度环（Esc 可取消）。

## 0.5（build 25）

- 优化结果视觉层次与命中高亮；新增默认关闭的本地私密剪贴板历史。
- 通过 macOS 辅助功能管理窗口；支持按需启用的本地脚本命令与 Apple 快捷指令。
- 热查询采用进程内静态核心，较重的提取器仍独立运行。
- 支持手动检查签名更新，验证失败时原子回滚；提供 Homebrew Cask 发布模板。

## 0.4

- **M1：可靠性。** 搜索面板尊重输入法组字和焦点切换，热键冲突由 macOS 判定。应用模糊匹配和基于成功打开的排序更实用；名称索引默认跳过应用包内部及常见开发缓存。
- **M2：Spotlight 式操作。** 浏览时可按空格快速查看，结果支持拖出本地文件，搜索支持 `kind:`、`ext:` 和路径前缀。加入登录时启动、后台自动名称索引与常用系统操作。
- **M2：统一检索与 SoA。** 一条常驻 `lumen serve` 会话处理名称、全文和批量结果验证。[百万文件基线](benchmarks/v0.4-baseline.md)首次扫描 **45,503.66 ms**，预热 RSS **140,880 KiB（137.58 MiB）**；高选择性热查询 p95（拉丁名称、中文名称、拼音、多词）分别为 **0.328 / 1.195 / 0.961 / 0.342 ms**，包含 CLI 往返，不是界面或全文耗时。
- **M3：流式翻译和问答。** `tr`、`qa` 通过 SSE 逐段显示，兼容单次 JSON 响应；Esc 或编辑查询取消请求，完成后回车复制。
- **M3：简化设置。** 可在「设置 → 快捷链接」启用默认关闭的 `gh`、`wiki` 和 `map`。主应用不再提供「扩展」页或打包扩展辅助程序，独立 Rust crate 与测试保留。
- **M3：整合版的独立语义与多模态工作。** T13 为新建或重建向量采用 f16 存储，并兼容读取 f32。T14 涵盖 HEIC/HEIF、WebP 检索及可选的本地 Apple Vision OCR；不会读取仅云端的占位文件。两项均不属于 T12 启动器清理。

## 0.3.3（build 13）

- 重新打开 Lumen 时，符合条件的已保存索引可先用于查找，结果仍会检查当前访问状态。监听器在后台补查关闭期间的变动。
- 在启动器输入 `?` 可查看命令。用方向键选择，回车把命令填进搜索框。
- 输入 `qa 问题`，回车把问题发送给已选提供商。再次回车复制回答，Esc 取消进行中的请求。到「设置 → 翻译」选择或配置提供商和模型。问答不会搜索网页、附加文件或读取剪贴板。
- 输入 `g 搜索词`，回车用默认浏览器打开 Google。也可以在「设置 → 快捷链接」保存一个带别名的 HTTPS 基础网址和查询参数，再用「别名 搜索词」打开。基础网址不含查询字符串或片段。
- 选中文件时，⌘Y 可在启动器中预览本地图片、已定位的 PDF 命中页和已索引的原文片段。Esc 先关闭预览。云端占位文件不会被下载来预览。
- 按画面搜索在 Apple Silicon 上使用本地 Gemma 2。到「设置 → 索引与隐私 → 图像内容」，选定一个已纳入名称索引的本地目录和本机投影器，再点击「建立或刷新图像索引」。完成后输入 `img 红色帆船` 一类的画面描述。图像索引支持 PNG 和 JPEG，资源要求与校验方式见[离线图像检索](docs/offline-image-search.md)。

正式升级请复用原签名身份和安装路径。步骤见[升级说明](docs/UPGRADING.md)。
