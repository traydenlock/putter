#!/bin/bash
# Starts the packed Putter and checks that it shows its window.
# Usage: smoke-test.sh DIST_DIR
set -euo pipefail
mount=$(mktemp -d)
hdiutil attach -quiet -nobrowse -mountpoint "$mount" "$1"/*.dmg
cp -R "$mount/Putter.app" /Applications/
hdiutil detach -quiet "$mount"
app=/Applications/Putter.app/Contents/MacOS
lipo -archs "$app/putter"
"$app/putter-cli" --version
otool -L "$app/putter" | grep -vE '/usr/lib|/System' || true
open -n --stderr /tmp/putter.log /Applications/Putter.app --args --shell
sleep 20
cat /tmp/putter.log
pid=$(pgrep -x putter)
ps -o pid,rss,command -p "$pid"
echo "programs started by Putter:"
pgrep -P "$pid" -l || true
cat > /tmp/windows.swift <<'S'
import CoreGraphics
let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as! [[String: Any]]
let own = all.filter { ($0["kCGWindowOwnerPID"] as? Int).map(String.init) == CommandLine.arguments[1] }
for w in own { print(w["kCGWindowBounds"] ?? "") }
if own.isEmpty { fatalError("no window") }
S
swift /tmp/windows.swift "$pid"
# A second start hands over to the first and ends.
timeout=10; "$app/putter" & second=$!
while kill -0 $second 2>/dev/null; do sleep 1; ((timeout--)) || { echo "the second start did not end"; exit 1; }; done
kill "$pid"
