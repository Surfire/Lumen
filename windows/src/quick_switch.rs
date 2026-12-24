//! Quick Switch bridge for native Windows Open/Save file dialogs and open Explorer folders.

use crate::preview::{is_path_cloud_placeholder_or_disallowed, is_verified_local_directory};
use crate::protocol::QuickSwitchFolder;
use anyhow::{Result, bail};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Kind of active native Windows Open/Save file dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Open,
    Save,
}

/// Snapshot of an active native file dialog detected before Lumen opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogContext {
    pub hwnd: isize,
    pub process_id: u32,
    pub app_name: String,
    pub kind: DialogKind,
}

/// Outcome of attempting to switch a native file dialog's location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwitchOutcome {
    Switched,
    SwitchedFolder,
    SelectedFile,
    SwitchedDirectoryPreservingName,
    NoActiveDialog,
    AbortedFocusLost,
    Unsupported(String),
}

impl SwitchOutcome {
    /// Returns `true` when the dialog was successfully navigated or committed.
    pub fn is_switched(&self) -> bool {
        matches!(
            self,
            Self::Switched
                | Self::SwitchedFolder
                | Self::SelectedFile
                | Self::SwitchedDirectoryPreservingName
        )
    }
}

/// Default bounded wait timeout when verifying final dialog directory navigation (`800 ms`).
pub const DIALOG_NAV_TIMEOUT_MS: u64 = 800;

/// Sentinel reason returned when `WM_SETTEXT` / `BM_CLICK` is blocked by UIPI or rejected by the dialog.
pub const UIPI_OR_REJECTED_SENTINEL: &str = "__UIPI_OR_REJECTED__";

/// Normalizes a file path for native Win32 dialog edit controls:
/// strips `\\?\` / `\\?\UNC\` extended prefixes and normalizes separators to `\`.
pub fn normalize_dialog_file_path(file: &Path) -> String {
    let raw = file.to_string_lossy();
    let trimmed = raw.trim();
    let stripped = if let Some(unc) = trimmed.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        trimmed.to_string()
    };
    stripped.replace('/', "\\")
}

/// Returns `true` when `live` matches the HWND, owning process and action of `expected`.
pub fn verify_dialog_identity(expected: &DialogContext, live: &DialogContext) -> bool {
    expected.hwnd != 0
        && expected.hwnd == live.hwnd
        && expected.process_id != 0
        && expected.process_id == live.process_id
        && expected.kind == live.kind
}

/// Normalizes a folder path into a comparable lowercase key without trailing separators.
pub fn normalize_dialog_folder_key(path: &Path) -> String {
    let normalized = normalize_folder_display_path(path);
    if normalized.is_empty() {
        return String::new();
    }
    normalized.replace('/', "\\").to_ascii_lowercase()
}

/// Bounded verification loop confirming a file dialog reached `expected_folder` while retaining foreground focus.
pub fn wait_for_dialog_folder_confirmation<FFolder, FFg, FSleep>(
    expected_folder: &Path,
    timeout_ms: u64,
    poll_interval_ms: u64,
    mut read_folder: FFolder,
    mut is_fg: FFg,
    mut sleep_ms: FSleep,
) -> DialogFolderConfirm
where
    FFolder: FnMut() -> Option<PathBuf>,
    FFg: FnMut() -> bool,
    FSleep: FnMut(u64),
{
    let target_key = normalize_dialog_folder_key(expected_folder);
    let step = poll_interval_ms.max(1);
    let mut elapsed = 0u64;
    let mut saw_any_folder = false;
    loop {
        if !is_fg() {
            return DialogFolderConfirm::FocusLost;
        }
        if let Some(current) = read_folder() {
            saw_any_folder = true;
            if normalize_dialog_folder_key(&current) == target_key {
                return DialogFolderConfirm::Confirmed(current);
            }
        }
        if elapsed >= timeout_ms {
            return if saw_any_folder {
                DialogFolderConfirm::TimedOutMismatch
            } else {
                DialogFolderConfirm::Unreadable
            };
        }
        let wait = step.min(timeout_ms.saturating_sub(elapsed));
        sleep_ms(wait);
        elapsed = elapsed.saturating_add(wait);
    }
}

/// Terminal result of polling a dialog's current folder after navigation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogFolderConfirm {
    Confirmed(PathBuf),
    FocusLost,
    TimedOutMismatch,
    Unreadable,
}

/// Narrow adapter over Win32 / Shell COM file dialog and Explorer controls.
pub trait DialogAdapter {
    fn active_dialog(&self) -> Option<DialogContext>;
    fn active_dialog_for_hwnd(&self, target_hwnd: isize) -> Option<DialogContext> {
        let _ = target_hwnd;
        self.active_dialog()
    }
    fn visible_file_dialog(&self) -> Option<DialogContext> {
        None
    }
    fn switch_folder(&self, dialog: &DialogContext, folder: &Path) -> Result<SwitchOutcome>;
    fn select_file(&self, dialog: &DialogContext, file: &Path) -> Result<SwitchOutcome>;

    fn is_foreground(&self, dialog: &DialogContext) -> bool {
        self.active_dialog()
            .is_some_and(|active| verify_dialog_identity(dialog, &active))
    }

    fn read_filename(&self, _dialog: &DialogContext) -> Option<String> {
        None
    }

    /// Reads the dialog's actual current directory (e.g. from its address breadcrumb/toolbar or Shell view).
    fn read_current_folder(&self, _dialog: &DialogContext) -> Option<PathBuf> {
        None
    }

    fn navigate_folder(&self, dialog: &DialogContext, folder: &Path) -> Result<SwitchOutcome> {
        self.switch_folder(dialog, folder)
    }

    fn commit_file_selection(&self, dialog: &DialogContext, file: &Path) -> Result<SwitchOutcome> {
        self.select_file(dialog, file)
    }

    fn open_explorer_folders(&self) -> Vec<QuickSwitchFolder> {
        Vec::new()
    }
}

