#!/usr/bin/env bash
# macOS: register the native messaging host for Chrome (current user).
set -euo pipefail
EXT_ID="${1:?usage: install-native-host.sh <extension-id> [path-to-erc-agent]}"
[[ "$EXT_ID" =~ ^[a-p]{32}$ ]] || { echo "bad extension id"; exit 1; }
AGENT="${2:-$(cd "$(dirname "$0")/../agent" && pwd)/target/debug/erc-agent}"
[ -x "$AGENT" ] || { echo "build the agent first: (cd agent && cargo build)"; exit 1; }
DIR="$HOME/Library/Application Support/Google/Chrome/NativeMessagingHosts"
mkdir -p "$DIR"
cat > "$DIR/com.easyremoteconnect.agent.json" <<EOF
{
  "name": "com.easyremoteconnect.agent",
  "description": "Easy Remote Connect native agent",
  "path": "$AGENT",
  "type": "stdio",
  "allowed_origins": ["chrome-extension://$EXT_ID/"]
}
EOF
echo "Installed: $DIR/com.easyremoteconnect.agent.json"
