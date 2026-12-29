//! Single-source-of-truth cross-platform Settings Search Catalog & Contextual Help (`?`)
//! guidance for Lumen (macOS `app/` via config-time FFI and Windows `windows/` directly).
//!
//! Zero UI dependencies, zero hot-path overhead (loaded once when Settings opens).

use crate::keybindings::Platform;
use serde::{Deserialize, Serialize};

/// Canonical settings tab identifier shared across macOS (`SettingsPage`) and Windows (`settings.html`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingsTab {
    General,
    Index,
    Ai,
    Quicklinks,
    Snippets,
    Scripts,
    About,
}

/// Optional disclosure/section expansion target triggered automatically when jumping from search.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsExpandTarget {
    PanelKeybindings,
    SystemPermissions,
    AdvancedMaintenance,
    LocalEmbeddingEngine,
}

/// A single searchable settings entry with bilingual titles, summaries, pinyin/synonym keywords,
/// target tab, DOM/SwiftUI scroll anchor ID, and optional auto-expand directive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsSearchEntry {
    pub id: String,
    pub tab: SettingsTab,
    pub anchor_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expand_target: Option<SettingsExpandTarget>,
    pub title_zh: String,
    pub title_en: String,
    pub summary_zh: String,
    pub summary_en: String,
    pub keywords: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help_id: Option<String>,
}

/// Contextual `?` help popover content for complex settings options.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsHelpEntry {
    pub id: String,
    pub title_zh: String,
    pub title_en: String,
    pub body_zh: String,
    pub body_en: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_zh: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_en: Option<String>,
}

/// Complete catalog payload returned once per Settings session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsCatalogSnapshot {
    pub items: Vec<SettingsSearchEntry>,
    pub help: Vec<SettingsHelpEntry>,
}

struct RawSearchDef {
    id: &'static str,
    tab: SettingsTab,
    anchor_id: &'static str,
    expand_target: Option<SettingsExpandTarget>,
    macos: bool,
    windows: bool,
    title_zh: &'static str,
    title_en: &'static str,
    summary_zh: &'static str,
    summary_en: &'static str,
    keywords: &'static [&'static str],
    help_id: Option<&'static str>,
}

struct RawHelpDef {
    id: &'static str,
    macos: bool,
    windows: bool,
    title_zh: &'static str,
    title_en: &'static str,
    body_zh: &'static str,
    body_en: &'static str,
    tip_zh: Option<&'static str>,
    tip_en: Option<&'static str>,
}

