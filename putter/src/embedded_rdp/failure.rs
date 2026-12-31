//! Why an RDP connection failed or needs FreeRDP, in words for the user.
use super::launcher::{StderrLines, StdoutLines};
use super::types::RdpConfig;
use crate::i18n::{i18n, i18n_f};

/// Result of classifying a FreeRDP stderr failure.
///
/// Distinguishes certificate mismatch (which needs a user confirmation dialog)
/// from regular errors (which show a toast).
pub(super) enum FreerdpFailure {
    /// The server certificate changed since the last connection.
    /// The user should be prompted to accept or reject the new certificate.
    CertificateMismatch(String),
    /// A regular connection error (auth, transport, codec, etc.)
    Error(String),
}

/// Lines FreeRDP prints when a stored certificate no longer matches the one the
/// server presented.
///
/// Every entry is a **complete** line: FreeRDP terminates each with a newline, so
/// `BufReader::lines()` yields them while the client is still running. The prompt
/// that follows them — "Do you trust the above certificate? (Y/T/N) " — is
/// deliberately absent. `client_cli_accept_certificate` prints it with no
/// trailing newline and then reads stdin, so a line-oriented reader cannot
/// observe it until EOF, which never arrives while the client waits for an
/// answer. Matching the prompt reads as the obvious choice and can never fire.
/// (#324)
const CERTIFICATE_CHANGED_BANNERS: [&str; 2] = [
    // `!!!Certificate for 172.22.1.1:3389 (RDP-Server) has changed!!!`
    "has changed!!!",
    "does not match the certificate used for previous connections",
];

/// Whether the captured output shows FreeRDP refusing a certificate that no
/// longer matches the stored one.
///
/// Kept separate from the broader matching in [`classify_client_output`] because
/// the watchdog acts on this before the client exits, and that action kills the
/// process — so it may only trigger on a banner that unambiguously means the
/// stored certificate was rejected, never on a warning the client could still
/// recover from.
///
/// `pub(crate)` because the tabless external path (`embedded::RdpLauncher`) runs
/// its own watcher and must recognise the same banner rather than growing a
/// second copy of the pattern list. (#324)
pub(super) fn reports_changed_certificate(joined: &str) -> bool {
    CERTIFICATE_CHANGED_BANNERS
        .iter()
        .any(|banner| joined.contains(banner))
}

/// Extracts the new and previously trusted thumbprints from captured stdout.
///
/// FreeRDP prints a `New Certificate details:` block and then an
/// `Old Certificate details:` block, each carrying one `Thumbprint:` line, so
/// the first two thumbprints in stream order are the new one and the old one.
/// Returns `None` unless both are present, so a caller can fall back to a
/// message that names no fingerprint rather than showing an empty field.
pub(super) fn certificate_thumbprints(lines: &[String]) -> Option<(String, String)> {
    let mut thumbprints = lines
        .iter()
        .filter_map(|line| line.trim().strip_prefix("Thumbprint:"))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let new_thumbprint = thumbprints.next()?;
    let old_thumbprint = thumbprints.next()?;
    Some((new_thumbprint, old_thumbprint))
}

/// Builds the body of the changed-certificate dialog from captured stdout.
///
/// Quotes both thumbprints when FreeRDP reported them: accepting a changed
/// certificate is a trust decision, and it is not one the user can make without
/// seeing what they are being asked to trust.
///
/// `pub(crate)` so the tabless external path can build the identical dialog body
/// from its own captured stdout. (#324)
pub(super) fn certificate_changed_message(stdout_lines: &StdoutLines) -> String {
    let thumbprints = {
        let lines = stdout_lines.lock().unwrap_or_else(|e| e.into_inner());
        certificate_thumbprints(&lines)
    };
    match thumbprints {
        Some((new_thumbprint, old_thumbprint)) => i18n_f(
            "Server certificate has changed since the last connection.\n\nNew fingerprint: {}\nPreviously trusted: {}",
            &[&new_thumbprint, &old_thumbprint],
        ),
        None => i18n("Server certificate has changed since the last connection."),
    }
}