/// Executes Quick Switch for the selected folder or file in the active dialog.
/// Zero clipboard writes; preserves filename and never confirms Save on `DialogKind::Save`.
pub fn execute_quick_switch(
    adapter: &dyn DialogAdapter,
    dialog: &DialogContext,
    target: &Path,
    is_dir: bool,
) -> Result<SwitchOutcome> {
    if !adapter.is_foreground(dialog) {
        return Ok(SwitchOutcome::AbortedFocusLost);
    }
    if !adapter
        .active_dialog_for_hwnd(dialog.hwnd)
        .is_some_and(|live| verify_dialog_identity(dialog, &live))
    {
        return Ok(SwitchOutcome::AbortedFocusLost);
    }

    if fs::symlink_metadata(target).is_ok() && is_path_cloud_placeholder_or_disallowed(target) {
        return Ok(SwitchOutcome::Unsupported(
            "Target is a cloud-only placeholder or disallowed symlink".to_string(),
        ));
    }

    match dialog.kind {
        DialogKind::Save => {
            let owned_parent;
            let folder = if is_dir {
                target
            } else {
                let Some(parent) = target_parent_dir(target) else {
                    return Ok(SwitchOutcome::Unsupported(
                        "Target file has no parent directory".to_string(),
                    ));
                };
                owned_parent = parent;
                owned_parent.as_path()
            };
            if fs::symlink_metadata(folder).is_ok()
                && let Err(err) = verify_local_directory_target(folder)
            {
                return Ok(SwitchOutcome::Unsupported(err.to_string()));
            }
            let preserved_before = adapter.read_filename(dialog);
            let outcome = adapter.navigate_folder(dialog, folder)?;
            if !outcome.is_switched() {
                return Ok(outcome);
            }
            if let Some(actual) = adapter.read_current_folder(dialog)
                && normalize_dialog_folder_key(&actual) != normalize_dialog_folder_key(folder)
            {
                return Ok(SwitchOutcome::Unsupported(format!(
                    "Save dialog did not confirm destination folder (at {})",
                    actual.display()
                )));
            }
            if let Some(ref before) = preserved_before
                && !before.is_empty()
                && let Some(after) = adapter.read_filename(dialog)
                && after != *before
            {
                return Ok(SwitchOutcome::Unsupported(
                    "Save dialog filename changed unexpectedly during folder navigation"
                        .to_string(),
                ));
            }
            Ok(outcome)
        }
        DialogKind::Open => {
            if is_dir {
                if fs::symlink_metadata(target).is_ok()
                    && let Err(err) = verify_local_directory_target(target)
                {
                    return Ok(SwitchOutcome::Unsupported(err.to_string()));
                }
                let outcome = adapter.navigate_folder(dialog, target)?;
                if outcome.is_switched()
                    && let Some(actual) = adapter.read_current_folder(dialog)
                    && normalize_dialog_folder_key(&actual) != normalize_dialog_folder_key(target)
                {
                    return Ok(SwitchOutcome::Unsupported(format!(
                        "Open dialog did not confirm destination folder (at {})",
                        actual.display()
                    )));
                }
                Ok(outcome)
            } else {
                if fs::symlink_metadata(target).is_ok()
                    && let Err(err) = verify_local_file_target(target)
                {
                    return Ok(SwitchOutcome::Unsupported(err.to_string()));
                }
                adapter.commit_file_selection(dialog, target)
            }
        }
    }
}

