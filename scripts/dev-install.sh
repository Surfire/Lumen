#!/bin/sh
# Fast incremental macOS build, install, quarantine clear, and relaunch loop.
set -eu

PROFILE="ci-fast"
SWIFT_OPT="-Onone"
LAUNCH=1
APP_DIR="/Applications"
DRY_RUN=0
SELF_TEST=0
ARCH="${LUMEN_ARCH:-arm64}"
BUNDLE_ID="io.github.surfire.lumen"

usage() {
    cat <<'EOF'
Usage: scripts/dev-install.sh [options]

Fast local macOS real-device iteration loop: builds Lumen incrementally for arm64,
replaces /Applications/Lumen.app, clears com.apple.quarantine, and relaunches it.

Options:
  --release          Build with Cargo release profile and Swift -O (default: ci-fast / -Onone)
  --no-launch        Install Lumen.app without relaunching it
  --app-dir <path>   Destination Applications directory (default: /Applications)
  --dry-run          Print planned commands without modifying files or launching apps
  --self-test        Run offline self-test suite in a temporary directory and exit
  -h, --help         Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --release)
            PROFILE="release"
            SWIFT_OPT="-O"
            ;;
        --no-launch)
            LAUNCH=0
            ;;
        --app-dir)
            if [ "$#" -lt 2 ] || [ -z "$2" ]; then
                echo "error: --app-dir requires a non-empty path" >&2
                usage >&2
                exit 2
            fi
            APP_DIR="$2"
            shift
            ;;
        --app-dir=*)
            APP_DIR="${1#--app-dir=}"
            if [ -z "$APP_DIR" ]; then
                echo "error: --app-dir requires a non-empty path" >&2
                usage >&2
                exit 2
            fi
            ;;
        --dry-run)
            DRY_RUN=1
            ;;
        --self-test)
            SELF_TEST=1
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

run_self_test() {
    script_path="$0"
    tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/lumen-dev-install-test.XXXXXXXX")"
    trap 'rm -rf "$tmp_dir"' EXIT

    # 1. --help succeeds and documents expected flags.
    help_out="$(sh "$script_path" --help)"
    for flag in --release --no-launch --app-dir --dry-run --self-test; do
        case "$help_out" in
            *"$flag"*) ;;
            *)
                echo "self-test failed: --help missing $flag" >&2
                exit 1
                ;;
        esac
    done

    # 2. Invalid flags and empty --app-dir exit 2.
    if sh "$script_path" --unknown-flag >/dev/null 2>&1; then
        echo "self-test failed: expected --unknown-flag to fail" >&2
        exit 1
    else
        rc=$?
        if [ "$rc" -ne 2 ]; then
            echo "self-test failed: expected exit 2 for --unknown-flag, got $rc" >&2
            exit 1
        fi
    fi

    if sh "$script_path" --app-dir >/dev/null 2>&1; then
        echo "self-test failed: expected missing --app-dir value to fail" >&2
        exit 1
    else
        rc=$?
        if [ "$rc" -ne 2 ]; then
            echo "self-test failed: expected exit 2 for missing --app-dir, got $rc" >&2
            exit 1
        fi
    fi

    # 3. Default --dry-run plan uses ci-fast / -Onone / arm64 and relaunches.
    dry_default="$(LUMEN_ARCH=arm64 sh "$script_path" --dry-run)"
    for needle in \
        "LUMEN_ARCH=arm64" \
        "LUMEN_CARGO_PROFILE=ci-fast" \
        "LUMEN_SWIFT_OPT=-Onone" \
        "scripts/build-app.sh" \
        "/Applications/Lumen.app" \
        "xattr -dr com.apple.quarantine" \
        "open -a"
    do
        case "$dry_default" in
            *"$needle"*) ;;
            *)
                echo "self-test failed: default --dry-run missing '$needle'" >&2
                exit 1
                ;;
        esac
    done

    # 4. --release --no-launch --app-dir <tmp> uses release / -O and omits launch.
    dry_rel="$(LUMEN_ARCH=arm64 sh "$script_path" --dry-run --release --no-launch --app-dir "$tmp_dir/Apps")"
    for needle in \
        "LUMEN_ARCH=arm64" \
        "LUMEN_CARGO_PROFILE=release" \
        "LUMEN_SWIFT_OPT=-O" \
        "$tmp_dir/Apps/Lumen.app"
    do
        case "$dry_rel" in
            *"$needle"*) ;;
            *)
                echo "self-test failed: release --dry-run missing '$needle'" >&2
                exit 1
                ;;
        esac
    done
    case "$dry_rel" in
        *"open -a"*)
            echo "self-test failed: --no-launch should omit 'open -a'" >&2
            exit 1
            ;;
    esac

    # 5. Reject root directory as --app-dir.
    if sh "$script_path" --dry-run --app-dir / >/dev/null 2>&1; then
        echo "self-test failed: expected --app-dir / to be rejected" >&2
        exit 1
    fi

    echo "dev-install.sh self-test passed."
}

