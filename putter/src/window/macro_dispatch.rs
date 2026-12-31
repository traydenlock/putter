//! Runs the command macros of a connection from their keys.
use super::*;
use rustconn_core::Variable;
use rustconn_core::models::CommandMacro;
use rustconn_core::variables::{VariableManager, VariableScope};
use crate::i18n::i18n_f;
use crate::toast::ToastType;

impl MainWindow {
    /// Sends the macro bound to a key press. False when none is.
    pub fn fire_macro(self: &Rc<Self>, k: &gpui_kit::Keystroke) -> bool {
        let nb = &self.terminal_notebook;
        let Some(session_id) = nb.get_active_session_id().filter(|s| nb.get_terminal(*s).is_some()) else {
            return false;
        };
        let Some(info) = nb.get_session_info(session_id) else { return false };
        let accel = {
            let Ok(s) = self.state.try_borrow() else { return false };
            let Some(c) = s.get_connection(info.connection_id) else { return false };
            if !crate::command_macros::protocol_takes_macros(c.protocol_config.protocol_type()) {
                return false;
            }
            crate::command_macros::registrable_keybinds(&c.automation.command_macros, &s.settings().keybindings)
                .into_iter()
                .find(|a| crate::accel::parse(a).is_some_and(|a| a.matches(k)))
        };
        let Some(accel) = accel else { return false };
        self.send_macro(session_id, &info, &accel);
        true
    }
    fn send_macro(self: &Rc<Self>, session_id: Uuid, info: &crate::terminal::TerminalSession, accel: &str) {
        let window = crate::gtk4::Widget;
        let notebook = self.terminal_notebook.clone();
        let (macro_, connection, global_variables, problem) = {
            let Ok(state_ref) = self.state.try_borrow() else {
                return;
            };
            let Some(connection) = state_ref.get_connection(info.connection_id) else {
                return;
            };
            if !crate::command_macros::protocol_takes_macros(
                connection.protocol_config.protocol_type(),
            ) {
                return;
            }
            let connection_macros = &connection.automation.command_macros;
            let Some(index) = connection_macros.iter().position(|m| {
                crate::command_macros::bound_keybind(m).is_some_and(|k| {
                    rustconn_core::config::keybindings::accelerators_equivalent(k, accel)
                })
            }) else {
                // Registered for a macro that has since been edited away.
                                return;
            };
            let problem = crate::command_macros::macro_problem(
                connection_macros,
                index,
                &state_ref.settings().keybindings,
            );
            (
                connection_macros[index].clone(),
                connection.clone(),
                // Only the secrets the macro's own text references are read.
                super::protocols::globals_for_texts(
                    &state_ref,
                    [connection_macros[index].command.as_str()],
                    &connection
                        .local_variables
                        .values()
                        .map(|v| Variable::new(&v.name, &v.value))
                        .collect::<Vec<_>>(),
                ),
                problem,
            )
        };

        if let Some(problem) = problem {
            tracing::warn!(
                macro_name = %macro_.name,
                reason = %problem,
                "command macro not sent: it fails validation"
            );
            show_not_sent(&window, &macro_, &problem);
            return;
        }

        let mut variables = VariableManager::new();
        for var in super::protocols::automation_variables_base(&connection, &global_variables) {
            variables.set_global(var);
        }
        // Same rule as an Expect response: the credential is copied out of the
        // cache only when the command asks for it, into a secret variable that
        // scrubs itself on drop. Never the child-process password token.
        if references(&macro_.command, "password")
            && let Some(password) =
                super::protocols::cached_connection_password(&self.state, connection.id)
        {
            use secrecy::ExposeSecret;
            variables.set_global(Variable::new_secret("password", password.expose_secret()));
        }

        let asks = match variables.collect_ask_requests(&macro_.command, VariableScope::Global) {
            Ok(asks) => asks,
            Err(e) => {
                tracing::warn!(macro_name = %macro_.name, error = %e, "command macro not sent");
                show_not_sent(
                    &window,
                    &macro_,
                    &i18n("The command has an invalid ${…} reference"),
                );
                return;
            }
        };
        if asks.is_empty() {
            send_rendered(&window, &notebook, session_id, &macro_, &variables);
            return;
        }

        // Ask first, then send to the session that was focused when the key was
        // pressed. Everything the callback holds is weak or owned by it.
        let pending = RefCell::new(Some(variables));
        let window_weak = window.downgrade();
        let notebook_weak = Rc::downgrade(&notebook);
        let macro_for_answer = macro_.clone();
        crate::dialogs::show_macro_ask_dialog(&window, &macro_.name, &asks, move |answers| {
            let Some(answers) = answers else {
                return;
            };
            let (Some(window), Some(notebook), Some(mut variables)) = (
                window_weak.upgrade(),
                notebook_weak.upgrade(),
                pending.borrow_mut().take(),
            ) else {
                return;
            };
            for answer in answers {
                variables.set_global(answer);
            }
            send_rendered(
                &window,
                &notebook,
                session_id,
                &macro_for_answer,
                &variables,
            );
        });
    }
}

/// Whether `command` contains a `${name}` reference.
fn references(command: &str, name: &str) -> bool {
    VariableManager::parse_references(command).is_ok_and(|refs| refs.iter().any(|r| r == name))
}

/// Renders `macro_` against `variables` and types it into `session_id`, or
/// explains in a toast why it was not sent. Unresolved references are never
/// typed literally.
fn send_rendered(
    window: &crate::adw::ApplicationWindow,
    notebook: &TerminalNotebook,
    session_id: Uuid,
    macro_: &CommandMacro,
    variables: &VariableManager,
) {
    match macro_.render_for_terminal(variables, VariableScope::Global) {
        Ok(sub) if sub.unresolved.is_empty() => {
            notebook.send_text_to_session(session_id, &sub.text);
        }
        Ok(sub) => {
            // Names only, never values.
            tracing::warn!(
                macro_name = %macro_.name,
                unresolved = %sub.unresolved.join(", "),
                "command macro not sent: undefined variables"
            );
            let reason = if sub.unresolved.iter().any(|n| n == "password") {
                i18n(
                    "No password is available for this connection yet. Connect with a saved or entered password first.",
                )
            } else {
                let names = sub
                    .unresolved
                    .iter()
                    .map(|n| format!("${{{n}}}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                i18n_f("Undefined variables: {}", &[&names])
            };
            show_not_sent(window, macro_, &reason);
        }
        Err(e) => {
            tracing::warn!(
                macro_name = %macro_.name,
                error = %e,
                "command macro not sent: variable substitution rejected the value"
            );
            show_not_sent(
                window,
                macro_,
                &i18n("A variable value contains characters that cannot be typed into a terminal"),
            );
        }
    }
}

/// Shows the "macro not sent" warning toast with `reason`.
fn show_not_sent(window: &crate::adw::ApplicationWindow, macro_: &CommandMacro, reason: &str) {
    let name = if macro_.name.trim().is_empty() {
        i18n("Command macro")
    } else {
        macro_.name.clone()
    };
    crate::toast::show_toast_on_window(
        window,
        &i18n_f("“{}” was not sent. {}", &[&name, reason]),
        ToastType::Warning,
    );
}
