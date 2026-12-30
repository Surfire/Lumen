#!/bin/sh
# Build (or reuse cached) shared SwiftCore static library & swiftmodule for both -O and -Onone builds.
set -eu
cd "$(dirname "$0")/.."

if [ "$#" -lt 2 ]; then
    echo "Usage: $0 <arm64|x86_64> <swift_opt> [extra_swift_flags...]" >&2
    exit 2
fi

ARCH="$1"
SWIFT_OPT="$2"
shift 2

case "$ARCH" in
    arm64|x86_64) ;;
    *)
        echo "Unsupported arch '$ARCH' (expected arm64 or x86_64)" >&2
        exit 2
        ;;
esac

OPT_KEY="$(printf '%s' "$SWIFT_OPT" | tr -cd 'A-Za-z0-9_')"
[ -n "$OPT_KEY" ] || OPT_KEY="default"

CORE_DIR="$PWD/target/SwiftCore/$ARCH/$OPT_KEY"
MODULE_CACHE="$PWD/target/SwiftModuleCache/$ARCH"
mkdir -p "$CORE_DIR" "$MODULE_CACHE"

SHARED_SWIFT_SOURCES="$(grep -Ev '^[[:space:]]*(#|$)' scripts/swift-sources.txt)"
NCPU="$(sysctl -n hw.ncpu)"

FINGERPRINT="$({
    xcrun swiftc --version 2>&1
    xcrun --show-sdk-path
    printf 'ARCH=%s\nSWIFT_OPT=%s\n' "$ARCH" "$SWIFT_OPT"
    if [ "$#" -gt 0 ]; then
        for flag in "$@"; do
            printf 'FLAG=%s\n' "$flag"
        done
    fi
    # shellcheck disable=SC2086
    /usr/bin/shasum -a 256 scripts/build-swift-core.sh scripts/swift-sources.txt include/lumen_core.h include/module.modulemap $SHARED_SWIFT_SOURCES
} | /usr/bin/shasum -a 256 | awk '{print $1}')"

STAMP="$CORE_DIR/fingerprint.sha256"
LIB_FILE="$CORE_DIR/libLumenCore.a"
MOD_FILE="$CORE_DIR/LumenCore.swiftmodule"

if [ -f "$STAMP" ] && [ -f "$LIB_FILE" ] && [ -f "$MOD_FILE" ] && [ "$(cat "$STAMP")" = "$FINGERPRINT" ]; then
    echo "Reusing cached LumenCore ($ARCH, $SWIFT_OPT)" >&2
    printf '%s\n' "$CORE_DIR"
    exit 0
fi

rm -f "$STAMP" "$LIB_FILE" "$MOD_FILE" \
    "$CORE_DIR/LumenCore.swiftdoc" "$CORE_DIR/LumenCore.abi.json" "$CORE_DIR/LumenCore.swiftsourceinfo"

echo "Building LumenCore static library ($ARCH, $SWIFT_OPT)..." >&2
# shellcheck disable=SC2086
if [ "$#" -gt 0 ]; then
    xcrun swiftc "$SWIFT_OPT" -enable-testing -j "$NCPU" -swift-version 5 \
        -target "${ARCH}-apple-macosx14.0" \
        -module-cache-path "$MODULE_CACHE" \
        -module-name LumenCore -parse-as-library \
        -emit-library -static -emit-module \
        -emit-module-path "$MOD_FILE" \
        -I include -import-underlying-module \
        "$@" \
        $SHARED_SWIFT_SOURCES \
        -o "$LIB_FILE" >&2
else
    xcrun swiftc "$SWIFT_OPT" -enable-testing -j "$NCPU" -swift-version 5 \
        -target "${ARCH}-apple-macosx14.0" \
        -module-cache-path "$MODULE_CACHE" \
        -module-name LumenCore -parse-as-library \
        -emit-library -static -emit-module \
        -emit-module-path "$MOD_FILE" \
        -I include -import-underlying-module \
        $SHARED_SWIFT_SOURCES \
        -o "$LIB_FILE" >&2
fi

printf '%s\n' "$FINGERPRINT" > "$STAMP"
printf '%s\n' "$CORE_DIR"
