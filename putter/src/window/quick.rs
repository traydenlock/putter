//! Sessions of Quick Connect, which belong to no saved connection.
use std::rc::Rc;
use uuid::Uuid;

use super::*;
use crate::embedded_rdp::{EmbeddedRdpWidget, RdpConfig as EmbeddedRdpConfig};


/// Parameters for a quick connect session
pub struct QuickConnectParams {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<secrecy::SecretString>,
}

/// Starts a quick Telnet connection, returning its session unless the client
/// is missing and the user was sent to install it.
pub fn start_quick_telnet(
    notebook: &SharedNotebook,
    state: Option<&SharedAppState>,
    params: &QuickConnectParams,
    terminal_settings: &rustconn_core::config::TerminalSettings,
) -> Option<Uuid> {
    // A quick connection has no sidebar row or history record. If telnet is
    // missing, show the same prompt as the saved-connection path before
    // creating a tab that would only carry the spawn failure. The dialog is
    // parented to the main window, not the quick-connect dialog, which closes
    // right after this returns. No dialog means the old spawn failure.
    if !rustconn_core::which::is_available("telnet")
        && crate::dialogs::present_missing_client(&notebook.widget(), "telnet")
    {
        return None;
    }

    let session_id = notebook.create_terminal_tab_with_settings(
        Uuid::nil(),
        &format!("Quick: {}", params.host),
        "telnet",
        None,
        terminal_settings,
        None,
        &[],
    );
    // A quick connection has no rules of its own, but the built-in and global
    // rules apply to it like to any other connection (issue #343).
    if let Some(state) = state {
        super::protocols::apply_highlight_rules(state, notebook, session_id, &[]);
    }
    notebook.spawn_telnet(
        session_id,
        &params.host,
        params.port,
        &[],
        rustconn_core::models::BackspaceSends::Automatic,
        rustconn_core::models::DeleteSends::Automatic,
    );
    Some(session_id)
}


/// Starts a quick SSH connection
pub fn start_quick_ssh(
    notebook: &SharedNotebook,
    state: Option<&SharedAppState>,
    params: &QuickConnectParams,
    terminal_settings: &rustconn_core::config::TerminalSettings,
) -> Option<Uuid> {
    let session_id = notebook.create_terminal_tab_with_settings(
        Uuid::nil(),
        &format!("Quick: {}", params.host),
        "ssh",
        None,
        terminal_settings,
        None,
        &[],
    );
    // Built-in and global highlight rules, as for any connection (issue #343).
    if let Some(state) = state {
        super::protocols::apply_highlight_rules(state, notebook, session_id, &[]);
    }
    notebook.spawn_ssh(
        session_id,
        &params.host,
        params.port,
        params.username.as_deref(),
        None,
        &[],
        false,
        None,
        None,
        None,
        false,
    );
    Some(session_id)
}


/// Starts a quick RDP connection
pub fn start_quick_rdp(
    notebook: &SharedNotebook,
    split_view: &SharedSplitView,
    sidebar: &SharedSidebar,
    params: &QuickConnectParams,
) -> Option<Uuid> {
    let embedded_widget = EmbeddedRdpWidget::new();

    let mut embedded_config = EmbeddedRdpConfig::new(&params.host)
        .with_port(params.port)
        .with_resolution(1920, 1080)
        .with_clipboard(true);

    if let Some(ref user) = params.username {
        embedded_config = embedded_config.with_username(user);
    }

    if let Some(ref pass) = params.password {
        use secrecy::ExposeSecret;
        embedded_config = embedded_config.with_password(pass.expose_secret());
    }

    let embedded_widget = Rc::new(embedded_widget);
    let session_id = Uuid::new_v4();

    // Connect state change callback
    let notebook_for_state = notebook.clone();
    let sidebar_for_state = sidebar.clone();
    let connection_id = Uuid::nil();
    embedded_widget.connect_state_changed(move |rdp_state| match rdp_state {
        // The quit ended the session: leave the tab and the sidebar row alone.
        crate::embedded_rdp::RdpConnectionState::Disconnected
        | crate::embedded_rdp::RdpConnectionState::Error
            if crate::shutdown::ignores_session_ends() =>
        {
            notebook_for_state.stop_recording(session_id);
        }
        crate::embedded_rdp::RdpConnectionState::Disconnected => {
            notebook_for_state.stop_recording(session_id);
            notebook_for_state.mark_tab_disconnected(session_id);
            sidebar_for_state.decrement_session_count(
                &connection_id.to_string(),
                session_id,
                false,
            );
        }
        crate::embedded_rdp::RdpConnectionState::Connected => {
            notebook_for_state.mark_tab_connected(session_id);
        }
        // A quick connection keeps its tab when it fails: mark it, as an
        // ended one is.
        crate::embedded_rdp::RdpConnectionState::Error => {
            notebook_for_state.mark_tab_disconnected(session_id);
        }
        crate::embedded_rdp::RdpConnectionState::Connecting => {}
    });

    // Connect reconnect callback
    let widget_for_reconnect = embedded_widget.clone();
    embedded_widget.connect_reconnect(move || {
        if let Err(e) = widget_for_reconnect.reconnect() {
            tracing::error!("RDP reconnect failed: {}", e);
        }
    });

    // Start connection
    let connect_failed = embedded_widget.connect(&embedded_config).is_err_and(|e| {
        tracing::error!("RDP connection failed for '{}': {}", params.host, e);
        true
    });

    notebook.add_embedded_rdp_tab(
        session_id,
        Uuid::nil(),
        &format!("Quick: {}", params.host),
        embedded_widget,
    );
    if connect_failed {
        // The tab stays: mark it failed, as every ended session is.
        notebook.mark_tab_disconnected(session_id);
    }

    // Show notebook for RDP session
    notebook.show_tab_view_content();
    Some(session_id)
}


