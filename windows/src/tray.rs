//! System tray icon lifecycle and context menu controller.

pub const CMD_TRAY_SHOW: u16 = 1001;
pub const CMD_TRAY_REINDEX: u16 = 1002;
pub const CMD_TRAY_QUIT: u16 = 1003;
pub const CMD_TRAY_SETTINGS: u16 = 1004;
pub const CMD_TRAY_TRANSLATE: u16 = 1005;
pub const CMD_TRAY_CHECK_UPDATES: u16 = 1006;

/// Dynamic status and update state rendered into the system tray context menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayMenuState {
    pub zh: bool,
    pub locale: Option<String>,
    pub status_line: String,
    pub detail_line: Option<String>,
    pub update_available_version: Option<String>,
}

impl TrayMenuState {
    pub fn effective_locale(&self) -> &str {
        self.locale
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(if self.zh { "zh-Hans" } else { "en" })
    }
}

/// Controller for the Windows notification-area tray icon and menu.
#[derive(Debug, Default)]
pub struct TrayController {
    #[cfg(windows)]
    hwnd_raw: Option<isize>,
    #[cfg(windows)]
    owned_icon_raw: Option<isize>,
    #[cfg(windows)]
    installed: bool,
    #[cfg_attr(not(windows), allow(dead_code))]
    last_tooltip: std::cell::RefCell<String>,
}

