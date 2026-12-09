#!/bin/sh
# One-time setup: create a reusable local Code Signing certificate ("Lumen Local Code Signing")
# in the current user's macOS login keychain and sign /Applications/Lumen.app so macOS TCC
# preserves folder and Accessibility permissions across automatic in-place updates without an Apple Developer ID.
set -eu

IDENTITY="${LUMEN_SIGN_IDENTITY:-Lumen Local Code Signing}"
APP_PATH="${1:-/Applications/Lumen.app}"
LOGIN_KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"

if [ ! -d "$APP_PATH" ]; then
    echo "Error: Lumen.app not found at $APP_PATH" >&2
    exit 1
fi

if ! /usr/bin/security find-identity -p codesigning "$LOGIN_KEYCHAIN" 2>/dev/null | grep -Fq "\"$IDENTITY\""; then
    echo "Creating local code-signing identity '$IDENTITY' in login keychain..."
    WORK=$(mktemp -d "${TMPDIR:-/tmp}/lumen-local-cert.XXXXXXXX")
    trap 'rm -rf "$WORK"' EXIT
    cat >"$WORK/ext.cnf" <<EOF
[req]
distinguished_name = dn
x509_extensions = v3_codesign
prompt = no

[dn]
CN = $IDENTITY

[v3_codesign]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = codeSigning
EOF
    /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes \
        -keyout "$WORK/key.pem" -out "$WORK/cert.pem" \
        -days 3650 -config "$WORK/ext.cnf" 2>/dev/null
    PASS=$(/usr/bin/openssl rand -hex 16)
    /usr/bin/openssl pkcs12 -export -legacy \
        -inkey "$WORK/key.pem" -in "$WORK/cert.pem" \
        -out "$WORK/identity.p12" -passout "pass:$PASS" 2>/dev/null || \
    /usr/bin/openssl pkcs12 -export \
        -inkey "$WORK/key.pem" -in "$WORK/cert.pem" \
        -out "$WORK/identity.p12" -passout "pass:$PASS" 2>/dev/null
    /usr/bin/security import "$WORK/identity.p12" \
        -k "$LOGIN_KEYCHAIN" -P "$PASS" -T /usr/bin/codesign >/dev/null
    echo "Created '$IDENTITY' in $LOGIN_KEYCHAIN."
else
    echo "Reusing existing '$IDENTITY' in $LOGIN_KEYCHAIN."
fi

# Ensure macOS trusts the self-signed certificate for Code Signing; otherwise tccd rejects
# Accessibility & Full Disk Access grants across relaunches (CSSMERR_TP_NOT_TRUSTED).
if ! /usr/bin/security find-identity -v -p codesigning "$LOGIN_KEYCHAIN" 2>/dev/null | grep -Fq "\"$IDENTITY\""; then
    echo "Marking '$IDENTITY' as trusted for Code Signing (macOS will prompt for Touch ID / password)..."
    TRUST_WORK=$(mktemp -d "${TMPDIR:-/tmp}/lumen-trust-cert.XXXXXXXX")
    trap 'rm -rf "${WORK:-}" "$TRUST_WORK"' EXIT
    /usr/bin/security find-certificate -c "$IDENTITY" -p "$LOGIN_KEYCHAIN" >"$TRUST_WORK/cert.pem"
    /usr/bin/security add-trusted-cert -r trustRoot -p codeSign -k "$LOGIN_KEYCHAIN" "$TRUST_WORK/cert.pem"
    if ! /usr/bin/security find-identity -v -p codesigning "$LOGIN_KEYCHAIN" 2>/dev/null | grep -Fq "\"$IDENTITY\""; then
        echo "Error: '$IDENTITY' is still not trusted for Code Signing (CSSMERR_TP_NOT_TRUSTED)." >&2
        echo "Open Keychain Access -> login -> '$IDENTITY' -> Trust -> Code Signing -> Always Trust." >&2
        exit 1
    fi
fi

echo "Signing $APP_PATH with '$IDENTITY'..."
/usr/bin/xattr -dr com.apple.quarantine "$APP_PATH" 2>/dev/null || true
for helper in "lumen:io.github.surfire.lumen.engine" "LumenPdfExtractor:io.github.surfire.lumen.pdf" "LumenImageOcrExtractor:io.github.surfire.lumen.image-ocr"; do
    name="${helper%%:*}"
    ident="${helper#*:}"
    target="$APP_PATH/Contents/Resources/$name"
    if [ -f "$target" ]; then
        /usr/bin/codesign --force --sign "$IDENTITY" --timestamp=none --identifier "$ident" "$target"
    fi
done
/usr/bin/codesign --force --sign "$IDENTITY" --timestamp=none --identifier "io.github.surfire.lumen" "$APP_PATH"
/usr/bin/codesign --verify --deep --strict --all-architectures "$APP_PATH"

echo "Done! Future in-app updates of $APP_PATH will automatically re-sign with '$IDENTITY' and preserve macOS folder permissions."
