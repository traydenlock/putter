//! Shares a session read-only, and watches one that is shared.
use std::cell::{Cell, RefCell};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui_kit::*;
use rustconn_core::network_scan::{local_interfaces, local_ipv4_guess};
use rustconn_core::session::share_quic::{
    QuicShareClient, QuicShareOptions, QuicShareServer, ShareLink, StunConsent,
};
use rustconn_core::session::share::ShareServer;
use secrecy::SecretString;
use uuid::Uuid;

use super::dialogs::{ask_text, fail, read, win};
use super::form::{Dialog, Form};
use super::{Look, alert};
use crate::glib;
use crate::i18n::{i18n, i18n_f};
use crate::toast::{self, ToastType};
use crate::utils::spawn_blocking_with_callback;
use crate::vte4::Terminal;

#[derive(Clone, Copy)]
pub enum Access {
    Loopback,
    Interface(IpAddr),
    Internet,
}
pub fn access_choices(internet: bool) -> Vec<(String, Access)> {
    let mut v = vec![(i18n("This computer only"), Access::Loopback)];
    for i in local_interfaces() {
        let label = if i.name.is_empty() {
            i.address.to_string()
        } else {
            format!("{} — {}", i.name, i.address)
        };
        v.push((label, Access::Interface(i.address)));
    }
    if internet {
        v.push((i18n("Internet — WebTransport in a browser"), Access::Internet));
    }
    v
}
pub fn pick_access(f: &mut Form, hint: &str, at: &mut usize, choices: &[(String, Access)]) {
    let labels: Vec<String> = choices.iter().map(|c| c.0.clone()).collect();
    f.combo("Access", hint, at, &labels);
}

static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
/// The runtime of everything that serves until it is stopped.
pub fn runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    RUNTIME
        .get_or_init(|| tokio::runtime::Runtime::new().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(Clone::clone)
}

enum Server {
    Http(ShareServer),
    Quic(QuicShareServer),
}
struct Active {
    server: Server,
    session: Uuid,
    serial: u64,
}
thread_local! {
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
    static SERIAL: Cell<u64> = const { Cell::new(0) };
}

pub fn is_shared(id: Uuid) -> bool {
    ACTIVE.with(|a| a.borrow().as_ref().is_some_and(|a| a.session == id))
}
fn end() -> bool {
    let Some(active) = ACTIVE.with(|a| a.borrow_mut().take()) else { return false };
    if let Some(w) = win() {
        w.terminal_notebook.set_shared_marker(active.session, false);
    }
    match runtime() {
        Ok(rt) => {
            rt.spawn(async move {
                match active.server {
                    Server::Http(s) => s.stop().await,
                    Server::Quic(s) => s.stop(),
                }
            });
        }
        Err(e) => tracing::warn!(%e, "share: no runtime to stop the relay"),
    }
    super::refresh();
    true
}
pub fn stop() {
    if end() {
        toast::show_success(&i18n("Sharing stopped"));
    } else {
        toast::show(&i18n("Nothing is being shared"), ToastType::Info, None);
    }
}

// ---- starting ------------------------------------------------------------------