/// Builds the dialog body for a TOFU certificate change reported by the embedded
/// IronRDP client.
///
/// The IronRDP path delivers both SHA-256 fingerprints structured (unlike the
/// FreeRDP path, which scrapes them from stdout), so both are always shown. The
/// wording matches [`certificate_changed_message`] so the two clients present an
/// identical "Certificate changed" dialog. (#324)
pub(super) fn certificate_changed_dialog_body(
    new_fingerprint: &str,
    old_fingerprint: &str,
) -> String {
    i18n_f(
        "Server certificate has changed since the last connection.\n\nNew fingerprint: {}\nPreviously trusted: {}",
        &[&new_fingerprint, &old_fingerprint],
    )
}

/// Joins everything the client has printed so far, across both streams.
///
/// FreeRDP splits its diagnostics: `WLog` writes the `ERRCONNECT_*` codes to
/// stderr, while the certificate report goes to stdout through plain `printf`.
/// Classifying stderr alone therefore missed every certificate failure, which is
/// what made #324 present as "no errors, no warnings, no connection".
pub(super) fn joined_client_output(stderr_lines: &StderrLines, stdout_lines: &StdoutLines) -> String {
    let mut joined = {
        let lines = stderr_lines.lock().unwrap_or_else(|e| e.into_inner());
        lines.join(" ")
    };
    {
        let lines = stdout_lines.lock().unwrap_or_else(|e| e.into_inner());
        if !lines.is_empty() {
            joined.push(' ');
            joined.push_str(&lines.join(" "));
        }
    }
    joined
}

/// Classifies captured FreeRDP output into a user-friendly error message.
///
/// Scans both streams for known FreeRDP failure patterns and returns an
/// appropriate localized message. Falls back to a generic message when the
/// failure reason is unrecognizable.
pub(super) fn classify_freerdp_failure(
    stderr_lines: &StderrLines,
    stdout_lines: &StdoutLines,
    status_str: &str,
) -> FreerdpFailure {
    let joined = joined_client_output(stderr_lines, stdout_lines);
    classify_client_output(&joined, status_str)
}

/// Returns `true` when the client output shows the server dropped the session
/// during the RDP capabilities exchange — the signature of a minimal
/// rdpgfx/AVC-only server such as KRDP refusing the external client (issue #409).
///
/// FreeRDP's transport loop reports the connection state it failed in and the
/// generic run-loop failure separately, so both markers must be present: the
/// `CAPABILITIES_EXCHANGE` state name and `STATE_RUN_FAILED`. Requiring both
/// keeps an unrelated `STATE_RUN_FAILED` (which FreeRDP also logs for a broker
/// redirection or a mid-session transport drop) from being mis-read as this
/// case. The connection and sign-in have already succeeded by this phase, so the
/// earlier, more specific transport and authentication markers are checked ahead
/// of this one in [`classify_client_output`].
pub(super) fn reports_minimal_server_rejection(joined: &str) -> bool {
    joined.contains("CAPABILITIES_EXCHANGE") && joined.contains("STATE_RUN_FAILED")
}