/// Enumerates open File Explorer folders (deduplicated, non-placeholder, frontmost Z-order first).
pub fn open_explorer_folders() -> Vec<QuickSwitchFolder> {
    #[cfg(windows)]
    {
        Win32DialogAdapter.open_explorer_folders()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// The button is authoritative. Unknown actions get Save's directory-only behavior.
/// A localized title can identify the dialog when the passive scan lacks button text.
/// Only a live Open button may be clicked at execution time.
pub fn classify_dialog_kind(title: &str, ok_button: &str, labels: &[&str]) -> DialogKind {
    let action = if ok_button.trim().is_empty() {
        if labels.iter().any(|label| {
            let text = label.replace('&', "").to_ascii_lowercase();
            text.contains("save as type") || text.contains("保存类型") || text.contains("存檔類型")
        }) {
            return DialogKind::Save;
        }
        title
    } else {
        ok_button
    };
    if is_open_action(action) {
        DialogKind::Open
    } else {
        DialogKind::Save
    }
}

fn is_open_action(text: &str) -> bool {
    let text = text.trim().trim_end_matches(['.', '…']);
    // East Asian Win32 resources often suffix a shortcut, e.g. "開く(&O)".
    let text = match text.rsplit_once("(&") {
        Some((label, shortcut)) if shortcut.len() == 2 && shortcut.ends_with(')') => {
            label.trim_end()
        }
        _ => text,
    };
    matches!(
        text.replace('&', "").to_lowercase().as_str(),
        "open"
            | "open file"
            | "choose"
            | "choose file"
            | "select"
            | "select file"
            | "select folder"
            | "upload"
            | "file upload"
            | "import"
            | "attach"
            | "打开"
            | "打开文件"
            | "选择"
            | "选取"
            | "选择文件夹"
            | "上传"
            | "文件上传"
            | "导入"
            | "開啟"
            | "開啟檔案"
            | "選擇"
            | "選取"
            | "選取資料夾"
            | "上傳"
            | "檔案上傳"
            | "匯入"
            | "開く"
            | "ファイルを開く"
            | "열기"
            | "파일 열기"
            | "öffnen"
            | "datei öffnen"
            | "ouvrir"
            | "abrir"
    )
}

/// Filters, deduplicates (case-insensitively), and orders Explorer folder candidates by `z_rank`.
pub fn finalize_explorer_folders<F>(
    mut candidates: Vec<(usize, PathBuf)>,
    mut is_valid_dir: F,
) -> Vec<QuickSwitchFolder>
where
    F: FnMut(&Path) -> bool,
{
    candidates.sort_by_key(|(z_rank, _)| *z_rank);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (_z_rank, path) in candidates {
        let normalized = normalize_folder_display_path(&path);
        if normalized.is_empty() || !is_valid_dir(Path::new(&normalized)) {
            continue;
        }
        let dedupe_key = normalized.to_ascii_lowercase();
        if !seen.insert(dedupe_key) {
            continue;
        }
        let name = folder_display_name(Path::new(&normalized));
        out.push(QuickSwitchFolder {
            path: normalized,
            name,
            pinned: false,
        });
    }
    out
}

fn normalize_folder_display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Preserve drive roots (`C:\`) and root (`/`), strip redundant trailing slashes elsewhere.
    let bytes = trimmed.as_bytes();
    if bytes.len() == 3 && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') {
        return format!("{}:\\", bytes[0] as char);
    }
    if trimmed == "/" {
        return "/".to_string();
    }
    trimmed.trim_end_matches(['\\', '/']).to_string()
}

fn folder_display_name(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return raw.into_owned();
    }
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return raw.into_owned();
    }
    if let Some(last) = trimmed.rsplit(['\\', '/']).next()
        && !last.is_empty()
    {
        return last.to_string();
    }
    raw.into_owned()
}

fn target_parent_dir(path: &Path) -> Option<PathBuf> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        return Some(parent.to_path_buf());
    }
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_end_matches(['\\', '/']);
    let idx = trimmed.rfind(['\\', '/'])?;
    let head = &trimmed[..idx];
    if head.is_empty() {
        return None;
    }
    if head.len() == 2 && head.as_bytes()[1] == b':' {
        return Some(PathBuf::from(format!("{head}\\")));
    }
    Some(PathBuf::from(head))
}

fn verify_local_directory_target(folder: &Path) -> Result<()> {
    if !is_verified_local_directory(folder) {
        bail!(
            "Target directory is unavailable or a cloud placeholder: {}",
            folder.display()
        );
    }
    Ok(())
}

fn verify_local_file_target(file: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(file)?;
    if meta.file_type().is_symlink()
        || !meta.is_file()
        || is_path_cloud_placeholder_or_disallowed(file)
    {
        bail!(
            "Target file is unavailable or a cloud placeholder: {}",
            file.display()
        );
    }
    Ok(())
}

/// Native Win32 + Shell COM Quick Switch adapter (`#[cfg(windows)]`).
#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32DialogAdapter;

#[cfg(windows)]
impl Win32DialogAdapter {
    pub fn new() -> Self {
        Self
    }

    pub fn probe_foreground_dialog() -> Option<DialogContext> {
        Self.active_dialog()
    }

    /// Briefly transfers foreground focus back to `dialog` before hiding Lumen so Quick Switch succeeds.
    pub fn restore_dialog_focus_and_wait(
        dialog: &DialogContext,
        hide_launcher: impl FnOnce(),
    ) -> bool {
        win32::restore_dialog_focus_and_wait(dialog, hide_launcher)
    }
}

#[cfg(windows)]
impl DialogAdapter for Win32DialogAdapter {
    fn active_dialog(&self) -> Option<DialogContext> {
        win32::detect_active_dialog()
    }

    fn active_dialog_for_hwnd(&self, target_hwnd: isize) -> Option<DialogContext> {
        win32::detect_dialog_for_hwnd(target_hwnd)
    }

    fn visible_file_dialog(&self) -> Option<DialogContext> {
        win32::find_visible_file_dialog()
    }

    fn is_foreground(&self, dialog: &DialogContext) -> bool {
        win32::is_dialog_foreground(dialog.hwnd, dialog.process_id)
    }

    fn read_filename(&self, dialog: &DialogContext) -> Option<String> {
        win32::read_dialog_filename(dialog.hwnd)
    }

    fn read_current_folder(&self, dialog: &DialogContext) -> Option<PathBuf> {
        win32::read_dialog_current_folder(dialog.hwnd)
    }

    fn navigate_folder(&self, dialog: &DialogContext, folder: &Path) -> Result<SwitchOutcome> {
        if !self.is_foreground(dialog) {
            return Ok(SwitchOutcome::AbortedFocusLost);
        }
        verify_local_directory_target(folder)?;
        win32::navigate_dialog_folder(dialog, folder)
    }

    fn commit_file_selection(&self, dialog: &DialogContext, file: &Path) -> Result<SwitchOutcome> {
        if !self.is_foreground(dialog) {
            return Ok(SwitchOutcome::AbortedFocusLost);
        }
        if dialog.kind == DialogKind::Save {
            let Some(parent) = target_parent_dir(file) else {
                return Ok(SwitchOutcome::Unsupported(
                    "Target file has no parent directory".to_string(),
                ));
            };
            verify_local_directory_target(&parent)?;
            return win32::navigate_dialog_folder(dialog, &parent);
        }
        verify_local_file_target(file)?;
        win32::select_dialog_file(dialog, file)
    }

    fn switch_folder(&self, dialog: &DialogContext, folder: &Path) -> Result<SwitchOutcome> {
        self.navigate_folder(dialog, folder)
    }

    fn select_file(&self, dialog: &DialogContext, file: &Path) -> Result<SwitchOutcome> {
        self.commit_file_selection(dialog, file)
    }

    fn open_explorer_folders(&self) -> Vec<QuickSwitchFolder> {
        let candidates = win32::enumerate_explorer_window_folders();
        finalize_explorer_folders(candidates, is_verified_local_directory)
    }
}

#[cfg(windows)]
mod win32 {
    use super::*;
    use std::collections::HashMap;
    use std::mem::ManuallyDrop;
    use std::os::windows::ffi::OsStrExt;
    use std::time::Duration;
    use windows::Win32::Foundation::{
        CloseHandle, HANDLE, HWND, LPARAM, RPC_E_CHANGED_MODE, S_FALSE, S_OK, WPARAM,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize, IServiceProvider,
    };
    use windows::Win32::System::Threading::{
        AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_I4};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, IsWindowEnabled, KEYBD_EVENT_FLAGS, KEYBDINPUT,
        KEYEVENTF_KEYUP, SendInput, SetFocus, VIRTUAL_KEY, VK_MENU, VK_RETURN,
    };
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        IFolderView, IPersistFolder2, IShellBrowser, IShellWindows, IWebBrowserApp,
        SHGetPathFromIDListW, SID_STopLevelBrowser, ShellWindows,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, BM_CLICK, BS_DEFPUSHBUTTON, BringWindowToTop, EnumChildWindows,
        GA_ROOT, GUITHREADINFO, GW_HWNDNEXT, GWL_ID, GWL_STYLE, GetAncestor, GetClassNameW,
        GetDlgItem, GetForegroundWindow, GetGUIThreadInfo, GetTopWindow, GetWindow, GetWindowLongW,
        GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IDOK, IsIconic, IsWindow,
        IsWindowVisible, PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetForegroundWindow,
        WM_GETTEXT, WM_SETTEXT,
    };
    use windows_core::{BOOL, Interface, PWSTR};

    const CMB13_ID: i32 = 0x047C;
    const EDT1_ID: i32 = 0x0480;

    struct ComInitGuard {
        should_uninit: bool,
    }

    impl ComInitGuard {
        fn enter() -> Option<Self> {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr == S_OK || hr == S_FALSE {
                Some(Self {
                    should_uninit: true,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                Some(Self {
                    should_uninit: false,
                })
            } else {
                None
            }
        }
    }

    impl Drop for ComInitGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct PidlGuard(*mut ITEMIDLIST);
    impl Drop for PidlGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CoTaskMemFree(Some(self.0.cast())) };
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

    struct ThreadAttachGuard {
        current_tid: u32,
        target_tid: u32,
        attached: bool,
    }

    impl ThreadAttachGuard {
        fn attach(target_hwnd: HWND) -> Self {
            let current_tid = unsafe { GetCurrentThreadId() };
            let target_tid = unsafe { GetWindowThreadProcessId(target_hwnd, None) };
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

    #[derive(Default)]
    struct ChildScan {
        has_shell_view: bool,
        has_modern_dui: bool,
        filename_edit: Option<HWND>,
        fallback_edit: Option<HWND>,
        ok_button: Option<HWND>,
        ok_button_text: String,
        labels: Vec<String>,
    }

    unsafe extern "system" fn enum_child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let scan = unsafe { &mut *(lparam.0 as *mut ChildScan) };
        let class = window_class_name(hwnd);
        let id = unsafe { GetWindowLongW(hwnd, GWL_ID) };
        let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
        let enabled = unsafe { IsWindowEnabled(hwnd).as_bool() };

        match class.as_str() {
            "DUIViewWndClassName" | "DirectUIHWND" => scan.has_modern_dui = true,
            "SHELLDLL_DefView" => scan.has_shell_view = true,
            "Edit" => {
                if id == EDT1_ID || id == CMB13_ID || parent_is_filename_combo(hwnd) {
                    if visible && enabled {
                        scan.filename_edit = Some(hwnd);
                    }
                } else if scan.fallback_edit.is_none() && visible && enabled {
                    scan.fallback_edit = Some(hwnd);
                }
            }
            "Button" => {
                let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) };
                if id == IDOK.0 || (scan.ok_button.is_none() && (style & 0x0F) == BS_DEFPUSHBUTTON)
                {
                    scan.ok_button = Some(hwnd);
                    scan.ok_button_text = window_text(hwnd);
                }
            }
            "Static" => {
                let text = window_text(hwnd);
                if !text.is_empty() && scan.labels.len() < 24 {
                    scan.labels.push(text);
                }
            }
            _ => {}
        }
        BOOL(1)
    }

    fn parent_is_filename_combo(hwnd: HWND) -> bool {
        let Ok(parent) = (unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) })
        else {
            return false;
        };
        let p_class = window_class_name(parent);
        if p_class == "ComboBox" || p_class == "ComboBoxEx32" {
            let p_id = unsafe { GetWindowLongW(parent, GWL_ID) };
            if p_id == CMB13_ID || p_id == EDT1_ID {
                return true;
            }
            if let Ok(grand) = unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(parent) }
            {
                let g_id = unsafe { GetWindowLongW(grand, GWL_ID) };
                return g_id == CMB13_ID || window_class_name(grand) == "ComboBoxEx32";
            }
        }
        false
    }

    fn scan_dialog_children(dialog_hwnd: HWND) -> ChildScan {
        let mut scan = ChildScan::default();
        if let Ok(ok_hwnd) = unsafe { GetDlgItem(Some(dialog_hwnd), IDOK.0) } {
            scan.ok_button = Some(ok_hwnd);
            scan.ok_button_text = window_text(ok_hwnd);
        }
        unsafe {
            let _ = EnumChildWindows(
                Some(dialog_hwnd),
                Some(enum_child_proc),
                LPARAM((&mut scan as *mut ChildScan) as isize),
            );
        }
        scan
    }

    fn inspect_dialog_hwnd(hwnd: HWND) -> Option<DialogContext> {
        if !unsafe { IsWindowVisible(hwnd).as_bool() } || unsafe { IsIconic(hwnd).as_bool() } {
            return None;
        }
        if window_class_name(hwnd) != "#32770" {
            return None;
        }

        let scan = scan_dialog_children(hwnd);
        let is_file_dialog = (scan.has_modern_dui || scan.has_shell_view)
            && (scan.filename_edit.is_some() || scan.fallback_edit.is_some())
            && scan.ok_button.is_some();
        if !is_file_dialog {
            return None;
        }

        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        let app_name = process_display_name(pid).unwrap_or_else(|| "App".to_string());
        let title = window_text(hwnd);
        let label_refs: Vec<&str> = scan.labels.iter().map(String::as_str).collect();
        let kind = classify_dialog_kind(&title, &scan.ok_button_text, &label_refs);

        Some(DialogContext {
            hwnd: hwnd.0 as isize,
            process_id: pid,
            app_name,
            kind,
        })
    }

    pub(super) fn detect_active_dialog() -> Option<DialogContext> {
        detect_dialog_for_hwnd(0)
    }

    pub(super) fn detect_dialog_for_hwnd(target_hwnd: isize) -> Option<DialogContext> {
        let seed = if target_hwnd != 0 {
            let candidate = HWND(target_hwnd as *mut _);
            // A stale wake target must never transfer Enter to a new foreground app.
            if !unsafe { IsWindow(Some(candidate)).as_bool() } {
                return None;
            }
            candidate
        } else {
            unsafe { GetForegroundWindow() }
        };
        if seed.is_invalid() {
            return None;
        }
        let root = unsafe { GetAncestor(seed, GA_ROOT) };
        let hwnd = if root.is_invalid() { seed } else { root };
        inspect_dialog_hwnd(hwnd)
    }

    /// Scans top-level windows in Z-order (bounded to 256) for the frontmost visible,
    /// non-minimized `#32770` native file dialog belonging to another process.
    pub(super) fn find_visible_file_dialog() -> Option<DialogContext> {
        let self_pid = std::process::id();
        let mut cur = match unsafe { GetTopWindow(None) } {
            Ok(hwnd) => hwnd,
            Err(_) => return None,
        };
        let mut scanned = 0usize;
        while !cur.is_invalid() && scanned < 256 {
            scanned += 1;
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(cur, Some(&mut pid));
            }
            if pid != self_pid
                && unsafe { IsWindowVisible(cur).as_bool() }
                && !unsafe { IsIconic(cur).as_bool() }
                && window_class_name(cur) == "#32770"
                && let Some(dialog) = inspect_dialog_hwnd(cur)
            {
                return Some(dialog);
            }
            cur = match unsafe { GetWindow(cur, GW_HWNDNEXT) } {
                Ok(next) => next,
                Err(_) => break,
            };
        }
        None
    }

    pub(super) fn restore_dialog_focus_and_wait(
        dialog: &DialogContext,
        hide_launcher: impl FnOnce(),
    ) -> bool {
        let hwnd = HWND(dialog.hwnd as *mut _);
        if hwnd.0.is_null()
            || !unsafe { IsWindow(Some(hwnd)).as_bool() }
            || !unsafe { IsWindowVisible(hwnd).as_bool() }
        {
            hide_launcher();
            return false;
        }
        if dialog.process_id != 0 {
            unsafe {
                let _ = AllowSetForegroundWindow(dialog.process_id);
            }
        }
        let raise_and_focus = || {
            let _attach = ThreadAttachGuard::attach(hwnd);
            unsafe {
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
            }
        };
        // Transfer foreground before hiding Lumen while Lumen still holds foreground rights;
        // otherwise hiding Lumen hands focus back to whatever unrelated window sits directly behind it.
        raise_and_focus();
        for _ in 0..8 {
            if is_dialog_foreground(dialog.hwnd, dialog.process_id) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            raise_and_focus();
        }
        hide_launcher();
        for _ in 0..12 {
            if is_dialog_foreground(dialog.hwnd, dialog.process_id) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
            raise_and_focus();
        }
        is_dialog_foreground(dialog.hwnd, dialog.process_id)
    }

    pub(super) fn is_dialog_foreground(dialog_hwnd_raw: isize, expected_pid: u32) -> bool {
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_invalid() {
            return false;
        }
        let root = unsafe { GetAncestor(fg, GA_ROOT) };
        let active = if root.is_invalid() { fg } else { root };
        if active.0 as isize != dialog_hwnd_raw {
            return false;
        }
        if expected_pid != 0 {
            let mut live_pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(active, Some(&mut live_pid));
            }
            if live_pid != expected_pid {
                return false;
            }
        }
        true
    }

    pub(super) fn read_dialog_filename(dialog_hwnd_raw: isize) -> Option<String> {
        let hwnd = HWND(dialog_hwnd_raw as *mut _);
        let scan = scan_dialog_children(hwnd);
        let edit = scan.filename_edit.or(scan.fallback_edit)?;
        control_text(edit)
    }

    pub(super) fn read_dialog_current_folder(dialog_hwnd_raw: isize) -> Option<PathBuf> {
        let hwnd = HWND(dialog_hwnd_raw as *mut _);
        if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
            return None;
        }
        let mut found: Option<PathBuf> = None;
        unsafe extern "system" fn find_address_proc(child: HWND, lparam: LPARAM) -> BOOL {
            let out = unsafe { &mut *(lparam.0 as *mut Option<PathBuf>) };
            if out.is_some() {
                return BOOL(0);
            }
            let class = window_class_name(child);
            if class == "ToolbarWindow32" {
                let text = window_text(child);
                if let Some(parsed) = parse_address_toolbar_path(&text) {
                    *out = Some(parsed);
                    return BOOL(0);
                }
            }
            BOOL(1)
        }
        unsafe {
            let _ = EnumChildWindows(
                Some(hwnd),
                Some(find_address_proc),
                LPARAM((&mut found as *mut Option<PathBuf>) as isize),
            );
        }
        found
    }

    pub(super) fn parse_address_toolbar_path(text: &str) -> Option<PathBuf> {
        let trimmed = text.trim();
        for prefix in [
            "Address:",
            "地址:",
            "地址：",
            "Adresse:",
            "Dirección:",
            "アドレス:",
            "주소:",
        ] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                let path_str = rest.trim();
                if !path_str.is_empty()
                    && (path_str.contains('\\') || path_str.contains('/') || path_str.contains(':'))
                {
                    return Some(PathBuf::from(path_str));
                }
            }
        }
        None
    }

    pub(super) fn navigate_dialog_folder(
        dialog: &DialogContext,
        folder: &Path,
    ) -> Result<SwitchOutcome> {
        let hwnd = HWND(dialog.hwnd as *mut _);
        let scan = scan_dialog_children(hwnd);
        let Some(edit) = scan.filename_edit.or(scan.fallback_edit) else {
            return Ok(SwitchOutcome::Unsupported(
                "File dialog has no filename edit control".to_string(),
            ));
        };

        let saved_name = if dialog.kind == DialogKind::Save {
            let Some(name) = control_text(edit) else {
                return Ok(SwitchOutcome::Unsupported(
                    UIPI_OR_REJECTED_SENTINEL.to_string(),
                ));
            };
            Some(name)
        } else {
            None
        };

        if !is_dialog_foreground(dialog.hwnd, dialog.process_id) {
            return Ok(SwitchOutcome::AbortedFocusLost);
        }

        let folder_str =
            normalize_dialog_file_path(Path::new(&normalize_folder_display_path(folder)));

        // Navigate strictly via the Common File Dialog Address Bar (Alt+D -> Address Edit -> Enter).
        // Never touch IDOK ("Save") or overwrite the filename box, so Save dialogs cannot accidentally save.
        if !send_key_combo(&[
            (VK_MENU, false),
            (VIRTUAL_KEY(0x44), false),
            (VIRTUAL_KEY(0x44), true),
            (VK_MENU, true),
        ]) {
            return Ok(SwitchOutcome::Unsupported(
                UIPI_OR_REJECTED_SENTINEL.to_string(),
            ));
        }

        let mut addr_edit: Option<HWND> = None;
        let wait_start = std::time::Instant::now();
        while wait_start.elapsed() < Duration::from_millis(350) {
            if !is_dialog_foreground(dialog.hwnd, dialog.process_id) {
                return Ok(SwitchOutcome::AbortedFocusLost);
            }
            if let Some(focused) = focused_dialog_control(hwnd)
                && focused != edit
                && unsafe { IsWindowVisible(focused).as_bool() }
                && window_class_name(focused) == "Edit"
            {
                addr_edit = Some(focused);
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        let Some(addr_edit) = addr_edit else {
            return Ok(SwitchOutcome::Unsupported(
                "File dialog address bar did not activate for folder navigation".to_string(),
            ));
        };

        if !set_edit_text(addr_edit, &folder_str) {
            return Ok(SwitchOutcome::Unsupported(
                UIPI_OR_REJECTED_SENTINEL.to_string(),
            ));
        }
        // WM_SETTEXT and readback can pump messages. Never route Enter to a
        // different window or to the filename field of a Save dialog.
        if !is_dialog_foreground(dialog.hwnd, dialog.process_id)
            || focused_dialog_control(hwnd) != Some(addr_edit)
        {
            return Ok(SwitchOutcome::AbortedFocusLost);
        }
        if !send_key_combo(&[(VK_RETURN, false), (VK_RETURN, true)]) {
            return Ok(SwitchOutcome::Unsupported(
                UIPI_OR_REJECTED_SENTINEL.to_string(),
            ));
        }

        let confirm = wait_for_dialog_folder_confirmation(
            folder,
            DIALOG_NAV_TIMEOUT_MS,
            25,
            || read_dialog_current_folder(dialog.hwnd),
            || is_dialog_foreground(dialog.hwnd, dialog.process_id),
            |ms| std::thread::sleep(Duration::from_millis(ms)),
        );
        if confirm == DialogFolderConfirm::FocusLost
            || !is_dialog_foreground(dialog.hwnd, dialog.process_id)
        {
            return Ok(SwitchOutcome::AbortedFocusLost);
        }
        if let Some(name) = &saved_name
            && !control_text(edit)
                .is_some_and(|current| current == *name || set_edit_text(edit, name))
        {
            return Ok(SwitchOutcome::Unsupported(
                "Save dialog failed to restore original filename".to_string(),
            ));
        }
        // Some dialogs have no readable breadcrumb. An address edit still
        // active after Enter is not evidence that navigation succeeded.
        if confirm == DialogFolderConfirm::TimedOutMismatch
            || (confirm == DialogFolderConfirm::Unreadable
                && focused_dialog_control(hwnd) == Some(addr_edit))
        {
            return Ok(SwitchOutcome::Unsupported(format!(
                "File dialog did not confirm navigation to {}",
                folder.display()
            )));
        }
        Ok(if saved_name.is_some() {
            SwitchOutcome::SwitchedDirectoryPreservingName
        } else {
            SwitchOutcome::SwitchedFolder
        })
    }

    pub(super) fn select_dialog_file(dialog: &DialogContext, file: &Path) -> Result<SwitchOutcome> {
        let hwnd = HWND(dialog.hwnd as *mut _);
        let scan = scan_dialog_children(hwnd);
        let Some(edit) = scan.filename_edit.or(scan.fallback_edit) else {
            return Ok(SwitchOutcome::Unsupported(
                "File dialog has no filename edit control".to_string(),
            ));
        };
        let Some(ok_button) = scan.ok_button else {
            return Ok(SwitchOutcome::Unsupported(
                "File dialog has no Open confirm button".to_string(),
            ));
        };

        // GetWindowTextW may omit a foreign control's caption. Request it
        // directly only for an explicit selection, never during launcher wake.
        let has_open_button = || {
            (unsafe { GetAncestor(ok_button, GA_ROOT) == hwnd })
                && control_text(ok_button).is_some_and(|text| is_open_action(&text))
        };
        if dialog.kind != DialogKind::Open
            || !has_open_button()
            || !is_dialog_foreground(dialog.hwnd, dialog.process_id)
        {
            return Ok(SwitchOutcome::AbortedFocusLost);
        }

        {
            let _attach = ThreadAttachGuard::attach(hwnd);
            unsafe {
                let _ = SetFocus(Some(edit));
            }
        }
        // Editable file-name combos can report focus on the combo or its inner edit.
        let filename_has_focus = || {
            focused_dialog_control(hwnd).is_some_and(|focused| {
                focused == edit
                    || (unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(edit) }.ok()
                        == Some(focused)
                        && matches!(
                            window_class_name(focused).as_str(),
                            "ComboBox" | "ComboBoxEx32"
                        ))
            })
        };
        if !filename_has_focus() {
            return Ok(SwitchOutcome::AbortedFocusLost);
        }
        if !set_edit_text(edit, &normalize_dialog_file_path(file)) {
            return Ok(SwitchOutcome::Unsupported(
                UIPI_OR_REJECTED_SENTINEL.to_string(),
            ));
        }
        if !has_open_button()
            || !is_dialog_foreground(dialog.hwnd, dialog.process_id)
            || !filename_has_focus()
        {
            return Ok(SwitchOutcome::AbortedFocusLost);
        }
        if unsafe { PostMessageW(Some(ok_button), BM_CLICK, WPARAM(0), LPARAM(0)) }.is_err() {
            return Ok(SwitchOutcome::Unsupported(
                UIPI_OR_REJECTED_SENTINEL.to_string(),
            ));
        }
        Ok(SwitchOutcome::SelectedFile)
    }

    pub(super) fn enumerate_explorer_window_folders() -> Vec<(usize, PathBuf)> {
        let Some(_com) = ComInitGuard::enter() else {
            return Vec::new();
        };

        let z_ranks = explorer_z_order_ranks();
        let shell_windows: IShellWindows =
            match unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_ALL) } {
                Ok(sw) => sw,
                Err(_) => return Vec::new(),
            };
        let Ok(count) = (unsafe { shell_windows.Count() }) else {
            return Vec::new();
        };

        let mut results = Vec::new();
        for idx in 0..count {
            let var = VARIANT {
                Anonymous: VARIANT_0 {
                    Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                        vt: VT_I4,
                        wReserved1: 0,
                        wReserved2: 0,
                        wReserved3: 0,
                        Anonymous: VARIANT_0_0_0 { lVal: idx },
                    }),
                },
            };
            let Ok(disp) = (unsafe { shell_windows.Item(&var) }) else {
                continue;
            };
            let Ok(browser) = disp.cast::<IWebBrowserApp>() else {
                continue;
            };
            let hwnd_val = unsafe { browser.HWND() }.map(|h| h.0).unwrap_or(0);
            let z_rank = z_ranks
                .get(&hwnd_val)
                .copied()
                .unwrap_or(usize::MAX - (idx as usize));

            let Ok(sp) = browser.cast::<IServiceProvider>() else {
                continue;
            };
            let Ok(shell_browser) =
                (unsafe { sp.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) })
            else {
                continue;
            };
            let Ok(shell_view) = (unsafe { shell_browser.QueryActiveShellView() }) else {
                continue;
            };
            let Ok(folder_view) = shell_view.cast::<IFolderView>() else {
                continue;
            };
            let Ok(persist) = (unsafe { folder_view.GetFolder::<IPersistFolder2>() }) else {
                continue;
            };
            let Ok(pidl) = (unsafe { persist.GetCurFolder() }) else {
                continue;
            };
            let _pidl_guard = PidlGuard(pidl);
            let mut buf = [0u16; 260];
            if unsafe { SHGetPathFromIDListW(pidl.cast_const(), &mut buf) }.as_bool() {
                let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                if len > 0 {
                    results.push((z_rank, PathBuf::from(String::from_utf16_lossy(&buf[..len]))));
                }
            }
        }
        results
    }

    fn explorer_z_order_ranks() -> HashMap<isize, usize> {
        let mut ranks = HashMap::new();
        let mut cur = match unsafe { GetTopWindow(None) } {
            Ok(hwnd) => hwnd,
            Err(_) => return ranks,
        };
        let mut rank = 0usize;
        while !cur.is_invalid() && rank < 512 {
            let class = window_class_name(cur);
            if class == "CabinetWClass" || class == "ExploreWClass" {
                ranks.insert(cur.0 as isize, rank);
            }
            rank += 1;
            cur = match unsafe { GetWindow(cur, GW_HWNDNEXT) } {
                Ok(next) => next,
                Err(_) => break,
            };
        }
        ranks
    }

    fn window_class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 128];
        let len = unsafe { GetClassNameW(hwnd, &mut buf) };
        if len <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize])
    }

    fn window_text(hwnd: HWND) -> String {
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if copied <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..copied as usize])
    }

    fn focused_dialog_control(hwnd: HWND) -> Option<HWND> {
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetGUIThreadInfo(0, &mut info) }.ok()?;
        (info.hwndActive == hwnd && unsafe { GetAncestor(info.hwndFocus, GA_ROOT) } == hwnd)
            .then_some(info.hwndFocus)
    }

    fn control_text(hwnd: HWND) -> Option<String> {
        // Allow a full Win32 path plus a spare character to detect truncation.
        let mut buf = vec![0u16; 32769];
        let mut copied = 0;
        let result = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_GETTEXT,
                WPARAM(buf.len()),
                LPARAM(buf.as_mut_ptr() as isize),
                SMTO_ABORTIFHUNG,
                500,
                Some(&mut copied),
            )
        };
        if result.0 == 0 || copied >= buf.len() - 1 {
            return None;
        }
        String::from_utf16(&buf[..copied]).ok()
    }

    fn set_edit_text(hwnd: HWND, text: &str) -> bool {
        let wide = encode_wide_null(text);
        let mut accepted = 0;
        let sent = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_SETTEXT,
                WPARAM(0),
                LPARAM(wide.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                500,
                Some(&mut accepted),
            )
        };
        sent.0 != 0 && accepted != 0 && control_text(hwnd).as_deref() == Some(text)
    }

    fn send_key_combo(events: &[(VIRTUAL_KEY, bool)]) -> bool {
        let inputs: Vec<INPUT> = events
            .iter()
            .map(|&(vk, key_up)| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: 0,
                        dwFlags: if key_up {
                            KEYEVENTF_KEYUP
                        } else {
                            KEYBD_EVENT_FLAGS(0)
                        },
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            })
            .collect();
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        sent as usize == inputs.len()
    }

    fn encode_wide_null(text: &str) -> Vec<u16> {
        let mut wide: Vec<u16> = std::ffi::OsStr::new(text).encode_wide().collect();
        wide.push(0);
        wide
    }

    fn process_display_name(pid: u32) -> Option<String> {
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
        let stem = Path::new(&exe_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())?;
        Some(stem.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct MockDialogState {
        foreground_hwnd: isize,
        dialog: Option<DialogContext>,
        filename: String,
        current_dir: PathBuf,
        save_committed: bool,
        open_committed: Option<PathBuf>,
        clipboard_touched: bool,
        explorer_candidates: Vec<(usize, PathBuf)>,
    }

    struct MockDialogAdapter {
        state: RefCell<MockDialogState>,
    }

    impl MockDialogAdapter {
        fn new(dialog: DialogContext, initial_filename: &str, current_dir: PathBuf) -> Self {
            Self {
                state: RefCell::new(MockDialogState {
                    foreground_hwnd: dialog.hwnd,
                    dialog: Some(dialog),
                    filename: initial_filename.to_string(),
                    current_dir,
                    save_committed: false,
                    open_committed: None,
                    clipboard_touched: false,
                    explorer_candidates: Vec::new(),
                }),
            }
        }
    }

    impl DialogAdapter for MockDialogAdapter {
        fn active_dialog(&self) -> Option<DialogContext> {
            let st = self.state.borrow();
            st.dialog.clone().filter(|d| d.hwnd == st.foreground_hwnd)
        }

        fn is_foreground(&self, dialog: &DialogContext) -> bool {
            self.state.borrow().foreground_hwnd == dialog.hwnd
        }

        fn read_filename(&self, _dialog: &DialogContext) -> Option<String> {
            Some(self.state.borrow().filename.clone())
        }

        fn navigate_folder(&self, dialog: &DialogContext, folder: &Path) -> Result<SwitchOutcome> {
            let mut st = self.state.borrow_mut();
            if st.foreground_hwnd != dialog.hwnd {
                return Ok(SwitchOutcome::AbortedFocusLost);
            }
            st.current_dir = folder.to_path_buf();
            match dialog.kind {
                DialogKind::Save => Ok(SwitchOutcome::SwitchedDirectoryPreservingName),
                DialogKind::Open => Ok(SwitchOutcome::SwitchedFolder),
            }
        }

        fn commit_file_selection(
            &self,
            dialog: &DialogContext,
            file: &Path,
        ) -> Result<SwitchOutcome> {
            let mut st = self.state.borrow_mut();
            if st.foreground_hwnd != dialog.hwnd {
                return Ok(SwitchOutcome::AbortedFocusLost);
            }
            if dialog.kind == DialogKind::Save {
                if let Some(parent) = target_parent_dir(file) {
                    st.current_dir = parent;
                }
                return Ok(SwitchOutcome::SwitchedDirectoryPreservingName);
            }
            st.open_committed = Some(file.to_path_buf());
            Ok(SwitchOutcome::SelectedFile)
        }

        fn switch_folder(&self, dialog: &DialogContext, folder: &Path) -> Result<SwitchOutcome> {
            self.navigate_folder(dialog, folder)
        }

        fn select_file(&self, dialog: &DialogContext, file: &Path) -> Result<SwitchOutcome> {
            self.commit_file_selection(dialog, file)
        }

        fn open_explorer_folders(&self) -> Vec<QuickSwitchFolder> {
            let st = self.state.borrow();
            finalize_explorer_folders(st.explorer_candidates.clone(), |_| true)
        }
    }

    #[test]
    fn open_dialog_selects_file_and_navigates_directory() {
        let dialog = DialogContext {
            hwnd: 1001,
            process_id: 42,
            app_name: "Code".to_string(),
            kind: DialogKind::Open,
        };
        let adapter = MockDialogAdapter::new(dialog.clone(), "", PathBuf::from(r"C:\Initial"));

        let dir_target = Path::new(r"C:\Users\alice\Projects");
        let dir_outcome = execute_quick_switch(&adapter, &dialog, dir_target, true).unwrap();
        assert_eq!(dir_outcome, SwitchOutcome::SwitchedFolder);
        assert!(dir_outcome.is_switched());
        assert_eq!(adapter.state.borrow().current_dir, dir_target);
        assert!(adapter.state.borrow().open_committed.is_none());

        let file_target = Path::new(r"C:\Users\alice\Projects\README.md");
        let file_outcome = execute_quick_switch(&adapter, &dialog, file_target, false).unwrap();
        assert_eq!(file_outcome, SwitchOutcome::SelectedFile);
        assert_eq!(
            adapter.state.borrow().open_committed.as_deref(),
            Some(file_target)
        );
        assert!(!adapter.state.borrow().clipboard_touched);
    }

    #[test]
    fn save_dialog_navigates_directory_preserving_filename_and_never_commits_save() {
        let dialog = DialogContext {
            hwnd: 2002,
            process_id: 88,
            app_name: "Notepad".to_string(),
            kind: DialogKind::Save,
        };
        let adapter = MockDialogAdapter::new(
            dialog.clone(),
            "QuarterlyReport.docx",
            PathBuf::from(r"C:\Temp"),
        );

        let target_dir = Path::new(r"D:\Reports\2026");
        let outcome = execute_quick_switch(&adapter, &dialog, target_dir, true).unwrap();
        assert_eq!(outcome, SwitchOutcome::SwitchedDirectoryPreservingName);
        assert_eq!(adapter.state.borrow().current_dir, target_dir);
        assert_eq!(adapter.state.borrow().filename, "QuarterlyReport.docx");
        assert!(!adapter.state.borrow().save_committed);
        assert!(!adapter.state.borrow().clipboard_touched);

        // Selecting a file in Save mode navigates to its parent directory and NEVER overwrites or clicks Save!
        let target_file = Path::new(r"D:\Archive\existing.docx");
        let file_outcome = execute_quick_switch(&adapter, &dialog, target_file, false).unwrap();
        assert_eq!(file_outcome, SwitchOutcome::SwitchedDirectoryPreservingName);
        assert_eq!(adapter.state.borrow().current_dir, Path::new(r"D:\Archive"));
        assert_eq!(adapter.state.borrow().filename, "QuarterlyReport.docx");
        assert!(!adapter.state.borrow().save_committed);
    }

    #[test]
    fn localized_dialog_buttons_take_priority_and_only_open_can_commit() {
        for (open, save) in [
            ("&Open", "&Save"),
            ("打开(&O)", "保存(&S)"),
            ("開啟(&O)", "儲存(&S)"),
            ("開く(&O)", "保存(&S)"),
            ("열기(&O)", "저장(&S)"),
            ("&Öffnen", "&Speichern"),
            ("&Ouvrir", "&Enregistrer"),
            ("&Abrir", "&Guardar"),
        ] {
            assert_eq!(
                classify_dialog_kind("Save As", open, &[]),
                DialogKind::Open,
                "{open}"
            );
            assert_eq!(
                classify_dialog_kind("Open", save, &[]),
                DialogKind::Save,
                "{save}"
            );
        }
    }

    #[test]
    fn ambiguous_dialog_never_commits_or_replaces_the_filename() {
        for (title, button) in [
            ("Speichern unter", ""),
            ("Open", "Publish"),
            ("Open", "Open and overwrite"),
            ("", ""),
        ] {
            let dialog = DialogContext {
                hwnd: 2002,
                process_id: 88,
                app_name: "Writer".to_string(),
                kind: classify_dialog_kind(title, button, &[]),
            };
            let adapter =
                MockDialogAdapter::new(dialog.clone(), "Draft.docx", PathBuf::from(r"C:\Temp"));
            let outcome = execute_quick_switch(
                &adapter,
                &dialog,
                Path::new(r"D:\Archive\existing.docx"),
                false,
            )
            .unwrap();
            assert_eq!(
                outcome,
                SwitchOutcome::SwitchedDirectoryPreservingName,
                "{title} / {button}"
            );
            let state = adapter.state.borrow();
            assert_eq!(state.current_dir, Path::new(r"D:\Archive"));
            assert_eq!(state.filename, "Draft.docx");
            assert!(state.open_committed.is_none());
        }
    }

    #[test]
    fn stale_open_dialog_cannot_commit_after_kind_change_or_disappearance() {
        let dialog = DialogContext {
            hwnd: 2002,
            process_id: 88,
            app_name: "Writer".to_string(),
            kind: DialogKind::Open,
        };
        for live in [
            Some(DialogContext {
                kind: DialogKind::Save,
                ..dialog.clone()
            }),
            None,
        ] {
            let adapter =
                MockDialogAdapter::new(dialog.clone(), "Draft.docx", PathBuf::from(r"C:\Temp"));
            adapter.state.borrow_mut().dialog = live;
            let outcome = execute_quick_switch(
                &adapter,
                &dialog,
                Path::new(r"D:\Archive\existing.docx"),
                false,
            )
            .unwrap();
            assert_eq!(outcome, SwitchOutcome::AbortedFocusLost);
            let state = adapter.state.borrow();
            assert_eq!(state.current_dir, Path::new(r"C:\Temp"));
            assert_eq!(state.filename, "Draft.docx");
            assert!(state.open_committed.is_none());
        }
    }

    #[test]
    fn quick_switch_aborts_when_dialog_focus_lost() {
        let dialog = DialogContext {
            hwnd: 3003,
            process_id: 99,
            app_name: "Word".to_string(),
            kind: DialogKind::Save,
        };
        let adapter =
            MockDialogAdapter::new(dialog.clone(), "Draft.docx", PathBuf::from(r"C:\Temp"));
        adapter.state.borrow_mut().foreground_hwnd = 9999;

        let outcome =
            execute_quick_switch(&adapter, &dialog, Path::new(r"D:\Target"), true).unwrap();
        assert_eq!(outcome, SwitchOutcome::AbortedFocusLost);
        assert!(!outcome.is_switched());
        assert_eq!(
            adapter.state.borrow().current_dir,
            PathBuf::from(r"C:\Temp")
        );
    }

    #[test]
    fn quick_switch_rejects_symlink_or_cloud_placeholder_targets() {
        let seq = std::process::id();
        let base = fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        let temp = base.join(format!("lumen-qs-symlink-{seq}"));
        let real_dir = temp.join("real");
        let real_file = temp.join("plain.txt");
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&real_dir).unwrap();
        fs::write(&real_file, b"hello").unwrap();

        let dialog = DialogContext {
            hwnd: 4004,
            process_id: 100,
            app_name: "Notepad".to_string(),
            kind: DialogKind::Open,
        };
        let adapter = MockDialogAdapter::new(dialog.clone(), "", PathBuf::from("/tmp"));

        // Mismatched directory/file kinds must be rejected cleanly on all platforms.
        let file_as_dir = execute_quick_switch(&adapter, &dialog, &real_file, true).unwrap();
        assert!(matches!(file_as_dir, SwitchOutcome::Unsupported(_)));
        let dir_as_file = execute_quick_switch(&adapter, &dialog, &real_dir, false).unwrap();
        assert!(matches!(dir_as_file, SwitchOutcome::Unsupported(_)));

        #[cfg(unix)]
        {
            let link_dir = temp.join("link");
            std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();
            let outcome = execute_quick_switch(&adapter, &dialog, &link_dir, true).unwrap();
            assert!(matches!(outcome, SwitchOutcome::Unsupported(_)));
        }

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn explorer_folder_finalization_deduplicates_filters_and_preserves_z_order() {
        let candidates = vec![
            (3, PathBuf::from(r"D:\Projects\Lumen\")),
            (0, PathBuf::from(r"C:\Users\alice\Desktop")),
            (1, PathBuf::from(r"c:\users\alice\desktop\")),
            (2, PathBuf::from(r"C:\Users\alice\OneDrive\CloudOnly")),
        ];
        let folders = finalize_explorer_folders(candidates, |path| {
            !path.to_string_lossy().contains("CloudOnly")
        });
        assert_eq!(
            folders,
            vec![
                QuickSwitchFolder {
                    path: r"C:\Users\alice\Desktop".to_string(),
                    name: "Desktop".to_string(),
                    pinned: false,
                },
                QuickSwitchFolder {
                    path: r"D:\Projects\Lumen".to_string(),
                    name: "Lumen".to_string(),
                    pinned: false,
                },
            ]
        );
    }

    #[test]
    fn classify_dialog_kind_handles_english_and_chinese_save_vs_open() {
        assert_eq!(
            classify_dialog_kind("Save As", "&Save", &["Save as &type:"]),
            DialogKind::Save
        );
        assert_eq!(
            classify_dialog_kind("另存为", "保存(&S)", &["保存类型(&T):"]),
            DialogKind::Save
        );
        assert_eq!(
            classify_dialog_kind("Open", "&Open", &["File &name:"]),
            DialogKind::Open
        );
        assert_eq!(
            classify_dialog_kind("打开", "打开(&O)", &["文件名(&N):"]),
            DialogKind::Open
        );
        assert_eq!(
            classify_dialog_kind("Select Workspace", "Choose", &[]),
            DialogKind::Open
        );
    }

    #[test]
    fn verify_dialog_identity_and_folder_confirmation_enforce_terminal_state() {
        let dialog = DialogContext {
            hwnd: 5005,
            process_id: 777,
            app_name: "Word".to_string(),
            kind: DialogKind::Save,
        };
        let same = dialog.clone();
        let reused_hwnd = DialogContext {
            process_id: 888,
            ..dialog.clone()
        };
        assert!(verify_dialog_identity(&dialog, &same));
        assert!(!verify_dialog_identity(&dialog, &reused_hwnd));

        let mut reads = 0usize;
        let confirmed = wait_for_dialog_folder_confirmation(
            Path::new(r"D:\Reports\2026"),
            800,
            25,
            || {
                reads += 1;
                if reads >= 3 {
                    Some(PathBuf::from(r"d:/reports/2026/"))
                } else {
                    Some(PathBuf::from(r"C:\Initial"))
                }
            },
            || true,
            |_| {},
        );
        assert!(matches!(confirmed, DialogFolderConfirm::Confirmed(_)));

        let focus_lost = wait_for_dialog_folder_confirmation(
            Path::new(r"D:\Reports\2026"),
            800,
            25,
            || Some(PathBuf::from(r"C:\Initial")),
            || false,
            |_| {},
        );
        assert_eq!(focus_lost, DialogFolderConfirm::FocusLost);

        let timeout = wait_for_dialog_folder_confirmation(
            Path::new(r"D:\Reports\2026"),
            100,
            25,
            || Some(PathBuf::from(r"C:\Stuck")),
            || true,
            |_| {},
        );
        assert_eq!(timeout, DialogFolderConfirm::TimedOutMismatch);

        let unreadable = wait_for_dialog_folder_confirmation(
            Path::new(r"D:\Reports\2026"),
            50,
            25,
            || None,
            || true,
            |_| {},
        );
        assert_eq!(unreadable, DialogFolderConfirm::Unreadable);
    }

    #[test]
    fn execute_quick_switch_rejects_unconfirmed_folder_and_mutated_save_filename() {
        struct MismatchAdapter {
            dialog: DialogContext,
            actual_folder: PathBuf,
            filename_seq: RefCell<Vec<String>>,
        }
        impl DialogAdapter for MismatchAdapter {
            fn active_dialog(&self) -> Option<DialogContext> {
                Some(self.dialog.clone())
            }
            fn switch_folder(&self, _d: &DialogContext, _f: &Path) -> Result<SwitchOutcome> {
                Ok(SwitchOutcome::SwitchedDirectoryPreservingName)
            }
            fn select_file(&self, _d: &DialogContext, _f: &Path) -> Result<SwitchOutcome> {
                Ok(SwitchOutcome::SwitchedDirectoryPreservingName)
            }
            fn read_current_folder(&self, _d: &DialogContext) -> Option<PathBuf> {
                Some(self.actual_folder.clone())
            }
            fn read_filename(&self, _d: &DialogContext) -> Option<String> {
                let mut seq = self.filename_seq.borrow_mut();
                if seq.is_empty() {
                    None
                } else {
                    Some(seq.remove(0))
                }
            }
        }

        let dialog = DialogContext {
            hwnd: 6006,
            process_id: 901,
            app_name: "Notepad".to_string(),
            kind: DialogKind::Save,
        };
        let wrong_dir = MismatchAdapter {
            dialog: dialog.clone(),
            actual_folder: PathBuf::from(r"C:\StillHere"),
            filename_seq: RefCell::new(vec!["doc.txt".into(), "doc.txt".into()]),
        };
        let res = execute_quick_switch(&wrong_dir, &dialog, Path::new(r"D:\Wanted"), true).unwrap();
        assert!(matches!(res, SwitchOutcome::Unsupported(_)));

        let mutated_name = MismatchAdapter {
            dialog: dialog.clone(),
            actual_folder: PathBuf::from(r"D:\Wanted"),
            filename_seq: RefCell::new(vec!["doc.txt".into(), "D:\\Wanted".into()]),
        };
        let res2 =
            execute_quick_switch(&mutated_name, &dialog, Path::new(r"D:\Wanted"), true).unwrap();
        assert!(matches!(res2, SwitchOutcome::Unsupported(_)));
    }

    #[test]
    fn normalize_dialog_file_path_strips_extended_prefixes_and_normalizes_separators() {
        assert_eq!(
            normalize_dialog_file_path(Path::new(r"\\?\C:\Users\Alice/Docs/report.pdf")),
            r"C:\Users\Alice\Docs\report.pdf"
        );
        assert_eq!(
            normalize_dialog_file_path(Path::new(r"\\?\UNC\server\share/a/b.txt")),
            r"\\server\share\a\b.txt"
        );
        assert_eq!(
            normalize_dialog_file_path(Path::new("D:/Work/slides.pptx")),
            r"D:\Work\slides.pptx"
        );
    }
}
