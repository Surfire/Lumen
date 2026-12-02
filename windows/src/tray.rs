//! System tray icon lifecycle and context menu controller.

pub const CMD_TRAY_SHOW: u16 = 1001;
pub const CMD_TRAY_REINDEX: u16 = 1002;
pub const CMD_TRAY_QUIT: u16 = 1003;

/// Controller for the Windows notification-area tray icon and menu.
#[derive(Debug, Default)]
pub struct TrayController {
    #[cfg(windows)]
    hwnd_raw: Option<isize>,
    #[cfg(windows)]
    installed: bool,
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
        use windows::Win32::UI::WindowsAndMessaging::{IDI_APPLICATION, LoadIconW};

        self.remove();

        let icon = unsafe { LoadIconW(None, IDI_APPLICATION)? };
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
            anyhow::bail!("Shell_NotifyIconW(NIM_ADD) failed");
        }
        self.hwnd_raw = Some(hwnd.0 as isize);
        self.installed = true;
        Ok(())
    }

    #[cfg(windows)]
    pub fn update_tooltip(&self, tooltip: &str) {
        if !self.installed {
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
                unsafe {
                    let _ = AppendMenuW(menu, MF_STRING, CMD_TRAY_SHOW as usize, w!("Show Lumen"));
                    let _ = AppendMenuW(
                        menu,
                        MF_STRING,
                        CMD_TRAY_REINDEX as usize,
                        w!("Reindex Now"),
                    );
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(menu, MF_STRING, CMD_TRAY_QUIT as usize, w!("Quit"));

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
        if !self.installed {
            return;
        }
        if let Some(hwnd) = self.hwnd() {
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
        self.installed = false;
        self.hwnd_raw = None;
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
