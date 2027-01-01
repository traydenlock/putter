//! Starts a session's command on a Windows pseudo-console (ConPTY). The same
//! interface as `pty_spawn.rs`, which does this on Linux and macOS.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// A child process running on a pseudo-console that the caller owns.
pub struct SpawnedChild {
    /// Process id, needed to end the process when the tab closes.
    pub pid: u32,
    /// The console: the child's output arrives here and its input goes in.
    pub master: Box<dyn MasterPty + Send>,
}

/// Why a session's command could not be started.
#[derive(Debug, thiserror::Error)]
pub enum SpawnError {
    /// The executable is not installed, or not on the session's `PATH`.
    #[error("command not found")]
    NotFound,
    /// The console or the process could not be made.
    #[error("{0}")]
    Failed(String),
}

impl SpawnError {
    /// Returns whether the failure was a missing executable.
    #[must_use]
    pub const fn is_not_found(&self) -> bool {
        matches!(self, Self::NotFound)
    }
}

type Children = Mutex<HashMap<u32, Box<dyn Child + Send + Sync>>>;

/// Children that [`wait`] has not collected yet.
static CHILDREN: LazyLock<Children> = LazyLock::new(Children::default);

/// Waits for a child to end and returns its exit code.
pub(super) fn wait(pid: u32) -> Option<u32> {
    let mut child = CHILDREN.lock().ok()?.remove(&pid)?;
    child.wait().ok().map(|s| s.exit_code())
}

/// Starts `argv` on a fresh pseudo-console. See `pty_spawn.rs`.
///
/// # Errors
///
/// Returns [`SpawnError::NotFound`] when `argv[0]` cannot be found, and
/// [`SpawnError::Failed`] for any other failure.
pub fn spawn_on_pty(
    argv: &[&str],
    envv: &[&str],
    working_directory: Option<&str>,
    size: (u16, u16),
) -> Result<SpawnedChild, SpawnError> {
    let failed = |e: anyhow::Error| SpawnError::Failed(format!("{e:#}"));
    let mut script_env = None;
    let argv: Vec<String> = match argv {
        [] => return Err(SpawnError::Failed("argv is empty".to_owned())),
        ["sh" | "/bin/sh", flag @ ("-c" | "-k"), script] => {
            let (mut argv, env) = rustconn_core::shell_command::argv_for(script);
            if *flag == "-k" {
                // The command runs and its shell stays.
                argv.iter_mut().filter(|a| *a == "/c").for_each(|a| *a = "/k".to_owned());
            }
            script_env = env;
            argv
        }
        _ => argv.iter().map(|a| (*a).to_owned()).collect(),
    };
    let program = rustconn_core::which::find_in_path(&argv[0]).ok_or(SpawnError::NotFound)?;

    // Windows runs these through `cmd`, which reads some characters in an
    // argument as its own.
    let batch = program
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if batch && argv[1..].iter().any(|a| a.contains(['"', '%', '&', '|', '<', '>', '^', '\r', '\n'])) {
        let text = "an argument holds a character that this command cannot take";
        return Err(SpawnError::Failed(text.to_owned()));
    }

    let mut cmd = CommandBuilder::new(&program);
    cmd.args(&argv[1..]);
    if !envv.is_empty() {
        cmd.env_clear();
        for (key, value) in envv.iter().filter_map(|e| e.split_once('=')) {
            cmd.env(key, value);
        }
    }
    if let Some((key, value)) = script_env {
        cmd.env(key, value);
    }
    match working_directory {
        Some(dir) => cmd.cwd(dir),
        None => {
            if let Some(home) = dirs::home_dir() {
                cmd.cwd(home);
            }
        }
    }

    let (rows, cols) = size;
    let pair = native_pty_system()
        .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
        .map_err(failed)?;
    let child = pair.slave.spawn_command(cmd).map_err(failed)?;
    let pid = child
        .process_id()
        .ok_or_else(|| SpawnError::Failed("the process has ended".to_owned()))?;
    if let Ok(mut all) = CHILDREN.lock() {
        all.insert(pid, child);
    }
    tracing::info!(command = %program.display(), pid, "Session command spawned on its own console");
    Ok(SpawnedChild { pid, master: pair.master })
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::test;

    use super::super::pty_relay::PtyRelay;
    use super::*;

    fn output_of(argv: &[&str]) -> (String, Option<u32>) {
        let child = spawn_on_pty(argv, &[], None, (24, 80)).expect("spawn");
        let (relay, output) = PtyRelay::start(child.master, (24, 80)).expect("relay");
        // The console asks for the cursor position before it shows anything.
        relay.write_input(b"\x1b[1;1R");
        let code = wait(child.pid);
        std::thread::sleep(std::time::Duration::from_millis(500));
        drop(relay);
        let mut seen = String::new();
        while let Ok(chunk) = output.try_recv() {
            seen.push_str(&String::from_utf8_lossy(&chunk));
        }
        (seen, code)
    }

    #[test]
    fn a_command_runs_on_a_console() {
        let (seen, code) = output_of(&["cmd.exe", "/c", "echo", "hello-from-cmd"]);
        assert!(seen.contains("hello-from-cmd"), "{seen:?}");
        assert_eq!(code, Some(0));
    }

    #[test]
    fn a_script_runs_in_the_shell() {
        let (seen, code) = output_of(&["sh", "-c", "echo one && echo \"two  2\" && exit 7"]);
        assert!(seen.contains("one") && seen.contains("two  2"), "{seen:?}");
        assert_eq!(code, Some(7));
    }

    #[test]
    fn a_missing_program_is_reported_as_such() {
        let e = spawn_on_pty(&["putter-no-such-program"], &[], None, (24, 80)).err();
        assert!(e.is_some_and(|e| e.is_not_found()));
    }
}