const SEARCH_DEFS: &[RawSearchDef] = &[
    // --- General ---
    RawSearchDef {
        id: "general.launch_at_login",
        tab: SettingsTab::General,
        anchor_id: "settings-sec-startup",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "登录时自动启动",
        title_en: "Launch at Login",
        summary_zh: "开机登录后在后台静默启动 Lumen",
        summary_en: "Start Lumen silently in the background on sign-in",
        keywords: &[
            "开机",
            "自启",
            "启动",
            "kaiji",
            "ziqi",
            "qidong",
            "kj",
            "zq",
            "startup",
            "boot",
            "autostart",
            "login",
        ],
        help_id: None,
    },
    RawSearchDef {
        id: "general.global_hotkey",
        tab: SettingsTab::General,
        anchor_id: "settings-sec-startup",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "全局呼出快捷键",
        title_en: "Global Summon Shortcut",
        summary_zh: "录制全局呼出 / 隐藏搜索面板的快捷键",
        summary_en: "Record the global shortcut to toggle the search panel",
        keywords: &[
            "快捷键",
            "热键",
            "呼出",
            "唤醒",
            "单按",
            "win",
            "space",
            "option",
            "alt",
            "kuaijiejian",
            "rejian",
            "kjj",
            "rj",
            "hotkey",
            "shortcut",
            "summon",
            "toggle",
            "spotlight",
        ],
        help_id: Some("help.shortcuts"),
    },
    RawSearchDef {
        id: "general.panel_keybindings",
        tab: SettingsTab::General,
        anchor_id: "settings-sec-keybindings",
        expand_target: Some(SettingsExpandTarget::PanelKeybindings),
        macos: true,
        windows: true,
        title_zh: "自定义面板快捷键",
        title_en: "Customize Panel Shortcuts",
        summary_zh: "自定义预览、动作菜单、复制文件名/路径、AI 问答与空态快捷动作键位",
        summary_en: "Customize preview, action menu, copy name/path, AI handoff, and quick action keys",
        keywords: &[
            "自定义快捷键",
            "面板快捷键",
            "改键",
            "键位",
            "互换",
            "复制路径",
            "复制文件名",
            "内嵌预览",
            "悬浮预览",
            "上下文菜单",
            "管理员运行",
            "zidingyi",
            "gaijian",
            "kjj",
            "keybindings",
            "remap",
            "swap",
            "ctrl+y",
            "cmd+y",
            "ctrl+k",
            "cmd+k",
            "f4",
        ],
        help_id: Some("help.shortcuts"),
    },
    RawSearchDef {
        id: "general.appearance_language",
        tab: SettingsTab::General,
        anchor_id: "settings-sec-appearance",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "外观主题与界面语言",
        title_en: "Appearance & Language",
        summary_zh: "切换浅色/深色/跟随系统主题，以及 8 种实时界面语言",
        summary_en: "Switch System/Light/Dark theme and 8 live interface languages",
        keywords: &[
            "主题", "深色", "暗色", "浅色", "外观", "语言", "中文", "英文", "日文", "韩文",
            "zhuti", "shense", "yuyan", "zt", "yy", "theme", "dark", "light", "language", "locale",
            "i18n",
        ],
        help_id: None,
    },
    RawSearchDef {
        id: "general.panel_density",
        tab: SettingsTab::General,
        anchor_id: "settings-sec-appearance",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "窗口尺寸与紧凑模式",
        title_en: "Window Size & Compact Mode",
        summary_zh: "在紧凑/标准尺寸间切换，并可微调启动器与剪贴板面板宽度",
        summary_en: "Switch between Compact and Standard density or fine-tune panel width",
        keywords: &[
            "紧凑", "尺寸", "大小", "宽度", "缩小", "窗口", "jincou", "chicun", "kuandu", "jc",
            "cc", "compact", "density", "size", "width", "small",
        ],
        help_id: None,
    },
    RawSearchDef {
        id: "general.file_default_action",
        tab: SettingsTab::General,
        anchor_id: "settings-sec-file-action",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "文件默认动作与最近文件",
        title_en: "Default File Action & Recent Files",
        summary_zh: "配置回车默认打开还是在文件夹中显示，以及空白面板显示最近文件",
        summary_en: "Choose Open vs Reveal on Enter, and show recent files on empty search",
        keywords: &[
            "默认动作",
            "打开",
            "定位",
            "访达",
            "资源管理器",
            "最近文件",
            "回车",
            "moren",
            "zuijin",
            "zj",
            "enter",
            "reveal",
            "finder",
            "explorer",
            "recent",
        ],
        help_id: Some("help.file_default_action"),
    },
    RawSearchDef {
        id: "general.explorer_quicklook",
        tab: SettingsTab::General,
        anchor_id: "settings-sec-file-action",
        expand_target: None,
        macos: false,
        windows: true,
        title_zh: "资源管理器与桌面空格快速预览",
        title_en: "Explorer & Desktop Spacebar QuickLook",
        summary_zh: "在文件资源管理器或桌面选中文件时直接按空格快速预览",
        summary_en: "Press Spacebar in File Explorer or Desktop to preview files instantly",
        keywords: &[
            "空格",
            "快速预览",
            "资源管理器",
            "桌面",
            "kongge",
            "yulan",
            "kg",
            "yl",
            "quicklook",
            "space",
            "spacebar",
            "explorer",
            "preview",
        ],
        help_id: Some("help.explorer_quicklook"),
    },
    RawSearchDef {
        id: "general.explorer_fayt",
        tab: SettingsTab::General,
        anchor_id: "settings-sec-file-action",
        expand_target: None,
        macos: false,
        windows: true,
        title_zh: "资源管理器直接打字搜索当前目录",
        title_en: "Explorer Find-As-You-Type Folder Search",
        summary_zh: "在 Windows 文件资源管理器中直接打字搜当前目录（Listary 风格），按方向右键展开定位菜单",
        summary_en: "Type directly in Windows File Explorer to search the active folder (Listary-style) and press Right Arrow to locate",
        keywords: &[
            "资源管理器",
            "直接打字",
            "当前目录",
            "定位",
            "listary",
            "fayt",
            "find as you type",
            "explorer",
            "folder",
            "locate",
            "right arrow",
            "方向键",
            "dazi",
            "dingwei",
        ],
        help_id: Some("help.explorer_fayt"),
    },
    RawSearchDef {
        id: "general.clipboard_selection",
        tab: SettingsTab::General,
        anchor_id: "settings-sec-clipboard",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "剪贴板历史与划词上下文",
        title_en: "Clipboard History & Selection Capture",
        summary_zh: "按需开启私密剪贴板历史（cb）、保留条数上限与划词直通",
        summary_en: "Opt-in private clipboard history (cb), retention limit, and selection capture",
        keywords: &[
            "剪贴板",
            "剪切板",
            "划词",
            "历史",
            "隐私",
            "cb",
            "clip",
            "jiantieban",
            "huaci",
            "jtb",
            "hc",
            "clipboard",
            "selection",
            "history",
            "privacy",
            "1password",
        ],
        help_id: Some("help.clipboard_privacy"),
    },
    RawSearchDef {
        id: "general.permissions",
        tab: SettingsTab::General,
        anchor_id: "settings-sec-permissions",
        expand_target: Some(SettingsExpandTarget::SystemPermissions),
        macos: true,
        windows: false,
        title_zh: "系统权限（辅助功能 / 完全磁盘访问）",
        title_en: "System Permissions (Accessibility & Full Disk Access)",
        summary_zh: "查看与授权辅助功能（划词/分屏/弹窗速切）及可选的完全磁盘访问",
        summary_en: "Manage Accessibility (selection/tiling/Quick Switch) and optional Full Disk Access",
        keywords: &[
            "权限",
            "辅助功能",
            "完全磁盘",
            "磁盘访问",
            "授权",
            "quanxian",
            "fuzhugongneng",
            "qx",
            "fzgn",
            "fda",
            "accessibility",
            "permission",
            "disk",
            "tcc",
        ],
        help_id: Some("help.permissions"),
    },
    RawSearchDef {
        id: "general.search_sources",
        tab: SettingsTab::General,
        anchor_id: "settings-sec-sources",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "搜索来源、浏览器书签与汇率",
        title_en: "Search Sources, Bookmarks & Currency",
        summary_zh: "管理多浏览器书签检索、31 币种汇率自动刷新与个人数据来源",
        summary_en: "Configure browser bookmarks search, 31-currency rates, and personal data sources",
        keywords: &[
            "书签",
            "浏览器",
            "汇率",
            "货币",
            "通讯录",
            "日历",
            "提醒",
            "shuqian",
            "huilv",
            "sq",
            "hl",
            "chrome",
            "safari",
            "edge",
            "firefox",
            "arc",
            "bookmark",
            "currency",
            "contacts",
            "calendar",
        ],
        help_id: None,
    },
    RawSearchDef {
        id: "general.migration",
        tab: SettingsTab::General,
        anchor_id: "settings-sec-migration",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "迁移与配置同步",
        title_en: "Migration & Config Sync",
        summary_zh: "从 Alfred / Raycast 导入，或导出/导入无密钥跨端 Lumen 配置包",
        summary_en: "Import from Alfred / Raycast or export/import secret-free Lumen config bundles",
        keywords: &[
            "迁移",
            "导入",
            "导出",
            "备份",
            "同步",
            "配置包",
            "qianyi",
            "daoru",
            "daochu",
            "beifen",
            "qy",
            "bf",
            "alfred",
            "raycast",
            "bundle",
            "migrate",
            "export",
            "import",
            "backup",
        ],
        help_id: Some("help.migration"),
    },
    // --- Index ---
    RawSearchDef {
        id: "index.content_scope",
        tab: SettingsTab::Index,
        anchor_id: "settings-sec-content-index",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "文档正文索引与内容过滤",
        title_en: "Document Content Index & Filters",
        summary_zh: "配置参与正文全文检索的目录、文件大类（文档/表格/代码）、单文件大小与排除规则",
        summary_en: "Choose folders, file categories (docs/sheets/code), size caps, and exclusions for full-text search",
        keywords: &[
            "正文", "全文", "文档", "索引", "过滤", "排除", "忽略", "代码", "大小", "pdf", "docx",
            "xlsx", "zhengwen", "suoyin", "paichu", "zw", "sy", "pc", "content", "index", "filter",
            "exclude", "ignore", "code",
        ],
        help_id: Some("help.content_index"),
    },
    RawSearchDef {
        id: "index.filename_scope",
        tab: SettingsTab::Index,
        anchor_id: "settings-sec-filename-scope",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "文件名搜索范围与排除规则",
        title_en: "Filename Scope & Exclusions",
        summary_zh: "设置文件名极速索引的根目录、仅包括/排除目录，以及不进入索引的扩展名与目录名",
        summary_en: "Configure scan roots, include/exclude folders, and filename-level extension or folder exclusions",
        keywords: &[
            "范围",
            "目录",
            "文件夹",
            "白名单",
            "黑名单",
            "排除目录",
            "排除扩展名",
            "排除目录名",
            "后缀",
            "扩展名",
            "meta",
            "fanwei",
            "mulu",
            "houzhui",
            "kuozhanming",
            "fw",
            "ml",
            "scope",
            "folder",
            "extension",
            "filename_filter",
            "allow",
            "deny",
            "roots",
        ],
        help_id: Some("help.content_index"),
    },
    RawSearchDef {
        id: "index.image_ocr",
        tab: SettingsTab::Index,
        anchor_id: "settings-sec-content-index",
        expand_target: None,
        macos: false,
        windows: true,
        title_zh: "离线图像文字识别 (OCR)",
        title_en: "Offline Image OCR",
        summary_zh: "使用系统原生离线引擎提取截图与照片中的文字，支持关键词检索",
        summary_en: "Extract text from screenshots and photos offline using Windows.Media.Ocr",
        keywords: &[
            "ocr",
            "图片",
            "截图",
            "识别",
            "文字",
            "tupian",
            "shibie",
            "tp",
            "sb",
            "image",
            "photo",
            "screenshot",
        ],
        help_id: Some("help.image_ocr"),
    },
    RawSearchDef {
        id: "index.mft_acceleration",
        tab: SettingsTab::Index,
        anchor_id: "settings-sec-index-status",
        expand_target: None,
        macos: false,
        windows: true,
        title_zh: "NTFS MFT 加速扫描",
        title_en: "NTFS MFT Acceleration",
        summary_zh: "通过只读卷主文件表加速全盘索引（默认零 UAC 优雅降级）",
        summary_en: "Accelerate NTFS disk scans via read-only MFT with zero-UAC graceful fallback",
        keywords: &[
            "mft",
            "ntfs",
            "加速",
            "扫描",
            "提速",
            "uac",
            "jiasu",
            "saomiao",
            "js",
            "sm",
            "fast",
            "scan",
            "everything",
        ],
        help_id: Some("help.mft_acceleration"),
    },
    RawSearchDef {
        id: "index.external_volumes",
        tab: SettingsTab::Index,
        anchor_id: "settings-sec-volumes",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "外置卷与网络共享",
        title_en: "External & Network Volumes",
        summary_zh: "管理移动硬盘、U 盘与 SMB 共享卷的索引开关与离线缓存",
        summary_en: "Toggle indexing and offline caches for USB drives and network shares",
        keywords: &[
            "外置",
            "硬盘",
            "u盘",
            "移动硬盘",
            "网络共享",
            "nas",
            "smb",
            "waizhi",
            "yingpan",
            "wz",
            "yp",
            "volume",
            "drive",
            "usb",
            "external",
            "disk",
        ],
        help_id: Some("help.external_volumes"),
    },
    // --- AI & Models ---
    RawSearchDef {
        id: "ai.local_embeddings",
        tab: SettingsTab::Ai,
        anchor_id: "settings-sec-local-ai",
        expand_target: Some(SettingsExpandTarget::LocalEmbeddingEngine),
        macos: true,
        windows: true,
        title_zh: "本地语义搜索与向量后端 (Gemma 2 / Ollama)",
        title_en: "Local Semantic Search & Embedding Backend",
        summary_zh: "配置内置 EmbeddingGemma 2、本地 Ollama/oMLX 兼容端点、下载镜像源与以文搜图",
        summary_en: "Configure built-in EmbeddingGemma 2, local Ollama/oMLX endpoint, mirror, and image search",
        keywords: &[
            "语义",
            "向量",
            "搜图",
            "以文搜图",
            "本地模型",
            "镜像",
            "离线导入",
            "gemma",
            "ollama",
            "omlx",
            "lmstudio",
            "rag",
            "img",
            "yuyi",
            "xiangliang",
            "soutu",
            "yy",
            "xl",
            "st",
            "semantic",
            "embedding",
            "vector",
            "mirror",
            "hf",
        ],
        help_id: Some("help.local_embeddings"),
    },
    RawSearchDef {
        id: "ai.providers",
        tab: SettingsTab::Ai,
        anchor_id: "settings-sec-ai-providers",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "AI 与翻译服务提供商",
        title_en: "AI & Translation Providers",
        summary_zh: "配置 OpenAI / Anthropic / DeepSeek / 本地兼容 API 端点、模型与默认翻译语言",
        summary_en: "Configure OpenAI, Anthropic, DeepSeek, or local API endpoints, models, and target language",
        keywords: &[
            "ai",
            "大模型",
            "翻译",
            "接口",
            "密钥",
            "提供商",
            "模型",
            "tr",
            "qa",
            "agent",
            "openai",
            "anthropic",
            "claude",
            "gemini",
            "deepseek",
            "fanyi",
            "moxing",
            "fy",
            "mx",
            "api",
            "key",
            "provider",
            "translate",
            "llm",
        ],
        help_id: Some("help.ai_providers"),
    },
    RawSearchDef {
        id: "ai.translation_style",
        tab: SettingsTab::Ai,
        anchor_id: "settings-sec-ai-providers",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "翻译风格与自定义提示词",
        title_en: "Translation Style & Custom Prompt",
        summary_zh: "切换标准/技术文档/润色翻译风格，或折叠展开自定义翻译提示词",
        summary_en: "Choose Standard, Technical, or Polished translation style and optional custom instructions",
        keywords: &[
            "翻译风格",
            "提示词",
            "直译",
            "技术文档",
            "润色",
            "system prompt",
            "prompt",
            "style",
            "translation",
            "translate",
            "technical",
            "polished",
            "fanyi",
            "tishici",
            "fengge",
        ],
        help_id: Some("help.ai_providers"),
    },
    // --- Quicklinks ---
    RawSearchDef {
        id: "quicklinks.manage",
        tab: SettingsTab::Quicklinks,
        anchor_id: "settings-sec-quicklinks",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "快捷链接、目录别名与置顶",
        title_en: "Quicklinks, Folder Aliases & Pins",
        summary_zh: "配置 gh/wiki/map 网页搜索、自定义查询链接、目录别名（@alias）与置顶应用",
        summary_en: "Manage gh/wiki/map web searches, custom query URLs, folder aliases, and pinned apps",
        keywords: &[
            "快捷链接",
            "网页搜索",
            "别名",
            "置顶",
            "gh",
            "wiki",
            "map",
            "alias",
            "kuaijielianjie",
            "bieming",
            "zhiding",
            "kjlj",
            "bm",
            "zd",
            "quicklink",
            "web",
            "url",
            "pin",
            "folder",
        ],
        help_id: Some("help.quicklinks"),
    },
    // --- Snippets ---
    RawSearchDef {
        id: "snippets.manage",
        tab: SettingsTab::Snippets,
        anchor_id: "settings-sec-snippets",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "常用短语与动态变量模板",
        title_en: "Snippets & Dynamic Variables",
        summary_zh: "管理固定文本短语及 {{date}} / {{time}} / {{clipboard}} 动态变量",
        summary_en: "Manage reusable text snippets with {{date}}, {{time}}, and {{clipboard}} variables",
        keywords: &[
            "短语",
            "模板",
            "变量",
            "快捷文本",
            "粘贴",
            "duanyu",
            "moban",
            "dy",
            "mb",
            "snippet",
            "phrase",
            "template",
            "date",
            "clipboard",
        ],
        help_id: Some("help.snippets"),
    },
    // --- Scripts ---
    RawSearchDef {
        id: "scripts.manage",
        tab: SettingsTab::Scripts,
        anchor_id: "settings-sec-scripts",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "本地可执行脚本与快捷指令",
        title_en: "Local Scripts & Shortcuts",
        summary_zh: "启用本地脚本目录、配置 @lumen.* 元数据注释与（macOS）Apple 快捷指令",
        summary_en: "Enable local scripts folder, @lumen.* metadata comments, and Apple Shortcuts",
        keywords: &[
            "脚本",
            "命令",
            "快捷指令",
            "自动化",
            "ps1",
            "bat",
            "sh",
            "jiaoben",
            "zhiling",
            "jb",
            "zl",
            "script",
            "shell",
            "powershell",
            "apple shortcuts",
            "automation",
            "@lumen",
        ],
        help_id: Some("help.scripts"),
    },
    // --- About / Status ---
    RawSearchDef {
        id: "about.updates",
        tab: SettingsTab::About,
        anchor_id: "settings-sec-updates",
        expand_target: None,
        macos: true,
        windows: true,
        title_zh: "软件更新与发布通道",
        title_en: "Software Updates & Release Channel",
        summary_zh: "检查更新、切换稳定版/预发布版通道，并验证 ECDSA P-256 签名",
        summary_en: "Check for updates, switch Stable/Prerelease channel, and verify ECDSA P-256 signatures",
        keywords: &[
            "更新",
            "升级",
            "版本",
            "预览版",
            "测试版",
            "通道",
            "gengxin",
            "shengji",
            "banben",
            "gx",
            "sj",
            "update",
            "upgrade",
            "version",
            "channel",
            "prerelease",
            "rc",
        ],
        help_id: Some("help.updates"),
    },
    RawSearchDef {
        id: "about.diagnostics",
        tab: SettingsTab::About,
        anchor_id: "settings-sec-diagnostics",
        expand_target: Some(SettingsExpandTarget::AdvancedMaintenance),
        macos: true,
        windows: true,
        title_zh: "排查诊断、导出日志与重建索引",
        title_en: "File Diagnosis, Export Diagnostics & Rebuild",
        summary_zh: "排查单个文件为何搜不到、导出脱敏诊断日志报告（不含隐私内容），或按当前范围重建索引",
        summary_en: "Inspect why a file is missing, export a redacted diagnostics log report, or rebuild the index",
        keywords: &[
            "诊断",
            "排查",
            "搜不到",
            "重建",
            "维护",
            "数据目录",
            "日志",
            "导出日志",
            "诊断报告",
            "反馈",
            "报错",
            "zhenduan",
            "paicha",
            "chongjian",
            "rizhi",
            "daochurizhi",
            "zd",
            "pc",
            "cj",
            "rz",
            "diagnose",
            "diagnostics",
            "debug",
            "log",
            "logs",
            "export",
            "report",
            "rebuild",
            "missing",
            "data",
            "portable",
        ],
        help_id: Some("help.diagnostics"),
    },
];

