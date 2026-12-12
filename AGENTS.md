# Lumen Engineering & Anti-Over-Defense Guidelines

This repository implements **Lumen** (`v0.5+`), a cross-platform native search launcher and local file/document/multimodal index built with a shared Rust engine (`src/`), a native macOS app (`app/`, AppKit/SwiftUI), and a native Windows launcher (`windows/`).

## 6 Anti-Over-Defense Red Lines (Mandatory)

1. **Trust standard macOS APIs; never hand-roll paranoid checks.**
   - Use `NSWorkspace.shared.icon(forFile:)` for application icons instead of manually parsing `.icns`/`.png` files inside `Resources/`.
   - Allow 1-level symlinked `.app` bundles (Homebrew Cask, Setapp, Nix, JetBrains Toolbox).
   - Do not re-stat `.app` `mtime`/`ctime` before launching an application.
   - Do not hardcode-ban `⌘Space` or other shortcuts before letting Carbon registration (`RegisterEventHotKey` / `CopySymbolicHotKeys`) test whether a shortcut is actually bound by the system.
   - Respect macOS system network proxies (`URLSessionConfiguration.default` without clearing `connectionProxyDictionary`).

2. **Guard ONLY real security/privacy boundaries; zero paranoid hot-path tax.**
   - The non-negotiable boundary is: **never materialize iCloud / OneDrive / File Provider `SF_DATALESS` cloud-only files** (`IOPOL_VFS_MATERIALIZE_DATALESS_FILES_OFF` + `SF_DATALESS` checks + `O_NOFOLLOW_ANY` + no private user file leaks).
   - Outside that boundary, NEVER add per-keystroke or per-click subprocesses (`validate-hit`), per-hit full-path `openat` walks, or fail-closed empty returns on benign concurrent writes.

3. **Converge processes; never add new child processes or bypasses.**
   - Architectural direction is fewer, persistent engines (not spawning short-lived CLIs per keystroke or click). Never introduce new bypass subprocesses, cooldown timers, or redundant JSON protocols to paper over bugs.

4. **Obey task file allowlists and Non-Goals strictly.**
   - Only edit files explicitly listed in your assigned task card.
   - Do NOT add unrequested user settings, CLI flags, environment variables, or schema migrations outside your task scope.

5. **Deletion and simplification are encouraged.**
   - Removing dead defense paths, redundant subprocess spawns, duplicate queries, and brittle workarounds is preferred over wrapping them in more guards.

6. **Real regression tests only.**
   - Every bug fix must include a regression test that fails without the fix and asserts real observable behavior. Never weaken existing assertions, add arbitrary sleeps to hide races, or mock out the unit under test.

## MIT Axiomatic Design Gate (Mandatory for New Features & Architecture Changes)

Before writing code for any new feature, new setting/command, data-model change, or cross-process contract (ordinary single-file bug fixes and copy tweaks are exempt), pass this 4-question gate (Independence Axiom + Information Axiom):

1. **FR↔DP Independence (No Split-Brain / No Tangled Controls)**: Does any state, table, or UI control bind two unrelated requirements together? Never keep two competing sources of truth (migrate legacy schemas once on open instead of maintaining dual runtime paths).
2. **Zero Hot-Path Tax**: Does a low-frequency feature (e.g., window tiling, diagnostics, network shares) add synchronous IPC, disk I/O, or memory overhead to the 95% hot path (panel open, keystroke search, arrow navigation)?
3. **Minimum Information Content (Delete Before Adding)**: Can smart defaults + deleting legacy code solve the user pain without adding new settings toggles, text fields, dialogs, or child processes? Hide power-user overrides behind progressive disclosure.
4. **Kernel-Anchored Boundaries & Controlled Growth**: Are security/cloud/network boundaries anchored in real OS attributes (`SF_DATALESS`, `fstatfs` `f_fstypename`, leaf certificate DER) rather than path-string guesses? Keep new subsystem orchestration cohesive in its own module rather than expanding God objects like `app/LumenApp.swift`.

## Cross-Platform Parity & Live GUI Verification

- **Feature & UX parity**: Keep user-facing features and interactive polish aligned across macOS (`app/`) and Windows (`windows/`); never silently ship a degraded Windows fallback or omit core parity items without explicit user approval.
- **Single owner for interactive flows**: Keep tightly coupled GUI interaction flows (global hotkeys, window focus/input reset, QuickLook/PDF preview, clipboard preview, settings/indexing responsiveness) under a single platform owner rather than splitting across disconnected workers.
- **Live OS check vs. compile green**: Strictly distinguish **compile / Rust unit-test green** from **live OS interactive verification**. Never report Windows GUI interactions as verified based solely on cross-compilation, CI, or Rust unit tests. Before cutting an RC/release, run live target-OS interactive checks (macOS desktop + Windows desktop/RDP, covering no stray console window, hotkey wake/recording, QuickLook/PDF preview, clipboard preview, and indexing responsiveness) or explicitly list unverified GUI items as pending live testing.

## Verification Gates

Run all relevant checks before reporting `worker_done`:

### macOS (`src/` + `app/`)

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
scripts/build-app.sh                # pure release build (without smoke tests)
LUMEN_SMOKE=1 scripts/build-app.sh  # build with smoke tests enabled
python3 scripts/smoke-app.py
python3 scripts/smoke-launcher.py
python3 scripts/smoke-relaunch.py target/Lumen.app
python3 scripts/smoke-translation.py
```

### Windows (`windows/`)

```sh
cargo fmt --manifest-path windows/Cargo.toml --check
cargo clippy --manifest-path windows/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path windows/Cargo.toml --locked
```

- On Windows, verify packaging with `scripts/build-win-installer.ps1` and perform live desktop/RDP GUI interaction checks before releasing.
- Keep all existing comments/docstrings unrelated to your changes intact.
- Never `git push` or touch unrelated branches (`lumen/*`).

### Release Readiness & Publishing Gate (`docs/RELEASING.md`)

Before cutting any RC or GA release (NEVER auto-tag or auto-publish without explicit user confirmation):

```sh
python3 -B scripts/check-release-readiness.py --version <X.Y.Z>
```

- Follow every step in `docs/RELEASING.md` (8-manifest version/build parity, `CHANGELOG.md`, dual-platform gates, and for GA: `README.md`/`README.en.md`, `site/`, `wiki/*.md`, and user sign-off).
- After a GA tag publishes, sync the live GitHub Wiki (`sh scripts/sync-wiki.sh --push`), sync `packaging/homebrew/Casks/lumen.rb` with the real `SHA256SUMS.txt` hashes (WinGet stays paused until a verified non-`Lumen.Lumen` PackageIdentifier is adopted), and confirm green with `python3 -B scripts/check-release-readiness.py --version <X.Y.Z> --post-release`.
