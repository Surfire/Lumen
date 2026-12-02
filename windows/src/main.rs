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

    lumen_win::shell::run_with_options(smoke, onedrive_sample)
}
