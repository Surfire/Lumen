# Contributing to Lumen

Thank you for your interest in **Lumen**! Questions, workflow tips, and early design ideas are always welcome in [GitHub Discussions](https://github.com/Surfire/Lumen/discussions).

## Prerequisites

- **Hardware & OS**: Apple Silicon Mac (`arm64`), **macOS 14 Sonoma** or newer
- **Toolchain**:
  - Xcode Command Line Tools (`xcode-select --install`) for `swiftc`, `plutil`, `codesign`, `hdiutil`, `sips`, `iconutil`
  - Rust stable toolchain with `rustfmt` and `clippy`
  - Python 3 (smoke scripts & syntax checks)
  - Ruby (Cask syntax validation via `ruby -c`)

## Building & Running Locally

```sh
# 1. Standard release-mode local app bundle
scripts/build-app.sh
open target/Lumen.app

# 2. Optional: persistent local signing certificate (preserves Accessibility permissions across rebuilds)
LUMEN_SIGN_IDENTITY="Lumen Local Code Signing" scripts/build-app.sh
python3 scripts/install-app.py install target/Lumen.app
open -a "$HOME/Applications/Lumen.app"
```

## Verification Gates

Run all relevant checks before opening a pull request:

### macOS (`src/` + `app/`)

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
sh -n scripts/build-app.sh scripts/package-release.sh
python3 -B -m py_compile scripts/*.py
ruby -c packaging/homebrew/Casks/lumen.rb
scripts/build-app.sh
LUMEN_SMOKE=1 scripts/build-app.sh
python3 scripts/smoke-app.py
python3 scripts/smoke-launcher.py
python3 scripts/smoke-relaunch.py target/Lumen.app
python3 scripts/smoke-translation.py
python3 scripts/smoke-updater.py
python3 scripts/smoke-install-app.py
```

### Windows (`windows/`)

```sh
cargo fmt --manifest-path windows/Cargo.toml --check
cargo clippy --manifest-path windows/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path windows/Cargo.toml --locked
```

## Engineering & Privacy Rules

- **Keep PRs focused**: One clear fix or feature per PR; include real regression tests that fail without the fix and assert observable behavior rather than mocking out the unit under test.
- **Respect hard system boundaries**:
  - Never materialize iCloud / OneDrive / File Provider `SF_DATALESS` cloud placeholders (`IOPOL_VFS_MATERIALIZE_DATALESS_FILES_OFF` + `O_NOFOLLOW_ANY`).
  - Keep the search hot path (panel summon, keystroke lookup, arrow navigation) free of per-keystroke subprocess spawns or synchronous network calls.
  - Preserve password-field hard-abort and 60s clipboard freshness restraints.
- **Keep personal data out of commits**: Never commit personal paths, local SQLite indexes, cloud folder listings, private screenshots, credentials, signing certificates, or build caches (see [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md)).
- **Attribution & third-party code**: Do not copy code, icons, or proprietary assets from third-party launchers; follow [THIRD_PARTY.md](THIRD_PARTY.md) and [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md).

## Pull Request & Security Policy

- All changes to `main` must go through a Pull Request, pass required CI checks (`verify` and `verify-windows`), and receive maintainer approval (see [`.github/CODEOWNERS`](.github/CODEOWNERS)).
- Please report security or privacy vulnerabilities privately as described in [SECURITY.md](SECURITY.md) rather than opening a public issue.

## License & Branding

By contributing to Lumen, you agree that your contributions will be licensed under the [MIT License](LICENSE). The **Lumen** name and official icon/logo assets remain reserved for official releases from `Surfire/Lumen`.