const HELP_DEFS: &[RawHelpDef] = &[
    RawHelpDef {
        id: "help.shortcuts",
        macos: true,
        windows: true,
        title_zh: "快捷键分层规则与冲突处理",
        title_en: "Shortcut Safety Tiers & Conflict Swap",
        body_zh: "所有面板命令快捷键（预览、动作菜单、复制名/路径、AI 问答等）均可自由录制或留空禁用；若与另一项冲突，可直接一键「互换」或「覆盖」。基础导航与文本编辑键（Esc、Enter、Tab、方向键及复制/粘贴/撤销）固定保留，防止误操作导致无法输入或退出。",
        body_en: "Every in-panel command shortcut (preview, action menu, copy name/path, AI handoff, etc.) can be recorded or cleared; conflicts offer one-click Swap or Replace. Core navigation and text-editing keys (Esc, Enter, Tab, arrows, copy/paste/undo) remain locked for safety.",
        tip_zh: Some(
            "Windows 端全局呼出键支持单按左/右 Win 键，且完整保留 Win+E / Win+D / Win+Shift+S 等系统组合键。",
        ),
        tip_en: Some(
            "On Windows, the global summon hotkey supports standalone Left/Right Win tap while preserving all Win+* OS chords.",
        ),
    },
    RawHelpDef {
        id: "help.file_default_action",
        macos: true,
        windows: true,
        title_zh: "文件默认动作与备选动作",
        title_en: "Primary vs. Alternate File Action",
        body_zh: "决定选中普通文件按回车时是「直接打开」还是「在文件夹中定位显示」，按备选快捷键（默认 ⌘↵ / Ctrl+Enter）会自动执行另一项。文件夹与应用程序不受此影响，回车始终直接打开。",
        body_en: "Controls whether pressing Enter on a regular file opens it directly or reveals it in Finder/Explorer. The alternate shortcut (default ⌘↵ / Ctrl+Enter) runs the opposite action. Folders and apps always open directly.",
        tip_zh: Some("在翻译卡片（tr）中，备选快捷键还会将译文原位替换回来源应用。"),
        tip_en: Some(
            "Inside a translation card (tr), the alternate shortcut also replaces the selected text in-place.",
        ),
    },
    RawHelpDef {
        id: "help.explorer_quicklook",
        macos: false,
        windows: true,
        title_zh: "资源管理器空格快速预览原理",
        title_en: "How Explorer Spacebar QuickLook Works",
        body_zh: "仅当前台窗口是 Windows 文件资源管理器或桌面且焦点在文件列表时监听空格键，模拟 macOS QuickLook 体验。重命名文件、地址栏/搜索框打字或其他应用内绝不拦截空格。",
        body_en: "Listens for Spacebar strictly when File Explorer or Desktop has file-list focus, bringing macOS-style QuickLook to Windows. Never intercepts Space while renaming, typing in search/address bars, or using other apps.",
        tip_zh: Some(
            "严守云端零回源：选中 OneDrive 纯云端占位文件按空格只会显示元信息卡片，不会静默触发下载。",
        ),
        tip_en: Some(
            "Zero implicit cloud download: pressing Space on an online-only OneDrive placeholder shows a safe metadata card without hydrating.",
        ),
    },
    RawHelpDef {
        id: "help.explorer_fayt",
        macos: false,
        windows: true,
        title_zh: "资源管理器直接打字搜索（Listary 风格）",
        title_en: "Explorer Find-As-You-Type (Listary-style)",
        body_zh: "开启后，在 Windows 文件资源管理器文件列表内直接键入字母或数字会自动弹出限定当前目录的 Lumen 搜索栏（支持拼音、首字母与子目录）。在地址栏、搜索框、F2 重命名或提权窗口内绝不拦截按键。",
        body_en: "When enabled, typing letters or digits while focused on a Windows File Explorer file list opens Lumen scoped to that folder (supporting pinyin, initials, and nested files). Never intercepts input in address bars, search boxes, F2 rename, or elevated windows.",
        tip_zh: Some(
            "开启后会接管资源管理器自带的首字母跳转；在结果行按方向右键（→）可快速定位并选中当前窗口中的文件。",
        ),
        tip_en: Some(
            "Overrides Explorer's native prefix-jump while enabled; press Right Arrow (→) on a match to locate and select it in the active Explorer window.",
        ),
    },
    RawHelpDef {
        id: "help.clipboard_privacy",
        macos: true,
        windows: true,
        title_zh: "隐私保护与默认关闭策略",
        title_en: "Privacy Guard & Opt-In Policy",
        body_zh: "剪贴板历史默认关闭，仅在你主动开启后在本地加密权限目录（SQLite）记录历史，绝不上传云端。系统会自动识别并跳过密码管理器（1Password 等）的 Concealed / Transient 隐私标记与密码输入框内容。",
        body_en: "Clipboard history is off by default and stored strictly locally in a private SQLite database once enabled. Concealed/Transient pasteboard markers from password managers (such as 1Password) and password fields are automatically skipped.",
        tip_zh: Some(
            "开启后在主搜索框输入 cb 或 clip 即可检索历史；不需要时可随时暂停或一键清空未置顶记录。",
        ),
        tip_en: Some(
            "Once enabled, type cb or clip in the launcher to search history, or pause/clear unpinned items anytime.",
        ),
    },
    RawHelpDef {
        id: "help.permissions",
        macos: true,
        windows: false,
        title_zh: "macOS 辅助功能 vs. 完全磁盘访问",
        title_en: "Accessibility vs. Full Disk Access",
        body_zh: "「辅助功能」是划词直通（⌘1–⌘4）、选词原位替换、剪贴板自动粘贴、窗口分屏（win）与文件弹窗速切的核心权限。「完全磁盘访问」完全可选，仅在你需要检索 Safari 书签或微信/QQ 等系统保护容器时才需开启。",
        body_en: "Accessibility powers selection capture (⌘1–⌘4), in-place replace, clipboard auto-paste, window tiling (win), and File Dialog Quick Switch. Full Disk Access is optional and only needed for Safari bookmarks or protected app containers.",
        tip_zh: Some(
            "更新社区签名版后若开关显示已开但此处仍提示未授权，请在系统设置中选中 Lumen 点「-」移除再点「+」重新添加。",
        ),
        tip_en: Some(
            "After upgrading a community-signed build, remove Lumen with '-' in macOS System Settings and re-add it with '+' if status stays ungranted.",
        ),
    },
    RawHelpDef {
        id: "help.content_index",
        macos: true,
        windows: true,
        title_zh: "三层索引：文件名 → 正文全文 → 语义向量",
        title_en: "Three-Layer Index: Filenames → Full Text → Semantics",
        body_zh: "Lumen 的索引分三层递进：①「文件名索引」全盘默认毫秒级检索，纯内存常驻；②「文档正文索引」在你添加内容目录并保存后自动后台提取 PDF、Office、Markdown、纯文本及可选源码/OCR 的内部文字并实时增量更新，完全不需要任何 AI 模型即可全文搜关键词；③「语义向量」是建在正文之上的可选 AI 增强层（在「AI 与模型」开启），用于按意思模糊匹配文档段落。",
        body_en: "Lumen indexes in three progressive layers: (1) Filename Index covers your drives automatically in milliseconds; (2) Document Content Index automatically extracts full text from PDF, Office, Markdown, plain text, and optional source code/OCR inside your selected Content Folders and tracks changes live—zero AI models required for keyword search; (3) Semantic Vectors are an optional AI layer built on top of Document Content Index (under AI & Models) for natural-language fuzzy matching.",
        tip_zh: Some(
            "纯云端占位文件（iCloud / OneDrive 未下载到本地）只索引文件名和路径，绝不会静默触发云端下载；源码与图片 OCR 默认关闭，可按需开启。",
        ),
        tip_en: Some(
            "Online-only cloud placeholders (iCloud / OneDrive) stay name-only and are never silently downloaded. Source code and image OCR are off by default and can be toggled on anytime.",
        ),
    },
    RawHelpDef {
        id: "help.image_ocr",
        macos: false,
        windows: true,
        title_zh: "本地离线图像文字识别",
        title_en: "Local Offline Image OCR",
        body_zh: "调用 Windows 系统内置的 Windows.Media.Ocr 在本机离线提取图片和截图中的中英文文字，存入正文索引后可直接在主搜索框用文字搜出对应截图，全程零网络请求。",
        body_en: "Uses built-in Windows.Media.Ocr completely offline to extract text from photos and screenshots into the local index so you can find screenshots by their text with zero cloud uploads.",
        tip_zh: Some("若某语种识别不可用，可在 Windows 设置 → 时间和语言中添加对应语言包。"),
        tip_en: Some(
            "If a language is missing, install its language pack under Windows Settings → Time & Language.",
        ),
    },
    RawHelpDef {
        id: "help.mft_acceleration",
        macos: false,
        windows: true,
        title_zh: "NTFS MFT 加速与零 UAC 降级",
        title_en: "NTFS MFT Acceleration & Zero-UAC Fallback",
        body_zh: "NTFS 主文件表（MFT）允许一次顺序读取整块磁盘的目录元信息，比常规目录遍历快数倍。Lumen 保持标准用户零 UAC 运行，若当前卷无法直接读取 MFT，会自动无缝降级到多线程并行扫描，不会弹窗报错。",
        body_en: "Reading the NTFS Master File Table sequentially scans drives significantly faster than standard directory walks. Lumen stays zero-UAC and transparently falls back to multi-threaded scanning whenever MFT read access isn't available.",
        tip_zh: Some("一般保持开启即可；仅在排查外接加密盘或特殊虚拟磁盘兼容性时才需要关闭。"),
        tip_en: Some(
            "Keep enabled by default; only disable when troubleshooting encrypted or virtual NTFS drives.",
        ),
    },
    RawHelpDef {
        id: "help.external_volumes",
        macos: true,
        windows: true,
        title_zh: "外置盘离线缓存与网络共享保护",
        title_en: "Offline Drive Cache & Network Share Guard",
        body_zh: "勾选外置硬盘后，Lumen 会在盘插入时增量同步索引；拔出后保留离线索引条目（打开时会提示外置盘未连接），再次插入无需全量重扫。网络共享卷（SMB/NAS）默认关闭，避免高延迟拖慢扫描。",
        body_en: "Enabled external drives sync incrementally when mounted and retain cached entries when unplugged so reconnecting never forces a full rescan. Network shares (SMB/NAS) stay opt-in to avoid slow remote walks.",
        tip_zh: None,
        tip_en: None,
    },
    RawHelpDef {
        id: "help.local_embeddings",
        macos: true,
        windows: true,
        title_zh: "语义索引原理与后端选择（可选 AI 增强）",
        title_en: "How Semantic Indexing Works & Backend Choice (Optional AI)",
        body_zh: "语义索引建立在「文档正文索引」之上（关闭或未安装模型时，文件名与正文全文搜依然正常可用）。开启后，Lumen 会把已提取的自然语言文档按段落切块并离线转成向量（自动跳过代码与日志表格）；主搜索框先毫秒返回字面命中，命中较少时自动异步补入意思相近的文档段落，目录 qa 问答也会结合全文与语义混合召回。后端可选「内置 EmbeddingGemma 2」（开箱即用，支持文档语义与 img 搜图）或「本地 OpenAI 兼容端点」（复用本机 Ollama / oMLX / LM Studio）。",
        body_en: "Semantic indexing builds on top of Document Content Index (filename and keyword full-text search work with zero AI models). When enabled, Lumen splits indexed prose documents into overlapping chunks and embeds them offline (skipping code and logs/CSVs). Main search returns instant lexical hits first and asynchronously blends semantically related passages when direct hits are sparse; folder qa also uses hybrid lexical + semantic recall. Choose Built-in EmbeddingGemma 2 (offline text + img search) or a loopback OpenAI-compatible server (Ollama / oMLX / LM Studio).",
        tip_zh: Some(
            "使用前请先在「设置 → 索引」添加至少一个内容目录；国内网络建议将镜像源保持「自动」或「HF-Mirror」，电池供电时后台向量生成会自动静音降耗。",
        ),
        tip_en: Some(
            "Add at least one Content Folder under Settings → Index first. Keep Download Mirror on Auto (or HF-Mirror in mainland China); background embedding throttles automatically on battery.",
        ),
    },
    RawHelpDef {
        id: "help.ai_providers",
        macos: true,
        windows: true,
        title_zh: "接口协议、Base URL 与密钥安全",
        title_en: "API Protocol, Base URL & Key Security",
        body_zh: "支持标准 OpenAI Chat（如 DeepSeek、OpenAI、Ollama/oMLX，Base URL 一般以 /v1 结尾）与 Anthropic Messages 两种协议。API Key 独立保存在系统钥匙串（macOS Keychain）或 DPAPI（Windows）中，绝不写入明文配置文件。",
        body_en: "Supports OpenAI Chat (usually ending in /v1 for OpenAI, DeepSeek, Ollama/oMLX) and Anthropic Messages wire protocols. API keys are stored exclusively in macOS Keychain or Windows DPAPI—never in plaintext settings.",
        tip_zh: Some(
            "Personal Agent 执行任何修改/删除本地文件的操作前，都会在界面展示 Diff 并请求你的明确审批。",
        ),
        tip_en: Some(
            "Before modifying or deleting any local file, Personal Agent always presents a diff and requests explicit approval.",
        ),
    },
    RawHelpDef {
        id: "help.quicklinks",
        macos: true,
        windows: true,
        title_zh: "目录别名与带参数网页快捷链接",
        title_en: "Folder Aliases & Parameterized Web Links",
        body_zh: "给常用项目目录设置短别名（例如 kh）后，在搜索框输入「kh 报价」或「@kh 报价」即可限定只在该目录内亚毫秒检索；网页链接填好查询参数（或 URL 中包含 {query}）后，输入「别名 关键词」回车即可直达搜索结果页。",
        body_en: "Assigning a short alias (e.g. kh) to a project folder lets you type 'kh quote' or '@kh quote' to search strictly inside that folder. For web links with a query parameter (or {query} placeholder), type 'alias keyword' and press Enter.",
        tip_zh: Some("只允许 https:// 或 http:// 安全链接，避免执行非预期自定义协议。"),
        tip_en: Some("Only https:// and http:// URLs are permitted for security."),
    },
    RawHelpDef {
        id: "help.snippets",
        macos: true,
        windows: true,
        title_zh: "常用短语动态变量语法",
        title_en: "Dynamic Snippet Template Variables",
        body_zh: "在短语正文中插入 {{date}}（当前日期）、{{time}}（当前时间）、{{datetime}}（日期时间）或 {{clipboard}}（当前剪贴板文本），触发粘贴时自动单次非递归展开。",
        body_en: "Use {{date}}, {{time}}, {{datetime}}, or {{clipboard}} inside snippet content to expand live values in a single non-recursive pass when pasted.",
        tip_zh: Some(
            "{{clipboard}} 单次展开设有 16 KiB UTF-8 安全上限，且剪贴板中的变量字面量不会被二次展开。",
        ),
        tip_en: Some(
            "{{clipboard}} expansion is safely capped at 16 KiB on UTF-8 boundaries and never recursively re-expanded.",
        ),
    },
    RawHelpDef {
        id: "help.scripts",
        macos: true,
        windows: true,
        title_zh: "本地脚本头部元数据写法",
        title_en: "Local Script Metadata Headers",
        body_zh: "将可执行脚本（macOS 任意 +x 脚本，Windows 为 .ps1/.cmd/.bat）放入指定目录，并在文件顶部注释中声明 @lumen.title、@lumen.alias 与 @lumen.mode（inline / fullOutput / silent），即可在搜索框直接触发。",
        body_en: "Place scripts (executable files on macOS; .ps1/.cmd/.bat on Windows) in your scripts folder and declare @lumen.title, @lumen.alias, and @lumen.mode (inline / fullOutput / silent) in header comments to run them directly from search.",
        tip_zh: Some(
            "示例：# @lumen.title = 清理缓存  |  # @lumen.alias = clean  |  # @lumen.mode = inline",
        ),
        tip_en: Some(
            "Example: # @lumen.title = Clear Cache  |  # @lumen.alias = clean  |  # @lumen.mode = inline",
        ),
    },
    RawHelpDef {
        id: "help.migration",
        macos: true,
        windows: true,
        title_zh: "跨端配置包包含与排除内容",
        title_en: "What Config Bundles Include & Exclude",
        body_zh: "导出/导入支持常用短语、自定义网页快捷链接、目录别名与各平台自定义面板快捷键（按 macOS / Windows 独立分桶，互不覆盖）。为保障安全，API 密钥、剪贴板历史与本地文件索引绝不会写入配置包。",
        body_en: "Bundles include snippets, custom quicklinks, folder aliases, and platform-bucketed custom keybindings (macos/windows kept separate). For security, API keys, clipboard history, and local file indexes are never exported.",
        tip_zh: Some(
            "也可直接导入 Alfred 导出包（.alfredsnippets / plist）或 Raycast JSON 导出文件。",
        ),
        tip_en: Some(
            "You can also directly import Alfred (.alfredsnippets / plist) or Raycast JSON exports.",
        ),
    },
    RawHelpDef {
        id: "help.updates",
        macos: true,
        windows: true,
        title_zh: "发布通道与签名校验",
        title_en: "Release Channels & Cryptographic Verification",
        body_zh: "「稳定版」仅推送经过完整验证的正式版；「预发布版」可抢先体验 RC 新特性。所有下载包均强制校验 ECDSA P-256 签名与防回滚版本号，并通过直连与镜像双路容灾。",
        body_en: "Stable tracks GA releases; Prerelease opts into early RC builds. Every update package enforces ECDSA P-256 cryptographic signature verification and anti-rollback sequence checks.",
        tip_zh: None,
        tip_en: None,
    },
    RawHelpDef {
        id: "help.diagnostics",
        macos: true,
        windows: true,
        title_zh: "文件诊断与脱敏日志导出",
        title_en: "File Diagnosis & Redacted Diagnostics Export",
        body_zh: "如果某个文件搜不到，可用「单文件排查诊断」查明原因（不在范围、噪音规则排除、仅云端占位、无权限等）。如果遇到启动异常、离线模型报错或跨平台兼容问题，可点击「导出诊断报告…」生成脱敏文本报告附在 GitHub Issue 中定位。",
        body_en: "Use Single-File Diagnosis to see why a file is missing (outside scope, noise filter, cloud-only placeholder, permissions). For startup, offline model, or hardware issues, use Export Diagnostics… to save a redacted plain-text report for GitHub Issues.",
        tip_zh: Some(
            "诊断报告仅包含版本、硬件/架构、状态计数与脱敏错误事件，绝不包含搜索词、文件名、正文、剪贴板或 API 密钥；导出后可先打开检查再发送。",
        ),
        tip_en: Some(
            "Exported reports include only version, hardware/arch, status counts, and redacted runtime errors—never search queries, file names, snippets, clipboard items, or API keys.",
        ),
    },
];

