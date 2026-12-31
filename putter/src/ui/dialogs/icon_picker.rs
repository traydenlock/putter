//! Chooses an icon: a symbolic one or an emoji.
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::i18n;
use crate::ui::form::{Dialog, Form};
use crate::ui::style::{R_CONTROL, pal, tip};
use crate::ui::{Look, sidebar};

const ICONS: &[(&str, &str)] = &[
    ("network-server-symbolic", "server host rack"),
    ("computer-symbolic", "computer desktop pc workstation"),
    ("video-display-symbolic", "display monitor screen"),
    ("computer-apple-ipad-symbolic", "tablet ipad apple"),
    ("phone-symbolic", "phone mobile"),
    ("tv-symbolic", "tv television media"),
    ("display-projector-symbolic", "projector"),
    ("printer-symbolic", "printer"),
    ("printer-network-symbolic", "printer network"),
    ("scanner-symbolic", "scanner"),
    ("modem-symbolic", "modem router"),
    ("network-wired-symbolic", "network wired ethernet lan cable"),
    ("network-wireless-symbolic", "network wireless wifi wlan"),
    (
        "network-cellular-symbolic",
        "network cellular mobile lte 5g",
    ),
    ("network-workgroup-symbolic", "network workgroup share smb"),
    ("network-vpn-symbolic", "vpn tunnel"),
    ("bluetooth-symbolic", "bluetooth"),
    ("drive-harddisk-symbolic", "disk drive storage hdd"),
    ("drive-harddisk-solidstate-symbolic", "ssd disk storage"),
    ("drive-multidisk-symbolic", "raid nas storage array"),
    ("drive-removable-media-symbolic", "usb removable media"),
    ("media-tape-symbolic", "tape backup archive"),
    ("uninterruptible-power-supply-symbolic", "ups power battery"),
    ("input-keyboard-symbolic", "keyboard kvm console"),
    ("input-gaming-symbolic", "game gaming console"),
    ("utilities-terminal-symbolic", "terminal shell console ssh"),
    ("system-run-symbolic", "run execute script"),
    (
        "applications-engineering-symbolic",
        "engineering build tools",
    ),
    ("applications-science-symbolic", "science lab test"),
    ("applications-system-symbolic", "system admin"),
    (
        "preferences-system-symbolic",
        "settings preferences configuration",
    ),
    ("emblem-system-symbolic", "gear cog system"),
    ("folder-symbolic", "folder directory"),
    ("folder-remote-symbolic", "folder remote network share"),
    ("folder-documents-symbolic", "folder documents"),
    ("user-home-symbolic", "home house"),
    ("user-desktop-symbolic", "desktop"),
    ("start-here-symbolic", "start os logo"),
    ("web-browser-symbolic", "web browser globe internet http"),
    ("channel-secure-symbolic", "lock secure padlock"),
    ("dialog-password-symbolic", "password key credential"),
    ("security-high-symbolic", "security shield firewall"),
    ("auth-smartcard-symbolic", "smartcard card token"),
    ("auth-fingerprint-symbolic", "fingerprint biometric"),
    ("application-certificate-symbolic", "certificate tls ssl"),
    ("package-x-generic-symbolic", "package box container"),
    ("application-x-addon-symbolic", "addon plugin puzzle"),
    ("application-x-firmware-symbolic", "firmware chip embedded"),
    (
        "x-office-spreadsheet-symbolic",
        "spreadsheet table database",
    ),
    ("text-x-generic-symbolic", "text document file"),
    ("mail-unread-symbolic", "mail email smtp"),
    ("x-office-calendar-symbolic", "calendar schedule"),
    ("starred-symbolic", "star favorite"),
    ("emblem-important-symbolic", "important warning alert"),
    ("dialog-information-symbolic", "information info"),
    ("weather-clear-symbolic", "sun weather clear"),
    ("weather-overcast-symbolic", "cloud weather"),
    ("alarm-symbolic", "alarm clock"),
    ("avatar-default-symbolic", "user person account"),
    ("system-users-symbolic", "users people team"),
    ("emote-love-symbolic", "heart love"),
    ("face-smile-symbolic", "smile face happy"),
    ("airplane-mode-symbolic", "airplane plane travel"),
    ("camera-web-symbolic", "camera webcam"),
    ("audio-speakers-symbolic", "speakers audio sound"),
];
const EMOJI: &[(&str, &str)] = &[
    ("🖥️", "desktop computer monitor pc"),
    ("💻", "laptop notebook computer"),
    ("🖨️", "printer"),
    ("⌨️", "keyboard"),
    ("🖱️", "mouse"),
    ("📱", "phone mobile"),
    ("📡", "antenna satellite dish"),
    ("🛰️", "satellite"),
    ("📶", "signal wifi network"),
    ("🌐", "globe web internet network"),
    ("☁️", "cloud"),
    ("🗄️", "cabinet server storage"),
    ("💾", "floppy save disk"),
    ("💿", "disc cd optical"),
    ("📦", "package box container"),
    ("🐳", "whale docker container"),
    ("🐧", "penguin linux"),
    ("🍎", "apple mac macos"),
    ("🪟", "window windows"),
    ("😈", "devil bsd"),
    ("🦀", "crab rust"),
    ("🐍", "snake python"),
    ("☕", "coffee java"),
    ("🐘", "elephant postgres database"),
    ("🐬", "dolphin mysql database"),
    ("🍃", "leaf mongo database"),
    ("🏠", "home house"),
    ("🏢", "office building company"),
    ("🏭", "factory industry"),
    ("🏫", "school"),
    ("🏥", "hospital"),
    ("🏦", "bank"),
    ("🧪", "test lab staging"),
    ("🚀", "rocket production deploy"),
    ("🔥", "fire hot production"),
    ("⚡", "lightning fast power"),
    ("🔒", "lock secure"),
    ("🔓", "unlock open"),
    ("🔑", "key password"),
    ("🗝️", "old key"),
    ("🛡️", "shield security firewall"),
    ("🧱", "brick wall firewall"),
    ("🔧", "wrench tool maintenance"),
    ("🛠️", "tools build"),
    ("⚙️", "gear settings"),
    ("🔌", "plug power"),
    ("🔋", "battery ups"),
    ("💡", "bulb idea iot"),
    ("🌡️", "thermometer sensor"),
    ("📷", "camera"),
    ("📺", "tv television"),
    ("🎮", "game controller gaming"),
    ("🎵", "music audio"),
    ("🧠", "brain ai"),
    ("🤖", "robot bot automation"),
    ("👾", "alien game"),
    ("⭐", "star favorite"),
    ("❤️", "heart love"),
    ("✅", "check ok done"),
    ("⚠️", "warning caution"),
    ("❌", "cross error"),
    ("🔴", "red circle"),
    ("🟠", "orange circle"),
    ("🟡", "yellow circle"),
    ("🟢", "green circle"),
    ("🔵", "blue circle"),
    ("🟣", "purple circle"),
    ("⚫", "black circle"),
    ("⚪", "white circle"),
    ("🟥", "red square"),
    ("🟧", "orange square"),
    ("🟨", "yellow square"),
    ("🟩", "green square"),
    ("🟦", "blue square"),
    ("🟪", "purple square"),
];

