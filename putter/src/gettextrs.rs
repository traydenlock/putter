//! The part of `gettext-rs` that Putter uses, for the systems that come
//! without gettext: reads a compiled catalogue and looks strings up in it.
use std::sync::OnceLock;

static CATALOG: OnceLock<Option<::gettext::Catalog>> = OnceLock::new();

/// Loads the catalogue of the first language that has one. `languages` are
/// locale names such as `pt_BR.UTF-8`, `de-DE` or `uk`.
pub fn load<'a>(dir: &std::path::Path, languages: impl IntoIterator<Item = &'a str>) {
    let find = || {
        for name in languages {
            let name = name.split(['.', '@']).next().unwrap_or(name).replace('-', "_");
            let short = name.split('_').next().unwrap_or(&name);
            if short == "en" {
                return None;
            }
            for candidate in [name.as_str(), short] {
                let file = dir.join(candidate).join("LC_MESSAGES/putter.mo");
                if let Ok(f) = std::fs::File::open(file)
                    && let Ok(c) = ::gettext::Catalog::parse(f)
                {
                    return Some(c);
                }
            }
        }
        None
    };
    let _ = CATALOG.set(find());
}

fn catalog() -> Option<&'static ::gettext::Catalog> {
    CATALOG.get()?.as_ref()
}

pub fn gettext(text: impl Into<String>) -> String {
    let text = text.into();
    match catalog() {
        Some(c) => c.gettext(&text).to_owned(),
        None => text,
    }
}

pub fn ngettext(one: impl Into<String>, many: impl Into<String>, n: u32) -> String {
    let (one, many) = (one.into(), many.into());
    match catalog() {
        Some(c) => c.ngettext(&one, &many, u64::from(n)).to_owned(),
        None if n == 1 => one,
        None => many,
    }
}
