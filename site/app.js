(function () {
  var COPY = {
    zh: {
      pageTitle: "Lumen — macOS & Windows 毫秒全盘搜、本地文件 RAG 与免费离线 AI",
      pageDescription: "Lumen 是专为 macOS（Apple Silicon）与 Windows 11/10 打造的 MIT 开源原生极速启动器：百万文件 ~1 ms 毫秒秒搜、零云端回源本地目录 RAG 与 Markdown 渲染、8GB 低内存档、8 语原生界面、s:/m: 快捷过滤与电池级静音常驻。",
      skip: "跳到主要内容",
      navPlatforms: "双端原生",
      navDemos: "实机演示",
      navPillars: "核心能力",
      navBenchmarks: "性能实测",
      navCoexist: "生态共存",
      navPrivacy: "隐私底线",
      heroBadge: "v0.12.0 · macOS 14+ & Windows 11/10 · 8 语原生 · MIT 开源",
      heroStack: "Rust 共享内核 + macOS AppKit/SwiftUI & Windows Win32/WebView2 原生外壳",
      heroTitle: "macOS 与 Windows 统一原生极速搜索 —— 百万秒搜与可控个人 AI 助手，全免费开源。",
      heroSubtitle: "共享自研 Rust 增量、mmap 与统一词法融合内核，一套热键打通 Apple Silicon macOS 与 Windows 11/10：零阻塞热键唤起、中文双字零重建加速与可中断正文搜索、安全加固 ai 个人助手（快答改文件必先审批/持久 MCP 池/O(1) 流式渲染）、Windows 默认私密剪贴板与单键 Win 唤醒，以及强验签线性更新。",
      ctaDownloadMac: "下载 macOS 版 (.dmg)",
      ctaDownloadWin: "下载 Windows 版 (安装版 / 便携版)",
      ctaRepo: "查看 GitHub 源码",
      copyBtn: "复制命令",
      copyUrlBtn: "复制链接",
      copiedBtn: "已复制",
      winDirectExe: "直下 .exe",
      installCmdMac: "brew install --cask --no-quarantine surfire/tap/lumen",
      installCmdWin: "https://github.com/Surfire/Lumen/releases/latest",
      brewNoteMac: "适用于 Apple Silicon（M1 及以上）与 macOS 14 Sonoma+，支持 App 内原位自动更新（正式版 / 测试版通道）。",
      brewNoteWin: "适用于 Windows 11 / 10（x64，内置 Edge WebView2 Runtime），请从 GitHub Releases 下载免 UAC 每用户安装版（setup.exe）或零残留便携版（portable.zip）。",
      devSigningSummary: "开发者提示：更新后保留辅助功能与目录权限",
      devSigningBody: "从源码本地构建或希望跨版本永久保留 macOS 辅助功能 / 目录授权时，可在源码目录执行一次 scripts/setup-local-signing.sh 配置本地自签名证书。",
      simTryLabel: "试试输入或点击体验：",
      simPresetXm: "拼音秒搜",
      simPresetSize: "大小过滤",
      simPresetQa: "本地 RAG",
      simPresetTr: "划词翻译",
      simPresetWin: "窗口分屏",
      simPlaceholder: "输入拼音 xm、s:>10mb、qa 总结、tr 或 win 21…",
      simKeyOpen: "打开",
      simKeyPreview: "预览",
      simKeyMove: "切换",
      simKeyHelp: "命令",
      simStatus: "1,667,692 项全盘索引 · 0 云端下载",
      platformsTitle: "v0.12.0 双端原生：统一融合排序、中文双字加速、安全默认策略与单键 Win 唤醒",
      platformsLead: "共享同一套 Rust mmap 增量内存索引核、唯一词法/RRF 融合排序、零重建 2 字中文索引与可控 Personal Agent 2.0，双端以原生系统壳对齐交互清晰度与隐私默认边界。",
      platMacTag: "Apple Silicon · macOS 14+",
      platMacTitle: "macOS 原生 AppKit / SwiftUI 体验",
      platMacBody: "零阻塞热键唤起、mmap 冷启 + O(1) 最近文件与二进制 FFI 搜索、实时动态 8 语切换（含已开 AI 窗口）、O(1) 块级冻结流式 Markdown、同名父目录消歧、⌘1–⌘4 快捷胶囊、折叠式系统权限中心与强验签 ECDSA P-256 原位更新。",
      platWinTag: "Windows 11 / 10 · x64",
      platWinTitle: "Windows 原生 Win32 + WebView2 体验",
      platWinBody: "零阻塞唤起 + 单键 Win/RWin 唤醒、全链路 query_gen 防错位防误开、剪贴板历史默认关闭 + 哈希 Frecency、双盘按卷 USN 恢复、PDF [第 N 页 · ] 摘要优先与同名目录消歧、异步 MTA 光栅化 PDF、零 UAC NTFS MFT 与资源管理器空格 QuickLook。",
      demosTitle: "官方导览视频与真实桌面录屏",
      demosLead: "新手建议先花 3 分钟看官方上手导览，也可快速浏览 30 秒发布短片、60 秒深度评测与未经剪辑的真实桌面录屏（macOS 与 Windows 保持一致的键盘心智模型）。",
      film1Badge: "30s · v0.9 发布快览",
      film1Title: "问问你的文件：v0.9.0 30 秒发布短片",
      film1Desc: "30 秒速览本地目录 RAG 问答与 PDF 原页直跳、<1 ms 召回与 0 云端下载、Alfred/Raycast 一键搬家、8 语原生体验、70 MB 低内存档与电池模式 265× 更安静（后台空闲 CPU 平均降低约 265 倍）。",
      film2Badge: "60s · 深度评测",
      film2Title: "全特性演示 · Spotlight 对比 · 品类账单",
      film2Desc: "完整拆解 PDF 命中页琥珀高亮、弹窗 Quick Switch、划词 tr 原位替换、永久短语库、实测 6 倍 p95 对比与隐私安全边界。",
      demo1Title: "打开 / 保存弹窗秒切（Quick Switch）",
      demo1Desc: "在 Chrome、Edge、微信等系统文件弹窗里呼出 Lumen，置顶访达/资源管理器开着的路径或全盘模糊搜目录，回车直切弹窗路径——另存为严格保留原文件名，零剪贴板污染。",
      demo2Title: "划词直通 & ⌘↵ / Ctrl+↵ 原位替换",
      demo2Desc: "支持原生应用、浏览器（含 Edge/Chrome）与 Electron / Antigravity 选区；直敲 tr 翻译后一键原位替换原文。剪贴板仅采纳运行期间 60 秒内新复制，用过或主动剥离即静默。",
      pillarsTitle: "三大核心支柱，把零散效率工具收进一个原生入口",
      pillarsLead: "从找文件、看全文、切弹窗到翻译与搜图，macOS 与 Windows 全部基于统一 Rust 索引核与各自原生系统壳。",
      pillar1Title: "~1 ms 全盘秒搜 & 亚毫秒 s:/m: 过滤",
      pillar1Body: "摆脱系统搜索假死与漏搜。开箱支持全拼、首字母与 s:/m: 结构化过滤补全（0.28–0.42 ms），按 ⌘Y / Ctrl+Y 内嵌预览或按空格弹浮窗（Windows 支持资源管理器空格 QuickLook），渲染 Markdown、无锁防抖 Word、多表 Excel 与连续滚动/命中页高亮 PDF。",
      pillar2Title: "零云端本地 RAG、Quick Switch & 一键迁移",
      pillar2Body: "选中文件夹按 Tab 直接输入 qa 溯源问答（默认 Markdown 渲染、点击 [1] P.12 跳 PDF 原页、扫描件自动附目录清单）；同时支持弹窗秒切与从 Alfred / Raycast 预览确认后一键搬家。",
      pillar3Title: "免费离线 AI、8 语原生与 265× 电池静音",
      pillar3Body: "按地区自动选源一键部署 Gemma 2 或对接本机 oMLX / Ollama，实现离线 qa 问答、tr 划词翻译与 img 搜图；8 种母语原生界面与安装器，配合零轮询电源/温控监听与 EcoQoS 实现双端稳态 0% 空闲 CPU。",
      showcaseCaption: "实机截图：Tab 目录面包屑下钻、上下文操作菜单与 PDF 命中页琥珀色高亮内嵌预览（自动随系统深浅色切换）。",
      benchTitle: "可复现的实测性能，诚实标明内存边界",
      benchLead: "以下核心索引引擎数据在 Apple Silicon（M5 Max · 128 GiB）通过仓库基准脚本实测（macOS 与 Windows 共用同一 Rust 检索核），同时对 16GB / 24GB 机型自动做内存上限保护。",
      stat1Label: "1,667,692 真实磁盘文件拼音/中文命中，空查询 1.75 ms 排空",
      stat2Label: "167 万全盘文件名引擎常驻内存（合成 100 万文件 137.6 MiB）",
      stat3Val: "快 6× p95",
      stat3Label: "冷启动 CLI 7.76 ms 对比 Spotlight mdfind 46.51 ms；GUI 常驻 0.031 ms",
      stat4Label: "699,050 × 768 维紧凑 f16 向量评分（1,024 MiB 向量内存，NEON 38× 加速）",
      memTitle: "8GB / 16GB / 24GB 机型内存与电池静音说明",
      memPill: "三档内存预算 · 后台空闲 CPU 降 265×",
      memBody: "v0.9 新增 Low (<=10 GB) / Balanced / High 三档自适应预算：8GB 低配档 50 万文件热态常驻仅 70.1 MiB（macOS, p50 0.36 ms）/ 42.6 MiB（Windows x64, p50 0.93 ms），167 万真实全盘文件仅 144.7 MiB。开启可选离线语义与搜图后，向量缓存按物理内存档位自动封顶并在闲置时自动卸载；电池或低电量模式下通过零轮询电源/温控监听自动降频暂缓重型索引，实测空闲 CPU 降约 265×（双端稳态 0%）。",
      coexistTitle: "不必二选一：与 Raycast / Alfred / PowerToys 和平共存",
      coexistLead: "不需要推翻你顺手的插件或云端扩展工作流。把专业的事留给各自擅长的入口。",
      coexistOtherTag: "保留 Raycast / Alfred / PowerToys",
      coexistOtherTitle: "继续处理你的云端与商店生态",
      coexistOtherBody: "Linear、Jira、Notion、Figma 与数百款社区扩展照常保留在原有快捷键，完全不用迁移习惯。",
      coexistLumenTag: "绑定 Lumen",
      coexistLumenTitle: "接管全盘文件、弹窗与本地隐私工作流",
      coexistLumenBody: "负责百万级全盘与中文拼音检索、打开/保存弹窗 Quick Switch、Office/PDF 流畅预览、Windows 资源管理器空格 QuickLook、划词翻译替换，以及零外传的本地 AI 问答与搜图。",
      privacyTitle: "4 条写进工程边界的隐私与系统底线",
      privacyLead: "不靠一纸免责声明，所有底线直接锚定在 macOS 与 Windows 内核属性和权限隔离上。",
      priv1Title: "云盘占位文件零偷下载，NAS 不存密码",
      priv1Body: "macOS 经由 NoMaterialization + SF_DATALESS、Windows 经由 OneDrive Recall-On-Data-Access 标记双端严守边界。仅在线云文件只建元数据索引，绝不静默拉取；外置盘与网络共享独立管理且不落盘凭据。",
      priv2Tag: "零遥测 · 100% 本地优先",
      priv2Title: "零账号绑定，无搜索记录上传",
      priv2Body: "没有分析埋点、不收集搜索历史；使用频率偏好仅以本地不可逆哈希记录；AI 翻译与问答仅在你主动回车提交时发往你指定的本机回环或自定义端点。",
      priv3Tag: "密码框硬中止 · 60s 剪贴板",
      priv3Title: "敏感焦点立即退避，告别陈年剪贴板打扰",
      priv3Body: "焦点处于密码框或主流密码管理器敏感标记时立即硬中止，不碰选区也不碰剪贴板；后台仅看变更计数而不偷读正文，只接管运行期间最近 60 秒内新复制的纯文本。",
      priv4Tag: "最小权限 · 按需授权",
      priv4Title: "核心搜索开箱即用，隐私能力默认关闭",
      priv4Body: "全盘检索、文件预览、常用短语、词典与汇率无需额外弹窗；Windows 无需管理员/UAC 即可安装，macOS 通讯录、日历与提醒事项默认全关且零主动 TCC 弹窗。",
      footerBrand: "Lumen v0.12.0 · MIT 开源 · 用 ♥ 与 Gemini 打造",
      footReleases: "下载 Releases",
      footDiscussions: "社区讨论 Discussions",
      footContributing: "贡献指南",
      footChangelog: "更新日志",
      langToggleLabel: "EN",
      langToggleAria: "Switch to English",
      themeToggleAria: "切换浅色或深色外观"
    },
    en: {
      pageTitle: "Lumen — ~1 ms Whole-Disk Search, Local File RAG & Offline AI for macOS & Windows",
      pageDescription: "MIT-licensed native Rust launcher for Apple Silicon macOS and Windows 11/10: ~1 ms whole-disk search, zero-cloud local folder RAG with Markdown rendering, 8GB Low-RAM mode, 8 native languages, s:/m: filters, and battery-quiet idle.",
      skip: "Skip to main content",
      navPlatforms: "Cross-Platform",
      navDemos: "Live Demos",
      navPillars: "Workflows",
      navBenchmarks: "Benchmarks",
      navCoexist: "Coexistence",
      navPrivacy: "Privacy",
      heroBadge: "v0.12.0 · macOS 14+ & Windows 11/10 · 8 Languages · MIT Open Source",
      heroStack: "Shared Rust Core + Native macOS AppKit/SwiftUI & Windows Win32/WebView2",
      heroTitle: "Whole-disk ~1 ms search & Personal AI Agent — 100% open source on macOS & Windows.",
      heroSubtitle: "Powered by one shared Rust incremental, mmap & unified lexical/RRF fusion core across Apple Silicon macOS and Windows 11/10: non-blocking panel wake, zero-rebuild 2-char CJK bigram acceleration & interruptible search, hardened ai Personal Agent (approval-first Quick Ask writes, persistent MCP pool & O(1) streaming), opt-in Windows clipboard & standalone Win key wake, and rollback-proof ECDSA P-256 updates.",
      ctaDownloadMac: "Download for macOS (.dmg)",
      ctaDownloadWin: "Download for Windows (Setup / Portable)",
      ctaRepo: "View Source on GitHub",
      copyBtn: "Copy",
      copyUrlBtn: "Copy URL",
      copiedBtn: "Copied",
      winDirectExe: "Direct .exe",
      installCmdMac: "brew install --cask --no-quarantine surfire/tap/lumen",
      installCmdWin: "https://github.com/Surfire/Lumen/releases/latest",
      brewNoteMac: "Requires Apple Silicon (M1+) and macOS 14 Sonoma+. Supports verified in-place auto-updates on Stable and Prerelease channels.",
      brewNoteWin: "Requires Windows 11 / 10 (x64, built-in Edge WebView2 Runtime). Download the zero-UAC per-user setup.exe or portable ZIP from GitHub Releases.",
      devSigningSummary: "Developer note: preserve Accessibility & folder permissions across updates",
      devSigningBody: "When building from source or keeping macOS Accessibility / folder grants across updates, run scripts/setup-local-signing.sh once from the repo.",
      simTryLabel: "Try live or click a preset:",
      simPresetXm: "Pinyin",
      simPresetSize: "Size Filter",
      simPresetQa: "Local RAG",
      simPresetTr: "Translate",
      simPresetWin: "Window Tile",
      simPlaceholder: "Type xm, s:>10mb, qa 总结, tr, or win 21…",
      simKeyOpen: "Open",
      simKeyPreview: "Preview",
      simKeyMove: "Select",
      simKeyHelp: "Commands",
      simStatus: "1,667,692 indexed files · 0 cloud pulls",
      platformsTitle: "v0.12.0 Native Dual-Platform: Unified Fusion, CJK Bigram Speedup, Safer Defaults & Standalone Win Key",
      platformsLead: "Both platforms share one Rust mmap incremental core, single-source lexical/RRF fusion, zero-rebuild 2-char CJK bigram index, and approval-first Personal Agent 2.0—aligned in native clarity and privacy defaults.",
      platMacTag: "Apple Silicon · macOS 14+",
      platMacTitle: "Native macOS AppKit / SwiftUI",
      platMacBody: "Non-blocking wake, mmap flat cache + O(1) recent files & binary FFI search, live 8-language switching (including open AI window), O(1) frozen-block streaming Markdown, shortest parent disambiguation, ⌘1–⌘4 context pills, collapsible System Permissions card, and ECDSA P-256 signed in-place updates.",
      platWinTag: "Windows 11 / 10 · x64",
      platWinTitle: "Native Windows Win32 + WebView2",
      platWinBody: "Non-blocking wake + standalone Win/RWin hotkey, end-to-end query_gen & expected_id safety, opt-in clipboard history + hashed frecency, per-volume NTFS USN recovery, PDF [Page N · ] snippet priority & parent disambiguation, async MTA PDF viewer, zero-UAC NTFS MFT, and Explorer Space QuickLook.",
      demosTitle: "Release films & real desktop captures",
      demosLead: "Watch the brand-new v0.9.0 30-second Apple-style launch film and 60-second benchmark deep dive, followed by unedited desktop recordings—with aligned keyboard muscle memory across macOS and Windows.",
      film1Badge: "30s · v0.9 Launch Film",
      film1Title: "Ask your files: v0.9.0 30-Second Launch Film",
      film1Desc: "30-second tour of local folder RAG with clickable PDF page jumps, <1 ms recall with 0 cloud downloads, 1-click Alfred/Raycast migration, 8 native languages, 70 MB low-RAM tier, and 265× quieter battery idle (~265× lower idle CPU).",
      film2Badge: "60s · Deep Dive",
      film2Title: "Full Workflows · Spotlight Benchmark · Category Ledger",
      film2Desc: "Complete walkthrough of amber-highlighted PDFs, Open/Save Quick Switch, in-place translation, permanent Snippets, verified 6× faster p95 benchmarks, and hard privacy boundaries.",
      demo1Title: "Open / Save Dialog Quick Switch",
      demo1Desc: "Summon Lumen inside Chrome, Edge, WeChat, or any system file dialog to pin active Finder/Explorer folders or fuzzy-jump across disks—preserving Save-As filenames with zero clipboard pollution.",
      demo2Title: "Selection Pass-Through & ⌘↵ / Ctrl+↵ Replace",
      demo2Desc: "Captures selections across native apps, browsers (incl. Edge/Chrome), and Electron/Antigravity; type tr to translate and replace editable text in place. Clipboard fallback caps to new 60s copies and stays silent once used or cleared.",
      pillarsTitle: "Three flagship pillars in one zero-subscription native bar",
      pillarsLead: "Built from one shared Rust index core with native AppKit/SwiftUI on macOS and native Win32/WebView2 on Windows—no bloated Electron runtime.",
      pillar1Title: "~1 ms Whole-Disk Search & Sub-ms s:/m: Filters",
      pillar1Body: "No OS search stalls. Built-in Chinese pinyin, shorthand aliases, and 0.28–0.42 ms s:/m: filters with live Tab autocomplete pair with ⌘Y / Ctrl+Y inline preview, Space floating preview, and Windows Explorer QuickLook across Markdown, Word, multi-sheet Excel, and PDF.",
      pillar2Title: "Zero-Cloud Local RAG, Quick Switch & 1-Click Migration",
      pillar2Body: "Press Tab on any folder and type qa for grounded Markdown answers (clickable [1] P.12 PDF jumps + automatic scanned/photo inventory), jump folders inside Open/Save sheets, and migrate from Alfred or Raycast with preview confirmation.",
      pillar3Title: "Free Offline AI, 8 Languages & 265× Quieter Battery",
      pillar3Body: "Region-aware 1-click Gemma 2 setup or local oMLX/Ollama endpoints power offline qa, tr translation, and img visual search across 8 native languages—while zero-polling power/thermal monitors and EcoQoS hold 0% steady idle CPU on battery.",
      showcaseCaption: "Live capture: Tab folder breadcrumb scoping, context actions, and inline amber-highlighted PDF preview (automatically follows Light/Dark mode).",
      benchTitle: "Verified benchmarks with honest memory limits",
      benchLead: "Core Rust engine metrics recorded on Apple Silicon (M5 Max · 128 GiB) via repository benchmark scripts (shared across macOS and Windows), with automatic physical-RAM scaling for 16GB and 24GB systems.",
      stat1Label: "Lookup latency across 1,667,692 real disk items; empty misses drain in 1.75 ms",
      stat2Label: "Resident RAM for the 1.67M filename engine (137.6 MiB for 1M synthetic APFS files)",
      stat3Val: "6× faster p95",
      stat3Label: "Cold CLI 7.76 ms vs Spotlight mdfind 46.51 ms; persistent GUI IPC runs at 0.031 ms",
      stat4Label: "Compact f16 scoring over 699,050 × 768 vectors (1,024 MiB RAM, 38× NEON speedup)",
      memTitle: "Memory & Battery Silence Across 8GB / 16GB / 24GB Machines",
      memPill: "3 RAM Tiers · 265× Quieter Idle",
      memBody: "v0.9 introduces Low (<=10 GiB), Balanced, and High adaptive budgets: 500K files fit inside 70.1 MiB on macOS (0.36 ms p50) and 42.6 MiB on Windows x64 (0.93 ms p50), while 1.67M real files stay in 144.7 MiB. Optional offline vector caches scale to host RAM and auto-unload when idle; zero-polling OS power & thermal observers plus EcoQoS cut idle watcher CPU by ~265× (0% steady idle on both OSes).",
      coexistTitle: "Keep Raycast, Alfred, or PowerToys—run side by side",
      coexistLead: "You do not have to abandon your SaaS integrations. Let each launcher handle what it does best.",
      coexistOtherTag: "Keep Raycast / Alfred / PowerToys",
      coexistOtherTitle: "SaaS workflows & extension ecosystem",
      coexistOtherBody: "Keep Linear, Jira, Notion, Figma, and hundreds of cloud integrations on your existing hotkey without breaking muscle memory.",
      coexistLumenTag: "Bind Lumen",
      coexistLumenTitle: "Whole-disk files, Quick Switch & local AI",
      coexistLumenBody: "Use Lumen for ~1 ms whole-disk and pinyin search, Open/Save dialog jumping, fluid Office/PDF previews, Windows Explorer Space QuickLook, cross-app translation, and private offline AI.",
      privacyTitle: "Four hard privacy boundaries enforced in code",
      privacyLead: "Anchored in macOS and Windows kernel attributes and process isolation—not just promises in a privacy policy.",
      priv1Title: "Zero silent cloud pulls & zero stored NAS passwords",
      priv1Body: "Enforces NoMaterialization + SF_DATALESS on macOS and OneDrive Recall-On-Data-Access checks on Windows. Online-only placeholders are indexed strictly by metadata without silent downloads; external drives and network shares stay isolated without saving credentials.",
      priv2Tag: "Zero Telemetry · Local-First",
      priv2Title: "No accounts, tracking, or query uploads",
      priv2Body: "Zero analytics or search logging. Query affinity stores irreversible local hashes only, and tr/qa prompts leave your machine only when you press Return against an endpoint you configured.",
      priv3Tag: "Password Hard-Abort · 60s Clipboard",
      priv3Title: "Aborts on password fields, avoids stale clipboard spam",
      priv3Body: "Focused password fields and password-manager markers hard-abort before touching selection or clipboard. Background checks inspect only change counts—never reading text—and cap fallback to 60s-fresh copies.",
      priv4Tag: "Minimal Permissions · Opt-In",
      priv4Title: "Instant file search; privacy integrations off by default",
      priv4Body: "Search, previews, Snippets, Dictionary, and FX math work immediately with zero permission prompts. Windows installs per-user with zero UAC; macOS Contacts/Calendar/Reminders ship off by default.",
      footerBrand: "Lumen v0.12.0 · MIT License · Built with ♥ and Gemini",
      footReleases: "Releases",
      footDiscussions: "Discussions",
      footContributing: "Contributing",
      footChangelog: "Changelog",
      langToggleLabel: "中文",
      langToggleAria: "切换到简体中文",
      themeToggleAria: "Toggle light or dark appearance"
    }
  };

  var root = document.documentElement;
  var langToggle = document.getElementById("lang-toggle");
  var langToggleLabel = document.getElementById("lang-toggle-label");
  var themeToggle = document.getElementById("theme-toggle");
  var copyBtn = document.getElementById("copy-brew-btn");
  var copyLabel = document.getElementById("copy-brew-label");
  var brewCmd = document.getElementById("brew-command");
  var installPrompt = document.getElementById("install-prompt");
  var installNote = document.getElementById("install-note");
  var winExeCta = document.getElementById("win-exe-cta");
  var macDevNote = document.getElementById("mac-dev-note");
  var platformTabs = document.querySelectorAll(".platform-tab");
  var previewImg = document.getElementById("search-preview-img");
  var darkQuery = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;
  var copyTimer = null;
  var activePlatform = /Win/i.test(navigator.platform || navigator.userAgent || "") ? "windows" : "macos";

  function syncInstallBox() {
    var dict = COPY[resolveLang()] || COPY.zh;
    var isWin = activePlatform === "windows";
    platformTabs.forEach(function (tab) {
      var selected = tab.dataset.platform === activePlatform;
      tab.classList.toggle("is-active", selected);
      tab.setAttribute("aria-selected", selected ? "true" : "false");
    });
    if (installPrompt) installPrompt.textContent = isWin ? "↗" : "$";
    if (brewCmd) brewCmd.textContent = isWin ? dict.installCmdWin : dict.installCmdMac;
    if (installNote) installNote.textContent = isWin ? dict.brewNoteWin : dict.brewNoteMac;
    if (winExeCta) winExeCta.hidden = !isWin;
    if (macDevNote) macDevNote.hidden = isWin;
    if (copyLabel && (!copyBtn || !copyBtn.classList.contains("copied"))) {
      copyLabel.textContent = isWin ? dict.copyUrlBtn : dict.copyBtn;
    }
  }

  function resolveLang() {
    if (root.dataset.lang === "zh" || root.dataset.lang === "en") {
      return root.dataset.lang;
    }
    return /^zh\b/i.test(navigator.language || "") ? "zh" : "en";
  }

  function resolveTheme() {
    if (root.dataset.theme === "dark" || root.dataset.theme === "light") {
      return root.dataset.theme;
    }
    return darkQuery && darkQuery.matches ? "dark" : "light";
  }

  function syncThemeMedia() {
    if (!previewImg) return;
    var isDark = resolveTheme() === "dark";
    previewImg.setAttribute("src", isDark ? previewImg.dataset.srcDark : previewImg.dataset.srcLight);
  }

  function applyLang(lang) {
    var dict = COPY[lang] || COPY.zh;
    root.dataset.lang = lang;
    root.lang = lang === "zh" ? "zh-CN" : "en";
    document.title = dict.pageTitle;
    var metaDesc = document.querySelector('meta[name="description"]');
    if (metaDesc) metaDesc.setAttribute("content", dict.pageDescription);

    document.querySelectorAll("[data-i18n]").forEach(function (el) {
      var key = el.dataset.i18n;
      if (Object.prototype.hasOwnProperty.call(dict, key)) {
        el.textContent = dict[key];
      }
    });

    document.querySelectorAll("img[data-src-zh][data-src-en]").forEach(function (img) {
      img.setAttribute("src", lang === "zh" ? img.dataset.srcZh : img.dataset.srcEn);
    });

    document.querySelectorAll("video[data-src-zh][data-src-en]").forEach(function (video) {
      var nextSrc = lang === "zh" ? video.dataset.srcZh : video.dataset.srcEn;
      var nextPoster = lang === "zh" ? video.dataset.posterZh : video.dataset.posterEn;
      if (nextPoster) video.setAttribute("poster", nextPoster);
      if (video.getAttribute("src") !== nextSrc) {
        video.pause();
        video.setAttribute("src", nextSrc);
        video.load();
      }
    });

    if (lang !== "zh") {
      document.querySelectorAll('[data-lang-only="zh"] video').forEach(function (video) {
        video.pause();
      });
    }

    document.querySelectorAll("[data-alt-zh][data-alt-en]").forEach(function (el) {
      var altText = lang === "zh" ? el.dataset.altZh : el.dataset.altEn;
      if (el.tagName === "VIDEO") {
        el.setAttribute("aria-label", altText);
      } else {
        el.setAttribute("alt", altText);
      }
    });

    if (langToggleLabel) langToggleLabel.textContent = dict.langToggleLabel;
    if (langToggle) langToggle.setAttribute("aria-label", dict.langToggleAria);
    if (themeToggle) themeToggle.setAttribute("aria-label", dict.themeToggleAria);
    if (copyBtn && copyBtn.classList.contains("copied") && copyLabel) {
      copyLabel.textContent = dict.copiedBtn;
    }
    syncInstallBox();
    if (simInput) simInput.placeholder = dict.simPlaceholder;
    renderSimulator();
    try {
      localStorage.setItem("lumen-lang", lang);
    } catch (e) {}
  }

  platformTabs.forEach(function (tab) {
    tab.addEventListener("click", function () {
      activePlatform = tab.dataset.platform === "windows" ? "windows" : "macos";
      syncInstallBox();
    });
  });

  if (langToggle) {
    langToggle.addEventListener("click", function () {
      var next = resolveLang() === "zh" ? "en" : "zh";
      applyLang(next);
    });
  }

  if (themeToggle) {
    themeToggle.addEventListener("click", function () {
      var next = resolveTheme() === "dark" ? "light" : "dark";
      root.dataset.theme = next;
      try {
        localStorage.setItem("lumen-theme", next);
      } catch (e) {}
      syncThemeMedia();
    });
  }

  if (darkQuery && typeof darkQuery.addEventListener === "function") {
    darkQuery.addEventListener("change", syncThemeMedia);
  }

  if (copyBtn && brewCmd && copyLabel) {
    copyBtn.addEventListener("click", function () {
      var text = brewCmd.textContent.trim();
      var done = function () {
        var dict = COPY[resolveLang()] || COPY.zh;
        copyBtn.classList.add("copied");
        copyLabel.textContent = dict.copiedBtn;
        if (copyTimer) clearTimeout(copyTimer);
        copyTimer = setTimeout(function () {
          var current = COPY[resolveLang()] || COPY.zh;
          copyBtn.classList.remove("copied");
          copyLabel.textContent = activePlatform === "windows" ? current.copyUrlBtn : current.copyBtn;
        }, 1800);
      };

      if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
        navigator.clipboard.writeText(text).then(done).catch(function () {
          fallbackCopy(text);
          done();
        });
      } else {
        fallbackCopy(text);
        done();
      }
    });
  }

  function fallbackCopy(text) {
    var textarea = document.createElement("textarea");
    textarea.value = text;
    textarea.setAttribute("readonly", "");
    textarea.style.position = "fixed";
    textarea.style.opacity = "0";
    document.body.appendChild(textarea);
    textarea.select();
    try {
      document.execCommand("copy");
    } catch (e) {}
    document.body.removeChild(textarea);
  }

  /* Interactive 0.8ms Hero Command Bar Simulator */
  var simInput = document.getElementById("sim-input");
  var simResults = document.getElementById("sim-results");
  var simPreview = document.getElementById("sim-preview");
  var simLatency = document.getElementById("sim-latency");
  var simClear = document.getElementById("sim-clear");
  var simChips = document.querySelectorAll(".sim-chip");
  var simSelectedIndex = 0;
  var simActiveItems = [];

  var SIM_CORPUS = [
    {
      id: "xm-pdf",
      keywords: "xm xiamen xiangmu 厦门 项目 方案 pdf",
      icon: "PDF",
      title: { zh: "厦门湾跨海项目架构方案_v3.pdf", en: "Xiamen_Bay_Project_Architecture_v3.pdf" },
      sub: { zh: "~/Documents/Projects/2026-Q2", en: "~/Documents/Projects/2026-Q2" },
      badge: { zh: "相关原文", en: "Related Excerpt" },
      tag: { zh: "第 12 页 · PDF", en: "Page 12 · PDF" },
      previewTitle: { zh: "厦门湾跨海项目架构方案_v3.pdf", en: "Xiamen_Bay_Project_Architecture_v3.pdf" },
      previewHtml: {
        zh: "<h4>3.2 厦门段低延迟同步与离线容灾</h4><p class=\"sim-preview-excerpt\">全量元数据索引常驻内存 <mark>144.7 MiB</mark>，针对<mark>厦门</mark>本地节点实现 <mark>0.79 ms</mark> 拼音首字母命中，云端占位文件严格零静默拉取。</p>",
        en: "<h4>3.2 Xiamen Low-Latency Local Sync</h4><p class=\"sim-preview-excerpt\">Resident filename index stays within <mark>144.7 MiB</mark>, returning <mark>Xiamen</mark> pinyin &amp; prefix hits in <mark>0.79 ms</mark> with zero silent cloud materialization.</p>"
      },
      meta: ["4.8 MB", "2026-04-02", "SF_DATALESS safe"]
    },
    {
      id: "xm-md",
      keywords: "xm xiangmu 项目 复盘 notes markdown md",
      icon: "MD",
      title: { zh: "项目里程碑复盘-Q2.md", en: "Project_Milestone_Retro_Q2.md" },
      sub: { zh: "~/Work/Notes/Quarterly", en: "~/Work/Notes/Quarterly" },
      badge: null,
      tag: { zh: "Markdown · 实时排版", en: "Markdown · Native" },
      previewTitle: { zh: "项目里程碑复盘-Q2.md", en: "Project_Milestone_Retro_Q2.md" },
      previewHtml: {
        zh: "<h4>Q2 项目核心交付</h4><p class=\"sim-preview-excerpt\">已完成 <mark>项目</mark> 全盘索引器重构：冷启动 p95 降至 7.76 ms，较 Spotlight 快 6×；电池空闲 CPU 降低约 265×。</p>",
        en: "<h4>Q2 Key Deliverables</h4><p class=\"sim-preview-excerpt\">Completed the <mark>project</mark> core indexer refactor: cold CLI p95 at 7.76 ms (6× faster than Spotlight) and 265× lower idle CPU on battery.</p>"
      },
      meta: ["42 KB", "Today 14:20", "UTF-8"]
    },
    {
      id: "xm-xlsx",
      keywords: "xm xiangmu 预算 budget excel xlsx 表格",
      icon: "XLS",
      title: { zh: "项目成本与算力预算_2026.xlsx", en: "Project_Budget_2026.xlsx" },
      sub: { zh: "~/Documents/Finance", en: "~/Documents/Finance" },
      badge: null,
      tag: { zh: "3 个工作表 · XLSX", en: "3 Sheets · XLSX" },
      previewTitle: { zh: "项目成本与算力预算_2026.xlsx", en: "Project_Budget_2026.xlsx" },
      previewHtml: {
        zh: "<h4>Sheet 1 · 本地推理成本对比</h4><p class=\"sim-preview-excerpt\">本地 Gemma 2 + NEON 向量检索月度 API 支出 <strong>¥0</strong>，支持离线 <mark>项目</mark> 目录溯源问答。</p>",
        en: "<h4>Sheet 1 · Local Inference Cost</h4><p class=\"sim-preview-excerpt\">Local Gemma 2 + NEON vector scoring runs at <strong>$0/mo</strong> API cost with full offline <mark>project</mark> folder Q&amp;A.</p>"
      },
      meta: ["1.2 MB", "Yesterday", "Multi-sheet"]
    },
    {
      id: "big-video",
      keywords: "s:>10mb size 大小 视频 demo mp4 mov",
      sizeMb: 84,
      icon: "MOV",
      title: { zh: "Lumen_v0.11_实机录屏_4K.mov", en: "Lumen_v0.11_Desktop_Capture_4K.mov" },
      sub: { zh: "~/Movies/Releases · 84.2 MB", en: "~/Movies/Releases · 84.2 MB" },
      badge: { zh: "84.2 MB", en: "84.2 MB" },
      tag: { zh: "s:>10mb · 0.31 ms", en: "s:>10mb · 0.31 ms" },
      previewTitle: { zh: "Lumen_v0.12_实机录屏_4K.mov", en: "Lumen_v0.12_Desktop_Capture_4K.mov" },
      previewHtml: {
        zh: "<h4>结构化大小过滤命中</h4><p>通过 <code>s:&gt;10mb</code> 亚毫秒筛选大体积素材，支持叠加 <code>m:7d</code>（最近 7 天）与 <code>kind:video</code>。</p>",
        en: "<h4>Sub-Millisecond Size Filter</h4><p>Filtered instantly via <code>s:&gt;10mb</code>. Combine with <code>m:7d</code> (modified in 7 days) or <code>kind:video</code>.</p>"
      },
      meta: ["84.2 MB", "3840×2160", "60 fps"]
    },
    {
      id: "big-dmg",
      keywords: "s:>10mb size dmg installer 安装包",
      sizeMb: 28,
      icon: "DMG",
      title: { zh: "Lumen-0.12.0-macos-arm64.dmg", en: "Lumen-0.12.0-macos-arm64.dmg" },
      sub: { zh: "~/Downloads · 28.4 MB", en: "~/Downloads · 28.4 MB" },
      badge: { zh: "28.4 MB", en: "28.4 MB" },
      tag: { zh: "s:>10mb · 安装包", en: "s:>10mb · Disk Image" },
      previewTitle: { zh: "Lumen-0.12.0-macos-arm64.dmg", en: "Lumen-0.12.0-macos-arm64.dmg" },
      previewHtml: {
        zh: "<h4>原生双端体积对比</h4><p>Rust + AppKit/SwiftUI 原生安装包仅 <strong>28.4 MB</strong>，告别 Electron 动辄 200+ MB 的运行开销。</p>",
        en: "<h4>Native Footprint</h4><p>Rust + AppKit/SwiftUI bundle weighs just <strong>28.4 MB</strong>—no 200+ MB Electron runtime.</p>"
      },
      meta: ["28.4 MB", "Apple Silicon", "MIT"]
    },
    {
      id: "big-pdf",
      keywords: "s:>10mb size pdf report 报告 设计",
      sizeMb: 16,
      icon: "PDF",
      title: { zh: "2026_产品设计规范全集.pdf", en: "2026_Design_System_Spec.pdf" },
      sub: { zh: "~/Documents/Design · 16.5 MB", en: "~/Documents/Design · 16.5 MB" },
      badge: { zh: "16.5 MB", en: "16.5 MB" },
      tag: { zh: "148 页 · PDF", en: "148 Pages · PDF" },
      previewTitle: { zh: "2026_产品设计规范全集.pdf", en: "2026_Design_System_Spec.pdf" },
      previewHtml: {
        zh: "<h4>40/60 无缝玻璃预览</h4><p>内嵌预览自动扩展至 960pt 宽画幅，PDF 命中页直接琥珀色高亮定位。</p>",
        en: "<h4>40/60 Seamless Glass Preview</h4><p>Inline preview widens to 960pt with instant amber highlighting on matched PDF pages.</p>"
      },
      meta: ["16.5 MB", "148 pages", "Indexed"]
    }
  ];

  function escapeHtml(str) {
    return String(str).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  }

  function highlightText(text, query) {
    var safe = escapeHtml(text);
    var clean = query.trim();
    if (!clean || clean.indexOf(":") !== -1 || /^(qa|tr|win)\b/i.test(clean)) return safe;
    var parts = clean.split(/\s+/).filter(function (p) { return p.length >= 1; });
    if (!parts.length) return safe;
    // Highlight literal matches, or highlight 厦门/项目 for xm demo
    if (clean.toLowerCase() === "xm") {
      return safe.replace(/(厦门|项目|Xiamen|Project)/gi, "<mark>$1</mark>");
    }
    var escaped = parts.map(function (p) { return p.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"); });
    var re = new RegExp("(" + escaped.join("|") + ")", "gi");
    return safe.replace(re, "<mark>$1</mark>");
  }

  function buildSimScenario(rawQuery, lang) {
    var q = (rawQuery || "").trim();
    var lower = q.toLowerCase();

    if (/^qa(\s|$)/i.test(lower)) {
      return {
        latency: "4.20 ms RAG",
        items: [
          {
            icon: "AI",
            title: lang === "zh" ? "本地目录 RAG 溯源总结" : "Local Folder RAG Summary",
            sub: lang === "zh" ? "作用域：~/Documents/Projects · 零云端回源" : "Scope: ~/Documents/Projects · Zero Cloud",
            badge: "Local AI",
            tag: lang === "zh" ? "Gemma 2 · 离线" : "Gemma 2 · Offline",
            previewTitle: lang === "zh" ? "基于 3 份本地文档的溯源回答" : "Grounded Answer from 3 Local Docs",
            previewHtml: lang === "zh"
              ? "<h4>核心结论</h4><p>1. 全盘索引内存稳定在 <strong>144.7 MiB</strong>，百万文件拼音检索 p50 为 <strong>0.79 ms</strong> <span class=\"sim-cite\">[1] P.12</span>。</p><p>2. 所有仅在线云盘文件通过 <code>SF_DATALESS</code> 硬隔离，零静默下载 <span class=\"sim-cite\">[2] P.4</span>。</p>"
              : "<h4>Key Takeaways</h4><p>1. Filename index holds at <strong>144.7 MiB</strong> with <strong>0.79 ms</strong> p50 lookup across 1.67M files <span class=\"sim-cite\">[1] P.12</span>.</p><p>2. Online-only cloud files are strictly skipped via <code>SF_DATALESS</code> with zero silent downloads <span class=\"sim-cite\">[2] P.4</span>.</p>",
            meta: ["[1] 厦门湾方案_v3.pdf P.12", "[2] 隐私边界.md", "0 bytes uploaded"]
          },
          {
            icon: "PDF",
            title: lang === "zh" ? "引用 [1] 厦门湾跨海项目架构方案_v3.pdf" : "Citation [1] Xiamen_Bay_Project_Architecture_v3.pdf",
            sub: lang === "zh" ? "点击直跳第 12 页琥珀高亮" : "Click to jump directly to Page 12",
            badge: "P.12",
            tag: lang === "zh" ? "第 12 页 · 原文" : "Page 12 · Source",
            previewTitle: lang === "zh" ? "引用原文 · 第 12 页" : "Cited Excerpt · Page 12",
            previewHtml: lang === "zh"
              ? "<p class=\"sim-preview-excerpt\">“全量元数据索引常驻内存 <mark>144.7 MiB</mark>，针对本地节点实现 <mark>0.79 ms</mark> 拼音首字母命中。”</p>"
              : "<p class=\"sim-preview-excerpt\">\"Resident metadata index stays within <mark>144.7 MiB</mark>, delivering <mark>0.79 ms</mark> pinyin &amp; prefix lookups locally.\"</p>",
            meta: ["Local PDF", "Amber Highlight", "⌘Y Inline"]
          }
        ]
      };
    }

    if (/^tr(\s|$)/i.test(lower)) {
      var customText = q.replace(/^tr\s*/i, "").trim();
      return {
        latency: "18 ms local",
        items: [
          {
            icon: "译",
            title: lang === "zh" ? "划词直通翻译 · ⌘↵ 原位替换" : "Selection Translation · ⌘↵ Replace",
            sub: customText || (lang === "zh" ? "已捕获选区：Zero silent cloud pulls, sub-ms local search." : "Captured selection: 零云端偷下载，亚毫秒本地全盘搜。"),
            badge: "⌘↵",
            tag: lang === "zh" ? "英 → 中 · 本机模型" : "ZH → EN · Local",
            previewTitle: lang === "zh" ? "即时翻译结果" : "Instant Translation",
            previewHtml: lang === "zh"
              ? "<h4>原文（来自当前应用选区）</h4><p>" + escapeHtml(customText || "Zero silent cloud pulls, sub-millisecond local search.") + "</p><h4>译文</h4><p><strong>" + (customText ? "（本机模型实时翻译）" + escapeHtml(customText) : "零云端静默拉取，亚毫秒级本地全盘检索。") + "</strong></p>"
              : "<h4>Source (Active App Selection)</h4><p>" + escapeHtml(customText || "零云端静默拉取，亚毫秒级本地全盘检索。") + "</p><h4>Translation</h4><p><strong>" + (customText ? "(Local model live translation) " + escapeHtml(customText) : "Zero silent cloud pulls, sub-millisecond local whole-disk search.") + "</strong></p>",
            meta: ["↵ Copy", "⌘↵ Replace in Place", "Password-field safe"]
          }
        ]
      };
    }

    if (/^win(\s|$)/i.test(lower)) {
      var layouts = [
        {
          icon: "◧",
          title: lang === "zh" ? "左侧 2/3 分屏（2:1）" : "Left Two-Thirds (2:1)",
          sub: lang === "zh" ? "适合代码编辑器 + 右侧预览/文档" : "Ideal for IDE + side preview/docs",
          badge: "2:1",
          ratio: [66, 34],
          active: 0
        },
        {
          icon: "◨",
          title: lang === "zh" ? "右侧 1/3 分屏（1:2）" : "Right One-Third (1:2)",
          sub: lang === "zh" ? "适合终端、AI 助手或参考文档" : "Ideal for terminal, AI chat, or docs",
          badge: "1:2",
          ratio: [66, 34],
          active: 1
        },
        {
          icon: "▣",
          title: lang === "zh" ? "居中聚焦（70% 宽）" : "Center Focus (70%)",
          sub: lang === "zh" ? "超宽屏阅读与写作黄金比例" : "Ultrawide reading & writing sweet spot",
          badge: "70%",
          ratio: [15, 70, 15],
          active: 1
        }
      ];
      return {
        latency: "0.12 ms AX",
        items: layouts.map(function (l) {
          var panes = l.ratio.map(function (pct, idx) {
            var cls = idx === l.active ? "sim-win-pane is-active" : "sim-win-pane";
            return "<div class=\"" + cls + "\" style=\"flex:" + pct + "\">" + (idx === l.active ? (lang === "zh" ? "当前窗口" : "Active") : pct + "%") + "</div>";
          }).join("");
          return {
            icon: l.icon,
            title: l.title,
            sub: l.sub,
            badge: l.badge,
            tag: "win 21",
            previewTitle: l.title,
            previewHtml: "<div class=\"sim-win-stage\">" + panes + "</div><p style=\"margin-top:10px;font-size:12.5px;color:var(--ink-3)\">" + escapeHtml(l.sub) + "</p>",
            meta: ["↵ Apply Layout", "Multi-display aware", "Zero background daemon"]
          };
        })
      };
    }

    if (/^(s|size):/i.test(lower)) {
      var big = SIM_CORPUS.filter(function (c) { return c.sizeMb && c.sizeMb >= 10; });
      return {
        latency: "0.31 ms",
        items: big.map(function (c) {
          return {
            icon: c.icon,
            title: c.title[lang],
            sub: c.sub[lang],
            badge: c.badge ? c.badge[lang] : null,
            tag: c.tag[lang],
            previewTitle: c.previewTitle[lang],
            previewHtml: c.previewHtml[lang],
            meta: c.meta
          };
        })
      };
    }

    var filtered = SIM_CORPUS.filter(function (c) {
      if (!lower) return true;
      var hay = (c.keywords + " " + c.title.zh + " " + c.title.en + " " + c.sub.zh).toLowerCase();
      return lower.split(/\s+/).every(function (tok) { return hay.indexOf(tok) !== -1; });
    });

    if (!filtered.length) {
      return {
        latency: "0.42 ms",
        items: [
          {
            icon: "?",
            title: lang === "zh" ? "未命中演示样本 — 试试 xm / s:>10mb / qa 总结 / tr / win 21" : "No demo match — try xm / s:>10mb / qa 总结 / tr / win 21",
            sub: lang === "zh" ? "真实客户端支持全盘 167 万文件拼音与全文秒搜" : "Real app searches 1.67M local files with pinyin & full-text",
            badge: null,
            tag: "Demo",
            previewTitle: lang === "zh" ? "快捷语法参考" : "Quick Syntax Reference",
            previewHtml: lang === "zh"
              ? "<p>点击上方预设标签，或输入 <code>xm</code>、<code>s:&gt;10mb</code>、<code>qa 总结</code>、<code>tr</code>、<code>win 21</code> 立即体验。</p>"
              : "<p>Click any preset chip above, or type <code>xm</code>, <code>s:&gt;10mb</code>, <code>qa 总结</code>, <code>tr</code>, or <code>win 21</code>.</p>",
            meta: ["0.79 ms p50", "macOS & Windows"]
          }
        ]
      };
    }

    return {
      latency: lower === "xm" ? "0.79 ms" : "0.64 ms",
      items: filtered.map(function (c) {
        return {
          icon: c.icon,
          title: c.title[lang],
          sub: c.sub[lang],
          badge: c.badge ? c.badge[lang] : null,
          tag: c.tag[lang],
          previewTitle: c.previewTitle[lang],
          previewHtml: c.previewHtml[lang],
          meta: c.meta
        };
      })
    };
  }

  function renderSimulatorPreview() {
    if (!simPreview || !simActiveItems.length) return;
    var item = simActiveItems[simSelectedIndex] || simActiveItems[0];
    var metaHtml = (item.meta || []).map(function (m) {
      return "<span class=\"sim-meta-pill\">" + escapeHtml(m) + "</span>";
    }).join("");
    simPreview.innerHTML =
      "<div class=\"sim-preview-head\">" +
        "<span class=\"sim-preview-title\">" + escapeHtml(item.previewTitle) + "</span>" +
        "<span class=\"sim-preview-tag\">" + escapeHtml(item.tag) + "</span>" +
      "</div>" +
      "<div class=\"sim-preview-card\">" + item.previewHtml + "</div>" +
      "<div class=\"sim-meta-row\">" + metaHtml + "</div>";
  }

  function renderSimulator() {
    if (!simInput || !simResults || !simPreview) return;
    var lang = resolveLang();
    var q = simInput.value;
    var scenario = buildSimScenario(q, lang);
    simActiveItems = scenario.items;
    if (simSelectedIndex >= simActiveItems.length) simSelectedIndex = 0;
    if (simLatency) simLatency.textContent = scenario.latency;

    simChips.forEach(function (chip) {
      chip.classList.toggle("is-active", (chip.dataset.simQuery || "").toLowerCase() === q.trim().toLowerCase());
    });

    simResults.innerHTML = simActiveItems.map(function (item, idx) {
      var selected = idx === simSelectedIndex;
      return (
        "<button type=\"button\" class=\"sim-row" + (selected ? " is-selected" : "") + "\" role=\"option\" aria-selected=\"" + (selected ? "true" : "false") + "\" data-sim-idx=\"" + idx + "\">" +
          "<span class=\"sim-row-icon\" aria-hidden=\"true\">" + escapeHtml(item.icon) + "</span>" +
          "<span class=\"sim-row-main\">" +
            "<span class=\"sim-row-top\">" +
              "<span class=\"sim-row-title\">" + highlightText(item.title, q) + "</span>" +
              (item.badge ? "<span class=\"sim-badge\">" + escapeHtml(item.badge) + "</span>" : "") +
            "</span>" +
            "<span class=\"sim-row-sub\">" + escapeHtml(item.sub) + "</span>" +
          "</span>" +
        "</button>"
      );
    }).join("");

    simResults.querySelectorAll(".sim-row").forEach(function (btn) {
      btn.addEventListener("click", function () {
        simSelectedIndex = Number(btn.dataset.simIdx) || 0;
        renderSimulator();
      });
    });

    renderSimulatorPreview();
  }

  if (simInput) {
    simInput.addEventListener("input", function () {
      simSelectedIndex = 0;
      renderSimulator();
    });
    simInput.addEventListener("keydown", function (e) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        if (simActiveItems.length) {
          simSelectedIndex = (simSelectedIndex + 1) % simActiveItems.length;
          renderSimulator();
        }
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        if (simActiveItems.length) {
          simSelectedIndex = (simSelectedIndex - 1 + simActiveItems.length) % simActiveItems.length;
          renderSimulator();
        }
      } else if (e.key === "Escape") {
        simInput.value = "";
        simSelectedIndex = 0;
        renderSimulator();
      }
    });
  }

  if (simClear && simInput) {
    simClear.addEventListener("click", function () {
      simInput.value = "";
      simSelectedIndex = 0;
      renderSimulator();
      simInput.focus();
    });
  }

  simChips.forEach(function (chip) {
    chip.addEventListener("click", function () {
      if (!simInput) return;
      simInput.value = chip.dataset.simQuery || "";
      simSelectedIndex = 0;
      renderSimulator();
      simInput.focus();
    });
  });

  applyLang(resolveLang());
  syncThemeMedia();
})();
