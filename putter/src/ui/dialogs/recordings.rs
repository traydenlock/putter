//! Session recordings.
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::{Pixels, Point};
use rustconn_core::session::recording::{RecordingEntry, RecordingManager, default_recordings_dir};

use super::{ask_text, confirm, fail, read, win};
use crate::i18n::{i18n, i18n_f};
use crate::terminal::playback::Playback;
use crate::toast;
use crate::ui::form::{Dialog, Form};

fn duration(secs: f64) -> String {
    let t = secs as u64;
    let (h, m, s) = (t / 3600, t % 3600 / 60, t % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m {s:02}s"),
        _ => format!("{h}h {m:02}m {s:02}s"),
    }
}
fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.),
    }
}
fn name(e: &RecordingEntry) -> &str {
    e.metadata.display_name.as_deref().unwrap_or(&e.metadata.connection_name)
}
fn manager() -> Option<RecordingManager> {
    let dir = default_recordings_dir();
    if dir.is_none() {
        fail("Error", &i18n("Cannot determine recordings directory."));
    }
    dir.map(RecordingManager::new)
}
fn matching(all: &[RecordingEntry], query: &str) -> Vec<RecordingEntry> {
    let q = query.to_lowercase();
    let hit = |e: &&RecordingEntry| {
        name(e).to_lowercase().contains(&q) || e.metadata.connection_name.to_lowercase().contains(&q)
    };
    all.iter().filter(hit).cloned().collect()
}
fn details(e: &RecordingEntry) -> String {
    let m = &e.metadata;
    let at = m.created_at.format("%Y-%m-%d %H:%M");
    format!("{at}   {}   {}", duration(m.duration_secs), size(m.total_size_bytes))
}

#[derive(Default)]
struct Recordings {
    query: String,
    all: Vec<RecordingEntry>,
    error: Option<String>,
    export: PathBuf,
    /// The data file of an import, while its timing file is chosen.
    data: Option<PathBuf>,
}
impl Recordings {
    fn load(&mut self) {
        self.error = None;
        match default_recordings_dir().map(|d| RecordingManager::new(d).list()) {
            Some(Ok(all)) => self.all = all,
            Some(Err(e)) => self.error = Some(e.to_string()),
            None => {}
        }
    }
    fn import(&mut self, data: &Path, timing: &Path) {
        let Some(m) = manager() else { return };
        match m.import(data, timing) {
            Ok(_) => toast::show_success(&i18n("Recording imported successfully")),
            Err(e) => fail("Error", &format!("{}: {e}", i18n("Import failed"))),
        }
    }
}
impl Dialog for Recordings {
    fn size(&self) -> (f32, f32) {
        (640., 560.)
    }
    fn draw(&mut self, f: &mut Form) {
        self.load();
        f.title(i18n("Recordings"));
        if f.header_end_icon("folder-open", "Import recording") {
            toast::show_info(&i18n("Select Data File"));
            f.choose_files("data", false, false);
        }
        if let Some(p) = f.chosen("data").and_then(|p| p.into_iter().next()) {
            // The two files of a recording are usually next to each other.
            let timing = p.with_extension("timing");
            if timing.is_file() {
                self.import(&p, &timing);
                self.load();
            } else {
                self.data = Some(p);
                toast::show_info(&i18n("Select Timing File"));
                f.choose_files("timing", false, false);
            }
        }
        if let Some(t) = f.chosen("timing").and_then(|p| p.into_iter().next())
            && let Some(d) = self.data.take()
        {
            self.import(&d, &t);
            self.load();
        }
        if let Some(dir) = f.chosen("export").and_then(|p| p.into_iter().next())
            && let Some(m) = manager()
        {
            match m.export(&self.export, &dir) {
                Ok(_) => toast::show_success(&i18n("Recording exported successfully")),
                Err(e) => fail("Error", &format!("{}: {e}", i18n("Export failed"))),
            }
        }
        f.search("Search recordings…", &mut self.query);
        if let Some(e) = &self.error {
            f.empty(
                "triangle-alert",
                "Could Not Load Recordings",
                &i18n_f("The recordings folder could not be read: {}", &[e]),
            );
            return;
        }
        let shown = matching(&self.all, &self.query);
        if shown.is_empty() {
            f.empty(
                "cassette-tape",
                "No Recordings",
                "Session recordings will appear here. Use the context menu to start recording a session.",
            );
            return;
        }
        let buttons = [
            ("play", "Play recording"),
            ("pencil", "Rename Recording"),
            ("save", "Export Recording"),
            ("trash", "Delete recording"),
        ];
        f.group("", "", |f| {
            for e in shown {
                let hit = f.item(&e.data_path, "cassette-tape", name(&e), &details(&e), &[], &buttons, false);
                let path = e.data_path.clone();
                match hit.button {
                    Some(0) => {
                        f.close = true;
                        play(&e);
                    }
                    Some(1) => ask_text(
                        i18n("Rename Recording"),
                        i18n("Enter a new display name for this recording."),
                        i18n("Rename"),
                        name(&e).to_string(),
                        |t| if t.trim().is_empty() { Err(String::new()) } else { Ok(()) },
                        move |t| {
                            if let Some(Err(e)) = manager().map(|m| m.rename(&path, t.trim())) {
                                fail(
                                    "Could Not Rename Recording",
                                    &i18n_f("The recording could not be renamed: {}", &[&e.to_string()]),
                                );
                            }
                            crate::ui::refresh();
                        },
                    ),
                    Some(2) => {
                        self.export = path;
                        f.choose_files("export", true, false);
                    }
                    Some(_) => {
                        let what = i18n("This will permanently remove the recording files from disk.");
                        let body = format!("{}\n\n{what}", name(&e));
                        confirm("Delete Recording?", &body, "Delete", move || {
                            if let Some(Err(e)) = manager().map(|m| m.delete(&path)) {
                                fail(
                                    "Could Not Delete Recording",
                                    &i18n_f("The recording could not be deleted: {}", &[&e.to_string()]),
                                );
                            }
                            crate::ui::refresh();
                        });
                    }
                    None => {}
                }
            }
        });
    }
}
fn play(e: &RecordingEntry) {
    if let (Some(w), Some(settings)) = (win(), read(|s| s.settings().terminal.clone())) {
        w.terminal_notebook.open_playback_tab(e, &settings);
    }
}
pub fn manage() {
    crate::ui::open(Recordings::default());
}

/// Chooses another recording for a playback tab.
struct Pick {
    play: Rc<Playback>,
    query: String,
    all: Vec<RecordingEntry>,
}
impl Dialog for Pick {
    fn size(&self) -> (f32, f32) {
        (420., 440.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Recordings"));
        f.search("Search recordings…", &mut self.query);
        f.group("", "", |f| {
            for e in matching(&self.all, &self.query) {
                if f.item(&e.data_path, "cassette-tape", name(&e), &details(&e), &[], &[], true).clicked {
                    self.play.load(e);
                    f.close = true;
                }
            }
        });
    }
}
pub fn pick(play: Rc<Playback>, _: Point<Pixels>) {
    let all = default_recordings_dir().and_then(|d| RecordingManager::new(d).list().ok()).unwrap_or_default();
    crate::ui::open(Pick { play, query: String::new(), all });
}
