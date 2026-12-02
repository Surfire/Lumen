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
    let opts = parse_cli_args(std::env::args_os().skip(1))?;

    if opts.smoke {
        #[cfg(windows)]
        attach_parent_console_if_needed();
    }

    lumen_win::shell::run_with_launch_options(opts.smoke, opts.onedrive_sample, opts.start_hidden)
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
}
