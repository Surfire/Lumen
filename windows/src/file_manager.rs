//! File-manager integration used only by the deferred action and show-probe workers.
//! The user's folder handler determines the provider. Explorer remains the fallback.

use serde_json::{Value, json};
use std::path::PathBuf;

const STATE: &[u8] = br#"{"v":1,"cmd":"state","selection":false}"#;

fn registered_arke(command: &str, process: &str) -> bool {
    let Some(exe) = command
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix(r#"" "%1""#))
    else {
        return false;
    };
    exe.eq_ignore_ascii_case(process)
        && exe.rsplit('\\').next().is_some_and(|name| {
            name.eq_ignore_ascii_case("arke.exe") || name.eq_ignore_ascii_case("arke-arm64.exe")
        })
}

// Arke also knows about virtual locations, URIs, network shares and archives.
// Only a rooted drive path may reach our normal local-directory checks.
fn drive_path(path: &str) -> bool {
    let [drive, b':', b'\\', ..] = path.as_bytes() else {
        return false;
    };
    drive.is_ascii_alphabetic()
        && !path[3..].contains([':', '/', '"', '*', '?', '<', '>', '|'])
        && !path.chars().any(char::is_control)
        && !path[3..].split('\\').any(|c| c.ends_with(['.', ' ']))
}

fn open_request(path: &str) -> Option<Vec<u8>> {
    if !drive_path(path) {
        return None;
    }
    let target = path.trim_end_matches('\\');
    let request = if let Some((dir, name)) = target.rsplit_once('\\') {
        let parent = if dir.len() == 2 { &path[..3] } else { dir };
        json!({"v":1, "cmd":"open", "path":parent, "select":[name]})
    } else {
        json!({"v":1, "cmd":"open", "path":&path[..3]})
    };
    serde_json::to_vec(&request).ok()
}

fn reply(bytes: &[u8]) -> Option<Value> {
    let result: Value = serde_json::from_slice(bytes).ok()?;
    (result["v"] == 1 && result.get("error").is_none()).then_some(result)
}

fn active_folder(response: &[u8]) -> Option<PathBuf> {
    let state = reply(response)?;
    let mut active = &state;
    for list in ["windows", "tabs", "panes"] {
        active = active[list]
            .as_array()?
            .iter()
            .find(|item| item["active"] == true)?;
    }
    let location = &active["location"];
    let path = location["path"].as_str()?;
    (location["kind"] == "folder" && drive_path(path)).then(|| PathBuf::from(path))
}

fn reveal_or_fallback(
    response: Option<&[u8]>,
    explorer: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    if response.and_then(reply).is_some_and(|r| r["ok"] == true) {
        return Ok(());
    }
    explorer()
}

#[cfg(windows)]
pub(crate) fn reveal(
    path: &str,
    explorer: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let response = open_request(path)
        .filter(|_| win32::local_drive(path))
        .and_then(|request| win32::ask(&request));
    reveal_or_fallback(response.as_deref(), explorer)
}

#[cfg(windows)]
pub(crate) fn preferred_folder() -> Option<PathBuf> {
    let folder = active_folder(&win32::ask(STATE)?)?;
    win32::local_drive(folder.to_str()?).then_some(folder)
}

#[cfg(windows)]
mod win32 {
    use super::*;
    use std::cell::Cell;
    use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, FindWindowW, GetWindowThreadProcessId, HWND_MESSAGE,
        SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_COPYDATA,
    };
    use windows_core::{PCWSTR, w};

    const API_ID: usize = 0x454b_5241;
    const MAX_REPLY: u32 = 256 * 1024;
    const TIMEOUT_MS: u32 = 100;

    pub(super) fn local_drive(path: &str) -> bool {
        let root = [u16::from(path.as_bytes()[0]), 58, 92, 0];
        // DRIVE_REMOVABLE, DRIVE_FIXED, DRIVE_RAMDISK. Reject mapped shares
        // before any passive metadata probe, including those with drive letters.
        matches!(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }, 2 | 3 | 6)
    }

    fn configured_window() -> Option<(HWND, u32)> {
        let target = unsafe { FindWindowW(w!("ArkeWindow"), PCWSTR::null()) }.ok()?;
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(target, Some(&mut pid)) };
        let process = crate::security::process_image_path(pid)?;
        let mut value = [0u16; 1024];
        let mut bytes = std::mem::size_of_val(&value) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Classes\\Folder\\shell\\open\\command"),
                PCWSTR::null(),
                RRF_RT_REG_SZ,
                None,
                Some(value.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let command = String::from_utf16(&value[..value.iter().position(|c| *c == 0)?]).ok()?;
        registered_arke(&command, &process).then_some((target, pid))
    }

    // Each worker makes one synchronous request. The reply arrives as a nested
    // sent message on that same thread. Never keep a foreign pointer or pass a
    // pointer to stack state to a window procedure.
    thread_local! {
        static REPLY: Cell<Option<Vec<u8>>> = const { Cell::new(None) };
    }

    unsafe extern "system" fn receive(
        window: HWND,
        msg: u32,
        sender: WPARAM,
        param: LPARAM,
        expected: usize,
        pid: usize,
    ) -> LRESULT {
        if msg != WM_COPYDATA {
            return unsafe { DefSubclassProc(window, msg, sender, param) };
        }
        if sender.0 != expected || param.0 == 0 {
            return LRESULT(0);
        }
        let mut live_pid = 0;
        unsafe { GetWindowThreadProcessId(HWND(sender.0 as *mut _), Some(&mut live_pid)) };
        if live_pid as usize != pid {
            return LRESULT(0);
        }
        // WM_COPYDATA marshals these bytes for the lifetime of this callback.
        let data = unsafe { &*(param.0 as *const COPYDATASTRUCT) };
        if data.dwData != API_ID || data.lpData.is_null() || !(1..=MAX_REPLY).contains(&data.cbData)
        {
            return LRESULT(0);
        }
        let bytes = unsafe { std::slice::from_raw_parts(data.lpData.cast(), data.cbData as usize) };
        REPLY.set(Some(bytes.to_vec()));
        LRESULT(1)
    }

    pub(super) fn ask(request: &[u8]) -> Option<Vec<u8>> {
        let (target, pid) = configured_window()?;
        exchange(target, pid, request)
    }

    fn message_window() -> Option<HWND> {
        unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                PCWSTR::null(),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .ok()
    }

    fn exchange(target: HWND, pid: u32, request: &[u8]) -> Option<Vec<u8>> {
        let data = COPYDATASTRUCT {
            dwData: API_ID,
            cbData: request.len().try_into().ok()?,
            lpData: request.as_ptr().cast_mut().cast(),
        };
        let window = message_window()?;
        let mut accepted = 0;
        let mut live_pid = 0;
        REPLY.set(None);
        let sent = unsafe {
            SetWindowSubclass(window, Some(receive), target.0 as usize, pid as usize).as_bool()
                && GetWindowThreadProcessId(target, Some(&mut live_pid)) != 0 && live_pid == pid
                // The nested WM_COPYDATA reply requires pumping sent messages.
                && SendMessageTimeoutW(
                    target, WM_COPYDATA, WPARAM(window.0 as usize),
                    LPARAM(std::ptr::from_ref(&data) as isize),
                    SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT, TIMEOUT_MS, Some(&mut accepted),
                ).0 != 0
        };
        let response = REPLY.take();
        unsafe {
            let _ = DestroyWindow(window);
        }
        response.filter(|_| sent && accepted != 0)
    }

    #[test]
    fn nested_copydata_requires_the_chosen_window_and_live_process() {
        use windows::Win32::System::Threading::GetCurrentProcessId;
        use windows::Win32::UI::WindowsAndMessaging::SendMessageW;

        unsafe extern "system" fn echo(
            hwnd: HWND,
            msg: u32,
            sender: WPARAM,
            data: LPARAM,
            _: usize,
            wrong: usize,
        ) -> LRESULT {
            if msg == WM_COPYDATA {
                let reply = if wrong == 0 {
                    hwnd.0 as usize
                } else {
                    sender.0
                };
                unsafe {
                    SendMessageW(
                        HWND(sender.0 as *mut _),
                        msg,
                        Some(WPARAM(reply)),
                        Some(data),
                    )
                };
                return LRESULT(1);
            }
            unsafe { DefSubclassProc(hwnd, msg, sender, data) }
        }

        let peer = message_window().unwrap();
        let pid = unsafe { GetCurrentProcessId() };
        assert!(unsafe { SetWindowSubclass(peer, Some(echo), 0, 0).as_bool() });
        assert_eq!(exchange(peer, pid, STATE).as_deref(), Some(STATE));
        assert!(exchange(peer, pid + 1, STATE).is_none());
        assert!(exchange(peer, pid, &vec![0; MAX_REPLY as usize + 1]).is_none());
        assert!(unsafe { SetWindowSubclass(peer, Some(echo), 0, 1).as_bool() });
        assert!(exchange(peer, pid, STATE).is_none());
        unsafe {
            DestroyWindow(peer).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_matching_window_name_alone_is_not_an_opt_in() {
        let cmd = r#""C:\Apps\Arke.exe" "%1""#;
        assert!(registered_arke(cmd, r"c:\apps\arke.exe"));
        assert!(!registered_arke(cmd, r"C:\Temp\arke.exe"));
        assert!(!registered_arke(
            r#""C:\Apps\Other.exe" "%1""#,
            r"C:\Apps\Other.exe"
        ));
        assert!(!registered_arke(
            r#""C:\Apps\Arke.exe" /other "%1""#,
            r"C:\Apps\Arke.exe"
        ));
    }

    #[test]
    fn reveal_selects_the_exact_leaf_and_falls_back_only_when_not_accepted() {
        for (path, parent, selected) in [
            (r"D:\工作\Q4 & Plans.zip", r"D:\工作", "Q4 & Plans.zip"),
            (r"C:\My Docs\", r"C:\", "My Docs"),
        ] {
            let request: Value = serde_json::from_slice(&open_request(path).unwrap()).unwrap();
            assert_eq!(
                request,
                json!({"cmd":"open","v":1,"path":parent,"select":[selected]})
            );
        }
        let root: Value = serde_json::from_slice(&open_request(r"E:\").unwrap()).unwrap();
        assert_eq!(root, json!({"cmd":"open","v":1,"path":"E:\\"}));
        let mut calls = 0;
        for response in [
            None,
            Some(&b"bad"[..]),
            Some(br#"{"v":1,"error":{"code":"not_found"}}"#),
            Some(br#"{"v":2,"ok":true}"#),
            Some(br#"{"v":1,"ok":false}"#),
        ] {
            reveal_or_fallback(response, || {
                calls += 1;
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(calls, 5);
        reveal_or_fallback(Some(br#"{"v":1,"ok":true}"#), || panic!("duplicate reveal")).unwrap();
    }

    #[test]
    fn quick_switch_uses_only_the_active_local_pane_and_never_requests_selection() {
        assert_eq!(
            serde_json::from_slice::<Value>(STATE).unwrap(),
            json!({"v":1,"cmd":"state","selection":false})
        );
        let mut state = json!({"v":1, "windows":[{"active":false}, {"active":true,"tabs":[
            {"active":false}, {"active":true,"panes":[{"active":false},
            {"active":true,"location":{"kind":"folder","path":"D:\\工作"}}]}
        ]}]});
        let read = |s: &Value| active_folder(&serde_json::to_vec(s).unwrap());
        assert_eq!(read(&state), Some(PathBuf::from(r"D:\工作")));
        let loc = "/windows/1/tabs/1/panes/1/location";
        for kind in ["archive", "search", "remote", "home", "future"] {
            state.pointer_mut(loc).unwrap()["kind"] = json!(kind);
            assert_eq!(read(&state), None);
        }
        for path in [
            r"\\host\share",
            r"\\?\C:\",
            "relative",
            r"D:relative",
            "file:///D:/",
            r"D:\..\other",
            r"D:\foo:stream",
            "D:\\bad\npath",
        ] {
            *state.pointer_mut(loc).unwrap() = json!({"kind":"folder","path":path});
            assert_eq!(read(&state), None);
            assert!(open_request(path).is_none());
        }
    }
}
