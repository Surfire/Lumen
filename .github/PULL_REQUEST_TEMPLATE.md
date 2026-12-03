## Summary

<!-- Briefly describe what this PR changes and why. -->

Closes #

## Type of Change

- [ ] Bug fix (non-breaking change that fixes an issue)
- [ ] New feature (non-breaking change that adds functionality)
- [ ] Documentation / tooling / CI improvement
- [ ] Breaking change

## Verification

Run the checks relevant to your change before requesting review (see [CONTRIBUTING.md](../CONTRIBUTING.md)):

- [ ] `cargo fmt --check`
- [ ] `cargo clippy --locked --all-targets -- -D warnings`
- [ ] `cargo test --locked`
- [ ] macOS app build & smoke tests (if touching `app/`, `src/`, or `scripts/`)
- [ ] Windows formatting, clippy, and tests (`--manifest-path windows/Cargo.toml`, if touching `windows/` or shared `src/`)
- [ ] Added or updated regression test(s) covering real observable behavior

## Privacy & Architecture Checklist

- [ ] Does not materialize online-only cloud files (`SF_DATALESS` / cloud placeholders)
- [ ] Does not add per-keystroke subprocess spawns or synchronous network calls on the search hot path
- [ ] Contains no personal paths, local indexes, private screenshots, credentials, or signing artifacts
- [ ] I agree that my contribution is licensed under the [MIT License](../LICENSE)
