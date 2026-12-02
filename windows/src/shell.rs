//! Win32 panel window lifecycle, DPI positioning, and host message loop.

use anyhow::Result;

/// Runs the interactive Windows launcher message loop or `--smoke` self-check.
pub fn run(smoke: bool) -> Result<()> {
    if smoke {
        println!("lumen-win smoke ok");
        return Ok(());
    }
    if cfg!(windows) {
        anyhow::bail!("lumen-win desktop shell not yet implemented");
    } else {
        anyhow::bail!("lumen-win desktop shell is only supported on Windows");
    }
}
