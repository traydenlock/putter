//! What this application is and whose work it is made of. The parts about
//! RustConn's author are kept as its licence terms ask.
use gpui_kit::*;

use crate::i18n::i18n;
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};
use crate::ui::open_url;
use crate::ui::style::pal;

const UPSTREAM: &str = "https://github.com/totoshko88/RustConn";
const VERSION: &str = env!("CARGO_PKG_VERSION");

const DEVELOPERS: [(&str, &str); 9] = [
    ("Anton Isaiev", "https://github.com/totoshko88"),
    ("Felipe Schneider", "https://github.com/sch-felipe"),
    ("Naim Shafiev", "https://github.com/shafiev"),
    ("dwetscher", "https://github.com/dwetscher"),
    ("Henrik", "https://github.com/h3nnes"),
    ("cocide", "https://github.com/cocide"),
    ("Austin Eschweiler", "https://github.com/Eschguy"),
    ("Mark", "https://github.com/alsoGAMER"),
    ("roms2000", "https://github.com/roms2000"),
];
const TRANSLATORS: [(&str, &str); 9] = [
    ("Albano Battistella (Italian)", "https://github.com/albanobattistella"),
    ("dinhkarate (Vietnamese)", "https://github.com/dinhkarate"),
    ("Ekaterine Papava (Georgian)", "https://github.com/EkaterinePapava"),
    ("GaaChun (Simplified Chinese)", "https://github.com/GaaChun"),
    ("jhenrique09 (Brazilian Portuguese)", "https://github.com/jhenrique09"),
    ("Jürgen Hörmann (German)", "https://github.com/jhit"),
    ("Mykola Zubkov (Ukrainian)", ""),
    ("Naim Shafiev (Azerbaijani)", "https://github.com/shafiev"),
    ("p-bo (Czech)", "https://github.com/p-bo"),
];
const THANKS: [(&str, &str); 11] = [
    ("GPUI and the Zed project", "https://www.gpui.rs"),
    ("Alacritty terminal emulation", "https://github.com/alacritty/alacritty"),
    ("The Rust community", "https://www.rust-lang.org"),
    ("IronRDP project", "https://github.com/Devolutions/IronRDP"),
    ("FreeRDP project", "https://www.freerdp.com"),
    ("Midnight Commander", "https://midnight-commander.org"),
    ("virt-manager / virt-viewer", "https://virt-manager.org"),
    ("TigerVNC project", "https://tigervnc.org"),
    ("vnc-rs project", "https://github.com/niclas3640/vnc-rs"),
    ("KeePassXC project", "https://keepassxc.org"),
    ("Lucide icons", "https://lucide.dev"),
];
const LEGAL: [(&str, &str); 5] = [
    ("RustConn", "© 2024-2026 Anton Isaiev, Ukraine. GNU General Public License, version 3 or later."),
    ("IronRDP", "© Devolutions Inc. MIT License."),
    ("GPUI", "© Zed Industries, Inc. Apache License 2.0."),
    ("Lucide", "© Lucide Contributors. ISC License."),
    (
        "OpenH264 Video Codec provided by Cisco Systems, Inc.",
        "This software is downloaded on demand from Cisco, not bundled with Putter. OpenH264 implements the H.264/AVC standard, which is covered by patents licensed through MPEG-LA; Cisco pays those royalties for the binaries it distributes. Binary licence: https://www.openh264.org/BINARY_LICENSE.txt",
    ),
];

struct About;
fn links(f: &mut Form, title: &str, all: &[(&str, &str)]) {
    f.expander(title, "", |f| {
        for (name, url) in all {
            if f.item(*name, "", name, "", &[], &[], !url.is_empty()).clicked {
                open_url(url);
            }
        }
    });
}
impl Dialog for About {
    fn size(&self) -> (f32, f32) {
        (480., 680.)
    }
    fn draw(&mut self, f: &mut Form) {
        let p = pal();
        f.title(i18n("About"));
        f.add(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .child(crate::ui::logo(112.))
                .child(div().text_size(px(26.)).font_weight(FontWeight::EXTRA_BOLD).child("Putter"))
                .child(div().px(px(12.)).py(px(3.)).rounded_full().bg(p.button).child(VERSION))
                .child(
                    div()
                        .text_center()
                        .child("A modified version of RustConn by Anton Isaiev, rebuilt on GPUI in place of GTK4. Modified in 2026 by the Putter project; not made or endorsed by the author of RustConn."),
                )
                .child(div().text_color(p.dim).child("© 2024-2026 Anton Isaiev, Ukraine")),
        );
        f.group("", "", |f| {
            for (t, url) in [
                ("RustConn", UPSTREAM.to_string()),
                ("User Guide", format!("{UPSTREAM}/blob/main/docs/USER_GUIDE.md")),
                ("Changelog", format!("{UPSTREAM}/blob/main/CHANGELOG.md")),
            ] {
                if f.item(t, "external-link", &if t == "RustConn" { t.to_string() } else { i18n(t) }, "", &[], &[], true).clicked {
                    open_url(&url);
                }
            }
        });
        f.group("Credits", "", |f| {
            links(f, "Developers", &DEVELOPERS);
            links(f, "Translators", &TRANSLATORS);
            links(f, "Special Thanks", &THANKS);
        });
        f.group("Made in Ukraine", "", |f| {
            f.item("ukraine", "🇺🇦", &i18n("All contributors and supporters"), "", &[], &[], false);
        });
        f.group("Legal", "", |f| {
            for (t, s) in LEGAL {
                f.item(t, "", t, s, &[], &[], false);
            }
        });
        if f.footer_button("Copy", Look::Default, true) {
            crate::ui::copy_text(format!(
                "Putter {VERSION} (based on RustConn {VERSION})\nGPUI\nOS: {}\nDesktop: {}\nSession: {}",
                std::env::consts::OS,
                std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
                std::env::var("XDG_SESSION_TYPE").unwrap_or_default(),
            ));
            super::ok("Copied to clipboard");
        }
    }
}
pub fn open() {
    crate::ui::open(About);
}
