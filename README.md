# Putter

Putter is a connection manager for Linux: SSH, SFTP, RDP, VNC, SPICE, MOSH, Telnet, Serial, WinRM, Web,
Kubernetes and Zero Trust connections in one window. The interface is drawn with GPUI.

Putter is a modified version of [RustConn](https://github.com/totoshko88/RustConn) 0.31.0
(© 2024-2026 Anton Isaiev, Ukraine). It keeps RustConn's connection engine and command-line tool and
replaces the GTK4 interface. It was modified in 2026 by the Putter project and is not made or endorsed by
RustConn's author.

## Install

Get the packages from the [releases page](https://github.com/traydenlock/putter/releases). They are for 64-bit Intel
and AMD computers. Putter needs a Vulkan driver, which desktops usually have. Without a graphics card, install
`vulkan-swrast` (Arch) or `mesa-vulkan-drivers` (Debian, Ubuntu).

**Debian 13, Ubuntu 24.04 and later**

    sudo apt install ./putter_0.31.0-4_amd64.deb

**Arch Linux**

    sudo pacman -U putter-0.31.0-4-x86_64.pkg.tar.zst

**Flatpak**

    flatpak install --user putter-0.31.0-4-x86_64.flatpak
    flatpak run dev.putter.Putter

It fetches the Freedesktop runtime from Flathub. Midnight Commander, telnet and picocom are included. Local shells
run on your computer, outside the sandbox.

**AppImage**

    chmod +x Putter-0.31.0-4-x86_64.AppImage
    ./Putter-0.31.0-4-x86_64.AppImage

It needs glibc 2.39 or later (Arch, Ubuntu 24.04, Debian 13, Fedora 40).

## Settings and passwords

Putter uses RustConn's folders (`~/.config/rustconn`, `~/.local/share/rustconn`) and keyring entries, so
connections made in RustConn appear in Putter. To keep them apart, start it with another folder:

    putter --config-dir ~/.config/putter

The Flatpak keeps its own settings in `~/.var/app/dev.putter.Putter/config/rustconn`.

`putter-cli` is RustConn's command-line tool. It works on the same connections.

## Themes

Settings > Interface > Theme (or Themes… in the main menu) changes the interface. "Follow Desktop" takes the
colors and font that Plasma uses now. Settings > Terminal has Konsole's color schemes and others; "Match interface
theme" goes with the interface. The chosen interface theme is in `putter.json` beside RustConn's settings, which
RustConn does not read. A terminal theme that RustConn does not know is shown there as its Dark theme.

## Build

    cargo build --release -p putter -p rustconn-cli

Rust 1.95 or later, clang, mold, cmake and gettext, plus the headers of alsa, dbus, fontconfig, libxkbcommon,
openssl and wayland.

The package recipes are in `packaging/`:

- `packaging/debian/build.sh OUTPUT_DIR` packs a finished build on Ubuntu 24.04.
- `packaging/arch/PKGBUILD`: run `makepkg -si` in a folder that holds it.
- `packaging/flatpak/dev.putter.Putter.yml`: the commands are at its top.
- `packaging/appimage/build.sh` packs an unpacked Arch package.

## License

GPL-3.0-or-later with the additional terms in `NOTICE`. Icons: Lucide (ISC). Icon names: Font Awesome.
Color schemes: see `packaging/data/LICENSE-COLOR-SCHEMES`.
