#!/usr/bin/env bash
# Builds EasyRemoteConnect.app and a .dmg under release/macos/.
# The app is ad-hoc signed (personal use). For other Macs you would need a Developer ID + notarization.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/release/macos"
APP="$OUT/EasyRemoteConnect.app"

(cd "$ROOT/agent" && cargo build --release)
(cd "$ROOT/extension" && npm install && npm run build)

rm -rf "$APP" && mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$ROOT/agent/target/release/erc-agent" "$APP/Contents/Resources/erc-agent"
cp -R "$ROOT/extension/dist" "$APP/Contents/Resources/extension"
cp "$ROOT/scripts/install-native-host.sh" "$APP/Contents/Resources/"

cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Easy Remote Connect</string>
  <key>CFBundleIdentifier</key><string>com.easyremoteconnect.agent</string>
  <key>CFBundleExecutable</key><string>EasyRemoteConnect</string>
  <key>CFBundleVersion</key><string>0.2.0</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>NSMicrophoneUsageDescription</key>
  <string>Easy Remote Connect streams the microphone only when you allow a remote session that requests it.</string>
</dict></plist>
PLIST

# Launcher: opens the agent in Terminal so the Allow/Reject prompt is visible.
cat > "$APP/Contents/MacOS/EasyRemoteConnect" <<'SH'
#!/bin/bash
DIR="$(cd "$(dirname "$0")/../Resources" && pwd)"
osascript -e "tell application \"Terminal\" to do script \"'$DIR/erc-agent' run\"" -e 'tell application "Terminal" to activate'
SH
chmod +x "$APP/Contents/MacOS/EasyRemoteConnect" "$APP/Contents/Resources/erc-agent" "$APP/Contents/Resources/install-native-host.sh"

codesign --force --deep -s - "$APP"
hdiutil create -volname "Easy Remote Connect" -srcfolder "$APP" -ov -format UDZO "$OUT/EasyRemoteConnect.dmg"
echo "Built: $APP and $OUT/EasyRemoteConnect.dmg"
echo "Permissions are requested only when a session needs them: Screen Recording, Accessibility, Microphone."
echo "Because the agent runs inside Terminal, grant them to Terminal (see docs/permissions.md)."
