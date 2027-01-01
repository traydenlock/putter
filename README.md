# Putter packages

Linux packages are version 0.31.0-5, Windows and macOS packages 0.31.0. All are for 64-bit Intel and AMD
computers; the macOS one is for Apple processors too. The source is on the
[main branch](https://github.com/traydenlock/putter), commit `037b88b`.

| System | File | Install |
| --- | --- | --- |
| Debian 13, Ubuntu 24.04 and later | [putter_0.31.0-5_amd64.deb](https://github.com/traydenlock/putter/raw/packages/putter_0.31.0-5_amd64.deb) | `sudo apt install ./putter_0.31.0-5_amd64.deb` |
| Arch Linux | [putter-0.31.0-5-x86_64.pkg.tar.zst](https://github.com/traydenlock/putter/raw/packages/putter-0.31.0-5-x86_64.pkg.tar.zst) | `sudo pacman -U putter-0.31.0-5-x86_64.pkg.tar.zst` |
| Any, with Flathub set up | [putter-0.31.0-5-x86_64.flatpak](https://github.com/traydenlock/putter/raw/packages/putter-0.31.0-5-x86_64.flatpak) | `flatpak install --user putter-0.31.0-5-x86_64.flatpak` |
| Windows 10 (1809) and 11 | [Putter-0.31.0-windows-x64-setup.exe](https://github.com/traydenlock/putter/raw/packages/Putter-0.31.0-windows-x64-setup.exe) | Run it |
| Windows, without installing | [Putter-0.31.0-windows-x64.zip](https://github.com/traydenlock/putter/raw/packages/Putter-0.31.0-windows-x64.zip) | Unpack it and start `putter.exe` |
| macOS 12 and later | [Putter-0.31.0-macos.dmg](https://github.com/traydenlock/putter/raw/packages/Putter-0.31.0-macos.dmg) | Open it and drag Putter to Applications |

The Windows and macOS packages are not signed. On the first start, choose More info, then Run anyway on Windows, and
allow Putter in System Settings > Privacy & Security > Open Anyway on macOS. They are built from commit `55c27eb`,
which has the same application code.

To check a download, run `sha256sum -c --ignore-missing SHA256SUMS` beside it.
