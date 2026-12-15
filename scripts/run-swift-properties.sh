#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

ARCH="${LUMEN_ARCH:-$(uname -m)}"
case "$ARCH" in
    arm64) RUST_TARGET="aarch64-apple-darwin" ;;
    x86_64) RUST_TARGET="x86_64-apple-darwin" ;;
    *) echo "Unsupported LUMEN_ARCH='$ARCH' (expected arm64 or x86_64)" >&2; exit 2 ;;
esac
SWIFT_TARGET="${ARCH}-apple-macosx14.0"
HOST_RUST_TARGET="$(rustc --print host-tuple)"
C_FLAGS_VAR="CFLAGS_$(printf '%s' "$RUST_TARGET" | tr '-' '_')"
C_FLAGS="$(printenv "CFLAGS_$RUST_TARGET" || printenv "$C_FLAGS_VAR" || :)"

if [ "$RUST_TARGET" = "$HOST_RUST_TARGET" ]; then
    RUST_LIB="target/release/liblumen.a"
    if [ ! -f "$RUST_LIB" ]; then
        env "CFLAGS_$RUST_TARGET=$C_FLAGS -mmacosx-version-min=14.0" "$C_FLAGS_VAR=$C_FLAGS -mmacosx-version-min=14.0" \
            cargo build --locked --release --lib
    fi
else
    RUST_LIB="target/$RUST_TARGET/release/liblumen.a"
    if [ ! -f "$RUST_LIB" ]; then
        env "CFLAGS_$RUST_TARGET=$C_FLAGS -mmacosx-version-min=14.0" "$C_FLAGS_VAR=$C_FLAGS -mmacosx-version-min=14.0" \
            cargo build --locked --release --target "$RUST_TARGET" --lib
    fi
fi

mkdir -p target
BIN="target/lumen-swift-properties-$ARCH"
SWIFT_OPT="${LUMEN_SWIFT_OPT:--O}"
SHARED_SWIFT_SOURCES="$(grep -Ev '^[[:space:]]*(#|$)' scripts/swift-sources.txt)"

# Link directly against the canonical shared app/*.swift manifest (excluding LumenApp.swift @main
# and LauncherSmoke.swift) and liblumen.a using the same flags as build-app.sh.
# shellcheck disable=SC2086
xcrun swiftc "$SWIFT_OPT" -j "$(sysctl -n hw.ncpu)" -swift-version 5 -target "$SWIFT_TARGET" \
    -module-cache-path "$PWD/target/SwiftModuleCache/$ARCH" -parse-as-library \
    -import-objc-header include/lumen_core.h "$RUST_LIB" -larchive \
    -Xlinker -dead_strip -Xlinker -dead_strip_dylibs \
    -framework DiskArbitration -framework IOKit -framework WebKit -framework Contacts -framework EventKit \
    $SHARED_SWIFT_SOURCES \
    scripts/test-swift-properties.swift \
    -o "$BIN"

exec "$BIN" "$@"
