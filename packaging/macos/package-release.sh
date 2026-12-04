#!/bin/bash
# Called for published releases on a disposable macOS runner.
set -euo pipefail
: "${MACOS_CERTIFICATE_P12:?missing signing certificate}" "${MACOS_CERTIFICATE_PASSWORD:?missing certificate password}"
: "${NOTARY_KEY_P8:?missing team API key}" "${NOTARY_KEY_ID:?missing key ID}" "${NOTARY_ISSUER_ID:?missing issuer ID}"

original_umask=$(umask)
umask 077
private_dir=$(mktemp -d)
export SIGNING_KEYCHAIN="$private_dir/release.keychain-db"
export NOTARY_KEY_FILE="$private_dir/AuthKey.p8"
export NOTARY_RESULT="$private_dir/submission.plist"
cleanup() {
    security delete-keychain "$SIGNING_KEYCHAIN" >/dev/null 2>&1 || true
    rm -rf "$private_dir"
}
trap cleanup EXIT

printf '%s' "$MACOS_CERTIFICATE_P12" | base64 -D > "$private_dir/certificate.p12"
printf '%s\n' "$NOTARY_KEY_P8" > "$NOTARY_KEY_FILE"
password=$(openssl rand -hex 32)
security create-keychain -p "$password" "$SIGNING_KEYCHAIN"
security unlock-keychain -p "$password" "$SIGNING_KEYCHAIN"
security import "$private_dir/certificate.p12" -k "$SIGNING_KEYCHAIN" \
    -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$SIGNING_KEYCHAIN" >/dev/null
SIGNING_IDENTITY=$(security find-identity -v -p codesigning "$SIGNING_KEYCHAIN" |
    awk '/"Developer ID Application:/ {print $2}')
if ! [[ "$SIGNING_IDENTITY" =~ ^[0-9A-Fa-f]{40}$ ]]; then
    echo "Expected exactly one valid Developer ID Application identity in the supplied PKCS#12." >&2
    exit 1
fi
export SIGNING_IDENTITY
unset MACOS_CERTIFICATE_P12 MACOS_CERTIFICATE_PASSWORD NOTARY_KEY_P8 password
umask "$original_umask"
sh packaging/macos/package.sh "$@"
