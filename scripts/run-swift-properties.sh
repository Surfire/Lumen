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
LUMEN_CARGO_PROFILE="${LUMEN_CARGO_PROFILE:-release}"
case "$LUMEN_CARGO_PROFILE" in
    release)
        CARGO_PROFILE_DIR="release"
        CARGO_PROFILE_FLAG="--release"
        ;;
    ci-fast)
        CARGO_PROFILE_DIR="ci-fast"
        CARGO_PROFILE_FLAG="--profile ci-fast"
        ;;
    dev)
        CARGO_PROFILE_DIR="debug"
        CARGO_PROFILE_FLAG=""
        ;;
    *)
        echo "Unsupported LUMEN_CARGO_PROFILE='$LUMEN_CARGO_PROFILE' (expected release, ci-fast, or dev)" >&2
        exit 2
        ;;
esac
SWIFT_TARGET="${ARCH}-apple-macosx14.0"
HOST_RUST_TARGET="$(rustc --print host-tuple)"
C_FLAGS_VAR="CFLAGS_$(printf '%s' "$RUST_TARGET" | tr '-' '_')"
C_FLAGS_DASH="$(printenv "CFLAGS_$RUST_TARGET" || :)"
C_FLAGS_UNDER="$(printenv "$C_FLAGS_VAR" || :)"

has_min_macos_flag() {
    case " $1 " in
        *" -mmacosx-version-min="*) return 0 ;;
        *) return 1 ;;
    esac
}

build_rust_lib() {
    # shellcheck disable=SC2086
    if has_min_macos_flag "$C_FLAGS_DASH" || has_min_macos_flag "$C_FLAGS_UNDER"; then
        if [ "$RUST_TARGET" = "$HOST_RUST_TARGET" ]; then
            cargo build --locked $CARGO_PROFILE_FLAG --lib
        else
            cargo build --locked $CARGO_PROFILE_FLAG --target "$RUST_TARGET" --lib
        fi
    else
        eff_c_flags="-mmacosx-version-min=14.0"
        if [ -n "$C_FLAGS_UNDER" ]; then
            eff_c_flags="$C_FLAGS_UNDER -mmacosx-version-min=14.0"
        fi
        if [ "$RUST_TARGET" = "$HOST_RUST_TARGET" ]; then
            env "$C_FLAGS_VAR=$eff_c_flags" \
                cargo build --locked $CARGO_PROFILE_FLAG --lib
        else
            env "$C_FLAGS_VAR=$eff_c_flags" \
                cargo build --locked $CARGO_PROFILE_FLAG --target "$RUST_TARGET" --lib
        fi
    fi
}

if [ "$RUST_TARGET" = "$HOST_RUST_TARGET" ]; then
    RUST_LIB="target/$CARGO_PROFILE_DIR/liblumen.a"
else
    RUST_LIB="target/$RUST_TARGET/$CARGO_PROFILE_DIR/liblumen.a"
fi
build_rust_lib

mkdir -p target
BIN="target/lumen-swift-properties-$ARCH"
SWIFT_OPT="${LUMEN_SWIFT_OPT:--O}"
OPT_FLAG=
if [ "$SWIFT_OPT" = "-Onone" ]; then
    OPT_FLAG=-DLUMEN_SWIFT_UNOPTIMIZED
fi

# Reuse the cached shared LumenCore static library & swiftmodule for both -O and -Onone
# so property test builds share the exact same compiled core as build-app.sh.
# shellcheck disable=SC2086
CORE_DIR="$(sh scripts/build-swift-core.sh "$ARCH" "$SWIFT_OPT" $OPT_FLAG)"
BIN_STAMP="$BIN.sha256"
BIN_FINGERPRINT="$({
    xcrun swiftc --version 2>&1
    xcrun --show-sdk-path
    printf 'ARCH=%s\nSWIFT_OPT=%s\nOPT_FLAG=%s\n' "$ARCH" "$SWIFT_OPT" "$OPT_FLAG"
    /usr/bin/shasum -a 256 "$CORE_DIR/fingerprint.sha256" scripts/run-swift-properties.sh scripts/test-swift-properties.swift "$RUST_LIB"
} | /usr/bin/shasum -a 256 | awk '{print $1}')"

if [ -x "$BIN" ] && [ -f "$BIN_STAMP" ] && [ "$(cat "$BIN_STAMP")" = "$BIN_FINGERPRINT" ]; then
    echo "Reusing cached property test binary ($ARCH, $SWIFT_OPT)" >&2
else
    rm -f "$BIN_STAMP"
    # shellcheck disable=SC2086
    xcrun swiftc "$SWIFT_OPT" -j "$(sysctl -n hw.ncpu)" -swift-version 5 -target "$SWIFT_TARGET" \
        -module-cache-path "$PWD/target/SwiftModuleCache/$ARCH" -parse-as-library \
        -DLUMEN_MODULAR_BUILD $OPT_FLAG \
        -I "$CORE_DIR" -I include \
        scripts/test-swift-properties.swift \
        -Xlinker -force_load -Xlinker "$CORE_DIR/libLumenCore.a" \
        "$RUST_LIB" -larchive \
        -Xlinker -dead_strip -Xlinker -dead_strip_dylibs \
        -framework DiskArbitration -framework IOKit -framework WebKit -framework Contacts -framework EventKit \
        -o "$BIN"
    printf '%s\n' "$BIN_FINGERPRINT" > "$BIN_STAMP"
fi

exec "$BIN" "$@"