/// Returns all searchable settings entries available on `platform`.
pub fn entries_for_platform(platform: Platform) -> Vec<SettingsSearchEntry> {
    SEARCH_DEFS
        .iter()
        .filter(|d| match platform {
            Platform::Macos => d.macos,
            Platform::Windows => d.windows,
        })
        .map(|d| SettingsSearchEntry {
            id: d.id.to_string(),
            tab: d.tab,
            anchor_id: d.anchor_id.to_string(),
            expand_target: d.expand_target,
            title_zh: d.title_zh.to_string(),
            title_en: d.title_en.to_string(),
            summary_zh: d.summary_zh.to_string(),
            summary_en: d.summary_en.to_string(),
            keywords: d.keywords.iter().map(|s| (*s).to_string()).collect(),
            help_id: d.help_id.map(str::to_string),
        })
        .collect()
}

/// Returns all contextual `?` help entries available on `platform`.
pub fn help_for_platform(platform: Platform) -> Vec<SettingsHelpEntry> {
    HELP_DEFS
        .iter()
        .filter(|h| match platform {
            Platform::Macos => h.macos,
            Platform::Windows => h.windows,
        })
        .map(|h| SettingsHelpEntry {
            id: h.id.to_string(),
            title_zh: h.title_zh.to_string(),
            title_en: h.title_en.to_string(),
            body_zh: h.body_zh.to_string(),
            body_en: h.body_en.to_string(),
            tip_zh: h.tip_zh.map(str::to_string),
            tip_en: h.tip_en.map(str::to_string),
        })
        .collect()
}