/// Maps joined client output to a failure, split out from the locking so the
/// pattern table is reachable from tests.
pub(super) fn classify_client_output(joined: &str, status_str: &str) -> FreerdpFailure {
    if joined.contains("ERRCONNECT_LOGON_FAILURE")
        || joined.contains("LOGON_FAILURE")
        || joined.contains("ERRCONNECT_AUTHENTICATION_FAILED")
        || joined.contains("nla_recv_pdu")
            && (joined.contains("STATUS_LOGON_FAILURE") || joined.contains("0x00020014"))
    {
        FreerdpFailure::Error(i18n("Authentication failed: invalid username or password."))
    } else if joined.contains("ERRCONNECT_LOGON_TYPE_NOT_GRANTED") {
        FreerdpFailure::Error(i18n(
            "Access denied: you do not have permission to log on to this server via RDP.",
        ))
    } else if joined.contains("ERRCONNECT_ACCOUNT_LOCKED_OUT") {
        FreerdpFailure::Error(i18n(
            "Account is locked out. Wait a few minutes and try again.",
        ))
    } else if joined.contains("ERRCONNECT_ACCOUNT_DISABLED") {
        FreerdpFailure::Error(i18n("Account is disabled on the server."))
    } else if joined.contains("ERRCONNECT_PASSWORD_EXPIRED")
        || joined.contains("ERRCONNECT_PASSWORD_MUST_CHANGE")
    {
        FreerdpFailure::Error(i18n(
            "Password expired. Change the password on the server and try again.",
        ))
    } else if joined.contains("ERRCONNECT_HYBRID_REQUIRED_BY_SERVER")
        || joined.contains("HYBRID_REQUIRED_BY_SERVER")
    {
        // The server requires NLA (CredSSP/HYBRID). This is reached by the
        // #366 TLS-only fallback path: the embedded client's CredSSP was
        // rejected with STATUS_LOGON_FAILURE (0xc000006d), which is
        // indistinguishable from a wrong password, so the session was handed to
        // external FreeRDP pinned to `/sec:tls` on the KRdp/FreeRDP-3.32
        // HYBRID_EX hunch. A server that genuinely *requires* NLA then refuses
        // the TLS-only attempt with ERRCONNECT_HYBRID_REQUIRED_BY_SERVER —
        // meaning the original 0xc000006d really was a credential failure, not
        // the HYBRID_EX regression. Say so plainly instead of surfacing the raw
        // `exit status: 161`, which told the user nothing actionable.
        FreerdpFailure::Error(i18n(
            "This server requires Network Level Authentication. The username or password is likely incorrect — check your credentials and try again.",
        ))
    } else if joined.contains("ERRCONNECT_CONNECT_TRANSPORT_FAILED")
        || joined.contains("connect_failed")
    {
        FreerdpFailure::Error(i18n(
            "Connection failed: server is unreachable. Check the host address and port.",
        ))
    } else if reports_minimal_server_rejection(joined) {
        // The TCP/TLS connection and sign-in succeeded, then the server tore it
        // down during the capabilities exchange: FreeRDP logs the connection
        // state it was in (`CAPABILITIES_EXCHANGE`) and `STATE_RUN_FAILED [-1]`.
        // A minimal screen-sharing peer such as KRDP implements only the
        // rdpgfx/AVC (EGFX) capability set and refuses the full standard RDP
        // caps the external FreeRDP client advertises in Demand Active; the
        // embedded IronRDP client negotiates only the EGFX caps and connects to
        // the same server. Tell the user which client to use (the UI calls it
        // the "Embedded" Client Mode) rather than leaving them with a bare
        // `exit status`. (issue #409)
        // One literal on purpose: a `\`-continued string drops the next line's
        // indent at compile time but xgettext keeps it, so the msgid would
        // never match the runtime text and the translation would never load.
        FreerdpFailure::Error(i18n(
            "The server rejected the external client during the capabilities exchange. This server (for example KRDP) only speaks the embedded client's protocol. Set the connection's Client Mode to Embedded and connect again.",
        ))
    } else if reports_changed_certificate(joined)
        || joined.contains("certificate not trusted")
        || joined.contains("Certificate") && joined.contains("denied")
    {
        FreerdpFailure::CertificateMismatch(i18n(
            "Server certificate has changed since the last connection.",
        ))
    } else if joined.contains("failed to open display") || joined.contains("xf_setup_x11") {
        // The X11 FreeRDP client could not open a display: on macOS the X11
        // `xfreerdp` build with no XQuartz/DISPLAY, which exits 136. The remedy
        // is the SDL FreeRDP client (`brew install freerdp` ships it), which
        // opens its own native window — auto-detection now prefers it on macOS
        // (`freerdp_launch_order`). Point the user at installing FreeRDP instead
        // of surfacing a bare `exit status: 136`. The precise cause goes to the
        // log; the user message reuses the existing install advice.
        tracing::warn!(
            protocol = "rdp",
            status = %status_str,
            "[FreeRDP] external X11 client could not open a display (no XQuartz/DISPLAY) — \
             install the SDL FreeRDP client (brew install freerdp)"
        );
        FreerdpFailure::Error(no_supported_freerdp_message())
    } else {
        FreerdpFailure::Error(i18n_f(
            "RDP connection failed ({}). Run with RUST_LOG=debug for details.",
            &[status_str],
        ))
    }
}

