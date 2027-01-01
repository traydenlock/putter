//! Stand-ins for the few window handles that RustConn's session logic passes
//! around. Putter has one main window, so every handle means "the window".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Widget;
pub type Window = Widget;
pub type ApplicationWindow = Widget;
pub type Application = Widget;

impl Widget {
    pub const NONE: Option<&'static Self> = None;
    pub const fn active_window(&self) -> Option<Self> {
        Some(Self)
    }
    pub fn minimize(&self) {
        crate::ui::post(|_, window, _| window.minimize_window());
    }
    pub const fn static_type() {}
    pub const fn root(&self) -> Option<Self> {
        Some(Self)
    }
    pub const fn ancestor(&self, (): ()) -> Option<Self> {
        Some(Self)
    }
    pub const fn downcast<T>(self) -> Result<Self, Self> {
        Ok(self)
    }
    pub const fn downcast_ref<T>(&self) -> Option<&Self> {
        Some(self)
    }
    pub fn maximize(&self) {
        crate::ui::post(|_, window, _| {
            if !window.is_maximized() {
                window.zoom_window();
            }
        });
    }
    pub const fn set_visible(&self, _: bool) {}
    pub const fn set_vexpand(&self, _: bool) {}
    pub const fn downgrade(&self) -> crate::glib::WeakRef<Self> {
        crate::glib::WeakRef(Self)
    }
    pub const fn upcast_ref<T>(&self) -> &Self {
        self
    }
    pub fn is_active(&self) -> bool {
        crate::ui::window_active()
    }
    /// Runs a named window action, such as `win.settings`.
    pub fn activate_action(&self, name: &str, target: Option<&str>) -> Result<(), String> {
        match target {
            Some(t) => crate::ui::run_action(&format!("{name}::{t}")),
            None => crate::ui::run_action(name),
        }
        Ok(())
    }
    pub fn present(&self) {
        crate::ui::post(|_, window, _| window.activate_window());
    }
}

pub mod prelude {
    pub use super::{AndDowncast, IsA};
}

/// Lets signatures of the original stay as they are.
pub trait IsA<T> {
    fn handle(&self) -> Widget {
        Widget
    }
}
impl IsA<Widget> for Widget {}

/// `Option<Widget>` helper with the name the original uses.
pub trait AndDowncast {
    fn and_downcast<T>(self) -> Option<Widget>;
}
impl AndDowncast for Option<Widget> {
    fn and_downcast<T>(self) -> Option<Widget> {
        self
    }
}

/// The network state, read from the kernel's routing tables.
pub mod gio {
    pub use super::prelude;
    use std::rc::Rc;
    use std::time::Duration;

    pub struct Application;
    impl Application {
        #[allow(clippy::should_implement_trait)]
        pub const fn default() -> Option<super::Widget> {
            Some(super::Widget)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum NetworkConnectivity {
        Local,
        Full,
    }

    #[derive(Clone, Default)]
    pub struct NetworkMonitor;

    /// The default routes and the interfaces they use. Empty without a network.
    #[cfg(not(target_os = "linux"))]
    fn routes() -> Vec<String> {
        // Choosing a peer sends nothing, but fails without a route to it. The
        // addresses are set aside for documentation.
        [("0.0.0.0:0", "192.0.2.1:9"), ("[::]:0", "[2001:db8::1]:9")]
            .into_iter()
            .filter_map(|(own, peer)| {
                let socket = std::net::UdpSocket::bind(own).ok()?;
                socket.connect(peer).ok()?;
                Some(socket.local_addr().ok()?.ip().to_string())
            })
            .collect()
    }

    #[cfg(target_os = "linux")]
    fn routes() -> Vec<String> {
        let v4 = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
        let v6 = std::fs::read_to_string("/proc/net/ipv6_route").unwrap_or_default();
        let mut out: Vec<String> = v4
            .lines()
            .skip(1)
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                (f.get(1) == Some(&"00000000")).then(|| format!("{} {}", f[0], f[2]))
            })
            .chain(v6.lines().filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                (f.len() > 9 && f[0].bytes().all(|b| b == b'0') && f[1] == "00" && f[9] != "lo")
                    .then(|| format!("{} {}", f[9], f[4]))
            }))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    impl NetworkMonitor {
        pub fn connectivity(&self) -> NetworkConnectivity {
            if routes().is_empty() { NetworkConnectivity::Local } else { NetworkConnectivity::Full }
        }
        /// Calls `f` with whether a network is there, at first and on changes.
        pub fn connect_network_changed(&self, f: impl Fn(&Self, bool) + 'static) {
            let f = Rc::new(f);
            let mut last = None;
            crate::glib::timeout_add_local(Duration::from_secs(2), move || {
                let now = routes();
                if last.as_ref() != Some(&now) {
                    f(&Self, !now.is_empty());
                    last = Some(now);
                }
                crate::glib::ControlFlow::Continue
            });
        }
    }
}
