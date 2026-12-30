#!/bin/sh
# Local-first macOS CI verification & GitHub Commit Status attestation.
#
# Runs the full macOS verification suite equivalent to cloud CI `verify`
# on Apple Silicon macOS. With --attest, posts a `lumen/local-macos-verified`
# GitHub Commit Status bound to `HEAD^{tree}` so PR CI can safely skip the
# cloud macOS runner queue when the PR checkout tree matches.
set -eu

ATTEST=0
PUSH=0
PROFILE="ci-fast"

usage() {
    cat <<'EOF'
Usage: scripts/local-verify-macos.sh [--attest] [--push] [--release]

Options:
  --attest   After 100% pass, post GitHub Commit Status `lumen/local-macos-verified`
             bound to `HEAD^{tree}` (requires clean git tree & pushed HEAD commit).
  --push     After 100% pass (and before --attest), push current non-main branch to origin.
  --release  Use Cargo `release` profile instead of `ci-fast` for app/property builds.
  -h, --help Show this help message.
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --attest)
            ATTEST=1
            ;;
        --push)
            PUSH=1
            ;;
        --release)
            PROFILE="release"
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "error: unknown argument '$1'" >&2
            usage >&2
            exit 2
            ;;
    esac
    shift
done

if [ "$(uname -s)" != "Darwin" ]; then
    echo "error: scripts/local-verify-macos.sh requires macOS (Darwin), got '$(uname -s)'" >&2
    exit 1
fi

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
export PYTHONDONTWRITEBYTECODE=1

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    echo "error: must be run inside a Git repository worktree" >&2
    exit 1
fi

check_clean_tree() {
    dirty="$(git status --porcelain)"
    if [ -n "$dirty" ]; then
        echo "error: working tree must be 100% clean for --attest; commit or stash changes first:" >&2
        printf '%s\n' "$dirty" >&2
        exit 1
    fi
}

check_push_branch() {
    branch="$(git symbolic-ref --quiet --short HEAD || true)"
    if [ -z "$branch" ]; then
        echo "error: --push requires a named branch (detached HEAD is not allowed)" >&2
        exit 1
    fi
    if [ "$branch" = "main" ]; then
        echo "error: --push refuses to push directly to 'main'" >&2
        exit 1
    fi
    printf '%s\n' "$branch"
}

resolve_repo() {
    if [ -n "${LUMEN_GITHUB_REPO:-}" ]; then
        printf '%s\n' "$LUMEN_GITHUB_REPO"
        return 0
    fi
    origin_url="$(git remote get-url origin 2>/dev/null || true)"
    repo="$(printf '%s\n' "$origin_url" | sed -E 's#^https?://[^/]+/##; s#^ssh://[^/]+/##; s#^git@[^:]+:##; s#\.git$##; s#/*$##')"
    case "$repo" in
        */*)
            printf '%s\n' "$repo"
            return 0
            ;;
    esac
    if command -v gh >/dev/null 2>&1; then
        gh repo view --json nameWithOwner -q .nameWithOwner 2>/dev/null || true
        return 0
    fi
    return 1
}

if [ "$ATTEST" = "1" ]; then
    check_clean_tree
    if ! command -v gh >/dev/null 2>&1; then
        echo "error: --attest requires GitHub CLI ('gh') in PATH" >&2
        exit 1
    fi
    if ! gh auth status >/dev/null 2>&1; then
        echo "error: --attest requires an authenticated 'gh' session (run 'gh auth login')" >&2
        exit 1
    fi
    REPO="$(resolve_repo || true)"
    case "$REPO" in
        */*) ;;
        *)
            echo "error: could not determine GitHub owner/repo from git remote 'origin'" >&2
            exit 1
            ;;
    esac
fi

BRANCH=""
if [ "$PUSH" = "1" ]; then
    BRANCH="$(check_push_branch)"
fi

START_HEAD_SHA="$(git rev-parse HEAD)"
START_TS="$(date +%s)"

run_step() {
    step_label="$1"
    shift
    echo "==> ${step_label}"
    "$@"
}

