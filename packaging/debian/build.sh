#!/bin/bash
# Builds putter_VERSION_amd64.deb from a finished release build.
# Usage: packaging/debian/build.sh OUTPUT_DIR   (run from the source folder, after
#   cargo build --locked --release -p putter -p rustconn-cli)
# Run it on Ubuntu 24.04: the package then installs there and on Debian 13 and later.
# Needs dpkg-dev, gettext and binutils.
set -euo pipefail
out=$(realpath "$1") version=0.31.0-5 maintainer='The Putter project <noreply@github.com>'
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
root=$work/debian/putter doc=$work/debian/putter/usr/share/doc/putter
packaging/install-files.sh "$root/usr" "${CARGO_TARGET_DIR:-target}/release" share/locale share/doc/putter
strip --strip-unneeded "$root"/usr/lib/putter/*
install -Dm644 packaging/debian/copyright "$doc/copyright"
gzip -9n > "$doc/changelog.Debian.gz" <<C
putter ($version) unstable; urgency=medium

  * A second jump host gets its own password.
  * First start: changes made by other programs show without a restart.

 -- $maintainer  Fri, 01 Jan 2027 00:00:00 +0000
C
chmod 644 "$doc/changelog.Debian.gz"

printf 'Source: putter\n\nPackage: putter\nArchitecture: any\n' > "$work/debian/control"
libs=$(cd "$work" && dpkg-shlibdeps -O debian/putter/usr/lib/putter/* | sed -n 's/^shlibs:Depends=//p')
[ -n "$libs" ]
install -d "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<C
Package: putter
Version: $version
Architecture: amd64
Maintainer: $maintainer
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $libs, hicolor-icon-theme, libvulkan1, libwayland-client0, openssh-client, xdg-utils
Recommends: mc, mesa-vulkan-drivers | vulkan-icd, xdg-desktop-portal
Suggests: freerdp3-wayland | freerdp3-x11, gnome-keyring, inetutils-telnet, keepassxc, libopenh264-7 | libopenh264-8, mosh, picocom, pkexec, sshpass, tigervnc-viewer, virt-viewer, waypipe
Section: net
Priority: optional
Homepage: https://github.com/traydenlock/putter
Description: connection manager for SSH, RDP, VNC and other remote sessions
 Putter keeps SSH, SFTP, RDP, VNC, SPICE, MOSH, Telnet, Serial, WinRM, Web,
 Kubernetes and Zero Trust connections in one window. Its interface is drawn
 with GPUI and needs a Vulkan driver.
 .
 Putter is a modified version of RustConn (Copyright Anton Isaiev, Ukraine)
 with a new interface. It is not made or endorsed by RustConn's author.
C
(cd "$root" && find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums)
find "$root" -type d -exec chmod 755 {} +
dpkg-deb --root-owner-group -Zxz --build "$root" "$out/putter_${version}_amd64.deb"
