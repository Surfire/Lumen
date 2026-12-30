# Lumen Engineering & Anti-Over-Defense Guidelines

This repository implements **Lumen** (`v0.11+`), a cross-platform native search launcher, local file/document/multimodal index, and Personal Agent built with shared pure-Rust domain crates (`crates/lumen-{domain,net,preview}/`), a shared Rust indexing/search/agent core (`src/`), a native macOS app (`app/`, AppKit/SwiftUI), and a native Windows launcher (`windows/`, Win32 + WebView2).

## 6 Anti-Over-Defense Red Lines (Mandatory)

1. **Trust standard OS APIs; never hand-roll paranoid checks.**
   - macOS: use `NSWorkspace.shared.icon(forFile:)` for application icons instead of manually parsing `.icns`/`.png` files inside `Resources/`; allow 1-level symlinked `.app` bundles (Homebrew Cask, Setapp, Nix, JetBrains Toolbox); do not re-stat `.app` `mtime`/`ctime` before launching; do not hardcode-ban `⌘Space` before letting Carbon registration (`RegisterEventHotKey` / `CopySymbolicHotKeys`) test live conflicts; respect system proxies (`URLSessionConfiguration.default`).
   - Windows: use Win32 `RegisterHotKey` / standalone `Win` hook for real conflict detection, standard WinHTTP proxy resolution, and `ShellExecuteExW` / `SHOpenFolderAndSelectItems` for launches.

2. **Guard ONLY real security/privacy boundaries; zero paranoid hot-path tax.**
   - **Unified cloud-placeholder boundary (non-negotiable)**:
     - **macOS**: `SF_DATALESS` + `IOPOL_VFS_MATERIALIZE_DATALESS_FILES_OFF` + `O_NOFOLLOW_ANY`.
     - **Windows**: `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` (`0x0040_0000`) / `FILE_ATTRIBUTE_RECALL_ON_OPEN` (`0x0004_0000`) / `FILE_ATTRIBUTE_OFFLINE` (`0x0000_1000`) + `symlink_metadata` reparse-point check (`FILE_ATTRIBUTE_REPARSE_POINT`).
     - **Passive vs. explicit fetch**: indexing, search, ranking, thumbnails, and passive auto-preview MUST NEVER trigger implicit cloud downloads. Only explicit user-confirmed fetch/open actions may request cloud materialization (with visible progress and cancel).
   - Outside that boundary (and password-field / private-data / loopback-isolation guards), NEVER add per-keystroke or per-click subprocesses (`validate-hit`), per-hit full-path `openat` walks, or fail-closed empty returns on benign concurrent writes.

3. **Converge processes & single sources of truth; never add redundant bypasses.**
   - Architectural direction is shared pure-Rust domain logic (`crates/lumen-domain`, `src/`) and fewer persistent engines—not duplicating query fusion, ranking, or policy rules across Rust, Swift, and JS, and never papering over bugs with short-lived child processes or cooldown timers.

4. **Task scope & boundary discipline.**
   - **When an explicit task card / file allowlist is assigned**: edit ONLY the listed files and obey Non-Goals strictly.
   - **When no task card exists (direct issue/PR work)**: keep changes strictly scoped to the module boundary needed for the user's request; do NOT introduce unrequested user settings, CLI flags, environment variables, or schema migrations.

5. **Deletion and simplification are encouraged.**
   - Removing dead defense paths, redundant subprocess spawns, duplicate business logic, and brittle workarounds is preferred over wrapping them in more guards.

6. **Real regression tests only.**
   - Every bug fix must include a regression test that fails without the fix and asserts real observable behavior. Never weaken existing assertions, add arbitrary sleeps to hide races, or mock out the unit under test.

## Architecture Gate (4 Questions Before Non-Trivial Changes)

Before implementing any new feature, new setting/command, data-model change, or cross-module contract (ordinary single-file bug fixes and copy tweaks are exempt), answer these 4 questions:

1. **State ownership**: Which single module owns this state and policy decision? Never maintain split-brain copies across Rust, Swift, and JS (migrate legacy schemas once on open instead of keeping dual runtime paths).
2. **Foreground hot-path cost**: Does this add synchronous IPC, disk/SQLite I/O, or large allocations to the 95% hot path (hotkey wake, keystroke search, arrow navigation)? If so, move it off the hot path or cache it in O(1).
3. **Deletable path before adding**: Can smart defaults + deleting legacy/duplicate code solve the user pain without adding new settings toggles, dialogs, or child processes? Hide power-user overrides behind progressive disclosure.
4. **OS-anchored boundary**: Are cloud, symlink, permission, and network boundaries anchored in real OS attributes (`SF_DATALESS`, `FILE_ATTRIBUTE_RECALL_*`, `fstatfs`, leaf certificate DER, loopback addresses) rather than path-string heuristics?

## Cross-Platform Parity & 3-Tier Verification Discipline