/// Starts a quick VNC connection
pub fn start_quick_vnc(
    notebook: &SharedNotebook,
    split_view: &SharedSplitView,
    sidebar: &SharedSidebar,
    params: &QuickConnectParams,
) -> Option<Uuid> {
    let session_id = notebook.create_vnc_session_tab_with_host(
        Uuid::nil(),
        &format!("Quick: {}", params.host),
        &params.host,
    );

    // Get the VNC widget and initiate connection
    if let Some(vnc_widget) = notebook.get_vnc_widget(session_id) {
        let vnc_config = rustconn_core::models::VncConfig::default();

        // Connect state change callback
        let notebook_for_state = notebook.clone();
        let sidebar_for_state = sidebar.clone();
        let connection_id = Uuid::nil();
        vnc_widget.connect_state_changed(move |vnc_state| {
            // The quit ended the session: leave the tab and the sidebar row alone.
            if matches!(
                vnc_state,
                crate::session::SessionState::Disconnected | crate::session::SessionState::Error(_)
            ) && crate::shutdown::ignores_session_ends()
            {
                notebook_for_state.stop_recording(session_id);
            } else if vnc_state == crate::session::SessionState::Disconnected {
                notebook_for_state.stop_recording(session_id);
                notebook_for_state.mark_tab_disconnected(session_id);
                sidebar_for_state.decrement_session_count(
                    &connection_id.to_string(),
                    session_id,
                    false,
                );
            } else if vnc_state == crate::session::SessionState::Connected {
                notebook_for_state.mark_tab_connected(session_id);
            } else if matches!(vnc_state, crate::session::SessionState::Error(_)) {
                // A quick connection keeps its tab when it fails: mark it, as
                // an ended one is.
                notebook_for_state.mark_tab_disconnected(session_id);
            }
        });

        // Connect reconnect callback
        let widget_for_reconnect = vnc_widget.clone();
        vnc_widget.connect_reconnect(move || {
            if let Err(e) = widget_for_reconnect.reconnect() {
                tracing::error!("VNC reconnect failed: {}", e);
            }
        });

        // Initiate connection with password if provided
        let pw_exposed = params.password.as_ref().map(|s| {
            use secrecy::ExposeSecret;
            zeroize::Zeroizing::new(s.expose_secret().to_string())
        });
        if let Err(e) = vnc_widget.connect_with_config(
            &params.host,
            params.port,
            pw_exposed.as_ref().map(|z| z.as_str()),
            &vnc_config,
            rustconn_core::vnc_client::VncTransport::Direct,
        ) {
            tracing::error!("Failed to connect VNC session '{}': {}", params.host, e);
            // The tab stays: mark it failed, as every ended session is.
            notebook.mark_tab_disconnected(session_id);
        }
    }

    // Show notebook for VNC session
    notebook.show_tab_view_content();
    Some(session_id)
}

