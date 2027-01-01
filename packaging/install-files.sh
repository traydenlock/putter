#!/bin/bash
# Copies a finished release build into a package folder.
# Usage: install-files.sh PREFIX_DIR BUILD_DIR [LOCALE_DIR] [LICENSE_DIR]   (run from the source folder)
# LOCALE_DIR and LICENSE_DIR are relative to PREFIX_DIR.
set -euo pipefail
prefix=$1 build=$2 locale=${3:-share/locale} licenses=${4:-share/licenses/putter}
d=packaging/data id=dev.putter.Putter
# The CLI sits beside the application, which starts it for ports below 1024.
install -Dm755 -t "$prefix/lib/putter" "$build/putter" "$build/rustconn-cli"
install -d "$prefix/bin"
ln -sf ../lib/putter/putter "$prefix/bin/putter"
ln -sf ../lib/putter/rustconn-cli "$prefix/bin/putter-cli"
install -Dm644 -t "$prefix/share/applications" $d/$id.desktop
install -Dm644 -t "$prefix/share/metainfo" $d/$id.metainfo.xml
install -Dm644 -t "$prefix/share/mime/packages" $d/$id-rdp.xml $d/$id-vv.xml
install -Dm644 putter/assets/icons/app.svg "$prefix/share/icons/hicolor/scalable/apps/$id.svg"
for po in po/*.po; do
  lang=$(basename "$po" .po)
  install -d "$prefix/$locale/$lang/LC_MESSAGES"
  msgfmt -o "$prefix/$locale/$lang/LC_MESSAGES/putter.mo" "$po"
done
install -Dm644 -t "$prefix/$licenses" NOTICE $d/LICENSE-LUCIDE $d/LICENSE-COLOR-SCHEMES
install -Dm644 putter/assets/fontawesome/LICENSE.txt "$prefix/$licenses/LICENSE-FONTAWESOME"
