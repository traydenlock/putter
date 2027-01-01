//! Logs in to a real SSH server on this computer with saved passwords, the way
//! a session does. Runs on Windows and only where `PUTTER_TEST_SSH` names an
//! account, as `user:password`; `putter-cli.exe` must be beside the test.
#![cfg(windows)]

use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustconn_core::jump_route::{JumpHop, JumpRoute, JumpRouteRequest, jump_route};
use rustconn_core::ssh_askpass::{self, AskpassSlot};
use rustconn_core::ssh_tunnel::HopHostKeys;
use secrecy::SecretString;

fn account() -> Option<(String, SecretString)> {
    let value = std::env::var("PUTTER_TEST_SSH").ok()?;
    let (user, password) = value.split_once(':')?;
    Some((user.to_owned(), SecretString::from(password.to_owned())))
}

fn login(hops: usize, target: &str) {
    let Some((user, password)) = account() else {
        return;
    };
    let hops: Vec<JumpHop> = (0..hops)
        .map(|_| JumpHop {
            spec: format!("{user}@127.0.0.1"),
            password: Some(password.clone()),
        })
        .collect();
    let route = jump_route(&JumpRouteRequest {
        hops: &hops,
        first_hop_identity: None,
        target_identity: None,
        deeper_hop_identity: None,
        first_hop_pkcs11: None,
        known_hosts: None,
        hop_host_keys: HopHostKeys::UserConfig,
        target_askpass_allowed: true,
    });
    let script = ssh_askpass::helper_script(AskpassSlot::Target).expect("helper");
    let mut cmd = Command::new("ssh");
    cmd.args(["-v", "-o", "StrictHostKeyChecking=accept-new"]);
    // A session's own sharing options, which must not get in the way here.
    let share = format!(
        "ControlPath={}",
        rustconn_core::ssh_control_path(target, 22)
    );
    cmd.args([
        "-o",
        "ControlMaster=auto",
        "-o",
        "ControlPersist=60",
        "-o",
        &share,
    ]);
    let passwords = match route {
        Some(JumpRoute::ProxyCommand { command, passwords }) => {
            println!("{command}");
            cmd.arg("-o").arg(format!("ProxyCommand={command}"));
            passwords
        }
        Some(JumpRoute::ProxyJump { .. }) => panic!("a password needs a ProxyCommand"),
        None => Vec::new(),
    };
    let (env, files) = ssh_askpass::child_env(&passwords, Some((&password, &script)));
    for entry in &env {
        let (name, value) = entry.split_once('=').expect("an assignment");
        cmd.env(name, value);
    }
    cmd.arg(format!("{user}@{target}")).arg("echo it-works");
    let start = Instant::now();
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("ssh");
    let out = lines(child.stdout.take().expect("piped"), start);
    let errors = lines(child.stderr.take().expect("piped"), start);
    child.wait().expect("wait");
    let ended = start.elapsed();
    let out = out.join().expect("output");
    let errors = errors.join().expect("messages");
    let closed = start.elapsed();
    for file in files {
        let _ = std::fs::remove_file(file);
    }
    println!("ended after {ended:?}, nothing left running after {closed:?}\n{errors}");
    assert!(out.contains("it-works"), "{out}");
    assert!(closed < Duration::from_secs(40), "too slow");
}

/// Collects what a program writes, each line with the time it came.
fn lines(from: impl Read + Send + 'static, start: Instant) -> JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            let _ = writeln!(text, "{:.1} {line}", start.elapsed().as_secs_f32());
        }
        text
    })
}

#[test]
fn a_saved_password_logs_in() {
    login(0, "127.0.0.1");
}

#[test]
fn a_jump_host_gets_its_own_password() {
    login(1, "localhost");
}

#[test]
fn two_jump_hosts_get_their_passwords() {
    login(2, "localhost");
}