run_step "cargo fmt --all --check" cargo fmt --all --check
run_step "cargo clippy --workspace --locked --all-targets -- -D warnings" \
    cargo clippy --workspace --locked --all-targets -- -D warnings

if command -v cargo-nextest >/dev/null 2>&1; then
    run_step "cargo nextest run --workspace --locked --no-fail-fast" \
        cargo nextest run --workspace --locked --no-fail-fast
    run_step "cargo test --workspace --locked --doc" \
        cargo test --workspace --locked --doc
else
    echo "note: cargo-nextest not found; falling back to 'cargo test --workspace --locked'" >&2
    run_step "cargo test --workspace --locked" \
        cargo test --workspace --locked
fi

run_step "scripts/build-app.sh (arm64, profile=${PROFILE}, swift=-Onone)" \
    env LUMEN_ARCH=arm64 LUMEN_CARGO_PROFILE="$PROFILE" LUMEN_SWIFT_OPT=-Onone scripts/build-app.sh
run_step "verify bundled gemma-assets.json" \
    test -f target/Lumen.app/Contents/Resources/gemma-assets.json
run_step "python3 -B scripts/smoke-app.py" \
    python3 -B scripts/smoke-app.py
run_step "scripts/run-swift-properties.sh (arm64, profile=${PROFILE}, swift=-Onone)" \
    env LUMEN_ARCH=arm64 LUMEN_CARGO_PROFILE="$PROFILE" LUMEN_SWIFT_OPT=-Onone sh scripts/run-swift-properties.sh
run_step "scripts/check-release-readiness.py --self-test" \
    python3 -B scripts/check-release-readiness.py --self-test
run_step "scripts/check-release-readiness.py" \
    python3 -B scripts/check-release-readiness.py
run_step "scripts/check-i18n.py" \
    python3 -B scripts/check-i18n.py

END_TS="$(date +%s)"
ELAPSED=$((END_TS - START_TS))
HEAD_SHA="$(git rev-parse HEAD)"
TREE_SHA="$(git rev-parse 'HEAD^{tree}')"

if [ "$ATTEST" = "1" ]; then
    if [ "$HEAD_SHA" != "$START_HEAD_SHA" ]; then
        echo "error: HEAD changed during verification (${START_HEAD_SHA} -> ${HEAD_SHA}); refusing to attest" >&2
        exit 1
    fi
    check_clean_tree
fi

if [ "$PUSH" = "1" ]; then
    BRANCH="$(check_push_branch)"
    echo "==> git push -u origin HEAD:refs/heads/${BRANCH}"
    git push -u origin "HEAD:refs/heads/${BRANCH}"
fi

if [ "$ATTEST" = "1" ]; then
    echo "==> confirming commit ${HEAD_SHA} exists on GitHub (${REPO})"
    if ! gh api "repos/${REPO}/commits/${HEAD_SHA}" >/dev/null 2>&1; then
        echo "error: commit ${HEAD_SHA} does not exist on GitHub (${REPO}); push first or pass --push" >&2
        exit 1
    fi

    ARCH="$(uname -m)"
    MACOS_VER="$(sw_vers -productVersion)"
    DESC="tree=${TREE_SHA} arch=${ARCH} macOS=${MACOS_VER} ${ELAPSED}s"
    if [ "${#DESC}" -gt 140 ]; then
        echo "error: commit status description exceeds 140 characters (${#DESC}): ${DESC}" >&2
        exit 1
    fi

    echo "==> posting GitHub Commit Status lumen/local-macos-verified"
    gh api -X POST "repos/${REPO}/statuses/${HEAD_SHA}" \
        -f state=success \
        -f context=lumen/local-macos-verified \
        -f "description=${DESC}" >/dev/null

    echo "Attested ${REPO}@${HEAD_SHA}: lumen/local-macos-verified (${DESC})"
else
    echo "Local macOS verification passed in ${ELAPSED}s (HEAD=${HEAD_SHA}, tree=${TREE_SHA})."
fi
