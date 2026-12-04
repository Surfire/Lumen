(function () {
  var COPY = {
    zh: {
      pageTitle: "Lumen — macOS & Windows 毫秒全盘搜、弹窗秒切与免费本地 AI",
      pageDescription: "Lumen 是专为 macOS（Apple Silicon）与 Windows 11/10 打造的 MIT 开源原生极速启动器：百万文件 ~1 ms 毫秒秒搜、文件弹窗 Quick Switch、资源管理器空格 QuickLook、连续滚动 PDF 与 Word 预览、划词翻译替换与免费离线 AI。",
      skip: "跳到主要内容",
      navPlatforms: "双端原生",
      navDemos: "实机演示",
      navPillars: "核心能力",
      navBenchmarks: "性能实测",
      navCoexist: "生态共存",
      navPrivacy: "隐私底线",
      heroBadge: "v0.8.0 · macOS 14+ & Windows 11/10 · MIT 开源",
      heroStack: "Rust 共享内核 + macOS AppKit/SwiftUI & Windows Win32/WebView2 原生外壳",
      heroTitle: "macOS 与 Windows 统一原生极速搜索 —— 还免费送你本地 AI。",
      heroSubtitle: "共享自研 Rust 毫秒级索引核，一套热键打通 Apple Silicon macOS 与 Windows 11/10：百万文件 ~1 ms 秒搜、打开/保存弹窗秒切、资源管理器空格 QuickLook、连续滚动 PDF/Word 预览、划词直译与免费离线 AI。",
      ctaDownloadMac: "下载 macOS 版 (.dmg)",
      ctaDownloadWin: "下载 Windows 版 (安装版 / 便携版)",
      ctaRepo: "查看 GitHub 源码",
      copyBtn: "复制命令",
      copyUrlBtn: "复制链接",
      copiedBtn: "已复制",
      installCmdMac: "brew install --cask --no-quarantine surfire/tap/lumen",
      installCmdWin: "https://github.com/Surfire/Lumen/releases",
      brewNoteMac: "适用于 Apple Silicon（M1 及以上）与 macOS 14 Sonoma+。支持 App 内原位自动更新（含正式版/测试版通道）；若希望更新后永久保留辅助功能与目录权限，可执行一次 scripts/setup-local-signing.sh。",
      brewNoteWin: "适用于 Windows 11 / 10（x64，内置 Edge WebView2 Runtime）。提供免 UAC 每用户安装版（setup.exe）与零残留便携版（portable.zip），内置资源管理器空格 QuickLook、连续滚动 PDF 预览与正式版/测试版双通道更新。",
      platformsTitle: "v0.8.0 双端原生：macOS 与 Windows 一套肌肉记忆",
      platformsLead: "共享同一套 Rust 内存索引核、拼音分词、离线全文/向量引擎与零云盘拉取安全边界，分别以原生系统壳贴合各自平台习惯。",
      platMacTag: "Apple Silicon · macOS 14+",
      platMacTitle: "macOS 原生 AppKit / SwiftUI 体验",
      platMacBody: "FSEvents 实时增量监听、⌘Y 持续零抖动内嵌预览与空格自适应浮窗、目录+文件名加权排序、PgUp/PgDn/Home/End 全键盘导航、PDF 命中页高亮、系统文件弹窗 Quick Switch、横竖屏自适应分屏，以及支持本地签名重签的原位自动更新（保留系统授权）。",
      platWinTag: "Windows 11 / 10 · x64",
      platWinTitle: "Windows 原生 Win32 + WebView2 体验",
      platWinBody: "告别 Electron 臃肿。支持资源管理器按空格即开类 macOS QuickLook（图/音视频流/代码/Office/PDF）、连续滚动可缩放 PDF、无锁防抖 Ctrl+Y 秒切 Word、PgUp/PgDn/Home/End 列表导航、NTFS 多盘与 MFT 加速、免 UAC 安装与便携版（portable.flag）。",
      demosTitle: "官方发布短片与真实桌面录屏",
      demosLead: "先看 30 秒极速概览与 60 秒全特性对比评测，再看未经剪辑的真实桌面录屏演示（macOS 与 Windows 保持一致的键盘心智模型）。",
      film1Badge: "30s · 发布快览",
      film1Title: "一键，全到位：v0.8.0 双端发布短片",
      film1Desc: "30 秒速览百万文件 ~1 ms 秒搜、离线以文搜图、智能比例分屏（win 21）、145 MB 轻量常驻与 MIT 免费开源。",
      film2Badge: "60s · 深度评测",
      film2Title: "全特性演示 · Spotlight 对比 · 品类账单",
      film2Desc: "完整拆解 PDF 命中页琥珀高亮、弹窗 Quick Switch、划词 tr 原位替换、永久短语库、实测 6 倍 p95 对比与隐私安全边界。",
      demo1Title: "打开 / 保存弹窗秒切（Quick Switch）",
      demo1Desc: "在 Chrome、Edge、微信等系统文件弹窗里呼出 Lumen，置顶访达/资源管理器开着的路径或全盘模糊搜目录，回车直切弹窗路径——另存为严格保留原文件名，零剪贴板污染。",
      demo2Title: "划词直通 & ⌘↵ / Ctrl+↵ 原位替换",
      demo2Desc: "支持原生应用、浏览器（含 Edge/Chrome）与 Electron / Antigravity 选区；直敲 tr 翻译后一键原位替换原文。剪贴板仅采纳运行期间 60 秒内新复制，用过或主动剥离即静默。",
      pillarsTitle: "三大核心支柱，把零散效率工具收进一个原生入口",
      pillarsLead: "从找文件、看全文、切弹窗到翻译与搜图，macOS 与 Windows 全部基于统一 Rust 索引核与各自原生系统壳。",
      pillar1Title: "~1 ms 全盘秒搜 & 流畅全格式预览",
      pillar1Body: "摆脱系统搜索假死与漏搜。开箱支持全拼、首字母与 vsc/wx/ps 缩写，按 ⌘Y / Ctrl+Y 内嵌预览或按空格弹浮窗（Windows 还支持资源管理器空格 QuickLook），渲染 Markdown、无锁防抖 Word、多表 Excel 与连续滚动/命中页高亮 PDF。",
      pillar2Title: "弹窗 Quick Switch & Tab 目录作用域",
      pillar2Body: "在打开/保存面板一键跳入目标目录。日常搜索选中文件夹按 Tab 锁进带空格安全的面包屑作用域（Backspace 退级、Esc 退出），或用短别名限定项目，配合 ⌘K / Ctrl+K 复制真实文件实体与终端直达。",
      pillar3Title: "免费离线 AI + 60s 划词与永久短语",
      pillar3Body: "内置 Gemma 2（支持 HF-Mirror、Metal / Vulkan GPU 加速）或对接本机回环 oMLX / Ollama，实现断网 qa 问答、tr 划词翻译与 img 以文搜图；独立永久常用短语库（{{date}} / {{clipboard}}）与图文剪贴板历史永不互挤。",
      showcaseCaption: "实机截图：Tab 目录面包屑下钻、上下文操作菜单与 PDF 命中页琥珀色高亮内嵌预览（自动随系统深浅色切换）。",
      benchTitle: "可复现的实测性能，诚实标明内存边界",
      benchLead: "以下核心索引引擎数据在 Apple Silicon（M5 Max · 128 GiB）通过仓库基准脚本实测（macOS 与 Windows 共用同一 Rust 检索核），同时对 16GB / 24GB 机型自动做内存上限保护。",
      stat1Label: "1,667,692 真实磁盘文件拼音/中文命中，空查询 1.75 ms 排空",
      stat2Label: "167 万全盘文件名引擎常驻内存（合成 100 万文件 137.6 MiB）",
      stat3Val: "快 6× p95",
      stat3Label: "冷启动 CLI 7.76 ms 对比 Spotlight mdfind 46.51 ms；GUI 常驻 0.031 ms",
      stat4Label: "699,050 × 768 维紧凑 f16 向量评分（1,024 MiB 向量内存，NEON 38× 加速）",
      memTitle: "16GB / 24GB 机型内存说明",
      memPill: "动态物理内存预算",
      memBody: "如果只使用核心全盘秒搜、弹窗 Quick Switch、预览与常用短语，Lumen 仅加载文件名内存引擎，实测约 31–145 MiB（小于 64 GB 内存的机型硬上限 256 MiB），16GB 机型毫无压力。开启可选离线语义与以文搜图后，向量缓存按物理内存自动按比例封顶：文本向量取物理内存 2.5%（16GB 约 410 MiB / 24GB 约 614 MiB，上限 1,024 MiB），图像向量取 1%（16GB 约 164 MiB / 24GB 约 246 MiB，上限 512 MiB），后台嵌入并随温控与电池自动降速静音。",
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
      footerBrand: "Lumen v0.8.0 · MIT 开源 · 用 ♥ 与 Gemini 打造",
      footReleases: "下载 Releases",
      footDiscussions: "社区讨论 Discussions",
      footContributing: "贡献指南",
      footChangelog: "更新日志",
      langToggleLabel: "EN",
      langToggleAria: "Switch to English",
      themeToggleAria: "切换浅色或深色外观"
    },
    en: {
      pageTitle: "Lumen — ~1 ms Whole-Disk Search, Quick Switch & Offline AI for macOS & Windows",
      pageDescription: "MIT-licensed native Rust launcher for Apple Silicon macOS and Windows 11/10: ~1 ms whole-disk search, Open/Save Quick Switch, Windows Explorer Space QuickLook, continuous PDF & Word previews, cross-app translation, and free offline AI.",
      skip: "Skip to main content",
      navPlatforms: "Cross-Platform",
      navDemos: "Live Demos",
      navPillars: "Workflows",
      navBenchmarks: "Benchmarks",
      navCoexist: "Coexistence",
      navPrivacy: "Privacy",
      heroBadge: "v0.8.0 · macOS 14+ & Windows 11/10 · MIT Open Source",
      heroStack: "Shared Rust Core + Native macOS AppKit/SwiftUI & Windows Win32/WebView2",
      heroTitle: "Everything-speed whole-disk search, Quick Switch, and free offline AI — now on macOS & Windows.",
      heroSubtitle: "Powered by one shared Rust index core across Apple Silicon macOS and Windows 11/10: ~1 ms whole-disk search, Open/Save folder jumping, Explorer Space QuickLook, continuous PDF & instant Word previews, cross-app translation, and local AI with zero subscriptions.",
      ctaDownloadMac: "Download for macOS (.dmg)",
      ctaDownloadWin: "Download for Windows (Setup / Portable)",
      ctaRepo: "View Source on GitHub",
      copyBtn: "Copy",
      copyUrlBtn: "Copy URL",
      copiedBtn: "Copied",
      installCmdMac: "brew install --cask --no-quarantine surfire/tap/lumen",
      installCmdWin: "https://github.com/Surfire/Lumen/releases",
      brewNoteMac: "Requires Apple Silicon (M1+) and macOS 14 Sonoma+. Supports verified in-place auto-updates (Stable & Prerelease channels); run scripts/setup-local-signing.sh once to preserve Accessibility and folder permissions across updates.",
      brewNoteWin: "Requires Windows 11 / 10 (x64, built-in Edge WebView2 Runtime). Ships as a zero-UAC per-user installer (setup.exe) and portable ZIP (portable.flag) with Explorer Space QuickLook, continuous PDF viewer, and dual update channels.",
      platformsTitle: "v0.8.0 Native Dual-Platform: One Muscle Memory on macOS & Windows",
      platformsLead: "Both platforms share the exact same Rust in-memory index core, pinyin tokenizer, offline document/vector engine, and zero-hydration cloud guardrails—wrapped in true native OS shells.",
      platMacTag: "Apple Silicon · macOS 14+",
      platMacTitle: "Native macOS AppKit / SwiftUI",
      platMacBody: "Live FSEvents indexing, pinned zero-bounce ⌘Y inline & Space adaptive floating previews, path+filename smart ranking, PgUp/PgDn/Home/End navigation, amber-highlighted PDF jumps, Open/Save Quick Switch, orientation-aware tiling, and verified in-place auto-updates with local-signer TCC preservation.",
      platWinTag: "Windows 11 / 10 · x64",
      platWinTitle: "Native Windows Win32 + WebView2",
      platWinBody: "Zero Electron bloat. Brings macOS-style Space QuickLook to Windows Explorer (images, streaming video, code, Office, PDF), continuous scrollable/zoomable PDF, lock-free rapid Ctrl+Y Word switching, PgUp/PgDn/Home/End navigation, multi-drive NTFS & optional MFT acceleration, zero-UAC setup, and portable mode.",
      demosTitle: "Release films & real desktop captures",
      demosLead: "Watch the 30-second launch film and 60-second benchmark deep dive, followed by unedited desktop recordings—with aligned keyboard muscle memory across macOS and Windows.",
      film1Badge: "30s · Launch Film",
      film1Title: "Everything, in place: v0.8.0 Launch Film",
      film1Desc: "30-second tour of ~1 ms whole-disk search across 1.67M files, offline visual AI search, proportional tiling (win 21), 145 MB RAM footprint, and MIT open source.",
      film2Badge: "60s · Deep Dive",
      film2Title: "Full Workflows · Spotlight Benchmark · Category Ledger",
      film2Desc: "Complete walkthrough of amber-highlighted PDFs, Open/Save Quick Switch, in-place translation, permanent Snippets, verified 6× faster p95 benchmarks, and hard privacy boundaries.",
      demo1Title: "Open / Save Dialog Quick Switch",
      demo1Desc: "Summon Lumen inside Chrome, Edge, WeChat, or any system file dialog to pin active Finder/Explorer folders or fuzzy-jump across disks—preserving Save-As filenames with zero clipboard pollution.",
      demo2Title: "Selection Pass-Through & ⌘↵ / Ctrl+↵ Replace",
      demo2Desc: "Captures selections across native apps, browsers (incl. Edge/Chrome), and Electron/Antigravity; type tr to translate and replace editable text in place. Clipboard fallback caps to new 60s copies and stays silent once used or cleared.",
      pillarsTitle: "Three flagship pillars in one zero-subscription native bar",
      pillarsLead: "Built from one shared Rust index core with native AppKit/SwiftUI on macOS and native Win32/WebView2 on Windows—no bloated Electron runtime.",
      pillar1Title: "~1 ms Whole-Disk Search & Fluid All-Format Previews",
      pillar1Body: "No OS search stalls. Built-in Chinese pinyin, initials, and app aliases (vsc, ps, wx) resolve in ~1 ms, while ⌘Y / Ctrl+Y inline preview, Space floating preview, and Windows Explorer Space QuickLook render Markdown, lock-free Word, multi-sheet Excel, and continuous/highlighted PDF.",
      pillar2Title: "Open/Save Quick Switch & Tab Folder Scope",
      pillar2Body: "Jump straight into target folders inside Open/Save sheets. In daily search, press Tab on any folder for space-safe breadcrumbs (Backspace pops up, Esc exits) or filter by project alias, paired with ⌘K / Ctrl+K Copy File and Open in Terminal.",
      pillar3Title: "Free Offline AI + 60s Selection & Snippets",
      pillar3Body: "Download Gemma 2 (HuggingFace or HF-Mirror, Metal / Vulkan GPU acceleration) or point tr/qa to local 127.0.0.1 oMLX/Ollama endpoints while keeping offline img visual search independent. Dedicated Snippets ({{date}}, {{clipboard}}) and rich image/file clipboard history never collide.",
      showcaseCaption: "Live capture: Tab folder breadcrumb scoping, context actions, and inline amber-highlighted PDF preview (automatically follows Light/Dark mode).",
      benchTitle: "Verified benchmarks with honest memory limits",
      benchLead: "Core Rust engine metrics recorded on Apple Silicon (M5 Max · 128 GiB) via repository benchmark scripts (shared across macOS and Windows), with automatic physical-RAM scaling for 16GB and 24GB systems.",
      stat1Label: "Lookup latency across 1,667,692 real disk items; empty misses drain in 1.75 ms",
      stat2Label: "Resident RAM for the 1.67M filename engine (137.6 MiB for 1M synthetic APFS files)",
      stat3Val: "6× faster p95",
      stat3Label: "Cold CLI 7.76 ms vs Spotlight mdfind 46.51 ms; persistent GUI IPC runs at 0.031 ms",
      stat4Label: "Compact f16 scoring over 699,050 × 768 vectors (1,024 MiB RAM, 38× NEON speedup)",
      memTitle: "Memory Note for 16GB & 24GB Systems",
      memPill: "Dynamic RAM Scaling",
      memBody: "Pure filename search, Quick Switch, previews, and Snippets run without loading any AI model and stay around 31–145 MiB (capped at 256 MiB on <64 GB machines)—lightweight on 16GB systems. Optional offline semantic budgets scale automatically to host RAM: text vectors cap at 2.5% of RAM (~410 MiB on 16GB / ~614 MiB on 24GB, max 1,024 MiB) and image vectors cap at 1% (~164 MiB on 16GB / ~246 MiB on 24GB, max 512 MiB), pacing around thermals and battery.",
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
      footerBrand: "Lumen v0.8.0 · MIT License · Built with ♥ and Gemini",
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
    if (installPrompt) installPrompt.textContent = isWin ? ">" : "$";
    if (brewCmd) brewCmd.textContent = isWin ? dict.installCmdWin : dict.installCmdMac;
    if (installNote) installNote.textContent = isWin ? dict.brewNoteWin : dict.brewNoteMac;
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

  applyLang(resolveLang());
  syncThemeMedia();
})();
