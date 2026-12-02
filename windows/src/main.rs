//! CLI and desktop host entrypoint for `lumen-win`.

use anyhow::Result;

fn main() -> Result<()> {
    let smoke = std::env::args().skip(1).any(|arg| arg == "--smoke");
    lumen_win::shell::run(smoke)
}
