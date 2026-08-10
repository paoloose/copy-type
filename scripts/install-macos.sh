#!/usr/bin/env bash
# Build Typing Copypaste and register it as a macOS LaunchAgent so the
# tray icon appears at login.
#
# Why a LaunchAgent instead of `open`/launchd-on-demand: on macOS, `open`
# goes through LaunchServices, which silently refuses to spawn unsigned
# bundles on controlled/EDR-managed machines. A LaunchAgent spawns the
# binary directly and keeps it alive.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Dedicated code-signing keychain (NOT the login keychain) so the
# Accessibility grant survives rebuilds. Set up on first use.
KEYCHAIN="$HOME/.config/typing-copypaste/code-signing.keychain-db"
KEYCHAIN_PW="typingcopypaste2026"
if [ ! -f "$KEYCHAIN" ]; then
    bash "$ROOT/scripts/setup-macos-signing.sh" >/dev/null
fi
codesign_identity() {
    security unlock-keychain -p "$KEYCHAIN_PW" "$KEYCHAIN" >/dev/null 2>&1
    security find-identity -p codesigning "$KEYCHAIN" 2>/dev/null \
        | grep -oE '[0-9A-F]{40}' | head -1
}
# Keep the launched bundle at a stable path. macOS privacy grants are associated
# with the installed application identity, not an arbitrary build directory.
BUNDLE="/Applications/Typing Copypaste.app"
EXEC="$BUNDLE/Contents/MacOS/TypingCopypaste"
PLIST_SRC="$ROOT/packaging/macos/Info.plist"
LABEL="com.typingcopypaste.app"
AGENT_DIR="$HOME/Library/LaunchAgents"
AGENT_PLIST="$AGENT_DIR/$LABEL.plist"

echo ">> Building (release)"
cargo build --release -p typing-copypaste --manifest-path "$ROOT/Cargo.toml"

echo ">> Assembling $BUNDLE"
rm -rf "$BUNDLE"
mkdir -p "$BUNDLE/Contents/MacOS"
cp "$PLIST_SRC" "$BUNDLE/Contents/Info.plist"
cp "$ROOT/target/release/typing-copypaste" "$EXEC"

echo ">> Codesigning bundle with stable dev identity"
identity="$(codesign_identity)"
codesign --force --deep --keychain "$KEYCHAIN" --sign "$identity" "$BUNDLE"

echo ">> Writing LaunchAgent $AGENT_PLIST"
mkdir -p "$AGENT_DIR"
cat > "$AGENT_PLIST" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>$LABEL</string>
    <key>ProgramArguments</key>
    <array>
        <string>$EXEC</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>StandardOutPath</key>
    <string>/tmp/typing-copypaste.log</string>
    <key>StandardErrorPath</key>
    <string>/tmp/typing-copypaste.log</string>
</dict>
</plist>
PLIST

echo ">> Loading LaunchAgent (restarting if already loaded)"
launchctl bootout "gui/$(id -u)" "$AGENT_PLIST" 2>/dev/null || true
launchctl bootstrap "gui/$(id -u)" "$AGENT_PLIST"
echo ">> Done. Launch agent state:"
launchctl print "gui/$(id -u)/$LABEL" 2>/dev/null | rg "state =|pid =|last exit"
