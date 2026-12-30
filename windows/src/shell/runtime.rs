//! Native Win32 desktop shell runtime, shared WebView2 lifecycle, and message loop.

use super::*;
use crate::actions::{RecycleBinOutcome, open_validated_url, perform_deferred_shell_action};
use crate::agent_window::AgentWindow;
use crate::clipboard::{
    CapturedClipboardPayload, ClipboardUpdateCoalescer, capture_clipboard_for_background_update,
    last_internal_clipboard_seq, restore_clipboard_item_with_seq, write_clipboard_text_with_seq,
};
use crate::engine::EngineEvent;
use crate::hotkey::{HotKeyRegistration, WinTapRecorderGuard};
use crate::icons::load_embedded_app_icon;
use crate::protocol::{IndexStatusView, ScriptOutputView};
use crate::quicklook::{self, ProbeOwner, QuickLookHook, set_quicklook_floating_preview_state};
use crate::security::ensure_private_dir;
use crate::selection::Win32SelectionAdapter;
use crate::settings_window::SettingsWindow;
use crate::tray::{
    CMD_TRAY_CHECK_UPDATES, CMD_TRAY_QUIT, CMD_TRAY_REINDEX, CMD_TRAY_SETTINGS, CMD_TRAY_SHOW,
    CMD_TRAY_TRANSLATE, TrayController,
};
use crate::updater::{check_for_updates_for_channel, launch_verified_installer};
use crate::webview::{SharedWebViewEnvironment, WebViewConfig, WebViewHost};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Condvar;
use std::sync::atomic::{AtomicIsize, AtomicU8};
use std::sync::mpsc::{self, Receiver, Sender};
use windows::Win32::Foundation::{
    COLORREF, CloseHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE, HINSTANCE,
    HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, POINT, RECT, RPC_E_CHANGED_MODE, S_FALSE, S_OK,
    WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_TRANSIENTWINDOW, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, BeginPaint, CreateSolidBrush, DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW,
    DeleteObject, EndPaint, EnumDisplayDevicesW, FillRect, GetMonitorInfoW, GetStockObject, HBRUSH,
    HDC, HGDIOBJ, HMONITOR, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW,
    MonitorFromPoint, MonitorFromRect, MonitorFromWindow, PAINTSTRUCT,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, GetClipboardSequenceNumber, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    CreateMemoryResourceNotification, LowMemoryResourceNotification,
    QueryMemoryResourceNotification,
};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, INFINITE, OpenProcess, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, RegisterWaitForSingleObject,
    UnregisterWaitEx, WT_EXECUTEONLYONCE,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::{
    AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
    GetThreadDpiAwarenessContext, MDT_EFFECTIVE_DPI, PROCESS_PER_MONITOR_DPI_AWARE,
    SetProcessDpiAwareness, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetLastInputInfo, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, KEYEVENTF_KEYUP, LASTINPUTINFO, ReleaseCapture, SendInput, SetActiveWindow,
    VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LBUTTON, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
    VK_LWIN, VK_MBUTTON, VK_MENU, VK_RBUTTON, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
    VK_SPACE, VK_UP, VK_V,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FileOpenDialog, IFileOpenDialog,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CREATESTRUCTW, CreateWindowExW, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE,
    DBT_DEVNODES_CHANGED, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EDD_GET_DEVICE_INTERFACE_NAME, EVENT_SYSTEM_FOREGROUND, EnumChildWindows, FindWindowW, GA_ROOT,
    GW_HWNDNEXT, GWL_EXSTYLE, GWLP_USERDATA, GetAncestor, GetClassNameW, GetClientRect,
    GetCursorPos, GetForegroundWindow, GetMessageW, GetTopWindow, GetWindow, GetWindowLongPtrW,
    GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    HTCAPTION, HWND_TOPMOST, IDC_ARROW, IDOK, IsChild, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, KillTimer, LoadCursorW, MB_ICONERROR, MB_ICONINFORMATION, MB_OKCANCEL, MSG,
    MessageBoxW, OBJID_WINDOW, PostMessageW, PostQuitMessage, RegisterClassExW, SPI_SETWORKAREA,
    SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, WA_ACTIVE, WA_CLICKACTIVE, WA_INACTIVE, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_ACTIVATE, WM_APP, WM_CLIPBOARDUPDATE, WM_CLOSE, WM_COMMAND,
    WM_DESTROY, WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_ERASEBKGND,
    WM_HOTKEY, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_LBUTTONUP, WM_MOVE,
    WM_NCCREATE, WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_PAINT, WM_QUERYENDSESSION, WM_RBUTTONUP,
    WM_SETFOCUS, WM_SETTINGCHANGE, WM_SIZE, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_CLIPCHILDREN,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR, w};

const TRAY_NIN_SELECT: u32 = 0x0400;
const WM_POWERBROADCAST: u32 = 0x0218;
const PBT_APMPOWERSTATUSCHANGE: usize = 0x000A;

const HOTKEY_ID: i32 = 0x4C55;
const CLIPBOARD_HOTKEY_ID: i32 = crate::hotkey::CLIPBOARD_HOTKEY_ID;
const DEVICE_CHANGE_TIMER_ID: usize = 0x4C56;
const DEVICE_CHANGE_DEBOUNCE_MS: u32 = 450;
const IDLE_SUSPEND_TIMER_ID: usize = 0x4C57;
const CLIPBOARD_DEBOUNCE_TIMER_ID: usize = 0x4C58;
const CLIPBOARD_DEBOUNCE_MS: u32 = 120;
const AUTO_UPDATE_TIMER_ID: usize = 0x4C59;
const AUTO_UPDATE_DELAY_MS: u32 = 5_000;
const PREWARM_TIMER_ID: usize = 0x4C5A;
const FOCUS_RETRY_TIMER_ID: usize = 0x4C5B;
const FOCUS_RETRY_DELAY_MS: u32 = 30;
const CLIPBOARD_EXPIRY_TIMER_ID: usize = 0x4C5C;
const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_WEB_MESSAGE: u32 = WM_APP + 2;
const WM_APP_ENGINE_EVENT: u32 = WM_APP + 3;
const WM_APP_SHOW_EXISTING: u32 = WM_APP + 4;
pub(super) const WM_APP_PREVIEW_EVENT: u32 = WM_APP + 5;
pub(super) const WM_APP_AI_EVENT: u32 = WM_APP + 6;
pub(super) const WM_APP_SCRIPT_EVENT: u32 = WM_APP + 7;
pub(super) const WM_APP_AUX_EVENT: u32 = WM_APP + 8;
pub(super) const WM_APP_SEARCH_EVENT: u32 = WM_APP + 9;
const WM_APP_QUICKLOOK_TRIGGER: u32 = WM_APP + 10;
pub(super) const WM_APP_AGENT_EVENT: u32 = WM_APP + 11;
pub(super) const WM_APP_SHOW_PROBE_EVENT: u32 = WM_APP + 12;
const WM_APP_WIN_TAP_HOTKEY: u32 = WM_APP + 13;
const WM_APP_WIN_TAP_RECORDED: u32 = WM_APP + 14;
const WM_APP_AUX_WINDOW_HIDDEN: u32 = WM_APP + 15;
const WM_APP_SUSPEND_RESULT: u32 = WM_APP + 16;
const WM_APP_LOW_MEMORY: u32 = WM_APP + 17;
const WM_APP_QUICKLOOK_NAV: u32 = WM_APP + 18;
const WM_APP_EXPLORER_FAYT: u32 = WM_APP + 19;

const MAIN_CLASS_NAME: PCWSTR = w!("LumenWinLauncherHost");
const MAIN_WINDOW_TITLE: PCWSTR = w!("Lumen");
const FLOATING_CLASS_NAME: PCWSTR = w!("LumenWinFloatingPreview");
const FLOATING_WINDOW_TITLE: PCWSTR = w!("Lumen Preview");
const FLOATING_WINDOW_TITLE_ZH: PCWSTR = w!("Lumen 预览");
const SINGLE_INSTANCE_MUTEX: PCWSTR = w!("Local\\LumenWinLauncher");

unsafe extern "system" {
    fn CreateMutexW(
        lp_mutex_attributes: *const core::ffi::c_void,
        b_initial_owner: i32,
        lp_name: PCWSTR,
    ) -> *mut core::ffi::c_void;
    fn GetUserDefaultLocaleName(lp_locale_name: *mut u16, cch_locale_name: i32) -> i32;
    fn GetTickCount() -> u32;
}

unsafe extern "system" fn low_memory_wait_callback(
    ctx: *mut core::ffi::c_void,
    timer_or_wait_fired: bool,
) {
    if timer_or_wait_fired {
        return;
    }
    let hwnd_raw = ctx as isize;
    if hwnd_raw != 0 {
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_LOW_MEMORY, WPARAM(0), LPARAM(0));
        }
    }
}

/// One-shot OS low-memory resource notification watcher posting `WM_APP_LOW_MEMORY` to the UI
/// HWND without moving any `ShellRuntime` pointer or COM object onto threadpool threads.
pub(super) struct LowMemoryWatcher {
    notify_handle: HANDLE,
    wait_handle: HANDLE,
    hwnd_raw: isize,
}

impl LowMemoryWatcher {
    fn register(hwnd_raw: isize) -> Option<Self> {
        if hwnd_raw == 0 {
            return None;
        }
        let notify_handle =
            unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification) }.ok()?;
        if notify_handle.is_invalid() {
            return None;
        }
        let mut watcher = Self {
            notify_handle,
            wait_handle: HANDLE::default(),
            hwnd_raw,
        };
        watcher.rearm_if_normal();
        Some(watcher)
    }

    fn is_low_memory(&self) -> bool {
        let mut state = windows::core::BOOL(0);
        unsafe { QueryMemoryResourceNotification(self.notify_handle, &mut state) }.is_ok()
            && state.as_bool()
    }

    fn unregister_wait(&mut self) {
        if !self.wait_handle.is_invalid() {
            let handle = std::mem::take(&mut self.wait_handle);
            unsafe {
                let _ = UnregisterWaitEx(handle, Some(INVALID_HANDLE_VALUE));
            }
        }
    }

    fn rearm_if_normal(&mut self) {
        if self.is_low_memory() || self.hwnd_raw == 0 {
            return;
        }
        if !self.wait_handle.is_invalid() {
            return;
        }
        let mut wait_handle = HANDLE::default();
        if unsafe {
            RegisterWaitForSingleObject(
                &mut wait_handle,
                self.notify_handle,
                Some(low_memory_wait_callback),
                Some(self.hwnd_raw as *const core::ffi::c_void),
                INFINITE,
                WT_EXECUTEONLYONCE,
            )
        }
        .is_ok()
        {
            self.wait_handle = wait_handle;
        }
    }

    fn on_notified(&mut self) {
        self.unregister_wait();
    }
}

impl Drop for LowMemoryWatcher {
    fn drop(&mut self) {
        self.unregister_wait();
        if !self.notify_handle.is_invalid() {
            let handle = std::mem::take(&mut self.notify_handle);
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
    }
}

fn user_idle_duration_ms() -> u32 {
    let mut lii = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if !unsafe { GetLastInputInfo(&mut lii) }.as_bool() {
        return 0;
    }
    let now = unsafe { GetTickCount() };
    now.wrapping_sub(lii.dwTime)
}

pub(super) enum ShowProbeJob {
    PassiveShow {
        generation: u64,
        foreground_hwnd: isize,
        selection_enabled: bool,
        tracker: Arc<Mutex<ClipboardTracker>>,
        recent_files_engine: Option<EngineHandle>,
    },
    ColdRetryForAi {
        generation: u64,
        foreground_hwnd: isize,
        selection_enabled: bool,
        tracker: Arc<Mutex<ClipboardTracker>>,
        mode: String,
        text: String,
        target_lang: Option<String>,
    },
}

pub(super) struct QuickLookProbeJob {
    pub(super) generation: usize,
    pub(super) owner: ProbeOwner,
}

#[derive(Default)]
pub(super) struct ShowProbeQueue {
    pub(super) quicklook: Option<QuickLookProbeJob>,
    pub(super) show: Option<ShowProbeJob>,
}

pub(super) enum ShowProbeResult {
    QuickLookSelection {
        generation: usize,
        paths: Vec<PathBuf>,
    },
    PassiveShow {
        generation: u64,
        captured_context: Option<CapturedContext>,
        active_dialog: Option<DialogContext>,
        explorer_folders: Vec<QuickSwitchFolder>,
        recent_files: Option<Vec<lumen::Hit>>,
    },
    ColdRetryForAi {
        generation: u64,
        captured_context: Option<CapturedContext>,
        mode: String,
        text: String,
        target_lang: Option<String>,
    },
}

pub(super) enum PreviewWorkerMsg {
    Hydration(PreviewHydrationMsg),
    Render(PreviewRenderResultMsg),
}

#[derive(Default)]
pub(super) struct PendingSearch {
    pub(super) launcher: Option<AsyncSearchJob>,
    pub(super) mention: Option<AgentFileSearch>,
}

pub(super) struct AsyncSearchJob {
    pub(super) generation: u64,
    pub(super) state: QueryState,
    pub(super) file_sort: lumen_domain::SearchSort,
    pub(super) lane1_rows: Vec<ResultRow>,
    pub(super) settings: Arc<WinSettings>,
    pub(super) captured_context: Option<Arc<CapturedContext>>,
    pub(super) locale: String,
    pub(super) frecency: Arc<FrecencyStore>,
    pub(super) now_ms: u64,
    pub(super) image_limit: usize,
    pub(super) preserve_scroll: bool,
}

pub(super) struct PreviewRenderJob {
    pub(super) generation: u64,
    pub(super) path: String,
    pub(super) query: Option<String>,
    pub(super) sheet_index: usize,
    pub(super) page: usize,
    pub(super) locale: String,
    pub(super) floating: bool,
    pub(super) allow_cloud_download: bool,
    pub(super) debounce_ms: u64,
}

pub(super) struct ClipboardEnrichedJob {
    pub(super) generation: u64,
    pub(super) vectors_db: PathBuf,
    pub(super) request: lumen::clipboard_index::ClipboardEnrichedRequest,
}

pub(super) type ClipboardBgOcrQueue = (
    Mutex<std::collections::VecDeque<(String, PathBuf)>>,
    Condvar,
);

pub(super) struct AiStreamMsg {
    pub(super) generation: u64,
    pub(super) state: TranslationStateView,
    pub(super) transient: Option<lumen::agent::types::TransientTurnSnapshot>,
}

pub(super) enum AgentUiMsg {
    ForwardEvent {
        request_id: Option<u64>,
        event_json: String,
    },
    FileResults(Box<HostToUi>),
    Escalate {
        session_id: String,
        event_json: String,
    },
}

pub(super) struct AiPromptTask {
    pub(super) generation: u64,
    pub(super) mode: String,
    pub(super) text: String,
    pub(super) target_lang: String,
    pub(super) grounded_context: Option<String>,
    pub(super) citations: Vec<RagCitationView>,
    pub(super) rag_notice: Option<String>,
    pub(super) provider: TranslationProviderView,
    pub(super) api_key: Option<String>,
    pub(super) can_replace: bool,
    pub(super) cancel: Arc<AtomicBool>,
}

pub(super) enum AuxHostEvent {
    AppsDiscovered(AppCatalog),
    ScriptsLoaded(ScriptCatalog),
    CurrencyUpdated {
        result: Result<CurrencyRateStore, String>,
        notify_user: bool,
    },
    BookmarksUpdated(BookmarkLibrary),
    AiModels {
        models: Vec<String>,
        error: Option<String>,
    },
    AiProviderTest {
        name: String,
        result: Result<(), String>,
    },
    GemmaDownloadProgress {
        pct: Option<u8>,
        message: String,
    },
    GemmaDownloadFinished {
        result: Result<(), String>,
        cancelled: bool,
    },
    GemmaAssetsDeleted {
        target: GemmaUninstallTarget,
        result: Result<GemmaUninstallReport, String>,
    },
    GemmaIndexFinished {
        result: Result<(usize, usize), String>,
    },
    GemmaSessionWarmed,
    LocalOpenAiEmbeddingTested {
        result: std::result::Result<usize, String>,
    },
    OfflineGemmaImported {
        result: std::result::Result<OfflineGemmaImportKind, String>,
    },
    UpdateCheckCompleted(UpdateCheckOutcome),
    AutoUpdateCheckCompleted(UpdateCheckOutcome),
    UpdateDownloadCompleted(Result<PathBuf, String>),
    EmptyRecycleBinFinished(Result<RecycleBinOutcome, String>),
    ContentScopePreviewReady(Result<ContentScopePreviewView, String>),
    FileDiagnosisReady(FileDiagnosisView),
    ExternalVolumesRefreshed(Vec<ExternalVolumeView>),
    SettingsProbesReady {
        mft_volumes: Vec<NtfsVolumeInfo>,
        ocr_languages: Vec<String>,
        gemma_home: GemmaHomeStatus,
        gemma_counts: (u64, u64),
        external_volumes: Vec<ExternalVolumeView>,
    },
    ClipboardOcrFinished {
        clip_id: String,
        result: std::result::Result<String, String>,
    },
    BackgroundClipboardOcrFinished {
        clip_id: String,
        result: std::result::Result<String, String>,
    },
    ClipboardEnrichedSearchFinished {
        generation: u64,
        hits: Vec<lumen_domain::clipboard_search::ClipboardSearchHit>,
    },
    ClipboardBackfillProgress(ClipboardBackfillProgress),
    BrowserTabCopyResolved {
        text: String,
        toast: String,
    },
    FaytWalkCompleted {
        generation: u64,
        result: crate::explorer_fayt::FaytWalkResult,
    },
    ActionError(String),
}

struct SingleInstanceGuard(HANDLE);
impl SingleInstanceGuard {
    fn acquire() -> Result<Option<Self>> {
        let raw = unsafe { CreateMutexW(core::ptr::null(), 0, SINGLE_INSTANCE_MUTEX) };
        let handle = HANDLE(raw);
        if handle.is_invalid() {
            return Err(windows::core::Error::from_thread().into());
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Ok(None);
        }
        Ok(Some(Self(handle)))
    }
}
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct OleStaGuard(bool);
impl OleStaGuard {
    fn enter() -> Result<Self> {
        match unsafe { OleInitialize(None) } {
            Ok(()) => Ok(Self(true)),
            Err(err) if err.code() == RPC_E_CHANGED_MODE => Ok(Self(false)),
            Err(err) => Err(err.into()),
        }
    }
}
impl Drop for OleStaGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { OleUninitialize() };
        }
    }
}

struct CellFlagGuard<'a>(&'a Cell<bool>);
impl<'a> CellFlagGuard<'a> {
    fn enter(flag: &'a Cell<bool>) -> Self {
        flag.set(true);
        Self(flag)
    }
}
impl Drop for CellFlagGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

pub(super) struct ComStaGuard;
impl ComStaGuard {
    pub(super) fn enter() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        hr.ok()?;
        Ok(Self)
    }
}
impl Drop for ComStaGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Win32OfflineGemmaDialog<'a> {
    owner: Option<HWND>,
    title: &'a str,
}

impl OfflineGemmaDialogAdapter for Win32OfflineGemmaDialog<'_> {
    fn pick_offline_gemma_file(&self) -> Option<PathBuf> {
        struct FlexCoGuard(bool);
        impl Drop for FlexCoGuard {
            fn drop(&mut self) {
                if self.0 {
                    unsafe { CoUninitialize() };
                }
            }
        }
        struct PwstrGuard(PWSTR);
        impl Drop for PwstrGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { CoTaskMemFree(Some(self.0.0.cast())) };
                }
            }
        }

        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let _co = if hr == S_OK || hr == S_FALSE {
            FlexCoGuard(true)
        } else if hr == RPC_E_CHANGED_MODE {
            FlexCoGuard(false)
        } else {
            return None;
        };

        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;
        let mut opts = unsafe { dialog.GetOptions() }.ok()?;
        opts |= FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST;
        unsafe { dialog.SetOptions(opts) }.ok()?;

        let filter_pairs = parse_win32_filter_specs(OFFLINE_GEMMA_FILE_FILTER);
        let filter_hstrings: Vec<(HSTRING, HSTRING)> = filter_pairs
            .into_iter()
            .map(|(name, spec)| (HSTRING::from(name), HSTRING::from(spec)))
            .collect();
        let filter_specs: Vec<COMDLG_FILTERSPEC> = filter_hstrings
            .iter()
            .map(|(name, spec)| COMDLG_FILTERSPEC {
                pszName: PCWSTR(name.as_ptr()),
                pszSpec: PCWSTR(spec.as_ptr()),
            })
            .collect();
        if !filter_specs.is_empty() {
            let _ = unsafe { dialog.SetFileTypes(&filter_specs) };
            let _ = unsafe { dialog.SetFileTypeIndex(1) };
        }

        let trimmed_title = self.title.trim();
        if !trimmed_title.is_empty() {
            let title_h = HSTRING::from(trimmed_title);
            let _ = unsafe { dialog.SetTitle(&title_h) };
        }

        if unsafe { dialog.Show(self.owner) }.is_err() {
            return None;
        }
        let item = unsafe { dialog.GetResult() }.ok()?;
        let pwstr = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
        let _pwstr_guard = PwstrGuard(pwstr);
        if pwstr.is_null() {
            return None;
        }
        let path_str = unsafe { pwstr.to_string() }.ok()?;
        let trimmed = path_str.trim();
        (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
    }
}

struct BrushGuard(HBRUSH);
impl Drop for BrushGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

struct HandleGuard(HANDLE);
impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub fn enable_per_monitor_dpi() -> bool {
    let current = unsafe { GetThreadDpiAwarenessContext() };
    if unsafe {
        AreDpiAwarenessContextsEqual(current, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).as_bool()
            || AreDpiAwarenessContextsEqual(current, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE)
                .as_bool()
    } {
        return true;
    }
    if unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.is_ok()
    {
        return true;
    }
    if unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE) }.is_ok() {
        return true;
    }
    if unsafe { SetProcessDpiAwareness(PROCESS_PER_MONITOR_DPI_AWARE) }.is_ok() {
        return true;
    }
    // Re-check in case an embedded RT_MANIFEST locked awareness before this call.
    let after = unsafe { GetThreadDpiAwarenessContext() };
    let ok = unsafe {
        AreDpiAwarenessContextsEqual(after, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).as_bool()
            || AreDpiAwarenessContextsEqual(after, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE)
                .as_bool()
    };
    if !ok {
        eprintln!("warning: failed to enable PerMonitorV2/PerMonitor DPI awareness");
    }
    ok
}

pub fn monitor_info_and_dpi(
    monitor: HMONITOR,
    fallback_hwnd: Option<HWND>,
) -> (String, (i32, i32, i32, i32), u32) {
    let mut info_ex = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        szDevice: [0u16; 32],
    };
    let (monitor_key, work_area) = if unsafe {
        GetMonitorInfoW(monitor, (&mut info_ex as *mut MONITORINFOEXW).cast()).as_bool()
    } {
        let end = info_ex
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info_ex.szDevice.len());
        let device = String::from_utf16_lossy(&info_ex.szDevice[..end]);
        let mon_rect = (
            info_ex.monitorInfo.rcMonitor.left,
            info_ex.monitorInfo.rcMonitor.top,
            info_ex.monitorInfo.rcMonitor.right,
            info_ex.monitorInfo.rcMonitor.bottom,
        );
        let work = (
            info_ex.monitorInfo.rcWork.left,
            info_ex.monitorInfo.rcWork.top,
            info_ex.monitorInfo.rcWork.right,
            info_ex.monitorInfo.rcWork.bottom,
        );
        (super::format_monitor_key(&device, mon_rect), work)
    } else {
        (
            super::format_monitor_key("", (0, 0, 1920, 1080)),
            (0, 0, 1920, 1080),
        )
    };

    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    let dpi = if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
        .is_ok()
        && dpi_x >= 96
    {
        dpi_x
    } else {
        fallback_hwnd
            .map(|h| unsafe { GetDpiForWindow(h) })
            .unwrap_or(96)
            .max(96)
    };

    (monitor_key, work_area, dpi)
}

fn point_monitor_info_and_dpi(
    pt: POINT,
    fallback_hwnd: Option<HWND>,
) -> (String, (i32, i32, i32, i32), u32) {
    let monitor = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    monitor_info_and_dpi(monitor, fallback_hwnd)
}

fn cursor_monitor_info_and_dpi(fallback_hwnd: Option<HWND>) -> (String, (i32, i32, i32, i32), u32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    point_monitor_info_and_dpi(pt, fallback_hwnd)
}

pub(crate) fn window_monitor_info_and_dpi(hwnd: HWND) -> (String, (i32, i32, i32, i32), u32) {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    monitor_info_and_dpi(monitor, Some(hwnd))
}

pub fn cursor_monitor_work_area() -> (i32, i32, i32, i32) {
    cursor_monitor_info_and_dpi(None).1
}

pub(crate) fn cursor_monitor_dpi() -> u32 {
    cursor_monitor_info_and_dpi(None).2
}

fn window_monitor_work_area(hwnd: HWND) -> (i32, i32, i32, i32) {
    window_monitor_info_and_dpi(hwnd).1
}

fn monitor_device_key(fallback: &str) -> Option<String> {
    let device = HSTRING::from(fallback.strip_prefix("display:")?);
    let mut info = DISPLAY_DEVICEW {
        cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    for index in 0.. {
        if !unsafe {
            EnumDisplayDevicesW(&device, index, &mut info, EDD_GET_DEVICE_INTERFACE_NAME).as_bool()
        } {
            break;
        }
        if !info.StateFlags.contains(DISPLAY_DEVICE_ACTIVE) {
            continue;
        }
        let end = info.DeviceID.iter().position(|&c| c == 0)?;
        let id = String::from_utf16(&info.DeviceID[..end]).ok()?;
        if !id.is_empty() {
            return Some(format!("monitor:{id}"));
        }
    }
    None
}

/// WM_DPICHANGED supplies physical coordinates on the destination display.
/// The current HWND can still belong to the old display during a drag.
pub(crate) fn apply_suggested_rect(hwnd: HWND, rect: &RECT) {
    let monitor = unsafe { MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST) };
    let (_, (left, top, right, bottom), _) = monitor_info_and_dpi(monitor, Some(hwnd));
    let bounds = RectPx::new(left, top, right, bottom);
    let mut dest = RectPx::new(rect.left, rect.top, rect.right, rect.bottom);
    if !unsafe { IsZoomed(hwnd).as_bool() } {
        dest = dest.clamp_to(&bounds);
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            dest.left,
            dest.top,
            dest.width(),
            dest.height(),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

pub(crate) fn fit_current_window(hwnd: HWND) {
    let mut rect = RECT::default();
    if unsafe {
        IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && !IsZoomed(hwnd).as_bool()
            && GetWindowRect(hwnd, &mut rect).is_ok()
    } {
        apply_suggested_rect(hwnd, &rect);
    }
}

fn show_fatal_error_dialog(owner: Option<HWND>, is_zh: bool, err: &anyhow::Error) {
    const WEBVIEW2_OFFICIAL_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
    let title = if is_zh {
        "Lumen 启动失败"
    } else {
        "Lumen Startup Error"
    };
    let body = if is_zh {
        format!(
            "无法初始化 Microsoft Edge WebView2 运行时，Lumen 无法启动。\n\n请安装 Evergreen WebView2 Runtime 后重试：\n{WEBVIEW2_OFFICIAL_URL}\n或执行：winget install Microsoft.EdgeWebView2Runtime\n\n是否现在打开微软官方下载页面？\n\n详细信息：{err}"
        )
    } else {
        format!(
            "Lumen failed to initialize the Microsoft Edge WebView2 runtime.\n\nPlease install the Evergreen WebView2 Runtime and try again:\n{WEBVIEW2_OFFICIAL_URL}\nor run: winget install Microsoft.EdgeWebView2Runtime\n\nOpen the official Microsoft download page now?\n\nDetails: {err}"
        )
    };
    let title_h = HSTRING::from(title);
    let body_h = HSTRING::from(body);
    let resp = unsafe {
        MessageBoxW(
            owner,
            &body_h,
            &title_h,
            windows::Win32::UI::WindowsAndMessaging::MB_YESNO | MB_ICONERROR,
        )
    };
    if resp == windows::Win32::UI::WindowsAndMessaging::IDYES {
        let _ = crate::actions::open_validated_url(WEBVIEW2_OFFICIAL_URL);
    }
}

pub fn is_dark_mode_enabled() -> bool {
    let mut value: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status == ERROR_SUCCESS && value == 0
}

fn detect_user_locale() -> String {
    let mut buf = [0u16; 85];
    let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if len > 1 {
        String::from_utf16_lossy(&buf[..(len as usize - 1)])
    } else {
        "en-US".to_string()
    }
}

fn apply_window_theme_and_corners(hwnd: HWND, dark_mode: bool) -> bool {
    super::apply_dwm_window_theme_and_backdrop(hwnd, dark_mode, DWMSBT_TRANSIENTWINDOW)
}

fn apply_window_corners_and_dark_mode(hwnd: HWND, dark_mode: bool) {
    let corner = DWMWCP_ROUND;
    let dark_val: i32 = i32::from(dark_mode);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark_val as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
    }
}

pub(super) fn post_wakeup(hwnd_raw: isize, msg: u32) {
    if hwnd_raw == 0 {
        return;
    }
    let target = HWND(hwnd_raw as *mut core::ffi::c_void);
    unsafe {
        let _ = PostMessageW(Some(target), msg, WPARAM(0), LPARAM(0));
    }
}

const ENGINE_EVENT_UPDATED: u8 = 1 << 0;
const ENGINE_EVENT_READY: u8 = 1 << 1;
const ENGINE_EVENT_FAILED: u8 = 1 << 2;

fn engine_event_bit(event: EngineEvent) -> u8 {
    match event {
        EngineEvent::Updated => ENGINE_EVENT_UPDATED,
        EngineEvent::Ready => ENGINE_EVENT_READY,
        EngineEvent::ReindexFailed => ENGINE_EVENT_FAILED,
    }
}

pub(super) fn post_engine_event(
    pending: &Arc<AtomicBool>,
    events: &Arc<AtomicU8>,
    hwnd_raw: isize,
    event: EngineEvent,
) {
    if hwnd_raw == 0 {
        return;
    }
    events.fetch_or(engine_event_bit(event), Ordering::AcqRel);
    if pending
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        post_wakeup(hwnd_raw, WM_APP_ENGINE_EVENT);
    }
}

