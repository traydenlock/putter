//! RDP sessions that run in a FreeRDP window of their own.
use std::cell::RefCell;
use std::process::Child;
use std::rc::Rc;

use thiserror::Error;
use uuid::Uuid;

use crate::glib;
use crate::i18n::{i18n, i18n_f};

/// Error type for embedding operations
#[derive(Debug, Clone, Error)]
pub enum EmbeddingError {
    /// Embedding not supported on Wayland
    #[error("Embedding not supported on Wayland for {protocol}")]
    WaylandNotSupported {
        /// The protocol that doesn't support embedding
        protocol: String,
    },
    /// Failed to get window ID for embedding
    #[error("Failed to get window ID for embedding")]
    WindowIdNotAvailable,
    /// Client process failed to start
    #[error("Failed to start client process: {0}")]
    ProcessStartFailed(String),
    /// No FreeRDP 3 client is installed. Carries the version of the FreeRDP
    /// that was refused — FreeRDP 2 — when one was found (issue #351).
    #[error("No supported FreeRDP client is installed (Putter needs FreeRDP 3)")]
    NoSupportedFreeRdp(Option<rustconn_core::protocol::FreeRdpVersion>),
    /// Client exited unexpectedly
    #[error("Client exited with code {code}")]
    ClientExited {
        /// The exit code
        code: i32,
    },
}

/// The three mutually-exclusive outcomes of a tabless external RDP launch.
///
/// Grouped into one struct because they always travel together and a bare list
/// of three closures on [`RdpLauncher::start`] reads as noise at the call site.
/// Exactly one fires per launch: an early failure, a changed certificate the
/// user must decide on, or a session that survived the early window and is handed
/// to the shared registry.
pub struct RdpLaunchCallbacks {
    /// Fired with a user-facing message when the client fails shortly after launch.
    pub on_early_failure: Box<dyn FnOnce(String) + 'static>,
    /// Fired with `(host, port, message)` when FreeRDP reports a changed
    /// certificate; the caller shows a confirmation dialog. (#324)
    pub on_cert_changed: Box<dyn FnOnce(String, u16, String) + 'static>,
    /// Fired once the session survives the early window; the caller hands the
    /// spawned child to the external-session registry here.
    pub on_connected: Box<dyn FnOnce() + 'static>,
}

/// Parameters for the early failure watcher
struct WatchParams {
    host: String,
    port: u16,
    ignore_certificate: bool,
}

/// The tab that stands for a session in another window: its process and the
/// line that says how it is doing.
#[derive(Clone, Default)]
pub struct ExternalTab {
    pub id: Uuid,
    pub process: Rc<RefCell<Option<Child>>>,
    pub status: Rc<RefCell<String>>,
}

#[derive(Clone)]
struct Controls(Rc<RefCell<String>>);
impl Controls {
    fn set_status(&self, s: &str) {
        *self.0.borrow_mut() = s.to_string();
        crate::ui::refresh();
    }
}

impl ExternalTab {
    pub fn new() -> Self {
        Self { id: Uuid::new_v4(), ..Self::default() }
    }
    fn set_status(&self, s: &str) {
        Controls(self.status.clone()).set_status(s);
    }
    fn set_process(&self, c: Child) {
        *self.process.borrow_mut() = Some(c);
    }
    pub fn process_handle(&self) -> Rc<RefCell<Option<Child>>> {
        self.process.clone()
    }
}

pub struct RdpLauncher;