/// Returns the complete settings search & help catalog snapshot for `platform`.
pub fn snapshot_for_platform(platform: Platform) -> SettingsCatalogSnapshot {
    SettingsCatalogSnapshot {
        items: entries_for_platform(platform),
        help: help_for_platform(platform),
    }
}

/// Ranks settings entries matching `query` (multi-token AND match across Chinese/English titles,
/// summaries, and pinyin/initials/synonym keywords) deterministically.
pub fn search_entries(platform: Platform, query: &str) -> Vec<SettingsSearchEntry> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| t.trim().to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return Vec::new();
    }

    let mut scored: Vec<(i32, usize, SettingsSearchEntry)> = entries_for_platform(platform)
        .into_iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let score = score_entry(&item, &tokens)?;
            Some((score, idx, item))
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

fn score_entry(item: &SettingsSearchEntry, tokens: &[String]) -> Option<i32> {
    let title_zh = item.title_zh.to_lowercase();
    let title_en = item.title_en.to_lowercase();
    let summary_zh = item.summary_zh.to_lowercase();
    let summary_en = item.summary_en.to_lowercase();
    let keywords: Vec<String> = item.keywords.iter().map(|k| k.to_lowercase()).collect();

    let mut total = 0i32;
    for tok in tokens {
        let mut best = 0i32;
        if title_zh == *tok || title_en == *tok {
            best = best.max(120);
        } else if title_zh.starts_with(tok) || title_en.starts_with(tok) {
            best = best.max(100);
        } else if title_zh.contains(tok) || title_en.contains(tok) {
            best = best.max(85);
        }

        for kw in &keywords {
            if kw == tok {
                best = best.max(95);
            } else if kw.starts_with(tok) {
                best = best.max(78);
            } else if tok.len() >= 2 && kw.contains(tok) {
                best = best.max(60);
            }
        }

        if summary_zh.contains(tok) || summary_en.contains(tok) {
            best = best.max(45);
        }

        if best == 0 {
            return None;
        }
        total += best;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalog_ids_and_help_references_are_valid_on_both_platforms() {
        for platform in [Platform::Macos, Platform::Windows] {
            let snap = snapshot_for_platform(platform);
            assert!(snap.items.len() >= 15);
            assert!(snap.help.len() >= 12);

            let mut item_ids = HashSet::new();
            let mut help_ids = HashSet::new();
            for h in &snap.help {
                assert!(help_ids.insert(h.id.clone()), "duplicate help id {}", h.id);
                assert!(!h.title_zh.trim().is_empty());
                assert!(!h.title_en.trim().is_empty());
                assert!(!h.body_zh.trim().is_empty());
                assert!(!h.body_en.trim().is_empty());
            }
            for item in &snap.items {
                assert!(
                    item_ids.insert(item.id.clone()),
                    "duplicate item id {}",
                    item.id
                );
                assert!(!item.anchor_id.trim().is_empty());
                assert!(!item.title_zh.trim().is_empty());
                assert!(!item.title_en.trim().is_empty());
                if let Some(hid) = &item.help_id {
                    assert!(
                        help_ids.contains(hid),
                        "item {} references missing help_id {} on {:?}",
                        item.id,
                        hid,
                        platform
                    );
                }
            }
        }
    }

    #[test]
    fn platform_filtering_excludes_foreign_os_settings() {
        let mac = snapshot_for_platform(Platform::Macos);
        assert!(mac.items.iter().any(|i| i.id == "general.permissions"));
        assert!(!mac.items.iter().any(|i| i.id == "index.mft_acceleration"));
        assert!(
            !mac.items
                .iter()
                .any(|i| i.id == "general.explorer_quicklook")
        );

        let win = snapshot_for_platform(Platform::Windows);
        assert!(win.items.iter().any(|i| i.id == "index.mft_acceleration"));
        assert!(
            win.items
                .iter()
                .any(|i| i.id == "general.explorer_quicklook")
        );
        assert!(!win.items.iter().any(|i| i.id == "general.permissions"));
    }

    #[test]
    fn search_matches_chinese_english_pinyin_initials_and_synonyms() {
        // Pinyin initials "kjj" -> shortcuts
        let kjj = search_entries(Platform::Macos, "kjj");
        assert!(
            kjj.iter().any(|i| i.id == "general.panel_keybindings")
                && kjj.iter().any(|i| i.id == "general.global_hotkey")
        );

        // Multi-token mixed query "gemma 镜像" -> local embeddings
        let gemma = search_entries(Platform::Windows, "gemma 镜像");
        assert_eq!(
            gemma.first().map(|i| i.id.as_str()),
            Some("ai.local_embeddings")
        );

        // Synonym "1password" -> clipboard privacy
        let pwd = search_entries(Platform::Macos, "1password");
        assert_eq!(
            pwd.first().map(|i| i.id.as_str()),
            Some("general.clipboard_selection")
        );

        // Windows-only "mft"
        assert_eq!(
            search_entries(Platform::Windows, "mft")
                .first()
                .map(|i| i.id.as_str()),
            Some("index.mft_acceleration")
        );
        assert!(search_entries(Platform::Macos, "mft").is_empty());

        // Empty query returns empty list
        assert!(search_entries(Platform::Macos, "   ").is_empty());
    }

    #[test]
    fn indexing_and_semantic_help_clearly_separate_zero_ai_content_from_optional_semantics() {
        for platform in [Platform::Macos, Platform::Windows] {
            let snap = snapshot_for_platform(platform);
            let content_help = snap
                .help
                .iter()
                .find(|h| h.id == "help.content_index")
                .expect("missing help.content_index");
            assert!(content_help.body_zh.contains("不需要任何 AI 模型"));
            assert!(content_help.body_zh.contains("语义向量"));
            assert!(content_help.body_en.contains("zero AI models required"));
            assert!(content_help.body_en.contains("optional AI layer"));

            let semantic_help = snap
                .help
                .iter()
                .find(|h| h.id == "help.local_embeddings")
                .expect("missing help.local_embeddings");
            assert!(semantic_help.body_zh.contains("文档正文索引"));
            assert!(semantic_help.body_zh.contains("切块"));
            assert!(semantic_help.body_en.contains("Document Content Index"));
            assert!(semantic_help.body_en.contains("zero AI models"));
            assert!(
                semantic_help
                    .tip_zh
                    .as_deref()
                    .is_some_and(|t| t.contains("内容目录"))
            );
            assert!(
                semantic_help
                    .tip_en
                    .as_deref()
                    .is_some_and(|t| t.contains("Content Folder"))
            );
        }
    }
}
