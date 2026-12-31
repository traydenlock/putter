//! Import: reads connections of other programs, shows them for review, adds
//! the ticked ones.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rustconn_core::error::ImportError;
use rustconn_core::export::NativeExport;
use rustconn_core::import::*;
use rustconn_core::models::Connection;
use uuid::Uuid;

use super::parts::Job;
use super::{fail, read, reload, write};
use crate::dialogs::ImportUpdate;
use crate::i18n::{i18n, i18n_f, ni18n_f};
use crate::state::{IMPORT_UPDATE_BACKUP_FILE, ImportBackup, ImportUpdateReport};
use crate::toast::{self, ToastType};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form, Row};

#[path = "import_read.rs"]
mod readers;
#[path = "import_text.rs"]
mod text;
use text::*;

/// Id, name, what it reads.
const SOURCES: [(&str, &str, &str); 20] = [
    ("native_file", "RustConn Native (.rcn)", "Import from a RustConn native export file"),
    ("ansible", "Ansible Inventory", "Import from Ansible inventory files"),
    ("ansible_file", "Ansible Inventory File", "Import from a specific Ansible inventory file"),
    ("asbru", "Asbru-CM", "Import from Asbru-CM/PAC Manager config"),
    ("asbru_file", "Asbru-CM YAML File", "Import from a specific Asbru-CM YAML file"),
    ("csv_file", "CSV", "Import connections from a CSV file"),
    ("libvirt", "Libvirt / GNOME Boxes", "Import VMs from libvirt domain XML files"),
    ("libvirt_daemon", "Libvirt Daemon (virsh)", "Query running libvirtd for VMs (requires virsh)"),
    ("libvirt_file", "Libvirt XML File", "Import from a libvirt domain XML or virsh dumpxml output"),
    ("mobaxterm_file", "MobaXterm (.mxtsessions)", "Import from a MobaXterm session export file"),
    ("putty_file", "PuTTY (.reg)", "Import from a PuTTY/KiTTY registry export file"),
    ("mremoteng_file", "mRemoteNG (confCons.xml)", "Import from an mRemoteNG connections file"),
    ("rdp_file", "RDP File (.rdp)", "Import RDP connection from a Microsoft .rdp file"),
    ("rdm_file", "Remote Desktop Manager (JSON)", "Import from a Remote Desktop Manager JSON export file"),
    ("remmina", "Remmina", "Import from Remmina connection files"),
    ("royalts_file", "Royal TS (.rtsz, .rtsx)", "Import from a Royal TS export file"),
    ("ssh_config", "SSH Config", "Import from ~/.ssh/config"),
    ("ssh_config_file", "SSH Config File", "Import from a specific SSH config file"),
    ("vv_file", "Virt-Viewer (.vv)", "Import SPICE/VNC connection from a virt-viewer file"),
    ("multi_file", "Multiple Files (batch)", "Import connections from multiple files at once"),
];
fn available(id: &str) -> bool {
    match id {
        "ansible" => AnsibleInventoryImporter::new().is_available(),
        "asbru" => AsbruImporter::new().is_available(),
        "libvirt" => LibvirtXmlImporter::new().is_available(),
        "libvirt_daemon" => LibvirtDaemonImporter::is_virsh_available(),
        "remmina" => RemminaImporter::new().is_available(),
        "ssh_config" => SshConfigImporter::new().is_available(),
        _ => true,
    }
}