impl RdpLauncher {
    /// Starts an RDP session in an external FreeRDP window.
    ///
    /// Every connection parameter comes from `config`, and the argument list is
    /// built by [`rustconn_core::protocol::build_freerdp_args`] — the same
    /// builder the embedded client's FreeRDP fallback uses. This function used
    /// to assemble its own list from fifteen loose parameters, and being the
    /// older of the two it had drifted: it emitted no `/gateway:` at all, so a
    /// connection behind an RD Gateway dialled the target host directly, and it
    /// passed the user's custom arguments through unfiltered, so a stray `/p:`
    /// aborted the launch instead of being dropped.
    ///
    /// One of [`RdpLaunchCallbacks`] fires on the main loop per launch: an early
    /// failure with a user-facing message, a changed certificate the user must
    /// accept or reject, or a surviving session handed to the registry. The
    /// spawned child stays in `tab`'s handle until one of the first two resolves
    /// or `on_connected` fires — so the changed-certificate decision (#324) is
    /// made while this watcher, not the registry's exit-only poll, owns it.
    ///
    /// # Errors
    /// Returns [`EmbeddingError::NoSupportedFreeRdp`] if no FreeRDP 3 client is
    /// installed, or an error if the process fails to spawn. Early post-spawn
    /// failures are reported asynchronously through `callbacks` instead, so the
    /// GTK main loop is never blocked.
    pub fn start(
        tab: &ExternalTab,
        config: &rustconn_core::protocol::FreeRdpConfig,
        callbacks: RdpLaunchCallbacks,
    ) -> Result<(), EmbeddingError> {
        use secrecy::ExposeSecret;
        use std::process::{Command, Stdio};

        let RdpLaunchCallbacks {
            on_early_failure,
            on_cert_changed,
            on_connected,
        } = callbacks;

        // Honour the connection's explicit FreeRDP client choice, falling back
        // to auto-detection when it is unavailable (issue #340). Shares the one
        // resolver with the embedded-widget launcher rather than keeping this
        // path's own candidate list, and with it the FreeRDP 3 requirement:
        // FreeRDP 2 rejects the `/args-from:` command line below (issue #351).
        // Runs on the main thread; each version probe is bounded and cached.
        let selection = crate::embedded_rdp::detect::resolve_freerdp_binary(
            config.client_override.as_deref(),
            config.is_remote_app(),
            None,
        );
        let binary = match selection {
            rustconn_core::protocol::FreeRdpSelection::Supported(binary) => binary,
            refused => {
                return Err(EmbeddingError::NoSupportedFreeRdp(
                    refused.unsupported_version(),
                ));
            }
        };

        // A Flatpak host client comes back as `host:<name>`; keep the marker
        // for logging but spawn through `flatpak-spawn --host` with the bare
        // name (mirrors the embedded-widget launcher).
        let (actual_binary, via_host) = binary
            .strip_prefix("host:")
            .map_or_else(|| (binary.clone(), false), |bare| (bare.to_string(), true));

        let host = config.host.as_str();

        // Forgetting the stored certificate is a local side effect rather than
        // an argument, so it stays here instead of in the shared builder. It goes
        // through the shared helper: this used to be a second copy of the same
        // logic, and it kept the substring match (`line.contains("host port")`)
        // that the helper was written to replace, so `db.example.com` also
        // dropped `my-db.example.com` — and it never looked in `freerdp3/`.
        if config.ignore_certificate {
            crate::embedded_rdp::cert::remove_known_certificate(host, config.port);
        }

        // Connection arguments are written to a guarded file so credentials
        // never appear in the FreeRDP process argument vector.
        let mut plain_args = rustconn_core::protocol::build_freerdp_args(config);

        // SDL-FreeRDP draws its certificate prompt in its own SDL window and
        // never prints the "Certificate … has changed!!!" banner to stdout, so
        // the watcher below would have nothing to read. Force the console
        // callback so it behaves like xfreerdp3 (prints the report to stdout,
        // reads the answer from stdin). Shares the detection helper with the
        // embedded-widget launcher rather than repeating it. (#324)
        if crate::embedded_rdp::launcher::is_sdl_freerdp_binary(&actual_binary) {
            plain_args.push("+force-console-callbacks".to_string());
        }

        let password = config
            .password
            .as_ref()
            .filter(|value| !value.expose_secret().is_empty());
        let mut secret_args = Vec::new();
        if let Some(password) = password {
            secret_args.push(("p", password));
        }
        // Log the binary and the full plain argument vector. The password is
        // written to the args file, never into `plain_args`, so this is safe to
        // log — and it is the only record of exactly which options FreeRDP was
        // asked to parse. Without it, a client that rejects one option leaves
        // nothing but the opaque "Unexpected keyword" in the log, and no way to
        // tell which option (issue #339). The embedded-widget launcher already
        // logs its argv; this tabless path did not.
        tracing::debug!(
            protocol = "rdp",
            binary = %binary,
            host = %host,
            port = config.port,
            args = ?plain_args,
            "[FreeRDP] Launching external client (tabless)"
        );

        let prepared_args = crate::embedded_rdp::SafeFreeRdpLauncher::prepare_args_file(
            &actual_binary,
            &plain_args,
            &secret_args,
        )
        .map_err(|error| EmbeddingError::ProcessStartFailed(error.to_string()))?;

        // Spawn directly, or via `flatpak-spawn --host` when the resolved client
        // lives on the Flatpak host (issue #340).
        let mut cmd = if via_host {
            let mut c = Command::new("flatpak-spawn");
            c.args(["--host", "--watch-bus", &actual_binary]);
            c
        } else {
            Command::new(&actual_binary)
        };
        cmd.arg(prepared_args.argument());

        // Never block on a prompt nobody can answer. On a changed certificate
        // FreeRDP asks "Do you trust the above certificate? (Y/T/N)" and reads
        // stdin; inherited from a terminal it blocks forever, which is exactly
        // how #324 presented ("no errors, no warnings, no connection"). With
        // stdin at `/dev/null` it reads EOF, declines, and exits with a
        // certificate error the watcher can classify — after the banner has
        // been captured from stdout below and turned into a GUI dialog. (#324)
        cmd.stdin(Stdio::null());

        // Capture stderr for error detection.
        cmd.stderr(Stdio::piped());

        // Capture stdout too: FreeRDP prints the whole certificate report — the
        // changed-certificate banner and both thumbprints — to stdout with plain
        // `printf`, while only the `ERRCONNECT_*` codes go to stderr. Reading
        // stderr alone is why this path never noticed a changed certificate. (#324)
        cmd.stdout(Stdio::piped());

        match cmd.spawn() {
            Ok(mut child) => {
                prepared_args.retain_for_post_spawn_parse();

                // Drain stdout on a background thread into a shared buffer so the
                // watcher can spot the changed-certificate banner while the client
                // is still running (it prints the banner, then waits on stdin).
                let stdout_lines: crate::embedded_rdp::StdoutLines =
                    std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                if let Some(stdout) = child.stdout.take() {
                    let lines = std::sync::Arc::clone(&stdout_lines);
                    std::thread::spawn(move || {
                        use std::io::{BufRead, BufReader};
                        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                            let trimmed = line.trim();
                            if !trimmed.is_empty()
                                && let Ok(mut buf) = lines.lock()
                            {
                                buf.push(trimmed.to_owned());
                            }
                        }
                    });
                }

                tab.set_process(child);
                tab.set_status(&i18n_f("Connecting to {}…", &[host]));
                Self::watch_early_failure(
                    tab,
                    WatchParams {
                        host: host.to_string(),
                        port: config.port,
                        ignore_certificate: config.ignore_certificate,
                    },
                    stdout_lines,
                    on_early_failure,
                    on_cert_changed,
                    on_connected,
                );
                Ok(())
            }
            Err(e) => Err(EmbeddingError::ProcessStartFailed(e.to_string())),
        }
    }

    /// Watches a freshly spawned FreeRDP process for immediate failures
    /// (certificate errors, auth failures) without blocking the GTK main loop.
    ///
    /// FreeRDP exits within ~1s on such errors; the 1500ms window (6 ticks ×
    /// 250ms) matches the blocking detection delay this replaces. It is shorter
    /// than the 2s session monitor in `rdp_vnc.rs`, so an early failure is
    /// always reported here first: the child is taken out of the shared handle,
    /// which makes the session monitor stop without double-closing the tab.
    ///
    /// Also watches `stdout_lines` for the changed-certificate banner. FreeRDP
    /// prints that banner and then waits on stdin, so it never surfaces as an
    /// exit; the watcher must notice the banner, stop the client, and hand the
    /// trust decision to a GUI dialog through `on_cert_changed`. This is the
    /// tabless-path counterpart of the embedded widget's watchdog. (#324)
    fn watch_early_failure(
        tab: &ExternalTab,
        params: WatchParams,
        stdout_lines: crate::embedded_rdp::StdoutLines,
        on_early_failure: Box<dyn FnOnce(String) + 'static>,
        on_cert_changed: Box<dyn FnOnce(String, u16, String) + 'static>,
        on_connected: Box<dyn FnOnce() + 'static>,
    ) {
        // A changed certificate makes FreeRDP refuse the TLS handshake and print
        // its banner well inside this window, then wait on stdin; the stdout
        // check below catches it before the process is handed to the registry.
        const EARLY_FAILURE_TICKS: u32 = 6;

        let process = tab.process_handle();
        let controls = Controls(tab.status.clone());
        let host = params.host;
        let mut on_failure = Some(on_early_failure);
        let mut on_cert = Some(on_cert_changed);
        let ignore_certificate = params.ignore_certificate;
        let mut on_connected = Some(on_connected);
        let mut ticks = 0u32;

        glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
            ticks += 1;
            let mut guard = process.borrow_mut();
            let Some(child) = guard.as_mut() else {
                // Process was taken (user disconnected) — nothing to watch.
                return glib::ControlFlow::Break;
            };

            // A changed certificate stalls the client on a stdin prompt rather
            // than exiting, so check the captured stdout before try_wait.
            let certificate_changed = {
                let lines = stdout_lines.lock().unwrap_or_else(|e| e.into_inner());
                crate::embedded_rdp::connection::reports_changed_certificate(&lines.join(" "))
            };
            if certificate_changed {
                tracing::info!(
                    protocol = "rdp",
                    %host,
                    port = params.port,
                    "[FreeRDP] Server certificate changed — stopping the client and asking the user"
                );
                let message =
                    crate::embedded_rdp::connection::certificate_changed_message(&stdout_lines);
                // Take the child so the session monitor sees an empty handle and
                // stops without reporting an error over the dialog.
                if let Some(mut child) = guard.take() {
                    let _ = child.kill();
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
                drop(guard);
                if let Some(callback) = on_cert.take() {
                    callback(host.clone(), params.port, message);
                }
                return glib::ControlFlow::Break;
            }

            match child.try_wait() {
                Ok(Some(status)) if !status.success() => {
                    // Early exit with error — take the child so the session
                    // monitor sees an empty handle and stops silently.
                    let error_msg = guard
                        .take()
                        .and_then(|mut child| child.stderr.take())
                        .and_then(|stderr| {
                            use std::io::Read;
                            let mut buf = String::new();
                            let mut reader = std::io::BufReader::new(stderr);
                            reader.read_to_string(&mut buf).ok()?;
                            Some(buf)
                        })
                        .unwrap_or_default();
                    drop(guard);

                    let user_error = Self::parse_freerdp_error(&error_msg, ignore_certificate);
                    if let Some(callback) = on_failure.take() {
                        callback(user_error);
                    }
                    glib::ControlFlow::Break
                }
                Ok(Some(_)) => {
                    // Exited cleanly right away — the session monitor closes the tab.
                    glib::ControlFlow::Break
                }
                Ok(None) if ticks >= EARLY_FAILURE_TICKS => {
                    // Survived the early window with no changed-certificate
                    // banner. A changed certificate makes FreeRDP refuse the TLS
                    // handshake within this window (it prints the banner and
                    // waits, which the check above catches), so a live process
                    // here is a real session. Hand ownership to the shared
                    // registry now — deferred until this point precisely so the
                    // watcher, not the registry, owns the child while the
                    // certificate decision is still open.
                    drop(guard);
                    controls.set_status(&i18n_f("Connected to {}", &[&host]));
                    if let Some(callback) = on_connected.take() {
                        callback();
                    }
                    glib::ControlFlow::Break
                }
                Ok(None) => glib::ControlFlow::Continue,
                Err(_) => glib::ControlFlow::Break,
            }
        });
    }

    /// Parses FreeRDP stderr output to extract a user-friendly error message.
    ///
    /// `ignore_certificate` is the connection's current setting: when it is
    /// already on, a TLS failure is not about an untrusted certificate, so the
    /// message must not tell the user to enable a toggle that is already set
    /// (issue #339). A legacy server (e.g. Windows 2008 R2) that only speaks the
    /// old RDP security layer surfaces the same TLS error, and switching the
    /// security layer to RDP is the real fix there.
    fn parse_freerdp_error(stderr: &str, ignore_certificate: bool) -> String {
        // FreeRDP's command-line parser (winpr) rejects an option it does not
        // recognise with "Unexpected keyword", printed before it ever reaches
        // the server. The bare string is meaningless to a user, and it names a
        // client/argument mismatch rather than anything about the connection —
        // so it gets its own, actionable message that points at the installed
        // FreeRDP version and names the rejected option when winpr reported it
        // (issue #339). The debug log in `start` carries the full argument list.
        if stderr.contains("Unexpected keyword") {
            return match Self::rejected_freerdp_option(stderr) {
                Some(option) => i18n_f(
                    "The installed FreeRDP client rejected the option '{}'. Your FreeRDP version may be too old for it; update FreeRDP or report this at the RustConn issue tracker.",
                    &[&option],
                ),
                None => i18n(
                    "The installed FreeRDP client rejected one of the connection options. Your FreeRDP version may be too old; update FreeRDP or report this at the RustConn issue tracker.",
                ),
            };
        }
        if stderr.contains("certificate not trusted")
            || stderr.contains("ERRCONNECT_TLS_CONNECT_FAILED")
        {
            if stderr.contains("NEW HOST IDENTIFICATION") || stderr.contains("has changed") {
                return i18n(
                    "RDP certificate has changed. Enable 'Accept Certificate' or accept the new certificate.",
                );
            }
            // With certificate checking already bypassed, a TLS failure is not
            // about trust. A legacy server (e.g. Windows 2008 R2) that only
            // offers the old RDP security layer fails the TLS handshake the same
            // way, and setting the security layer to RDP is what fixes it. Do
            // not tell the user to enable a setting that is already on (#339).
            if ignore_certificate {
                return i18n(
                    "TLS handshake failed. For a legacy server (e.g. Windows 2008 R2), set the security layer to RDP in connection settings.",
                );
            }
            return i18n(
                "TLS certificate verification failed. Enable 'Accept Certificate' in connection settings, or set the security layer to RDP for a legacy server.",
            );
        }
        if stderr.contains("ERRCONNECT_CONNECT_CANCELLED")
            || stderr.contains("nla_client_setup_identity")
        {
            return "NLA authentication failed. Check username/password or disable NLA."
                .to_string();
        }
        if stderr.contains("ERRCONNECT_CONNECT_TRANSPORT_FAILED") {
            return "Connection refused. Check host and port.".to_string();
        }
        if stderr.contains("ERRCONNECT_DNS_NAME_NOT_FOUND") {
            return "Host not found. Check the hostname.".to_string();
        }
        // Fallback: return last ERROR line or generic message
        stderr
            .lines()
            .rev()
            .find(|line| line.contains("[ERROR]"))
            .map(|line| {
                // Extract the message part after the last ]:
                line.rsplit("]: ").next().unwrap_or(line).trim().to_string()
            })
            .unwrap_or_else(|| "FreeRDP exited with error (exit code non-zero)".to_string())
    }

    /// Extracts the option winpr rejected from an "Unexpected keyword" line.
    ///
    /// FreeRDP prints `Failed at index N [-<option>]: Unexpected keyword`. The
    /// offending option is in the *last* `[...]` on the line — the wLog prefix
    /// contributes earlier brackets — carried with a leading `-`, `+`, or `/`.
    /// Returns the option name without that sigil, or `None` when the line does
    /// not carry the bracketed form (older wLog builds omit it).
    fn rejected_freerdp_option(stderr: &str) -> Option<String> {
        let line = stderr
            .lines()
            .find(|line| line.contains("Unexpected keyword"))?;
        // Take the content of the last `[...]` pair: split on the final `[`,
        // then keep everything before the closing `]`.
        let after_last_open = line.rsplit_once('[')?.1;
        let inner = after_last_open.split(']').next()?;
        // Treat it as an option only when it carries an option sigil; otherwise
        // the last bracket is the wLog component tag (e.g. `com.winpr.commandline`).
        if !inner.starts_with(['-', '+', '/']) {
            return None;
        }
        let name = inner.trim_start_matches(['-', '+', '/']).trim();
        (!name.is_empty()).then(|| name.to_string())
    }
}
