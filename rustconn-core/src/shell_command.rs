//! Runs a command line that the user wrote: `sh -c` on Linux and macOS, `cmd`
//! on Windows.

/// The environment variable that carries the command line to `cmd`.
#[cfg(any(windows, test))]
const SCRIPT_VAR: &str = "PUTTER_COMMAND";

/// The program and arguments that run `script`, and a variable that the
/// process needs with them.
#[must_use]
pub fn argv_for(script: &str) -> (Vec<String>, Option<(String, String)>) {
    #[cfg(windows)]
    {
        // `cmd` has quoting rules of its own, which no argument list survives.
        // It puts a variable's value in place before it reads the line, so the
        // command gets there as it was written.
        // A command with a password refers to it as `!RUSTCONN_PASSWORD!`, which
        // needs `/v:on`.
        let late = if script.contains("!RUSTCONN_PASSWORD!") {
            "/v:on"
        } else {
            "/v:off"
        };
        let args = ["cmd.exe", "/d", late, "/c", "%PUTTER_COMMAND%"];
        let line = expand_percent(script, |name| std::env::var(name).ok());
        (
            args.map(str::to_owned).to_vec(),
            Some((SCRIPT_VAR.to_owned(), line)),
        )
    }
    #[cfg(not(windows))]
    (["sh", "-c", script].map(str::to_owned).to_vec(), None)
}

/// A command that runs `script`.
#[must_use]
pub fn command(script: &str) -> std::process::Command {
    let (argv, env) = argv_for(script);
    let mut cmd = std::process::Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    cmd.envs(env);
    cmd
}

/// Replaces `%NAME%` as `cmd` does; an unknown name stays as it is.
#[cfg(any(windows, test))]
fn expand_percent(line: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let value = rest[1..].find('%').and_then(|end| {
            let name = &rest[1..=end];
            Some((lookup(name).filter(|_| !name.is_empty())?, end + 2))
        });
        if let Some((value, used)) = value {
            out.push_str(&value);
            rest = &rest[used..];
        } else {
            out.push('%');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_names_are_replaced_and_others_stay() {
        let get = |n: &str| (n == "HOME").then(|| "C:\\Users\\ann".to_owned());
        assert_eq!(
            expand_percent("dir %HOME%\\x", get),
            "dir C:\\Users\\ann\\x"
        );
        assert_eq!(
            expand_percent("%NO% 5% %HOME%", get),
            "%NO% 5% C:\\Users\\ann"
        );
        assert_eq!(expand_percent("100%", get), "100%");
        assert_eq!(expand_percent("%%", get), "%%");
    }

    #[test]
    fn a_command_line_runs_as_written() {
        let out = command("echo one && echo \"two  2\"")
            .output()
            .expect("run");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("one") && text.contains("two  2"), "{text:?}");
        assert!(!SCRIPT_VAR.is_empty());
    }
}