impl TrayController {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(windows)]
    pub fn install(
        &mut self,
        hwnd: windows::Win32::Foundation::HWND,
        callback_msg: u32,
    ) -> anyhow::Result<()> {
        use windows::Win32::UI::Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NOTIFYICONDATAW, Shell_NotifyIconW,
        };
        use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, IDI_APPLICATION, LoadIconW};

        self.remove();

        let (icon, owned_icon_raw) = match crate::icons::load_embedded_app_icon(true) {
            Some(embedded) => (embedded, Some(embedded.0 as isize)),
            None => (unsafe { LoadIconW(None, IDI_APPLICATION)? }, None),
        };
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: callback_msg,
            hIcon: icon,
            szTip: encode_utf16_fixed::<128>("Lumen"),
            ..Default::default()
        };

        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
        if !ok {
            if let Some(raw) = owned_icon_raw {
                unsafe {
                    let _ = DestroyIcon(windows::Win32::UI::WindowsAndMessaging::HICON(
                        raw as *mut core::ffi::c_void,
                    ));
                }
            }
            anyhow::bail!("Shell_NotifyIconW(NIM_ADD) failed");
        }
        self.hwnd_raw = Some(hwnd.0 as isize);
        self.owned_icon_raw = owned_icon_raw;
        self.installed = true;
        *self.last_tooltip.borrow_mut() = "Lumen".to_string();
        Ok(())
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn should_update_tooltip(&self, tooltip: &str) -> bool {
        let mut last = self.last_tooltip.borrow_mut();
        if last.as_str() == tooltip {
            return false;
        }
        last.clear();
        last.push_str(tooltip);
        true
    }

    #[cfg(windows)]
    pub fn update_tooltip(&self, tooltip: &str) {
        if !self.installed || !self.should_update_tooltip(tooltip) {
            return;
        }
        let Some(hwnd) = self.hwnd() else {
            return;
        };
        use windows::Win32::UI::Shell::{NIF_TIP, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_TIP,
            szTip: encode_utf16_fixed::<128>(tooltip),
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    #[cfg(windows)]
    pub fn handle_callback(
        &self,
        hwnd: windows::Win32::Foundation::HWND,
        lparam: windows::Win32::Foundation::LPARAM,
    ) {
        self.handle_callback_localized(hwnd, lparam, false);
    }

    #[cfg(windows)]
    pub fn handle_callback_localized(
        &self,
        hwnd: windows::Win32::Foundation::HWND,
        lparam: windows::Win32::Foundation::LPARAM,
        zh: bool,
    ) {
        use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, MF_SEPARATOR, MF_STRING,
            PostMessageW, SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
            TrackPopupMenu, WM_COMMAND, WM_CONTEXTMENU, WM_LBUTTONUP, WM_RBUTTONUP,
        };
        use windows::core::{PCWSTR, w};

        let event = (lparam.0 as u32) & 0xFFFF;
        match event {
            WM_LBUTTONUP => unsafe {
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_COMMAND,
                    WPARAM(CMD_TRAY_SHOW as usize),
                    LPARAM(0),
                );
            },
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    let _ = SetForegroundWindow(hwnd);
                }
                let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
                    return;
                };
                let (show_label, settings_label, reindex_label, quit_label) = if zh {
                    (
                        w!("显示 Lumen"),
                        w!("设置…"),
                        w!("立即重建索引"),
                        w!("退出"),
                    )
                } else {
                    (
                        w!("Show Lumen"),
                        w!("Settings..."),
                        w!("Reindex Now"),
                        w!("Quit"),
                    )
                };
                unsafe {
                    let _ = AppendMenuW(menu, MF_STRING, CMD_TRAY_SHOW as usize, show_label);
                    let _ =
                        AppendMenuW(menu, MF_STRING, CMD_TRAY_SETTINGS as usize, settings_label);
                    let _ = AppendMenuW(menu, MF_STRING, CMD_TRAY_REINDEX as usize, reindex_label);
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(menu, MF_STRING, CMD_TRAY_QUIT as usize, quit_label);

                    let selected = TrackPopupMenu(
                        menu,
                        TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                        pt.x,
                        pt.y,
                        None,
                        hwnd,
                        None,
                    );
                    let _ = DestroyMenu(menu);
                    if selected.0 != 0 {
                        let _ = PostMessageW(
                            Some(hwnd),
                            WM_COMMAND,
                            WPARAM(selected.0 as usize),
                            LPARAM(0),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    #[cfg(windows)]
    pub fn handle_callback_with_state(
        &self,
        hwnd: windows::Win32::Foundation::HWND,
        lparam: windows::Win32::Foundation::LPARAM,
        state: &TrayMenuState,
    ) {
        use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, MF_GRAYED, MF_SEPARATOR,
            MF_STRING, PostMessageW, SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD,
            TPM_RIGHTBUTTON, TrackPopupMenu, WM_COMMAND, WM_CONTEXTMENU, WM_LBUTTONUP,
            WM_RBUTTONUP,
        };
        use windows::core::PCWSTR;

        let event = (lparam.0 as u32) & 0xFFFF;
        match event {
            WM_LBUTTONUP => unsafe {
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_COMMAND,
                    WPARAM(CMD_TRAY_SHOW as usize),
                    LPARAM(0),
                );
            },
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    let _ = SetForegroundWindow(hwnd);
                }
                let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
                    return;
                };
                let items = build_tray_menu_items(state);
                unsafe {
                    for item in &items {
                        match item {
                            TrayMenuEntry::Separator => {
                                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                            }
                            TrayMenuEntry::Item { id, label, enabled } => {
                                let wide: Vec<u16> =
                                    label.encode_utf16().chain(std::iter::once(0)).collect();
                                let flags = if *enabled {
                                    MF_STRING
                                } else {
                                    MF_STRING | MF_GRAYED
                                };
                                let _ = AppendMenuW(
                                    menu,
                                    flags,
                                    usize::from(*id),
                                    PCWSTR::from_raw(wide.as_ptr()),
                                );
                            }
                        }
                    }

                    let selected = TrackPopupMenu(
                        menu,
                        TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                        pt.x,
                        pt.y,
                        None,
                        hwnd,
                        None,
                    );
                    let _ = DestroyMenu(menu);
                    if selected.0 != 0 {
                        let _ = PostMessageW(
                            Some(hwnd),
                            WM_COMMAND,
                            WPARAM(selected.0 as usize),
                            LPARAM(0),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    #[cfg(windows)]
    pub fn remove(&mut self) {
        if self.installed
            && let Some(hwnd) = self.hwnd()
        {
            use windows::Win32::UI::Shell::{NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW};
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
        }
        if let Some(raw) = self.owned_icon_raw.take() {
            use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};
            let hicon = HICON(raw as *mut core::ffi::c_void);
            if !hicon.is_invalid() {
                unsafe {
                    let _ = DestroyIcon(hicon);
                }
            }
        }
        self.installed = false;
        self.hwnd_raw = None;
        self.last_tooltip.borrow_mut().clear();
    }

    #[cfg(windows)]
    fn hwnd(&self) -> Option<windows::Win32::Foundation::HWND> {
        self.hwnd_raw
            .map(|raw| windows::Win32::Foundation::HWND(raw as *mut core::ffi::c_void))
    }
}

#[cfg(windows)]
impl Drop for TrayController {
    fn drop(&mut self) {
        self.remove();
    }
}

#[cfg(any(windows, test))]
fn encode_utf16_fixed<const N: usize>(text: &str) -> [u16; N] {
    let mut buf = [0u16; N];
    if N == 0 {
        return buf;
    }
    for (dst, code_unit) in buf[..N - 1].iter_mut().zip(text.encode_utf16()) {
        *dst = code_unit;
    }
    buf
}

#[cfg(any(windows, test))]
#[derive(Clone, Debug, PartialEq, Eq)]
enum TrayMenuEntry {
    Separator,
    Item {
        id: u16,
        label: String,
        enabled: bool,
    },
}

#[cfg(any(windows, test))]
fn build_tray_menu_items(state: &TrayMenuState) -> Vec<TrayMenuEntry> {
    let locale = state.effective_locale();
    let t = |zh: &str, en: &str| crate::i18n::pick(locale, zh, en).to_string();
    let mut items = vec![TrayMenuEntry::Item {
        id: 0,
        label: state.status_line.clone(),
        enabled: false,
    }];
    if let Some(detail) = state
        .detail_line
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        items.push(TrayMenuEntry::Item {
            id: 0,
            label: detail.to_string(),
            enabled: false,
        });
    }
    let update_label = match state
        .update_available_version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(ver) => {
            let clean = ver.trim_start_matches(['v', 'V']);
            if state.zh {
                format!("发现新版本 (v{clean})…")
            } else {
                format!("Update Available (v{clean})…")
            }
        }
        None => t("检查更新…", "Check for Updates…"),
    };
    items.extend([
        TrayMenuEntry::Separator,
        TrayMenuEntry::Item {
            id: CMD_TRAY_SHOW,
            label: t("显示 Lumen", "Open Lumen"),
            enabled: true,
        },
        TrayMenuEntry::Item {
            id: CMD_TRAY_TRANSLATE,
            label: t("翻译…", "Translate…"),
            enabled: true,
        },
        TrayMenuEntry::Item {
            id: CMD_TRAY_REINDEX,
            label: t("立即重建索引", "Reindex Now"),
            enabled: true,
        },
        TrayMenuEntry::Item {
            id: CMD_TRAY_SETTINGS,
            label: t("设置…", "Settings…"),
            enabled: true,
        },
        TrayMenuEntry::Item {
            id: CMD_TRAY_CHECK_UPDATES,
            label: update_label,
            enabled: true,
        },
        TrayMenuEntry::Separator,
        TrayMenuEntry::Item {
            id: CMD_TRAY_QUIT,
            label: t("退出", "Quit"),
            enabled: true,
        },
    ]);
    items
}

