//! Password helpers on Windows, where `ssh` cannot run a shell script.
//!
//! `putter-cli` takes the scripts' part. Where the other systems pass a
//! script's path along, Windows passes `<putter-cli>?<variable>?<kind>`, which
//! no file can be named: the variable holds the path of the secret file, and
//! the kind says which prompts get it. [`vars`] turns that into the
//! environment of an `ssh`, and [`answer`] is what `putter-cli` then runs.
//!
//! `putter-cli` is also the `env` that the jump-host commands begin with, see
//! [`run_env`].
#![cfg_attr(
    not(any(windows, test)),
    allow(dead_code, reason = "used on Windows, tested everywhere")
)]

use std::io::Write;
use std::path::{Path, PathBuf};

/// Tells `putter-cli` to answer a prompt: `<variable>?<kind>`.
const MODE_VAR: &str = "_PUTTER_ASKPASS";

/// The first argument that makes `putter-cli` act as `env`.
pub const ENV_COMMAND: &str = "__env";

/// Which prompts a helper answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Prompts for an account's password.
    Account,
    /// Every prompt.
    Any,
    /// Every prompt, but one time only.
    Once,
    /// The passphrase prompt of one key, one time only.
    Key,
}

const KINDS: [(Kind, &str); 4] = [
    (Kind::Account, "account"),
    (Kind::Any, "any"),
    (Kind::Once, "once"),
    (Kind::Key, "key"),
];

/// The variable that names the key of [`Kind::Key`].
pub const KEY_PATH_VAR: &str = "_RC_KEY_PASSPHRASE_FOR";

/// `putter-cli`, which is beside the running program, or is that program.
#[must_use]
pub fn cli() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let named = |name: &str| exe.with_file_name(name);
    ["putter-cli.exe", "rustconn-cli.exe"]
        .into_iter()
        .map(named)
        .find(|p| p.is_file())
        .unwrap_or_else(|| named("putter-cli.exe"))
}

/// What stands in for a script's path.
#[must_use]
pub fn helper(variable: &str, kind: Kind) -> PathBuf {
    let name = KINDS.iter().find(|k| k.0 == kind).map_or("", |k| k.1);
    PathBuf::from(format!("{}?{variable}?{name}", cli().display()))
}

/// The variables that make `ssh` use `script` for every prompt.
#[must_use]
pub fn vars(script: &Path) -> Vec<(&'static str, String)> {
    let text = script.to_string_lossy();
    let mut vars = vec![("SSH_ASKPASS_REQUIRE", "force".to_owned())];
    match text.split_once('?') {
        Some((program, mode)) => {
            vars.insert(0, ("SSH_ASKPASS", program.to_owned()));
            vars.push((MODE_VAR, mode.to_owned()));
        }
        None => vars.insert(0, ("SSH_ASKPASS", text.into_owned())),
    }
    vars
}

fn answers(kind: Kind, prompt: &str, key: Option<&str>) -> bool {
    match kind {
        Kind::Any | Kind::Once => true,
        Kind::Account => crate::connection::looks_like_password_prompt(prompt),
        Kind::Key => key.filter(|k| !k.is_empty()).is_some_and(|key| {
            let short: String = key.chars().take(100).collect();
            [
                format!("Enter passphrase for key '{key}':"),
                format!("Enter passphrase for key '{short}':"),
                format!("Enter passphrase for {key}:"),
            ]
            .iter()
            .any(|p| prompt.starts_with(p.as_str()))
        }),
    }
}

/// Answers the prompt of an `ssh` that started this process as its helper.
///
/// Returns the exit code, or `None` when the process is not a helper.
#[must_use]
pub fn answer() -> Option<i32> {
    let mode = std::env::var(MODE_VAR).ok()?;
    // `ssh` passes the prompt alone; a command of the user's has more to say.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == ENV_COMMAND) {
        return None;
    }
    let reply = || {
        let (variable, kind) = mode.split_once('?')?;
        let kind = KINDS.iter().find(|k| k.1 == kind)?.0;
        let key = std::env::var(KEY_PATH_VAR).ok();
        if !answers(kind, &args.join(" "), key.as_deref()) {
            return None;
        }
        let file = std::env::var_os(variable).filter(|f| !f.is_empty())?;
        let secret = zeroize::Zeroizing::new(std::fs::read(&file).ok()?);
        if matches!(kind, Kind::Once | Kind::Key) {
            if secret.is_empty() {
                return None;
            }
            std::fs::write(&file, b"").ok()?;
        }
        let mut out = std::io::stdout();
        out.write_all(&secret).ok()?;
        out.flush().ok()
    };
    Some(i32::from(reply().is_none()))
}