pub(super) fn post_suspend_result(hwnd_raw: isize, succeeded: bool) {
    if hwnd_raw == 0 {
        return;
    }
    let target = HWND(hwnd_raw as *mut core::ffi::c_void);
    unsafe {
        let _ = PostMessageW(
            Some(target),
            WM_APP_SUSPEND_RESULT,
            WPARAM(usize::from(succeeded)),
            LPARAM(0),
        );
    }
}

fn query_process_image_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let _guard = HandleGuard(handle);
    let mut buf = [0u16; 512];
    let mut size = buf.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
    }
    .ok()?;
    let exe_path = String::from_utf16_lossy(&buf[..size as usize]);
    (!exe_path.trim().is_empty()).then_some(exe_path)
}

fn find_uwp_child_pid(host_hwnd: HWND, host_pid: u32) -> Option<u32> {
    unsafe extern "system" fn enum_uwp_child(child: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut (u32, u32)) };
        let mut class_buf = [0u16; 64];
        let len = unsafe { GetClassNameW(child, &mut class_buf) };
        if len > 0
            && String::from_utf16_lossy(&class_buf[..len as usize]) == "Windows.UI.Core.CoreWindow"
        {
            let mut child_pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(child, Some(&mut child_pid));
            }
            if child_pid != 0 && child_pid != state.0 {
                state.1 = child_pid;
                return BOOL(0);
            }
        }
        BOOL(1)
    }

    let mut state = (host_pid, 0u32);
    let _ = unsafe {
        EnumChildWindows(
            Some(host_hwnd),
            Some(enum_uwp_child),
            LPARAM((&mut state as *mut (u32, u32)) as isize),
        )
    };
    (state.1 != 0).then_some(state.1)
}

fn foreground_app_info() -> (Option<String>, Option<String>) {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return (None, None);
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if let Some(mut exe_path) = query_process_image_path(pid) {
        let is_uwp_host = Path::new(&exe_path)
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("ApplicationFrameHost.exe"));
        if is_uwp_host
            && let Some(uwp_pid) = find_uwp_child_pid(hwnd, pid)
            && let Some(uwp_path) = query_process_image_path(uwp_pid)
        {
            exe_path = uwp_path;
        }
        let app_name = Path::new(&exe_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if app_name.is_some() {
            return (app_name, Some(exe_path));
        }
    }
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return (None, None);
    }
    let mut buf = vec![0u16; len as usize + 1];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        return (None, None);
    }
    let title = String::from_utf16_lossy(&buf[..copied as usize]);
    let trimmed = title.trim();
    ((!trimmed.is_empty()).then(|| trimmed.to_string()), None)
}