/// Tells the user which FreeRDP was refused, once per launch (issue #351).
///
/// Only a version that was read is named; a client whose version could not be
/// read is covered by the error that follows on its own.
pub(super) fn warn_unsupported_freerdp(version: Option<rustconn_core::protocol::FreeRdpVersion>) {
    if let Some(version) = version {
        crate::toast::show_warning_toast_on_active_window(&i18n_f(
            "FreeRDP {} is not supported. Install FreeRDP 3.",
            &[&version.to_string()],
        ));
    }
}

/// The error for a launch that found no FreeRDP 3 client.
pub(super) fn no_supported_freerdp_message() -> String {
    i18n("RDP connection failed. Install FreeRDP 3 for external RDP sessions.")
}

/// Why a connection has to use FreeRDP instead of the embedded IronRDP client.
///
/// Turned into a translated sentence by [`Self::message`]. The reason used to be
/// a formatted `Debug` dump — "Security layer Tls / TLS level None requires
/// FreeRDP (IronRDP only supports TLS 1.2+)" — shown untranslated, and for a
/// TLS-only connection it did not even name the cause (issue #351).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FreeRdpRequirement {
    /// The legacy RDP security layer, which has no TLS at all
    LegacyRdpSecurity,
    /// TLS without Network Level Authentication
    TlsWithoutNla,
    /// A TLS security level below 2, which allows TLS 1.0 and 1.1
    LegacyTls,
    /// A RemoteApp (RAIL) program, which IronRDP cannot host
    RemoteApp,
    /// Audio left playing on the remote computer, which IronRDP cannot request
    RemoteAudio,
    /// The local microphone, in a build without `rdp-audio` to capture it
    Microphone,
}

impl FreeRdpRequirement {
    /// The first cause that sends `config` to FreeRDP, in the order the
    /// connection editor lists them, or `None` when IronRDP can serve it.
    pub(super) fn of(config: &RdpConfig) -> Option<Self> {
        if matches!(
            config.security_layer,
            rustconn_core::models::RdpSecurityLayer::Rdp
        ) {
            return Some(Self::LegacyRdpSecurity);
        }
        if config.security_layer.requires_freerdp() {
            return Some(Self::TlsWithoutNla);
        }
        if config.tls_security_level.is_some_and(|level| level < 2) {
            return Some(Self::LegacyTls);
        }
        if config
            .remote_app_program
            .as_ref()
            .is_some_and(|program| !program.is_empty())
        {
            return Some(Self::RemoteApp);
        }
        if config.audio_mode.requires_freerdp() {
            return Some(Self::RemoteAudio);
        }
        // The embedded client carries the microphone itself when the GUI can
        // capture (`rdp-audio`).
        if config.microphone_enabled && !true {
            return Some(Self::Microphone);
        }
        None
    }

    /// The notice shown when the connection switches to FreeRDP.
    pub(super) fn message(self) -> String {
        match self {
            Self::LegacyRdpSecurity => i18n(
                "The embedded client does not support the legacy RDP security layer. Using FreeRDP instead.",
            ),
            Self::TlsWithoutNla => {
                i18n("The embedded client does not support TLS without NLA. Using FreeRDP instead.")
            }
            Self::LegacyTls => i18n(
                "The embedded client does not support TLS security levels below 2. Using FreeRDP instead.",
            ),
            Self::RemoteApp => {
                i18n("The embedded client does not support RemoteApp. Using FreeRDP instead.")
            }
            Self::RemoteAudio => i18n(
                "The embedded client does not support playing audio on the remote computer. Using FreeRDP instead.",
            ),
            Self::Microphone => i18n(
                "The embedded client does not support microphone redirection. Using FreeRDP instead.",
            ),
        }
    }
}