if [ "$SELF_TEST" = "1" ]; then
    run_self_test
    exit 0
fi

case "$ARCH" in
    arm64|x86_64|universal) ;;
    *)
        echo "error: unsupported LUMEN_ARCH='$ARCH' (expected arm64, x86_64, or universal)" >&2
        exit 2
        ;;
esac

# Normalize trailing slash without collapsing "/" to "".
if [ "$APP_DIR" != "/" ]; then
    APP_DIR="${APP_DIR%/}"
fi
if [ -z "$APP_DIR" ] || [ "$APP_DIR" = "/" ]; then
    echo "error: refusing unsafe --app-dir '$APP_DIR'" >&2
    exit 2
fi

DEST_APP="${APP_DIR}/Lumen.app"

if [ "$DRY_RUN" = "1" ]; then
    printf '[dry-run] LUMEN_ARCH=%s LUMEN_CARGO_PROFILE=%s LUMEN_SWIFT_OPT=%s scripts/build-app.sh\n' \
        "$ARCH" "$PROFILE" "$SWIFT_OPT"
    printf '[dry-run] quit running %s (if active)\n' "$BUNDLE_ID"
    printf '[dry-run] ditto target/Lumen.app %s (atomic swap)\n' "$DEST_APP"
    printf '[dry-run] xattr -dr com.apple.quarantine %s\n' "$DEST_APP"
    if [ "$LAUNCH" = "1" ]; then
        printf '[dry-run] open -a %s\n' "$DEST_APP"
    fi
    exit 0
fi

if [ "$(uname -s)" != "Darwin" ]; then
    echo "error: scripts/dev-install.sh requires macOS (Darwin), got '$(uname -s)'" >&2
    exit 1
fi

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

START_TS="$(date +%s)"

echo "==> Building Lumen.app (arch=${ARCH}, profile=${PROFILE}, swift=${SWIFT_OPT})"
env LUMEN_ARCH="$ARCH" LUMEN_CARGO_PROFILE="$PROFILE" LUMEN_SWIFT_OPT="$SWIFT_OPT" \
    scripts/build-app.sh

if [ ! -d "target/Lumen.app" ]; then
    echo "error: expected built bundle at target/Lumen.app" >&2
    exit 1
fi

echo "==> Stopping running Lumen (if any)"
/usr/bin/osascript -e "tell application id \"${BUNDLE_ID}\" to quit" >/dev/null 2>&1 || true
i=0
while [ "$i" -lt 15 ]; do
    if ! /usr/bin/pgrep -x Lumen >/dev/null 2>&1; then
        break
    fi
    sleep 0.2
    i=$((i + 1))
done
if /usr/bin/pgrep -x Lumen >/dev/null 2>&1; then
    /usr/bin/pkill -x Lumen >/dev/null 2>&1 || true
    sleep 0.2
fi

echo "==> Installing to ${DEST_APP}"
mkdir -p "$APP_DIR"
TMP_STAGE="${APP_DIR}/.Lumen.app.dev-install.$$"
trap 'rm -rf "$TMP_STAGE"' EXIT
rm -rf "$TMP_STAGE"
/usr/bin/ditto "target/Lumen.app" "$TMP_STAGE"
rm -rf "$DEST_APP"
mv "$TMP_STAGE" "$DEST_APP"
trap - EXIT

echo "==> Clearing quarantine attribute"
/usr/bin/xattr -dr com.apple.quarantine "$DEST_APP" 2>/dev/null || true

if [ "$LAUNCH" = "1" ]; then
    echo "==> Launching ${DEST_APP}"
    /usr/bin/open -a "$DEST_APP"
fi

END_TS="$(date +%s)"
ELAPSED=$((END_TS - START_TS))
echo "Installed ${DEST_APP} in ${ELAPSED}s (arch=${ARCH}, profile=${PROFILE}, swift=${SWIFT_OPT})."
