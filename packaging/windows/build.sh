#!/bin/bash
# Packs a finished Windows release build: an installer and a zip file.
# Usage: packaging/windows/build.sh OUTPUT_DIR   (Git Bash, from the source folder, after
#   cargo build --locked --release -p putter -p rustconn-cli)
# Needs Inno Setup 6, and Python with polib.
set -euo pipefail
mkdir -p "$1"
out=$(cd "$1" && pwd) version=0.31.0 build=${CARGO_TARGET_DIR:-target}/release
files=$out/Putter
rm -rf "$files"
mkdir -p "$files/licenses"
cp "$build/putter.exe" "$files/"
cp "$build/rustconn-cli.exe" "$files/putter-cli.exe"
python packaging/compile-translations.py "$files/locale"
cp LICENSE NOTICE packaging/data/LICENSE-LUCIDE packaging/data/LICENSE-COLOR-SCHEMES "$files/licenses/"
cp putter/assets/fontawesome/LICENSE.txt "$files/licenses/LICENSE-FONTAWESOME"
iscc=$(command -v iscc || echo "/c/Program Files (x86)/Inno Setup 6/ISCC.exe")
MSYS_NO_PATHCONV=1 "$iscc" /Qp "/DFiles=$(cygpath -w "$files")" "/DOut=$(cygpath -w "$out")" \
  "$(cygpath -w packaging/windows/putter.iss)"
(cd "$out" && 7z a -tzip -bso0 "Putter-$version-windows-x64.zip" Putter)
rm -rf "$files"
