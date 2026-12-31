//! Which app "Open SFTP" starts.

/// What "Open SFTP" starts: the app the desktop registered for `sftp://`, else
/// the first known SFTP client on `PATH`.
#[must_use]
pub fn linux_client() -> Option<rustconn_core::sftp::LinuxSftpClient> {
    rustconn_core::sftp::resolve_linux_sftp_client(
        rustconn_core::flatpak::is_flatpak(),
        system_handler(),
        rustconn_core::which::find_in_path,
    )
}

fn system_handler() -> Option<rustconn_core::sftp::SystemSftpHandler> {
    let out = std::process::Command::new("xdg-mime")
        .args(["query", "default", "x-scheme-handler/sftp"])
        .output()
        .ok()?;
    let id = String::from_utf8(out.stdout).ok()?.trim().to_string();
    if id.is_empty() {
        return None;
    }
    let data_home = std::env::var("XDG_DATA_HOME").ok().or_else(|| {
        std::env::var("HOME").ok().map(|h| format!("{h}/.local/share"))
    });
    let dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    let text = data_home
        .iter()
        .map(String::as_str)
        .chain(dirs.split(':'))
        .find_map(|d| std::fs::read_to_string(format!("{d}/applications/{id}")).ok())?;
    parse_desktop_entry(&text)
}

fn parse_desktop_entry(text: &str) -> Option<rustconn_core::sftp::SystemSftpHandler> {
    let entry = text.split("[Desktop Entry]").nth(1)?;
    let entry = entry.split("\n[").next()?;
    let get = |key: &str| {
        entry.lines().find_map(|l| l.strip_prefix(key)?.trim_start().strip_prefix('=').map(str::trim))
    };
    Some(rustconn_core::sftp::SystemSftpHandler {
        name: get("Name")?.to_string(),
        argv: shell_words::split(get("Exec")?).ok()?,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_handler_from_its_desktop_entry() {
        let h = super::parse_desktop_entry(
            "[Desktop Entry]\nName=Files\nName[de]=Dateien\nExec=nautilus --new-window %U\n[Desktop Action x]\nName=No\n",
        )
        .unwrap();
        assert_eq!(h.name, "Files");
        assert_eq!(h.argv, ["nautilus", "--new-window", "%U"]);
    }
}
