#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
HOST_ARCH="$(uname -m)"
HOST_RUST_TARGET="$(rustc --print host-tuple)"
LUMEN_ARCH="${LUMEN_ARCH:-$HOST_ARCH}"
case "$LUMEN_ARCH" in
    arm64|x86_64|universal) ;;
    *)
        echo "Unsupported LUMEN_ARCH='$LUMEN_ARCH' (expected arm64, x86_64, or universal)" >&2
        exit 2
        ;;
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

rust_triple_for_arch() {
    case "$1" in
        arm64) printf '%s\n' "aarch64-apple-darwin" ;;
        x86_64) printf '%s\n' "x86_64-apple-darwin" ;;
        *) echo "Unsupported macOS architecture: $1" >&2; exit 2 ;;
    esac
}

rust_dir_for_arch() {
    triple="$(rust_triple_for_arch "$1")"
    if [ "$triple" = "$HOST_RUST_TARGET" ]; then
        printf '%s\n' "target/$CARGO_PROFILE_DIR"
    else
        printf '%s\n' "target/$triple/$CARGO_PROFILE_DIR"
    fi
}

has_min_macos_flag() {
    case " $1 " in
        *" -mmacosx-version-min="*) return 0 ;;
        *) return 1 ;;
    esac
}

effective_macos_cflags() {
    raw_flags="$1"
    if has_min_macos_flag "$raw_flags"; then
        printf '%s\n' "$raw_flags"
    elif [ -n "$raw_flags" ]; then
        printf '%s -mmacosx-version-min=14.0\n' "$raw_flags"
    else
        printf '%s\n' "-mmacosx-version-min=14.0"
    fi
}

build_rust_slice() {
    slice_arch="$1"
    shift
    triple="$(rust_triple_for_arch "$slice_arch")"
    c_flags_var="CFLAGS_$(printf '%s' "$triple" | tr '-' '_')"
    c_flags_dash="$(printenv "CFLAGS_$triple" || :)"
    c_flags_under="$(printenv "$c_flags_var" || :)"
    # Match the bundled SQLite C object to the app without changing Rust host proc-macro builds.
    # Avoid mutating env vars when -mmacosx-version-min= is already configured by the caller.
    # shellcheck disable=SC2086
    if has_min_macos_flag "$c_flags_dash" || has_min_macos_flag "$c_flags_under"; then
        if [ "$triple" = "$HOST_RUST_TARGET" ]; then
            cargo build --locked $CARGO_PROFILE_FLAG "$@"
        else
            cargo build --locked $CARGO_PROFILE_FLAG --target "$triple" "$@"
        fi
    else
        eff_c_flags="$(effective_macos_cflags "$c_flags_under")"
        if [ "$triple" = "$HOST_RUST_TARGET" ]; then
            env "$c_flags_var=$eff_c_flags" \
                cargo build --locked $CARGO_PROFILE_FLAG "$@"
        else
            env "$c_flags_var=$eff_c_flags" \
                cargo build --locked $CARGO_PROFILE_FLAG --target "$triple" "$@"
        fi
    fi
}

binary_matches_arch() {
    bin="$1"
    mode="$2"
    [ -x "$bin" ] || return 1
    archs="$(/usr/bin/lipo -archs "$bin" 2>/dev/null || :)"
    if [ "$mode" = "universal" ]; then
        case " $archs " in
            *" arm64 "*)
                case " $archs " in
                    *" x86_64 "*) return 0 ;;
                esac
                ;;
        esac
        return 1
    fi
    [ "$archs" = "$mode" ]
}

APP="${LUMEN_BUILD_APP_DIR:-$PWD/target/Lumen.app}"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
if [ "$LUMEN_ARCH" = "universal" ]; then
    build_rust_slice arm64 "$@"
    build_rust_slice x86_64 "$@"
    ARM64_RUST_DIR="$(rust_dir_for_arch arm64)"
    X64_RUST_DIR="$(rust_dir_for_arch x86_64)"
    /usr/bin/lipo -create "$ARM64_RUST_DIR/lumen" "$X64_RUST_DIR/lumen" -output "$APP/Contents/Resources/lumen"
    chmod 0755 "$APP/Contents/Resources/lumen"
else
    build_rust_slice "$LUMEN_ARCH" "$@"
    SLICE_RUST_DIR="$(rust_dir_for_arch "$LUMEN_ARCH")"
    cp "$SLICE_RUST_DIR/lumen" "$APP/Contents/Resources/lumen"