struct Picker {
    page: usize,
    query: String,
    done: Option<Box<dyn FnOnce(String)>>,
}
/// Every word of the query begins a word of the entry.
fn matches(value: &str, words: &str, query: &str) -> bool {
    let entry = format!("{value} {words}").to_lowercase();
    query.to_lowercase().split_whitespace().all(|t| {
        entry.split(|c: char| c.is_whitespace() || c == '-').any(|w| w.starts_with(t))
    })
}
impl Picker {
    fn pick(&mut self, f: &mut Form, v: &str) {
        f.close = true;
        if let Some(d) = self.done.take() {
            d(v.to_string());
        }
    }
}
impl Dialog for Picker {
    fn size(&self) -> (f32, f32) {
        (400., 460.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Choose Icon"));
        f.tabs(&mut self.page, &[("shapes", "Icons"), ("smile", "Emoji")]);
        let enter = f.search_enter("Search", &mut self.query);
        let all = if self.page == 0 { ICONS } else { EMOJI };
        let shown: Vec<_> = all.iter().filter(|(v, w)| matches(v, w, &self.query)).collect();
        let p = pal();
        let mut picked = shown.first().filter(|_| enter).map(|e| e.0.to_string());
        let mut grid = div().flex().flex_wrap().gap(px(2.));
        for (v, _) in &shown {
            let id = f.id(("icon", *v));
            if f.clicked(id) {
                picked = Some((*v).to_string());
            }
            let emoji = self.page == 1;
            grid = grid.child(
                div()
                    .id(("icon", id))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(42.))
                    .rounded(R_CONTROL)
                    .cursor_pointer()
                    .hover(|d| d.bg(p.hover))
                    .when(emoji, |d| d.text_size(px(22.)).child((*v).to_string()))
                    .when(!emoji, |d| d.child(sidebar::item_icon(v, 22., p.fg)))
                    .tooltip(tip((*v).to_string()))
                    .on_click(f.on_click(id)),
            );
        }
        f.add(grid);
        if f.footer_button("Clear", Look::Default, true) {
            picked = Some(String::new());
        }
        if let Some(v) = picked {
            self.pick(f, &v);
        }
    }
}
/// Hands the chosen icon to `done`; an empty text clears it.
pub fn open(current: String, done: impl FnOnce(String) + 'static) {
    let page = usize::from(rustconn_core::dialog_utils::is_glyph_icon(&current));
    crate::ui::open(Picker { page, query: String::new(), done: Some(Box::new(done)) });
}