/// Parses IronRDP error messages into user-friendly descriptions.
///
/// The NLA sign-in part is classified in core, by
/// `rustconn_core::rdp_client::classify_auth_failure`; this only words the
/// result. `config` is the attempt that failed: whether it asked for
/// Kerberos changes the advice for a refused account, and its domain names
/// the realm when sspi's message does not.
pub(super) fn parse_ironrdp_error(msg: &str, config: Option<&RdpConfig>) -> String {
    use rustconn_core::rdp_client::{classify_auth_failure, kerberos_realm};

    if let Some(kind) = classify_auth_failure(msg) {
        let kerberos = config.is_some_and(|config| config.kerberos_enabled);
        let realm = config.and_then(|config| {
            kerberos_realm(config.username.as_deref(), config.domain.as_deref())
        });
        let server_os = config.map(|config| config.server_os).unwrap_or_default();
        return auth_failure_message(&kind, kerberos, realm.as_deref(), server_os);
    }
    // Worded by the error's own text: a `tls` or `timed out` somewhere in
    // a session error's cause chain says nothing about the connection.
    let own = rustconn_core::rdp_client::split_error_cause(msg).0;
    // TLS errors
    if own.contains("TLS") || own.contains("tls") {
        return i18n("TLS connection failed. The server may not support this security level.");
    }
    // Connection refused / unreachable
    if own.contains("Connection refused") || own.contains("connection refused") {
        return i18n("Connection refused. Check host and port.");
    }
    if own.contains("timed out") || own.contains("Timeout") {
        return i18n("Connection timed out. Check that the host is reachable.");
    }
    // Fallback: the original message (already formatted by
    // EmbeddedClientError), cause chain included, for the history entry.
    msg.to_string()
}

/// Words a classified NLA sign-in failure for the user (issue #351).
///
/// `kerberos` says whether the attempt asked for Kerberos, `realm` is the
/// realm derived from the connection, used when sspi's message names none.
/// `server_os` is the connection's Server OS setting, which words a wrong
/// password ([`invalid_credentials_message`]).
pub(super) fn auth_failure_message(
    kind: &rustconn_core::rdp_client::AuthFailureKind,
    kerberos: bool,
    realm: Option<&str>,
    server_os: rustconn_core::models::RdpServerOs,
) -> String {
    use rustconn_core::rdp_client::AuthFailureKind as Kind;

    match kind {
        Kind::InvalidCredentials => invalid_credentials_message(server_os),
        // STATUS_ACCOUNT_RESTRICTION over NTLM is what an account in AD
        // "Protected Users" gets; Kerberos is the way in.
        Kind::AccountRestriction if !kerberos => i18n(
            "Account restrictions refused this sign-in. Protected Users members cannot use NTLM: turn on Kerberos Authentication in the connection's RDP settings.",
        ),
        Kind::AccountRestriction | Kind::LogonRestriction => {
            i18n("Authentication failed: account restrictions prevent this login.")
        }
        Kind::PasswordMustChange => i18n(
            "The password must be changed before the first sign-in. Change it or ask the server administrator to reset it, then connect again.",
        ),
        Kind::AccountDisabled => {
            i18n("The account is disabled. Ask the server administrator to enable it.")
        }
        Kind::AccountLockedOut => i18n(
            "The account is locked out after too many failed sign-ins. Wait for the lockout to end or ask the server administrator to unlock it.",
        ),
        Kind::PasswordExpired => i18n(
            "The password has expired. Change it or ask the server administrator to reset it, then connect again.",
        ),
        Kind::AccountExpired => i18n("Authentication failed: account has expired."),
        Kind::AccountRevoked => {
            i18n("Authentication failed: account is disabled, locked out or expired.")
        }
        Kind::LogonTypeNotGranted => {
            i18n("Authentication failed: user is not allowed to log on to this computer.")
        }
        Kind::NoKdc { realm: named } => match named.as_deref().or(realm) {
            Some(realm) => i18n_f(
                "No Kerberos KDC was found for the {} realm. Enter a KDC Address in the connection's RDP settings or add the realm to /etc/krb5.conf.",
                &[realm],
            ),
            None => i18n(
                "Kerberos needs the DNS domain. Enter it in the Domain field, for example EXAMPLE.COM.",
            ),
        },
        Kind::KdcUnreachable => i18n(
            "Could not reach the Kerberos KDC. Enter a domain controller's name or IP address as the KDC Address in the connection's RDP settings.",
        ),
        Kind::ClockSkew => i18n(
            "Kerberos sign-in failed: this computer's clock differs from the domain's by more than five minutes. Synchronize the clock and try again.",
        ),
        Kind::UnknownServerPrincipal => i18n(
            "The domain does not know this server by the name in Host. Connect by the server's DNS name, as registered in the domain.",
        ),
        Kind::Generic => i18n("NLA authentication failed. Check username and password."),
    }
}

