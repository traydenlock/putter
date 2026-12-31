//! How the environment of a connection is shown.
use rustconn_core::models::Environment;

use crate::i18n::{i18n, i18n_f};

const SHORT_BADGE_CHARS: usize = 8;

/// The translated full name: "Production", "Staging", "Development" or the
/// custom label. `None` for `Inherit`.
#[must_use]
pub fn display_name(environment: &Environment) -> Option<String> {
    match environment {
        Environment::Inherit => None,
        Environment::Production => Some(i18n("Production")),
        Environment::Staging => Some(i18n("Staging")),
        Environment::Development => Some(i18n("Development")),
        Environment::Other(label) => Some(label.clone()),
    }
}

/// The short word for a tab title, for example `PROD`. `None` for `Inherit`.
#[must_use]
pub fn short_badge(environment: &Environment) -> Option<String> {
    match environment {
        Environment::Inherit => None,
        Environment::Production => Some(i18n("PROD")),
        Environment::Staging => Some(i18n("STAGE")),
        Environment::Development => Some(i18n("DEV")),
        Environment::Other(label) => Some(
            label
                .chars()
                .take(SHORT_BADGE_CHARS)
                .collect::<String>()
                .to_uppercase(),
        ),
    }
}

/// The tooltip and accessible-description line, `Environment: Production`.
#[must_use]
pub fn description_line(environment: &Environment) -> Option<String> {
    display_name(environment).map(|name| i18n_f("Environment: {}", &[&name]))
}

/// Whether a custom label reads like Production without being it, such as
/// `prod-eu` or `Prod EU`: only the whole label turns the guardrails on.
#[must_use]
pub fn looks_like_production_label(label: &str) -> bool {
    let label = label.trim();
    label
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("prod"))
        && !Environment::from_label(label).is_production()
}

