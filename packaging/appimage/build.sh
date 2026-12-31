#!/bin/bash
# Builds Putter-VERSION-3-x86_64.AppImage from an unpacked Arch package.
# Usage: build.sh PACKAGE_ROOT OUTPUT_DIR
# Needs patchelf, and appimagetool and runtime-x86_64 (AppImage/type2-runtime) in OUTPUT_DIR.
# Run it on Ubuntu 24.04: the libraries come from there, and the result needs glibc 2.39.
set -euo pipefail
root=$(realpath "$1"); cd "$2"
version=0.31.0 libs=/usr/lib/x86_64-linux-gnu id=dev.putter.Putter
rm -rf AppDir; mkdir -p AppDir/usr/{bin,lib}
cp "$root"/usr/lib/putter/* AppDir/usr/bin/
cp -r "$root/usr/share" AppDir/usr/
# Library paths are set in the files. LD_LIBRARY_PATH would reach ssh and every other program Putter starts.
for l in libxkbcommon.so.0 libxkbcommon-x11.so.0 libxcb-xkb.so.1 libssl.so.3 libcrypto.so.3; do
  cp -L "$libs/$l" AppDir/usr/lib/
  patchelf --set-rpath '$ORIGIN' "AppDir/usr/lib/$l"
done
patchelf --set-rpath '$ORIGIN/../lib' AppDir/usr/bin/putter
patchelf --set-rpath '$ORIGIN/../lib' AppDir/usr/bin/rustconn-cli
for p in libxkbcommon0 libxcb-xkb1 libssl3t64; do
  cp "/usr/share/doc/$p/copyright" "AppDir/usr/share/licenses/putter/LICENSE-$p"
done
ln -s usr/bin/putter AppDir/AppRun
cp "AppDir/usr/share/applications/$id.desktop" "AppDir/usr/share/icons/hicolor/scalable/apps/$id.svg" AppDir/
ln -s "$id.svg" AppDir/.DirIcon
ARCH=x86_64 VERSION=$version APPIMAGE_EXTRACT_AND_RUN=1 ./appimagetool --no-appstream \
  --runtime-file runtime AppDir "Putter-$version-3-x86_64.AppImage"
