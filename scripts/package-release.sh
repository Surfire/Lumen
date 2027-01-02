#!/bin/sh
# Package a clean macOS release bundle, DMG, archive, SHA256SUMS, and update feed.
set -eu
if [ "$#" -ne 2 ]; then
    echo "Usage: LUMEN_SIGN_IDENTITY=... LUMEN_MANIFEST_KEY=... $0 OUTPUT_DIRECTORY RELEASE_NOTES.txt" >&2
    echo "   or: LUMEN_ALLOW_UNSIGNED=1 $0 OUTPUT_DIRECTORY RELEASE_NOTES.txt" >&2
    exit 2
fi

ALLOW_UNSIGNED="${LUMEN_ALLOW_UNSIGNED:-0}"
PACKAGE_ARCH="${LUMEN_ARCH:-universal}"
case "$PACKAGE_ARCH" in
    universal|arm64) ;;
    *)
        echo "Unsupported LUMEN_ARCH='$PACKAGE_ARCH' for release packaging (expected universal or arm64)" >&2
        exit 2
        ;;
esac
if [ "$ALLOW_UNSIGNED" = "1" ]; then
    unset LUMEN_SIGN_IDENTITY LUMEN_SIGN_KEYCHAIN LUMEN_NOTARY_PROFILE
else
    : "${LUMEN_SIGN_IDENTITY:?Set LUMEN_SIGN_IDENTITY (or LUMEN_ALLOW_UNSIGNED=1 for community ad-hoc build)}"
    : "${LUMEN_MANIFEST_KEY:?Set LUMEN_MANIFEST_KEY to the PEM private key of the app signing identity}"
fi

mkdir -p "$1"
out=$(cd "$1" && pwd -P)
absolute_path() { /usr/bin/python3 -c 'from pathlib import Path; import sys; print(Path(sys.argv[1]).expanduser().resolve(strict=True))' "$1"; }
notes=$(absolute_path "$2")
key=
if [ "$ALLOW_UNSIGNED" != "1" ]; then
    key=$(absolute_path "$LUMEN_MANIFEST_KEY")
fi

cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/lumen-release.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
app="$work/Lumen.app"
if [ -n "${LUMEN_PREBUILT_APP:-}" ]; then
    prebuilt=$(absolute_path "$LUMEN_PREBUILT_APP")
    /usr/bin/python3 - "$prebuilt" <<'PY'
from pathlib import Path
import runpy
import sys

prebuilt = Path(sys.argv[1])
installer = runpy.run_path('scripts/install-app.py')
installer['verify_bundle'](prebuilt)
binary = (prebuilt / 'Contents/MacOS/Lumen').read_bytes()
for marker in (b'LauncherSmoke', b'LUMEN_SMOKE_DIR'):
    if marker in binary:
        raise SystemExit(f"error: LUMEN_PREBUILT_APP '{prebuilt}' contains smoke test code ({marker.decode()}); pass a clean LUMEN_SMOKE=0 build")
PY
    /usr/bin/ditto "$prebuilt" "$app"
    if [ "$ALLOW_UNSIGNED" != "1" ]; then
        /usr/bin/python3 scripts/install-app.py sign-build "$app"
    fi
else
    LUMEN_ARCH="$PACKAGE_ARCH" LUMEN_SMOKE=0 LUMEN_BUILD_APP_DIR="$app" scripts/build-app.sh
fi

# Verify every bundled executable contains the required architecture slices.
for rel_bin in Contents/MacOS/Lumen Contents/Resources/lumen Contents/Resources/LumenPdfExtractor Contents/Resources/LumenImageOcrExtractor; do
    archs="$(/usr/bin/lipo -archs "$app/$rel_bin" 2>/dev/null || :)"
    case " $archs " in
        *" arm64 "*)
            if [ "$PACKAGE_ARCH" = "universal" ]; then
                case " $archs " in
                    *" x86_64 "*) ;;
                    *) echo "error: $rel_bin is missing x86_64 slice (found: $archs); rebuild with LUMEN_ARCH=universal" >&2; exit 1 ;;
                esac
            fi
            ;;
        *) echo "error: $rel_bin is missing arm64 slice (found: $archs); rebuild with LUMEN_ARCH=$PACKAGE_ARCH" >&2; exit 1 ;;
    esac
done

# Notarize public Developer ID releases before computing published digests.
if [ "$ALLOW_UNSIGNED" != "1" ] && [ -n "${LUMEN_NOTARY_PROFILE:-}" ]; then
    /usr/bin/python3 - "$app" <<'PY'
import os
from pathlib import Path
import runpy
import sys

installer = runpy.run_path('scripts/install-app.py')
keychain = os.environ.get('LUMEN_SIGN_KEYCHAIN')
options = ['--keychain', str(Path(keychain).expanduser().resolve())] if keychain else []
app = Path(sys.argv[1])
for path, _ in installer['code_layout'](app):
    installer['checked']('/usr/bin/codesign', '--force', '--sign', os.environ['LUMEN_SIGN_IDENTITY'],
                         '--options', 'runtime', '--timestamp', '--preserve-metadata=identifier', *options, path)