fn keyboard_input(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn wait_for_foreground_hwnd(target: HWND) -> bool {
    unsafe {
        let _ = SetForegroundWindow(target);
    }
    let target_root = unsafe { GetAncestor(target, GA_ROOT) };
    let expected_root = if target_root.0.is_null() {
        target
    } else {
        target_root
    };
    for _ in 0..12 {
        let fg = unsafe { GetForegroundWindow() };
        if !fg.0.is_null() {
            let fg_root = unsafe { GetAncestor(fg, GA_ROOT) };
            let actual_root = if fg_root.0.is_null() { fg } else { fg_root };
            if fg == target || actual_root == expected_root {
                return true;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn release_held_modifiers() {
    let mut ups = Vec::new();
    for vk in [
        VK_LSHIFT,
        VK_RSHIFT,
        VK_SHIFT,
        VK_LMENU,
        VK_RMENU,
        VK_MENU,
        VK_LCONTROL,
        VK_RCONTROL,
        VK_CONTROL,
        VK_LWIN,
        VK_RWIN,
    ] {
        if unsafe { GetAsyncKeyState(i32::from(vk.0)) } < 0 {
            ups.push(keyboard_input(vk, KEYEVENTF_KEYUP));
        }
    }
    if !ups.is_empty() {
        unsafe {
            let _ = SendInput(&ups, std::mem::size_of::<INPUT>() as i32);
        }
    }
}

fn send_ctrl_v() -> bool {
    release_held_modifiers();
    let inputs = [
        keyboard_input(VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
        keyboard_input(VK_V, KEYBD_EVENT_FLAGS(0)),
        keyboard_input(VK_V, KEYEVENTF_KEYUP),
        keyboard_input(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) == inputs.len() as u32 }
}

static LAST_EXTERNAL_HWND: AtomicIsize = AtomicIsize::new(0);

fn hwnd_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

unsafe extern "system" fn foreground_win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    if event != EVENT_SYSTEM_FOREGROUND
        || id_object != OBJID_WINDOW.0
        || hwnd.0.is_null()
        || !unsafe { IsWindow(Some(hwnd)).as_bool() }
    {
        return;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let target = if root.0.is_null() { hwnd } else { root };
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(target, Some(&mut pid));
    }
    if pid == 0 || pid == std::process::id() {
        return;
    }
    let class_name = hwnd_class_name(target);
    if super::is_ignored_shell_window_class(&class_name) {
        return;
    }
    LAST_EXTERNAL_HWND.store(target.0 as isize, Ordering::Release);
}

#[derive(Clone, Debug)]
pub(super) struct PendingFaytWake {
    pub(super) fg_hwnd: isize,
    pub(super) tab_hwnd: isize,
    pub(super) folder: Option<PathBuf>,
    pub(super) text: String,
}

pub(super) struct ShellRuntime {
    pub(super) hwnd: Cell<isize>,
    pub(super) floating_hwnd: Cell<isize>,
    pub(super) floating_owner: Cell<Option<ProbeOwner>>,
    pub(super) floating_showing: Cell<bool>,
    pub(super) win_event_hook: Cell<isize>,
    pub(super) quicklook_hook: RefCell<QuickLookHook>,
    pub(super) core: RefCell<HostCore>,
    pub(super) shared_webview_env: RefCell<Option<SharedWebViewEnvironment>>,
    pub(super) main_webview: RefCell<Option<WebViewHost>>,
    pub(super) floating_webview: RefCell<Option<WebViewHost>>,
    pub(super) webview_idle: RefCell<crate::webview::WebViewIdleLifecycle>,
    pub(super) low_memory_watcher: RefCell<Option<LowMemoryWatcher>>,
    pub(super) pending_wake_id: Cell<Option<u64>>,
    pub(super) pending_fayt: RefCell<Option<PendingFaytWake>>,
    pub(super) settings_window: SettingsWindow,
    pub(super) agent_window: AgentWindow,
    pub(super) agent_rx: Receiver<AgentUiMsg>,
    pub(super) agent_tx: Sender<AgentUiMsg>,
    pub(super) active_quick_agent_run: RefCell<Option<(Arc<lumen::agent::AgentRuntime>, String)>>,
    pub(super) tray: RefCell<TrayController>,
    pub(super) returning_to_history: Cell<bool>,
    pub(super) hotkey: RefCell<Option<HotKeyRegistration>>,
    pub(super) clipboard_hotkey: RefCell<Option<HotKeyRegistration>>,
    pub(super) tiling_hotkeys: RefCell<
        std::collections::HashMap<
            lumen_domain::window_layout::TilingHotkeyAction,
            HotKeyRegistration,
        >,
    >,
    pub(super) hotkey_recorder: RefCell<Option<WinTapRecorderGuard>>,
    pub(super) window_controller: RefCell<WindowController>,
    pub(super) inbound_rx: Receiver<UiToHost>,
    pub(super) inbound_tx: Sender<UiToHost>,
    pub(super) preview_rx: Receiver<PreviewWorkerMsg>,
    pub(super) preview_tx: Sender<PreviewWorkerMsg>,
    pub(super) search_rx: Receiver<SearchWorkerEvent>,
    pub(super) search_tx: Sender<SearchWorkerEvent>,
    pub(super) pending_search: Arc<(Mutex<PendingSearch>, Condvar)>,
    pub(super) pending_preview_render: Arc<(Mutex<Option<PreviewRenderJob>>, Condvar)>,
    pub(super) pending_clipboard_enriched: Arc<(Mutex<Option<ClipboardEnrichedJob>>, Condvar)>,
    pub(super) clipboard_enriched_gen: Arc<AtomicU64>,
    pub(super) clipboard_enriched_worker_started: Cell<bool>,
    pub(super) pending_clipboard_bg_ocr: Arc<ClipboardBgOcrQueue>,
    pub(super) clipboard_bg_ocr_worker_started: Cell<bool>,
    pub(super) show_probe_rx: Receiver<ShowProbeResult>,
    pub(super) show_probe_tx: Sender<ShowProbeResult>,
    pub(super) pending_show_probe: Arc<(Mutex<ShowProbeQueue>, Condvar)>,
    pub(super) ai_rx: Receiver<AiStreamMsg>,
    pub(super) ai_tx: Sender<AiStreamMsg>,
    pub(super) script_rx: Receiver<(ScriptMode, ScriptOutputView)>,
    pub(super) script_tx: Sender<(ScriptMode, ScriptOutputView)>,
    pub(super) aux_rx: Receiver<AuxHostEvent>,
    pub(super) aux_tx: Sender<AuxHostEvent>,
    pub(super) bookmarks_refreshing: Cell<bool>,
    pub(super) currency_refreshing: Cell<bool>,
    pub(super) gemma_warming: Cell<bool>,
    pub(super) volumes_refreshing: Cell<bool>,
    pub(super) settings_probes_refreshing: Cell<bool>,
    pub(super) engine_event_pending: Arc<AtomicBool>,
    pub(super) engine_events: Arc<AtomicU8>,
    pub(super) last_engine_indexing: Cell<bool>,
    pub(super) last_bookmarks_refresh: Cell<Option<Instant>>,
    pub(super) last_shown_at: Cell<Option<Instant>>,
    pub(super) last_inactive_hide_at: Cell<Option<Instant>>,
    pub(super) acquiring_foreground: Cell<bool>,
    pub(super) clipboard_coalescer: RefCell<ClipboardUpdateCoalescer>,
    pub(super) feedback_hud: RefCell<crate::feedback_hud::FeedbackHud>,
    pub(super) last_active_hotkey: Cell<Option<HotKeyConfig>>,
    pub(super) last_active_clipboard_hotkey: Cell<Option<HotKeyConfig>>,
    pub(super) last_active_tiling_hotkeys: RefCell<
        std::collections::HashMap<lumen_domain::window_layout::TilingHotkeyAction, HotKeyConfig>,
    >,
    pub(super) user_data_dir: PathBuf,
    pub(super) dragging_panel: Cell<bool>,
    pub(super) dragging_file: Cell<bool>,
    pub(super) repositioning_panel: Cell<bool>,
    display_keys: RefCell<std::collections::HashMap<String, String>>,
    pub(super) main_backdrop_active: Cell<bool>,
    pub(super) shutting_down: Cell<bool>,
    pub(super) quitting: Cell<bool>,
    pub(super) shutdown_flag: Arc<AtomicBool>,
}

impl ShellRuntime {
    pub(super) fn main_hwnd(&self) -> Option<HWND> {
        let raw = self.hwnd.get();
        (raw != 0).then_some(HWND(raw as *mut core::ffi::c_void))
    }

    pub(super) fn ensure_shared_webview_env(&self) -> Option<SharedWebViewEnvironment> {
        if let Some(env) = self.shared_webview_env.borrow().as_ref() {
            return Some(env.clone());
        }
        if let Ok(env) = SharedWebViewEnvironment::create(&self.user_data_dir) {
            *self.shared_webview_env.borrow_mut() = Some(env.clone());
            return Some(env);
        }
        None
    }

    fn main_webview_config(&self, hwnd: HWND) -> WebViewConfig {
        let (registry, dark_mode) = {
            let core = self.core.borrow();
            (core.preview_registry(), core.effective_dark_mode())
        };
        WebViewConfig {
            parent_hwnd: hwnd,
            user_data_dir: self.user_data_dir.clone(),
            initial_url: UI_ORIGIN.to_string(),
            enable_web_messages: true,
            transparent_background: self.main_backdrop_active.get(),
            dark_mode,
            registry,
            inbound_tx: self.inbound_tx.clone(),
            notify_msg: WM_APP_WEB_MESSAGE,
        }
    }

    pub(super) fn ensure_main_webview(&self) -> Result<()> {
        if self.main_webview.borrow().is_some() {
            return Ok(());
        }
        let Some(hwnd) = self.main_hwnd() else {
            anyhow::bail!("main launcher window unavailable");
        };
        let shared_env = self.ensure_shared_webview_env();
        let host =
            WebViewHost::create_with_env(self.main_webview_config(hwnd), shared_env.as_ref())
                .context("create launcher WebView2 host")?;
        *self.main_webview.borrow_mut() = Some(host);
        Ok(())
    }

    fn is_main_visible(&self) -> bool {
        self.main_hwnd()
            .is_some_and(|h| unsafe { IsWindowVisible(h).as_bool() })
    }

    fn is_low_memory(&self) -> bool {
        self.low_memory_watcher
            .borrow()
            .as_ref()
            .is_some_and(LowMemoryWatcher::is_low_memory)
    }

    fn arm_prewarm_timer(&self, delay_ms: u32) {
        if let Some(hwnd) = self.main_hwnd() {
            unsafe {
                let _ = KillTimer(Some(hwnd), PREWARM_TIMER_ID);
                let _ = SetTimer(Some(hwnd), PREWARM_TIMER_ID, delay_ms, None);
            }
        }
    }

    fn cancel_prewarm_timer(&self) {
        if let Some(hwnd) = self.main_hwnd() {
            unsafe {
                let _ = KillTimer(Some(hwnd), PREWARM_TIMER_ID);
            }
        }
    }

    fn arm_focus_retry_timer(&self) {
        if let Some(hwnd) = self.main_hwnd() {
            unsafe {
                let _ = KillTimer(Some(hwnd), FOCUS_RETRY_TIMER_ID);
                let _ = SetTimer(Some(hwnd), FOCUS_RETRY_TIMER_ID, FOCUS_RETRY_DELAY_MS, None);
            }
        }
    }

    fn cancel_focus_retry_timer(&self) {
        if let Some(hwnd) = self.main_hwnd() {
            unsafe {
                let _ = KillTimer(Some(hwnd), FOCUS_RETRY_TIMER_ID);
            }
        }
    }

    fn schedule_background_prewarm(&self) {
        let snap = self.visibility_snapshot();
        let low_memory = self.is_low_memory();
        if let Some(delay_ms) = self
            .webview_idle
            .borrow_mut()
            .schedule_prewarm(true, snap, low_memory)
        {
            self.arm_prewarm_timer(delay_ms);
        }
    }

    fn start_async_main_webview_init(self: &Rc<Self>, generation: u64) {
        let Some(hwnd) = self.main_hwnd() else {
            self.finish_async_main_webview_init(generation, false);
            return;
        };
        if self.main_webview.borrow().is_some() {
            self.finish_async_main_webview_init(generation, true);
            return;
        }
        let existing_env = self.shared_webview_env.borrow().as_ref().cloned();
        if let Some(env) = existing_env {
            self.start_async_main_controller_init(generation, hwnd, &env);
            return;
        }
        let weak = Rc::downgrade(self);
        let user_data_dir = self.user_data_dir.clone();
        SharedWebViewEnvironment::create_async(&user_data_dir, move |res| {
            let Some(rt) = weak.upgrade() else {
                return;
            };
            if rt.shutting_down.get()
                || !rt
                    .webview_idle
                    .borrow()
                    .matches_inflight_generation(generation)
            {
                return;
            }
            match res {
                Ok(env) => {
                    *rt.shared_webview_env.borrow_mut() = Some(env.clone());
                    let Some(cur_hwnd) = rt.main_hwnd() else {
                        rt.finish_async_main_webview_init(generation, false);
                        return;
                    };
                    rt.start_async_main_controller_init(generation, cur_hwnd, &env);
                }
                Err(_) => {
                    rt.finish_async_main_webview_init(generation, false);
                }
            }
        });
    }

    fn start_async_main_controller_init(
        self: &Rc<Self>,
        generation: u64,
        hwnd: HWND,
        env: &SharedWebViewEnvironment,
    ) {
        let config = self.main_webview_config(hwnd);
        let weak = Rc::downgrade(self);
        WebViewHost::create_controller_async(env, config, false, move |res| {
            let Some(rt) = weak.upgrade() else {
                if let Ok(mut wv) = res {
                    wv.close();
                }
                return;
            };
            if rt.shutting_down.get()
                || !rt
                    .webview_idle
                    .borrow()
                    .matches_inflight_generation(generation)
            {
                if let Ok(mut wv) = res {
                    wv.close();
                }
                return;
            }
            match res {
                Ok(mut host) => {
                    {
                        let mut slot = rt.main_webview.borrow_mut();
                        if slot.is_none() {
                            *slot = Some(host);
                        } else {
                            host.close();
                        }
                    }
                    rt.finish_async_main_webview_init(generation, true);
                }
                Err(_) => {
                    rt.finish_async_main_webview_init(generation, false);
                }
            }
        });
    }

    fn finish_async_main_webview_init(self: &Rc<Self>, generation: u64, succeeded: bool) {
        let completion = self.webview_idle.borrow_mut().on_async_init_finished(
            generation,
            succeeded,
            self.shutting_down.get(),
            self.is_low_memory(),
        );
        match completion {
            crate::webview::AsyncInitCompletion::Discard
            | crate::webview::AsyncInitCompletion::PrewarmFailedSilent => {}
            crate::webview::AsyncInitCompletion::HiddenReadyHotResidency { timer_ms } => {
                // Keep hidden prewarmed controller warm for one bounded 60s window;
                // never call ShowWindow, MoveFocus, or refresh_results().
                self.arm_idle_timer(timer_ms);
            }
            crate::webview::AsyncInitCompletion::HiddenReadyLowMemory => {
                if let Some(wv) = self.main_webview.borrow().as_ref() {
                    let _ = wv.set_low_memory_target();
                }
                if let Some(hwnd) = self.main_hwnd() {
                    self.run_idle_suspend_actions(hwnd);
                }
            }
            crate::webview::AsyncInitCompletion::ShowReady { wake_kind } => {
                let wake_id = self.pending_wake_id.take();
                let pending_fayt = self.pending_fayt.borrow_mut().take();
                if let Some(pending) = pending_fayt {
                    self.show_fayt_panel_ready(wake_id, None, pending);
                    return;
                }
                match wake_kind {
                    crate::webview::WakeTriggerKind::Search => {
                        self.show_panel_ready(wake_id, None);
                    }
                    crate::webview::WakeTriggerKind::Clipboard => {
                        self.show_clipboard_panel_ready(false, wake_id, None);
                    }
                }
            }
            crate::webview::AsyncInitCompletion::ShowFailed {
                wake_kind,
                allow_controlled_retry,
            } => {
                let wake_id = self.pending_wake_id.take();
                if allow_controlled_retry && self.ensure_main_webview().is_ok() {
                    let pending_fayt = self.pending_fayt.borrow_mut().take();
                    if let Some(pending) = pending_fayt {
                        self.show_fayt_panel_ready(wake_id, None, pending);
                        return;
                    }
                    match wake_kind {
                        crate::webview::WakeTriggerKind::Search => {
                            self.show_panel_ready(wake_id, None);
                        }
                        crate::webview::WakeTriggerKind::Clipboard => {
                            self.show_clipboard_panel_ready(false, wake_id, None);
                        }
                    }
                    return;
                }
                let _ = self.pending_fayt.borrow_mut().take();
                if let Some(wake_id) = wake_id {
                    self.core
                        .borrow_mut()
                        .wake_telemetry_mut()
                        .cancel_pending(Some(wake_id));
                }
                if let Some(hwnd) = self.main_hwnd() {
                    let is_zh = self.core.borrow().is_zh();
                    let err = anyhow::anyhow!("WebView2 initialization failed");
                    show_fatal_error_dialog(Some(hwnd), is_zh, &err);
                }
            }
        }
    }

    fn run_idle_suspend_actions(&self, hwnd: HWND) {
        if self.shutting_down.get() {
            return;
        }
        let snap = self.visibility_snapshot();
        let actions = self.webview_idle.borrow_mut().on_idle_timer(snap);
        if actions.release_settings_webview {
            let _ = self.settings_window.release_webview_if_hidden();
        }
        if actions.release_floating_webview
            && let Some(mut wv) = self.floating_webview.borrow_mut().take()
        {
            wv.close();
        }
        if actions.release_agent_webview {
            let _ = self.agent_window.release_webview_if_idle_hidden();
        }
        if actions.clear_preview_buffers
            && let Ok(mut reg) = self.core.borrow().preview_registry().lock()
        {
            reg.clear();
        }
        if actions.try_suspend_main
            && let Some(wv) = self.main_webview.borrow().as_ref()
        {
            let hwnd_raw = hwnd.0 as isize;
            let _ = wv.try_suspend_with_callback(move |ok| {
                post_suspend_result(hwnd_raw, ok);
            });
        }
        if actions.trim_webview_working_sets
            && let Some(env) = self.shared_webview_env.borrow().as_ref()
        {
            let _ = env.trim_process_working_sets();
        }
    }

    pub(super) fn cancel_active_quick_agent_run(&self) {
        if let Some((rt, run_id)) = self.active_quick_agent_run.borrow_mut().take() {
            let _ = rt.cancel_run(&run_id);
        }
    }

    fn floating_hwnd(&self) -> Option<HWND> {
        let raw = self.floating_hwnd.get();
        (raw != 0).then_some(HWND(raw as *mut core::ffi::c_void))
    }

    fn set_hotkey_recording(self: &Rc<Self>, active: bool) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        if active {
            // Pause ALL global hotkeys while recording so tapping any current shortcut does
            // not fire mid-recording, and arm low-level capture for standalone Win taps.
            *self.hotkey.borrow_mut() = None;
            *self.clipboard_hotkey.borrow_mut() = None;
            self.tiling_hotkeys.borrow_mut().clear();
            *self.hotkey_recorder.borrow_mut() = None;
            if let Ok(guard) = WinTapRecorderGuard::install(hwnd, WM_APP_WIN_TAP_RECORDED) {
                *self.hotkey_recorder.borrow_mut() = Some(guard);
            }
            return;
        }
        *self.hotkey_recorder.borrow_mut() = None;
        self.ensure_global_hotkeys_registered();
    }

    fn set_panel_keybinding_recording(self: &Rc<Self>, active: bool) {
        if active {
            // Pause ALL global hotkeys while recording an in-panel shortcut (no Win-tap hook needed).
            *self.hotkey.borrow_mut() = None;
            *self.clipboard_hotkey.borrow_mut() = None;
            self.tiling_hotkeys.borrow_mut().clear();
            return;
        }
        self.ensure_global_hotkeys_registered();
    }

    /// Restores any paused global hotkeys (main launcher, standalone clipboard, and configured
    /// optional tiling hotkeys) once shortcut recording is inactive and the shell is not shutting down.
    fn ensure_global_hotkeys_registered(self: &Rc<Self>) {
        if self.shutting_down.get() {
            return;
        }
        let (recording, main_cfg, clip_cfg, tiling_cfgs) = {
            let core = self.core.borrow();
            (
                core.hotkey_recording || core.panel_keybinding_recording,
                core.hotkey_config(),
                core.clipboard_hotkey_config(),
                core.tiling_hotkeys_config().configured_entries(),
            )
        };
        if recording {
            return;
        }
        let needs_main = self.hotkey.borrow().is_none();
        if needs_main {
            self.register_hotkey(main_cfg);
        }
        if let Some(clip) = clip_cfg {
            let needs_clip = self.clipboard_hotkey.borrow().is_none();
            if needs_clip {
                self.register_clipboard_hotkey(Some(clip));
            }
        }
        for (action, cfg) in tiling_cfgs {
            let needs_tiling = !self.tiling_hotkeys.borrow().contains_key(&action);
            if needs_tiling {
                self.register_tiling_hotkey(action, Some(cfg));
            }
        }
    }

    fn register_hotkey(self: &Rc<Self>, config: HotKeyConfig) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        let prev_cfg = self.last_active_hotkey.get();
        // Drop any active recorder guard and previous registration before binding the new shortcut.
        *self.hotkey_recorder.borrow_mut() = None;
        *self.hotkey.borrow_mut() = None;
        let reg = HotKeyRegistration::register_with_win_tap(
            Some(hwnd),
            HOTKEY_ID,
            config,
            WM_APP_WIN_TAP_HOTKEY,
        );
        let mut status = reg.status().clone();
        if !status.active {
            if self.core.borrow().is_zh()
                && let Some(raw) = status.conflict.as_deref()
            {
                let zh_msg = if raw.contains("already registered") {
                    format!(
                        "{} 已被其他程序或远程桌面占用，请更换快捷键（如 Ctrl+Space）",
                        status.shortcut
                    )
                } else {
                    format!("注册快捷键 {} 失败：{raw}", status.shortcut)
                };
                status.conflict = Some(zh_msg);
            }

            if let Some(prev) = prev_cfg
                && prev != config
            {
                drop(reg);
                let prev_reg = HotKeyRegistration::register_with_win_tap(
                    Some(hwnd),
                    HOTKEY_ID,
                    prev,
                    WM_APP_WIN_TAP_HOTKEY,
                );
                if prev_reg.status().active {
                    let prev_status = prev_reg.status().clone();
                    *self.hotkey.borrow_mut() = Some(prev_reg);
                    self.last_active_hotkey.set(Some(prev));
                    let conflict = status.conflict.unwrap_or_else(|| {
                        if self.core.borrow().is_zh() {
                            format!("注册快捷键 {} 失败", config.format_shortcut())
                        } else {
                            format!("Failed to register {}", config.format_shortcut())
                        }
                    });
                    let toast = if self.core.borrow().is_zh() {
                        format!("{conflict}，已恢复为 {}", prev.format_shortcut())
                    } else {
                        format!("{conflict} — reverted to {}", prev.format_shortcut())
                    };
                    self.core
                        .borrow_mut()
                        .set_settings_window_visible(self.settings_window.is_visible());
                    let effects = self.core.borrow_mut().handle_hotkey_rebind_failed(
                        prev,
                        prev_status,
                        toast,
                    );
                    self.execute_effects_without_rebind(effects);
                    self.ensure_global_hotkeys_registered();
                    return;
                }
                *self.hotkey.borrow_mut() = Some(prev_reg);
            } else {
                *self.hotkey.borrow_mut() = Some(reg);
            }
        } else {
            *self.hotkey.borrow_mut() = Some(reg);
            self.last_active_hotkey.set(Some(config));
        }
        self.core.borrow_mut().set_hotkey_status(status.clone());
        if let Some(conflict) = status.conflict {
            self.send_toast(conflict, true);
        }
        let state_msg = self.core.borrow().state_update_message();
        self.send_to_ui(state_msg);
        self.ensure_global_hotkeys_registered();
        self.push_settings_snapshot();
    }

    fn register_clipboard_hotkey(self: &Rc<Self>, config: Option<HotKeyConfig>) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        let prev_cfg = self.last_active_clipboard_hotkey.get();
        *self.hotkey_recorder.borrow_mut() = None;
        *self.clipboard_hotkey.borrow_mut() = None;
        let Some(config) = config else {
            self.last_active_clipboard_hotkey.set(None);
            self.core.borrow_mut().set_clipboard_hotkey_status(None);
            self.ensure_global_hotkeys_registered();
            self.push_settings_snapshot();
            return;
        };

        let reg = HotKeyRegistration::register(Some(hwnd), CLIPBOARD_HOTKEY_ID, config);
        let mut status = reg.status().clone();
        if !status.active {
            if self.core.borrow().is_zh()
                && let Some(raw) = status.conflict.as_deref()
            {
                let zh_msg = if raw.contains("already registered") {
                    format!(
                        "{} 已被其他程序或远程桌面占用，请更换剪贴板快捷键",
                        status.shortcut
                    )
                } else {
                    format!("注册剪贴板快捷键 {} 失败：{raw}", status.shortcut)
                };
                status.conflict = Some(zh_msg);
            }

            if let Some(prev) = prev_cfg
                && prev != config
            {
                drop(reg);
                let prev_reg = HotKeyRegistration::register(Some(hwnd), CLIPBOARD_HOTKEY_ID, prev);
                if prev_reg.status().active {
                    let prev_status = prev_reg.status().clone();
                    *self.clipboard_hotkey.borrow_mut() = Some(prev_reg);
                    self.last_active_clipboard_hotkey.set(Some(prev));
                    let conflict = status.conflict.unwrap_or_else(|| {
                        if self.core.borrow().is_zh() {
                            format!("注册剪贴板快捷键 {} 失败", config.format_shortcut())
                        } else {
                            format!(
                                "Failed to register clipboard hotkey {}",
                                config.format_shortcut()
                            )
                        }
                    });
                    let toast = if self.core.borrow().is_zh() {
                        format!("{conflict}，已恢复为 {}", prev.format_shortcut())
                    } else {
                        format!("{conflict} — reverted to {}", prev.format_shortcut())
                    };
                    self.core
                        .borrow_mut()
                        .set_settings_window_visible(self.settings_window.is_visible());
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_clipboard_hotkey_rebind_failed(
                            Some(prev),
                            Some(prev_status),
                            toast,
                        );
                    self.execute_effects_without_rebind(effects);
                    self.ensure_global_hotkeys_registered();
                    return;
                }
                *self.clipboard_hotkey.borrow_mut() = Some(prev_reg);
            } else {
                *self.clipboard_hotkey.borrow_mut() = Some(reg);
            }
        } else {
            *self.clipboard_hotkey.borrow_mut() = Some(reg);
            self.last_active_clipboard_hotkey.set(Some(config));
        }

        self.core
            .borrow_mut()
            .set_clipboard_hotkey_status(Some(status.clone()));
        if let Some(conflict) = status.conflict {
            self.send_toast(conflict, true);
        }
        self.ensure_global_hotkeys_registered();
        self.push_settings_snapshot();
    }

    fn register_tiling_hotkey(
        self: &Rc<Self>,
        action: lumen_domain::window_layout::TilingHotkeyAction,
        config: Option<HotKeyConfig>,
    ) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        let prev_cfg = self
            .last_active_tiling_hotkeys
            .borrow()
            .get(&action)
            .copied();
        *self.hotkey_recorder.borrow_mut() = None;
        self.tiling_hotkeys.borrow_mut().remove(&action);
        let Some(config) = config else {
            self.last_active_tiling_hotkeys.borrow_mut().remove(&action);
            self.core
                .borrow_mut()
                .set_tiling_hotkey_status(action, None);
            self.ensure_global_hotkeys_registered();
            self.push_settings_snapshot();
            return;
        };

        let hk_id = tiling_hotkey_id(action);
        let reg = HotKeyRegistration::register(Some(hwnd), hk_id, config);
        let mut status = reg.status().clone();
        if !status.active {
            if self.core.borrow().is_zh()
                && let Some(raw) = status.conflict.as_deref()
            {
                let zh_msg = if raw.contains("already registered") {
                    format!(
                        "{} 已被系统或其他程序占用，请更换窗口平铺快捷键",
                        status.shortcut
                    )
                } else {
                    format!("注册窗口平铺快捷键 {} 失败：{raw}", status.shortcut)
                };
                status.conflict = Some(zh_msg);
            }

            if let Some(prev) = prev_cfg
                && prev != config
            {
                drop(reg);
                let prev_reg = HotKeyRegistration::register(Some(hwnd), hk_id, prev);
                if prev_reg.status().active {
                    let prev_status = prev_reg.status().clone();
                    self.tiling_hotkeys.borrow_mut().insert(action, prev_reg);
                    self.last_active_tiling_hotkeys
                        .borrow_mut()
                        .insert(action, prev);
                    let conflict = status.conflict.unwrap_or_else(|| {
                        if self.core.borrow().is_zh() {
                            format!("注册窗口平铺快捷键 {} 失败", config.format_shortcut())
                        } else {
                            format!(
                                "Failed to register tiling hotkey {}",
                                config.format_shortcut()
                            )
                        }
                    });
                    let toast = if self.core.borrow().is_zh() {
                        format!("{conflict}，已恢复为 {}", prev.format_shortcut())
                    } else {
                        format!("{conflict} — reverted to {}", prev.format_shortcut())
                    };
                    self.core
                        .borrow_mut()
                        .set_settings_window_visible(self.settings_window.is_visible());
                    let effects = self.core.borrow_mut().handle_tiling_hotkey_rebind_failed(
                        action,
                        Some(prev),
                        Some(prev_status),
                        toast,
                    );
                    self.execute_effects_without_rebind(effects);
                    self.ensure_global_hotkeys_registered();
                    return;
                }
                self.tiling_hotkeys.borrow_mut().insert(action, prev_reg);
            } else {
                self.tiling_hotkeys.borrow_mut().insert(action, reg);
            }
        } else {
            self.tiling_hotkeys.borrow_mut().insert(action, reg);
            self.last_active_tiling_hotkeys
                .borrow_mut()
                .insert(action, config);
        }

        self.core
            .borrow_mut()
            .set_tiling_hotkey_status(action, Some(status.clone()));
        if let Some(conflict) = status.conflict {
            self.send_toast(conflict, true);
        }
        self.ensure_global_hotkeys_registered();
        self.push_settings_snapshot();
    }

    fn execute_tiling_hotkey(&self, action: lumen_domain::window_layout::TilingHotkeyAction) {
        let is_zh = self.core.borrow().is_zh();
        let main_visible = self
            .main_hwnd()
            .is_some_and(|h| unsafe { IsWindowVisible(h).as_bool() });
        let target_hwnd = if main_visible {
            let saved = self.core.borrow().last_foreground_hwnd;
            self.hide_panel();
            saved
        } else {
            self.resolve_target_foreground_hwnd()
        };
        let cmd = match action {
            lumen_domain::window_layout::TilingHotkeyAction::LeftHalf => WindowCommand::LeftHalf,
            lumen_domain::window_layout::TilingHotkeyAction::RightHalf => WindowCommand::RightHalf,
            lumen_domain::window_layout::TilingHotkeyAction::Maximize => WindowCommand::Maximize,
            lumen_domain::window_layout::TilingHotkeyAction::Center => WindowCommand::Center,
            lumen_domain::window_layout::TilingHotkeyAction::Swap => WindowCommand::Swap,
            lumen_domain::window_layout::TilingHotkeyAction::Rotate => WindowCommand::Rotate,
        };
        let target_opt = (target_hwnd != 0).then_some(target_hwnd);
        let launcher_opt = self.main_hwnd().map(|h| h.0 as isize);
        match self.window_controller.borrow_mut().execute_localized(
            &cmd,
            target_opt,
            launcher_opt,
            is_zh,
        ) {
            Ok(report) => {
                if let Some(msg) = report.message {
                    self.send_toast(msg, false);
                }
            }
            Err(err) => {
                self.send_toast(err.to_string(), true);
            }
        }
    }

    fn arm_clipboard_expiry_timer(&self, next_expiry_ms: Option<u64>) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        unsafe {
            let _ = KillTimer(Some(hwnd), CLIPBOARD_EXPIRY_TIMER_ID);
        }
        let Some(target_ms) = next_expiry_ms else {
            return;
        };
        let now_ms = current_unix_ms();
        let delay_ms = target_ms.saturating_sub(now_ms).clamp(250, 30_000) as u32;
        unsafe {
            let _ = SetTimer(Some(hwnd), CLIPBOARD_EXPIRY_TIMER_ID, delay_ms, None);
        }
    }

    fn handle_clipboard_expiry_tick(&self) {
        let now_ms = current_unix_ms();
        let (removed, next_ms) = {
            let mut core = self.core.borrow_mut();
            let removed = core.sweep_expired_clipboard_items(now_ms);
            if removed > 0 {
                core.refresh_results();
            }
            (removed, core.next_clipboard_expiry_ms())
        };
        self.arm_clipboard_expiry_timer(next_ms);
        if removed > 0 {
            if self.is_main_visible() {
                let msg = self.core.borrow().state_update_message();
                self.send_to_ui(msg);
                self.resize_main_only();
            }
            if self.settings_window.is_visible() {
                self.push_settings_snapshot();
            }
        }
    }

    fn execute_effects_without_rebind(self: &Rc<Self>, effects: Vec<HostEffect>) {
        for effect in effects {
            if !matches!(
                effect,
                HostEffect::RebindHotKey(_)
                    | HostEffect::RebindClipboardHotKey(_)
                    | HostEffect::RebindTilingHotKey { .. }
            ) {
                self.execute_effects(vec![effect]);
            }
        }
    }

    pub(super) fn visibility_snapshot(&self) -> crate::webview::WindowsVisibilitySnapshot {
        let main_hwnd = self.main_hwnd();
        let main_visible = main_hwnd.is_some_and(|h| unsafe { IsWindowVisible(h).as_bool() });
        let floating_visible = self
            .floating_hwnd()
            .is_some_and(|h| unsafe { IsWindowVisible(h).as_bool() });
        crate::webview::WindowsVisibilitySnapshot {
            main_visible,
            main_exists: self.main_webview.borrow().is_some(),
            settings_visible: self.settings_window.is_visible(),
            settings_has_webview: self.settings_window.has_webview(),
            floating_visible,
            floating_has_webview: self.floating_webview.borrow().is_some(),
            agent_visible: self.agent_window.is_visible(),
            agent_has_webview: self.agent_window.has_webview(),
            agent_has_active_run: self.agent_window.has_active_run(),
        }
    }

    pub(super) fn arm_idle_timer(&self, delay_ms: u32) {
        if let Some(hwnd) = self.main_hwnd() {
            unsafe {
                let _ = KillTimer(Some(hwnd), IDLE_SUSPEND_TIMER_ID);
                let _ = SetTimer(Some(hwnd), IDLE_SUSPEND_TIMER_ID, delay_ms, None);
            }
        }
    }

    pub(super) fn cancel_idle_timer(&self) {
        if let Some(hwnd) = self.main_hwnd() {
            unsafe {
                let _ = KillTimer(Some(hwnd), IDLE_SUSPEND_TIMER_ID);
            }
        }
    }

    fn note_aux_window_hidden(&self) {
        if let Ok(mut core) = self.core.try_borrow_mut() {
            core.set_settings_window_visible(self.settings_window.is_visible());
        }
        let any_aux_wv = self.settings_window.has_webview()
            || self.floating_webview.borrow().is_some()
            || self.agent_window.has_webview();
        if let Some(delay_ms) = self
            .webview_idle
            .borrow_mut()
            .on_aux_window_hidden(any_aux_wv)
        {
            self.arm_idle_timer(delay_ms);
        }
    }

    pub(super) fn send_to_ui(&self, msg: HostToUi) {
        if matches!(msg, HostToUi::Toast { .. }) && self.settings_window.is_visible() {
            self.settings_window.send_to_ui(&msg);
        }
        if matches!(msg, HostToUi::FloatingPreviewUpdate { .. }) {
            let floating_visible = self
                .floating_hwnd()
                .is_some_and(|h| unsafe { IsWindowVisible(h).as_bool() });
            if floating_visible && let Some(wv) = self.floating_webview.borrow().as_ref() {
                let _ = wv.post_message(&msg);
            }
            return;
        }
        if self.webview_idle.borrow_mut().can_deliver_main_ipc()
            && let Some(wv) = self.main_webview.borrow().as_ref()
        {
            let _ = wv.post_message(&msg);
        }
    }

    pub(super) fn send_toast(&self, message: impl Into<String>, is_error: bool) {
        self.send_to_ui(HostToUi::Toast {
            message: message.into(),
            is_error,
        });
    }

    fn push_settings_snapshot(&self) {
        if self.settings_window.is_visible()
            && let Ok(core) = self.core.try_borrow()
        {
            let snap = core.settings_snapshot();
            self.settings_window
                .send_to_ui(&HostToUi::SettingsSnapshot(Box::new(snap)));
        }
    }

    fn open_agent_window(
        &self,
        select_session_id: Option<&str>,
        initial_prompt: Option<String>,
        draft_prompt: Option<String>,
        attached_files: Vec<String>,
    ) {
        self.hide_panel();
        let (dark_mode, is_zh, locale, registry, ws) = {
            let core = self.core.borrow();
            let derived_ws = core
                .scope_stack
                .last()
                .map(|s| s.path.clone())
                .or_else(|| {
                    attached_files
                        .first()
                        .and_then(|p| Path::new(p).parent())
                        .map(|p| p.to_string_lossy().into_owned())
                })
                .or_else(|| {
                    lumen::agent::policy::user_home_dir().map(|p| p.to_string_lossy().into_owned())
                })
                .unwrap_or_default();
            (
                core.effective_dark_mode(),
                core.is_zh(),
                core.locale().to_string(),
                core.preview_registry(),
                derived_ws,
            )
        };
        self.webview_idle.borrow_mut().on_aux_window_shown();
        self.agent_window
            .set_title(crate::i18n::t(&locale, "agent.window_title"));
        let shared_env = self.ensure_shared_webview_env();
        match self.agent_window.show(
            self.main_hwnd(),
            &self.user_data_dir,
            shared_env.as_ref(),
            registry,
            self.inbound_tx.clone(),
            WM_APP_WEB_MESSAGE,
            dark_mode,
        ) {
            Ok(()) => {
                {
                    let mut core = self.core.borrow_mut();
                    core.set_agent_backdrop_active(self.agent_window.backdrop_active());
                    core.pending_agent_session_id = select_session_id.map(str::to_owned);
                    core.pending_agent_draft_prompt = draft_prompt;
                    core.pending_agent_attached_files = if initial_prompt.is_none() {
                        attached_files.clone()
                    } else {
                        Vec::new()
                    };
                    // Cold windows consume the same handoff on AgentWindowReady.
                    if self.agent_window.is_ready() {
                        self.agent_window.send_to_ui(&core.take_agent_init_state());
                    }
                }
                if let Some(prompt) = initial_prompt
                    && !prompt.trim().is_empty()
                {
                    self.start_agent_workspace_run_with_files(
                        None,
                        None,
                        prompt,
                        Some(ws),
                        None,
                        attached_files,
                    );
                }
            }
            Err(err) => {
                let msg = if is_zh {
                    format!("打开 AI 窗口失败：{err}")
                } else {
                    format!("Failed to open AI window: {err}")
                };
                self.send_toast(msg, true);
            }
        }
    }

    fn start_agent_workspace_run_with_files(
        &self,
        request_id: Option<u64>,
        session_id: Option<String>,
        prompt: String,
        workspace_dir: Option<String>,
        active_skill: Option<String>,
        attached_files: Vec<String>,
    ) {
        let (rt_res, provider_opt, locale, approval_policy, thinking_level, web_search) = {
            let mut core = self.core.borrow_mut();
            (
                core.ensure_agent_runtime(),
                core.active_agent_provider(),
                core.locale().to_string(),
                crate::settings::parse_agent_approval_policy(&core.settings.agent_approval_policy),
                crate::settings::parse_agent_thinking_level(&core.settings.agent_thinking_level),
                core.resolved_web_search_config().into_agent_config(),
            )
        };
        let Some(provider) = provider_opt else {
            let err_json = serde_json::json!({
                "type": "error",
                "run_id": "",
                "code": "provider_unconfigured",
                "message": crate::i18n::t(&locale, "agent.configure_provider_hint"),
                "retryable": false,
                "suggested_action": "open_settings",
            })
            .to_string();
            self.agent_window.send_to_ui(&HostToUi::AgentEvent {
                request_id,
                event_json: err_json,
            });
            return;
        };
        let req = lumen::agent::types::RunRequest {
            session_id,
            prompt,
            mode: lumen::agent::types::AgentRunMode::WorkspaceAgent,
            approval_policy,
            thinking_level,
            workspace_dir: workspace_dir.map(PathBuf::from),
            provider,
            context: lumen::agent::types::ContextAttachment {
                selected_files: attached_files.into_iter().map(PathBuf::from).collect(),
                active_skill,
                ..Default::default()
            },
            max_steps: None,
            locale: Some(locale),
            web_search,
        };
        let tx = self.agent_tx.clone();
        let hwnd_raw = self.hwnd.get();
        match rt_res.and_then(|rt| {
            rt.start_run(req, move |ev| {
                if let Ok(event_json) = serde_json::to_string(&ev) {
                    let _ = tx.send(AgentUiMsg::ForwardEvent {
                        request_id,
                        event_json,
                    });
                    post_wakeup(hwnd_raw, WM_APP_AGENT_EVENT);
                }
            })
        }) {
            Ok(run_id) => {
                self.agent_window.mark_run_started(&run_id);
            }
            Err(err) => {
                let classified = lumen::agent::loop_engine::classify_agent_error(&err);
                let mut payload = serde_json::json!({
                    "type": "error",
                    "run_id": "",
                    "code": classified.code,
                    "message": err.to_string(),
                    "retryable": classified.retryable,
                    "suggested_action": classified.suggested_action,
                });
                if let Some(secs) = classified.retry_after_secs {
                    payload["retry_after_secs"] = serde_json::json!(secs);
                }
                if let Some(detail) = classified.technical_detail {
                    payload["technical_detail"] = serde_json::json!(detail);
                }
                let err_json = payload.to_string();
                self.agent_window.send_to_ui(&HostToUi::AgentEvent {
                    request_id,
                    event_json: err_json,
                });
            }
        }
    }

    fn open_settings_window(&self, tab: Option<&str>) {
        self.hide_panel();
        let (dark_mode, is_zh, locale, registry) = {
            let core = self.core.borrow();
            (
                core.effective_dark_mode(),
                core.is_zh(),
                core.locale().to_string(),
                core.preview_registry(),
            )
        };
        self.webview_idle.borrow_mut().on_aux_window_shown();
        self.settings_window
            .set_title(settings_window_title_for_locale(&locale));
        let shared_env = self.ensure_shared_webview_env();
        match self.settings_window.show_with_env(
            self.main_hwnd(),
            &self.user_data_dir,
            shared_env.as_ref(),
            registry,
            self.inbound_tx.clone(),
            WM_APP_WEB_MESSAGE,
            dark_mode,
            tab,
        ) {
            Ok(()) => {
                {
                    let mut core = self.core.borrow_mut();
                    core.set_settings_window_visible(true);
                    core.set_settings_backdrop_active(self.settings_window.is_backdrop_active());
                }
                let snap = self.core.borrow().settings_snapshot();
                self.settings_window
                    .send_to_ui(&HostToUi::SettingsSnapshot(Box::new(snap)));
                self.spawn_refresh_settings_probes();
            }
            Err(err) => {
                let msg = if is_zh {
                    format!("打开设置窗口失败：{err}")
                } else {
                    format!("Failed to open Settings: {err}")
                };
                self.send_toast(msg, true);
            }
        }
    }

    fn panel_device_key(&self, fallback: &str) -> String {
        if let Some(key) = self.display_keys.borrow().get(fallback) {
            return key.clone();
        }
        let key = monitor_device_key(fallback).unwrap_or_else(|| fallback.to_owned());
        self.display_keys
            .borrow_mut()
            .insert(fallback.to_owned(), key.clone());
        key
    }

    fn reposition_and_resize_main(&self) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        let (key, work, dpi) = cursor_monitor_info_and_dpi(Some(hwnd));
        self.restore_main_on_display(hwnd, &key, work, dpi);
    }

    fn restore_main_on_display(
        &self,
        hwnd: HWND,
        legacy_key: &str,
        work: (i32, i32, i32, i32),
        dpi: u32,
    ) {
        if self.repositioning_panel.get() {
            return;
        }
        let _guard = CellFlagGuard::enter(&self.repositioning_panel);
        let Ok(mut core) = self.core.try_borrow_mut() else {
            return;
        };
        let (x, y, w, h) = if core.settings().saved_panel_positions.is_empty() {
            compute_panel_window_rect(work, core.current_logical_size(), dpi)
        } else {
            core.restored_panel_rect(&self.panel_device_key(legacy_key), legacy_key, work, dpi)
        };
        drop(core);
        unsafe {
            let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        if let Some(wv) = self.main_webview.borrow().as_ref() {
            let _ = wv.sync_parent_geometry(hwnd);
        }
    }

    fn resize_main_only(&self) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        let logical = self.core.borrow().current_logical_size();
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let work = window_monitor_work_area(hwnd);
        let mut cur = RECT::default();
        let current_full_rect = unsafe { GetWindowRect(hwnd, &mut cur).is_ok() }.then_some((
            cur.left,
            cur.top,
            cur.right - cur.left,
            cur.bottom - cur.top,
        ));
        let current_anchor =
            current_full_rect.map(|(left, top, width, _)| (left, top, width.max(1)));
        let target = compute_resized_window_rect(work, current_anchor, logical, dpi);
        if let Some(current) = current_full_rect
            && !needs_window_resize(current, target)
        {
            return;
        }
        let (x, y, phys_w, phys_h) = target;
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                x,
                y,
                phys_w,
                phys_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn start_panel_drag(self: &Rc<Self>) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        {
            let _drag_guard = CellFlagGuard::enter(&self.dragging_panel);
            unsafe {
                let _ = ReleaseCapture();
                let _ = SendMessageW(
                    hwnd,
                    WM_NCLBUTTONDOWN,
                    Some(WPARAM(HTCAPTION as usize)),
                    Some(LPARAM(0)),
                );
            }
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect).is_ok() } {
            let center = POINT {
                x: (rect.left + rect.right) / 2,
                y: (rect.top + rect.bottom) / 2,
            };
            let (monitor_key, work, dpi) = point_monitor_info_and_dpi(center, Some(hwnd));
            let effects = self.core.borrow_mut().save_panel_position_anchor(
                &self.panel_device_key(&monitor_key),
                (rect.left, rect.top, rect.right - rect.left),
                work,
                dpi,
            );
            self.execute_effects(effects);
        }
    }

    fn reset_panel_position(self: &Rc<Self>) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        let (monitor_key, work, dpi) = window_monitor_info_and_dpi(hwnd);
        let effects = self
            .core
            .borrow_mut()
            .clear_panel_position(&self.panel_device_key(&monitor_key));
        let logical = self.core.borrow().current_logical_size();
        let (x, y, w, h) = compute_panel_window_rect(work, logical, dpi);
        {
            let _reposition_guard = CellFlagGuard::enter(&self.repositioning_panel);
            unsafe {
                let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        if let Some(wv) = self.main_webview.borrow().as_ref() {
            let _ = wv.resize(w, h);
        }
        self.execute_effects(effects);
    }

    fn start_file_drag(self: &Rc<Self>, path: &Path) {
        self.start_files_drag(&[path.to_path_buf()]);
    }

    fn start_files_drag(self: &Rc<Self>, paths: &[PathBuf]) {
        let clean_paths = match crate::drag_drop::validate_draggable_local_files(paths) {
            Ok(p) => p,
            Err(err) => {
                self.send_toast(err.to_string(), true);
                return;
            }
        };
        let drag_result = {
            let _drag_guard = CellFlagGuard::enter(&self.dragging_file);
            crate::drag_drop::start_native_files_drag(&clean_paths)
        };
        match drag_result {
            Ok(true) => self.hide_panel(),
            Ok(false) => {}
            Err(err) => self.send_toast(err.to_string(), true),
        }
    }

    fn is_main_or_floating_family(&self, candidate: HWND) -> bool {
        if candidate.0.is_null() {
            return false;
        }
        let root = unsafe { GetAncestor(candidate, GA_ROOT) };
        let target = if root.0.is_null() { candidate } else { root };
        for own in [self.main_hwnd(), self.floating_hwnd()]
            .into_iter()
            .flatten()
        {
            if candidate == own || target == own || unsafe { IsChild(own, candidate).as_bool() } {
                return true;
            }
        }
        false
    }

    fn is_own_window(&self, hwnd: HWND) -> bool {
        !hwnd.0.is_null()
            && (Some(hwnd) == self.main_hwnd()
                || Some(hwnd) == self.floating_hwnd()
                || Some(hwnd) == self.settings_window.hwnd()
                || Some(hwnd) == self.agent_window.hwnd())
    }

    fn is_usable_external_root(&self, root: HWND, check_toolwindow: bool) -> bool {
        if root.0.is_null()
            || self.is_own_window(root)
            || !unsafe { IsWindow(Some(root)).as_bool() }
            || !unsafe { IsWindowVisible(root).as_bool() }
            || unsafe { IsIconic(root).as_bool() }
        {
            return false;
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(root, Some(&mut pid));
        }
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        let class_name = hwnd_class_name(root);
        if super::is_ignored_shell_window_class(&class_name) {
            return false;
        }
        if check_toolwindow && class_name != "#32770" {
            let ex_style = unsafe { GetWindowLongW(root, GWL_EXSTYLE) } as u32;
            if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
                return false;
            }
        }
        true
    }

    fn resolve_target_foreground_hwnd(&self) -> isize {
        let fg = unsafe { GetForegroundWindow() };
        if !fg.0.is_null() {
            let root = unsafe { GetAncestor(fg, GA_ROOT) };
            let target = if root.0.is_null() { fg } else { root };
            if self.is_usable_external_root(target, false) {
                LAST_EXTERNAL_HWND.store(target.0 as isize, Ordering::Release);
                return target.0 as isize;
            }
        }

        let tracked_raw = LAST_EXTERNAL_HWND.load(Ordering::Acquire);
        if tracked_raw != 0 {
            let tracked = HWND(tracked_raw as *mut core::ffi::c_void);
            let root = unsafe { GetAncestor(tracked, GA_ROOT) };
            let target = if root.0.is_null() { tracked } else { root };
            if self.is_usable_external_root(target, false) {
                return target.0 as isize;
            }
        }

        let mut cur = match unsafe { GetTopWindow(None) } {
            Ok(hwnd) => hwnd,
            Err(_) => return 0,
        };
        for _ in 0..64 {
            if cur.0.is_null() {
                break;
            }
            if self.is_usable_external_root(cur, true) {
                return cur.0 as isize;
            }
            cur = match unsafe { GetWindow(cur, GW_HWNDNEXT) } {
                Ok(next) => next,
                Err(_) => break,
            };
        }
        0
    }

    fn show_panel(self: &Rc<Self>) {
        self.show_panel_with_t0(Instant::now());
    }

    fn show_panel_with_t0(self: &Rc<Self>, t0: Instant) {
        quicklook::cancel_probe();
        let _ = self.pending_fayt.borrow_mut().take();
        if self.main_hwnd().is_none() {
            return;
        }
        let main_exists = self.main_webview.borrow().is_some();
        if !main_exists {
            let mode = self.webview_idle.borrow().classify_wake_start(false);
            let action = self
                .webview_idle
                .borrow_mut()
                .on_wake_requested(false, crate::webview::WakeTriggerKind::Search);
            match action {
                crate::webview::WakeInitAction::PromoteInFlight { .. } => {
                    if self.pending_wake_id.get().is_none() {
                        let wake_id = self.core.borrow_mut().wake_telemetry_mut().begin_wake(
                            mode,
                            crate::webview::WakeTriggerKind::Search,
                            t0,
                        );
                        self.pending_wake_id.set(Some(wake_id));
                    }
                    return;
                }
                crate::webview::WakeInitAction::CancelPendingShow => {
                    if let Some(wake_id) = self.pending_wake_id.take() {
                        self.core
                            .borrow_mut()
                            .wake_telemetry_mut()
                            .cancel_pending(Some(wake_id));
                    }
                    return;
                }
                crate::webview::WakeInitAction::StartForegroundAsync {
                    generation,
                    cancel_prewarm_timer,
                } => {
                    if cancel_prewarm_timer {
                        self.cancel_prewarm_timer();
                    }
                    let wake_id = self.core.borrow_mut().wake_telemetry_mut().begin_wake(
                        crate::webview::WakeStartMode::Cold,
                        crate::webview::WakeTriggerKind::Search,
                        t0,
                    );
                    self.pending_wake_id.set(Some(wake_id));
                    self.start_async_main_webview_init(generation);
                    return;
                }
                crate::webview::WakeInitAction::AlreadyReady => {}
            }
        }
        self.show_panel_ready(None, Some(t0));
    }

    fn show_panel_ready(self: &Rc<Self>, existing_wake_id: Option<u64>, t0_opt: Option<Instant>) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        // Fast (<1ms) foreground HWND snapshot only — zero synchronous UIA/COM/dialog probing before ShowWindow.
        let prev_isize = self.resolve_target_foreground_hwnd();

        let main_exists = self.main_webview.borrow().is_some();
        let wake_mode = self.webview_idle.borrow().classify_wake_start(main_exists);
        let wake = self.webview_idle.borrow_mut().on_main_shown();
        if wake.cancel_idle_timer {
            self.cancel_idle_timer();
        }
        self.cancel_prewarm_timer();
        if let Some(watcher) = self.low_memory_watcher.borrow_mut().as_mut() {
            watcher.rearm_if_normal();
        }
        if let Err(err) = self.ensure_main_webview() {
            let _ = self.webview_idle.borrow_mut().on_main_hidden();
            if let Some(wake_id) = existing_wake_id {
                self.core
                    .borrow_mut()
                    .wake_telemetry_mut()
                    .cancel_pending(Some(wake_id));
            }
            let is_zh = self.core.borrow().is_zh();
            show_fatal_error_dialog(Some(hwnd), is_zh, &err);
            return;
        }
        if wake.resume_main
            && let Some(wv) = self.main_webview.borrow().as_ref()
        {
            let _ = wv.resume();
        }
        let wake_id = existing_wake_id.unwrap_or_else(|| {
            let t0 = t0_opt.unwrap_or_else(Instant::now);
            self.core.borrow_mut().wake_telemetry_mut().begin_wake(
                wake_mode,
                crate::webview::WakeTriggerKind::Search,
                t0,
            )
        });
        let dom_ready = self.webview_idle.borrow().is_main_dom_ready();
        let (show_generation, selection_enabled, tracker_handle, recent_files_engine, effects) = {
            let mut core = self.core.borrow_mut();
            if dom_ready {
                core.set_pending_wake_id(Some(wake_id));
            } else {
                self.pending_wake_id.set(Some(wake_id));
            }
            let (show_gen, effects) = core.prepare_for_instant_show(prev_isize, None);
            let recent_files_engine = core
                .recent_files_pending_in_show()
                .then(|| core.engine().clone());
            (
                show_gen,
                core.settings().selection_enabled,
                core.clipboard_tracker_handle(),
                recent_files_engine,
                effects,
            )
        };
        // `reposition_and_resize_main()` already sizes the window + WebView2 to the updated
        // `current_logical_size()`, so skip any redundant `ResizePanel` before `ShowWindow`.
        self.reposition_and_resize_main();
        let effects: Vec<HostEffect> = effects
            .into_iter()
            .filter(|e| !matches!(e, HostEffect::ResizePanel))
            .collect();
        self.execute_effects(effects);
        self.core
            .borrow_mut()
            .wake_telemetry_mut()
            .record_host_state_sent(wake_id, Instant::now());
        if let Some(wv) = self.main_webview.borrow().as_ref() {
            let _ = wv.set_visible(true);
        }
        self.last_shown_at.set(Some(Instant::now()));
        let used_fg_fallback = {
            let _fg_guard = CellFlagGuard::enter(&self.acquiring_foreground);
            acquire_launcher_foreground(hwnd)
        };
        self.core
            .borrow_mut()
            .wake_telemetry_mut()
            .record_hwnd_visible(wake_id, Instant::now());
        if let Some(wv) = self.main_webview.borrow().as_ref() {
            let _ = wv.focus();
            if wake.restore_normal_memory {
                // Restore normal WebView2 memory target after ShowWindow so the visible frame paints first.
                let _ = wv.set_normal_memory_target();
            }
        }
        self.send_to_ui(HostToUi::FocusSearchInput);
        if wake.resume_main || !dom_ready || used_fg_fallback {
            self.arm_focus_retry_timer();
        }

        // Offload foreground selection, Explorer selected files, and Quick Switch file-dialog probing
        // to the single serial background worker thread (fast single-pass, zero sleep, monotonic generation).
        self.schedule_show_probe(ShowProbeJob::PassiveShow {
            generation: show_generation,
            foreground_hwnd: prev_isize,
            selection_enabled,
            tracker: tracker_handle,
            recent_files_engine,
        });

        if self.core.borrow().settings().bookmarks_enabled
            && self
                .last_bookmarks_refresh
                .get()
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
        {
            self.spawn_bookmarks_refresh();
        }
        if self.core.borrow().currency_needs_auto_refresh() {
            self.spawn_currency_refresh(false);
        }
    }

    fn hide_panel(&self) {
        self.cancel_focus_retry_timer();
        quicklook::clear_fayt_burst();
        let _ = self.pending_fayt.borrow_mut().take();
        self.last_shown_at.set(None);
        let was_visible = self
            .main_hwnd()
            .is_some_and(|h| unsafe { IsWindowVisible(h).as_bool() });
        if let Some(wake_id) = self.pending_wake_id.take() {
            self.core
                .borrow_mut()
                .wake_telemetry_mut()
                .cancel_pending(Some(wake_id));
        }
        self.cancel_active_quick_agent_run();
        let state_msg = self.core.try_borrow_mut().ok().map(|mut core| {
            core.set_pending_wake_id(None);
            core.dismiss_transient_state();
            core.state_update_message()
        });
        self.hide_floating_preview(false);
        if was_visible && let Some(msg) = state_msg {
            self.send_to_ui(msg);
        }
        let hide_plan = self.webview_idle.borrow_mut().on_main_hidden();
        if let Some(wv) = self.main_webview.borrow().as_ref() {
            if was_visible {
                let _ = wv.set_visible(false);
            }
            if hide_plan.set_low_memory {
                let _ = wv.set_low_memory_target();
            }
        }
        if let Some(watcher) = self.low_memory_watcher.borrow_mut().as_mut() {
            watcher.rearm_if_normal();
        }
        if let Some(hwnd) = self.main_hwnd() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            if let Some(delay_ms) = hide_plan.arm_idle_timer_ms {
                self.arm_idle_timer(delay_ms);
            }
        }
    }

    fn toggle_panel_with_t0(self: &Rc<Self>, t0: Instant) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        if unsafe { IsWindowVisible(hwnd).as_bool() } {
            self.hide_panel();
        } else {
            self.show_panel_with_t0(t0);
        }
    }

    fn toggle_clipboard_panel_with_t0(self: &Rc<Self>, t0: Instant) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
        if visible && self.core.borrow().is_clipboard_panel_mode() {
            self.hide_panel();
            return;
        }
        self.show_clipboard_panel_with_t0(visible, t0);
    }

    fn show_clipboard_panel_with_t0(self: &Rc<Self>, already_visible: bool, t0: Instant) {
        let _ = self.pending_fayt.borrow_mut().take();
        if self.main_hwnd().is_none() {
            return;
        }
        let main_exists = self.main_webview.borrow().is_some();
        if !main_exists {
            let mode = self.webview_idle.borrow().classify_wake_start(false);
            let action = self
                .webview_idle
                .borrow_mut()
                .on_wake_requested(false, crate::webview::WakeTriggerKind::Clipboard);
            match action {
                crate::webview::WakeInitAction::PromoteInFlight { .. } => {
                    if self.pending_wake_id.get().is_none() {
                        let wake_id = self.core.borrow_mut().wake_telemetry_mut().begin_wake(
                            mode,
                            crate::webview::WakeTriggerKind::Clipboard,
                            t0,
                        );
                        self.pending_wake_id.set(Some(wake_id));
                    }
                    return;
                }
                crate::webview::WakeInitAction::CancelPendingShow => {
                    if let Some(wake_id) = self.pending_wake_id.take() {
                        self.core
                            .borrow_mut()
                            .wake_telemetry_mut()
                            .cancel_pending(Some(wake_id));
                    }
                    return;
                }
                crate::webview::WakeInitAction::StartForegroundAsync {
                    generation,
                    cancel_prewarm_timer,
                } => {
                    if cancel_prewarm_timer {
                        self.cancel_prewarm_timer();
                    }
                    let wake_id = self.core.borrow_mut().wake_telemetry_mut().begin_wake(
                        crate::webview::WakeStartMode::Cold,
                        crate::webview::WakeTriggerKind::Clipboard,
                        t0,
                    );
                    self.pending_wake_id.set(Some(wake_id));
                    self.start_async_main_webview_init(generation);
                    return;
                }
                crate::webview::WakeInitAction::AlreadyReady => {}
            }
        }
        self.show_clipboard_panel_ready(already_visible, None, Some(t0));
    }

    fn show_clipboard_panel_ready(
        self: &Rc<Self>,
        already_visible: bool,
        existing_wake_id: Option<u64>,
        t0_opt: Option<Instant>,
    ) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        let prev_isize = if already_visible {
            0
        } else {
            self.resolve_target_foreground_hwnd()
        };

        let main_exists = self.main_webview.borrow().is_some();
        let wake_mode = self.webview_idle.borrow().classify_wake_start(main_exists);
        let wake = self.webview_idle.borrow_mut().on_main_shown();
        if wake.cancel_idle_timer {
            self.cancel_idle_timer();
        }
        self.cancel_prewarm_timer();
        if let Some(watcher) = self.low_memory_watcher.borrow_mut().as_mut() {
            watcher.rearm_if_normal();
        }
        if let Err(err) = self.ensure_main_webview() {
            let _ = self.webview_idle.borrow_mut().on_main_hidden();
            if let Some(wake_id) = existing_wake_id {
                self.core
                    .borrow_mut()
                    .wake_telemetry_mut()
                    .cancel_pending(Some(wake_id));
            }
            let is_zh = self.core.borrow().is_zh();
            show_fatal_error_dialog(Some(hwnd), is_zh, &err);
            return;
        }
        if wake.resume_main
            && let Some(wv) = self.main_webview.borrow().as_ref()
        {
            let _ = wv.resume();
        }
        if already_visible {
            self.cancel_active_quick_agent_run();
            self.hide_floating_preview(false);
        }
        let wake_id = existing_wake_id.unwrap_or_else(|| {
            let t0 = t0_opt.unwrap_or_else(Instant::now);
            self.core.borrow_mut().wake_telemetry_mut().begin_wake(
                wake_mode,
                crate::webview::WakeTriggerKind::Clipboard,
                t0,
            )
        });
        let dom_ready = self.webview_idle.borrow().is_main_dom_ready();
        let effects = {
            let mut core = self.core.borrow_mut();
            if dom_ready {
                core.set_pending_wake_id(Some(wake_id));
            } else {
                self.pending_wake_id.set(Some(wake_id));
            }
            let target_hwnd = if already_visible && core.last_foreground_hwnd != 0 {
                core.last_foreground_hwnd
            } else {
                prev_isize
            };
            let (_show_gen, effects) = core.prepare_for_clipboard_show(target_hwnd);
            effects
        };
        self.reposition_and_resize_main();
        let effects: Vec<HostEffect> = effects
            .into_iter()
            .filter(|e| !matches!(e, HostEffect::ResizePanel))
            .collect();
        self.execute_effects(effects);
        self.core
            .borrow_mut()
            .wake_telemetry_mut()
            .record_host_state_sent(wake_id, Instant::now());
        if let Some(wv) = self.main_webview.borrow().as_ref() {
            let _ = wv.set_visible(true);
        }
        self.last_shown_at.set(Some(Instant::now()));
        let used_fg_fallback = {
            let _fg_guard = CellFlagGuard::enter(&self.acquiring_foreground);
            acquire_launcher_foreground(hwnd)
        };
        self.core
            .borrow_mut()
            .wake_telemetry_mut()
            .record_hwnd_visible(wake_id, Instant::now());
        if let Some(wv) = self.main_webview.borrow().as_ref() {
            let _ = wv.focus();
            if wake.restore_normal_memory {
                let _ = wv.set_normal_memory_target();
            }
        }
        self.send_to_ui(HostToUi::FocusSearchInput);
        if wake.resume_main || !dom_ready || used_fg_fallback {
            self.arm_focus_retry_timer();
        }
    }

    fn schedule_clipboard_update(&self, hwnd: HWND) {
        let seq = unsafe { GetClipboardSequenceNumber() };
        if last_internal_clipboard_seq() == Some(seq) {
            self.clipboard_coalescer.borrow_mut().mark_ignored(seq);
            if let Ok(mut core) = self.core.try_borrow_mut() {
                core.mark_clipboard_self_write(seq, false);
            }
            return;
        }
        let Ok((clipboard_enabled, selection_enabled)) = self.core.try_borrow().map(|core| {
            (
                core.settings().clipboard_enabled,
                core.settings().selection_enabled,
            )
        }) else {
            return;
        };
        if !clipboard_enabled && !selection_enabled {
            return;
        }
        if !self.clipboard_coalescer.borrow_mut().on_update(seq) {
            return;
        }
        // Debounce background clipboard inspection so remote-desktop bridges (`rdpclip.exe`)
        // can complete clipboard synchronization at t=0ms without lock contention.
        unsafe {
            let _ = KillTimer(Some(hwnd), CLIPBOARD_DEBOUNCE_TIMER_ID);
            let _ = SetTimer(
                Some(hwnd),
                CLIPBOARD_DEBOUNCE_TIMER_ID,
                CLIPBOARD_DEBOUNCE_MS,
                None,
            );
        }
    }

    fn handle_clipboard_update(&self) {
        let seq = unsafe { GetClipboardSequenceNumber() };
        if last_internal_clipboard_seq() == Some(seq) {
            self.clipboard_coalescer.borrow_mut().mark_ignored(seq);
            if let Ok(mut core) = self.core.try_borrow_mut() {
                core.mark_clipboard_self_write(seq, false);
            }
            return;
        }
        let Some(seq) = self.clipboard_coalescer.borrow_mut().take_ready(seq) else {
            return;
        };
        let Ok((clipboard_enabled, selection_enabled, clipboard_ignored_apps)) =
            self.core.try_borrow().map(|core| {
                (
                    core.settings().clipboard_enabled,
                    core.settings().selection_enabled,
                    core.settings().clipboard_ignored_apps.clone(),
                )
            })
        else {
            return;
        };
        if !clipboard_enabled && !selection_enabled {
            return;
        }
        let capture = capture_clipboard_for_background_update(
            clipboard_enabled,
            selection_enabled,
            &clipboard_ignored_apps,
        );
        let has_payload = capture.payload.is_some();
        let (source_app, source_app_path) = if has_payload {
            foreground_app_info()
        } else {
            (None, None)
        };
        let Ok(mut core) = self.core.try_borrow_mut() else {
            return;
        };
        let outcome = match capture.payload {
            Some(CapturedClipboardPayload::Text(text)) => core
                .record_system_clipboard_change_with_source_path(
                    seq,
                    capture.sensitive,
                    Some(text),
                    source_app,
                    source_app_path,
                ),
            Some(CapturedClipboardPayload::Image {
                png_bytes,
                thumbnail_data_uri,
            }) => core.record_system_clipboard_image_with_source_path(
                seq,
                capture.sensitive,
                png_bytes,
                thumbnail_data_uri,
                source_app,
                source_app_path,
            ),
            Some(CapturedClipboardPayload::Files(paths)) => core
                .record_system_clipboard_files_with_source_path(
                    seq,
                    capture.sensitive,
                    paths,
                    source_app,
                    source_app_path,
                ),
            None => {
                core.record_system_clipboard_change_with_outcome(seq, capture.sensitive, None, None)
            }
        };
        let bg_effects = core.plan_clipboard_capture_effects(&outcome, capture.sensitive);
        let next_expiry = core.next_clipboard_expiry_ms();
        drop(core);
        self.arm_clipboard_expiry_timer(next_expiry);
        for effect in bg_effects {
            match effect {
                HostEffect::RunBackgroundClipboardOcr {
                    clip_id,
                    image_path,
                } => self.enqueue_background_clipboard_ocr(clip_id, image_path),
                HostEffect::IndexClipboardTexts { vectors_db, items } => {
                    let engine = self.core.borrow().engine().clone();
                    let _ = std::thread::Builder::new()
                        .name("lumen-win-clip-embed-text".to_string())
                        .spawn(move || {
                            let _ =
                                engine.index_clipboard_texts_background(&vectors_db, &items, 16);
                        });
                }
                HostEffect::IndexClipboardImages { vectors_db, items } => {
                    let engine = self.core.borrow().engine().clone();
                    let _ = std::thread::Builder::new()
                        .name("lumen-win-clip-embed-img".to_string())
                        .spawn(move || {
                            let _ =
                                engine.index_clipboard_images_background(&vectors_db, &items, 4);
                        });
                }
                _ => {}
            }
        }
        if clipboard_enabled
            && !capture.sensitive
            && !capture.skipped_for_remote_bridge
            && has_payload
            && let Some(item) = outcome.item()
        {
            self.emit_clipboard_feedback(
                crate::feedback_hud::ClipboardFeedbackAction::Copied,
                &item.id,
            );
        }
        if clipboard_enabled
            && !capture.skipped_for_remote_bridge
            && !matches!(
                outcome,
                crate::clipboard::ClipboardRecordOutcome::AlreadyTop(_)
            )
        {
            self.push_settings_snapshot();
        }
    }

    fn sync_quicklook_hook(&self, enabled: bool) {
        let (ql_enabled, fayt_enabled) = {
            let core = self.core.borrow();
            let s = core.settings();
            (s.explorer_quicklook_enabled, s.explorer_fayt_enabled)
        };
        let should_install = enabled && (ql_enabled || fayt_enabled);
        crate::quicklook::set_hook_features(ql_enabled, fayt_enabled, WM_APP_EXPLORER_FAYT);
        if should_install {
            if self.quicklook_hook.borrow().is_installed() {
                return;
            }
            let target_raw = self.hwnd.get();
            if target_raw == 0 {
                return;
            }
            if let Err(err) = self
                .quicklook_hook
                .borrow_mut()
                .install(target_raw, WM_APP_QUICKLOOK_TRIGGER)
            {
                let is_zh = self.core.borrow().is_zh();
                let msg = if is_zh {
                    format!("启用资源管理器快捷监听失败：{err}")
                } else {
                    format!("Failed to enable Explorer keyboard hook: {err}")
                };
                if self.main_webview.borrow().is_some() {
                    self.send_toast(msg, true);
                }
            } else {
                crate::quicklook::set_hook_features(ql_enabled, fayt_enabled, WM_APP_EXPLORER_FAYT);
                crate::quicklook::set_quicklook_nav_message(WM_APP_QUICKLOOK_NAV);
            }
        } else {
            self.quicklook_hook.borrow_mut().uninstall();
        }
    }

    fn show_fayt_panel_ready(
        self: &Rc<Self>,
        existing_wake_id: Option<u64>,
        t0_opt: Option<Instant>,
        pending: PendingFaytWake,
    ) {
        let Some(hwnd) = self.main_hwnd() else {
            return;
        };
        let main_exists = self.main_webview.borrow().is_some();
        let wake_mode = self.webview_idle.borrow().classify_wake_start(main_exists);
        let wake = self.webview_idle.borrow_mut().on_main_shown();
        if wake.cancel_idle_timer {
            self.cancel_idle_timer();
        }
        self.cancel_prewarm_timer();
        if let Some(watcher) = self.low_memory_watcher.borrow_mut().as_mut() {
            watcher.rearm_if_normal();
        }
        if let Err(err) = self.ensure_main_webview() {
            let _ = self.webview_idle.borrow_mut().on_main_hidden();
            if let Some(wake_id) = existing_wake_id {
                self.core
                    .borrow_mut()
                    .wake_telemetry_mut()
                    .cancel_pending(Some(wake_id));
            }
            let is_zh = self.core.borrow().is_zh();
            show_fatal_error_dialog(Some(hwnd), is_zh, &err);
            return;
        }
        if wake.resume_main
            && let Some(wv) = self.main_webview.borrow().as_ref()
        {
            let _ = wv.resume();
        }
        let wake_id = existing_wake_id.unwrap_or_else(|| {
            let t0 = t0_opt.unwrap_or_else(Instant::now);
            self.core.borrow_mut().wake_telemetry_mut().begin_wake(
                wake_mode,
                crate::webview::WakeTriggerKind::Search,
                t0,
            )
        });
        let dom_ready = self.webview_idle.borrow().is_main_dom_ready();
        let effects = {
            let mut core = self.core.borrow_mut();
            if dom_ready {
                core.set_pending_wake_id(Some(wake_id));
            } else {
                self.pending_wake_id.set(Some(wake_id));
            }
            core.activate_explorer_fayt(
                pending.fg_hwnd,
                pending.tab_hwnd,
                pending.folder,
                pending.text,
            )
        };
        self.reposition_and_resize_main();
        let effects: Vec<HostEffect> = effects
            .into_iter()
            .filter(|e| !matches!(e, HostEffect::ResizePanel))
            .collect();
        self.execute_effects(effects);
        self.core
            .borrow_mut()
            .wake_telemetry_mut()
            .record_host_state_sent(wake_id, Instant::now());
        if let Some(wv) = self.main_webview.borrow().as_ref() {
            let _ = wv.set_visible(true);
        }
        self.last_shown_at.set(Some(Instant::now()));
        let used_fg_fallback = {
            let _fg_guard = CellFlagGuard::enter(&self.acquiring_foreground);
            acquire_launcher_foreground(hwnd)
        };
        self.core
            .borrow_mut()
            .wake_telemetry_mut()
            .record_hwnd_visible(wake_id, Instant::now());
        if let Some(wv) = self.main_webview.borrow().as_ref() {
            let _ = wv.focus();
            if wake.restore_normal_memory {
                let _ = wv.set_normal_memory_target();
            }
        }
        self.send_to_ui(HostToUi::FocusSearchInput);
        if wake.resume_main || !dom_ready || used_fg_fallback {
            self.arm_focus_retry_timer();
        }
    }

    fn handle_explorer_fayt_trigger(self: &Rc<Self>, fg_hwnd: isize, tab_hwnd: isize) {
        let burst = crate::quicklook::take_fayt_burst(fg_hwnd, tab_hwnd);
        if burst.is_empty() {
            return;
        }
        // 1. If a cold async WebView2 wake is already in flight for this Explorer tab,
        // append burst characters directly to the pending FAYT payload without re-calling
        // `on_wake_requested` (which would toggle-cancel the pending wake).
        {
            let mut pending_slot = self.pending_fayt.borrow_mut();
            if let Some(pending) = pending_slot.as_mut()
                && pending.fg_hwnd == fg_hwnd
                && pending.tab_hwnd == tab_hwnd
            {
                if pending.text.chars().count() < 64 {
                    pending.text.push_str(&burst);
                }
                return;
            }
        }

        let main_hwnd = self.main_hwnd();
        let panel_visible = main_hwnd.is_some_and(|h| unsafe { IsWindowVisible(h).as_bool() });
        let within_handoff_window = self
            .last_shown_at
            .get()
            .is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
        let already_same_origin = panel_visible
            && within_handoff_window
            && self
                .core
                .borrow()
                .explorer_fayt_origin
                .as_ref()
                .is_some_and(|origin| origin.hwnd == fg_hwnd && origin.tab_hwnd == tab_hwnd);
        if already_same_origin {
            let effects = self.core.borrow_mut().append_explorer_fayt_burst(&burst);
            self.execute_effects(effects);
            if let Some(hwnd) = main_hwnd
                && unsafe { GetForegroundWindow() } != hwnd
            {
                let _fg_guard = CellFlagGuard::enter(&self.acquiring_foreground);
                let _ = acquire_launcher_foreground(hwnd);
                if let Some(wv) = self.main_webview.borrow().as_ref() {
                    let _ = wv.focus();
                }
                self.send_to_ui(HostToUi::FocusSearchInput);
            }
            return;
        }

        let Some(_hwnd) = main_hwnd else {
            return;
        };
        let t0 = Instant::now();
        let folder = crate::explorer_fayt::resolve_explorer_tab_folder(fg_hwnd, tab_hwnd);
        let pending = PendingFaytWake {
            fg_hwnd,
            tab_hwnd,
            folder,
            text: burst,
        };
        let main_exists = self.main_webview.borrow().is_some();
        if !main_exists {
            let mode = self.webview_idle.borrow().classify_wake_start(false);
            let action = self
                .webview_idle
                .borrow_mut()
                .on_wake_requested(false, crate::webview::WakeTriggerKind::Search);
            match action {
                crate::webview::WakeInitAction::PromoteInFlight { .. } => {
                    *self.pending_fayt.borrow_mut() = Some(pending);
                    if self.pending_wake_id.get().is_none() {
                        let wake_id = self.core.borrow_mut().wake_telemetry_mut().begin_wake(
                            mode,
                            crate::webview::WakeTriggerKind::Search,
                            t0,
                        );
                        self.pending_wake_id.set(Some(wake_id));
                    }
                    return;
                }
                crate::webview::WakeInitAction::CancelPendingShow => {
                    // Another non-FAYT wake was already in flight; stage FAYT and do not cancel.
                    *self.pending_fayt.borrow_mut() = Some(pending);
                    return;
                }
                crate::webview::WakeInitAction::StartForegroundAsync {
                    generation,
                    cancel_prewarm_timer,
                } => {
                    *self.pending_fayt.borrow_mut() = Some(pending);
                    if cancel_prewarm_timer {
                        self.cancel_prewarm_timer();
                    }
                    let wake_id = self.core.borrow_mut().wake_telemetry_mut().begin_wake(
                        crate::webview::WakeStartMode::Cold,
                        crate::webview::WakeTriggerKind::Search,
                        t0,
                    );
                    self.pending_wake_id.set(Some(wake_id));
                    self.start_async_main_webview_init(generation);
                    return;
                }
                crate::webview::WakeInitAction::AlreadyReady => {}
            }
        }
        self.show_fayt_panel_ready(None, Some(t0), pending);
    }

    fn spawn_fayt_folder_walk(&self, generation: u64, folder: PathBuf, cancel: Arc<AtomicBool>) {
        let tx = self.aux_tx.clone();
        let hwnd_raw = self.hwnd.get();
        let stop = Arc::clone(&self.shutdown_flag);
        let _ = std::thread::Builder::new()
            .name("lumen-win-fayt-walk".to_string())
            .spawn(move || {
                if stop.load(Ordering::Acquire) || cancel.load(Ordering::Acquire) {
                    return;
                }
                let result = crate::explorer_fayt::walk_unindexed_folder(
                    &folder,
                    &cancel,
                    crate::explorer_fayt::FAYT_WALK_MAX_DEPTH,
                    crate::explorer_fayt::FAYT_WALK_MAX_ENTRIES,
                    Duration::from_millis(crate::explorer_fayt::FAYT_WALK_TIME_BUDGET_MS),
                );
                if !stop.load(Ordering::Acquire) && !cancel.load(Ordering::Acquire) {
                    let _ = tx.send(AuxHostEvent::FaytWalkCompleted { generation, result });
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                }
            });
    }

    fn spawn_locate_in_explorer(
        &self,
        origin: crate::explorer_fayt::ExplorerFaytOrigin,
        path: String,
    ) {
        let tx = self.aux_tx.clone();
        let hwnd_raw = self.hwnd.get();
        let _ = std::thread::Builder::new()
            .name("lumen-win-fayt-locate".to_string())
            .spawn(move || {
                let target = PathBuf::from(&path);
                let handled = crate::explorer_fayt::locate_in_explorer_origin(&origin, &target)
                    .unwrap_or(false);
                if !handled {
                    let fallback_action = if target.is_dir() { "open" } else { "reveal" };
                    if let Err(err) = perform_deferred_shell_action(fallback_action, &path) {
                        let _ = tx.send(AuxHostEvent::ActionError(err.to_string()));
                        post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                    }
                }
            });
    }

    fn show_floating_preview(self: &Rc<Self>, state: PreviewUiState) {
        struct ResetShowing<'a>(&'a Cell<bool>);
        impl Drop for ResetShowing<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        self.floating_showing.set(true);
        let _reset_showing = ResetShowing(&self.floating_showing);

        let (is_zh, from_explorer) = {
            let core = self.core.borrow();
            (core.is_zh(), core.floating_preview_from_explorer())
        };
        if !from_explorer {
            self.floating_owner.set(None);
        }
        let Some(floating_hwnd) = self.ensure_floating_window() else {
            crate::quicklook::set_quicklook_floating_preview_state_with_owner(0, 0, false);
            let msg = if is_zh {
                "无法打开悬浮预览窗口"
            } else {
                "Failed to open floating preview window"
            };
            self.send_toast(msg, true);
            return;
        };
        let owner_for_hook = if from_explorer {
            self.floating_owner.get().map_or(0, |owner| owner.hwnd)
        } else {
            0
        };
        crate::quicklook::set_quicklook_floating_preview_state_with_owner(
            floating_hwnd.0 as isize,
            owner_for_hook,
            from_explorer,
        );
        let title = if is_zh {
            FLOATING_WINDOW_TITLE_ZH
        } else {
            FLOATING_WINDOW_TITLE
        };
        unsafe {
            let _ = SetWindowTextW(floating_hwnd, title);
        }

        let owner_hwnd = if from_explorer {
            let raw = self.floating_owner.get().map_or(0, |owner| owner.hwnd);
            (raw != 0)
                .then_some(HWND(raw as *mut core::ffi::c_void))
                .filter(|h| unsafe { IsWindow(Some(*h)).as_bool() })
        } else {
            None
        };
        let anchor = owner_hwnd
            .or_else(|| self.main_hwnd())
            .unwrap_or(floating_hwnd);
        let (_, work, dpi) = window_monitor_info_and_dpi(anchor);
        let (logical_w, logical_h) = match &state {
            PreviewUiState::Ready(payload) if payload.format.eq_ignore_ascii_case("pdf") => {
                (880, (payload.viewport_height + 44).clamp(520, 780))
            }
            PreviewUiState::Ready(payload) => (820, (payload.viewport_height + 44).clamp(360, 760)),
            _ => (820, 480),
        };
        let (x, y, w, h) = compute_panel_window_rect(work, (logical_w, logical_h), dpi);
        let was_visible = unsafe { IsWindowVisible(floating_hwnd).as_bool() };
        unsafe {
            let flags = if was_visible {
                SWP_NOZORDER | SWP_NOACTIVATE
            } else {
                SWP_SHOWWINDOW | SWP_NOACTIVATE
            };
            let insert_after = (!was_visible).then_some(HWND_TOPMOST);
            let _ = SetWindowPos(floating_hwnd, insert_after, x, y, w, h, flags);
        }

        self.webview_idle.borrow_mut().on_aux_window_shown();
        let needs_create = self.floating_webview.borrow().is_none();
        if needs_create {
            let (registry, dark_mode) = {
                let core = self.core.borrow();
                (core.preview_registry(), core.effective_dark_mode())
            };
            let preview_shell_url = format!("{UI_ORIGIN}/preview.html");
            let config = WebViewConfig {
                parent_hwnd: floating_hwnd,
                user_data_dir: self.user_data_dir.clone(),
                initial_url: preview_shell_url,
                enable_web_messages: true,
                transparent_background: false,
                dark_mode,
                registry,
                inbound_tx: self.inbound_tx.clone(),
                notify_msg: WM_APP_WEB_MESSAGE,
            };
            let shared_env = self.ensure_shared_webview_env();
            match WebViewHost::create_with_env(config, shared_env.as_ref()) {
                Ok(host) => {
                    *self.floating_webview.borrow_mut() = Some(host);
                }
                Err(err) => {
                    set_quicklook_floating_preview_state(0, false);
                    let mut core = self.core.borrow_mut();
                    core.set_floating_preview_open(false);
                    core.set_floating_preview_from_explorer(false);
                    core.set_floating_preview_state(PreviewUiState::Hidden);
                    drop(core);
                    self.floating_owner.set(None);
                    unsafe {
                        let _ = ShowWindow(floating_hwnd, SW_HIDE);
                    }
                    let msg = if is_zh {
                        format!("悬浮预览加载失败：{err}")
                    } else {
                        format!("Floating preview failed: {err}")
                    };
                    self.send_toast(msg, true);
                    return;
                }
            }
        } else if let Some(wv) = self.floating_webview.borrow().as_ref() {
            let _ = wv.set_normal_memory_target();
            let _ = wv.set_visible(true);
        }

        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(floating_hwnd, &mut client);
        }
        if let Some(wv) = self.floating_webview.borrow().as_ref() {
            let _ = wv.resize(client.right.max(1), client.bottom.max(1));
        }
        if !was_visible {
            unsafe {
                let _ = ShowWindow(floating_hwnd, SW_SHOW);
                let _ = BringWindowToTop(floating_hwnd);
                let _ = SetForegroundWindow(floating_hwnd);
            }
            if let Some(wv) = self.floating_webview.borrow().as_ref() {
                let _ = wv.focus();
            }
        }
    }

    fn hide_floating_preview(&self, restore_focus: bool) {
        quicklook::cancel_probe();
        crate::quicklook::set_quicklook_floating_preview_state_with_owner(0, 0, false);
        let previous_owner = self.floating_owner.take();
        if let Ok(mut core) = self.core.try_borrow_mut() {
            core.cancel_preview_render();
            core.cancel_preview_hydration();
            core.reset_preview_session();
        }
        let had_floating_wv = self.floating_webview.borrow().is_some();
        if let Some(wv) = self.floating_webview.borrow().as_ref() {
            let _ = wv.set_visible(false);
            let _ = wv.set_low_memory_target();
            let _ = wv.try_suspend();
        }
        if let Some(floating_hwnd) = self.floating_hwnd() {
            unsafe {
                let _ = ShowWindow(floating_hwnd, SW_HIDE);
            }
        }
        if had_floating_wv {
            self.note_aux_window_hidden();
        }
        if restore_focus {
            if let Some(origin) = previous_owner {
                let owner = HWND(origin.hwnd as *mut core::ffi::c_void);
                let fg = unsafe { GetForegroundWindow() };
                let floating_raw = self.floating_hwnd.get();
                let focus_is_ours = fg.is_invalid()
                    || fg.0 as isize == floating_raw
                    || (floating_raw != 0
                        && unsafe { GetAncestor(fg, GA_ROOT) }.0 as isize == floating_raw);
                if focus_is_ours && quicklook::current_owner(origin.hwnd) == Some(origin) {
                    unsafe {
                        let _ = SetForegroundWindow(owner);
                    }
                }
            } else if let Some(main_hwnd) = self.main_hwnd()
                && unsafe { IsWindowVisible(main_hwnd).as_bool() }
            {
                unsafe {
                    let _ = SetForegroundWindow(main_hwnd);
                }
                if let Some(wv) = self.main_webview.borrow().as_ref() {
                    let _ = wv.focus();
                }
            }
        }
    }

    fn ensure_floating_window(self: &Rc<Self>) -> Option<HWND> {
        if let Some(existing) = self.floating_hwnd() {
            return Some(existing);
        }
        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None).ok()? }.into();
        let raw_ptr = Rc::as_ptr(self) as *const core::ffi::c_void;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                FLOATING_CLASS_NAME,
                FLOATING_WINDOW_TITLE,
                WS_POPUP | WS_CLIPCHILDREN | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME,
                0,
                0,
                820,
                540,
                None,
                None,
                Some(hinstance),
                Some(raw_ptr),
            )
            .ok()?
        };
        let dark_mode = self.core.borrow().effective_dark_mode();
        apply_window_corners_and_dark_mode(hwnd, dark_mode);
        self.floating_hwnd.set(hwnd.0 as isize);
        Some(hwnd)
    }

    fn execute_window_command(&self, cmd_id: &str, target_hwnd: isize) {
        let is_zh = self.core.borrow().is_zh();
        self.hide_panel();
        let Some(cmd) = parse_window_command_id(cmd_id) else {
            let msg = if is_zh {
                format!("不支持的窗口指令：{cmd_id}")
            } else {
                format!("Unsupported window command: {cmd_id}")
            };
            self.send_toast(msg, true);
            return;
        };
        let target_opt = (target_hwnd != 0).then_some(target_hwnd);
        let launcher_opt = self.main_hwnd().map(|h| h.0 as isize);
        match self.window_controller.borrow_mut().execute_localized(
            &cmd,
            target_opt,
            launcher_opt,
            is_zh,
        ) {
            Ok(report) => {
                if let Some(msg) = report.message {
                    self.send_toast(msg, false);
                }
            }
            Err(err) => {
                self.send_toast(err.to_string(), true);
            }
        }
    }

    fn execute_quick_switch_effect(&self, dialog: &DialogContext, path: &Path, is_dir: bool) {
        self.hide_floating_preview(false);
        if !crate::quick_switch::Win32DialogAdapter::restore_dialog_focus_and_wait(dialog, || {
            self.hide_panel();
        }) {
            let msg = crate::i18n::t(
                self.core.borrow().locale(),
                "quick_switch.error_dialog_lost",
            );
            self.send_toast(msg, true);
            return;
        }
        let adapter = crate::quick_switch::Win32DialogAdapter::new();
        match crate::quick_switch::execute_quick_switch(&adapter, dialog, path, is_dir) {
            Ok(
                outcome @ (SwitchOutcome::Switched
                | SwitchOutcome::SwitchedFolder
                | SwitchOutcome::SelectedFile
                | SwitchOutcome::SwitchedDirectoryPreservingName),
            ) => {
                self.core
                    .borrow_mut()
                    .handle_quick_switch_completed(path, is_dir, &outcome);
            }
            Ok(SwitchOutcome::AbortedFocusLost | SwitchOutcome::NoActiveDialog) => {
                let msg = crate::i18n::t(
                    self.core.borrow().locale(),
                    "quick_switch.error_dialog_lost",
                );
                self.send_toast(msg, true);
            }
            Ok(SwitchOutcome::Unsupported(reason)) => {
                let msg = if reason == crate::quick_switch::UIPI_OR_REJECTED_SENTINEL {
                    crate::i18n::t(
                        self.core.borrow().locale(),
                        "quick_switch.error_uipi_or_rejected",
                    )
                    .to_string()
                } else {
                    reason
                };
                self.send_toast(msg, true);
            }
            Err(err) => self.send_toast(err.to_string(), true),
        }
    }

    fn restore_history_focus(&self) {
        if let Some(hwnd) = self.main_hwnd() {
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
            if let Some(wv) = self.main_webview.borrow().as_ref() {
                let _ = wv.focus();
            }
        }
    }

    fn emit_clipboard_feedback(
        &self,
        action: crate::feedback_hud::ClipboardFeedbackAction,
        dedup_key: &str,
    ) {
        if self.shutting_down.get() {
            return;
        }
        let Ok((play_sound, show_hud, dark_mode, locale)) = self.core.try_borrow().map(|core| {
            let s = core.settings();
            (
                s.clipboard_feedback_sound,
                s.clipboard_feedback_hud,
                core.effective_dark_mode(),
                core.locale().to_string(),
            )
        }) else {
            return;
        };
        if !play_sound && !show_hud {
            return;
        }
        let i18n_key = match action {
            crate::feedback_hud::ClipboardFeedbackAction::Copied => "clipboard.feedback.copied",
            crate::feedback_hud::ClipboardFeedbackAction::Pasted => "clipboard.feedback.pasted",
        };
        let translated = crate::i18n::t(&locale, i18n_key);
        let label = if !translated.is_empty() && translated != i18n_key {
            translated
        } else {
            crate::feedback_hud::localized_feedback_label(&locale, action)
        };
        if let Ok(mut hud) = self.feedback_hud.try_borrow_mut() {
            let _ = hud.trigger_with_label(
                action,
                dedup_key,
                label,
                &locale,
                dark_mode,
                play_sound,
                show_hud,
                crate::clipboard::current_unix_ms(),
            );
        }
    }

    fn finish_clipboard_paste(
        &self,
        result: anyhow::Result<u32>,
        target_hwnd: isize,
        reopen: bool,
        clip_ids: &[String],
    ) {
        self.returning_to_history.set(reopen);
        let pasted = self.deliver_clipboard_paste(result, target_hwnd, clip_ids);
        if reopen {
            self.restore_history_focus();
            self.returning_to_history.set(false);
        }
        if pasted {
            let key = if clip_ids.is_empty() {
                "paste".to_string()
            } else {
                clip_ids.join(",")
            };
            self.emit_clipboard_feedback(
                crate::feedback_hud::ClipboardFeedbackAction::Pasted,
                &key,
            );
        }
    }

    fn deliver_clipboard_paste(
        &self,
        result: anyhow::Result<u32>,
        target_hwnd: isize,
        clip_ids: &[String],
    ) -> bool {
        let is_zh = self.core.borrow().is_zh();
        match result {
            Ok(seq) => {
                self.core.borrow_mut().mark_clipboard_self_write(seq, true);
                if !self.returning_to_history.get() {
                    self.hide_panel();
                }
                if target_hwnd != 0 {
                    let target = HWND(target_hwnd as *mut core::ffi::c_void);
                    if unsafe { IsWindow(Some(target)).as_bool() }
                        && wait_for_foreground_hwnd(target)
                    {
                        if send_ctrl_v() {
                            self.core
                                .borrow_mut()
                                .note_clips_pasted(clip_ids, crate::clipboard::current_unix_ms());
                            return true;
                        }
                        return false;
                    }
                }
                let msg = if is_zh {
                    "已复制到剪贴板（目标窗口未就绪，请按 Ctrl+V 粘贴）"
                } else {
                    "Copied to clipboard (press Ctrl+V to paste)"
                };
                self.send_toast(msg, false);
                false
            }
            Err(err) => {
                let msg = if is_zh {
                    format!("写入剪贴板失败：{err}")
                } else {
                    format!("Failed to write clipboard: {err}")
                };
                self.send_toast(msg, true);
                false
            }
        }
    }

    fn copy_text_with_toast(&self, text: &str, toast_message: Option<String>) {
        let is_zh = self.core.borrow().is_zh();
        match write_clipboard_text_with_seq(text) {
            Ok(seq) => {
                self.core.borrow_mut().mark_clipboard_self_write(seq, true);
                let key = crate::feedback_hud::feedback_key_for_text(text);
                self.emit_clipboard_feedback(
                    crate::feedback_hud::ClipboardFeedbackAction::Copied,
                    &key,
                );
                if let Some(msg) = toast_message {
                    self.send_toast(msg, false);
                }
            }
            Err(err) => {
                let msg = if is_zh {
                    format!("复制文本失败：{err}")
                } else {
                    format!("Failed to copy text: {err}")
                };
                self.send_toast(msg, true);
            }
        }
    }

    fn copy_clipboard_item_with_toast(
        &self,
        item: &ClipboardHistoryItem,
        toast_message: Option<String>,
    ) {
        let is_zh = self.core.borrow().is_zh();
        match restore_clipboard_item_with_seq(item) {
            Ok(seq) => {
                self.core.borrow_mut().mark_clipboard_self_write(seq, true);
                self.emit_clipboard_feedback(
                    crate::feedback_hud::ClipboardFeedbackAction::Copied,
                    &item.id,
                );
                if let Some(msg) = toast_message {
                    self.send_toast(msg, false);
                }
            }
            Err(err) => {
                let msg = if is_zh {
                    format!("复制剪贴板条目失败：{err}")
                } else {
                    format!("Failed to copy clipboard item: {err}")
                };
                self.send_toast(msg, true);
            }
        }
    }

    fn replace_foreground_selection(&self, target_hwnd: isize, text: &str) {
        self.hide_panel();
        let tracker_handle = self.core.borrow().clipboard_tracker_handle();
        let adapter = Win32SelectionAdapter::with_clipboard_tracker(tracker_handle);
        match adapter.replace_foreground_selection(target_hwnd, text) {
            Ok(true) => {
                self.core.borrow_mut().mark_clipboard_consumed_or_stripped();
            }
            Ok(false) | Err(_) => {
                let msg = if self.core.borrow().is_zh() {
                    "已复制到剪贴板（当前控件为只读或不支持原地替换）"
                } else {
                    "Copied result (foreground control is read-only)"
                };
                self.copy_text_with_toast(text, Some(msg.to_string()));
            }
        }
    }

    fn drain_inbound_messages(self: &Rc<Self>) {
        while let Ok(msg) = self.inbound_rx.try_recv() {
            if matches!(msg, UiToHost::Ready) {
                self.webview_idle.borrow_mut().on_main_dom_ready();
                let is_hidden_prewarm =
                    !self.is_main_visible() && !self.webview_idle.borrow().has_promoted_init();
                if is_hidden_prewarm {
                    // Hidden prewarm Ready only marks DOM availability; skip refresh_results()
                    // and hidden IPC until the first real show forces a fresh state sync.
                    self.core.borrow_mut().mark_main_dom_ready_hidden();
                    continue;
                }
                if let Some(wake_id) = self.pending_wake_id.take() {
                    self.core.borrow_mut().set_pending_wake_id(Some(wake_id));
                }
            } else if matches!(msg, UiToHost::AgentWindowReady) {
                let _ = self.agent_window.mark_ready();
            } else if matches!(msg, UiToHost::CancelAiPrompt) {
                self.cancel_active_quick_agent_run();
            }
            self.core
                .borrow_mut()
                .set_settings_window_visible(self.settings_window.is_visible());
            let effects = self.core.borrow_mut().handle_ui_message(msg);
            self.execute_effects(effects);
            self.maybe_prewarm_image_session();
        }
    }

    /// Asynchronously prewarms `GemmaSearchSession` and its image vector cache as soon as
    /// the user enters `img ` / `图 ` mode (even before typing the first search character).
    fn maybe_prewarm_image_session(&self) {
        if self.gemma_warming.get() {
            return;
        }
        let should_warm = {
            let core = self.core.borrow();
            crate::search::is_raw_image_command(
                &core.query,
                !core.scope_stack.is_empty(),
                core.mode.as_deref(),
            ) && !core.engine.is_image_session_warm()
                && core.engine.image_search_ready()
        };
        if should_warm {
            self.spawn_warm_gemma_session();
        }
    }

    fn drain_preview_events(self: &Rc<Self>) {
        while let Ok(msg) = self.preview_rx.try_recv() {
            let effects = match msg {
                PreviewWorkerMsg::Hydration(hyd) => {
                    self.core.borrow_mut().handle_preview_hydration_event(hyd)
                }
                PreviewWorkerMsg::Render(render) => self
                    .core
                    .borrow_mut()
                    .handle_preview_render_completed(render),
            };
            self.execute_effects(effects);
        }
    }

    fn drain_search_events(self: &Rc<Self>) {
        while let Ok(ev) = self.search_rx.try_recv() {
            let effects = self.core.borrow_mut().handle_search_worker_event(ev);
            self.execute_effects(effects);
        }
    }

    fn drain_ai_events(&self) {
        while let Ok(msg) = self.ai_rx.try_recv() {
            if matches!(msg.state.status.as_str(), "done" | "error" | "cancelled") {
                *self.active_quick_agent_run.borrow_mut() = None;
            }
            if msg.generation == self.core.borrow().ai_request_gen() {
                if msg.transient.is_some() {
                    self.core.borrow_mut().set_last_transient_qa(msg.transient);
                }
                self.send_to_ui(HostToUi::AiStreamUpdate(msg.state));
            }
        }
    }

    fn drain_agent_events(&self) {
        while let Ok(msg) = self.agent_rx.try_recv() {
            match msg {
                AgentUiMsg::FileResults(msg) => {
                    if self.agent_window.is_ready() {
                        self.agent_window.send_to_ui(&msg);
                    }
                }
                AgentUiMsg::ForwardEvent {
                    request_id,
                    event_json,
                } => {
                    let action = self.agent_window.note_agent_event(&event_json);
                    if action.requires_foreground_approval
                        && (!self.agent_window.is_visible() || self.agent_window.is_minimized())
                    {
                        if self.agent_window.hwnd().is_some() {
                            self.webview_idle.borrow_mut().on_aux_window_shown();
                            let (dark_mode, registry) = {
                                let core = self.core.borrow();
                                (core.effective_dark_mode(), core.preview_registry())
                            };
                            let shared_env = self.ensure_shared_webview_env();
                            let _ = self.agent_window.show(
                                self.main_hwnd(),
                                &self.user_data_dir,
                                shared_env.as_ref(),
                                registry,
                                self.inbound_tx.clone(),
                                WM_APP_WEB_MESSAGE,
                                dark_mode,
                            );
                        } else {
                            self.open_agent_window(
                                action.session_id.as_deref(),
                                None,
                                None,
                                Vec::new(),
                            );
                        }
                    }
                    self.agent_window.send_to_ui(&HostToUi::AgentEvent {
                        request_id,
                        event_json,
                    });
                    if !self.agent_window.is_visible()
                        && !self.agent_window.has_active_run()
                        && self.agent_window.has_webview()
                    {
                        self.note_aux_window_hidden();
                    }
                }
                AgentUiMsg::Escalate {
                    session_id,
                    event_json,
                } => {
                    let _ = self.agent_window.note_agent_event(&event_json);
                    self.open_agent_window(Some(&session_id), None, None, Vec::new());
                    self.agent_window.send_to_ui(&HostToUi::AgentEvent {
                        request_id: None,
                        event_json,
                    });
                }
            }
        }
    }

    fn drain_show_probe_events(self: &Rc<Self>) {
        while let Ok(res) = self.show_probe_rx.try_recv() {
            let effects = match res {
                ShowProbeResult::QuickLookSelection { generation, paths } => {
                    let foreground = unsafe { GetForegroundWindow() };
                    let Some(owner) = quicklook::finish_probe(
                        generation,
                        quicklook::current_owner(foreground.0 as isize),
                    ) else {
                        continue;
                    };
                    if paths.is_empty() {
                        continue;
                    }
                    self.floating_owner.set(Some(owner));
                    let path_strings = paths
                        .into_iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect();
                    self.core
                        .borrow_mut()
                        .open_explorer_quicklook_snapshot(path_strings, owner.hwnd)
                }
                ShowProbeResult::PassiveShow {
                    generation,
                    captured_context,
                    active_dialog,
                    explorer_folders,
                    recent_files,
                } => self.core.borrow_mut().apply_async_show_probe(
                    generation,
                    captured_context,
                    active_dialog,
                    explorer_folders,
                    recent_files,
                ),
                ShowProbeResult::ColdRetryForAi {
                    generation,
                    captured_context,
                    mode,
                    text,
                    target_lang,
                } => self.core.borrow_mut().apply_cold_selection_retry_for_ai(
                    generation,
                    captured_context,
                    mode,
                    text,
                    target_lang,
                ),
            };
            if !effects.is_empty() {
                self.execute_effects(effects);
            }
        }
    }

    fn drain_script_events(self: &Rc<Self>) {
        while let Ok((mode, output)) = self.script_rx.try_recv() {
            let effects = self.core.borrow_mut().handle_script_output(mode, output);
            self.execute_effects(effects);
        }
    }

    fn drain_aux_events(self: &Rc<Self>) {
        while let Ok(event) = self.aux_rx.try_recv() {
            let is_zh = self.core.borrow().is_zh();
            match event {
                AuxHostEvent::AppsDiscovered(apps) => {
                    self.core.borrow_mut().refresh_apps(apps);
                    let msg = self.core.borrow().state_update_message();
                    self.send_to_ui(msg);
                    self.resize_main_only();
                }
                AuxHostEvent::ScriptsLoaded(scripts) => {
                    self.core.borrow_mut().update_scripts_catalog(scripts);
                    let msg = self.core.borrow().state_update_message();
                    self.send_to_ui(msg);
                    self.resize_main_only();
                }
                AuxHostEvent::CurrencyUpdated {
                    result,
                    notify_user,
                } => {
                    self.currency_refreshing.set(false);
                    match result {
                        Ok(store) => {
                            self.core.borrow_mut().update_currency_snapshot(store);
                            let msg = self.core.borrow().state_update_message();
                            self.send_to_ui(msg);
                            self.push_settings_snapshot();
                            if notify_user {
                                let msg = if is_zh {
                                    "已更新汇率"
                                } else {
                                    "Updated exchange rates"
                                };
                                self.send_toast(msg, false);
                            }
                        }
                        Err(err) => {
                            if notify_user {
                                let msg = if is_zh {
                                    format!("刷新汇率失败：{err}")
                                } else {
                                    format!("Exchange rate refresh failed: {err}")
                                };
                                self.send_toast(msg, true);
                            }
                        }
                    }
                }
                AuxHostEvent::BookmarksUpdated(lib) => {
                    self.bookmarks_refreshing.set(false);
                    self.last_bookmarks_refresh.set(Some(Instant::now()));
                    self.core.borrow_mut().update_bookmarks_library(lib);
                    let msg = self.core.borrow().state_update_message();
                    self.send_to_ui(msg);
                }
                AuxHostEvent::AiModels { models, error } => {
                    self.settings_window
                        .send_to_ui(&HostToUi::AiModelsResult { models, error });
                }
                AuxHostEvent::AiProviderTest { name, result } => match result {
                    Ok(()) => {
                        let msg = if is_zh {
                            format!("AI 服务商“{name}”连接正常")
                        } else {
                            format!("AI provider '{name}' is ready")
                        };
                        self.send_toast(msg, false);
                    }
                    Err(err) => {
                        let msg = if is_zh {
                            format!("AI 连接测试失败（{name}）：{err}")
                        } else {
                            format!("AI test failed ({name}): {err}")
                        };
                        self.send_toast(msg, true);
                    }
                },
                AuxHostEvent::GemmaDownloadProgress { pct, message } => {
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_gemma_download_progress(pct, message);
                    self.execute_effects(effects);
                }
                AuxHostEvent::GemmaDownloadFinished { result, cancelled } => {
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_gemma_download_finished(result, cancelled);
                    self.execute_effects(effects);
                }
                AuxHostEvent::GemmaAssetsDeleted { target, result } => {
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_gemma_assets_deleted(target, result);
                    self.execute_effects(effects);
                }
                AuxHostEvent::GemmaIndexFinished { result } => {
                    let effects = self.core.borrow_mut().handle_gemma_index_finished(result);
                    self.execute_effects(effects);
                }
                AuxHostEvent::GemmaSessionWarmed => {
                    self.gemma_warming.set(false);
                    self.core.borrow_mut().refresh_results();
                    let msg = self.core.borrow().state_update_message();
                    self.send_to_ui(msg);
                    self.resize_main_only();
                }
                AuxHostEvent::LocalOpenAiEmbeddingTested { result } => {
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_local_openai_embedding_tested(result);
                    self.execute_effects(effects);
                }
                AuxHostEvent::OfflineGemmaImported { result } => {
                    let effects = self.core.borrow_mut().handle_offline_gemma_imported(result);
                    self.execute_effects(effects);
                }
                AuxHostEvent::UpdateCheckCompleted(outcome) => {
                    self.core
                        .borrow_mut()
                        .set_settings_window_visible(self.settings_window.is_visible());
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_update_check_completed_with_mode(outcome, false);
                    self.execute_effects(effects);
                }
                AuxHostEvent::AutoUpdateCheckCompleted(outcome) => {
                    self.core
                        .borrow_mut()
                        .set_settings_window_visible(self.settings_window.is_visible());
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_update_check_completed_with_mode(outcome, true);
                    self.execute_effects(effects);
                }
                AuxHostEvent::UpdateDownloadCompleted(result) => {
                    self.core
                        .borrow_mut()
                        .set_settings_window_visible(self.settings_window.is_visible());
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_update_download_completed(result);
                    self.execute_effects(effects);
                }
                AuxHostEvent::EmptyRecycleBinFinished(res) => {
                    let is_zh = self.core.borrow().is_zh();
                    match res {
                        Ok(RecycleBinOutcome::Emptied) => {
                            let msg = if is_zh {
                                "已清空回收站"
                            } else {
                                "Emptied Recycle Bin"
                            };
                            self.send_toast(msg, false);
                        }
                        Ok(RecycleBinOutcome::AlreadyEmpty) => {
                            let msg = if is_zh {
                                "回收站已为空"
                            } else {
                                "Recycle Bin is already empty"
                            };
                            self.send_toast(msg, false);
                        }
                        Ok(RecycleBinOutcome::Cancelled) => {}
                        Err(err) => {
                            let msg = if is_zh {
                                format!("清空回收站失败：{err}")
                            } else {
                                format!("Failed to empty Recycle Bin: {err}")
                            };
                            self.send_toast(msg, true);
                        }
                    }
                }
                AuxHostEvent::ContentScopePreviewReady(result) => {
                    self.core
                        .borrow_mut()
                        .set_settings_window_visible(self.settings_window.is_visible());
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_content_scope_preview_ready(result);
                    self.execute_effects(effects);
                }
                AuxHostEvent::FileDiagnosisReady(diag) => {
                    self.core.borrow_mut().set_file_diagnosis(diag);
                    self.push_settings_snapshot();
                }
                AuxHostEvent::ExternalVolumesRefreshed(volumes) => {
                    self.volumes_refreshing.set(false);
                    self.core.borrow_mut().set_external_volumes(volumes);
                    self.push_settings_snapshot();
                }
                AuxHostEvent::SettingsProbesReady {
                    mft_volumes,
                    ocr_languages,
                    gemma_home,
                    gemma_counts,
                    external_volumes,
                } => {
                    self.settings_probes_refreshing.set(false);
                    {
                        let mut core = self.core.borrow_mut();
                        core.cached_mft_volumes = mft_volumes;
                        core.cached_ocr_languages = ocr_languages;
                        core.cached_gemma_home = Some(gemma_home);
                        core.cached_gemma_counts = gemma_counts;
                        core.set_external_volumes(external_volumes);
                    }
                    self.push_settings_snapshot();
                }
                AuxHostEvent::ClipboardOcrFinished { clip_id, result } => {
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_clipboard_ocr_completed(&clip_id, result, false);
                    self.execute_effects(effects);
                }
                AuxHostEvent::BackgroundClipboardOcrFinished { clip_id, result } => {
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_clipboard_ocr_completed(&clip_id, result, true);
                    self.execute_effects(effects);
                }
                AuxHostEvent::ClipboardEnrichedSearchFinished { generation, hits } => {
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_clipboard_enriched_search_completed(generation, hits);
                    self.execute_effects(effects);
                }
                AuxHostEvent::ClipboardBackfillProgress(progress) => {
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_clipboard_backfill_progress(progress);
                    self.execute_effects(effects);
                }
                AuxHostEvent::BrowserTabCopyResolved { text, toast } => {
                    self.copy_text_with_toast(&text, Some(toast));
                }
                AuxHostEvent::FaytWalkCompleted { generation, result } => {
                    let effects = self
                        .core
                        .borrow_mut()
                        .handle_fayt_walk_completed(generation, result);
                    self.execute_effects(effects);
                }
                AuxHostEvent::ActionError(err) => {
                    self.send_toast(err, true);
                }
            }
        }
    }

    fn execute_effects(self: &Rc<Self>, effects: Vec<HostEffect>) {
        let hiding_panel = effects
            .iter()
            .any(|e| matches!(e, HostEffect::HidePanel | HostEffect::OpenSettingsWindow(_)));
        for effect in effects {
            match effect {
                HostEffect::SendToUi(msg) => self.send_to_ui(msg),
                HostEffect::SendToSettings(msg) => {
                    if self.settings_window.is_visible()
                        || !matches!(msg, HostToUi::SettingsSnapshot(_))
                    {
                        self.settings_window.send_to_ui(&msg);
                    }
                }
                HostEffect::PushSelectionUpdate(selected_index) => {
                    self.send_to_ui(HostToUi::SelectionUpdate { selected_index });
                }
                HostEffect::ResizePanel => self.resize_main_only(),
                HostEffect::ShowPanel => self.show_panel(),
                HostEffect::HidePanel => self.hide_panel(),
                HostEffect::ShowFloatingPreview(state) => {
                    self.show_floating_preview(state);
                }
                HostEffect::HideFloatingPreview => self.hide_floating_preview(!hiding_panel),
                HostEffect::RebindHotKey(cfg) => self.register_hotkey(cfg),
                HostEffect::RebindClipboardHotKey(cfg) => self.register_clipboard_hotkey(cfg),
                HostEffect::RebindTilingHotKey { action, config } => {
                    self.register_tiling_hotkey(action, config);
                }
                HostEffect::ArmClipboardExpiryTimer(next_ms) => {
                    self.arm_clipboard_expiry_timer(next_ms);
                }
                HostEffect::SetHotKeyRecording(active) => self.set_hotkey_recording(active),
                HostEffect::SetPanelKeybindingRecording(active) => {
                    self.set_panel_keybinding_recording(active);
                }
                HostEffect::SyncQuickLookHook(enabled) => self.sync_quicklook_hook(enabled),
                HostEffect::WalkFaytFolder {
                    generation,
                    folder,
                    cancel,
                } => self.spawn_fayt_folder_walk(generation, folder, cancel),
                HostEffect::LocateInExplorer { origin, path } => {
                    self.spawn_locate_in_explorer(origin, path);
                }
                HostEffect::PerformShellAction { action_id, path } => {
                    self.spawn_deferred_shell_action(action_id, path);
                }
                HostEffect::EmptyRecycleBin => self.spawn_empty_recycle_bin(),
                HostEffect::OpenSettingsWindow(tab) => {
                    self.open_settings_window(tab.as_deref());
                }
                HostEffect::OpenAgentWindow {
                    select_session_id,
                    initial_prompt,
                    draft_prompt,
                    attached_files,
                } => {
                    self.open_agent_window(
                        select_session_id.as_deref(),
                        initial_prompt,
                        draft_prompt,
                        attached_files,
                    );
                }
                HostEffect::SendToAgent(msg) => {
                    self.agent_window.send_to_ui(&msg);
                }
                HostEffect::SearchAgentFiles(job) => {
                    let (lock, cvar) = &*self.pending_search;
                    lock.lock().unwrap_or_else(|e| e.into_inner()).mention = Some(job);
                    cvar.notify_one();
                }
                HostEffect::StartAgentWorkspaceRun {
                    request_id,
                    session_id,
                    prompt,
                    workspace_dir,
                    active_skill,
                    attached_files,
                } => {
                    self.start_agent_workspace_run_with_files(
                        Some(request_id),
                        session_id,
                        prompt,
                        workspace_dir,
                        active_skill,
                        attached_files,
                    );
                }
                HostEffect::PickAgentWorkspaceFolder => {
                    let is_zh = self.core.borrow().is_zh();
                    let title = if is_zh {
                        "选择工作区目录"
                    } else {
                        "Select Workspace Folder"
                    };
                    if let Some(picked) =
                        SettingsWindow::pick_folder_dialog(self.agent_window.hwnd(), title)
                    {
                        self.agent_window.send_to_ui(&HostToUi::PickedFolder {
                            target: "agent_workspace".to_string(),
                            path: picked.to_string_lossy().into_owned(),
                        });
                    }
                }
                HostEffect::LaunchAgentTerminal { command, cwd } => {
                    let _ = crate::agent_window::launch_terminal_handoff(&command, cwd.as_deref());
                }
                HostEffect::RefreshSettingsProbes => {
                    self.spawn_refresh_settings_probes();
                }
                HostEffect::UpdateTheme(dark) => {
                    let main_backdrop = if let Some(mh) = self.main_hwnd() {
                        let active = apply_window_theme_and_corners(mh, dark);
                        self.main_backdrop_active.set(active);
                        if let Some(wv) = self.main_webview.borrow().as_ref() {
                            wv.set_background_mode(active, dark);
                        }
                        unsafe {
                            let _ = InvalidateRect(Some(mh), None, true);
                        }
                        active
                    } else {
                        false
                    };
                    if let Some(fh) = self.floating_hwnd() {
                        apply_window_corners_and_dark_mode(fh, dark);
                    }
                    if let Some(wv) = self.floating_webview.borrow().as_ref() {
                        wv.set_background_mode(false, dark);
                    }
                    self.settings_window.set_dark_mode(dark);
                    self.agent_window.set_dark_mode(dark);
                    self.core
                        .borrow_mut()
                        .set_agent_backdrop_active(self.agent_window.backdrop_active());
                    let settings_backdrop = self.settings_window.is_backdrop_active();
                    let state_msg = {
                        let mut core = self.core.borrow_mut();
                        core.set_backdrop_active(main_backdrop);
                        core.set_settings_backdrop_active(settings_backdrop);
                        core.state_update_message()
                    };
                    self.send_to_ui(state_msg);
                    self.push_settings_snapshot();
                }
                HostEffect::UpdateLocale(is_zh) => {
                    let locale = self.core.borrow().locale().to_string();
                    self.settings_window
                        .set_title(settings_window_title_for_locale(&locale));
                    self.agent_window
                        .set_title(crate::i18n::t(&locale, "agent.window_title"));
                    if let Some(fh) = self.floating_hwnd() {
                        let title = if is_zh {
                            FLOATING_WINDOW_TITLE_ZH
                        } else {
                            FLOATING_WINDOW_TITLE
                        };
                        unsafe {
                            let _ = SetWindowTextW(fh, title);
                        }
                    }
                    let idx_status = self.core.borrow().engine().cached_status();
                    let tip = format_tray_tooltip(&idx_status, is_zh);
                    self.tray.borrow().update_tooltip(&tip);
                }
                HostEffect::ScheduleAsyncSearch {
                    generation,
                    state,
                    file_sort,
                    lane1_rows,
                    settings,
                    captured_context,
                    locale,
                    frecency,
                    now_ms,
                } => {
                    let (image_limit, preserve_scroll) = {
                        let core = self.core.borrow();
                        (
                            core.image_search_limit(),
                            core.is_image_search_loading_more(),
                        )
                    };
                    self.schedule_async_search(AsyncSearchJob {
                        generation,
                        state,
                        file_sort,
                        lane1_rows,
                        settings,
                        captured_context,
                        locale,
                        frecency,
                        now_ms,
                        image_limit,
                        preserve_scroll,
                    });
                }
                HostEffect::StartPreviewRender {
                    generation,
                    path,
                    query,
                    sheet_index,
                    page,
                    locale,
                    floating,
                    allow_cloud_download,
                    debounce_ms,
                } => {
                    self.schedule_preview_render(PreviewRenderJob {
                        generation,
                        path,
                        query,
                        sheet_index,
                        page,
                        locale,
                        floating,
                        allow_cloud_download,
                        debounce_ms,
                    });
                }
                HostEffect::StartPreviewHydration {
                    generation,
                    path,
                    name,
                    provider,
                    floating,
                    cancel,
                } => {
                    self.spawn_preview_hydration(
                        generation, path, name, provider, floating, cancel,
                    );
                }
                HostEffect::ExecuteWindowCommand {
                    cmd_id,
                    target_hwnd,
                } => {
                    self.execute_window_command(&cmd_id, target_hwnd);
                }
                HostEffect::StartAiPrompt {
                    generation,
                    mode,
                    text,
                    target_lang,
                    grounded_context,
                    citations,
                    rag_notice,
                    provider,
                    api_key,
                    can_replace,
                    cancel,
                } => {
                    self.spawn_ai_prompt(AiPromptTask {
                        generation,
                        mode,
                        text,
                        target_lang,
                        grounded_context,
                        citations,
                        rag_notice,
                        provider,
                        api_key,
                        can_replace,
                        cancel,
                    });
                }
                HostEffect::RetryColdSelectionForAiPrompt {
                    generation,
                    foreground_hwnd,
                    mode,
                    text,
                    target_lang,
                } => {
                    let (selection_enabled, tracker) = {
                        let core = self.core.borrow();
                        (
                            core.settings().selection_enabled,
                            core.clipboard_tracker_handle(),
                        )
                    };
                    self.schedule_show_probe(ShowProbeJob::ColdRetryForAi {
                        generation,
                        foreground_hwnd,
                        selection_enabled,
                        tracker,
                        mode,
                        text,
                        target_lang,
                    });
                }
                HostEffect::FetchAiModels { base_url, api_key } => {
                    self.spawn_fetch_ai_models(base_url, api_key);
                }
                HostEffect::TestAiProvider {
                    provider_name,
                    base_url,
                    model,
                    api_key,
                } => {
                    self.spawn_test_ai_provider(provider_name, base_url, model, api_key);
                }
                HostEffect::RefreshCurrencyRates => self.spawn_currency_refresh(true),
                HostEffect::RefreshBookmarks => self.spawn_bookmarks_refresh(),
                HostEffect::RunScript {
                    entry,
                    argument,
                    selected_paths,
                } => {
                    self.spawn_run_script(entry, argument, selected_paths);
                }
                HostEffect::PasteText {
                    text,
                    target_hwnd,
                    clip_ids,
                } => {
                    self.finish_clipboard_paste(
                        write_clipboard_text_with_seq(&text),
                        target_hwnd,
                        false,
                        &clip_ids,
                    );
                }
                HostEffect::PasteMixed {
                    clips,
                    target_hwnd,
                    reopen,
                } => {
                    self.finish_clipboard_paste(
                        crate::clipboard::write_mixed_selection(&clips),
                        target_hwnd,
                        reopen,
                        &clips.iter().map(|clip| clip.id.clone()).collect::<Vec<_>>(),
                    );
                }
                HostEffect::PasteAndReturn {
                    item,
                    target_hwnd,
                    clip_ids,
                } => {
                    self.finish_clipboard_paste(
                        restore_clipboard_item_with_seq(&item),
                        target_hwnd,
                        true,
                        &clip_ids,
                    );
                }
                HostEffect::PasteClipboardItem {
                    item,
                    target_hwnd,
                    clip_ids,
                } => {
                    self.finish_clipboard_paste(
                        restore_clipboard_item_with_seq(&item),
                        target_hwnd,
                        false,
                        &clip_ids,
                    );
                }
                HostEffect::CopyText {
                    text,
                    toast_message,
                } => {
                    self.copy_text_with_toast(&text, toast_message);
                }
                HostEffect::CopyClipboardItem {
                    item,
                    toast_message,
                } => {
                    self.copy_clipboard_item_with_toast(&item, toast_message);
                }
                HostEffect::ReplaceForegroundSelection { target_hwnd, text } => {
                    self.replace_foreground_selection(target_hwnd, &text);
                }
                HostEffect::PickFolderFor(target) => {
                    let is_zh = self.core.borrow().is_zh();
                    let title = if is_zh {
                        "选择文件夹"
                    } else {
                        "Select Folder"
                    };
                    if let Some(path) =
                        SettingsWindow::pick_folder_dialog(self.settings_window.hwnd(), title)
                    {
                        self.settings_window.send_to_ui(&HostToUi::PickedFolder {
                            target,
                            path: path.to_string_lossy().into_owned(),
                        });
                    }
                }
                HostEffect::PickFileForDiagnosis => {
                    let is_zh = self.core.borrow().is_zh();
                    let title = if is_zh {
                        "选择要诊断的文件"
                    } else {
                        "Select File to Diagnose"
                    };
                    if let Some(path) =
                        SettingsWindow::pick_file_dialog(self.settings_window.hwnd(), title)
                    {
                        self.spawn_diagnose_file(path);
                    }
                }
                HostEffect::PickMigrationImport => {
                    let locale = self.core.borrow().locale().to_string();
                    let title = crate::i18n::t(&locale, "migration.section_title");
                    if let Some(path) =
                        SettingsWindow::pick_file_dialog(self.settings_window.hwnd(), title)
                    {
                        match lumen::migrate::import_auto(&path) {
                            Ok(bundle) => {
                                let total = bundle.snippets.len()
                                    + bundle.quicklinks.len()
                                    + bundle.folder_aliases.len()
                                    + bundle.scripts.len();
                                if total == 0 {
                                    self.execute_effects(vec![toast_info(crate::i18n::t(
                                        &locale,
                                        "migration.confirm_empty",
                                    ))]);
                                } else {
                                    let source_label = if bundle.source.trim().is_empty() {
                                        path.file_name()
                                            .map(|n| n.to_string_lossy().into_owned())
                                            .unwrap_or_else(|| "Lumen".to_string())
                                    } else {
                                        bundle.source.clone()
                                    };
                                    let confirm_title =
                                        crate::i18n::t(&locale, "migration.confirm_title");
                                    let confirm_body = crate::i18n::t_fmt(
                                        &locale,
                                        "migration.confirm_body",
                                        &[
                                            ("source", &source_label),
                                            ("snippets", &bundle.snippets.len().to_string()),
                                            ("quicklinks", &bundle.quicklinks.len().to_string()),
                                            ("aliases", &bundle.folder_aliases.len().to_string()),
                                            ("scripts", &bundle.scripts.len().to_string()),
                                        ],
                                    );
                                    let title_h = HSTRING::from(confirm_title);
                                    let body_h = HSTRING::from(confirm_body);
                                    let resp = unsafe {
                                        MessageBoxW(
                                            self.settings_window.hwnd(),
                                            &body_h,
                                            &title_h,
                                            MB_OKCANCEL | MB_ICONINFORMATION,
                                        )
                                    };
                                    if resp == IDOK {
                                        let follow = self.core.borrow_mut().handle_ui_message(
                                            UiToHost::ImportMigration {
                                                path: Some(path.to_string_lossy().into_owned()),
                                            },
                                        );
                                        self.execute_effects(follow);
                                    }
                                }
                            }
                            Err(err) => {
                                let msg = crate::i18n::t_fmt(
                                    &locale,
                                    "migration.error_invalid",
                                    &[("reason", &err.to_string())],
                                );
                                self.execute_effects(vec![toast_error(msg)]);
                            }
                        }
                    }
                }
                HostEffect::PickMigrationExport => {
                    let locale = self.core.borrow().locale().to_string();
                    let title = crate::i18n::t(&locale, "migration.export_bundle");
                    if let Some(dir) =
                        SettingsWindow::pick_folder_dialog(self.settings_window.hwnd(), title)
                    {
                        let follow = self.core.borrow_mut().handle_ui_message(
                            UiToHost::ExportConfigBundle {
                                path: Some(
                                    dir.join("lumen-config-bundle.json")
                                        .to_string_lossy()
                                        .into_owned(),
                                ),
                            },
                        );
                        self.execute_effects(follow);
                    }
                }
                HostEffect::PickDiagnosticsExport => {
                    let is_zh = self.core.borrow().is_zh();
                    let title = if is_zh {
                        "选择保存脱敏诊断报告的文件夹"
                    } else {
                        "Choose folder to save diagnostics report"
                    };
                    if let Some(dir) =
                        SettingsWindow::pick_folder_dialog(self.settings_window.hwnd(), title)
                    {
                        let filename = lumen_domain::diagnostics::default_diagnostics_filename(
                            current_unix_ms() / 1_000,
                        );
                        let follow = self.core.borrow_mut().handle_ui_message(
                            UiToHost::ExportDiagnosticsReport {
                                path: Some(dir.join(filename).to_string_lossy().into_owned()),
                            },
                        );
                        self.execute_effects(follow);
                    }
                }
                HostEffect::TriggerReindex => {
                    let engine = self.core.borrow().engine().clone();
                    let hwnd_raw = self.hwnd.get();
                    let pending = Arc::clone(&self.engine_event_pending);
                    let events = Arc::clone(&self.engine_events);
                    engine.trigger_reindex(move |evt| {
                        post_engine_event(&pending, &events, hwnd_raw, evt);
                    });
                }
                HostEffect::ApplyIndexScope(scope) => {
                    let is_zh = self.core.borrow().is_zh();
                    if let Err(msg) = crate::engine::validate_scope_view(&scope, is_zh) {
                        self.send_toast(msg, true);
                    } else {
                        let engine = self.core.borrow().engine().clone();
                        let hwnd_raw = self.hwnd.get();
                        let pending = Arc::clone(&self.engine_event_pending);
                        let events = Arc::clone(&self.engine_events);
                        if let Err(err) = engine.apply_scope_and_reindex(scope, move |evt| {
                            post_engine_event(&pending, &events, hwnd_raw, evt);
                        }) {
                            self.send_toast(
                                crate::engine::localize_index_error(&err.to_string(), is_zh),
                                true,
                            );
                        } else if self.settings_window.is_visible() {
                            let (semantic_chunks, image_vectors) =
                                self.core.borrow().cached_gemma_counts;
                            self.settings_window
                                .send_to_ui(&HostToUi::IndexStatusUpdate {
                                    index_status: engine.cached_status(),
                                    semantic_chunks,
                                    image_vectors,
                                });
                        }
                    }
                }
                HostEffect::RequestContentScopePreview(scope) => {
                    self.spawn_content_scope_preview(scope);
                }
                HostEffect::IndexExternalVolume(root) => {
                    let engine = self.core.borrow().engine().clone();
                    let hwnd_raw = self.hwnd.get();
                    let pending = Arc::clone(&self.engine_event_pending);
                    let events = Arc::clone(&self.engine_events);
                    engine.index_external_volume(root, move |evt| {
                        post_engine_event(&pending, &events, hwnd_raw, evt);
                    });
                }
                HostEffect::OpenDataDir(dir) => {
                    let _ = ensure_private_dir(&dir);
                    if let Err(err) = perform_deferred_shell_action("open", &dir.to_string_lossy())
                    {
                        let is_zh = self.core.borrow().is_zh();
                        let msg = if is_zh {
                            format!("无法打开数据目录：{err}")
                        } else {
                            format!("Failed to open data folder: {err}")
                        };
                        self.send_toast(msg, true);
                    }
                }
                HostEffect::OpenUrl(url) => {
                    if let Err(err) = open_validated_url(&url) {
                        self.send_toast(err.to_string(), true);
                    }
                }
                HostEffect::StartGemmaDownload {
                    include_projector,
                    mirror,
                    cancel,
                } => {
                    self.spawn_gemma_download(include_projector, &mirror, cancel);
                }
                HostEffect::DeleteGemmaAssets { target, gemma_home } => {
                    self.spawn_delete_gemma_assets(target, gemma_home);
                }
                HostEffect::TriggerGemmaIndex => {
                    self.spawn_gemma_index();
                }
                HostEffect::WarmGemmaSession => {
                    self.spawn_warm_gemma_session();
                }
                HostEffect::OpenGemmaDir(dir) => {
                    let _ = ensure_private_dir(&dir);
                    if let Err(err) = perform_deferred_shell_action("open", &dir.to_string_lossy())
                    {
                        let is_zh = self.core.borrow().is_zh();
                        let msg = if is_zh {
                            format!("无法打开 Gemma 模型目录：{err}")
                        } else {
                            format!("Failed to open Gemma folder: {err}")
                        };
                        self.send_toast(msg, true);
                    }
                }
                HostEffect::TestLocalOpenAiEmbedding { url, model } => {
                    self.spawn_test_local_openai_embedding(url, model);
                }
                HostEffect::PickOfflineGemmaFile => {
                    let is_zh = self.core.borrow().is_zh();
                    let title = if is_zh {
                        "选择本地 Gemma 模型或运行时文件"
                    } else {
                        "Select Local Gemma Asset (.gguf / .zip)"
                    };
                    let picker = Win32OfflineGemmaDialog {
                        owner: self.settings_window.hwnd(),
                        title,
                    };
                    if let Some(src_path) = picker.pick_offline_gemma_file() {
                        let next = self.core.borrow_mut().begin_offline_gemma_import(src_path);
                        self.execute_effects(next);
                    }
                }
                HostEffect::ImportOfflineGemmaFile {
                    src_path,
                    gemma_home,
                } => {
                    self.spawn_import_offline_gemma(src_path, gemma_home);
                }
                HostEffect::CheckForUpdates => {
                    self.spawn_check_for_updates();
                }
                HostEffect::DownloadVerifiedUpdate {
                    manifest,
                    dest_dir,
                    cancel,
                } => {
                    self.spawn_download_verified_update(manifest, dest_dir, cancel);
                }
                HostEffect::LaunchVerifiedUpdate {
                    path,
                    expected_sha256,
                } => match launch_verified_installer(&path, &expected_sha256) {
                    Ok(()) => {
                        self.quitting.set(true);
                        unsafe { PostQuitMessage(0) };
                    }
                    Err(err) => {
                        let is_zh = self.core.borrow().is_zh();
                        let msg = if is_zh {
                            format!("启动更新安装程序失败：{err}")
                        } else {
                            format!("Failed to launch verified update: {err}")
                        };
                        self.send_toast(msg, true);
                    }
                },
                HostEffect::ApplyPortableUpdate {
                    zip_path,
                    install_dir,
                    expected_sha256,
                } => {
                    match crate::updater::stage_and_apply_portable_update(
                        &zip_path,
                        &install_dir,
                        &expected_sha256,
                    ) {
                        Ok(report) => {
                            let is_zh = self.core.borrow().is_zh();
                            let msg = if is_zh {
                                format!(
                                    "便携更新已校验并应用（{} 个文件，已保留 data/ 与 {}），请重启 Lumen",
                                    report.updated_files.len(),
                                    report.preserved_marker
                                )
                            } else {
                                format!(
                                    "Portable update verified and applied ({} files, preserved data/ and {}). Please restart Lumen.",
                                    report.updated_files.len(),
                                    report.preserved_marker
                                )
                            };
                            self.send_toast(msg, false);
                        }
                        Err(err) => {
                            let is_zh = self.core.borrow().is_zh();
                            let msg = if is_zh {
                                format!("应用便携 ZIP 更新失败（已回滚）：{err}")
                            } else {
                                format!("Failed to apply portable ZIP update (rolled back): {err}")
                            };
                            self.send_toast(msg, true);
                        }
                    }
                }
                HostEffect::ExecuteQuickSwitch {
                    dialog,
                    path,
                    is_dir,
                } => {
                    self.execute_quick_switch_effect(&dialog, &path, is_dir);
                }
                HostEffect::StartPanelDrag => self.start_panel_drag(),
                HostEffect::ResetPanelPosition => self.reset_panel_position(),
                HostEffect::StartFileDrag { path } => self.start_file_drag(&path),
                HostEffect::StartFilesDrag { paths } => self.start_files_drag(&paths),
                HostEffect::RunClipboardOcr {
                    clip_id,
                    image_path,
                } => {
                    self.spawn_clipboard_ocr(clip_id, image_path);
                }
                HostEffect::RunBackgroundClipboardOcr {
                    clip_id,
                    image_path,
                } => {
                    self.enqueue_background_clipboard_ocr(clip_id, image_path);
                }
                HostEffect::ScheduleClipboardEnrichedSearch {
                    generation,
                    vectors_db,
                    request,
                } => {
                    self.schedule_clipboard_enriched_search(generation, vectors_db, request);
                }
                HostEffect::ScheduleClipboardBackfill(plan) => {
                    self.spawn_clipboard_backfill(plan);
                }
                HostEffect::IndexClipboardTexts { vectors_db, items } => {
                    let engine = self.core.borrow().engine().clone();
                    let _ = std::thread::Builder::new()
                        .name("lumen-win-clip-embed-text".to_string())
                        .spawn(move || {
                            let _ =
                                engine.index_clipboard_texts_background(&vectors_db, &items, 16);
                        });
                }
                HostEffect::IndexClipboardImages { vectors_db, items } => {
                    let engine = self.core.borrow().engine().clone();
                    let _ = std::thread::Builder::new()
                        .name("lumen-win-clip-embed-img".to_string())
                        .spawn(move || {
                            let _ =
                                engine.index_clipboard_images_background(&vectors_db, &items, 4);
                        });
                }
                HostEffect::ExecuteBrowserTabAction { action, target } => {
                    self.spawn_browser_tab_action(action, target);
                }
            }
        }
    }

    fn schedule_clipboard_enriched_search(
        &self,
        generation: u64,
        vectors_db: PathBuf,
        request: lumen::clipboard_index::ClipboardEnrichedRequest,
    ) {
        self.clipboard_enriched_gen
            .store(generation, Ordering::Release);
        {
            let (lock, cvar) = &*self.pending_clipboard_enriched;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(ClipboardEnrichedJob {
                generation,
                vectors_db,
                request,
            });
            cvar.notify_all();
        }
        if !self.clipboard_enriched_worker_started.replace(true) {
            let pending = Arc::clone(&self.pending_clipboard_enriched);
            let latest_gen = Arc::clone(&self.clipboard_enriched_gen);
            let shutdown_flag = Arc::clone(&self.shutdown_flag);
            let engine = self.core.borrow().engine().clone();
            let tx = self.aux_tx.clone();
            let hwnd_raw = self.hwnd.get();
            let _ = std::thread::Builder::new()
                .name("lumen-win-clip-enriched".to_string())
                .spawn(move || {
                    const DEBOUNCE: Duration = Duration::from_millis(120);
                    loop {
                        let job = {
                            let (lock, cvar) = &*pending;
                            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                            loop {
                                if shutdown_flag.load(Ordering::Acquire) {
                                    return;
                                }
                                if let Some(next) = guard.take() {
                                    break next;
                                }
                                guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                            }
                        };
                        // Debounce 120ms so rapid typing supersedes intermediate clipboard queries.
                        let (lock, cvar) = &*pending;
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        let mut current = job;
                        loop {
                            if shutdown_flag.load(Ordering::Acquire) {
                                return;
                            }
                            let (next_guard, wait_res) = cvar
                                .wait_timeout(guard, DEBOUNCE)
                                .unwrap_or_else(|e| e.into_inner());
                            guard = next_guard;
                            if let Some(newer) = guard.take() {
                                current = newer;
                                continue;
                            }
                            if wait_res.timed_out() {
                                break;
                            }
                        }
                        drop(guard);
                        if shutdown_flag.load(Ordering::Acquire)
                            || latest_gen.load(Ordering::Acquire) != current.generation
                        {
                            continue;
                        }
                        let hits = engine
                            .search_clipboard_enriched(&current.vectors_db, &current.request)
                            .unwrap_or_default();
                        if !shutdown_flag.load(Ordering::Acquire)
                            && latest_gen.load(Ordering::Acquire) == current.generation
                        {
                            let _ = tx.send(AuxHostEvent::ClipboardEnrichedSearchFinished {
                                generation: current.generation,
                                hits,
                            });
                            post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                        }
                    }
                });
        }
    }

    fn spawn_clipboard_backfill(&self, plan: ClipboardBackfillPlan) {
        for ocr in plan.ocr_items {
            self.enqueue_background_clipboard_ocr(ocr.id, ocr.image_path);
        }
        let total = plan.text_items.len() + plan.image_items.len();
        if total == 0 {
            return;
        }
        let engine = self.core.borrow().engine().clone();
        let shutdown_flag = Arc::clone(&self.shutdown_flag);
        let cancel = plan.cancel;
        let vectors_db = plan.vectors_db;
        let text_items = plan.text_items;
        let image_items = plan.image_items;
        let tx = self.aux_tx.clone();
        let hwnd_raw = self.hwnd.get();
        let spawn_res = std::thread::Builder::new()
            .name("lumen-win-clip-backfill".to_string())
            .spawn(move || {
                let mut indexed = 0usize;
                for chunk in text_items.chunks(16) {
                    if shutdown_flag.load(Ordering::Acquire)
                        || cancel.load(Ordering::Acquire)
                        || engine.is_gemma_stop_requested()
                    {
                        break;
                    }
                    match engine.index_clipboard_texts_background(&vectors_db, chunk, 16) {
                        Ok(written) => {
                            indexed = indexed.saturating_add(chunk.len()).min(total);
                            if written > 0 && !shutdown_flag.load(Ordering::Acquire) {
                                let _ = tx.send(AuxHostEvent::ClipboardBackfillProgress(
                                    ClipboardBackfillProgress {
                                        indexed,
                                        total,
                                        done: false,
                                    },
                                ));
                                post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                            }
                        }
                        Err(_) => break,
                    }
                }
                for chunk in image_items.chunks(4) {
                    if shutdown_flag.load(Ordering::Acquire)
                        || cancel.load(Ordering::Acquire)
                        || engine.is_gemma_stop_requested()
                    {
                        break;
                    }
                    match engine.index_clipboard_images_background(&vectors_db, chunk, 4) {
                        Ok(written) => {
                            indexed = indexed.saturating_add(chunk.len()).min(total);
                            if written > 0 && !shutdown_flag.load(Ordering::Acquire) {
                                let _ = tx.send(AuxHostEvent::ClipboardBackfillProgress(
                                    ClipboardBackfillProgress {
                                        indexed,
                                        total,
                                        done: false,
                                    },
                                ));
                                post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                            }
                        }
                        Err(_) => break,
                    }
                }
                if !shutdown_flag.load(Ordering::Acquire) {
                    let _ = tx.send(AuxHostEvent::ClipboardBackfillProgress(
                        ClipboardBackfillProgress {
                            indexed,
                            total,
                            done: true,
                        },
                    ));
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                }
            });
        if spawn_res.is_err() && !self.shutdown_flag.load(Ordering::Acquire) {
            let _ = self.aux_tx.send(AuxHostEvent::ClipboardBackfillProgress(
                ClipboardBackfillProgress {
                    indexed: 0,
                    total,
                    done: true,
                },
            ));
            post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
        }
    }

    fn enqueue_background_clipboard_ocr(&self, clip_id: String, image_path: PathBuf) {
        {
            let (lock, cvar) = &*self.pending_clipboard_bg_ocr;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            if guard.iter().any(|(existing_id, _)| existing_id == &clip_id) {
                return;
            }
            if guard.len() >= 256 {
                guard.pop_front();
            }
            guard.push_back((clip_id, image_path));
            cvar.notify_one();
        }
        if !self.clipboard_bg_ocr_worker_started.replace(true) {
            let queue = Arc::clone(&self.pending_clipboard_bg_ocr);
            let shutdown_flag = Arc::clone(&self.shutdown_flag);
            let tx = self.aux_tx.clone();
            let hwnd_raw = self.hwnd.get();
            let _ = std::thread::Builder::new()
                .name("lumen-win-clip-bg-ocr".to_string())
                .spawn(move || {
                    loop {
                        let (clip_id, image_path) = {
                            let (lock, cvar) = &*queue;
                            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                            loop {
                                if shutdown_flag.load(Ordering::Acquire) {
                                    return;
                                }
                                if let Some(next) = guard.pop_front() {
                                    break next;
                                }
                                guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                            }
                        };
                        if shutdown_flag.load(Ordering::Acquire) {
                            return;
                        }
                        // Strict zero-hydration guard before reading image bytes on background thread.
                        if is_path_cloud_placeholder_or_disallowed(&image_path)
                            || !crate::paths::is_regular_non_reparse_file(&image_path)
                        {
                            continue;
                        }
                        let result = std::fs::read(&image_path)
                            .map_err(|e| e.to_string())
                            .and_then(|bytes| {
                                lumen::ocr_image_bytes(&bytes).map_err(|e| e.to_string())
                            });
                        if !shutdown_flag.load(Ordering::Acquire) {
                            let _ = tx.send(AuxHostEvent::BackgroundClipboardOcrFinished {
                                clip_id,
                                result,
                            });
                            post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                        }
                    }
                });
        }
    }

    fn shutdown(&self) {
        if self.shutting_down.replace(true) {
            return;
        }
        self.shutdown_flag.store(true, Ordering::Release);
        self.webview_idle.borrow_mut().on_shutdown();
        self.cancel_prewarm_timer();
        if let Some(wake_id) = self.pending_wake_id.take() {
            self.core
                .borrow_mut()
                .wake_telemetry_mut()
                .cancel_pending(Some(wake_id));
        }
        *self.low_memory_watcher.borrow_mut() = None;
        self.pending_search.1.notify_all();
        self.pending_preview_render.1.notify_all();
        self.pending_clipboard_enriched.1.notify_all();
        self.pending_clipboard_bg_ocr.1.notify_all();
        self.pending_show_probe.1.notify_all();
        let hook_raw = self.win_event_hook.replace(0);
        if hook_raw != 0 {
            unsafe {
                let _ = UnhookWinEvent(HWINEVENTHOOK(hook_raw as *mut core::ffi::c_void));
            }
        }
        {
            let mut core = self.core.borrow_mut();
            core.cancel_preview_hydration();
            core.cancel_preview_render();
            core.cancel_clipboard_backfill();
            core.next_search_gen();
            core.cancel_ai_prompt();
            core.shutdown_agent_runtime();
            let _ = core.flush_clipboard_persistence();
            core.gemma_cancel.store(true, Ordering::Release);
            core.update_cancel.store(true, Ordering::Release);
        }
        self.tray.borrow_mut().remove();
        self.quicklook_hook.borrow_mut().uninstall();
        if let Some(mut rec) = self.hotkey_recorder.borrow_mut().take() {
            rec.uninstall();
        }
        if let Some(mut hk) = self.hotkey.borrow_mut().take() {
            hk.unregister();
        }
        if let Some(mut chk) = self.clipboard_hotkey.borrow_mut().take() {
            chk.unregister();
        }
        self.agent_window.close_and_destroy();
        self.settings_window.close_and_destroy();
        self.feedback_hud.borrow_mut().close_and_destroy();
        let floating_wv = self.floating_webview.borrow_mut().take();
        if let Some(mut wv) = floating_wv {
            wv.close();
        }
        let main_wv = self.main_webview.borrow_mut().take();
        if let Some(mut wv) = main_wv {
            wv.close();
        }
        crate::webview::clear_pdf_deferral_dispatcher_on_current_thread();
        if let Some(fh) = self.floating_hwnd() {
            unsafe {
                let _ = DestroyWindow(fh);
            }
        }
        if let Some(mh) = self.main_hwnd() {
            unsafe {
                let _ = KillTimer(Some(mh), DEVICE_CHANGE_TIMER_ID);
                let _ = KillTimer(Some(mh), IDLE_SUSPEND_TIMER_ID);
                let _ = KillTimer(Some(mh), CLIPBOARD_DEBOUNCE_TIMER_ID);
                let _ = KillTimer(Some(mh), AUTO_UPDATE_TIMER_ID);
                let _ = KillTimer(Some(mh), PREWARM_TIMER_ID);
                let _ = KillTimer(Some(mh), FOCUS_RETRY_TIMER_ID);
                let _ = RemoveClipboardFormatListener(mh);
                let _ = DestroyWindow(mh);
            }
        }
    }
}