/// The delimiter that the first line of a table uses most.
fn delimiter(path: &Path) -> u8 {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv")) {
        return b'\t';
    }
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let first = text.lines().next().unwrap_or_default();
    let count = |c: char| first.matches(c).count();
    let (commas, semicolons, tabs) = (count(','), count(';'), count('\t'));
    if tabs > commas && tabs > semicolons {
        b'\t'
    } else if semicolons > commas {
        b';'
    } else {
        b','
    }
}
/// Reads one file as the chosen source; the second value names the group.
fn read_file(id: &str, path: &Path) -> (ImportResult, String) {
    use readers::import_or_error as r;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let one = |p: &Path| vec![p.to_path_buf()];
    let result = match id {
        "native_file" => return native(path, name),
        "ssh_config_file" => r(SshConfigImporter::new().import_from_path(path), "SSH config"),
        "asbru_file" => r(AsbruImporter::new().with_password_import(true).import_from_path(path), "Asbru-CM"),
        "ansible_file" => r(AnsibleInventoryImporter::new().import_from_path(path), "Ansible inventory"),
        "royalts_file" => r(RoyalTsImporter::new().import_from_path(path), "Royal TS"),
        "rdm_file" => r(RdmImporter::new().import_from_path(path), "RDM"),
        "mobaxterm_file" => {
            r(MobaXtermImporter::with_path(path.to_path_buf()).import_from_path(path), "MobaXterm")
        }
        "putty_file" => r(PuttyImporter::with_paths(one(path)).import_from_path(path), "PuTTY"),
        "mremoteng_file" => r(MRemoteNgImporter::with_paths(one(path)).import_from_path(path), "mRemoteNG"),
        "libvirt_file" => r(LibvirtXmlImporter::new().import_from_path(path), "Libvirt XML"),
        "vv_file" => r(VirtViewerImporter::new().import_from_path(path), "Virt-Viewer"),
        "rdp_file" => r(RdpFileImporter::new().import_from_path(path), "RDP File"),
        "csv_file" => {
            let options = CsvParseOptions { delimiter: delimiter(path), ..CsvParseOptions::default() };
            r(CsvImporter::with_options(options).import_from_path(path), "CSV")
        }
        _ => readers::import_file_by_extension(path),
    };
    (result, name)
}
/// Our own format, or the file of a cloud sync group.
fn native(path: &Path, name: String) -> (ImportResult, String) {
    if let Ok(n) = NativeExport::from_file(path) {
        let r = ImportResult {
            connections: n.connections,
            groups: n.groups,
            snippets: n.snippets,
            smart_folders: n.smart_folders,
            ..ImportResult::default()
        };
        return (r.with_validation_warnings(), name);
    }
    match rustconn_core::sync::GroupSyncExport::from_file(path) {
        Ok(s) => {
            let root = Uuid::new_v4();
            let convert = |c| rustconn_core::sync::group_export::sync_connection_to_connection(c, root);
            let r = ImportResult {
                connections: s.connections.iter().map(convert).collect(),
                warnings: vec![ImportWarning::CloudSyncImportMode],
                ..ImportResult::default()
            };
            (r.with_validation_warnings(), s.root_group.name)
        }
        Err(e) => {
            let mut r = ImportResult::default();
            r.add_error(ImportError::InvalidEntry { source_name: i18n("RustConn Native"), reason: e.to_string() });
            (r, name)
        }
    }
}

