(function () {
  var COPY = {
    zh: {
      pageTitle: "Lumen — macOS 毫秒全盘搜、弹窗秒切与免费本地 AI",
      pageDescription: "Lumen 是专为 Apple Silicon macOS 打造的 MIT 开源极速启动器：167 万文件 ~1 ms 毫秒秒搜、文件弹窗 Quick Switch、划词翻译替换、永久常用短语与免费离线 AI。",
      skip: "跳到主要内容",
      navDemos: "实机演示",
      navPillars: "核心能力",
      navBenchmarks: "性能实测",
      navCoexist: "生态共存",
      navPrivacy: "隐私底线",
      heroBadge: "v0.7.2 · Apple Silicon · macOS 14+ · MIT 开源",
      heroStack: "Rust 引擎 + AppKit / SwiftUI 原生界面",
      heroTitle: "Mac 终于不用再羡慕 Everything 和 Listary 了 —— 还免费送你本地 AI。",
      heroSubtitle: "把 167 万文件 ~1 ms 秒搜、打开/保存弹窗秒切目录、划词直译与原位替换、永久常用短语以及离线多模态 AI，收进一个零订阅的原生热键里。",
      ctaDownload: "下载 Lumen-macos-arm64.dmg",
      ctaRepo: "查看 GitHub 源码",
      copyBtn: "复制命令",
      copiedBtn: "已复制",
      brewNote: "适用于 Apple Silicon（M1 及以上）与 macOS 14 Sonoma+。社区版未付费公证；若直接下载 DMG 首次提示“无法验证开发者”，在终端执行一次 xattr -dr com.apple.quarantine \"/Applications/Lumen.app\" 即可。",
      demosTitle: "真实 macOS 录屏，所见即所得",
      demosLead: "不靠概念渲染图。下面两段均来自真实桌面环境录制，展示文件弹窗秒切与跨应用划词替换。",
      demo1Title: "打开 / 保存弹窗秒切（Quick Switch）",
      demo1Desc: "在 Chrome、微信、文本编辑等系统文件弹窗里呼出 Lumen，置顶访达开着的路径或全盘模糊搜目录，回车直切弹窗路径——另存为严格保留原文件名，零剪贴板污染。",
      demo2Title: "划词直通 & ⌘↵ 原位替换",
      demo2Desc: "支持原生应用、浏览器与 Electron / Antigravity 选区；直敲 tr 翻译后按 ⌘↵ 原位替换原文。剪贴板仅采纳运行期间 60 秒内新复制，用过或按 ⌘⇧⌫ 剥离即静默。",
      pillarsTitle: "三大核心支柱，把零散效率工具收进一个原生入口",
      pillarsLead: "从找文件、看全文、切弹窗到翻译与搜图，全部基于统一 Rust 索引核与 AppKit/SwiftUI 原生界面。",
      pillar1Title: "~1 ms 全盘秒搜 & 命中页精读预览",
      pillar1Body: "彻底摆脱 Spotlight mds 假死与漏搜。开箱支持全拼、首字母与 vsc/wx/ps 缩写，按 ⌘Y 内嵌预览或按空格弹浮窗，直接渲染 Markdown、Word、多工作表 Excel 与琥珀色高亮的 PDF 命中页。",
      pillar2Title: "弹窗 Quick Switch & Tab 目录作用域",
      pillar2Body: "在打开/保存面板一键跳入目标目录。日常搜索选中文件夹按 Tab 锁进带空格安全的面包屑作用域（Backspace 退级、Esc 退出），或用短别名限定项目，配合 ⌘K 复制真实文件实体与终端直达。",
      pillar3Title: "免费离线 AI + 60s 划词与永久短语",
      pillar3Body: "内置 Gemma 2（支持 HF-Mirror）或对接本机回环 oMLX / Ollama，实现断网 qa 问答、tr 划词翻译与 img 以文搜图；独立永久常用短语库（{{date}} / {{clipboard}}）永不被剪贴板历史冲掉。",
      showcaseCaption: "实机截图：Tab 目录面包屑下钻、上下文操作菜单与 PDF 命中页琥珀色高亮内嵌预览（自动随系统深浅色切换）。",
      benchTitle: "可复现的实测性能，诚实标明内存边界",
      benchLead: "数据在 Apple Silicon（M5 Max · 128 GiB）通过仓库基准脚本实测，同时对 16GB / 24GB 主流内存机型自动做硬上限保护。",
      stat1Label: "1,667,692 真实磁盘文件拼音/中文命中，空查询 1.75 ms 排空",
      stat2Label: "167 万全盘文件名引擎常驻内存（合成 100 万文件 137.6 MiB）",
      stat3Val: "快 6× p95",
      stat3Label: "冷启动 CLI 7.76 ms 对比 Spotlight mdfind 46.51 ms；GUI 常驻 0.031 ms",
      stat4Label: "699,050 × 768 维紧凑 f16 向量评分（1,024 MiB 向量内存，NEON 38× 加速）",
      memTitle: "16GB / 24GB Apple Silicon 机型内存说明",
      memPill: "动态物理内存预算",
      memBody: "如果只使用核心全盘秒搜、弹窗 Quick Switch、预览与常用短语，Lumen 仅加载文件名内存引擎，实测约 31–145 MiB（小于 64 GB 内存的 Mac 硬上限 256 MiB），16GB 机型毫无压力。开启可选离线语义与以文搜图后，向量缓存按物理内存自动按比例封顶：文本向量取物理内存 2.5%（16GB 约 410 MiB / 24GB 约 614 MiB，上限 1,024 MiB），图像向量取 1%（16GB 约 164 MiB / 24GB 约 246 MiB，上限 512 MiB），后台嵌入并随温控与电池自动降速静音。",
      coexistTitle: "不必二选一：与 Raycast / Alfred 和平共存",
      coexistLead: "不需要推翻你顺手的 SaaS 插件工作流。把专业的事留给各自擅长的入口。",
      coexistOtherTag: "保留 Raycast / Alfred",
      coexistOtherTitle: "继续处理你的云端与商店生态",
      coexistOtherBody: "Linear、Jira、Notion、Figma、GitHub PR 通知与数百款社区 SaaS 扩展照常放在 ⌘Space，完全不用迁移习惯。",
      coexistLumenTag: "绑定 Lumen",
      coexistLumenTitle: "接管全盘文件、弹窗与本地隐私工作流",
      coexistLumenBody: "负责 Spotlight 经常漏搜的百万级全盘与中文拼音检索、打开/保存弹窗 Quick Switch、Office/PDF 原页预览、划词翻译替换，以及零外传的本地 AI 问答与搜图。",
      privacyTitle: "4 条写进工程边界的隐私与系统底线",
      privacyLead: "不靠一纸免责声明，所有底线直接锚定在 macOS 内核标记与权限隔离上。",
      priv1Title: "云盘占位文件零偷下载，NAS 不存密码",
      priv1Body: "内核级禁用 dataless 物化。iCloud Drive / OneDrive “仅在线”文件仅索引元数据绝不静默拉取，仅当你主动按 ⌘Y 预览才展示可取消进度环；外置盘与 SMB/NFS/AFP/WebDAV 共享独立管理且不落盘凭据。",
      priv2Tag: "零遥测 · 100% 本地优先",
      priv2Title: "零账号绑定，无搜索记录上传",
      priv2Body: "没有分析埋点、不收集搜索历史；使用频率偏好仅以本地不可逆哈希记录；AI 翻译与问答仅在你主动回车提交时发往你指定的本机回环或自定义端点。",
      priv3Tag: "密码框硬中止 · 60s 剪贴板",
      priv3Title: "敏感焦点立即退避，告别陈年剪贴板打扰",
      priv3Body: "焦点处于密码框或 5 类密码管理器标记时立即硬中止，不碰选区也不碰剪贴板；后台仅看变更计数而不偷读正文，只接管运行期间最近 60 秒内新复制的纯文本。",
      priv4Tag: "最小权限 · 按需授权",
      priv4Title: "核心搜索开箱即用，通讯录与日历默认关闭",
      priv4Body: "全盘检索、文件预览、常用短语、词典与汇率无需额外隐私弹窗；仅弹窗 Quick Switch、划词与分屏请求一次辅助功能权限；通讯录、日历与提醒事项默认全关且零主动 TCC 弹窗。",
      footReleases: "下载 Releases",
      footDiscussions: "社区讨论 Discussions",
      footContributing: "贡献指南",
      footChangelog: "更新日志",
      langToggleLabel: "EN",
      langToggleAria: "Switch to English",
      themeToggleAria: "切换浅色或深色外观"
    },
    en: {
      pageTitle: "Lumen — ~1 ms Whole-Disk Search, Quick Switch & Offline AI for macOS",
      pageDescription: "MIT-licensed native Rust + AppKit/SwiftUI launcher for Apple Silicon macOS: ~1 ms search across 1.67M+ files, Open/Save Quick Switch, cross-app translation, permanent Snippets, and free offline AI.",
      skip: "Skip to main content",
      navDemos: "Live Demos",
      navPillars: "Workflows",
      navBenchmarks: "Benchmarks",
      navCoexist: "Coexistence",
      navPrivacy: "Privacy",
      heroBadge: "v0.7.2 · Apple Silicon · macOS 14+ · MIT Open Source",
      heroStack: "Rust Engine + Native AppKit / SwiftUI",
      heroTitle: "Everything-speed whole-disk search meets Open/Save Quick Switch and free offline AI on macOS.",
      heroSubtitle: "One native hotkey replaces Spotlight lag—uniting ~1 ms search across 1.67M+ files, Open/Save folder jumping, cross-app translation with in-place replace, permanent Snippets, and local AI with zero subscriptions.",
      ctaDownload: "Download Lumen-macos-arm64.dmg",
      ctaRepo: "View Source on GitHub",
      copyBtn: "Copy",
      copiedBtn: "Copied",
      brewNote: "Requires Apple Silicon (M1+) and macOS 14 Sonoma+. Community builds are ad-hoc signed without Apple notarization; if DMG launch prompts Gatekeeper, run xattr -dr com.apple.quarantine \"/Applications/Lumen.app\" once.",
      demosTitle: "Real macOS recordings, zero mockups",
      demosLead: "Both clips were captured live on desktop macOS showing Open/Save Quick Switch and cross-app selection replacement.",
      demo1Title: "Open / Save Dialog Quick Switch",
      demo1Desc: "Summon Lumen inside Chrome, WeChat, TextEdit, or any macOS file dialog to pin active Finder windows or fuzzy-jump folders—preserving Save-As filenames with zero clipboard pollution.",
      demo2Title: "Selection Pass-Through & ⌘↵ Replace",
      demo2Desc: "Captures selections across native apps, browsers, and Electron/Antigravity; type tr to translate and press ⌘↵ to replace in place. Clipboard fallback only reads new 60s copies and stays silent once used or cleared via ⌘⇧⌫.",
      pillarsTitle: "Three flagship pillars in one zero-subscription native bar",
      pillarsLead: "Built from a single Rust index core and native AppKit/SwiftUI views—no bloated Electron runtime.",
      pillar1Title: "~1 ms Whole-Disk Search & Matched-Page Previews",
      pillar1Body: "No Spotlight mds stalls. Built-in Chinese pinyin, initials, and app aliases (vsc, ps, wx) resolve in ~1 ms, while ⌘Y inline preview and Space floating preview render Markdown, Word, multi-sheet Excel tabs, code, and amber-highlighted PDF match pages.",
      pillar2Title: "Open/Save Quick Switch & Tab Folder Scope",
      pillar2Body: "Jump straight into target folders inside Open/Save sheets. In daily search, press Tab on any folder for space-safe breadcrumbs (Backspace pops up, Esc exits) or filter by project alias, paired with ⌘K Copy File and Open in Terminal.",
      pillar3Title: "Free Offline AI + 60s Selection & Snippets",
      pillar3Body: "Download Gemma 2 (HuggingFace or HF-Mirror) or point tr/qa to local 127.0.0.1 oMLX/Ollama endpoints while keeping offline img visual search independent. Dedicated Snippets ({{date}}, {{clipboard}}) never get evicted by clipboard history.",
      showcaseCaption: "Live capture: Tab folder breadcrumb scoping, context actions, and inline amber-highlighted PDF preview (automatically follows Light/Dark mode).",
      benchTitle: "Verified benchmarks with honest memory limits",
      benchLead: "Measured on Apple Silicon (M5 Max · 128 GiB) using repository benchmark scripts, with automatic physical-RAM scaling for 16GB and 24GB Macs.",
      stat1Label: "Lookup latency across 1,667,692 real disk items; empty misses drain in 1.75 ms",
      stat2Label: "Resident RAM for the 1.67M filename engine (137.6 MiB for 1M synthetic APFS files)",
      stat3Val: "6× faster p95",
      stat3Label: "Cold CLI 7.76 ms vs Spotlight mdfind 46.51 ms; persistent GUI IPC runs at 0.031 ms",
      stat4Label: "Compact f16 scoring over 699,050 × 768 vectors (1,024 MiB RAM, 38× NEON speedup)",
      memTitle: "Memory Note for 16GB & 24GB Apple Silicon Macs",
      memPill: "Dynamic RAM Scaling",
      memBody: "Pure filename search, Quick Switch, previews, and Snippets run without loading any AI model and stay around 31–145 MiB (capped at 256 MiB on <64 GB Macs)—lightweight on 16GB machines. Optional offline semantic budgets scale automatically to host RAM: text vectors cap at 2.5% of RAM (~410 MiB on 16GB / ~614 MiB on 24GB, max 1,024 MiB) and image vectors cap at 1% (~164 MiB on 16GB / ~246 MiB on 24GB, max 512 MiB), pacing around thermals and battery.",
      coexistTitle: "Keep Raycast or Alfred—run them side by side",
      coexistLead: "You do not have to abandon your SaaS integrations. Let each launcher handle what it does best.",
      coexistOtherTag: "Keep Raycast / Alfred",
      coexistOtherTitle: "SaaS workflows & extension ecosystem",
      coexistOtherBody: "Keep Linear, Jira, Notion, Figma, GitHub PRs, and hundreds of cloud integrations on ⌘Space without breaking muscle memory.",
      coexistLumenTag: "Bind Lumen",
      coexistLumenTitle: "Whole-disk files, Quick Switch & local AI",
      coexistLumenBody: "Use Lumen on ⌥Space for ~1 ms whole-disk and pinyin search that Spotlight misses, Open/Save dialog jumping, matched-page document previews, cross-app translation, and private offline AI.",
      privacyTitle: "Four hard privacy boundaries enforced in code",
      privacyLead: "Anchored in macOS kernel flags and process isolation—not just promises in a privacy policy.",
      priv1Title: "Zero silent cloud pulls & zero stored NAS passwords",
      priv1Body: "Enforces NoMaterialization and SF_DATALESS checks at the kernel handle level. Online-only iCloud/OneDrive placeholders are indexed by metadata only (explicit ⌘Y preview shows a cancellable progress ring); USB and SMB/NFS/AFP/WebDAV shares stay separate without saving credentials.",
      priv2Tag: "Zero Telemetry · Local-First",
      priv2Title: "No accounts, tracking, or query uploads",
      priv2Body: "Zero analytics or search logging. Query affinity stores irreversible local hashes only, and tr/qa prompts leave your Mac only when you press Return against an endpoint you configured.",
      priv3Tag: "Password Hard-Abort · 60s Clipboard",
      priv3Title: "Aborts on password fields, avoids stale clipboard spam",
      priv3Body: "Focused password fields and 5 password-manager markers hard-abort before touching selection or pasteboard. Background checks inspect only change counts—never reading text—and cap fallback to 60s-fresh copies.",
      priv4Tag: "Minimal Permissions · Opt-In",
      priv4Title: "Instant file search; Contacts & Calendar off by default",
      priv4Body: "Search, previews, Snippets, Dictionary, and FX math work immediately with zero permission prompts. Accessibility is requested once for Quick Switch, selection, and tiling; Contacts/Calendar/Reminders ship off by default.",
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
  var previewImg = document.getElementById("search-preview-img");
  var darkQuery = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;
  var copyTimer = null;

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

    document.querySelectorAll("[data-src-zh][data-src-en]").forEach(function (img) {
      img.setAttribute("src", lang === "zh" ? img.dataset.srcZh : img.dataset.srcEn);
    });

    document.querySelectorAll("[data-alt-zh][data-alt-en]").forEach(function (img) {
      img.setAttribute("alt", lang === "zh" ? img.dataset.altZh : img.dataset.altEn);
    });

    if (langToggleLabel) langToggleLabel.textContent = dict.langToggleLabel;
    if (langToggle) langToggle.setAttribute("aria-label", dict.langToggleAria);
    if (themeToggle) themeToggle.setAttribute("aria-label", dict.themeToggleAria);
    if (copyBtn && copyBtn.classList.contains("copied") && copyLabel) {
      copyLabel.textContent = dict.copiedBtn;
    }
    try {
      localStorage.setItem("lumen-lang", lang);
    } catch (e) {}
  }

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
          copyLabel.textContent = current.copyBtn;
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
