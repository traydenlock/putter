//! Message boxes.
use crate::gtk4::Widget;
use crate::i18n::i18n;

pub fn show_alert(_: &Widget, heading: &str, body: &str) {
    crate::ui::alert(heading, body, vec![("close", i18n("OK"), crate::ui::Look::Default)], |_| {});
}
pub fn show_error(p: &Widget, heading: &str, body: &str) {
    show_alert(p, heading, body);
}
pub fn show_success(p: &Widget, heading: &str, body: &str) {
    show_alert(p, heading, body);
}
pub fn show_validation_error(p: &Widget, body: &str) {
    show_alert(p, &i18n("Validation Error"), body);
}
pub fn show_confirm<F: FnOnce(bool) + 'static>(
    _: &Widget,
    heading: &str,
    body: &str,
    confirm: &str,
    destructive: bool,
    f: F,
) {
    use crate::ui::Look;
    crate::ui::alert(
        heading,
        body,
        vec![
            ("cancel", i18n("Cancel"), Look::Default),
            (
                "confirm",
                confirm.to_string(),
                if destructive { Look::Destructive } else { Look::Suggested },
            ),
        ],
        move |r| f(r == "confirm"),
    );
}