struct Review {
    result: ImportResult,
    preview: ImportPreview,
    updates: UpdateState,
    outcome: HashMap<usize, Result<String, String>>,
    names: HashMap<Uuid, String>,
}
#[derive(Default)]
struct Import {
    available: Vec<bool>,
    at: usize,
    job: Job<(ImportResult, String)>,
    label: String,
    source: String,
    review: Option<Review>,
}
impl Import {
    fn start(&mut self, f: &mut Form) {
        let id = SOURCES[self.at].0;
        if id.ends_with("_file") {
            f.choose_files("file", false, id == "multi_file");
            return;
        }
        let name = readers::get_source_display_name(id);
        self.label = i18n_f("Importing from {}…", &[&name]);
        self.job.start(move || (readers::do_import_blocking(id), name));
    }
    fn read(&mut self, paths: Vec<PathBuf>) {
        let id = SOURCES[self.at].0;
        self.label = match paths.as_slice() {
            [one] => i18n_f("Importing from {}…", &[&one.display().to_string()]),
            many => i18n_f("Importing from {} files…", &[&many.len().to_string()]),
        };
        self.job.start(move || {
            if id != "multi_file" {
                return paths.first().map(|p| read_file(id, p)).unwrap_or_default();
            }
            let mut all = ImportResult::default();
            for p in paths {
                all.merge(readers::import_file_by_extension(&p));
            }
            (all, i18n("Multiple Files"))
        });
    }
    fn got(&mut self, result: ImportResult, source: String) {
        let existing = read(|s| s.list_connections_owned()).unwrap_or_default();
        let preview =
            ImportPreview::from_result(&result, &existing, &[], MergeStrategy::SkipExisting, "import", &source);
        self.source = source;
        self.review = Some(Review {
            result,
            preview,
            names: existing.iter().map(|c| (c.id, c.name.clone())).collect(),
            updates: UpdateState { existing, ..UpdateState::default() },
            outcome: HashMap::new(),
        });
    }
}
impl Dialog for Import {
    fn size(&self) -> (f32, f32) {
        (620., 640.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Import Connections"));
        if let Some((r, source)) = self.job.done() {
            self.got(r, source);
        }
        if self.job.busy {
            f.summary("loader-circle", &i18n("Importing…"), &self.label);
            return;
        }
        if let Some(r) = &mut self.review {
            if r.draw(f, &self.source) {
                f.close = true;
                if let Some(r) = self.review.take() {
                    r.apply(&self.source);
                }
            }
            return;
        }
        f.fill = true;
        if let Some(p) = f.chosen("file").filter(|p| !p.is_empty()) {
            self.read(p);
            crate::ui::refresh();
            return;
        }
        let on = self.available[self.at];
        let go = f.header_end("Import", on);
        f.heading("Select Import Source");
        f.text(i18n("Choose the source from which to import connections:"));
        let rows: Vec<Row> = SOURCES
            .iter()
            .zip(&self.available)
            .map(|((_, name, text), on)| Row {
                end: i18n(if *on { "Available" } else { "Not Found" }),
                ..Row::new("", i18n(name), i18n(text))
            })
            .collect();
        let hit = f.list("sources", 0., Some(self.at), &rows, false);
        if let Some(i) = hit.clicked.or(hit.opened) {
            self.at = i;
        }
        if go || hit.opened.is_some_and(|i| self.available[i]) {
            self.start(f);
            crate::ui::refresh();
        }
    }
}

impl Review {
    /// True when the import goes ahead.
    fn draw(&mut self, f: &mut Form, source: &str) -> bool {
        let r = &self.result;
        if r.connections.is_empty() {
            let more = r.groups.len() + r.snippets.len() + r.smart_folders.len();
            if more == 0 {
                f.heading(if r.errors.is_empty() { "Import Complete" } else { "Import Failed" });
                f.text(format_summary(r, None));
                f.text(format_notes(r, format_warning));
                if f.header_end("Close", true) {
                    f.close = true;
                }
                return false;
            }
            f.cancel_button();
            f.heading("Review Import");
            f.text(i18n_f(
                "No connections were found. You can import {} group(s), {} snippet(s) and {} smart folder(s).",
                &[&r.groups.len().to_string(), &r.snippets.len().to_string(), &r.smart_folders.len().to_string()],
            ));
            f.text(format_notes(r, format_warning));
            return f.header_end("Import", true);
        }
        f.cancel_button();
        let (chosen, updates) = (selected_count(&self.preview), self.updates.ticked.len());
        let go = f.header_end("Import", chosen + updates > 0);
        f.heading("Review Import");
        f.text(self.headline(chosen, updates, source));
        let exact = |p: &PreviewConnection| p.kind == PreviewKind::ExactDuplicate && p.existing_id.is_some();
        if self.preview.connections.iter().any(exact) {
            let mut toggled = false;
            f.group("", "", |f| {
                toggled = f.switch(
                    "Update saved connections",
                    "Instead of skipping exact duplicates, change the saved connection to the settings of the import. Logins and passwords stay as they are. A copy of the connections file is made first.",
                    &mut self.updates.enabled,
                );
            });
            if toggled {
                self.compare();
            }
        }
        for (n, kind) in SECTIONS.into_iter().enumerate() {
            let rows: Vec<usize> = (0..self.preview.connections.len())
                .filter(|i| self.preview.connections[*i].kind == kind)
                .collect();
            if !rows.is_empty() {
                f.scope(("section", n), |f| self.section(f, kind, &rows));
            }
        }
        f.heading("Details");
        f.text(format_notes(&self.result, format_warning));
        go
    }
    fn headline(&self, chosen: usize, updates: usize, source: &str) -> String {
        let total = self.preview.connections.len();
        let mut text = ni18n_f(
            "{} of {} connection selected",
            "{} of {} connections selected",
            total as u32,
            &[&chosen.to_string(), &total.to_string()],
        );
        let to = if updates > 0 {
            text.push_str(", ");
            text.push_str(&ni18n_f(
                "{} saved connection to update",
                "{} saved connections to update",
                updates as u32,
                &[&updates.to_string()],
            ));
            "The new ones are added to the '{} Import' group."
        } else {
            "They are added to the '{} Import' group."
        };
        format!("{text}. {}", i18n_f(to, &[source]))
    }
    /// What an update would change, for every exact duplicate.
    fn compare(&mut self) {
        let u = &mut self.updates;
        u.ticked.clear();
        self.outcome.clear();
        for (i, p) in self.preview.connections.iter_mut().enumerate() {
            if p.kind == PreviewKind::ExactDuplicate {
                p.suggested_action = DuplicateAction::Skip;
                self.outcome.insert(i, Err(String::new()));
            }
        }
        if !u.enabled {
            self.outcome.clear();
            return;
        }
        let jump_host = jump_host_resolver(&self.preview, &u.existing);
        for (i, o) in &mut self.outcome {
            *o = update_of(&self.preview, *i, &u.existing, &jump_host)
                .map(|c| changes_text(&c.changes))
                .map_err(not_updated_text);
            if o.is_ok() {
                u.ticked.insert(*i);
            }
        }
    }
    fn section(&mut self, f: &mut Form, kind: PreviewKind, rows: &[usize]) {
        let update = kind == PreviewKind::ExactDuplicate && self.updates.enabled;
        let (title, hint) = if update {
            (
                i18n_f("Update saved connection ({})", &[&rows.len().to_string()]),
                i18n("Ticked entries change the saved connection to the settings listed under them. Nothing else of the saved one changes."),
            )
        } else {
            (section_title(kind, rows.len()), section_hint(kind))
        };
        f.heading(&title);
        f.text(hint);
        let all = f.buttons(&[("Select All", Look::Default, true), ("Select None", Look::Default, true)]);
        f.group("", "", |f| {
            for &i in rows {
                let p = &mut self.preview.connections[i];
                let mut sub = row_subtitle(&p.connection, p.existing_id.and_then(|id| self.names.get(&id)), p.kind);
                if update {
                    let o = self.outcome.get(&i);
                    if let Some(Ok(t) | Err(t)) = o {
                        sub = format!("{sub}\n{t}");
                    }
                    let mut on = self.updates.ticked.contains(&i);
                    let can = matches!(o, Some(Ok(_)));
                    f.enabled(can, |f| f.scope(("row", i), |f| f.check(&p.connection.name, &sub, &mut on)));
                    on = if can { all.map_or(on, |a| a == 0) } else { false };
                    if on {
                        self.updates.ticked.insert(i);
                    } else {
                        self.updates.ticked.remove(&i);
                    }
                    continue;
                }
                let mut on = p.suggested_action == DuplicateAction::CreateDuplicate;
                f.scope(("row", i), |f| f.check(&p.connection.name, &sub, &mut on));
                on = all.map_or(on, |a| a == 0);
                p.suggested_action = if on { DuplicateAction::CreateDuplicate } else { DuplicateAction::Skip };
            }
        });
        if all.is_some() {
            crate::ui::refresh();
        }
    }
    fn apply(self, source: &str) {
        let updates = plan_updates(&self.preview, &self.updates);
        let result = if self.result.connections.is_empty() {
            self.result
        } else {
            self.preview.confirmed_result(self.result)
        };
        apply(result, source, updates);
    }
}

// ---- adding it --------------------------------------------------------------------

fn apply(mut r: ImportResult, source: &str, updates: Vec<ImportUpdate>) {
    let report = match write(|s| s.apply_import_updates(updates)) {
        Some(Ok(report)) => report,
        Some(Err(e)) => return fail("Import Failed", &e),
        None => return,
    };
    let nothing = r.connections.is_empty()
        && r.groups.is_empty()
        && r.snippets.is_empty()
        && r.smart_folders.is_empty();
    if nothing {
        // Only updates: no empty "<source> Import" group is made for them.
        reload();
        let (text, kind) = import_toast(None, report);
        toast::show(&text, kind, None);
        return;
    }
    let outcome = match write(|s| s.import_connections_with_source(&mut r, source)) {
        Some(Ok(o)) => o,
        Some(Err(e)) => {
            // The updates were written before the import failed; say so.
            let e = if report.applied > 0 { format!("{e}\n\n{}", updated_text(report.applied)) } else { e };
            return fail("Import Failed", &e);
        }
        None => return,
    };
    // A snippet that is still saved is not replaced by its old copy.
    let mut snippets = 0;
    write(|s| {
        for one in std::mem::take(&mut r.snippets) {
            if s.get_snippet(one.id).is_none() {
                match s.create_snippet(one) {
                    Ok(_) => snippets += 1,
                    Err(e) => tracing::warn!("Failed to import snippet: {e}"),
                }
            }
        }
    });
    if let Some(settings) = read(|s| s.settings().clone()) {
        store_credentials(settings, outcome.credential_entries);
    }
    reload();
    let count = outcome.connections.to_string();
    let base = if snippets > 0 {
        i18n_f("Imported {} connections and {} snippets to '{}' group", &[&count, &snippets.to_string(), source])
    } else {
        i18n_f("Imported {} connections to '{}' group", &[&count, source])
    };
    let (text, kind) = import_toast(Some(base), report);
    toast::show(&text, kind, None);
}
/// Stores the passwords of an import in the background; a vault can take
/// seconds for each.
fn store_credentials(
    settings: rustconn_core::config::AppSettings,
    entries: Vec<(String, rustconn_core::models::Credentials)>,
) {
    if entries.is_empty() {
        return;
    }
    toast::show_info(&i18n_f("Storing {} imported credentials…", &[&entries.len().to_string()]));
    crate::utils::spawn_blocking_with_callback(
        move || crate::vault_ops::store_imported_credentials(&settings, &entries),
        |r| match r {
            Ok((stored, total)) if stored == total => {
                toast::show_success(&i18n_f("Stored {} imported credentials", &[&stored.to_string()]));
            }
            Ok((stored, total)) => toast::show_warning_toast_on_active_window(&i18n_f(
                "Stored {} of {} imported credentials — check the secret backend",
                &[&stored.to_string(), &total.to_string()],
            )),
            Err(e) => fail(
                "Passwords Not Saved",
                &i18n_f("The connections were imported, but their passwords could not be stored in the secret backend: {}. Check the backend in Settings, then delete the imported connections and import the file again.", &[&e]),
            ),
        },
    );
}
pub fn open() {
    crate::ui::open(Import {
        available: SOURCES.iter().map(|s| available(s.0)).collect(),
        ..Import::default()
    });
}

/// "Updated N saved connection(s)".
fn updated_text(applied: usize) -> String {
    ni18n_f(
        "Updated {} saved connection",
        "Updated {} saved connections",
        u32::try_from(applied).unwrap_or(u32::MAX),
        &[&applied.to_string()],
    )
}

/// The result toast: the import part (if any), the updates that were written
/// and the ones that were skipped. A skipped update makes it a warning.
fn import_toast(
    base: Option<String>,
    report: ImportUpdateReport,
) -> (String, ToastType) {
    let has_base = base.is_some();
    let mut parts: Vec<String> = base.into_iter().collect();
    if report.applied > 0 || (!has_base && report.skipped == 0) {
        parts.push(updated_text(report.applied));
    }
    if report.skipped > 0 {
        parts.push(ni18n_f(
            "{} update skipped because the saved connection changed",
            "{} updates skipped because the saved connection changed",
            u32::try_from(report.skipped).unwrap_or(u32::MAX),
            &[&report.skipped.to_string()],
        ));
    }
    // Where to go back to: the CLI prints this, the window said nothing.
    if report.applied > 0 {
        match report.backup {
            ImportBackup::Created => parts.push(i18n_f(
                "The connections from before the update are in {}",
                &[IMPORT_UPDATE_BACKUP_FILE],
            )),
            ImportBackup::KeptOlder => parts.push(i18n_f(
                "{} still holds the connections from before an earlier update",
                &[IMPORT_UPDATE_BACKUP_FILE],
            )),
            ImportBackup::None => {}
        }
    }
    let kind = if report.skipped > 0 {
        ToastType::Warning
    } else {
        ToastType::Success
    };
    (parts.join(". "), kind)
}

