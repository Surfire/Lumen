#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

SWIFT_TARGET="$(uname -m)-apple-macosx14.0"
RUST_TARGET="$(rustc --print host-tuple)"
C_FLAGS="$(printenv "CFLAGS_$RUST_TARGET" || printenv "CFLAGS_$(printf '%s' "$RUST_TARGET" | tr '-' '_')" || :)"

if [ ! -f target/release/liblumen.a ]; then
    env "CFLAGS_$RUST_TARGET=$C_FLAGS -mmacosx-version-min=14.0" cargo build --locked --release --lib
fi

mkdir -p target
BIN="target/lumen-swift-properties"
SWIFT_OPT="${LUMEN_SWIFT_OPT:--O}"
SHARED_SWIFT_SOURCES="$(grep -Ev '^[[:space:]]*(#|$)' scripts/swift-sources.txt)"

# Link directly against the canonical shared app/*.swift manifest (excluding LumenApp.swift @main
# and LauncherSmoke.swift) and target/release/liblumen.a using the same flags as build-app.sh.
# shellcheck disable=SC2086
xcrun swiftc "$SWIFT_OPT" -j "$(sysctl -n hw.ncpu)" -swift-version 5 -target "$SWIFT_TARGET" \
    -module-cache-path "$PWD/target/SwiftModuleCache" -parse-as-library \
    -import-objc-header include/lumen_core.h target/release/liblumen.a -larchive \
    -Xlinker -dead_strip -Xlinker -dead_strip_dylibs \
    -framework DiskArbitration -framework IOKit -framework WebKit -framework Contacts -framework EventKit \
    $SHARED_SWIFT_SOURCES \
    scripts/test-swift-properties.swift \
    -o "$BIN"

exec "$BIN" "$@"