/// Splits `NAME=value`s off a command line, with helper paths taken apart.
/// An empty value removes the variable.
fn split_env(args: &[String]) -> (Vec<(String, String)>, &[String]) {
    let count = args.iter().take_while(|a| a.contains('=')).count();
    let mut vars = Vec::new();
    for (name, value) in args[..count].iter().filter_map(|a| a.split_once('=')) {
        match value.split_once('?') {
            Some((program, mode)) if name == "SSH_ASKPASS" => {
                vars.push((name.to_owned(), program.to_owned()));
                vars.push((MODE_VAR.to_owned(), mode.to_owned()));
            }
            _ => vars.push((name.to_owned(), value.to_owned())),
        }
    }
    (vars, &args[count..])
}

/// Acts as `env NAME=value… command`, if the command line asks for it.
///
/// Returns the command's exit code.
#[must_use]
pub fn run_env() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_none_or(|a| a != ENV_COMMAND) {
        return None;
    }
    let (vars, command) = split_env(&args[1..]);
    let (program, rest) = command.split_first()?;
    let mut cmd = std::process::Command::new(program);
    cmd.args(rest);
    for (name, value) in vars {
        if value.is_empty() {
            cmd.env_remove(name);
        } else {
            cmd.env(name, value);
        }
    }
    // `ssh` ends its `ProxyCommand` by ending this process alone.
    #[cfg(windows)]
    if !putter_os_sys::end_children_with_this_process() {
        tracing::debug!("the jump host's ssh may outlive the session");
    }
    let status = cmd.status();
    Some(status.ok().and_then(|s| s.code()).unwrap_or(127))
}

/// Quotes one argument the way Windows programs take their command line apart.
#[must_use]
pub fn quote(arg: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        out.push(c);
    }
    out.push_str(&"\\".repeat(slashes));
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_becomes_the_variables_of_an_ssh() {
        let v = vars(Path::new(
            "C:\\a b\\putter-cli.exe?_RC_JH_PW_FILE_1?account",
        ));
        assert_eq!(
            v,
            [
                ("SSH_ASKPASS", "C:\\a b\\putter-cli.exe".to_owned()),
                ("SSH_ASKPASS_REQUIRE", "force".to_owned()),
                (MODE_VAR, "_RC_JH_PW_FILE_1?account".to_owned()),
            ]
        );
        assert_eq!(vars(Path::new("/run/x.sh"))[0].1, "/run/x.sh");
    }

    #[test]
    fn each_kind_answers_its_prompts_only() {
        let account = |p| answers(Kind::Account, p, None);
        assert!(account("ann@db's password: "));
        assert!(!account("Enter passphrase for key '/k': "));
        assert!(!account(
            "Are you sure you want to continue connecting (yes/no)? "
        ));
        let key = |p| answers(Kind::Key, p, Some("C:\\k"));
        assert!(key("Enter passphrase for key 'C:\\k': "));
        assert!(!key("ann@db's password: "));
        assert!(!answers(Kind::Key, "Enter passphrase for :", None));
    }

    #[test]
    fn env_takes_helpers_apart_and_keeps_the_command() {
        let args: Vec<String> = ["A=", "SSH_ASKPASS=c.exe?V?any", "ssh", "-o", "X=y"]
            .map(str::to_owned)
            .to_vec();
        let (vars, command) = split_env(&args);
        let vars: Vec<String> = vars.iter().map(|(n, v)| format!("{n}={v}")).collect();
        assert_eq!(vars, ["A=", "SSH_ASKPASS=c.exe", "_PUTTER_ASKPASS=V?any"]);
        assert_eq!(command, ["ssh", "-o", "X=y"]);
    }

    #[test]
    fn quoting_follows_the_windows_rules() {
        assert_eq!(quote("a b"), "\"a b\"");
        assert_eq!(quote("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(quote("C:\\x\\"), "\"C:\\x\\\\\"");
        assert_eq!(quote("\\\""), "\"\\\\\\\"\"");
    }
}
