# Putter

Putter is a connection manager for Linux: SSH, SFTP, RDP, VNC, SPICE, MOSH, Telnet, Serial, WinRM, Web,
Kubernetes and Zero Trust connections in one window. The interface is drawn with GPUI.

Putter is a modified version of [RustConn](https://github.com/totoshko88/RustConn) 0.31.0
(© 2024-2026 Anton Isaiev, Ukraine). It keeps RustConn's connection engine and command-line tool and
replaces the GTK4 interface. It was modified in 2026 by the Putter project and is not made or endorsed by
RustConn's author.

## Install on Arch Linux

    sudo pacman -U putter-0.31.0-3-x86_64.pkg.tar.zst

To build the package yourself, put `PKGBUILD` and `putter-0.31.0.tar.gz` in one folder and run `makepkg -si`.

A Vulkan driver is needed. Without a graphics card, install `vulkan-swrast`.

## AppImage

    chmod +x Putter-0.31.0-3-x86_64.AppImage
    ./Putter-0.31.0-3-x86_64.AppImage

It needs glibc 2.39 or later (Arch, Ubuntu 24.04, Debian 13, Fedora 40). `packaging/appimage/build.sh` builds it.

## Settings and passwords

Putter uses RustConn's folders (`~/.config/rustconn`, `~/.local/share/rustconn`) and keyring entries, so
connections made in RustConn appear in Putter. To keep them apart, start it with another folder:

    putter --config-dir ~/.config/putter

`putter-cli` is RustConn's command-line tool. It works on the same connections.

## Themes

Settings > Interface > Theme (or Themes… in the main menu) changes the interface. "Follow Desktop" takes the
colors and font that Plasma uses now. Settings > Terminal has Konsole's color schemes and others; "Match interface
theme" goes with the interface. The chosen interface theme is in `putter.json` beside RustConn's settings, which
RustConn does not read. A terminal theme that RustConn does not know is shown there as its Dark theme.

## Build

    cargo build --release -p putter -p rustconn-cli

Rust 1.95 or later, plus the headers of alsa, dbus, fontconfig, libxkbcommon and wayland.

## License

GPL-3.0-or-later with the additional terms in `NOTICE`. Icons: Lucide (ISC). Icon names: Font Awesome.
Color schemes: see `packaging/data/LICENSE-COLOR-SCHEMES`.