- **Feature & UX parity**: Keep user-facing features and interactive polish aligned across macOS (`app/`) and Windows (`windows/`); never silently ship a degraded Windows fallback or omit core parity items without explicit user approval.
- **Single owner for interactive flows**: Keep tightly coupled GUI interaction flows (global hotkeys, window focus/input reset, IME composition, QuickLook/PDF preview, clipboard preview, settings/indexing responsiveness) under a single platform owner rather than splitting across disconnected workers.
- **Record 3 verification tiers separately (never conflate CI with live desktop checks)**:
  1. **Compile & Static Gates**: `fmt`, `clippy -D warnings`, JS/Python/Ruby syntax checks, manifest parity (`scripts/swift-sources.txt`).
  2. **Automated Behavior & Controlled Benchmarks**: Rust workspace & Windows tests, Swift property suite (`scripts/run-swift-properties.sh`), Windows UI behavior tests (`node --test windows/ui/tests/*.test.mjs`), i18n check, and controlled `-O`/`--release` A/B benchmarks.
  3. **Target-OS Live Verification**: Real macOS desktop + real Windows 11 desktop/RDP interactive checks (no stray console window, hotkey wake/recording, IME composition, QuickLook/PDF preview, clipboard privacy, indexing convergence, and real upgrade/install). Explicitly list any unverified live-GUI items as pending.

## Verification Gates

Run all relevant checks before reporting `worker_done` or opening a PR.

### Local Git Hooks (Optional)

After setting up the tools below, run `scripts/install-hooks.sh` to enable the tracked pre-commit checks. This sets the clone's `core.hooksPath` to `.githooks` across linked worktrees. The installer preserves existing hook configurations. The hook checks staged changes and runs Windows Clippy only on Windows.

### macOS Local-First CI Verification

On Apple Silicon macOS, run the local-first verifier when pushing or opening PRs so cloud macOS runner queueing is skipped automatically while `verify-linux`, `verify-windows`, and `verify-macos-intel` remain intact:

```sh
scripts/local-verify-macos.sh --attest         # verify clean HEAD and post tree-bound GitHub Commit Status
scripts/local-verify-macos.sh --attest --push  # verify, push current non-main branch, then attest
scripts/local-verify-macos.sh --release        # run with Cargo release profile instead of ci-fast
```

- `--attest` requires macOS, a 100% clean working tree, and a pushed non-`main` commit; it posts `lumen/local-macos-verified` bound to `HEAD^{tree}`.
- PR CI skips cloud `verify` ONLY when the newest `lumen/local-macos-verified` status is `success`, created by the repo owner (`type == User`), and matches the PR checkout's `HEAD^{tree}` (stale bases after new `main` commits automatically fail-closed to cloud macOS).
- Add the `force-cloud-macos` PR label to force cloud macOS verification at any time. Pushes to `main` never skip cloud macOS so release caches stay warm.

### Shared Core & macOS (`crates/` + `src/` + `app/`)

```sh
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
scripts/build-app.sh                # pure release build (uses scripts/swift-sources.txt)
LUMEN_SMOKE=1 scripts/build-app.sh  # build with smoke harness enabled
sh scripts/run-swift-properties.sh  # canonical Swift property suite
python3 -B scripts/smoke-app.py
python3 -B scripts/smoke-launcher.py
python3 -B scripts/smoke-relaunch.py target/Lumen.app
python3 -B scripts/smoke-translation.py
python3 -B scripts/check-i18n.py
```

### Windows (`windows/`)

```sh
cargo fmt --manifest-path windows/Cargo.toml --check
cargo clippy --manifest-path windows/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path windows/Cargo.toml --locked
node --test windows/ui/tests/*.test.mjs
```

### Scripts, Benchmarks & Preflight (`scripts/` + `benchmarks/launcher-bench/`)

Use a Python 3.10+ test environment with `numpy>=1.26,<3` and `PyYAML>=6,<7` as in CI.

```sh
for f in .githooks/pre-commit scripts/*.sh; do sh -n "$f"; done
python3 -B -m py_compile scripts/*.py
python3 -B -m unittest discover -s scripts -p 'test_*.py' -v
python3 -B -m unittest discover -s benchmarks/launcher-bench/tests -t benchmarks/launcher-bench -p 'test_*.py' -v
python3 -B scripts/check-release-readiness.py --self-test
python3 -B scripts/check-release-readiness.py
```

- On Windows, verify packaging with `scripts/build-win-installer.ps1` and perform live desktop/RDP GUI interaction checks before releasing.
- Keep all existing comments/docstrings unrelated to your changes intact.
- Never `git push` or touch unrelated branches (`lumen/*`).

### Release Readiness & Publishing Gate (`docs/RELEASING.md`)

Before cutting any RC or GA release (NEVER auto-tag or auto-publish without explicit user confirmation):

```sh
python3 -B -m unittest scripts/test_release_publish_gate.py -v  # workflow permissions & publish gate checks
python3 -B scripts/check-release-readiness.py --self-test
python3 -B scripts/check-release-readiness.py --version <X.Y.Z>
```

- Follow every step in `docs/RELEASING.md` (8-manifest version/build parity, `CHANGELOG.md`, dual-platform gates, and for GA: `README.md`/`README.en.md`, `site/`, `wiki/*.md`, and user sign-off).
- After a release publishes, verify cryptographic ECDSA P-256 `.sig` assets, live `update-feed`, Homebrew Cask sync (GA), and GitHub Wiki sync (GA, `sh scripts/sync-wiki.sh --push`) with `python3 -B scripts/check-release-readiness.py --version <X.Y.Z> --post-release`. WinGet remains paused until a verified non-colliding `PackageIdentifier` is adopted.
