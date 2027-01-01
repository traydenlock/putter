//! One window for all starts: a later start hands its arguments to the running
//! Putter, through a socket, or a named pipe on Windows.

use std::ffi::OsString;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::launch;

/// The arguments of later starts, each with its desktop activation token.
pub type Later = async_channel::Receiver<(Vec<launch::LaunchRequest>, Option<String>)>;

/// Where the running instance listens.
#[cfg(unix)]
pub fn address() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    // On macOS the temporary folder is the user's own.
    let dir = if cfg!(target_os = "macos") { dir.or_else(|| Some(std::env::temp_dir())) } else { dir };
    Some(dir?.join(format!("{}.sock", crate::APP_ID)))
}

/// Where the running instance listens.
#[cfg(windows)]
pub fn address() -> Option<PathBuf> {
    // Pipes are shared by all users of the computer.
    let user = std::env::var("USERNAME").ok()?;
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    Some(PathBuf::from(format!(r"\\.\pipe\{}.{domain}.{user}", crate::APP_ID)))
}

/// Hands the arguments to a running instance. True when there is one.
pub fn hand_over(address: &Path, args: &[OsString]) -> bool {
    #[cfg(unix)]
    let Ok(s) = std::os::unix::net::UnixStream::connect(address) else { return false };
    #[cfg(unix)]
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    #[cfg(windows)]
    let Ok(s) = std::fs::OpenOptions::new().read(true).write(true).open(address) else {
        return false;
    };
    #[cfg(windows)]
    putter_os_sys::allow_others_to_front();
    send(s, args)
}

fn send(mut s: impl Read + Write, args: &[OsString]) -> bool {
    let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let cwd = std::env::current_dir().ok();
    let token = std::env::var("XDG_ACTIVATION_TOKEN").ok();
    let Ok(line) = serde_json::to_string(&(args, cwd, token)) else { return false };
    if s.write_all(format!("{line}\n").as_bytes()).is_err() {
        return false;
    }
    let mut answer = String::new();
    std::io::BufReader::new(s).read_line(&mut answer).is_ok_and(|_| answer.trim() == "ok")
}

/// Reads what a later start sent.
fn requests(line: &str) -> Option<(Vec<launch::LaunchRequest>, Option<String>)> {
    type Sent = (Vec<String>, Option<PathBuf>, Option<String>);
    let (args, cwd, token) = serde_json::from_str::<Sent>(line).ok()?;
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let requests = match launch::parse(&args, cwd.as_deref()) {
        Ok(launch::Invocation::Open(r)) => r,
        _ => vec![],
    };
    Some((requests, token))
}

/// Takes the arguments of later starts.
#[cfg(unix)]
pub fn listen(path: &Path) -> Option<Later> {
    let _ = std::fs::remove_file(path);
    let l = std::os::unix::net::UnixListener::bind(path)
        .inspect_err(|e| tracing::warn!(%e, "later starts can't be handed to this one"))
        .ok()?;
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            if std::io::BufReader::new(&s).read_line(&mut line).is_err() {
                continue;
            }
            let Some(sent) = requests(&line) else { continue };
            let _ = writeln!(&s, "ok");
            if tx.send_blocking(sent).is_err() {
                break;
            }
        }
    });
    Some(rx)
}

/// Takes the arguments of later starts. Call it inside the runtime.
#[cfg(windows)]
pub fn listen(path: &Path) -> Option<Later> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::ServerOptions;
    let name = path.to_path_buf();
    let mut server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&name)
        .inspect_err(|e| tracing::warn!(%e, "later starts can't be handed to this one"))
        .ok()?;
    let (tx, rx) = async_channel::unbounded();
    tokio::spawn(async move {
        loop {
            if server.connect().await.is_err() {
                break;
            }
            // The next one waits for a pipe, so there is always one.
            let Ok(next) = ServerOptions::new().create(&name) else { break };
            let mut s = tokio::io::BufReader::new(std::mem::replace(&mut server, next).take(1 << 20));
            let mut line = String::new();
            let read = tokio::time::timeout(Duration::from_secs(2), s.read_line(&mut line)).await;
            if !matches!(read, Ok(Ok(_))) {
                continue;
            }
            let Some(sent) = requests(&line) else { continue };
            let pipe = s.get_mut().get_mut();
            let _ = pipe.write_all(b"ok\n").await;
            // Closing at once would drop the answer if it has not been read.
            let _ = tokio::time::timeout(Duration::from_secs(2), pipe.read(&mut [0u8; 1])).await;
            if tx.send(sent).await.is_err() {
                break;
            }
        }
    });
    Some(rx)
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::test;

    use super::*;

    #[test]
    fn a_later_start_reaches_the_first() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let _guard = runtime.enter();
        let mut name = address().unwrap_or_else(|| std::env::temp_dir().join("putter")).into_os_string();
        name.push(format!(".test{}", std::process::id()));
        let name = PathBuf::from(name);
        let args = ["putter", "--connect", "db"].map(OsString::from);
        assert!(!hand_over(&name, &args));
        let later = listen(&name).expect("listen");
        for _ in 0..2 {
            assert!(hand_over(&name, &args));
            let (requests, _) = later.recv_blocking().expect("request");
            assert_eq!(requests.len(), 1);
        }
        #[cfg(unix)]
        let _ = std::fs::remove_file(name);
    }
}