installer['verify_bundle'](app)
PY
    /usr/bin/ditto -c -k --keepParent "$app" "$work/notarize.zip"
    xcrun notarytool submit "$work/notarize.zip" --keychain-profile "$LUMEN_NOTARY_PROFILE" --wait
    xcrun stapler staple "$app"
fi

# Package clean drag-and-drop DMG before ZIP archive generation.
# Retry boundedly (up to 3 attempts with 2s / 5s backoff) against transient
# GitHub macos-15 Spotlight / diskimagesd "Resource busy" failures.
dmg_stage="$work/dmg-root"
dmg_out="$work/Lumen-macos-universal.dmg"
mkdir -p "$dmg_stage"
/usr/bin/ditto "$app" "$dmg_stage/Lumen.app"
ln -s /Applications "$dmg_stage/Applications"
dmg_ok=0
for attempt in 1 2 3; do
    rm -f "$dmg_out"
    if /usr/bin/hdiutil create -volname "Lumen" -srcfolder "$dmg_stage" -ov -format UDZO "$dmg_out" >/dev/null; then
        dmg_ok=1
        break
    fi
    case "$attempt" in
        1)
            echo "warning: hdiutil create failed on attempt 1/3; retrying in 2s..." >&2
            sleep 2
            ;;
        2)
            echo "warning: hdiutil create failed on attempt 2/3; retrying in 5s..." >&2
            sleep 5
            ;;
    esac
done
if [ "$dmg_ok" -ne 1 ] || [ ! -s "$dmg_out" ]; then
    rm -f "$dmg_out"
    echo "error: hdiutil create failed after 3 attempts for $dmg_out" >&2
    exit 1
fi

/usr/bin/python3 - "$work" "$notes" <<'PY'
import hashlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import stat
import sys
import zipfile

work, notes = map(Path, sys.argv[1:])
app = work / 'Lumen.app'
archive = work / 'Lumen-macos-universal.zip'
with zipfile.ZipFile(archive, 'w') as zip:
    # Fixed timestamps, sorted UTF-8 paths, no host xattrs; preserve modes and symlinks.
    for path in [app, *sorted(app.rglob('*'))]:
        mode = path.lstat().st_mode
        entry = zipfile.ZipInfo(path.relative_to(work).as_posix() + ('/' if stat.S_ISDIR(mode) else ''))
        entry.create_system = 3  # UNIX
        entry.external_attr = mode << 16
        if stat.S_ISLNK(mode):
            zip.writestr(entry, os.fsencode(os.readlink(path)))
        elif stat.S_ISDIR(mode):
            zip.writestr(entry, b'')
        else:
            entry.compress_type = zipfile.ZIP_DEFLATED
            with path.open('rb') as source, zip.open(entry, 'w') as target:
                shutil.copyfileobj(source, target)
with archive.open('rb') as stream:
    hash = hashlib.sha256()
    for block in iter(lambda: stream.read(1 << 20), b''):
        hash.update(block)
info = plistlib.loads((app / 'Contents/Info.plist').read_bytes())
version, build = info['CFBundleShortVersionString'], info['CFBundleVersion']
manifest = dict(version=version, build=build, sha256=hash.hexdigest(),
                url=f'https://github.com/Surfire/Lumen/releases/download/v{version}/{archive.name}',
                notes=notes.read_text(encoding='utf-8').strip())
(work / 'lumen-update.json').write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
print(f'{archive.name} SHA-256: {manifest["sha256"]}')
PY

assets="Lumen-macos-universal.dmg Lumen-macos-universal.zip lumen-update.json"
if [ "$ALLOW_UNSIGNED" != "1" ]; then
    # OpenSSL rejects keys that do not match the leaf certificate of the actual signed bundle.
    /usr/bin/codesign -d --extract-certificates="$work/cert-" "$app"
    /usr/bin/openssl x509 -inform DER -in "$work/cert-0" -out "$work/leaf.pem"
    /usr/bin/openssl cms -sign -binary -nodetach -md sha256 -outform DER \
        -signer "$work/leaf.pem" -inkey "$key" -in "$work/lumen-update.json" -out "$work/lumen-update.json.cms"
    assets="$assets lumen-update.json.cms"
fi

# Generate SHA256SUMS.txt over bare filenames so `shasum -a 256 -c` verifies cleanly anywhere.
(cd "$work" && /usr/bin/shasum -a 256 $assets > SHA256SUMS.txt)

for asset in $assets SHA256SUMS.txt; do
    mv -f "$work/$asset" "$out/$asset"
done
printf 'Release assets (%s): %s\n' "$([ "$ALLOW_UNSIGNED" = "1" ] && echo "ad-hoc" || echo "signed")" "$out"
