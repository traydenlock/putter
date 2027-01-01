//! Output of the session's command: filters, observers, relays and what the
//! remote side printed since the connection began.
use super::*;

const GRID_SIZE_POLL: std::time::Duration = std::time::Duration::from_millis(100);

pub(super) fn grid_size(t: &Terminal) -> (u16, u16) {
    let clamp = |v: i64| u16::try_from(v.max(0)).unwrap_or(u16::MAX);
    (clamp(t.row_count()), clamp(t.column_count()))
}

pub(super) fn rows_text(t: &Terminal, first: i64, last: i64) -> String {
    t.text_range_format(crate::vte4::Format::Text, first, 0, last, t.column_count())
        .0
        .unwrap_or_default()
}

fn connection_start_row(
    t: &Terminal,
    start: Option<&output_start::OutputStart>,
    cursor_row: i64,
) -> Option<(i64, Option<String>, Option<output_start::OutputStart>)> {
    use output_start::OutputStart as S;
    let (last_line, fed_at_row) = match start {
        None => return Some((0, None, None)),
        Some(S::Row(base)) => return Some((*base, None, None)),
        Some(S::BelowBanner { row, last_line }) => return Some((*row, Some(last_line.clone()), None)),
        Some(S::AfterBanner { last_line, fed_at_row }) => (last_line, *fed_at_row),
    };
    let first = output_start::search_first_row(fed_at_row, cursor_row);
    let rows: Vec<String> = (first..=cursor_row).map(|r| rows_text(t, r, r)).collect();
    if let Some(row) = output_start::row_below_banner(&rows, first, last_line) {
        let resolved = S::BelowBanner { row, last_line: last_line.clone() };
        Some((row, Some(last_line.clone()), Some(resolved)))
    } else {
        let row = output_start::base_without_banner(fed_at_row, cursor_row)?;
        Some((row, None, Some(S::Row(row))))
    }
}