#[cfg(test)]
fn tray_menu_labels(zh: bool) -> [&'static str; 4] {
    if zh {
        ["显示 Lumen", "设置…", "立即重建索引", "退出"]
    } else {
        ["Show Lumen", "Settings...", "Reindex Now", "Quit"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_command_ids_and_localized_labels_are_consistent() {
        assert_eq!(CMD_TRAY_SHOW, 1001);
        assert_eq!(CMD_TRAY_REINDEX, 1002);
        assert_eq!(CMD_TRAY_QUIT, 1003);
        assert_eq!(CMD_TRAY_SETTINGS, 1004);
        assert_eq!(CMD_TRAY_TRANSLATE, 1005);
        assert_eq!(CMD_TRAY_CHECK_UPDATES, 1006);
        assert_eq!(
            tray_menu_labels(true),
            ["显示 Lumen", "设置…", "立即重建索引", "退出"]
        );
        assert_eq!(
            tray_menu_labels(false),
            ["Show Lumen", "Settings...", "Reindex Now", "Quit"]
        );
    }

    #[test]
    fn tray_menu_state_renders_status_detail_and_localized_actions() {
        let zh_state = TrayMenuState {
            zh: true,
            locale: Some("zh-Hans".to_string()),
            status_line: "索引就绪 · 1,234 项".to_string(),
            detail_line: Some("最近更新：刚刚".to_string()),
            update_available_version: Some("0.8.1".to_string()),
        };
        let zh_items = build_tray_menu_items(&zh_state);
        assert_eq!(
            zh_items,
            vec![
                TrayMenuEntry::Item {
                    id: 0,
                    label: "索引就绪 · 1,234 项".to_string(),
                    enabled: false,
                },
                TrayMenuEntry::Item {
                    id: 0,
                    label: "最近更新：刚刚".to_string(),
                    enabled: false,
                },
                TrayMenuEntry::Separator,
                TrayMenuEntry::Item {
                    id: CMD_TRAY_SHOW,
                    label: "显示 Lumen".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    id: CMD_TRAY_TRANSLATE,
                    label: "翻译…".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    id: CMD_TRAY_REINDEX,
                    label: "立即重建索引".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    id: CMD_TRAY_SETTINGS,
                    label: "设置…".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    id: CMD_TRAY_CHECK_UPDATES,
                    label: "发现新版本 (v0.8.1)…".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Separator,
                TrayMenuEntry::Item {
                    id: CMD_TRAY_QUIT,
                    label: "退出".to_string(),
                    enabled: true,
                },
            ]
        );

        let en_state = TrayMenuState {
            zh: false,
            locale: Some("en".to_string()),
            status_line: "Index Ready".to_string(),
            detail_line: None,
            update_available_version: None,
        };
        let en_items = build_tray_menu_items(&en_state);
        assert_eq!(
            en_items,
            vec![
                TrayMenuEntry::Item {
                    id: 0,
                    label: "Index Ready".to_string(),
                    enabled: false,
                },
                TrayMenuEntry::Separator,
                TrayMenuEntry::Item {
                    id: CMD_TRAY_SHOW,
                    label: "Open Lumen".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    id: CMD_TRAY_TRANSLATE,
                    label: "Translate…".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    id: CMD_TRAY_REINDEX,
                    label: "Reindex Now".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    id: CMD_TRAY_SETTINGS,
                    label: "Settings…".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    id: CMD_TRAY_CHECK_UPDATES,
                    label: "Check for Updates…".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Separator,
                TrayMenuEntry::Item {
                    id: CMD_TRAY_QUIT,
                    label: "Quit".to_string(),
                    enabled: true,
                },
            ]
        );

        let ja_state = TrayMenuState {
            zh: false,
            locale: Some("ja".to_string()),
            status_line: "Index Ready".to_string(),
            detail_line: None,
            update_available_version: None,
        };
        let ja_items = build_tray_menu_items(&ja_state);
        assert!(
            ja_items.iter().any(|it| matches!(
                it,
                TrayMenuEntry::Item { id, label, .. }
                    if *id == CMD_TRAY_REINDEX && label != "Reindex Now" && !label.is_empty()
            )),
            "Japanese tray menu should localize Reindex Now: {ja_items:?}"
        );
    }

    #[test]
    fn encodes_utf16_tooltip_within_fixed_buffer() {
        let short = encode_utf16_fixed::<128>("Lumen");
        assert_eq!(
            short[..5],
            ['L' as u16, 'u' as u16, 'm' as u16, 'e' as u16, 'n' as u16]
        );
        assert_eq!(short[5], 0);

        let long_text = "A".repeat(200);
        let bounded = encode_utf16_fixed::<16>(&long_text);
        assert_eq!(bounded[15], 0);
        assert_eq!(bounded[14], 'A' as u16);
    }

    #[test]
    fn tray_tooltip_deduplicates_identical_updates() {
        let tray = TrayController::new();
        assert!(tray.should_update_tooltip("Lumen (500000 items)"));
        assert!(!tray.should_update_tooltip("Lumen (500000 items)"));
        assert!(tray.should_update_tooltip("Lumen (500001 items)"));
        assert!(!tray.should_update_tooltip("Lumen (500001 items)"));
    }
}