struct Start {
    session: Uuid,
    access: Vec<(String, Access)>,
    at: usize,
}
impl Dialog for Start {
    fn size(&self) -> (f32, f32) {
        (500., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.alert = true;
        f.title(i18n("Share this session"));
        f.text(i18n("The viewer gets the live terminal output read-only. Local and LAN links are unencrypted. The internet link opens in a browser over WebTransport (QUIC); RustConn asks before it contacts any server to find your public address. The tab shows ◉ and its menu has Stop Sharing."));
        f.group("", "", |f| {
            pick_access(
                f,
                "Choose this computer only, the interface whose address the link should use, or the internet over WebTransport.",
                &mut self.at,
                &self.access,
            );
        });
        if f.footer_button("Cancel", Look::Default, true) || f.wants_close() {
            f.close = true;
        }
        if f.footer_button("Start Sharing", Look::Suggested, true) {
            f.close = true;
            match self.access[self.at].1 {
                Access::Loopback => share_http(self.session, None),
                Access::Interface(ip) => share_http(self.session, Some(ip)),
                Access::Internet => ask_stun_consent(self.session),
            }
        }
    }
}
pub fn start(session: Uuid) {
    if win().is_none_or(|w| w.terminal_notebook.get_terminal(session).is_none()) {
        toast::show(&i18n("Select a terminal before sharing a session"), ToastType::Warning, None);
        return;
    }
    super::open(Start { session, access: access_choices(true), at: 0 });
}
fn token() -> SecretString {
    SecretString::from(Uuid::new_v4().to_string())
}
fn share_http(session: Uuid, host: Option<IpAddr>) {
    end();
    let bind = SocketAddr::new(host.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)), 0);
    spawn_blocking_with_callback(
        move || runtime()?.block_on(ShareServer::start(bind, token())).map_err(|e| e.to_string()),
        move |result: Result<ShareServer, String>| match result {
            Ok(server) => http_ready(session, server, host),
            Err(e) => fail("Could not start session sharing", &e),
        },
    );
}
fn ask_stun_consent(session: Uuid) {
    alert(
        &i18n("Look Up Your Public Address?"),
        &i18n("To build a link that works over the internet, RustConn can ask public STUN servers run by Google (stun.l.google.com) and Cloudflare (stun.cloudflare.com) for this computer's public address and port. Those companies see this computer's IP address. No terminal data is sent to them. Without the lookup, the link works only on your local network."),
        vec![
            ("cancel", i18n("Cancel"), Look::Default),
            ("local", i18n("Local Network Only"), Look::Default),
            ("lookup", i18n("Look Up Public Address"), Look::Suggested),
        ],
        move |r| {
            if let Some(consent) = stun_consent_for(r) {
                share_quic(session, consent);
            }
        },
    );
}
fn stun_consent_for(response: &str) -> Option<StunConsent> {
    match response {
        "lookup" => Some(StunConsent::Granted),
        "local" => Some(StunConsent::Declined),
        _ => None,
    }
}
fn share_quic(session: Uuid, stun: StunConsent) {
    let ip = match stun {
        StunConsent::Granted => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        StunConsent::Declined => local_ipv4_guess().map_or(IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V4),
    };
    spawn_blocking_with_callback(
        move || {
            let options = QuicShareOptions { stun, ..QuicShareOptions::default() };
            runtime()?
                .block_on(QuicShareServer::start(SocketAddr::new(ip, 0), token(), options))
                .map_err(|e| e.to_string())
        },
        move |result: Result<QuicShareServer, String>| match result {
            Ok(server) => quic_ready(session, server),
            Err(e) => fail("Could not start session sharing", &e),
        },
    );
}