impl TerminalNotebook {
    pub fn set_output_filter(
        &self,
        id: Uuid,
        postpend: Option<&rustconn_core::models::PostpendCommand>,
    ) {
        let argv = postpend.and_then(rustconn_core::models::PostpendCommand::filter_argv);
        let Some(argv) = argv else {
            self.output_filters.borrow_mut().remove(&id);
            return;
        };
        if !super::child_env::filter_program_is_runnable(&argv[0]) {
            crate::toast::show_error_toast_on_active_window(&i18n_f(
                "Output filter '{}' is not installed; session output is not filtered",
                &[&argv[0]],
            ));
            self.output_filters.borrow_mut().remove(&id);
            return;
        }
        self.output_filters.borrow_mut().insert(id, argv);
    }
    pub(super) fn wrap_in_output_filter(&self, id: Uuid, argv: &[&str]) -> Option<String> {
        // `cmd` cannot pipe a session: the program would lose its console.
        if cfg!(windows) {
            return None;
        }
        let filters = self.output_filters.borrow();
        let refs: Vec<&str> = filters.get(&id)?.iter().map(String::as_str).collect();
        Some(rustconn_core::shell_escape::pipe_argv_through(argv, &refs))
    }
    pub(super) fn deliver_output_to(
        &self,
        id: Uuid,
        terminal: &Terminal,
        output: pty_relay::OutputStream,
    ) -> async_channel::Receiver<()> {
        let terminal = terminal.downgrade();
        let observers = self.output_observers.clone();
        let (tx, rx) = async_channel::bounded::<()>(1);
        glib::spawn_future_local(async move {
            // Dropped when the output ends, which tells the exit watcher.
            let _drained = tx;
            let mut mouse = mouse_capture::MouseCaptureFilter::default();
            while let Ok(chunk) = output.recv().await {
                let bytes = mouse.push(&chunk);
                if let Some(t) = terminal.upgrade()
                    && !bytes.is_empty()
                {
                    t.feed(&bytes);
                }
                let handlers = observers.borrow().get(&id).cloned().unwrap_or_default();
                for h in handlers {
                    h(&bytes);
                }
            }
        });
        rx
    }
    pub(super) fn forward_input_from(&self, id: Uuid, terminal: &Terminal) {
        if !self.commit_forwarded.borrow_mut().insert(id) {
            return;
        }
        let relays = self.pty_relays.clone();
        terminal.connect_commit(move |_, text, size| {
            if let Some(relay) = relays.borrow().get(&id) {
                relay.write_input(&pty_relay::commit_bytes(text, size));
            }
        });
    }
    pub(super) fn watch_grid_size(&self, id: Uuid, terminal: &Terminal) {
        let terminal = terminal.downgrade();
        let relays = self.pty_relays.clone();
        let source = glib::timeout_add_local(GRID_SIZE_POLL, move || {
            let relays = relays.borrow();
            let (Some(t), Some(relay)) = (terminal.upgrade(), relays.get(&id)) else {
                return glib::ControlFlow::Break;
            };
            let (rows, cols) = grid_size(&t);
            relay.sync_size(rows, cols);
            glib::ControlFlow::Continue
        });
        if let Some(old) = self.pty_size_timers.borrow_mut().insert(id, source) {
            old.remove();
        }
    }
    pub fn add_output_observer(&self, id: Uuid, f: impl Fn(&[u8]) + 'static) {
        self.output_observers.borrow_mut().entry(id).or_default().push(Rc::new(f));
    }
    pub(super) fn teardown_relay(&self, id: Uuid) {
        if let Some(timer) = self.pty_size_timers.borrow_mut().remove(&id) {
            timer.remove();
        }
        drop(self.pty_relays.borrow_mut().remove(&id));
    }
    /// What the remote side printed since the connection began.
    pub fn connection_output(&self, id: Uuid) -> Option<ConnectionOutput> {
        let t = self.get_terminal(id)?;
        let start = self.cursor_row_base.borrow().get(&id).cloned();
        let cursor_row = t.cursor_position().1;
        let (base, banner, resolved) = connection_start_row(&t, start.as_ref(), cursor_row)?;
        if let Some(r) = resolved {
            self.cursor_row_base.borrow_mut().insert(id, r);
        }
        let first = base.min(cursor_row).max(cursor_row - output_start::BANNER_SEARCH_ROWS);
        let screen_replaced = cursor_row < base
            && banner.is_some_and(|line| {
                let first = (cursor_row - output_start::BANNER_SEARCH_ROWS).max(0);
                !output_start::shows_banner(&rows_text(&t, first, cursor_row), &line)
            });
        Some(ConnectionOutput {
            row: (cursor_row - base).max(0),
            text: rows_text(&t, first, cursor_row),
            screen_replaced,
        })
    }
    /// Calls `decide` after each output until it returns true.
    pub fn watch_connection_output(
        self: &Rc<Self>,
        id: Uuid,
        decide: impl Fn(Option<&ConnectionOutput>) -> bool + 'static,
    ) {
        let Some(t) = self.get_terminal(id) else { return };
        let started = self.session_started_at(id);
        let notebook = Rc::downgrade(self);
        let handler: Rc<Cell<Option<SignalHandlerId>>> = Rc::default();
        let h = handler.clone();
        handler.set(Some(t.connect_contents_changed(move |t| {
            let done = notebook.upgrade().is_none_or(|n| {
                n.session_started_at(id) != started || decide(n.connection_output(id).as_ref())
            });
            if done && let Some(sig) = h.take() {
                t.disconnect(sig);
            }
        })));
    }
    pub fn display_connect_banner(&self, id: Uuid, banner: &str) {
        let Some(fed_at_row) = self.get_terminal(id).map(|t| t.cursor_position().1) else { return };
        self.display_output(id, banner);
        self.cursor_row_base.borrow_mut().insert(
            id,
            output_start::OutputStart::AfterBanner {
                last_line: output_start::banner_last_line(banner),
                fed_at_row,
            },
        );
    }
}
