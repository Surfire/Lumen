(function () {
  var SUPPORTED_LANGS = ["en", "zh-CN", "zh-TW", "ja", "ko", "de", "fr", "es", "pt-BR"];

  var EN_COPY = {
    pageTitle: "Lumen — Millisecond Whole-Disk Search, Quick Switch & Offline AI (macOS · Windows)",
    pageDescription: "MIT open-source native Rust launcher. 0.79 ms across 1.67M files, 70.1 MiB RAM on macOS / 42.6 MiB on Windows, Open/Save Quick Switch, and offline PDF RAG.",
    skip: "Skip to main content",
    langSelectLabel: "Language",
    navDemos: "Demos",
    navDownload: "Download",
    navBenchmarks: "Benchmarks",
    navPrivacy: "Privacy",
    navDocs: "Docs",
    heroBadge: "v0.13.1 · macOS 14+ Universal & Windows 10/11 · MIT Open Source",
    benchRankBadge: "Benchmarked #1 fastest Mac file launcher →",
    heroTitle: "Zero-subscription whole-disk search, Open/Save Quick Switch & offline AI.",
    heroSubtitle: "Spotlight lags. Raycast paywalls AI. Everything skips macOS and previews. Lumen unifies them in native Rust—0.79 ms across 1.67M files, $0 forever.",
    ctaMacPrimary: "Download macOS Universal (.dmg)",
    ctaWinPrimary: "Download Windows Setup (6.37 MB · Zero UAC)",
    ctaWinSecondary: "Windows Setup (6.37 MB) / Portable",
    ctaMacSecondary: "macOS Universal (.dmg) / Homebrew",
    ctaInstallGuide: "Homebrew & Gatekeeper Guide",
    skillLabel: "Ask your AI agent to set it up",
    copyBtn: "Copy",
    copiedBtn: "Copied",
    heroTabDemos: "Live Desktop Demos",
    heroTabSim: "Interactive Command Bar",
    demo1Title: "Open / Save Dialog Quick Switch",
    demo1Desc: "Summon inside Chrome, WeChat, or any Save panel to pin open Finder/Explorer folders or fuzzy-jump across disk—your Save-As filename stays untouched.",
    demo2Title: "Selection Pass-Through & In-Place Replace",
    demo2Desc: "Grab selected text across native apps, browsers, or Electron/VS Code, type tr to translate, and hit ⌘↵ / Ctrl+↵ to replace in place.",
    showcaseCaption: "Real capture: Tab folder breadcrumb scoping, context actions, and inline amber-highlighted PDF preview (automatically syncs with Light/Dark theme).",
    simTryLabel: "Try live or click a preset:",
    simPresetXm: "Pinyin",
    simPresetSize: "Size Filter",
    simPresetQa: "Local RAG",
    simPresetTr: "Translate",
    simPresetCb: "Clipboard",
    simPresetWin: "Window Tile",
    simPlaceholder: "Type xm, s:>10mb, qa 总结, tr, cb, or win 21…",
    simKeyOpen: "Open",
    simKeyPreview: "Preview",
    simKeyMove: "Select",
    simKeyHelp: "Commands",
    simStatus: "1,667,692 indexed files · 0 cloud pulls",
    downloadTitle: "Zero-friction install & SHA-256 verification",
    downloadLead: "True native binaries for macOS 14+ (Universal) and Windows 10/11 x64—zero Electron runtime, zero telemetry, zero paywalls.",
    macPill: "macOS 14 Sonoma+ · Universal arm64 + x86_64",
    macCardTitle: "macOS (AppKit / SwiftUI + FSEvents)",
    winPill: "Windows 10 / 11 x64 · Edge WebView2",
    winCardTitle: "Windows (Win32 + WebView2 + NTFS MFT)",
    detectedOS: "Detected OS",
    brewLabel: "Homebrew Cask (Recommended · Skips quarantine)",
    macArchNote: "v0.12.1+ ships Universal binaries (Apple Silicon arm64 primary + Intel x86_64 CI-verified community support). v0.12.0 is arm64-only.",
    gatekeeperTitle: "macOS Gatekeeper Fix (Important for Direct .dmg Downloads)",
    gatekeeperBody: "Community builds are ad-hoc signed without paid Apple Developer ID notarization. If macOS blocks first launch after dragging to /Applications, run once:",
    localSignNote: "Optional: keep Accessibility & folder grants across in-app auto-updates via sh scripts/setup-local-signing.sh /Applications/Lumen.app.",
    winSetupTitle: "Zero-UAC Per-User Setup (6.37 MB)",
    winSetupDesc: "Lumen-<version>-win64-setup.exe — installs with zero admin prompt and includes ECDSA P-256 verified auto-updates.",
    winPortableTitle: "Portable Archive (6.67 MB)",
    winPortableDesc: "Lumen-<version>-win64-portable.zip — unzip anywhere; portable.flag stores index, settings, and models in local data/ with zero registry writes.",
    getLatestBtn: "Releases ↗",
    getZipBtn: "ZIP ↗",
    winHighlightsTitle: "Built for Windows workflows",
    winHighlightsBody: "Optional single-key Win / RWin wake (clean tap suppresses Start Menu while keeping Win+E/D/L/V/Shift+S/Tab), toggleable File Explorer Space QuickLook, and Ctrl+Shift+Enter Run as Admin.",
    shaSummary: "Verify release checksums against SHA256SUMS.txt before opening",
    shaLead: "Download SHA256SUMS.txt alongside the installer from",
    benchTitle: "Verified benchmarks with strictly separated layers",
    benchLead: "Following docs/BENCHMARK.md, cold CLI timing (lumen query vs. mdfind), persistent daemon IPC, and in-memory engine scans are never conflated.",
    stat1Label: "Faster cold CLI vs. Spotlight mdfind (7.76 ms vs. 46.51 ms)",
    stat2Label: "500K-file 8GB engine p50 (macOS arm64 / Windows 11 x64 AVX2)",
    stat3Label: "Warm RAM @ 500K files (144.7 MiB for 1.67M real disk items)",
    stat4Label: "Steady watcher CPU on both OSes (~265× lower idle CPU; IDLEW -97%)",
    benchReproSummary: "Inspect raw benchmark tables & reproduce locally",
    privacyTitle: "Shared Rust architecture & four hard privacy boundaries",
    privacyLead: "Anchored in OS kernel flags, private file modes, and explicit user triggers—not promises in a terms-of-service page.",
    priv1Tag: "01 · Zero Telemetry & SHA-256 Affinity",
    priv1Title: "No accounts, tracking, or query history uploads",
    priv1Body: "Zero analytics or background telemetry. Frecency is stored locally as irreversible SHA-256 hashes—never plaintext paths. AI requests leave your machine only when you press Return on tr or ai toward an endpoint you configured (loopback-only by default; private LAN HTTP requires explicit opt-in).",
    priv2Title: "Zero silent cloud hydration",
    priv2Body: "Online-only placeholders in iCloud Drive and OneDrive (SF_DATALESS + O_NOFOLLOW_ANY on macOS; FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS on Windows) are indexed strictly by metadata without triggering downloads.",
    priv3Tag: "03 · Password Hard-Abort · Clipboard Opt-In",
    priv3Title: "Password-field abort & clipboard off by default",
    priv3Body: "Focused password fields and 5 password-manager markers hard-abort before touching selection or clipboard. Clipboard history ships off by default on both OSes, skips remote-desktop bridges (rdpclip.exe), enforces delete confirmation & age×type cleanup, and isolates 60s quick-pick from disk.",
    priv4Tag: "04 · ECDSA P-256 · Redacted Export",
    priv4Title: "Minimal permissions, signed updates & redacted diagnostics",
    priv4Body: "Search, previews, Snippets, Dictionary, and FX math require zero Accessibility prompts. Auto-updates verify ECDSA P-256 + SHA-256 envelopes against rollback, and v0.12.1+ adds 1-click redacted diagnostic export stripping usernames, tokens, and paths.",
    workflowsTitle: "Six core workflows unified in one shortcut",
    workflowsLead: "Shared pure-Rust domain logic in crates/lumen-domain wrapped in native AppKit/SwiftUI on macOS and native Win32/WebView2 on Windows.",
    wf1Title: "Whole-Disk Rust Search & Previews",
    wf1Body: "Fuses filenames, pinyin/initials, camelCase, typos, CJK bigrams, and semantic vectors via RRF. Preview Markdown, Word/RTF, multi-sheet Excel, code, and amber-highlighted PDFs via ⌘Y / Ctrl+Y or Space.",
    wf2Title: "Quick Switch & Tab Breadcrumbs",
    wf2Body: "Pin active Finder/Explorer folders or jump across disk inside Open/Save panels without wiping your filename. Press Tab on any directory for space-safe drilling or ⌘K / Ctrl+K for AI tools, Terminal, and Admin launch.",
    wf3Title: "Double-Tap Modifiers, Win Key & Custom Shortcuts",
    wf3Body: "Bind double-tap Ctrl/Option/Shift/Cmd (macOS) or Ctrl/Alt/Shift/Win (Windows) via a shared pure-Rust state machine, single-tap Win / RWin wake, and full custom panel shortcuts with live conflict detection and one-click reset.",
    wf4Title: "Selection, Snippets & Rich Clipboard",
    wf4Body: "Grab selected text or up to 32 files (tr + ⌘↵ / Ctrl+↵ replace in place); keep {{date}} / {{clipboard}} templates in Snippets. Enhanced clipboard adds a dedicated hotkey with prefix-free search, Shift/⌘/Ctrl & numbered multi-select, inline edit/merge, mixed RTFD/CF_HTML paste, and ⌘/Ctrl+↵ paste-and-return.",
    wf5Title: "Personal Agent 2.0, Parallel Runs & LAN AI",
    wf5Body: "Inline ai / qa answers cite clickable [1] file.pdf · P.12 pages with diff approval cards and Auto Safe backups. Windows now runs parallel multi-session Agent tasks. Supports Gemma 2, oMLX/Ollama, opt-in LAN HTTP (192.168.x.x / *.local), MEMORY.md, SKILL.md, and Rust MCP.",
    wf6Title: "Battery-First Schema v6, Migration & 8 Languages",
    wf6Body: "PowerPolicy + E-core / EcoQoS defers heavy embedding on battery while Schema v6 external-content FTS5 & scope_policy_v7 cut duplicate text storage with O(1) coverage. Includes Alfred/Raycast import, win 21 tiling, offline FX math, and 8 UI languages.",
    compareTitle: "Honest comparison & coexistence",
    compareLead: "Keep Raycast or Alfred on ⌘Space for SaaS extensions and run Lumen on ⌥Space (or single-tap Win on Windows).",
    cmpColCap: "Capability",
    cmpRowPlat: "Platform",
    cmpLumPlat: "macOS 14+ & Win 10/11",
    cmpSpotPlat: "macOS only",
    cmpRayPlat: "macOS + Win (beta/paid)",
    cmpAlfPlat: "macOS only",
    cmpEvPlat: "Windows only",
    cmpRowCost: "License & Cost",
    cmpLumCost: "MIT · $0 forever",
    cmpSpotCost: "Built-in OS",
    cmpRayCost: "Free core / Paid Pro & AI",
    cmpAlfCost: "Paid Powerpack",
    cmpEvCost: "Freeware (closed)",
    cmpRowSpeed: "Whole-disk speed & RAM",
    cmpLumSpeed: "0.36–0.93 ms (42.6–70.1 MiB @ 500k)",
    cmpSpotSpeed: "Often slow on fresh/CJK",
    cmpRaySpeed: "Spotlight/basic index",
    cmpAlfSpeed: "Spotlight-backed",
    cmpEvSpeed: "Sub-ms NTFS MFT",
    cmpRowQs: "Open/Save Quick Switch",
    cmpLumQs: "Built-in",
    cmpNo: "No",
    cmpEvQs: "Via Listary/3rd-party",
    cmpRowAi: "Offline Local / LAN AI & PDF RAG",
    cmpLumAi: "Built-in (Gemma 2 / Ollama / LAN)",
    cmpRowClip: "Rich Multi-Select Clipboard",
    cmpLumClip: "Built-in (Opt-in · RTFD/CF_HTML)",
    cmpRayClip: "Basic / Pro history",
    cmpSpotAi: "Cloud/OS-tied",
    cmpRayAi: "Paid subscription / BYOK",
    cmpAlfAi: "Workflows only",
    cmpRowQl: "Explorer Space QuickLook",
    cmpLumQl: "Built-in (Windows)",
    cmpSpotQl: "macOS Finder only",
    cmpEvQl: "Via external QuickLook",
    cmpRowCjk: "Native Chinese Pinyin/Bigram",
    cmpLumCjk: "Built-in",
    cmpPartial: "Partial",
    cmpBasic: "Basic",
    cmpViaPlugins: "Via plugins",
    cmpExtPlugins: "External plugins",
    cmpRowSaas: "500+ SaaS Integrations",
    cmpLumSaas: "No (MCP & Quicklinks)",
    cmpRaySaas: "Best-in-class",
    cmpAlfSaas: "Extensive workflows",
    tradeoffsTitle: "Tradeoffs & when to pick something else",
    tradeoff1: "Pick Raycast or Alfred if your workflow revolves around hundreds of third-party SaaS extensions (Linear, Jira, Figma, Notion). Keep them on ⌘Space and bind Lumen to ⌥Space right beside them.",
    tradeoff2: "macOS Code Signing: Community builds are ad-hoc signed rather than Apple-notarized (install with brew --no-quarantine or run one-time xattr).",
    tradeoff3: "Linux Host: Not supported yet (macOS 14+ and Windows 10/11 x64 only).",
    faqTitle: "Frequently asked questions",
    faqLead: "Clear answers on Gatekeeper signing, launcher coexistence, Windows hotkeys, cloud placeholders, and Intel Macs.",
    faq1Q: "Why does macOS Gatekeeper warn on first launch when dragged from .dmg?",
    faq1A: "Community releases are ad-hoc signed without a paid Apple Developer ID notarization certificate. Installing with brew install --cask --no-quarantine surfire/tap/lumen avoids the warning automatically, or run xattr -dr com.apple.quarantine \"/Applications/Lumen.app\" once after dragging from the .dmg.",
    faq2Q: "Can I keep Raycast or Alfred on ⌘Space?",
    faq2A: "Yes. Keep Raycast or Alfred on ⌘Space for cloud/SaaS extensions and bind Lumen to ⌥Space for millisecond whole-disk search, Open/Save Quick Switch, previews, and offline AI. You can also preview-import Snippets, Quicklinks, and Scripts from Alfred/Raycast in Settings.",
    faq3Q: "Does single-key Win wake break Win+E, Win+D, or Win+Shift+S?",
    faq3A: "No. Windows single-key Win/RWin wake uses a 3-state short-tap state machine that triggers only on a clean tap-and-release with no combo keys pressed—preserving Win+E, Win+D, Win+L, Win+V, Win+Shift+S, and Win+Tab while yielding cleanly across UIPI contexts.",
    faq4Q: "Does Lumen download my iCloud Drive or OneDrive online-only files?",
    faq4A: "Never. Lumen checks OS kernel attributes before touching content: SF_DATALESS + O_NOFOLLOW_ANY on macOS and FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS / RECALL_ON_OPEN on Windows. Online-only placeholders stay metadata-only unless you explicitly open or fetch them.",
    faq5Q: "Does Lumen work on Intel Macs?",
    faq5A: "Yes, starting in v0.12.1+. Release builds ship Universal arm64 + x86_64 binaries (Apple Silicon primary, Intel x86_64 CI-verified community support) with CPU/Accelerate fallback for local Gemma 2 inference and OCR.",
    surfireTag: "Also from Surfire · AGPL-3.0 + MIT Protocol",
    surfireDesc: "Open-source (AGPL-3.0 + MIT Protocol) non-blackout 120Hz second display & zero-VPN remote desktop across macOS, Windows & Android (including a native Desktop Viewer), with adaptive HiDPI virtual displays, Chinese IME Unicode bridge, biometric unlock, and QUIC/iroh P2P + USB-C transport.",
    surfireBtn: "Explore Vela on GitHub ↗",
    footerBrand: "Lumen v0.13.1 · MIT License · Zero Telemetry",
    footReleases: "Releases",
    footWiki: "Wiki Docs",
    footDiscussions: "Discussions",
    footChangelog: "Changelog",
    footerI18nLabel: "README Translations:",
    themeToggleAria: "Toggle light or dark appearance"
  };

  var ZH_CN_COPY = {
    pageTitle: "Lumen — macOS & Windows 毫秒全盘搜、弹窗秒切与免费离线 AI",
    pageDescription: "MIT 开源原生 Rust 启动器：167 万文件 0.79 ms 秒搜、macOS 70.1 MiB / Windows 42.6 MiB 内存、打开/保存弹窗秒切与离线 PDF RAG。",
    skip: "跳到主要内容",
    langSelectLabel: "语言",
    navDemos: "演示",
    navDownload: "下载",
    navBenchmarks: "实测",
    navPrivacy: "隐私",
    navDocs: "文档",
    heroBadge: "v0.13.1 · macOS 14+ 通用版 & Windows 10/11 · MIT 开源",
    benchRankBadge: "实测 Mac 文件启动器第一 →",
    heroTitle: "零订阅全盘毫秒搜、文件弹窗秒切与离线本地 AI。",
    heroSubtitle: "Spotlight 漏搜卡顿，Raycast 将 AI 锁进订阅，Everything 缺少 macOS 与预览。Lumen 用原生 Rust 一次打通——167 万文件 0.79 ms，永久 $0。",
    ctaMacPrimary: "下载 macOS 通用版 (.dmg)",
    ctaWinPrimary: "下载 Windows 安装版 (6.37 MB · 零 UAC)",
    ctaWinSecondary: "Windows 安装版 (6.37 MB) / 便携版",
    ctaMacSecondary: "macOS 通用版 (.dmg) / Homebrew",
    ctaInstallGuide: "Homebrew 与 Gatekeeper 指南",
    skillLabel: "让你的 AI Agent 自动帮你在本机装好 Lumen",
    copyBtn: "复制",
    copiedBtn: "已复制",
    heroTabDemos: "实机演示",
    heroTabSim: "交互式命令栏",
    demo1Title: "打开 / 保存弹窗秒切（Quick Switch）",
    demo1Desc: "在 Chrome、微信或任意系统文件弹窗中呼出，置顶访达 / 资源管理器打开的路径或全盘模糊直达——另存为原文件名完整保留。",
    demo2Title: "划词直通 & ⌘↵ / Ctrl+↵ 原位替换",
    demo2Desc: "跨原生应用、浏览器与 Electron / VS Code 抓选区，输入 tr 翻译后按 ⌘↵ / Ctrl+↵ 直接原位替换原文。",
    showcaseCaption: "实机截图：Tab 目录面包屑下钻、上下文动作菜单与 PDF 命中页琥珀高亮内嵌预览（自动随深浅主题切换）。",
    simTryLabel: "试试输入或点击体验：",
    simPresetXm: "拼音秒搜",
    simPresetSize: "大小过滤",
    simPresetQa: "本地 RAG",
    simPresetTr: "划词翻译",
    simPresetCb: "剪贴板多选",
    simPresetWin: "窗口分屏",
    simPlaceholder: "输入 xm、s:>10mb、qa 总结、tr、cb 或 win 21…",
    simKeyOpen: "打开",
    simKeyPreview: "预览",
    simKeyMove: "切换",
    simKeyHelp: "命令",
    simStatus: "1,667,692 项全盘索引 · 0 云端下载",
    downloadTitle: "零摩擦安装与 SHA-256 校验",
    downloadLead: "macOS 14+（Universal 通用架构）与 Windows 10/11 x64 原生编译——无 Electron 运行时、零遥测、零付费墙。",
    macPill: "macOS 14 Sonoma+ · Universal arm64 + x86_64",
    macCardTitle: "macOS（AppKit / SwiftUI + FSEvents）",
    winPill: "Windows 10 / 11 x64 · Edge WebView2",
    winCardTitle: "Windows（Win32 + WebView2 + NTFS MFT）",
    detectedOS: "当前系统",
    brewLabel: "Homebrew Cask（推荐 · 自动免隔离）",
    macArchNote: "v0.12.1+ 提供 Universal 通用二进制（Apple Silicon arm64 为主力，Intel x86_64 经 CI 社区支持）。v0.12.0 仅支持 arm64。",
    gatekeeperTitle: "macOS Gatekeeper 修复（手动下载 .dmg 必看）",
    gatekeeperBody: "社区版本未购置付费 Apple Developer ID 公证证书，手动拖入 /Applications 首次打开若被拦截，在终端执行一次：",
    localSignNote: "可选：执行 sh scripts/setup-local-signing.sh /Applications/Lumen.app 可在应用内自动更新后永久保留辅助功能与目录权限。",
    winSetupTitle: "零 UAC 每用户安装版（6.37 MB）",
    winSetupDesc: "Lumen-<version>-win64-setup.exe — 无需管理员弹窗即可安装，内置 ECDSA P-256 签名自动更新。",
    winPortableTitle: "免安装便携版（6.67 MB）",
    winPortableDesc: "Lumen-<version>-win64-portable.zip — 解压即用；portable.flag 将索引、配置与模型全部保存在本地 data/ 目录，零注册表写入。",
    getLatestBtn: "前往 Releases ↗",
    getZipBtn: "便携 ZIP ↗",
    winHighlightsTitle: "贴合 Windows 日常习惯",
    winHighlightsBody: "支持可选单键 Win / RWin 唤醒（干净短按屏蔽开始菜单，完整保留 Win+E/D/L/V/Shift+S/Tab）、可开关的文件资源管理器空格 QuickLook 与 Ctrl+Shift+Enter 管理员运行。",
    shaSummary: "打开前使用 SHA256SUMS.txt 校验安装包完整性",
    shaLead: "请与安装包一同下载 SHA256SUMS.txt：",
    benchTitle: "严格分层、可复现的性能实测",
    benchLead: "严格遵循 docs/BENCHMARK.md：冷启动 CLI（lumen query vs. mdfind）、常驻守护进程与内存索引核数据完全分层披露。",
    stat1Label: "冷 CLI p95 对比 Spotlight mdfind（7.76 ms vs. 46.51 ms）",
    stat2Label: "50 万文件 8GB 低内存档引擎 p50（macOS arm64 / Win 11 x64 AVX2）",
    stat3Label: "50 万文件热态内存（167 万真实磁盘文件仅占 144.7 MiB）",
    stat4Label: "双端稳态空闲 CPU（空闲功耗降 ~265×，IDLEW 降 97%）",
    benchReproSummary: "查看完整基准数据表与本地复现命令",
    privacyTitle: "Rust 共享架构与四条工程隐私边界",
    privacyLead: "直接锚定在系统内核属性、私有目录权限与显式用户触发上，而非一纸空文。",
    priv1Tag: "01 · 零遥测与 SHA-256 偏好哈希",
    priv1Title: "无账号、无埋点、不上传搜索记录",
    priv1Body: "没有任何分析遥测；常用偏好仅以不可逆 SHA-256 哈希保存于本地；AI 请求仅在你主动回车提交 tr 或 ai 时发往你指定的端点（默认仅限本机回环，局域网/私网 HTTP 需显式开启）。",
    priv2Title: "云盘占位文件零静默下载",
    priv2Body: "对 iCloud Drive 与 OneDrive 中的仅在线占位文件（macOS SF_DATALESS + O_NOFOLLOW_ANY；Windows FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS）严格仅索引元数据，绝不触发拉取。",
    priv3Tag: "03 · 密码框硬中止 · 剪贴板默认关闭",
    priv3Title: "敏感焦点立即退避，剪贴板历史默认关闭",
    priv3Body: "焦点命中密码框或 5 类密码管理器标记时立即硬中止。双端剪贴板历史默认关闭、跳过远程桌面剪贴板桥（rdpclip.exe），支持删除确认与按时间×类型清理，并将 60 秒临时速选与落盘隔离。",
    priv4Tag: "04 · ECDSA P-256 验签 · 一键脱敏导出",
    priv4Title: "最小权限、防回滚更新与一键脱敏诊断",
    priv4Body: "搜索、预览、短语、词典与汇率无需辅助功能授权；自动更新校验 ECDSA P-256 + SHA-256 与版本号防回滚；v0.12.1+ 支持一键导出自动剥离用户名/Token/路径的诊断报告。",
    workflowsTitle: "六大核心工作流，收进同一个快捷键",
    workflowsLead: "共享 crates/lumen-domain 纯 Rust 领域逻辑，分别套上 macOS AppKit/SwiftUI 与 Windows Win32/WebView2 原生外壳。",
    wf1Title: "全盘 Rust 秒搜与全格式预览",
    wf1Body: "通过 RRF 融合文件名、全拼/首字母、驼峰、容错、中文双字与语义向量。按 ⌘Y / Ctrl+Y 或空格秒看 Markdown、Word/RTF、多表 Excel、代码与高亮 PDF。",
    wf2Title: "弹窗 Quick Switch 与 Tab 面包屑",
    wf2Body: "在打开/保存弹窗内直接切换访达/资源管理器路径并完整保留文件名。选中文件夹按 Tab 稳定下钻，或按 ⌘K / Ctrl+K 直达 AI 工具、终端与管理员启动。",
    wf3Title: "双击修饰键唤醒、单键 Win 与全自定义快捷键",
    wf3Body: "共享纯 Rust 状态机支持 macOS 双击 Ctrl/Option/Shift/Cmd、Windows 双击 Ctrl/Alt/Shift/Win 与单键 Win / RWin 唤醒，以及全量面板快捷键自定义、实时冲突检测与一键恢复默认。",
    wf4Title: "划词直通、永久短语与剪贴板增强",
    wf4Body: "跨应用抓取选区或最多 32 个文件（tr + ⌘↵ / Ctrl+↵ 原位替换），永久保存 {{date}} / {{clipboard}} 短语。剪贴板新增独立热键无前缀直达、Shift/⌘/Ctrl 与序号多选、行内编辑合并、图文混选富文本粘贴（RTFD/CF_HTML）与 ⌘/Ctrl+↵ 粘贴并返回。",
    wf5Title: "Personal Agent 2.0、并行会话与可选局域网 AI",
    wf5Body: "行内 ai / qa 附带可点击 [1] file.pdf · P.12 跳页引用与 Diff 审批卡（含 Auto Safe 备份）；Windows 新增并行多会话 Agent。支持 Gemma 2、oMLX/Ollama、可选局域网 HTTP（192.168.x.x / *.local）、MEMORY.md、SKILL.md 与 Rust MCP。",
    wf6Title: "电池优先 Schema v6、一键搬家与 8 语界面",
    wf6Body: "PowerPolicy + E-core / EcoQoS 在电池模式下自动延后重型向量构建，Schema v6 外置 content_fts 与 scope_policy_v7 消除双倍正文存储并提供 O(1) 覆盖率；集成 Alfred/Raycast 预览导入、win 21 分屏、离线汇率与 8 国语言切换。",
    compareTitle: "诚实对比与生态共存",
    compareLead: "完全不必舍弃 Raycast 或 Alfred——把它们留在 ⌘Space 处理 SaaS 扩展，将 Lumen 绑到 ⌥Space（或 Windows 单键 Win）。",
    cmpColCap: "能力维度",
    cmpRowPlat: "支持平台",
    cmpLumPlat: "macOS 14+ & Win 10/11",
    cmpSpotPlat: "仅 macOS",
    cmpRayPlat: "macOS + Win（测试/付费）",
    cmpAlfPlat: "仅 macOS",
    cmpEvPlat: "仅 Windows",
    cmpRowCost: "开源与费用",
    cmpLumCost: "MIT · 永久 $0",
    cmpSpotCost: "系统内置",
    cmpRayCost: "基础免费 / Pro 与 AI 收费",
    cmpAlfCost: "Powerpack 收费",
    cmpEvCost: "免费闭源",
    cmpRowSpeed: "全盘速度与内存",
    cmpLumSpeed: "0.36–0.93 ms（50 万仅 42.6–70.1 MiB）",
    cmpSpotSpeed: "新建文件/中文常卡顿",
    cmpRaySpeed: "Spotlight / 基础索引",
    cmpAlfSpeed: "依赖 Spotlight",
    cmpEvSpeed: "亚毫秒 NTFS MFT",
    cmpRowQs: "打开/保存弹窗秒切",
    cmpLumQs: "原生内置",
    cmpNo: "无",
    cmpEvQs: "需借助 Listary 等第三方",
    cmpRowAi: "离线本地 / 局域网 AI 与 PDF RAG",
    cmpLumAi: "内置（Gemma 2 / Ollama / LAN）",
    cmpRowClip: "图文多选剪贴板历史",
    cmpLumClip: "内置（默认关闭 · RTFD/CF_HTML）",
    cmpRayClip: "基础 / Pro 历史",
    cmpSpotAi: "绑定系统/云端",
    cmpRayAi: "付费订阅 / 自备 Key",
    cmpAlfAi: "仅依赖工作流",
    cmpRowQl: "资源管理器空格预览",
    cmpLumQl: "Windows 内置",
    cmpSpotQl: "仅 macOS 访达",
    cmpEvQl: "需外挂 QuickLook",
    cmpRowCjk: "原生中文拼音 / 双字加速",
    cmpLumCjk: "原生内置",
    cmpPartial: "部分支持",
    cmpBasic: "基础",
    cmpViaPlugins: "需插件",
    cmpExtPlugins: "需外部插件",
    cmpRowSaas: "500+ 第三方 SaaS 扩展",
    cmpLumSaas: "无（提供 MCP 与快链）",
    cmpRaySaas: "生态最强",
    cmpAlfSaas: "工作流丰富",
    tradeoffsTitle: "取舍坦白局：什么时候不该选 Lumen？",
    tradeoff1: "重度依赖数百款 SaaS 扩展（Linear、Jira、Figma、Notion）：继续使用 Raycast 或 Alfred，把它们留在 ⌘Space，Lumen 安静待在 ⌥Space 即可。",
    tradeoff2: "macOS 社区签名：暂无付费 Apple 公证证书，推荐用 brew --no-quarantine 安装或执行一次 xattr。",
    tradeoff3: "Linux 桌面端：暂不支持（仅 macOS 14+ 与 Windows 10/11 x64）。",
    faqTitle: "常见问题（FAQ）",
    faqLead: "关于 Gatekeeper 签名、Raycast/Alfred 共存、单键 Win 安全性、云盘占位与 Intel Mac 的直白解答。",
    faq1Q: "为什么从 .dmg 拖入应用后 macOS Gatekeeper 会弹窗提示无法验证开发者？",
    faq1A: "社区版采用本地 ad-hoc 签名，尚未购置付费 Apple Developer ID 公证证书。推荐使用 brew install --cask --no-quarantine surfire/tap/lumen 自动跳过隔离，或在手动拖入后执行一次 xattr -dr com.apple.quarantine \"/Applications/Lumen.app\"。",
    faq2Q: "我可以把 Raycast 或 Alfred 继续留在 ⌘Space 吗？",
    faq2A: "完全可以。Raycast / Alfred 继续放在 ⌘Space 跑云端 SaaS 插件，Lumen 绑到 ⌥Space 接管全盘毫秒秒搜、弹窗秒切、预览与离线 AI，还可在设置里预览导入原短语、快链与脚本。",
    faq3Q: "Windows 单键 Win 唤醒会影响 Win+E、Win+D 或 Win+Shift+S 吗？",
    faq3A: "不会。单键 Win / RWin 采用三态短按状态机，仅在干净按下并抬起且未搭配组合键时唤醒 Lumen，完整保留 Win+E/D/L/V/Shift+S/Tab，并在 UIPI 高权限窗口环境下安全退让。",
    faq4Q: "Lumen 会偷下载我的 iCloud Drive 或 OneDrive 仅在线文件吗？",
    faq4A: "绝不。macOS 严格检查 SF_DATALESS + O_NOFOLLOW_ANY，Windows 检查 FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS / RECALL_ON_OPEN，仅在线占位文件只读元数据，除非你主动打开或确认预览。",
    faq5Q: "Intel 芯片的 Mac 可以使用吗？",
    faq5A: "可以，从 v0.12.1+ 起发布包提供 Universal（arm64 + x86_64）通用二进制（Apple Silicon 为主力支持，Intel x86_64 通过 CI 社区兼容测试），本地 Gemma 2 与 OCR 会自动走 CPU / Accelerate 回退。",
    surfireTag: "Also from Surfire · AGPL-3.0 + MIT Protocol",
    surfireDesc: "开源（AGPL-3.0 + MIT Protocol）不黑屏 120Hz 第二屏幕与零 VPN 远程桌面，覆盖 macOS、Windows 与 Android（含原生桌面客户端），具备自适应 HiDPI 虚拟屏、中文输入法 Unicode 桥接、生物识别解锁与 QUIC/iroh P2P + USB-C 传输。",
    surfireBtn: "在 GitHub 查看 Vela ↗",
    footerBrand: "Lumen v0.13.1 · MIT 开源 · 零遥测",
    footReleases: "下载 Releases",
    footWiki: "Wiki 文档",
    footDiscussions: "社区讨论",
    footChangelog: "更新日志",
    footerI18nLabel: "多语言 README：",
    themeToggleAria: "切换浅色或深色外观"
  };

  var EXTRA_LOCALES = {
    "zh-TW": {
      skip: "跳到主要內容",
      navDemos: "實機演示",
      navDownload: "下載",
      navBenchmarks: "實測",
      navPrivacy: "隱私",
      navDocs: "文件",
      heroTitle: "零訂閱全盤毫秒搜尋、檔案彈窗秒切與離線本地 AI。",
      heroSubtitle: "Spotlight 容易延遲，Raycast 將 AI 鎖入訂閱，Everything 缺乏 macOS 與預覽。Lumen 以原生 Rust 整合一切——167 萬檔案 0.79 ms，永久 $0。",
      ctaMacPrimary: "下載 macOS 通用版 (.dmg)",
      ctaWinPrimary: "下載 Windows 安裝版 (6.37 MB · 零 UAC)",
      skillLabel: "讓你的 AI Agent 自動在本機設定好 Lumen",
      copyBtn: "複製",
      copiedBtn: "已複製",
      heroTabDemos: "實機演示",
      heroTabSim: "互動式命令列",
      downloadTitle: "零摩擦安裝與 SHA-256 校驗",
      benchTitle: "嚴格分層、可重現的效能實測",
      privacyTitle: "Rust 共享架構與四條硬性隱私邊界",
      workflowsTitle: "六大核心工作流，收進同一個快速鍵",
      compareTitle: "誠實對比與生態共存",
      faqTitle: "常見問題（FAQ）",
      footerI18nLabel: "多語言 README："
    },
    ja: {
      skip: "メインコンテンツへ移動",
      navDemos: "デモ",
      navDownload: "ダウンロード",
      navBenchmarks: "ベンチマーク",
      navPrivacy: "プライバシー",
      navDocs: "ドキュメント",
      heroTitle: "サブスク不要の高速ディスク検索・Quick Switch・オフラインAI。",
      heroSubtitle: "Spotlightは遅延し、RaycastのAIは有料、EverythingはmacOS非対応。LumenはRustネイティブで統合——167万ファイルを0.79 ms、永久無料。",
      ctaMacPrimary: "macOS Universal (.dmg) をダウンロード",
      ctaWinPrimary: "Windows セットアップ (6.37 MB · UAC不要)",
      skillLabel: "AIエージェントにセットアップを任せる",
      copyBtn: "コピー",
      copiedBtn: "コピー済み",
      heroTabDemos: "実機デモ",
      heroTabSim: "インタラクティブバー",
      downloadTitle: "簡単インストールと SHA-256 検証",
      benchTitle: "厳密に階層分離された実測ベンチマーク",
      privacyTitle: "共有Rustコアと4つのプライバシー境界",
      workflowsTitle: "1つのショートカットで6つのコア機能",
      compareTitle: "率直な比較と共存ガイド",
      faqTitle: "よくある質問",
      footerI18nLabel: "README 翻訳："
    },
    ko: {
      skip: "본문으로 건너뛰기",
      navDemos: "데모",
      navDownload: "다운로드",
      navBenchmarks: "벤치마크",
      navPrivacy: "개인정보",
      navDocs: "문서",
      heroTitle: "구독 없는 초고속 전체 디스크 검색, Quick Switch 및 오프라인 AI.",
      heroSubtitle: "Spotlight는 느리고, Raycast AI는 유료이며, Everything은 macOS를 지원하지 않습니다. Lumen은 Rust 네이티브로 167만 파일을 0.79 ms에 통합합니다.",
      ctaMacPrimary: "macOS Universal (.dmg) 다운로드",
      ctaWinPrimary: "Windows 설치 파일 (6.37 MB · 무권한)",
      skillLabel: "AI 에이전트에게 자동 설치 맡기기",
      copyBtn: "복사",
      copiedBtn: "복사됨",
      heroTabDemos: "실제 데모",
      heroTabSim: "명령어 시뮬레이터",
      downloadTitle: "간편한 설치 및 SHA-256 검증",
      benchTitle: "계층이 분리된 검증 벤치마크",
      privacyTitle: "공유 Rust 아키텍처와 4대 프라이버시 경계",
      workflowsTitle: "하나의 단축키로 통합된 6가지 핵심 워크플로우",
      compareTitle: "솔직한 비교 및 병행 사용",
      faqTitle: "자주 묻는 질문",
      footerI18nLabel: "README 번역:"
    },
    de: {
      skip: "Zum Hauptinhalt springen",
      navDemos: "Demos",
      navDownload: "Download",
      navBenchmarks: "Benchmarks",
      navPrivacy: "Datenschutz",
      navDocs: "Doku",
      heroTitle: "Volltext- & Dateisuche ohne Abo, Quick Switch & Offline-KI.",
      heroSubtitle: "Spotlight hängt. Raycast verlangt ein Abo für KI. Everything fehlt auf macOS. Lumen vereint alles in nativem Rust—0,79 ms bei 1,67 Mio. Dateien.",
      ctaMacPrimary: "macOS Universal (.dmg) laden",
      ctaWinPrimary: "Windows Setup (6,37 MB · Ohne UAC)",
      skillLabel: "Lass deinen KI-Agenten Lumen einrichten",
      copyBtn: "Kopieren",
      copiedBtn: "Kopiert",
      heroTabDemos: "Live-Demos",
      heroTabSim: "Interaktive Suchleiste",
      downloadTitle: "Reibungslose Installation & SHA-256-Prüfung",
      benchTitle: "Verifizierte Benchmarks mit getrennten Ebenen",
      privacyTitle: "Geteilter Rust-Kern & vier harte Datenschutzgrenzen",
      workflowsTitle: "Sechs Kern-Workflows in einem Shortcut",
      compareTitle: "Ehrlicher Vergleich & Koexistenz",
      faqTitle: "Häufig gestellte Fragen",
      footerI18nLabel: "README-Übersetzungen:"
    },
    fr: {
      skip: "Aller au contenu principal",
      navDemos: "Démos",
      navDownload: "Télécharger",
      navBenchmarks: "Benchmarks",
      navPrivacy: "Confidentialité",
      navDocs: "Docs",
      heroTitle: "Recherche disque sans abonnement, Quick Switch et IA hors ligne.",
      heroSubtitle: "Spotlight rame. Raycast facture l’IA. Everything ignore macOS. Lumen unifie tout en Rust natif — 0,79 ms sur 1,67 M de fichiers, gratuit à vie.",
      ctaMacPrimary: "Télécharger macOS Universal (.dmg)",
      ctaWinPrimary: "Télécharger Windows Setup (6,37 Mo · Sans UAC)",
      skillLabel: "Demandez à votre agent IA d’installer Lumen",
      copyBtn: "Copier",
      copiedBtn: "Copié",
      heroTabDemos: "Démos réelles",
      heroTabSim: "Barre interactive",
      downloadTitle: "Installation simple & vérification SHA-256",
      benchTitle: "Benchmarks vérifiés par couches séparées",
      privacyTitle: "Architecture Rust partagée & quatre garanties de confidentialité",
      workflowsTitle: "Six flux essentiels réunis sous un raccourci",
      compareTitle: "Comparatif honnête & cohabitation",
      faqTitle: "Questions fréquentes",
      footerI18nLabel: "Traductions du README :"
    },
    es: {
      skip: "Ir al contenido principal",
      navDemos: "Demos",
      navDownload: "Descargar",
      navBenchmarks: "Benchmarks",
      navPrivacy: "Privacidad",
      navDocs: "Docs",
      heroTitle: "Búsqueda ultrarrápida sin suscripción, Quick Switch e IA offline.",
      heroSubtitle: "Spotlight se retrasa. Raycast cobra por la IA. Everything omite macOS. Lumen los unifica en Rust nativo: 0,79 ms en 1,67 M de archivos, $0 para siempre.",
      ctaMacPrimary: "Descargar macOS Universal (.dmg)",
      ctaWinPrimary: "Descargar Windows Setup (6,37 MB · Sin UAC)",
      skillLabel: "Pide a tu agente de IA que configure Lumen",
      copyBtn: "Copiar",
      copiedBtn: "Copiado",
      heroTabDemos: "Demos reales",
      heroTabSim: "Barra interactiva",
      downloadTitle: "Instalación sin fricción y verificación SHA-256",
      benchTitle: "Benchmarks verificados con capas separadas",
      privacyTitle: "Núcleo Rust compartido y cuatro límites de privacidad",
      workflowsTitle: "Seis flujos clave unificados en un atajo",
      compareTitle: "Comparativa honesta y coexistencia",
      faqTitle: "Preguntas frecuentes",
      footerI18nLabel: "Traducciones del README:"
    },
    "pt-BR": {
      skip: "Ir para o conteúdo principal",
      navDemos: "Demos",
      navDownload: "Download",
      navBenchmarks: "Benchmarks",
      navPrivacy: "Privacidade",
      navDocs: "Docs",
      heroTitle: "Busca em todo o disco sem assinatura, Quick Switch e IA offline.",
      heroSubtitle: "O Spotlight trava. O Raycast cobra pela IA. O Everything ignora macOS. O Lumen une tudo em Rust nativo: 0,79 ms em 1,67 M de arquivos, $0 para sempre.",
      ctaMacPrimary: "Baixar macOS Universal (.dmg)",
      ctaWinPrimary: "Baixar Windows Setup (6,37 MB · Sem UAC)",
      skillLabel: "Peça ao seu agente de IA para configurar o Lumen",
      copyBtn: "Copiar",
      copiedBtn: "Copiado",
      heroTabDemos: "Demos reais",
      heroTabSim: "Barra interativa",
      downloadTitle: "Instalação sem atrito e verificação SHA-256",
      benchTitle: "Benchmarks verificados com camadas separadas",
      privacyTitle: "Núcleo Rust compartilhado e quatro limites de privacidade",
      workflowsTitle: "Seis fluxos principais em um único atalho",
      compareTitle: "Comparação honesta e coexistência",
      faqTitle: "Perguntas frequentes",
      footerI18nLabel: "Traduções do README:"
    }
  };

  var LOCALE_NOTICE = {
    "zh-TW": "完整繁體中文說明文件：",
    ja: "日本語 README：",
    ko: "한국어 README:",
    de: "Vollständige deutsche README:",
    fr: "README complet en français :",
    es: "README completo en español:",
    "pt-BR": "README completo em português:"
  };

  function getDict(lang) {
    if (lang === "zh-CN") return ZH_CN_COPY;
    if (EXTRA_LOCALES[lang]) {
      return Object.assign({}, EN_COPY, EXTRA_LOCALES[lang]);
    }
    return EN_COPY;
  }

  function normalizeLang(raw) {
    if (!raw) return null;
    if (raw === "zh" || raw === "zh-Hans") return "zh-CN";
    if (raw === "zh-Hant") return "zh-TW";
    return SUPPORTED_LANGS.indexOf(raw) !== -1 ? raw : null;
  }

  var root = document.documentElement;
  var langSelect = document.getElementById("lang-select");
  var themeToggle = document.getElementById("theme-toggle");
  var localeNotice = document.getElementById("locale-notice");
  var localeNoticeText = document.getElementById("locale-notice-text");
  var localeReadmeLink = document.getElementById("locale-readme-link");
  var heroPrimaryCta = document.getElementById("hero-primary-cta");
  var heroPrimaryLabel = document.getElementById("hero-primary-label");
  var heroSecondaryLabel = document.getElementById("hero-secondary-label");
  var macCard = document.getElementById("download-card-macos");
  var winCard = document.getElementById("download-card-windows");
  var macDetectedPill = document.getElementById("mac-detected-pill");
  var winDetectedPill = document.getElementById("win-detected-pill");
  var heroTabs = document.querySelectorAll("[data-hero-tab]");
  var heroPanelDemos = document.getElementById("hero-panel-demos");
  var heroPanelSim = document.getElementById("hero-panel-simulator");
  var darkQuery = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;
  var detectedOS = /Win/i.test(navigator.platform || navigator.userAgent || "") ? "windows" : "macos";

  function resolveLang() {
    return normalizeLang(root.dataset.lang) || "en";
  }

  function resolveTheme() {
    if (root.dataset.theme === "dark" || root.dataset.theme === "light") {
      return root.dataset.theme;
    }
    return darkQuery && darkQuery.matches ? "dark" : "light";
  }

  function syncThemeMedia() {
    var isDark = resolveTheme() === "dark";
    document.querySelectorAll(".theme-dark-only").forEach(function (el) {
      el.setAttribute("aria-hidden", isDark ? "false" : "true");
    });
    document.querySelectorAll(".theme-light-only").forEach(function (el) {
      el.setAttribute("aria-hidden", isDark ? "true" : "false");
    });
  }

  function syncOSHighlight(dict) {
    var isWin = detectedOS === "windows";
    if (heroPrimaryCta && heroPrimaryLabel && heroSecondaryLabel) {
      if (isWin) {
        heroPrimaryCta.setAttribute("href", "https://github.com/Surfire/Lumen/releases/latest");
        heroPrimaryLabel.textContent = dict.ctaWinPrimary;
        heroSecondaryLabel.textContent = dict.ctaMacSecondary;
      } else {
        heroPrimaryCta.setAttribute("href", "https://github.com/Surfire/Lumen/releases/latest/download/Lumen-macos-universal.dmg");
        heroPrimaryLabel.textContent = dict.ctaMacPrimary;
        heroSecondaryLabel.textContent = dict.ctaWinSecondary;
      }
    }
    if (macCard) macCard.classList.toggle("is-recommended", !isWin);
    if (winCard) winCard.classList.toggle("is-recommended", isWin);
    if (macDetectedPill) macDetectedPill.hidden = isWin;
    if (winDetectedPill) winDetectedPill.hidden = !isWin;
  }

  function applyLang(rawLang) {
    var lang = normalizeLang(rawLang) || "en";
    var dict = getDict(lang);
    root.dataset.lang = lang;
    root.lang = lang;
    document.title = dict.pageTitle;

    var metaDesc = document.querySelector('meta[name="description"]');
    if (metaDesc) metaDesc.setAttribute("content", dict.pageDescription);

    document.querySelectorAll("[data-i18n]").forEach(function (el) {
      var key = el.dataset.i18n;
      if (Object.prototype.hasOwnProperty.call(dict, key)) {
        el.textContent = dict[key];
      }
    });

    if (langSelect) langSelect.value = lang;
    if (themeToggle) themeToggle.setAttribute("aria-label", dict.themeToggleAria);
    if (simInput) simInput.placeholder = dict.simPlaceholder;

    if (localeNotice && localeNoticeText && localeReadmeLink) {
      if (LOCALE_NOTICE[lang]) {
        localeNotice.hidden = false;
        localeNoticeText.textContent = LOCALE_NOTICE[lang];
        localeReadmeLink.setAttribute("href", "https://github.com/Surfire/Lumen/blob/main/docs/i18n/README." + lang + ".md");
        localeReadmeLink.textContent = "docs/i18n/README." + lang + ".md ↗";
      } else {
        localeNotice.hidden = true;
      }
    }

    document.querySelectorAll(".copy-btn.copied .copy-label").forEach(function (lbl) {
      lbl.textContent = dict.copiedBtn;
    });

    syncOSHighlight(dict);
    renderSimulator();

    try {
      localStorage.setItem("lumen-lang", lang);
    } catch (e) {}
  }

  if (langSelect) {
    langSelect.addEventListener("change", function () {
      applyLang(langSelect.value);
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

  heroTabs.forEach(function (tab) {
    tab.addEventListener("click", function () {
      var target = tab.dataset.heroTab === "simulator" ? "simulator" : "demos";
      heroTabs.forEach(function (btn) {
        var active = btn.dataset.heroTab === target;
        btn.classList.toggle("is-active", active);
        btn.setAttribute("aria-selected", active ? "true" : "false");
      });
      if (heroPanelDemos) heroPanelDemos.hidden = target !== "demos";
      if (heroPanelSim) heroPanelSim.hidden = target !== "simulator";
      if (target === "simulator" && simInput) {
        renderSimulator();
        simInput.focus();
      }
    });
  });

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

  document.querySelectorAll("[data-copy-target]").forEach(function (btn) {
    var timer = null;
    btn.addEventListener("click", function () {
      var targetEl = document.getElementById(btn.dataset.copyTarget);
      if (!targetEl) return;
      var text = targetEl.textContent.trim();
      var label = btn.querySelector(".copy-label");
      var done = function () {
        var dict = getDict(resolveLang());
        btn.classList.add("copied");
        if (label) label.textContent = dict.copiedBtn;
        if (timer) clearTimeout(timer);
        timer = setTimeout(function () {
          var current = getDict(resolveLang());
          btn.classList.remove("copied");
          if (label) label.textContent = current.copyBtn;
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
  });

  /* Preserved Interactive Hero Command Bar Simulator */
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
      title: { zh: "Lumen_v0.13_实机录屏_4K.mov", en: "Lumen_v0.13_Desktop_Capture_4K.mov" },
      sub: { zh: "~/Movies/Releases · 84.2 MB", en: "~/Movies/Releases · 84.2 MB" },
      badge: { zh: "84.2 MB", en: "84.2 MB" },
      tag: { zh: "s:>10mb · 0.31 ms", en: "s:>10mb · 0.31 ms" },
      previewTitle: { zh: "Lumen_v0.13_实机录屏_4K.mov", en: "Lumen_v0.13_Desktop_Capture_4K.mov" },
      previewHtml: {
        zh: "<h4>结构化大小过滤命中</h4><p>通过 <code>s:&gt;10mb</code> 亚毫秒筛选大体积素材，支持叠加 <code>m:7d</code>（最近 7 天）与 <code>kind:video</code>。</p>",
        en: "<h4>Sub-Millisecond Size Filter</h4><p>Filtered instantly via <code>s:&gt;10mb</code>. Combine with <code>m:7d</code> (modified in 7 days) or <code>kind:video</code>.</p>"
      },
      meta: ["84.2 MB", "3840×2160", "60 fps"]
    },
    {
      id: "big-dmg",
      keywords: "s:>10mb size dmg universal installer 安装包",
      sizeMb: 28,
      icon: "DMG",
      title: { zh: "Lumen-0.13.1-macos-universal.dmg", en: "Lumen-0.13.1-macos-universal.dmg" },
      sub: { zh: "~/Downloads · 28.4 MB", en: "~/Downloads · 28.4 MB" },
      badge: { zh: "28.4 MB", en: "28.4 MB" },
      tag: { zh: "s:>10mb · Universal", en: "s:>10mb · Universal" },
      previewTitle: { zh: "Lumen-0.13.1-macos-universal.dmg", en: "Lumen-0.13.1-macos-universal.dmg" },
      previewHtml: {
        zh: "<h4>原生通用二进制体积</h4><p>Rust + AppKit/SwiftUI Universal 原生安装包仅 <strong>28.4 MB</strong>，Windows 安装版仅 <strong>6.37 MB</strong>。</p>",
        en: "<h4>Native Universal Footprint</h4><p>Rust + AppKit/SwiftUI Universal disk image weighs just <strong>28.4 MB</strong> (Windows setup is <strong>6.37 MB</strong>)—no bloated Electron runtime.</p>"
      },
      meta: ["28.4 MB", "Universal arm64+x64", "MIT"]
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
    if (!clean || clean.indexOf(":") !== -1 || /^(qa|tr|cb|win)\b/i.test(clean)) return safe;
    var parts = clean.split(/\s+/).filter(function (p) { return p.length >= 1; });
    if (!parts.length) return safe;
    if (clean.toLowerCase() === "xm") {
      return safe.replace(/(厦门|项目|Xiamen|Project)/gi, "<mark>$1</mark>");
    }
    var escaped = parts.map(function (p) { return p.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"); });
    var re = new RegExp("(" + escaped.join("|") + ")", "gi");
    return safe.replace(re, "<mark>$1</mark>");
  }

  function buildSimScenario(rawQuery, langKey) {
    var lang = langKey === "zh-CN" || langKey === "zh-TW" ? "zh" : "en";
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
            icon: "TR",
            title: lang === "zh" ? "划词直通翻译 · ⌘↵ 原位替换" : "Selection Translation · ⌘↵ Replace",
            sub: customText || (lang === "zh" ? "已捕获选区：Zero silent cloud pulls, sub-ms local search." : "Captured selection: 零云端静默拉取，亚毫秒本地全盘搜。"),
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

    if (/^cb(\s|$)/i.test(lower)) {
      return {
        latency: "0.18 ms local",
        items: [
          {
            icon: "1",
            title: lang === "zh" ? "Q3 架构评审要点（已多选 #1）" : "Q3 Architecture Notes (Selected #1)",
            sub: lang === "zh" ? "独立热键无前缀直达 · 文本条目 · Shift/⌘/Ctrl 多选" : "Dedicated hotkey, prefix-free · Text · Shift/⌘/Ctrl multi-select",
            badge: "#1 Text",
            tag: lang === "zh" ? "多选合并 · ⌘/Ctrl+↵" : "Merge & Paste · ⌘/Ctrl+↵",
            previewTitle: lang === "zh" ? "已选 2 项 · 图文混选富文本预览" : "2 Selected · Mixed Rich Preview",
            previewHtml: lang === "zh"
              ? "<h4>① 文本条目</h4><p class=\"sim-preview-excerpt\">Q3 架构评审要点：Schema v6 外置 FTS5、双击修饰键唤醒、可选局域网 HTTP。</p><h4>② 截图条目（精确筛选 <code>图片</code> / <code>image</code>）</h4><p>按 <code>Enter</code> 以 RTFD / <code>CF_HTML</code> 富文本混贴；按 <code>⌘/Ctrl+↵</code> 连续粘贴并返回保留筛选与选区。</p>"
              : "<h4>① Text Clip</h4><p class=\"sim-preview-excerpt\">Q3 notes: Schema v6 external FTS5, double-tap modifier wake, opt-in LAN HTTP.</p><h4>② Screenshot (exact <code>image</code> / <code>图片</code> filter)</h4><p>Press <code>Enter</code> to paste mixed RTFD / <code>CF_HTML</code>; press <code>⌘/Ctrl+↵</code> to paste and return keeping filter &amp; selection.</p>",
            meta: ["Inline Edit & Merge", "Delete Confirm", "Age × Type Cleanup"]
          },
          {
            icon: "2",
            title: lang === "zh" ? "剪贴板截图 1280×720（已多选 #2）" : "Clipboard Screenshot 1280×720 (Selected #2)",
            sub: lang === "zh" ? "图片条目 · 32 MiB 预算保护 · 不泄漏内部文件路径" : "Image clip · 32 MiB budget guard · Never leaks media paths",
            badge: "#2 IMG",
            tag: lang === "zh" ? "RTFD / CF_HTML" : "RTFD / CF_HTML",
            previewTitle: lang === "zh" ? "安全与清理边界" : "Safety & Cleanup Guardrails",
            previewHtml: lang === "zh"
              ? "<p>默认关闭、跳过 <code>rdpclip.exe</code> 远程桌面桥与 5 类密码管理器标记；支持删除二次确认与按 <code>last_pasted</code> 年龄×类型清理（保留固定项，不删原文件）。</p>"
              : "<p>Off by default, skips <code>rdpclip.exe</code> and 5 password-manager markers; delete confirmation dialog plus age×type cleanup using <code>last_pasted</code> (keeps pins &amp; original files).</p>",
            meta: ["Opt-in Default Off", "last_pasted Tracked", "Zero Orig Delete"]
          }
        ]
      };
    }

    if (/^win(\s|$)/i.test(lower)) {
      var layouts = [
        {
          icon: "2:1",
          title: lang === "zh" ? "左侧 2/3 分屏（2:1）" : "Left Two-Thirds (2:1)",
          sub: lang === "zh" ? "适合代码编辑器 + 右侧预览/文档" : "Ideal for IDE + side preview/docs",
          badge: "2:1",
          ratio: [66, 34],
          active: 0
        },
        {
          icon: "1:2",
          title: lang === "zh" ? "右侧 1/3 分屏（1:2）" : "Right One-Third (1:2)",
          sub: lang === "zh" ? "适合终端、AI 助手或参考文档" : "Ideal for terminal, AI chat, or docs",
          badge: "1:2",
          ratio: [66, 34],
          active: 1
        },
        {
          icon: "70%",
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
