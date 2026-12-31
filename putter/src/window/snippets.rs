//! Sends snippets to the focused terminal.
use super::*;
use crate::alert;
use crate::i18n::i18n_f;

const CONFIRM_COMMAND_PREVIEW_LIMIT: usize = 400;

/// Shortens a command for display, respecting character boundaries.
pub(crate) fn truncate_command(command: &str) -> String {
    match command.char_indices().nth(CONFIRM_COMMAND_PREVIEW_LIMIT) {
        Some((idx, _)) => format!("{}…", &command[..idx]),
        None => command.to_string(),
    }
}

/// Resolves a snippet's variables from global variables and its own defaults.
///
/// Returns what it could resolve and the names it could not, so a caller can
/// pre-fill the variable dialog with the former and ask only for the latter.
///
/// One function because the two callers had a copy each and they had drifted:
/// `execute_snippet` collected every unresolved name, while
/// `execute_snippet_direct` stopped at the first, so the same snippet arrived at
/// the same dialog with different fields pre-filled depending on which menu the
/// user came from. That only became visible once the direct path started opening
/// the dialog at all instead of dropping the snippet.
pub fn resolve_snippet_variables(
    snippet: &rustconn_core::models::Snippet,
    state: &SharedAppState,
) -> (std::collections::HashMap<String, String>, Vec<String>) {
    use rustconn_core::variables::{VariableManager, VariableScope};

    let variables = rustconn_core::snippet::SnippetManager::extract_variables(&snippet.command);

    let state_ref = state.borrow();
    // Only the secrets the snippet's own text references are read (issue #516).
    let global_variables =
        super::protocols::globals_for_texts(&state_ref, [snippet.command.as_str()], &[]);
    drop(state_ref);

    let mut var_manager = VariableManager::new();
    for var in &global_variables {
        var_manager.set_global(var.clone());
    }

    let mut resolved = std::collections::HashMap::new();
    let mut unresolved = Vec::new();

    for var_name in &variables {
        match var_manager.resolve(var_name, VariableScope::Global) {
            Ok(value) => {
                resolved.insert(var_name.clone(), value);
            }
            // A global variable is the first choice; the snippet's own default is
            // the fallback. Neither means the user has to be asked.
            Err(_) => {
                if let Some(default) = snippet
                    .variables
                    .iter()
                    .find(|v| &v.name == var_name)
                    .and_then(|v| v.default_value.clone())
                {
                    resolved.insert(var_name.clone(), default);
                } else {
                    unresolved.push(var_name.clone());
                }
            }
        }
    }

    (resolved, unresolved)
}

/// Sends `command` once the user agreed, if the snippet asks for that.
pub fn send(nb: &SharedNotebook, session: Uuid, snippet: &rustconn_core::models::Snippet, command: String, always_ask: bool) {
    let go = {
        let (nb, command) = (nb.clone(), command.clone());
        move || nb.send_text_to_session(session, &format!("{command}\n"))
    };
    if !snippet.confirm_before_run && !always_ask {
        go();
        return;
    }
    alert::show_confirm(
        &crate::gtk4::Widget,
        &i18n("Execute Snippet?"),
        &i18n_f("This runs “{}” in the active session:\n\n{}", &[&snippet.name, &truncate_command(&command)]),
        &i18n("Run"),
        true,
        move |ok| {
            if ok {
                go();
            }
        },
    );
}
