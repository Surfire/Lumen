# Contributing to Lumen

Thank you for your interest in **Lumen**! Questions, workflow tips, and early design ideas are always welcome in [GitHub Discussions](https://github.com/Surfire/Lumen/discussions).

## Prerequisites

### macOS Development
- **Hardware & OS**: Apple Silicon Mac (`arm64`), **macOS 14 Sonoma** or newer
- **Toolchain**:
  - Xcode Command Line Tools (`xcode-select --install`) for `swiftc`, `plutil`, `codesign`, `hdiutil`, `sips`, `iconutil`
  - Rust stable toolchain with `rustfmt` and `clippy`
  - Python 3 (smoke scripts, i18n, and release readiness checks)
  - Node.js 20+ (Windows UI syntax & `node --test` behavior tests)
  - Ruby (Homebrew Cask syntax validation via `ruby -c`)

### Windows Development
- **OS**: Windows 10 / 11 (`x64`) with Microsoft Edge WebView2 Runtime
- **Toolchain**:
  - Rust stable MSVC toolchain with `rustfmt` and `clippy`
  - Visual Studio Build Tools (C++ / Windows SDK)
  - Node.js 20+ (`node --test windows/ui/tests/*.test.mjs`)
  - Inno Setup 6.5+ (only when packaging `scripts/build-win-installer.ps1`)

### Linux shared core (Phase 0)

The Linux CI job runs the root Rust workspace, including the search/indexing core, CLI and shared crates, on `x86_64-unknown-linux-gnu`. Use stable Rust with Clippy, a C toolchain, Git and Python 3. Run as an ordinary user. Containers need an init process for the child-process cleanup tests.

```sh
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
```

Desktop UI, filesystem watcher integration, hotkeys, local model runtime distribution and Linux packaging remain tracked in [#97](https://github.com/Surfire/Lumen/issues/97).

## Building & Running Locally

### macOS
```sh
# 1. Standard release-mode local app bundle (reads app/*.swift from scripts/swift-sources.txt)
scripts/build-app.sh
open target/Lumen.app

# 2. Optional: persistent local signing certificate (preserves Accessibility permissions across rebuilds)
LUMEN_SIGN_IDENTITY="Lumen Local Code Signing" scripts/build-app.sh
python3 -B scripts/install-app.py install target/Lumen.app
open -a "$HOME/Applications/Lumen.app"
```

### Windows
```powershell
cargo test --manifest-path windows/Cargo.toml --locked
cargo run --manifest-path windows/Cargo.toml --release
```

## Verification Gates

Run all relevant checks before opening a pull request (aligned with `.github/workflows/ci.yml`):

### Shared Core & macOS (`crates/` + `src/` + `app/`)

```sh
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
for f in scripts/*.sh; do sh -n "$f"; done
python3 -B -m py_compile scripts/*.py
python3 -B scripts/check-i18n.py
ruby -c packaging/homebrew/Casks/lumen.rb
scripts/build-app.sh
LUMEN_SMOKE=1 scripts/build-app.sh
sh scripts/run-swift-properties.sh
python3 -B scripts/smoke-app.py
python3 -B scripts/smoke-launcher.py
python3 -B scripts/smoke-relaunch.py target/Lumen.app
python3 -B scripts/smoke-translation.py
python3 -B scripts/smoke-updater.py
python3 -B scripts/smoke-install-app.py
```

### Windows (`windows/`)

```sh
cargo fmt --manifest-path windows/Cargo.toml --check
cargo clippy --manifest-path windows/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path windows/Cargo.toml --locked
node --test windows/ui/tests/*.test.mjs
```

## Engineering & Privacy Rules

- **Keep PRs focused**: One clear fix or feature per PR; include real regression tests that fail without the fix and assert observable behavior rather than mocking out the unit under test.
- **Respect hard system boundaries**:
  - Never passively materialize online-only cloud placeholders: macOS `SF_DATALESS` (`IOPOL_VFS_MATERIALIZE_DATALESS_FILES_OFF` + `O_NOFOLLOW_ANY`) and Windows `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` / `RECALL_ON_OPEN` / `OFFLINE` (`symlink_metadata` reparse checks).
  - Keep the search and wake hot paths free of per-keystroke subprocess spawns, blocking cold SQLite queries, or synchronous network calls.
  - Preserve password-field hard-abort, default-off clipboard history, hashed local frecency, and quick-answer first-write approval guards.
- **Keep Swift manifest synchronized**: When adding or removing a Swift module in `app/`, update `scripts/swift-sources.txt` so both `scripts/build-app.sh` and `scripts/run-swift-properties.sh` compile the exact same production list.
- **Keep personal data out of commits**: Never commit personal paths, local SQLite indexes, cloud folder listings, private screenshots, credentials, signing certificates, or build caches (see [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md)).
- **Attribution & third-party code**: Do not copy code, icons, or proprietary assets from third-party launchers; follow [THIRD_PARTY.md](THIRD_PARTY.md) and [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md).

## Pull Request & Security Policy

- All changes to `main` must go through a Pull Request, pass required CI checks (`verify` and `verify-windows`), and distinguish automated CI results from target-OS live desktop verification (see [`.github/CODEOWNERS`](.github/CODEOWNERS) and [AGENTS.md](AGENTS.md)).
- Please report security or privacy vulnerabilities privately as described in [SECURITY.md](SECURITY.md) rather than opening a public issue.

## License & Branding

By contributing to Lumen, you agree that your contributions will be licensed under the [MIT License](LICENSE). The Lumen name and official origami deer logo are reserved trademarks of Surfire. The MIT License grants no trademark rights. Forks must not imply official origin or endorsement.
