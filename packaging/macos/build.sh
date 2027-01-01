#!/bin/bash
# Packs finished macOS release builds into Putter.app on a disk image.
# Usage: packaging/macos/build.sh OUTPUT_DIR BUILD_DIR...   (from the source folder)
# With two BUILD_DIRs, one per processor type, the app runs on both.
# Needs Xcode's command-line tools, and Python with polib.
set -euo pipefail
mkdir -p "$1"
out=$(cd "$1" && pwd) version=0.31.0
shift
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app=$work/Putter.app/Contents
mkdir -p "$app/MacOS" "$app/Resources/licenses"
cp packaging/macos/Info.plist "$app/"
cp packaging/macos/putter.icns "$app/Resources/"
lipo -create "${@/%//putter}" -output "$app/MacOS/putter"
lipo -create "${@/%//rustconn-cli}" -output "$app/MacOS/putter-cli"
strip -x "$app"/MacOS/*
python3 packaging/compile-translations.py "$app/Resources/locale"
cp LICENSE NOTICE packaging/data/LICENSE-LUCIDE packaging/data/LICENSE-COLOR-SCHEMES "$app/Resources/licenses/"
cp putter/assets/fontawesome/LICENSE.txt "$app/Resources/licenses/LICENSE-FONTAWESOME"
# An ad-hoc signature: Apple's processors run nothing unsigned.
codesign --force --sign - "$app/MacOS/putter-cli"
codesign --force --sign - "$work/Putter.app"
codesign --verify --strict "$work/Putter.app"
ln -s /Applications "$work/Applications"
hdiutil create -quiet -ov -volname Putter -srcfolder "$work" -format UDZO "$out/Putter-$version-macos.dmg"