/// Warns before connecting about settings Kerberos cannot work with.
///
/// Advisory only, the connection goes ahead. These settings make Kerberos
/// fail with errors that do not point back at them — sspi even switches an
/// IP address to NTLM without saying so — so they are named up front.
pub(super) fn warn_about_kerberos_settings(host: &str, username: Option<&str>, domain: Option<&str>) {
    use rustconn_core::rdp_client::{KerberosHint, kerberos_preflight};

    for hint in kerberos_preflight(host, username, domain) {
        tracing::warn!(
            protocol = "rdp",
            host = %host,
            ?hint,
            "Kerberos is unlikely to work with this connection's settings"
        );
        let message = match hint {
            KerberosHint::HostNotDnsName => i18n(
                "Kerberos needs the server's DNS name. Connecting by IP address or through an SSH tunnel fails.",
            ),
            KerberosHint::ShortDomainName => i18n(
                "Kerberos needs the DNS domain, for example EXAMPLE.COM, not the short domain name.",
            ),
            KerberosHint::MissingDomain => i18n(
                "Kerberos needs the DNS domain. Enter it in the Domain field, for example EXAMPLE.COM.",
            ),
        };
        crate::toast::show_warning_toast_on_active_window(&message);
    }
}

/// Error text reported when the server requires NLA and no password was given.
///
/// The session code matches it with
/// [`is_credentials_required_message`] to open the password dialog instead of
/// treating the attempt as failed; both live here so they cannot drift apart.
pub fn credentials_required_message() -> String {
    i18n("The server requires a password to sign in.")
}

/// Returns `true` when `msg` is [`credentials_required_message`].
pub fn is_credentials_required_message(msg: &str) -> bool {
    msg == credentials_required_message()
}

/// Error text for a sign-in the server refused for a wrong user name or password.
///
/// Worded by the connection's Server OS setting. On `Auto` it names the way out
/// for a KRdp server, whose `HYBRID_EX` regression returns the same status with
/// correct credentials (issue #366). The session code matches it with
/// [`is_invalid_credentials_message`] to ask for the password again.
pub fn invalid_credentials_message(server_os: rustconn_core::models::RdpServerOs) -> String {
    use rustconn_core::models::RdpServerOs;
    match server_os {
        RdpServerOs::Windows => {
            i18n("The user name or password is incorrect. Check them and try again.")
        }
        RdpServerOs::Auto => i18n(
            "The user name or password is incorrect. Check them and try again. If the server is KDE KRdp and they are correct, set Server OS to Linux in the connection's RDP settings or update KRdp to 6.7.90 or newer.",
        ),
        RdpServerOs::Linux => i18n(
            "Authentication failed: invalid username or password. If the credentials are correct and the server is a Linux RDP host (KDE KRdp, xrdp), this can instead be the server's NLA regression with FreeRDP 3.32 — update KRdp to 6.7.90 or newer, or set ExtSecurity=0 on the server (FreeRDP issue #13567).",
        ),
    }
}

/// Returns `true` when `msg` is an [`invalid_credentials_message`].
pub fn is_invalid_credentials_message(msg: &str) -> bool {
    rustconn_core::models::RdpServerOs::all()
        .iter()
        .any(|os| msg == invalid_credentials_message(*os))
}

