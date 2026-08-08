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
BUNDLE="$ROOT/dist/TypingCopypaste.app"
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

echo ">> Ad-hoc codesigning bundle"
codesign --force --deep --sign - "$BUNDLE"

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