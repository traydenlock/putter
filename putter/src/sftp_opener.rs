//! Which app "Open SFTP" starts on Windows and macOS.

use std::path::PathBuf;
use std::process::Command;

/// An app that opens `sftp://` addresses.
pub struct SftpClient {
    pub name: &'static str,
    pub path: PathBuf,
}

impl SftpClient {
    /// The command that opens `uri` in this app.
    #[must_use]
    pub fn command(&self, uri: &str) -> Command {
        // FileZilla takes an address only on its command line, which `open`
        // does not pass on when it runs already.
        if cfg!(target_os = "macos") && self.name != "FileZilla" {
            let mut cmd = Command::new("open");
            cmd.args(["-a", self.name, uri]);
            return cmd;
        }
        let mut cmd = Command::new(&self.path);
        cmd.arg(uri);
        cmd
    }
}

/// The first installed one.
#[cfg(target_os = "macos")]
#[must_use]
pub fn installed_client() -> Option<SftpClient> {
    const APPS: [(&str, &str, &str); 4] = [
        ("Cyberduck", "Cyberduck.app", "Cyberduck"),
        ("Transmit", "Transmit.app", "Transmit"),
        ("ForkLift", "ForkLift.app", "ForkLift"),
        ("FileZilla", "FileZilla.app", "filezilla"),
    ];
    APPS.iter().find_map(|&(name, bundle, exe)| {
        let path = rustconn_core::which::find_macos_app(&[(bundle, exe)])?;
        Some(SftpClient { name, path })
    })
}

/// The first installed one.
#[cfg(windows)]
#[must_use]
pub fn installed_client() -> Option<SftpClient> {
    ["WinSCP", "FileZilla"].into_iter().find_map(|name| {
        let path = rustconn_core::which::find_in_path(name)?;
        Some(SftpClient { name, path })
    })
}
