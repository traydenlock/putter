//! Ends the process behind a session, with everything it started. The same
//! interface as `child_teardown.rs`, which does this on Linux and macOS.

use std::process::{Child, Command, Stdio};

fn kill_tree(pid: i32) -> Option<Child> {
    Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .inspect_err(|e| tracing::warn!(%e, pid, "could not end a session's process"))
        .ok()
}

/// Ends a session's process and its children without waiting for it.
pub(super) fn terminate_child_group(pid: i32) {
    if let Some(mut killer) = kill_tree(pid) {
        std::thread::spawn(move || killer.wait());
    }
}

/// Ends every listed process and its children before returning.
pub(super) fn terminate_child_groups_blocking(pids: &[i32]) {
    let killers: Vec<Child> = pids.iter().filter_map(|pid| kill_tree(*pid)).collect();
    for mut killer in killers {
        let _ = killer.wait();
    }
}
