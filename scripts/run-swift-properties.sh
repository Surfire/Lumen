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

# Link directly against the unmodified app/*.swift modules (excluding LumenApp.swift @main
# and LauncherSmoke.swift) and target/release/liblumen.a using the same flags as build-app.sh.
xcrun swiftc -O -j "$(sysctl -n hw.ncpu)" -swift-version 5 -target "$SWIFT_TARGET" \
    -module-cache-path "$PWD/target/SwiftModuleCache" -parse-as-library \
    -import-objc-header include/lumen_core.h target/release/liblumen.a -larchive \
    -Xlinker -dead_strip -Xlinker -dead_strip_dylibs \
    -framework DiskArbitration -framework IOKit -framework WebKit -framework Contacts -framework EventKit \
    app/LauncherEngine.swift app/LauncherHotKey.swift app/LauncherModel.swift \
    app/WindowAccess.swift app/WindowManagement.swift \
    app/FileDialogBridge.swift app/SelectionContextBridge.swift \
    app/LauncherViews.swift app/SettingsDesignSystem.swift app/LocalEmbeddingSettings.swift \
    app/LauncherHighlight.swift app/LauncherActions.swift app/LauncherSystemActions.swift \
    app/LauncherFileQuery.swift app/LauncherPreview.swift app/LauncherShortcuts.swift \
    app/SnippetLibrary.swift app/LauncherCalculation.swift app/LauncherCurrencyRates.swift \
    app/LauncherBookmarks.swift app/LauncherPersonalData.swift \
    app/LumenCommandCatalog.swift app/LumenQuickAnswer.swift app/LauncherCommands.swift \
    app/LauncherScripts.swift app/LauncherImageSearch.swift \
    app/ClipboardStore.swift app/ClipboardManager.swift app/ClipboardViews.swift \
    app/InlinePreview.swift app/MacPreview.swift app/DocumentPreviewRenderer.swift \
    app/DocumentWebPreviewView.swift app/MacInlinePreviewView.swift app/LauncherInlinePreview.swift \
    app/TranslationClient.swift app/TranslationModel.swift app/TranslationPanel.swift \
    app/GemmaAssetManager.swift app/LauncherUpdater.swift \
    scripts/test-swift-properties.swift \
    -o "$BIN"

exec "$BIN" "$@"
