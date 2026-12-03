#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! CLI and desktop host entrypoint for `lumen-win`.

use anyhow::Result;
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Default, PartialEq, Eq)]
struct CliOptions {
    smoke: bool,
    start_hidden: bool,
    onedrive_sample: Option<PathBuf>,
}

fn parse_cli_args<I>(args: I) -> Result<CliOptions>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = CliOptions::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if arg == "--smoke" {
            opts.smoke = true;
        } else if arg == "--background" || arg == "--hidden" {
            opts.start_hidden = true;
        } else if arg == "--onedrive-sample" {
            let value = iter
                .next()
                .ok_or_else(|| anyhow::anyhow!("--onedrive-sample requires a file path"))?;
            if value.is_empty() {
                anyhow::bail!("--onedrive-sample requires a non-empty file path");
            }
            opts.onedrive_sample = Some(PathBuf::from(value));
        } else if let Some(raw) = arg
            .to_str()
            .and_then(|s| s.strip_prefix("--onedrive-sample="))
        {
            if raw.is_empty() {
                anyhow::bail!("--onedrive-sample= requires a non-empty file path");
            }
            opts.onedrive_sample = Some(PathBuf::from(raw));
        } else {
            anyhow::bail!("unknown argument: {}", arg.to_string_lossy());
        }
    }
    Ok(opts)
}

fn main() -> Result<()> {
    install_panic_hook();
    let opts = parse_cli_args(std::env::args_os().skip(1))?;

    if opts.smoke {
        #[cfg(windows)]
        attach_parent_console_if_needed();
    }

    lumen_win::shell::run_with_launch_options(opts.smoke, opts.onedrive_sample, opts.start_hidden)
}

fn format_panic_log_line(info: &std::panic::PanicHookInfo<'_>) -> String {
    let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    };
    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
        .unwrap_or_else(|| "<unknown>".to_string());
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("[{ts}] panic at {location}: {payload}\n")
}

fn append_panic_log(dir: &std::path::Path, line: &str) {
    let _ = std::fs::create_dir_all(dir);
    let log_path = dir.join("lumen-win-panic.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    {
        use std::io::Write;
        let _ = file.write_all(line.as_bytes());
    }
}

fn install_panic_hook() {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let line = format_panic_log_line(info);
        let dir = lumen_win::paths::lumen_data_dir();
        append_panic_log(&dir, &line);
        prev_hook(info);
    }));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn parse_cli_args_handles_background_hidden_smoke_and_errors() {
        assert_eq!(
            parse_cli_args(args(&["--background"])).unwrap(),
            CliOptions {
                smoke: false,
                start_hidden: true,
                onedrive_sample: None,
            }
        );
        assert_eq!(
            parse_cli_args(args(&["--hidden", "--smoke"])).unwrap(),
            CliOptions {
                smoke: true,
                start_hidden: true,
                onedrive_sample: None,
            }
        );
        assert_eq!(
            parse_cli_args(args(&["--onedrive-sample=C:\\test.docx"])).unwrap(),
            CliOptions {
                smoke: false,
                start_hidden: false,
                onedrive_sample: Some(PathBuf::from("C:\\test.docx")),
            }
        );
        assert!(parse_cli_args(args(&["--bogus"])).is_err());
    }

    #[test]
    fn append_panic_log_writes_best_effort_without_panicking() {
        let dir = std::env::temp_dir().join(format!(
            "lumen-win-panic-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        append_panic_log(&dir, "[123] panic at main.rs:1:1: boom\n");
        let content = std::fs::read_to_string(dir.join("lumen-win-panic.log")).unwrap();
        assert!(content.contains("panic at main.rs:1:1: boom"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
