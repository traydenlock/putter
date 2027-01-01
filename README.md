# Putter

Putter is a connection manager for Linux, Windows and macOS: SSH, SFTP, RDP, VNC, SPICE, MOSH, Telnet, Serial, WinRM, Web,
Kubernetes and Zero Trust connections in one window. The interface is drawn with GPUI.

Putter is a modified version of [RustConn](https://github.com/totoshko88/RustConn) 0.31.0
(© 2024-2026 Anton Isaiev, Ukraine). It keeps RustConn's connection engine and command-line tool and
replaces the GTK4 interface. It was modified in 2026 by the Putter project and is not made or endorsed by
RustConn's author.

## Install

Get the packages from the [packages branch](https://github.com/traydenlock/putter/tree/packages). They are for 64-bit
Intel and AMD computers. Putter needs a Vulkan driver, which desktops usually have. Without a graphics card, install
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

**Windows 11 and macOS**

Open the newest run of [Windows and macOS builds](https://github.com/traydenlock/putter/actions/workflows/desktop-builds.yml)
while signed in to GitHub and take `Putter-Windows` or `Putter-macOS` from its artifacts.

- Windows 10 (1809) and 11, 64-bit Intel and AMD: run the setup program, or unpack the zip file and start `putter.exe`.
  Putter is not signed, so Windows may say that it protected your PC: choose More info, then Run anyway.
- macOS 12 and later, Apple and Intel processors: open the disk image and drag Putter to Applications. Putter is not
  notarized, so macOS refuses the first start: allow it in System Settings > Privacy & Security > Open Anyway.

See [what differs on Windows and macOS](#what-differs-on-windows-and-macos).

## Settings and passwords

Putter uses RustConn's folders (`~/.config/rustconn`, `~/.local/share/rustconn`) and keyring entries, so
connections made in RustConn appear in Putter. To keep them apart, start it with another folder:

    putter --config-dir ~/.config/putter

The Flatpak keeps its own settings in `~/.var/app/dev.putter.Putter/config/rustconn`.

On Windows the settings are in `%APPDATA%\rustconn` and passwords in the Windows Credential Manager. On macOS they are
in `~/Library/Application Support/rustconn` and the Keychain.

`putter-cli` is RustConn's command-line tool. It works on the same connections.

## Themes

Settings > Interface > Theme (or Themes… in the main menu) changes the interface. "Follow Desktop" takes the
colors and font that Plasma uses now. Settings > Terminal has Konsole's color schemes and others; "Match interface
theme" goes with the interface. The chosen interface theme is in `putter.json` beside RustConn's settings, which
RustConn does not read. A terminal theme that RustConn does not know is shown there as its Dark theme.

## What differs on Windows and macOS

Windows has no:

- MOSH sessions, Midnight Commander for SFTP (WinSCP or FileZilla opens instead), Waypipe, or `pass`
- shared SSH connections, so the monitor and each further tab log in for themselves
- output filters in a terminal
- local printers in RDP sessions

On Windows, serial and Telnet sessions need [PuTTY](https://www.putty.org), and keys go to the SSH agent once the
"OpenSSH Authentication Agent" service is turned on.

macOS has no Waypipe. Telnet, MOSH and serial (picocom) sessions need their programs from Homebrew.

Neither has the one-click downloads under Settings > Clients that exist for Linux only. RDP in the system's FreeRDP
client needs FreeRDP installed; RDP inside Putter needs nothing else.

## Build

    cargo build --release -p putter -p rustconn-cli

Rust 1.95 or later, clang, mold, cmake and gettext, plus the headers of alsa, dbus, fontconfig, libxkbcommon,
openssl and wayland.

Windows needs Visual Studio's C++ build tools, macOS the Xcode command-line tools.

The package recipes are in `packaging/`:

- `packaging/debian/build.sh OUTPUT_DIR` packs a finished build on Ubuntu 24.04.
- `packaging/arch/PKGBUILD`: run `makepkg -si` in a folder that holds it.
- `packaging/flatpak/dev.putter.Putter.yml`: the commands are at its top.
- `packaging/windows/build.sh OUTPUT_DIR` makes the setup program and the zip file.
- `packaging/macos/build.sh OUTPUT_DIR BUILD_DIR...` makes the disk image.
- `packaging/appimage/build.sh` makes an AppImage from an unpacked Arch package, for testing.

## License

GPL-3.0-or-later with the additional terms in `NOTICE`. Icons: Lucide (ISC). Icon names: Font Awesome.
Color schemes: see `packaging/data/LICENSE-COLOR-SCHEMES`.