struct ThreadAttachGuard {
    current_tid: u32,
    target_tid: u32,
    attached: bool,
}

impl ThreadAttachGuard {
    fn attach(target_hwnd: HWND) -> Self {
        let current_tid = unsafe { GetCurrentThreadId() };
        let target_tid = if target_hwnd.0.is_null() {
            0
        } else {
            unsafe { GetWindowThreadProcessId(target_hwnd, None) }
        };
        let attached = target_tid != 0
            && target_tid != current_tid
            && unsafe { AttachThreadInput(current_tid, target_tid, true) }.as_bool();
        Self {
            current_tid,
            target_tid,
            attached,
        }
    }
}

impl Drop for ThreadAttachGuard {
    fn drop(&mut self) {
        if self.attached {
            unsafe {
                let _ = AttachThreadInput(self.current_tid, self.target_tid, false);
            }
        }
    }
}

/// Shows the launcher window and acquires foreground focus reliably across both normal `WM_HOTKEY`
/// wakes and `WH_KEYBOARD_LL` / tray / async cold-start wakes.
///
/// Returns `true` when the fast path did not immediately win foreground and the `AttachThreadInput`
/// fallback was attempted. Fails safely without synthetic key injection if blocked by UIPI.
fn acquire_launcher_foreground(hwnd: HWND) -> bool {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        if GetForegroundWindow() == hwnd {
            return false;
        }
        let fg = GetForegroundWindow();
        let _attach = if !fg.0.is_null() && fg != hwnd {
            Some(ThreadAttachGuard::attach(fg))
        } else {
            None
        };
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetActiveWindow(hwnd);
    }
    true
}

