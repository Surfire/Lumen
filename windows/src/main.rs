#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! CLI and desktop host entrypoint for `lumen-win`.

use anyhow::Result;
use std::path::PathBuf;

fn main() -> Result<()> {
    let mut smoke = false;
    let mut onedrive_sample: Option<PathBuf> = None;

    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--smoke" {
            smoke = true;
        } else if arg == "--onedrive-sample" {
            let value = args
                .next()
                .ok_or_else(|| anyhow::anyhow!("--onedrive-sample requires a file path"))?;
            if value.is_empty() {
                anyhow::bail!("--onedrive-sample requires a non-empty file path");
            }
            onedrive_sample = Some(PathBuf::from(value));
        } else if let Some(raw) = arg
            .to_str()
            .and_then(|s| s.strip_prefix("--onedrive-sample="))
        {
            if raw.is_empty() {
                anyhow::bail!("--onedrive-sample= requires a non-empty file path");
            }
            onedrive_sample = Some(PathBuf::from(raw));
        } else {
            anyhow::bail!("unknown argument: {}", arg.to_string_lossy());
        }
    }

    if smoke {
        #[cfg(windows)]
        attach_parent_console_if_needed();
    }

    lumen_win::shell::run_with_options(smoke, onedrive_sample)
}

#[cfg(windows)]
fn attach_parent_console_if_needed() {
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };

    let has_stdout =
        unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.is_ok_and(|h| !h.is_invalid() && !h.0.is_null());
    if !has_stdout {
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}
