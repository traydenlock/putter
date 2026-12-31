//! Reads the session logs.
use std::path::PathBuf;

use super::parts::Job;
use super::win;
use crate::i18n::{i18n, i18n_f};
use crate::ui::form::{Dialog, Form, Row};
use crate::window::MainWindow;

struct Logs {
    dir: PathBuf,
    files: Vec<(PathBuf, Row)>,
    selected: Option<usize>,
    text: String,
    job: Job<Result<String, String>>,
}
fn size(bytes: u64) -> String {
    let b = bytes as f64;
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", b / 1024.),
        1_048_576..1_073_741_824 => format!("{:.1} MB", b / 1_048_576.),
        _ => format!("{:.1} GB", b / 1_073_741_824.),
    }
}
impl Logs {
    fn load(&mut self) {
        let mut all: Vec<_> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
            .map(|e| {
                let m = e.metadata().ok();
                let time = m.as_ref().and_then(|m| m.modified().ok());
                (time, m.map_or(0, |m| m.len()), e.path())
            })
            .collect();
        all.sort_by_key(|f| std::cmp::Reverse(f.0));
        self.files = all
            .into_iter()
            .map(|(time, bytes, path)| {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let time = time
                    .map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_default();
                (path, Row::new("file-text", name, format!("{} • {time}", size(bytes))))
            })
            .collect();
        self.selected = None;
        self.text.clear();
    }
}
impl Dialog for Logs {
    fn size(&self) -> (f32, f32) {
        (900., 620.)
    }
    fn draw(&mut self, f: &mut Form) {
        if let Some(r) = self.job.done() {
            self.text = r.unwrap_or_else(|e| {
                i18n_f("Could not read the log file: {}. The file may have been moved or deleted.", &[&e])
            });
        }
        f.title(i18n("Session Logs"));
        f.subtitle(self.dir.display().to_string());
        if f.header_end_icon("refresh-cw", "Refresh log list") {
            self.load();
        }
        let rows: Vec<Row> = self.files.iter().map(|x| x.1.clone()).collect();
        let text = std::mem::take(&mut self.text);
        let selected = self.selected;
        let hit = f.sides(
            280.,
            |f| {
                f.heading("Log Files");
                if rows.is_empty() {
                    f.empty("file-text", "No log files found", "");
                }
                f.list("logs", 0., selected, &rows, false)
            },
            |f| {
                f.heading("Log Content");
                f.text_view(&text);
            },
        );
        self.text = text;
        if let Some(i) = hit.clicked.or(hit.opened) {
            self.selected = Some(i);
            self.text = i18n("Loading…");
            let path = self.files[i].0.clone();
            self.job.start(move || {
                let b = std::fs::read(path).map_err(|e| e.to_string())?;
                Ok(String::from_utf8_lossy(&b).into_owned())
            });
        }
    }
}
/// Shows the logs of a connection, or all of them.
pub fn open(connection: Option<uuid::Uuid>) {
    let Some(w) = win() else { return };
    let dir = connection
        .and_then(|c| MainWindow::session_log_dir(&w.state, c))
        .or_else(|| MainWindow::managed_log_dir(&w.state));
    let Some(dir) = dir else { return };
    let mut l = Logs { dir, files: vec![], selected: None, text: String::new(), job: Job::default() };
    l.load();
    crate::ui::open(l);
}
