## Summary

<!-- Briefly describe what this PR changes, why, and which module owns the state/policy. -->

Closes #

## Type of Change

- [ ] Bug fix (non-breaking change that fixes an issue)
- [ ] New feature (non-breaking change that adds functionality)
- [ ] Performance improvement (include controlled A/B p50/p95 benchmark data)
- [ ] Documentation / tooling / CI improvement
- [ ] Breaking change

## Verification (Record Tiers Separately)

### 1. Automated CI / Unit / Behavior Gates
- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --workspace --locked --all-targets -- -D warnings`
- [ ] `cargo test --workspace --locked`
- [ ] macOS app build (`scripts/build-app.sh`), `scripts/smoke-app.py`, and `sh scripts/run-swift-properties.sh` (if touching `app/`, `src/`, or `scripts/`)
- [ ] Windows `fmt` / `clippy` / `test` (`--manifest-path windows/Cargo.toml`) and `node --test windows/ui/tests/*.test.mjs` (if touching `windows/` or shared `src/`)
- [ ] `python3 -B scripts/check-i18n.py` (if touching UI strings, locales, or installer)
- [ ] Added or updated regression test(s) covering real observable behavior

### 2. Target-OS Live Verification (Never Conflate With CI)
- [ ] macOS live desktop check (hotkey wake, IME, preview, settings, upgrade)
- [ ] Windows 11 live desktop/RDP check (native `#[cfg(windows)]` build / GUI interaction / real install)
- [ ] **Pending / Not live-verified in this PR**: <!-- Explicitly list any interactive GUI / upgrade / cloud-drive checks deferred to RC testing, or write "None" -->

## Privacy & Architecture Checklist

- [ ] Does not passively materialize online-only cloud placeholders (macOS `SF_DATALESS` / Windows `FILE_ATTRIBUTE_RECALL_*` / `OFFLINE`)
- [ ] Does not add per-keystroke subprocess spawns, blocking SQLite queries, or synchronous network calls on the search/wake hot path
- [ ] Preserves single source of truth (no split-brain policy or duplicated fusion logic across Rust/Swift/JS)
- [ ] Contains no personal paths, local indexes, private screenshots, credentials, or signing artifacts
- [ ] I agree that my contribution is licensed under the [MIT License](../LICENSE)
