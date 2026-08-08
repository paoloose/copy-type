#!/usr/bin/env bash
# One-time setup: create a dedicated code-signing keychain + self-signed
# certificate so the Accessibility grant survives reinstalls. Uses a private
# keychain (NOT the login keychain), so nothing ever prompts for a password.
set -euo pipefail

CFG_DIR="$HOME/.config/typing-copypaste"
KEYCHAIN="$CFG_DIR/code-signing.keychain-db"
KEYCHAIN_PW="typingcopypaste2026"
CERT_PEM="$CFG_DIR/cp-dev.crt"
KEY_PEM="$CFG_DIR/cp-dev.key"

mkdir -p "$CFG_DIR"

has_identity() {
    security find-identity -v -p codesigning "$KEYCHAIN" 2>/dev/null | grep -q 'valid identities'
}

if ! has_identity; then
    security delete-keychain "$KEYCHAIN" >/dev/null 2>&1 || true
    rm -f "$KEYCHAIN"

    openssl genrsa -out "$KEY_PEM" 2048 >/dev/null 2>&1
    openssl req -new -key "$KEY_PEM" -out /tmp/cp-dev.csr -subj "/CN=TypingCopypaste Dev" >/dev/null 2>&1
    openssl x509 -req -in /tmp/cp-dev.csr -signkey "$KEY_PEM" -out "$CERT_PEM" -days 3650 \
        -extfile <(printf 'keyUsage=digitalSignature\nbasicConstraints=CA:FALSE\nextendedKeyUsage=codeSigning') \
        >/dev/null 2>&1
    openssl pkcs12 -export -legacy -out /tmp/cp-dev.p12 \
        -inkey "$KEY_PEM" -in "$CERT_PEM" -passout pass:"$KEYCHAIN_PW" -name "TypingCopypaste Dev" \
        >/dev/null 2>&1

    security create-keychain -p "$KEYCHAIN_PW" "$KEYCHAIN" >/dev/null 2>&1
    security import /tmp/cp-dev.p12 -k "$KEYCHAIN" -P "$KEYCHAIN_PW" \
        -T /usr/bin/codesign -T /usr/bin/security >/dev/null 2>&1
    security unlock-keychain -p "$KEYCHAIN_PW" "$KEYCHAIN" >/dev/null 2>&1
    security set-key-partition-list -S apple-tool:,apple:,codesign: -k "$KEYCHAIN_PW" "$KEYCHAIN" >/dev/null 2>&1 || true
    # Trust the self-signed cert inside this keychain so codesign accepts it
    # as a signing identity (keyed to the keychain, not the login keychain).
    security add-trusted-cert -d -r trustRoot -k "$KEYCHAIN" "$CERT_PEM" >/dev/null 2>&1 || true
    rm -f /tmp/cp-dev.csr /tmp/cp-dev.p12
fi

security unlock-keychain -p "$KEYCHAIN_PW" "$KEYCHAIN" >/dev/null 2>&1
# Make codesign/codesign spawned from scripts see it without SSH prompts.
security list-keychains -d user -s "$KEYCHAIN" ~/Library/Keychains/login.keychain-db >/dev/null 2>&1

echo ">> keychain+identity ready:"
security find-identity -v -p codesigning "$KEYCHAIN"