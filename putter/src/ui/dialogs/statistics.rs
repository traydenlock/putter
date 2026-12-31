//! How connections were used.
use gpui_kit::*;
use rustconn_core::models::ConnectionStatistics;

use super::{confirm, read, write};
use crate::i18n::i18n;
use crate::ui::form::{Dialog, Form};
use crate::ui::style::{fade, pal};

struct Statistics {
    all: Vec<(String, ConnectionStatistics, String)>,
    cleared: super::parts::Slot<bool>,
}
fn row(f: &mut Form, name: &str, s: &ConnectionStatistics, protocol: &str) {
    let sub = format!(
        "{} • {} {} • {:.0}%",
        protocol.to_uppercase(),
        s.total_connections,
        i18n("sessions"),
        s.success_rate()
    );
    let time = ConnectionStatistics::format_duration(s.total_duration_seconds);
    f.item(name, "", name, &sub, &[time], &[], false);
}
impl Dialog for Statistics {
    fn size(&self) -> (f32, f32) {
        (600., 640.)
    }
    fn draw(&mut self, f: &mut Form) {
        if self.cleared.take().is_some() {
            f.close = true;
        }
        f.title(i18n("Connection Statistics"));
        if f.header_end_icon("eraser", "Reset Statistics") {
            let cleared = self.cleared.clone();
            let body = i18n("All connection statistics will be permanently cleared.");
            confirm("Reset Statistics?", &body, "Reset", move || {
                write(|s| s.clear_all_statistics());
                cleared.put(true);
            });
        }
        let sum = |g: fn(&ConnectionStatistics) -> u32| self.all.iter().map(|s| g(&s.1)).sum::<u32>();
        let total = sum(|s| s.total_connections);
        f.group("Overview", "All connections summary", |f| {
            f.info("Total sessions", &total.to_string());
            f.info("Successful", &sum(|s| s.successful_connections).to_string());
            f.info("Failed", &sum(|s| s.failed_connections).to_string());
            let time = self.all.iter().map(|s| s.1.total_duration_seconds).sum();
            f.info("Total time", &ConnectionStatistics::format_duration(time));
        });
        let mut sorted: Vec<_> = self.all.iter().collect();
        sorted.sort_by_key(|s| std::cmp::Reverse(s.1.total_connections));
        f.group("Most Used", "Top connections by usage", |f| {
            for (n, s, p) in sorted.iter().take(3) {
                row(f, n, s, p);
            }
        });
        let mut protocols = std::collections::HashMap::<String, u32>::new();
        for (_, s, p) in &self.all {
            *protocols.entry(p.to_uppercase()).or_default() += s.total_connections;
        }
        let mut protocols: Vec<_> = protocols.into_iter().collect();
        protocols.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        f.group("Protocol Distribution", "", |f| {
            let p = pal();
            for (name, n) in &protocols {
                let part = if total > 0 { *n as f32 / total as f32 } else { 0. };
                f.add(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(14.))
                        .py(px(8.))
                        .child(
                            div().flex().flex_col().flex_1().child(name.clone()).child(
                                div().text_size(px(12.5)).text_color(p.dim).child(format!(
                                    "{n} {} ({:.0}%)",
                                    i18n("sessions"),
                                    part * 100.
                                )),
                            ),
                        )
                        .child(
                            div()
                                .w(px(150.))
                                .h(px(8.))
                                .rounded_full()
                                .bg(fade(p.fg, 0.12))
                                .child(div().h_full().w(relative(part)).rounded_full().bg(p.accent)),
                        ),
                );
            }
        });
        f.group("Per-Connection", "", |f| {
            for (n, s, p) in &self.all {
                row(f, n, s, p);
            }
        });
    }
}
pub fn open() {
    let all = read(|s| s.get_all_statistics()).unwrap_or_default();
    crate::ui::open(Statistics { all, cleared: Default::default() });
}