fi
# An incremental rebuild may still contain retired helpers.
rm -f "$APP/Contents/Resources/lumen-extensions" "$APP/Contents/Resources/LumenLocalEmbedding" "$APP/Contents/Resources/local-bge.py"
if [ ! -f "$APP/Contents/Resources/gemma-assets.json" ] || [ scripts/gemma-assets.json -nt "$APP/Contents/Resources/gemma-assets.json" ]; then
    cp scripts/gemma-assets.json "$APP/Contents/Resources/gemma-assets.json"
fi
if [ -d locales ]; then
    mkdir -p "$APP/Contents/Resources/locales"
    cp locales/*.json "$APP/Contents/Resources/locales/"
fi
cp LICENSE THIRD_PARTY.md "$APP/Contents/Resources/"
if [ ! -f "$APP/Contents/Resources/Lumen.icns" ] || [ app/Assets/Lumen-1024.png -nt "$APP/Contents/Resources/Lumen.icns" ]; then
    iconwork="$(mktemp -d "${TMPDIR:-/tmp}/lumen-icon.XXXXXXXX")"
    iconset="$iconwork/Lumen.iconset"
    mkdir -p "$iconset"
    for size in 16 32 128 256 512; do
        /usr/bin/sips --resampleHeightWidth "$size" "$size" app/Assets/Lumen-1024.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
        pixels=$((size * 2))
        /usr/bin/sips --resampleHeightWidth "$pixels" "$pixels" app/Assets/Lumen-1024.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
    done
    /usr/bin/iconutil -c icns -o "$APP/Contents/Resources/Lumen.icns" "$iconset"
    rm -rf "$iconwork"
fi
SMOKE_FLAG=
SMOKE_SOURCE=
if [ "${LUMEN_SMOKE:-0}" = "1" ]; then
    SMOKE_FLAG=-DLUMEN_SMOKE
    SMOKE_SOURCE=app/LauncherSmoke.swift
fi
SWIFT_OPT="${LUMEN_SWIFT_OPT:--O}"
OPT_FLAG=
if [ "$SWIFT_OPT" = "-Onone" ]; then
    OPT_FLAG=-DLUMEN_SWIFT_UNOPTIMIZED
fi
SHARED_SWIFT_SOURCES="$(grep -Ev '^[[:space:]]*(#|$)' scripts/swift-sources.txt)"

compile_swift_app() {
    slice_arch="$1"
    rust_lib="$2"
    out_bin="$3"
    # The archive supplies SQLite for Rust and Swift's SQLite3 calls. Strip unused
    # archive code and dylibs (including the SQLite3 module's system autolink).
    if [ "$SWIFT_OPT" = "-Onone" ] && [ "${LUMEN_SMOKE:-0}" != "1" ]; then
        core_dir="$(sh scripts/build-swift-core.sh "$slice_arch" "$SWIFT_OPT" $OPT_FLAG)"
        # shellcheck disable=SC2086
        xcrun swiftc "$SWIFT_OPT" -j "$(sysctl -n hw.ncpu)" -swift-version 5 \
            -target "${slice_arch}-apple-macosx14.0" \
            -module-cache-path "$PWD/target/SwiftModuleCache/$slice_arch" -parse-as-library \
            -DLUMEN_MODULAR_BUILD $OPT_FLAG \
            -I "$core_dir" -I include \
            app/LumenApp.swift \
            -Xlinker -force_load -Xlinker "$core_dir/libLumenCore.a" \
            "$rust_lib" -larchive \
            -Xlinker -dead_strip -Xlinker -dead_strip_dylibs \
            -framework DiskArbitration -framework IOKit -framework WebKit -framework Contacts -framework EventKit \
            -o "$out_bin"
        return 0
    fi
    # shellcheck disable=SC2086
    xcrun swiftc "$SWIFT_OPT" -j "$(sysctl -n hw.ncpu)" -swift-version 5 \
        -target "${slice_arch}-apple-macosx14.0" \
        -module-cache-path "$PWD/target/SwiftModuleCache/$slice_arch" -parse-as-library \
        -import-objc-header include/lumen_core.h "$rust_lib" -larchive \
        -Xlinker -dead_strip -Xlinker -dead_strip_dylibs \
        -framework DiskArbitration -framework IOKit -framework WebKit -framework Contacts -framework EventKit \
        $SMOKE_FLAG $OPT_FLAG \
        app/LumenApp.swift $SHARED_SWIFT_SOURCES $SMOKE_SOURCE -o "$out_bin"
}

compile_swift_helper() {
    slice_arch="$1"
    src_file="$2"
    out_bin="$3"
    xcrun swiftc "$SWIFT_OPT" -swift-version 5 \
        -target "${slice_arch}-apple-macosx14.0" \
        -module-cache-path "$PWD/target/SwiftModuleCache/$slice_arch" \
        "$src_file" -o "$out_bin"
}

build_helper_binary() {
    src_file="$1"
    dest_bin="$2"
    helper_name="$(basename "$dest_bin")"
    if binary_matches_arch "$dest_bin" "$LUMEN_ARCH" && [ ! "$src_file" -nt "$dest_bin" ]; then
        return 0
    fi
    if [ "$LUMEN_ARCH" = "universal" ]; then
        compile_swift_helper arm64 "$src_file" "$SLICE_WORK/arm64/$helper_name"
        compile_swift_helper x86_64 "$src_file" "$SLICE_WORK/x86_64/$helper_name"
        /usr/bin/lipo -create "$SLICE_WORK/arm64/$helper_name" "$SLICE_WORK/x86_64/$helper_name" -output "$dest_bin"
        chmod 0755 "$dest_bin"
    else
        compile_swift_helper "$LUMEN_ARCH" "$src_file" "$dest_bin"
    fi
}

if [ "$LUMEN_ARCH" = "universal" ]; then
    SLICE_WORK="$(mktemp -d "${TMPDIR:-/tmp}/lumen-universal-slices.XXXXXXXX")"
    trap 'rm -rf "$SLICE_WORK"' EXIT
    mkdir -p "$SLICE_WORK/arm64" "$SLICE_WORK/x86_64"
    compile_swift_app arm64 "$ARM64_RUST_DIR/liblumen.a" "$SLICE_WORK/arm64/Lumen"
    compile_swift_app x86_64 "$X64_RUST_DIR/liblumen.a" "$SLICE_WORK/x86_64/Lumen"
    /usr/bin/lipo -create "$SLICE_WORK/arm64/Lumen" "$SLICE_WORK/x86_64/Lumen" -output "$APP/Contents/MacOS/Lumen"
    chmod 0755 "$APP/Contents/MacOS/Lumen"
else
    compile_swift_app "$LUMEN_ARCH" "$SLICE_RUST_DIR/liblumen.a" "$APP/Contents/MacOS/Lumen"
fi
build_helper_binary app/ExtractPdf.swift "$APP/Contents/Resources/LumenPdfExtractor"
build_helper_binary app/ExtractImageOcr.swift "$APP/Contents/Resources/LumenImageOcrExtractor"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
 <key>CFBundleExecutable</key><string>Lumen</string>
 <key>CFBundleIdentifier</key><string>io.github.surfire.lumen</string>
 <key>CFBundleName</key><string>Lumen</string>
 <key>CFBundleIconFile</key><string>Lumen.icns</string>
 <key>CFBundlePackageType</key><string>APPL</string>
 <key>CFBundleShortVersionString</key><string>0.17.0-rc.3</string>
 <key>CFBundleVersion</key><string>100</string>
 <key>LSMinimumSystemVersion</key><string>14.0</string>
 <key>LSUIElement</key><true/>
 <key>NSAppleEventsUsageDescription</key><string>Lumen uses macOS automation only when you search open browser tabs or run a system action such as Empty Trash or Toggle Dark Mode.</string>
 <key>NSContactsUsageDescription</key><string>Lumen searches your local Contacts only after you explicitly turn on Contacts search in Settings.</string>
 <key>NSCalendarsFullAccessUsageDescription</key><string>Lumen searches your upcoming Calendar events and meeting links only after you explicitly turn on Calendar search in Settings.</string>
 <key>NSRemindersFullAccessUsageDescription</key><string>Lumen searches and lets you complete your Reminders only after you explicitly turn on Reminders search in Settings.</string>
 <key>NSLocalNetworkUsageDescription</key><string>Lumen connects to local network AI or embedding servers only after you explicitly turn on Allow Local Network HTTP in Settings.</string>
 <key>NSAppTransportSecurity</key>
 <dict>
  <key>NSAllowsLocalNetworking</key><true/>
  <key>NSExceptionDomains</key>
  <dict>
   <key>127.0.0.1</key><dict><key>NSExceptionAllowsInsecureHTTPLoads</key><true/></dict>
   <key>localhost</key><dict><key>NSExceptionAllowsInsecureHTTPLoads</key><true/></dict>
   <key>::1</key><dict><key>NSExceptionAllowsInsecureHTTPLoads</key><true/></dict>
   <key>ts.net</key>
   <dict>
    <key>NSIncludesSubdomains</key><true/>
    <key>NSExceptionAllowsInsecureHTTPLoads</key><true/>
   </dict>
  </dict>
 </dict>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist"
/usr/bin/python3 scripts/install-app.py sign-build "$APP"
printf '%s\n' "$APP"