/// Feeds the session's output to the viewers; the size that they should show.
macro_rules! publish {
    ($session:expr, $server:expr) => {{
        let publisher = $server.publisher();
        let alt = $server.alt_screen();
        win().map_or((80, 24), |w| {
            w.terminal_notebook.add_output_observer($session, move |bytes| {
                alt.observe(bytes);
                if publisher.receiver_count() > 0 {
                    let _ = publisher.send(bytes.to_vec());
                }
            });
            w.terminal_notebook.terminal_grid($session).unwrap_or((80, 24))
        })
    }};
}
fn begin(session: Uuid, server: Server) {
    end();
    let serial = SERIAL.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    ACTIVE.with(|a| *a.borrow_mut() = Some(Active { server, session, serial }));
    if let Some(w) = win() {
        w.terminal_notebook.set_shared_marker(session, true);
    }
    watch(serial, session);
    super::refresh();
}
fn http_ready(session: Uuid, server: ShareServer, host: Option<IpAddr>) {
    let (cols, rows) = publish!(session, server);
    let at = host.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    let url = format!("{}&cols={cols}&rows={rows}", server.local_url_for(at));
    begin(session, Server::Http(server));
    let body = if host.is_some() {
        i18n_f("Anyone who has this link can watch the session read-only, any number of times, until you stop sharing. The link uses plain HTTP, so other computers on your network can read what is shown. The tab is marked ◉ while it is shared. {}", &[&url])
    } else {
        i18n_f("Anyone on this computer who has this link can watch the session read-only, any number of times, until you stop sharing. The tab is marked ◉ while it is shared. {}", &[&url])
    };
    super::open(Shared { body, address: String::new(), labels: vec![], links: vec![url], hint: String::new(), at: 0 });
}
fn url_host(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(_) => ip.to_string(),
        IpAddr::V6(ip) => format!("[{ip}]"),
    }
}
fn quic_ready(session: Uuid, server: QuicShareServer) {
    let (cols, rows) = publish!(session, server);
    let mut targets = server.public_addrs().to_vec();
    let public = !targets.is_empty();
    if !public {
        let ip = local_ipv4_guess().map_or(IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V4);
        targets.push(SocketAddr::new(ip, server.udp_addr().port()));
    }
    let page = server.page_addr().port();
    let links = targets.iter().map(|t| server.viewer_link_for(*t, cols, rows)).collect();
    let labels = targets.iter().map(|t| format!("{}:{page}", url_host(t.ip()))).collect();
    let (tcp, udp) = (page.to_string(), server.udp_addr().port().to_string());
    let hint = if tcp == udp {
        i18n_f("If the viewer times out, forward TCP and UDP port {} to this computer on the router. Another RustConn needs only UDP.", &[&tcp])
    } else {
        i18n_f("If the viewer times out, forward TCP port {} and UDP port {} to this computer on the router. Another RustConn needs only UDP.", &[&tcp, &udp])
    };
    let (address, body) = if public {
        (
            i18n("Public endpoint (STUN)"),
            i18n("Anyone who has this link can watch read-only until you stop sharing. Send it only over a channel you trust. Another RustConn checks the certificate by itself. A browser shows a certificate warning: before you continue, compare the certificate's SHA-256 fingerprint with the fp= part of the link. The tab is marked ◉ while it is shared."),
        )
    } else {
        (
            i18n("Endpoint (local network)"),
            i18n("This link only reaches viewers on the local network. Anyone who has it can watch read-only until you stop sharing. Another RustConn checks the certificate by itself. A browser shows a certificate warning: before you continue, compare the certificate's SHA-256 fingerprint with the fp= part of the link. The tab is marked ◉ while it is shared."),
        )
    };
    begin(session, Server::Quic(server));
    super::open(Shared { body, address, labels, links, hint, at: 0 });
}
struct Shared {
    body: String,
    address: String,
    labels: Vec<String>,
    links: Vec<String>,
    hint: String,
    at: usize,
}
impl Dialog for Shared {
    fn size(&self) -> (f32, f32) {
        (520., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.alert = true;
        f.title(i18n("Session shared"));
        f.text(self.body.clone());
        if !self.labels.is_empty() {
            f.group("", "", |f| {
                f.combo(&self.address, "", &mut self.at, &self.labels);
                f.info("Read-only link", &self.links[self.at]);
            });
            f.text(self.hint.clone());
        }
        if f.footer_button("Close", Look::Default, true) || f.wants_close() {
            f.close = true;
        }
        if f.footer_button("Stop Sharing", Look::Destructive, true) {
            f.close = true;
            stop();
        }
        if f.footer_button("Copy Link", Look::Suggested, true) {
            f.close = true;
            super::copy_text(self.links[self.at].clone());
            toast::show_success(&i18n("Link copied to clipboard"));
        }
    }
}

const MAX_AGE: Duration = Duration::from_secs(3600);
const WARN_BEFORE: Duration = Duration::from_secs(300);

/// The number of viewers of the share `serial`, while it is the current one.
fn viewers(serial: u64) -> Option<usize> {
    ACTIVE.with(|a| {
        a.borrow().as_ref().filter(|a| a.serial == serial).map(|a| match &a.server {
            Server::Http(s) => s.publisher().receiver_count(),
            Server::Quic(s) => s.publisher().receiver_count(),
        })
    })
}
fn watch(serial: u64, session: Uuid) {
    let started = Instant::now();
    let mut seen = 0;
    let mut warned = false;
    glib::timeout_add_local(Duration::from_secs(2), move || {
        let Some(now) = viewers(serial) else { return glib::ControlFlow::Break };
        if win().is_none_or(|w| w.terminal_notebook.terminal_grid(session).is_none()) {
            end();
            return glib::ControlFlow::Break;
        }
        let warn = |t: &str| toast::show(&i18n(t), ToastType::Warning, None);
        if started.elapsed() >= MAX_AGE {
            end();
            warn("Session sharing stopped after one hour. Share again to continue");
            return glib::ControlFlow::Break;
        }
        if !warned && started.elapsed() + WARN_BEFORE >= MAX_AGE {
            warned = true;
            warn("Session sharing stops in 5 minutes. Share again afterwards to continue");
        }
        if now != seen {
            seen = now;
            let text = i18n_f("Viewers watching the shared session: {}", &[&now.to_string()]);
            toast::show(&text, ToastType::Info, None);
        }
        glib::ControlFlow::Continue
    });
}

// ---- joining -------------------------------------------------------------------

pub fn join() {
    ask_text(
        i18n("Join a shared session"),
        i18n("Paste the link the host sent you. RustConn connects directly over QUIC (UDP); the host's UDP port must be reachable."),
        i18n("Connect"),
        "",
        |t| if t.trim().is_empty() { Err(String::new()) } else { Ok(()) },
        |t| match ShareLink::parse(&t) {
            Ok(link) => connect(link),
            Err(e) => fail("Could not join the shared session", &e.to_string()),
        },
    );
}
fn connect(link: ShareLink) {
    let host = link.host.to_string();
    let (cols, rows) = (link.cols, link.rows);
    let (tx, rx) = async_channel::bounded::<Vec<u8>>(64);
    spawn_blocking_with_callback(
        move || {
            runtime()?
                .block_on(QuicShareClient::connect(&link, move |bytes| {
                    let _ = tx.try_send(bytes);
                }))
                .map_err(|e| e.to_string())
        },
        move |result: Result<QuicShareClient, String>| match result {
            Ok(client) => show_shared(&host, cols, rows, client, rx),
            Err(e) => fail("Could not join the shared session", &e),
        },
    );
}
struct Viewer {
    terminal: Terminal,
    host: String,
}
impl Render for Viewer {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        super::detached::frame(
            window,
            &i18n("Shared session"),
            &i18n_f("Read-only from {}", &[&self.host]),
            vec![],
            vec![],
            super::term::view(&self.terminal, true, std::rc::Rc::new(|_, _| {})).into_any_element(),
        )
    }
}
fn show_shared(host: &str, cols: u16, rows: u16, client: QuicShareClient, bytes: async_channel::Receiver<Vec<u8>>) {
    let Some((settings, theme)) = read(|s| {
        let t = s.settings().terminal.clone();
        let theme = rustconn_core::terminal_themes::TerminalTheme::resolve(&t.color_theme, super::is_dark());
        (t, theme)
    }) else {
        return;
    };
    let terminal = Terminal::new(&settings, theme);
    terminal.0.read_only.set(true);
    let view = Viewer { terminal: terminal.clone(), host: host.to_string() };
    let size = size(
        px((f32::from(cols) * 9. + 24.).clamp(520., 1600.)),
        px((f32::from(rows) * 18. + 80.).clamp(320., 1000.)),
    );
    let client = RefCell::new(Some(client));
    super::detached::open_plain(
        i18n("Shared session"),
        size,
        view,
        move || {
            if let Some(c) = client.borrow_mut().take() {
                c.stop();
            }
        },
        move |redraw| {
            glib::spawn_future_local(async move {
                while let Ok(chunk) = bytes.recv().await {
                    terminal.feed(&chunk);
                    if !redraw() {
                        break;
                    }
                }
            });
        },
    );
}

#[cfg(test)]
mod tests {
    use super::stun_consent_for;
    use rustconn_core::session::share_quic::StunConsent;

    #[test]
    fn only_the_lookup_button_grants_stun_consent() {
        assert_eq!(stun_consent_for("lookup"), Some(StunConsent::Granted));
        assert_eq!(stun_consent_for("local"), Some(StunConsent::Declined));
        for r in ["cancel", "", "close"] {
            assert_eq!(stun_consent_for(r), None);
        }
    }
}