fn format_tray_tooltip(status: &IndexStatusView, is_zh: bool) -> String {
    if !status.file_indexing_enabled {
        if is_zh {
            "Lumen (文件索引已关闭)".to_string()
        } else {
            "Lumen (File indexing off)".to_string()
        }
    } else if status.indexing {
        if is_zh {
            "Lumen (正在索引…)".to_string()
        } else {
            "Lumen (Indexing...)".to_string()
        }
    } else if is_zh {
        format!("Lumen (已索引 {} 项)", status.total_items)
    } else {
        format!("Lumen ({} items)", status.total_items)
    }
}

pub fn run_desktop_shell(start_hidden: bool) -> Result<()> {
    let Some(_instance_guard) = SingleInstanceGuard::acquire()? else {
        if let Ok(existing) = unsafe { FindWindowW(MAIN_CLASS_NAME, MAIN_WINDOW_TITLE) }
            && !existing.0.is_null()
        {
            unsafe {
                let _ = PostMessageW(Some(existing), WM_APP_SHOW_EXISTING, WPARAM(0), LPARAM(0));
            }
        }
        return Ok(());
    };

    let _ = enable_per_monitor_dpi();
    let _ole = OleStaGuard::enter()?;

    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW)? };
    let app_icon_big = load_embedded_app_icon(false).unwrap_or_default();
    let app_icon_small = load_embedded_app_icon(true).unwrap_or_default();
    let dark_mode = is_dark_mode_enabled();
    let bg_color = if dark_mode {
        COLORREF(0x0018_1B1C)
    } else {
        COLORREF(0x00EC_F3F7)
    };
    let bg_brush = BrushGuard(unsafe { CreateSolidBrush(bg_color) });

    let main_cls = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(main_wnd_proc),
        hInstance: hinstance,
        hIcon: app_icon_big,
        hCursor: cursor,
        hbrBackground: bg_brush.0,
        lpszClassName: MAIN_CLASS_NAME,
        hIconSm: app_icon_small,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&main_cls) } == 0 {
        return Err(windows::core::Error::from_thread().into());
    }

    let float_cls = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(floating_wnd_proc),
        hInstance: hinstance,
        hIcon: app_icon_big,
        hCursor: cursor,
        hbrBackground: bg_brush.0,
        lpszClassName: FLOATING_CLASS_NAME,
        hIconSm: app_icon_small,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&float_cls) } == 0 {
        return Err(windows::core::Error::from_thread().into());
    }

    let settings_path = WinSettings::default_path();
    let settings = WinSettings::load(&settings_path).unwrap_or_default();
    let engine = EngineHandle::open_with_indexing(
        &crate::paths::database_path(),
        settings.file_indexing_enabled,
    )?;
    let locale = settings.locale.clone().unwrap_or_else(detect_user_locale);
    let startup_bookmarks_enabled = settings.bookmarks_enabled;
    let startup_scripts_enabled = settings.scripts_enabled;
    let startup_scripts_folder = settings.scripts_folder.clone();

    let core = HostCore::new_deferred_discovery(
        engine.clone(),
        settings,
        settings_path,
        Box::new(crate::quick_switch::Win32DialogAdapter),
        dark_mode,
        locale,
    );
    let effective_dark = core.effective_dark_mode();

    let (inbound_tx, inbound_rx) = mpsc::channel();
    let (preview_tx, preview_rx) = mpsc::channel();
    let (search_tx, search_rx) = mpsc::channel();
    let (show_probe_tx, show_probe_rx) = mpsc::channel();
    let (ai_tx, ai_rx) = mpsc::channel();
    let (agent_tx, agent_rx) = mpsc::channel();
    let (script_tx, script_rx) = mpsc::channel();
    let (aux_tx, aux_rx) = mpsc::channel();
    let _user_data_dir_init = crate::webview::default_user_data_dir();

    let runtime = Rc::new(ShellRuntime {
        hwnd: Cell::new(0),
        floating_hwnd: Cell::new(0),
        floating_owner: Cell::new(None),
        floating_showing: Cell::new(false),
        win_event_hook: Cell::new(0),
        quicklook_hook: RefCell::new(QuickLookHook::new()),
        core: RefCell::new(core),
        shared_webview_env: RefCell::new(None),
        main_webview: RefCell::new(None),
        floating_webview: RefCell::new(None),
        webview_idle: RefCell::new(crate::webview::WebViewIdleLifecycle::new()),
        low_memory_watcher: RefCell::new(None),
        pending_wake_id: Cell::new(None),
        pending_fayt: RefCell::new(None),
        settings_window: SettingsWindow::new(),
        agent_window: AgentWindow::new(),
        agent_rx,
        agent_tx,
        active_quick_agent_run: RefCell::new(None),
        tray: RefCell::new(TrayController::new()),
        returning_to_history: Cell::new(false),
        hotkey: RefCell::new(None),
        clipboard_hotkey: RefCell::new(None),
        tiling_hotkeys: RefCell::new(std::collections::HashMap::new()),
        hotkey_recorder: RefCell::new(None),
        window_controller: RefCell::new(WindowController::new()),
        inbound_rx,
        inbound_tx: inbound_tx.clone(),
        preview_rx,
        preview_tx,
        search_rx,
        search_tx,
        pending_search: Arc::default(),
        pending_preview_render: Arc::new((Mutex::new(None), Condvar::new())),
        pending_clipboard_enriched: Arc::new((Mutex::new(None), Condvar::new())),
        clipboard_enriched_gen: Arc::new(AtomicU64::new(0)),
        clipboard_enriched_worker_started: Cell::new(false),
        pending_clipboard_bg_ocr: Arc::new((
            Mutex::new(std::collections::VecDeque::new()),
            Condvar::new(),
        )),
        clipboard_bg_ocr_worker_started: Cell::new(false),
        show_probe_rx,
        show_probe_tx,
        pending_show_probe: Arc::new((Mutex::new(ShowProbeQueue::default()), Condvar::new())),
        ai_rx,
        ai_tx,
        script_rx,
        script_tx,
        aux_rx,
        aux_tx,
        bookmarks_refreshing: Cell::new(false),
        currency_refreshing: Cell::new(false),
        gemma_warming: Cell::new(false),
        volumes_refreshing: Cell::new(false),
        settings_probes_refreshing: Cell::new(false),
        engine_event_pending: Arc::new(AtomicBool::new(false)),
        engine_events: Arc::new(AtomicU8::new(0)),
        last_engine_indexing: Cell::new(false),
        last_bookmarks_refresh: Cell::new(None),
        last_shown_at: Cell::new(None),
        last_inactive_hide_at: Cell::new(None),
        acquiring_foreground: Cell::new(false),
        clipboard_coalescer: RefCell::new(ClipboardUpdateCoalescer::default()),
        feedback_hud: RefCell::new(crate::feedback_hud::FeedbackHud::new()),
        last_active_hotkey: Cell::new(None),
        last_active_clipboard_hotkey: Cell::new(None),
        last_active_tiling_hotkeys: RefCell::new(std::collections::HashMap::new()),
        user_data_dir: _user_data_dir_init.clone(),
        dragging_panel: Cell::new(false),
        dragging_file: Cell::new(false),
        repositioning_panel: Cell::new(false),
        display_keys: RefCell::new(Default::default()),
        main_backdrop_active: Cell::new(false),
        shutting_down: Cell::new(false),
        quitting: Cell::new(false),
        shutdown_flag: Arc::new(AtomicBool::new(false)),
    });

    let runtime_ptr = Rc::as_ptr(&runtime) as *const core::ffi::c_void;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            MAIN_CLASS_NAME,
            MAIN_WINDOW_TITLE,
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            PanelGeometry::DEFAULT_WIDTH,
            PanelGeometry::HEADER_HEIGHT + PanelGeometry::FOOTER_HEIGHT,
            None,
            None,
            Some(hinstance),
            Some(runtime_ptr),
        )?
    };
    runtime.hwnd.set(hwnd.0 as isize);
    *runtime.low_memory_watcher.borrow_mut() = LowMemoryWatcher::register(hwnd.0 as isize);
    runtime
        .settings_window
        .set_aux_hidden_msg(WM_APP_AUX_WINDOW_HIDDEN);
    runtime
        .agent_window
        .set_aux_hidden_msg(WM_APP_AUX_WINDOW_HIDDEN);
    let backdrop_active = apply_window_theme_and_corners(hwnd, effective_dark);
    runtime.main_backdrop_active.set(backdrop_active);
    runtime
        .core
        .borrow_mut()
        .set_backdrop_active(backdrop_active);

    let _ = unsafe { AddClipboardFormatListener(hwnd) };

    // Track non-Lumen/non-taskbar foreground windows so tray clicks retain Quick Switch & selection targets.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    if !hook.is_invalid() {
        runtime.win_event_hook.set(hook.0 as isize);
    }

    // Install system tray icon and global hotkey.
    runtime.tray.borrow_mut().install(hwnd, WM_APP_TRAY)?;
    {
        let is_zh = runtime.core.borrow().is_zh();
        let idx_status = runtime.core.borrow().engine().cached_status();
        let tip = format_tray_tooltip(&idx_status, is_zh);
        runtime.tray.borrow().update_tooltip(&tip);
    }
    let hotkey_cfg = runtime.core.borrow().hotkey_config();
    runtime.register_hotkey(hotkey_cfg);
    let clip_hotkey_cfg = runtime.core.borrow().clipboard_hotkey_config();
    if let Some(clip_hotkey_cfg) = clip_hotkey_cfg {
        runtime.register_clipboard_hotkey(Some(clip_hotkey_cfg));
    }
    let startup_tiling_hotkeys = runtime
        .core
        .borrow()
        .tiling_hotkeys_config()
        .configured_entries();
    for (action, cfg) in startup_tiling_hotkeys {
        runtime.register_tiling_hotkey(action, Some(cfg));
    }
    let initial_clip_expiry = runtime.core.borrow().next_clipboard_expiry_ms();
    runtime.arm_clipboard_expiry_timer(initial_clip_expiry);
    let hook_needed = {
        let core = runtime.core.borrow();
        let s = core.settings();
        s.explorer_quicklook_enabled || s.explorer_fayt_enabled
    };
    if hook_needed {
        runtime.sync_quicklook_hook(true);
    }

    // Defer WebView2 creation when launched with `--background` / `--hidden` so cold login stays lightweight;
    // otherwise eagerly initialize the shared environment + launcher WebView2 surface.
    if !start_hidden && let Err(err) = runtime.ensure_main_webview() {
        let is_zh = runtime.core.borrow().is_zh();
        show_fatal_error_dialog(Some(hwnd), is_zh, &err);
        runtime.shutdown();
        return Err(err);
    }

    // Start persistent Lane 2 search worker, async preview worker, and serial show-probe worker.
    runtime.spawn_search_worker();
    runtime.spawn_preview_worker();
    runtime.spawn_show_probe_worker();

    // Kick off incremental background clipboard backfill (OCR + text/image vectors) if needed.
    // Drop the `RefMut<HostCore>` before `execute_effects` because `spawn_clipboard_backfill`
    // borrows `runtime.core`.
    if let Some(backfill) = super::take_startup_clipboard_backfill(&runtime.core) {
        runtime.execute_effects(vec![backfill]);
    }

    // Start in-process background scanner + watcher notifying UI thread via coalesced PostMessageW.
    let hwnd_raw = hwnd.0 as isize;
    {
        let pending = Arc::clone(&runtime.engine_event_pending);
        let events = Arc::clone(&runtime.engine_events);
        engine.ensure_background_watch(move |event: EngineEvent| {
            post_engine_event(&pending, &events, hwnd_raw, event);
        });
    }

    // Discover apps, bookmarks, scripts, and initial settings probes off the UI thread.
    {
        let tx = runtime.aux_tx.clone();
        let stop = Arc::clone(&runtime.shutdown_flag);
        let startup_engine = engine.clone();
        let gemma_home_dir = runtime.core.borrow().gemma_home_dir();
        let _ = std::thread::Builder::new()
            .name("lumen-win-startup".to_string())
            .spawn(move || {
                let _com = ComStaGuard::enter().ok();
                if stop.load(Ordering::Acquire) {
                    return;
                }
                let apps = AppCatalog::discover();
                if stop.load(Ordering::Acquire) {
                    return;
                }
                let _ = tx.send(AuxHostEvent::AppsDiscovered(apps));
                post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);

                if startup_bookmarks_enabled && !stop.load(Ordering::Acquire) {
                    let mut lib = BookmarkLibrary::new(true);
                    lib.refresh_if_needed();
                    if !stop.load(Ordering::Acquire) {
                        let _ = tx.send(AuxHostEvent::BookmarksUpdated(lib));
                        post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                    }
                }

                if startup_scripts_enabled && !stop.load(Ordering::Acquire) {
                    let scripts = ScriptCatalog::scan(startup_scripts_folder.as_deref());
                    if !stop.load(Ordering::Acquire) {
                        let _ = tx.send(AuxHostEvent::ScriptsLoaded(scripts));
                        post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                    }
                }

                if !stop.load(Ordering::Acquire) {
                    let mft_volumes = detect_ntfs_volumes();
                    let ocr_languages = lumen::available_ocr_languages();
                    let gemma_home = inspect_gemma_home(&gemma_home_dir);
                    let gemma_counts = startup_engine.gemma_coverage_counts();
                    let external_volumes = startup_engine.list_external_volumes();
                    let _ = startup_engine.refresh_cached_scope_view();
                    let _ = tx.send(AuxHostEvent::SettingsProbesReady {
                        mft_volumes,
                        ocr_languages,
                        gemma_home,
                        gemma_counts,
                        external_volumes,
                    });
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                }
            });
    }

    // Show panel initially unless launched with `--background` / `--hidden`.
    // In background mode, arm a single delayed idle prewarm timer so login stays lightweight
    // while avoiding a cold WebView2 creation wait on the first hotkey wake.
    if start_hidden {
        runtime.schedule_background_prewarm();
    } else {
        runtime.show_panel();
    }

    // Schedule a single delayed (~5s) silent update check via a zero-wakeup Win32 one-shot timer
    // instead of keeping a background thread sleeping in a polling loop.
    let auto_check_updates = runtime.core.borrow().settings().auto_check_updates;
    if auto_check_updates {
        unsafe {
            let _ = SetTimer(Some(hwnd), AUTO_UPDATE_TIMER_ID, AUTO_UPDATE_DELAY_MS, None);
        }
    }

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0).as_bool() } {
        if msg.message == WM_KEYDOWN
            && (msg.wParam.0 == VK_UP.0 as usize || msg.wParam.0 == VK_DOWN.0 as usize)
            && let Some(fh) = runtime.floating_hwnd()
            && (msg.hwnd == fh || unsafe { IsChild(fh, msg.hwnd).as_bool() })
            && !runtime
                .core
                .try_borrow()
                .map(|c| c.floating_preview_from_explorer())
                .unwrap_or(false)
            && unsafe {
                GetAsyncKeyState(i32::from(VK_CONTROL.0)) >= 0
                    && GetAsyncKeyState(i32::from(VK_MENU.0)) >= 0
                    && GetAsyncKeyState(i32::from(VK_SHIFT.0)) >= 0
            }
        {
            let delta = if msg.wParam.0 == VK_UP.0 as usize {
                -1
            } else {
                1
            };
            runtime
                .core
                .borrow_mut()
                .set_settings_window_visible(runtime.settings_window.is_visible());
            let effects = runtime
                .core
                .borrow_mut()
                .handle_ui_message(UiToHost::MoveSelection { delta });
            runtime.execute_effects(effects);
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    runtime.shutdown();
    Ok(())
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const ShellRuntime;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    unsafe { Rc::increment_strong_count(ptr) };
    let runtime = unsafe { Rc::from_raw(ptr) };

    let result = handle_main_message(&runtime, hwnd, msg, wparam, lparam);

    if msg == WM_NCDESTROY {
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
        runtime.hwnd.set(0);
    }
    result
}

fn handle_main_message(
    runtime: &Rc<ShellRuntime>,
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            let t0 = Instant::now();
            if wparam.0 == HOTKEY_ID as usize {
                runtime.toggle_panel_with_t0(t0);
            } else if wparam.0 == CLIPBOARD_HOTKEY_ID as usize {
                runtime.toggle_clipboard_panel_with_t0(t0);
            } else if let Some(tiling_action) = tiling_action_from_hotkey_id(wparam.0 as i32) {
                runtime.execute_tiling_hotkey(tiling_action);
            }
            LRESULT(0)
        }
        WM_APP_WIN_TAP_HOTKEY => {
            runtime.toggle_panel_with_t0(Instant::now());
            LRESULT(0)
        }
        WM_APP_WIN_TAP_RECORDED => {
            let vk = wparam.0 as u32;
            *runtime.hotkey_recorder.borrow_mut() = None;
            if runtime.settings_window.is_visible() {
                let effects = runtime
                    .core
                    .borrow_mut()
                    .handle_ui_message(UiToHost::SetHotKey {
                        modifiers: 0,
                        vk,
                        double_tap: None,
                    });
                runtime.execute_effects(effects);
            } else {
                let effects = runtime
                    .core
                    .borrow_mut()
                    .handle_ui_message(UiToHost::SetHotKeyRecording { active: false });
                runtime.execute_effects(effects);
            }
            LRESULT(0)
        }
        WM_CLIPBOARDUPDATE => {
            runtime.schedule_clipboard_update(hwnd);
            LRESULT(0)
        }
        WM_APP_LOW_MEMORY => {
            if let Some(watcher) = runtime.low_memory_watcher.borrow_mut().as_mut() {
                watcher.on_notified();
            }
            if !runtime.shutting_down.get() {
                let snap = runtime.visibility_snapshot();
                let plan = runtime.webview_idle.borrow_mut().on_low_memory(snap);
                if plan.cancel_prewarm_timer {
                    runtime.cancel_prewarm_timer();
                }
                if plan.set_low_memory
                    && let Some(wv) = runtime.main_webview.borrow().as_ref()
                {
                    let _ = wv.set_low_memory_target();
                }
                if plan.trigger_suspend_now {
                    runtime.run_idle_suspend_actions(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_APP_SHOW_EXISTING => {
            runtime.show_panel_with_t0(Instant::now());
            LRESULT(0)
        }
        WM_APP_TRAY => {
            let event = (lparam.0 as u32) & 0xFFFF;
            if event == WM_RBUTTONUP {
                runtime.last_inactive_hide_at.set(None);
            } else if event == WM_LBUTTONUP || event == TRAY_NIN_SELECT {
                if let Some(hidden_at) = runtime.last_inactive_hide_at.get()
                    && hidden_at.elapsed() <= Duration::from_millis(250)
                {
                    runtime.last_inactive_hide_at.set(None);
                    return LRESULT(0);
                }
                runtime.last_inactive_hide_at.set(None);
                if event == TRAY_NIN_SELECT {
                    runtime.show_panel();
                    return LRESULT(0);
                }
            }
            let tray_state = {
                let core = runtime.core.borrow();
                let idx_status = core.engine().cached_status();
                let mut st = build_tray_menu_state(core.is_zh(), &idx_status, core.update_status());
                st.locale = Some(core.locale().to_string());
                st
            };
            runtime
                .tray
                .borrow()
                .handle_callback_with_state(hwnd, lparam, &tray_state);
            LRESULT(0)
        }
        WM_APP_QUICKLOOK_TRIGGER => {
            let generation = wparam.0;
            let request = quicklook::probe_owner(generation);
            if generation != 0 && request.is_none() {
                return LRESULT(0);
            }
            let floating_visible = runtime
                .floating_hwnd()
                .is_some_and(|fh| unsafe { IsWindowVisible(fh).as_bool() });
            let from_explorer = runtime
                .core
                .try_borrow()
                .map(|c| c.floating_preview_from_explorer())
                .unwrap_or(false);
            if floating_visible && from_explorer {
                runtime.hide_floating_preview(true);
                return LRESULT(0);
            }
            if let Some(owner) = request {
                runtime.schedule_quicklook_probe(QuickLookProbeJob { generation, owner });
            }
            LRESULT(0)
        }
        WM_APP_QUICKLOOK_NAV => {
            let delta = wparam.0 as isize as i32;
            if delta != 0 {
                let effects = runtime
                    .core
                    .borrow_mut()
                    .handle_ui_message(UiToHost::NavigateFloatingPreview { delta });
                runtime.execute_effects(effects);
            }
            LRESULT(0)
        }
        WM_APP_EXPLORER_FAYT => {
            let fg_hwnd = wparam.0 as isize;
            let tab_hwnd = lparam.0;
            runtime.handle_explorer_fayt_trigger(fg_hwnd, tab_hwnd);
            LRESULT(0)
        }
        WM_APP_WEB_MESSAGE => {
            runtime.drain_inbound_messages();
            LRESULT(0)
        }
        WM_APP_PREVIEW_EVENT => {
            runtime.drain_preview_events();
            LRESULT(0)
        }
        WM_APP_AI_EVENT => {
            runtime.drain_ai_events();
            LRESULT(0)
        }
        WM_APP_AGENT_EVENT => {
            runtime.drain_agent_events();
            LRESULT(0)
        }
        WM_APP_SHOW_PROBE_EVENT => {
            runtime.drain_show_probe_events();
            LRESULT(0)
        }
        WM_APP_SCRIPT_EVENT => {
            runtime.drain_script_events();
            LRESULT(0)
        }
        WM_APP_AUX_EVENT => {
            runtime.drain_aux_events();
            LRESULT(0)
        }
        WM_APP_AUX_WINDOW_HIDDEN => {
            runtime.note_aux_window_hidden();
            LRESULT(0)
        }
        WM_APP_SUSPEND_RESULT => {
            let succeeded = wparam.0 != 0;
            if !runtime.shutting_down.get() {
                let snap = runtime.visibility_snapshot();
                let actions = runtime
                    .webview_idle
                    .borrow_mut()
                    .on_try_suspend_completed(succeeded, snap);
                if actions.resume_main_immediately
                    && let Some(wv) = runtime.main_webview.borrow().as_ref()
                {
                    let _ = wv.resume();
                    let _ = wv.set_visible(true);
                    let _ = wv.set_normal_memory_target();
                    let _ = wv.focus();
                }
                if actions.trim_webview_working_sets
                    && let Some(env) = runtime.shared_webview_env.borrow().as_ref()
                {
                    let _ = env.trim_process_working_sets();
                }
                if let Some(delay_ms) = actions.rearm_timer_ms {
                    runtime.arm_idle_timer(delay_ms);
                }
            }
            LRESULT(0)
        }
        WM_APP_SEARCH_EVENT => {
            runtime.drain_search_events();
            LRESULT(0)
        }
        WM_APP_ENGINE_EVENT => {
            runtime.engine_event_pending.store(false, Ordering::Release);
            let event_flags = runtime.engine_events.swap(0, Ordering::AcqRel);
            let idx_status = runtime.core.borrow().engine().cached_status();
            let is_zh = runtime.core.borrow().is_zh();
            let tip = format_tray_tooltip(&idx_status, is_zh);
            runtime.tray.borrow().update_tooltip(&tip);

            if runtime.settings_window.is_visible() {
                let (semantic_chunks, image_vectors) = {
                    let mut core = runtime.core.borrow_mut();
                    let sem = idx_status
                        .semantic_coverage
                        .as_ref()
                        .map(|c| c.embedded_chunks)
                        .unwrap_or(core.cached_gemma_counts.0);
                    let img = idx_status
                        .image_coverage
                        .as_ref()
                        .map(|c| c.vectors)
                        .unwrap_or(core.cached_gemma_counts.1);
                    core.cached_gemma_counts = (sem, img);
                    (sem, img)
                };
                runtime
                    .settings_window
                    .send_to_ui(&HostToUi::IndexStatusUpdate {
                        index_status: idx_status.clone(),
                        semantic_chunks,
                        image_vectors,
                    });
            }

            let main_visible = runtime
                .main_hwnd()
                .is_some_and(|mh| unsafe { IsWindowVisible(mh).as_bool() });
            if main_visible {
                if !idx_status.indexing {
                    runtime.core.borrow_mut().refresh_results();
                }
                let msg = runtime.core.borrow().state_update_message();
                runtime.send_to_ui(msg);
            }

            if (event_flags & ENGINE_EVENT_FAILED) != 0 {
                let raw_err = idx_status
                    .watcher_error
                    .as_deref()
                    .or(idx_status.message.as_deref())
                    .unwrap_or("");
                let toast_msg = crate::engine::localize_index_error(raw_err, is_zh);
                runtime.send_toast(toast_msg, true);
            }

            let was_indexing = runtime.last_engine_indexing.replace(idx_status.indexing);
            let finished_now = !idx_status.indexing
                && (was_indexing || event_flags & (ENGINE_EVENT_READY | ENGINE_EVENT_FAILED) != 0);
            if finished_now {
                if runtime.settings_window.is_visible() {
                    runtime.push_settings_snapshot();
                }
                runtime.spawn_refresh_settings_probes();
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = (wparam.0 & 0xFFFF) as u16;
            match cmd {
                CMD_TRAY_SHOW => runtime.show_panel(),
                CMD_TRAY_TRANSLATE => {
                    runtime.show_panel();
                    let effects = runtime
                        .core
                        .borrow_mut()
                        .fill_query_from_host("tr ".to_string());
                    runtime.execute_effects(effects);
                }
                CMD_TRAY_SETTINGS => runtime.open_settings_window(None),
                CMD_TRAY_CHECK_UPDATES => {
                    runtime.open_settings_window(Some("about"));
                    let effects = runtime
                        .core
                        .borrow_mut()
                        .handle_ui_message(UiToHost::CheckForUpdates);
                    runtime.execute_effects(effects);
                }
                CMD_TRAY_REINDEX => {
                    let engine = runtime.core.borrow().engine().clone();
                    let hwnd_raw = hwnd.0 as isize;
                    let pending = Arc::clone(&runtime.engine_event_pending);
                    let events = Arc::clone(&runtime.engine_events);
                    engine.trigger_reindex(move |evt| {
                        post_engine_event(&pending, &events, hwnd_raw, evt);
                    });
                }
                CMD_TRAY_QUIT => {
                    runtime.quitting.set(true);
                    runtime.shutdown();
                    unsafe { PostQuitMessage(0) };
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION => {
            if let Ok(mut core) = runtime.core.try_borrow_mut() {
                core.set_ime_composing(true);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_IME_ENDCOMPOSITION => {
            if let Ok(mut core) = runtime.core.try_borrow_mut() {
                core.set_ime_composing(false);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_ERASEBKGND => {
            let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
            let mut rect = RECT::default();
            unsafe {
                let _ = GetClientRect(hwnd, &mut rect);
            }
            if runtime.main_backdrop_active.get() {
                let black = HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0);
                unsafe {
                    let _ = FillRect(hdc, &rect, black);
                }
            } else {
                let dark = runtime
                    .core
                    .try_borrow()
                    .map(|c| c.effective_dark_mode())
                    .unwrap_or(false);
                let color = if dark {
                    COLORREF(0x0018_1B1C)
                } else {
                    COLORREF(0x00EC_F3F7)
                };
                let brush = BrushGuard(unsafe { CreateSolidBrush(color) });
                unsafe {
                    let _ = FillRect(hdc, &rect, brush.0);
                }
            }
            LRESULT(1)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let hdc = BeginPaint(hwnd, &mut ps);
                if !hdc.is_invalid() && runtime.main_backdrop_active.get() {
                    let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
                    let _ = FillRect(hdc, &ps.rcPaint, black);
                }
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let state = (wparam.0 & 0xFFFF) as u32;
            if state == WA_INACTIVE {
                let ime_composing = runtime
                    .core
                    .try_borrow()
                    .map(|core| core.ime_composing())
                    .unwrap_or(false);
                let other = HWND(lparam.0 as *mut core::ffi::c_void);
                let fg = unsafe { GetForegroundWindow() };
                let other_is_null = other.0.is_null();
                let other_is_family = runtime.is_main_or_floating_family(other);
                let fg_is_family = runtime.is_main_or_floating_family(fg);
                let pointer_button_down = unsafe {
                    GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0
                        || GetAsyncKeyState(i32::from(VK_RBUTTON.0)) < 0
                        || GetAsyncKeyState(i32::from(VK_MBUTTON.0)) < 0
                };
                let now = Instant::now();
                let last_shown_at = runtime.last_shown_at.get();
                let acquiring_foreground = runtime.acquiring_foreground.get();
                let should_hide = should_hide_on_inactive(InactiveHideInput {
                    acquiring_foreground,
                    last_shown_at,
                    now,
                    other_is_null,
                    other_is_family,
                    fg_is_family,
                    pointer_button_down,
                    ime_composing,
                    returning_to_history: runtime.returning_to_history.get(),
                    dragging_panel: runtime.dragging_panel.get(),
                    dragging_file: runtime.dragging_file.get(),
                });
                if let Some(shown_at) = last_shown_at {
                    let elapsed = now.saturating_duration_since(shown_at);
                    if elapsed < Duration::from_millis(250)
                        && !other_is_family
                        && !fg_is_family
                        && let Ok(mut core) = runtime.core.try_borrow_mut()
                    {
                        core.record_diagnostic(
                            "INFO",
                            "focus",
                            format!(
                                "early WA_INACTIVE elapsed={}ms hide={} acquiring={} other_null={} ptr_down={}",
                                elapsed.as_millis(),
                                should_hide,
                                acquiring_foreground,
                                other_is_null,
                                pointer_button_down
                            ),
                        );
                    }
                }
                if should_hide {
                    if unsafe { IsWindowVisible(hwnd).as_bool() } {
                        runtime.last_inactive_hide_at.set(Some(now));
                    }
                    runtime.hide_panel();
                } else if !acquiring_foreground
                    && !other_is_family
                    && !fg_is_family
                    && last_shown_at.is_some_and(|shown_at| {
                        now.saturating_duration_since(shown_at)
                            < Duration::from_millis(INACTIVE_HIDE_GRACE_MS)
                    })
                    && fg != hwnd
                {
                    runtime.arm_focus_retry_timer();
                }
            } else if (state == WA_ACTIVE || state == WA_CLICKACTIVE)
                && !runtime.acquiring_foreground.get()
            {
                if let Some(wv) = runtime.main_webview.borrow().as_ref() {
                    let _ = wv.focus();
                }
                runtime.send_to_ui(HostToUi::FocusSearchInput);
            }
            LRESULT(0)
        }
        WM_MOVE => {
            if let Some(wv) = runtime.main_webview.borrow().as_ref() {
                let _ = wv.notify_parent_window_position_changed();
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE
            if msg == WM_DISPLAYCHANGE || wparam.0 == SPI_SETWORKAREA.0 as usize =>
        {
            if msg == WM_DISPLAYCHANGE {
                runtime.display_keys.borrow_mut().clear();
            }
            if unsafe { IsWindowVisible(hwnd).as_bool() } {
                let (key, work, dpi) = window_monitor_info_and_dpi(hwnd);
                runtime.restore_main_on_display(hwnd, &key, work, dpi);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if !runtime.repositioning_panel.get() {
                if lparam.0 != 0 {
                    let _guard = CellFlagGuard::enter(&runtime.repositioning_panel);
                    apply_suggested_rect(hwnd, unsafe { &*(lparam.0 as *const RECT) });
                    if let Some(wv) = runtime.main_webview.borrow().as_ref() {
                        let _ = wv.sync_parent_geometry(hwnd);
                    }
                } else {
                    let (key, work, _) = window_monitor_info_and_dpi(hwnd);
                    runtime.restore_main_on_display(
                        hwnd,
                        &key,
                        work,
                        ((wparam.0 >> 16) as u32).max(96),
                    );
                }
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            if let Some(wv) = runtime.main_webview.borrow().as_ref() {
                let _ = wv.focus();
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let mut rect = RECT::default();
            unsafe {
                let _ = GetClientRect(hwnd, &mut rect);
            }
            if let Some(wv) = runtime.main_webview.borrow().as_ref() {
                let _ = wv.resize(rect.right.max(1), rect.bottom.max(1));
            }
            LRESULT(0)
        }
        WM_DEVICECHANGE => {
            let event = wparam.0 as u32;
            if matches!(
                event,
                DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE | DBT_DEVNODES_CHANGED
            ) {
                unsafe {
                    let _ = KillTimer(Some(hwnd), DEVICE_CHANGE_TIMER_ID);
                    let _ = SetTimer(
                        Some(hwnd),
                        DEVICE_CHANGE_TIMER_ID,
                        DEVICE_CHANGE_DEBOUNCE_MS,
                        None,
                    );
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_TIMER => {
            if wparam.0 == DEVICE_CHANGE_TIMER_ID {
                unsafe {
                    let _ = KillTimer(Some(hwnd), DEVICE_CHANGE_TIMER_ID);
                }
                runtime.spawn_refresh_external_volumes();
                return LRESULT(0);
            }
            if wparam.0 == CLIPBOARD_DEBOUNCE_TIMER_ID {
                unsafe {
                    let _ = KillTimer(Some(hwnd), CLIPBOARD_DEBOUNCE_TIMER_ID);
                }
                runtime.handle_clipboard_update();
                return LRESULT(0);
            }
            if wparam.0 == CLIPBOARD_EXPIRY_TIMER_ID {
                unsafe {
                    let _ = KillTimer(Some(hwnd), CLIPBOARD_EXPIRY_TIMER_ID);
                }
                runtime.handle_clipboard_expiry_tick();
                return LRESULT(0);
            }
            if wparam.0 == AUTO_UPDATE_TIMER_ID {
                unsafe {
                    let _ = KillTimer(Some(hwnd), AUTO_UPDATE_TIMER_ID);
                }
                let (enabled, update_channel) = {
                    let core = runtime.core.borrow();
                    let s = core.settings();
                    (s.auto_check_updates, s.update_channel)
                };
                if enabled && !runtime.shutdown_flag.load(Ordering::Acquire) {
                    let tx = runtime.aux_tx.clone();
                    let stop = Arc::clone(&runtime.shutdown_flag);
                    let hwnd_raw = hwnd.0 as isize;
                    let _ = std::thread::Builder::new()
                        .name("lumen-win-auto-update".to_string())
                        .spawn(move || {
                            if stop.load(Ordering::Acquire) {
                                return;
                            }
                            let outcome = check_for_updates_for_channel(
                                None,
                                env!("CARGO_PKG_VERSION"),
                                update_channel,
                                false,
                            );
                            if !stop.load(Ordering::Acquire) {
                                let _ = tx.send(AuxHostEvent::AutoUpdateCheckCompleted(outcome));
                                post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                            }
                        });
                }
                return LRESULT(0);
            }
            if wparam.0 == PREWARM_TIMER_ID {
                unsafe {
                    let _ = KillTimer(Some(hwnd), PREWARM_TIMER_ID);
                }
                if !runtime.shutting_down.get() {
                    let snap = runtime.visibility_snapshot();
                    let idle_ms = user_idle_duration_ms();
                    let low_memory = runtime.is_low_memory();
                    let action = runtime
                        .webview_idle
                        .borrow_mut()
                        .on_prewarm_timer(snap, idle_ms, low_memory, false);
                    match action {
                        crate::webview::PrewarmTimerAction::Start { generation } => {
                            runtime.start_async_main_webview_init(generation);
                        }
                        crate::webview::PrewarmTimerAction::Reschedule { delay_ms } => {
                            runtime.arm_prewarm_timer(delay_ms);
                        }
                        crate::webview::PrewarmTimerAction::Cancel
                        | crate::webview::PrewarmTimerAction::Noop => {}
                    }
                }
                return LRESULT(0);
            }
            if wparam.0 == IDLE_SUSPEND_TIMER_ID {
                unsafe {
                    let _ = KillTimer(Some(hwnd), IDLE_SUSPEND_TIMER_ID);
                }
                runtime.run_idle_suspend_actions(hwnd);
                return LRESULT(0);
            }
            if wparam.0 == FOCUS_RETRY_TIMER_ID {
                unsafe {
                    let _ = KillTimer(Some(hwnd), FOCUS_RETRY_TIMER_ID);
                }
                if !runtime.shutting_down.get()
                    && unsafe { IsWindowVisible(hwnd).as_bool() && GetForegroundWindow() == hwnd }
                {
                    if let Some(wv) = runtime.main_webview.borrow().as_ref() {
                        let _ = wv.focus();
                    }
                    runtime.send_to_ui(HostToUi::FocusSearchInput);
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_POWERBROADCAST => {
            if wparam.0 == PBT_APMPOWERSTATUSCHANGE
                && let Ok(core) = runtime.core.try_borrow()
            {
                let engine = core.engine().clone();
                drop(core);
                engine.handle_power_status_changed();
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_SETTINGCHANGE => {
            let sys_dark = is_dark_mode_enabled();
            let effective_dark = runtime.core.try_borrow_mut().ok().map(|mut core| {
                core.set_dark_mode(sys_dark);
                core.effective_dark_mode()
            });
            if let Some(effective_dark) = effective_dark {
                let main_backdrop = apply_window_theme_and_corners(hwnd, effective_dark);
                runtime.main_backdrop_active.set(main_backdrop);
                if let Some(wv) = runtime.main_webview.borrow().as_ref() {
                    wv.set_background_mode(main_backdrop, effective_dark);
                }
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, true);
                }
                if let Some(fh) = runtime.floating_hwnd() {
                    apply_window_corners_and_dark_mode(fh, effective_dark);
                }
                if let Some(wv) = runtime.floating_webview.borrow().as_ref() {
                    wv.set_background_mode(false, effective_dark);
                }
                runtime.settings_window.set_dark_mode(effective_dark);
                runtime.agent_window.set_dark_mode(effective_dark);
                let settings_backdrop = runtime.settings_window.is_backdrop_active();
                let agent_backdrop = runtime.agent_window.backdrop_active();
                let msg = if let Ok(mut core) = runtime.core.try_borrow_mut() {
                    core.set_backdrop_active(main_backdrop);
                    core.set_settings_backdrop_active(settings_backdrop);
                    core.set_agent_backdrop_active(agent_backdrop);
                    Some(core.state_update_message())
                } else {
                    None
                };
                if let Some(msg) = msg {
                    runtime.send_to_ui(msg);
                }
                runtime.push_settings_snapshot();
            }
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                runtime.quitting.set(true);
                runtime.shutdown();
                unsafe { PostQuitMessage(0) };
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let is_visible = unsafe { IsWindowVisible(hwnd).as_bool() };
            let is_fg = unsafe { GetForegroundWindow() } == hwnd;
            if runtime.quitting.get() || !is_visible || !is_fg {
                runtime.quitting.set(true);
                runtime.shutdown();
                unsafe { PostQuitMessage(0) };
            } else {
                runtime.hide_panel();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = unsafe { RemoveClipboardFormatListener(hwnd) };
            runtime.feedback_hud.borrow_mut().close_and_destroy();
            runtime.tray.borrow_mut().remove();
            runtime.quicklook_hook.borrow_mut().uninstall();
            if let Some(mut rec) = runtime.hotkey_recorder.borrow_mut().take() {
                rec.uninstall();
            }
            if let Some(mut hk) = runtime.hotkey.borrow_mut().take() {
                hk.unregister();
            }
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn floating_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const ShellRuntime;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    unsafe { Rc::increment_strong_count(ptr) };
    let runtime = unsafe { Rc::from_raw(ptr) };

    match msg {
        WM_ACTIVATE => {
            let state = (wparam.0 & 0xFFFF) as u32;
            if state == WA_INACTIVE {
                let other = HWND(lparam.0 as *mut core::ffi::c_void);
                let ime_composing = runtime
                    .core
                    .try_borrow()
                    .map(|c| c.ime_composing())
                    .unwrap_or(false);
                let fg = unsafe { GetForegroundWindow() };
                let stays_internal = runtime.is_main_or_floating_family(other)
                    || runtime.is_main_or_floating_family(fg);
                if !ime_composing && !stays_internal && !runtime.floating_showing.get() {
                    let from_explorer = runtime
                        .core
                        .try_borrow()
                        .map(|c| c.floating_preview_from_explorer())
                        .unwrap_or(false);
                    let main_visible = runtime
                        .main_hwnd()
                        .is_some_and(|mh| unsafe { IsWindowVisible(mh).as_bool() });
                    if from_explorer && !main_visible {
                        runtime.hide_floating_preview(false);
                    } else {
                        runtime.hide_panel();
                    }
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let from_explorer = runtime
                .core
                .try_borrow()
                .map(|c| c.floating_preview_from_explorer())
                .unwrap_or(false);
            if wparam.0 == VK_UP.0 as usize || wparam.0 == VK_DOWN.0 as usize {
                let delta = if wparam.0 == VK_UP.0 as usize { -1 } else { 1 };
                runtime
                    .core
                    .borrow_mut()
                    .set_settings_window_visible(runtime.settings_window.is_visible());
                let effects = runtime
                    .core
                    .borrow_mut()
                    .handle_ui_message(UiToHost::NavigateFloatingPreview { delta });
                runtime.execute_effects(effects);
                return LRESULT(0);
            }
            if wparam.0 == VK_ESCAPE.0 as usize
                || (from_explorer && wparam.0 == VK_SPACE.0 as usize)
            {
                runtime.hide_floating_preview(true);
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_MOVE => {
            if let Some(wv) = runtime.floating_webview.borrow().as_ref() {
                let _ = wv.notify_parent_window_position_changed();
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE
            if msg == WM_DISPLAYCHANGE || wparam.0 == SPI_SETWORKAREA.0 as usize =>
        {
            fit_current_window(hwnd);
            if let Some(wv) = runtime.floating_webview.borrow().as_ref() {
                let _ = wv.notify_parent_window_position_changed();
            }
            LRESULT(0)
        }
        WM_DPICHANGED if lparam.0 != 0 => {
            apply_suggested_rect(hwnd, unsafe { &*(lparam.0 as *const RECT) });
            if let Some(wv) = runtime.floating_webview.borrow().as_ref() {
                let _ = wv.sync_parent_geometry(hwnd);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let mut rect = RECT::default();
            unsafe {
                let _ = GetClientRect(hwnd, &mut rect);
            }
            if let Some(wv) = runtime.floating_webview.borrow().as_ref() {
                let _ = wv.resize(rect.right.max(1), rect.bottom.max(1));
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            runtime.hide_floating_preview(true);
            LRESULT(0)
        }
        WM_APP_WEB_MESSAGE => {
            runtime.drain_inbound_messages();
            LRESULT(0)
        }
        WM_NCDESTROY => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            runtime.floating_hwnd.set(0);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Returns `true` when the target window rect `(x, y, width, height)` differs from `current`.
#[inline]
fn needs_window_resize(current: (i32, i32, i32, i32), target: (i32, i32, i32, i32)) -> bool {
    current != target
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_window_resize_skips_identical_rect_and_detects_geometry_changes() {
        let rect = (620, 180, 680, 420);
        assert!(
            !needs_window_resize(rect, rect),
            "identical (x, y, w, h) must skip SetWindowPos"
        );

        // Height change (e.g. empty search bar -> populated results list).
        assert!(needs_window_resize((620, 180, 680, 74), rect));
        // Symmetric width change (e.g. inline preview 680 -> 860 shifts x and w).
        assert!(needs_window_resize(rect, (530, 180, 860, 460)));
        // Position-only changes (x or y clamped inside monitor work area).
        assert!(needs_window_resize(rect, (621, 180, 680, 420)));
        assert!(needs_window_resize(rect, (620, 181, 680, 420)));
        // Width-only or height-only delta of 1 physical pixel.
        assert!(needs_window_resize(rect, (620, 180, 681, 420)));
        assert!(needs_window_resize(rect, (620, 180, 680, 421)));
    }

    #[test]
    fn needs_window_resize_reaches_steady_state_after_compute_resized_window_rect() {
        let work = (0, 0, 1920, 1040);
        let first = compute_resized_window_rect(work, Some((620, 180, 680)), (860, 460), 96);
        assert!(needs_window_resize((620, 180, 680, 400), first));

        let second =
            compute_resized_window_rect(work, Some((first.0, first.1, first.2)), (860, 460), 96);
        assert_eq!(first, second);
        assert!(!needs_window_resize(first, second));
    }
}
