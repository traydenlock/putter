//! Export of connections.
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rustconn_core::export::*;
use rustconn_core::models::{Connection, ConnectionGroup};
use uuid::Uuid;

use super::parts::Job;
use super::read;
use crate::i18n::{i18n, i18n_f};
use crate::toast;
use crate::ui::form::{Dialog, Form};

const FORMATS: [(ExportFormat, &str); 10] = [
    (ExportFormat::Native, "RustConn Native (.rcn)"),
    (ExportFormat::Ansible, "Ansible Inventory"),
    (ExportFormat::Asbru, "Asbru-CM"),
    (ExportFormat::Csv, "CSV (*.csv)"),
    (ExportFormat::MobaXterm, "MobaXterm (.mxtsessions)"),
    (ExportFormat::RdpFile, "RDP Files (.rdp)"),
    (ExportFormat::Remmina, "Remmina"),
    (ExportFormat::RoyalTs, "Royal TS (.rtsz)"),
    (ExportFormat::SecureCrt, "SecureCRT (.ini)"),
    (ExportFormat::SshConfig, "SSH Config"),
];
const FIELDS: [(CsvExportField, &str); 8] = [
    (CsvExportField::Name, "Name"),
    (CsvExportField::Host, "Host"),
    (CsvExportField::Port, "Port"),
    (CsvExportField::Protocol, "Protocol"),
    (CsvExportField::Username, "Username"),
    (CsvExportField::GroupName, "Group"),
    (CsvExportField::Tags, "Tags"),
    (CsvExportField::Description, "Description"),
];

struct Export {
    format: usize,
    scope: Option<Uuid>,
    scopes: Vec<(Option<Uuid>, String)>,
    output: String,
    with_groups: bool,
    delimiter: usize,
    fields: [bool; 8],
    job: Job<Result<ExportResult, String>>,
    done: Option<Result<ExportResult, String>>,
}
impl Export {
    fn start(&mut self) {
        let format = FORMATS[self.format].0;
        let options =
            ExportOptions::new(format, PathBuf::from(&self.output)).with_groups(self.with_groups);
        let csv = CsvExportOptions {
            delimiter: [b',', b';', b'\t'][self.delimiter],
            fields: FIELDS
                .iter()
                .zip(self.fields)
                .filter(|(_, on)| *on)
                .map(|(f, _)| f.0)
                .collect(),
        };
        let Some(mut all) = read(|s| {
            let mut n = NativeExport::with_data(
                s.list_connections_owned(),
                s.list_groups_owned(),
                s.get_all_templates(),
                s.get_all_clusters().into_iter().cloned().collect(),
                s.settings().global_variables.clone(),
                s.list_snippets().into_iter().cloned().collect(),
            );
            n.smart_folders.clone_from(&s.settings().smart_folders);
            n
        }) else {
            return;
        };
        if let Some(root) = self.scope {
            narrow(root, &mut all.connections, &mut all.groups);
        }
        self.job.start(move || write_out(&all, &options, csv));
    }
}
/// Keeps what is in this group and the groups below it.
fn narrow(root: Uuid, connections: &mut Vec<Connection>, groups: &mut Vec<ConnectionGroup>) {
    let mut keep = HashSet::from([root]);
    while groups
        .iter()
        .any(|g| g.parent_id.is_some_and(|p| keep.contains(&p)) && keep.insert(g.id))
    {}
    connections.retain(|c| c.group_id.is_some_and(|g| keep.contains(&g)));
    groups.retain(|g| keep.contains(&g.id));
}
fn write_out(
    n: &NativeExport,
    o: &ExportOptions,
    csv: CsvExportOptions,
) -> Result<ExportResult, String> {
    let exporter: Box<dyn ExportTarget> = match o.format {
        ExportFormat::Native => {
            n.to_file(&o.output_path).map_err(|e| e.to_string())?;
            let mut r = ExportResult::new();
            r.exported_count = n.connections.len();
            r.add_output_file(o.output_path.clone());
            return Ok(r);
        }
        ExportFormat::Ansible => Box::new(AnsibleExporter),
        ExportFormat::SshConfig => Box::new(SshConfigExporter),
        ExportFormat::Remmina => Box::new(RemminaExporter),
        ExportFormat::Asbru => Box::new(AsbruExporter),
        ExportFormat::RoyalTs => Box::new(RoyalTsExporter),
        ExportFormat::MobaXterm => Box::new(MobaXtermExporter),
        ExportFormat::Csv => Box::new(CsvExporter::with_options(csv)),
        ExportFormat::SecureCrt => Box::new(SecureCrtExporter),
        ExportFormat::RdpFile => Box::new(RdpFileExporter),
    };
    exporter
        .export(&n.connections, &n.groups, o)
        .map_err(|e| e.to_string())
}
impl Dialog for Export {
    fn size(&self) -> (f32, f32) {
        (600., 640.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Export Connections"));
        let format = FORMATS[self.format].0;
        if let Some(r) = self.job.done() {
            self.done = Some(r);
        }
        if self.job.busy {
            f.summary(
                "loader-circle",
                &i18n("Exporting…"),
                &i18n("Writing output files…"),
            );
            return;
        }
        match &self.done {
            Some(Ok(r)) => {
                f.heading("Export Complete");
                f.text(format_result_summary(r, format));
                f.heading("Details");
                f.text(format_export_details(r));
                if f.header_end("Done", true) {
                    f.close = true;
                    show_in_files(r);
                }
                return;
            }
            Some(Err(e)) => {
                f.heading("Export Failed");
                f.text(i18n_f("Could not write the export file: {}. Check destination permissions and free disk space.", &[e]));
                if f.header_end("Close", true) {
                    f.close = true;
                }
                return;
            }
            None => {}
        }
        if f.header_end("Export", true) {
            if self.output.trim().is_empty() {
                toast::show_warning_toast_on_active_window(&i18n(
                    "Select an output file or directory",
                ));
            } else {
                self.start();
                crate::ui::refresh();
            }
        }
        f.group(
            "Export Format",
            "Select the format to export your connections to",
            |f| {
                if f.combo(
                    "Format",
                    "Target export format",
                    &mut self.format,
                    &FORMATS.map(|o| i18n(o.1)),
                ) {
                    self.output.clear();
                }
            },
        );
        f.group("Export Scope", "Choose which connections to export", |f| {
            f.pick(
                "Group",
                "Export all or a specific group",
                &mut self.scope,
                &self.scopes,
            );
        });
        if let Some(p) = f.chosen("output").and_then(|p| p.into_iter().next()) {
            self.output = p.display().to_string();
        }
        f.group("Output Location", "Remmina, SecureCRT and RDP Files export to a directory (one file per connection).\nOther formats export to a single file.", |f| {
            let folder = format.exports_to_directory();
            let hint = i18n(if folder { "Select output directory…" } else { "Select output file…" });
            f.entry_hint("Output", "Destination path", &mut self.output, &hint);
            if f.row_button("", "", "Browse…") {
                if folder {
                    f.choose_files("output", true, false);
                } else {
                    f.save_file("output", &format!("putter-export.{}", format.file_extension()));
                }
            }
        });
        f.group("Options", "", |f| {
            f.switch(
                "Include group hierarchy",
                "Preserve folder structure",
                &mut self.with_groups,
            );
            f.info(
                "Credentials Storage",
                &i18n(
                    "Passwords are stored in your password manager and not included in exports. Export your credential structure separately if needed.",
                ),
            );
        });
        if format == ExportFormat::Csv {
            f.group("CSV Options", "Configure CSV export settings", |f| {
                let names = ["Comma", "Semicolon", "Tab"].map(i18n);
                f.combo(
                    "Delimiter",
                    "Field separator character",
                    &mut self.delimiter,
                    &names,
                );
                for (field, on) in FIELDS.iter().zip(&mut self.fields) {
                    f.switch(field.1, "", on);
                }
            });
        }
    }
}
fn show_in_files(r: &ExportResult) {
    if let Some(first) = r.output_files.first() {
        let dir = if first.is_dir() {
            first
        } else {
            first.parent().unwrap_or(first)
        };
        crate::ui::open_url(&format!("file://{}", dir.display()));
    }
    toast::show_success(&i18n_f(
        "Successfully exported {} connection(s). {} skipped.",
        &[&r.exported_count.to_string(), &r.skipped_count.to_string()],
    ));
}
pub fn open() {
    let groups = read(|s| s.list_groups_owned()).unwrap_or_default();
    let mut scopes = vec![(None, i18n("All connections"))];
    fn add(
        parent: Option<Uuid>,
        depth: usize,
        all: &[ConnectionGroup],
        out: &mut Vec<(Option<Uuid>, String)>,
    ) {
        for g in all.iter().filter(|g| g.parent_id == parent) {
            out.push((Some(g.id), format!("{}{}", "  ".repeat(depth), g.name)));
            add(Some(g.id), depth + 1, all, out);
        }
    }
    add(None, 0, &groups, &mut scopes);
    crate::ui::open(Export {
        format: 0,
        scope: None,
        scopes,
        output: String::new(),
        with_groups: true,
        delimiter: 0,
        fields: [true; 8],
        job: Job::default(),
        done: None,
    });
}

/// Formats the result summary message
fn format_result_summary(result: &ExportResult, format: ExportFormat) -> String {
    let summary = i18n_f(
        "Successfully exported {} connection(s) to {} format.",
        &[
            &result.exported_count.to_string(),
            &i18n(format.display_name()),
        ],
    );

    if result.skipped_count > 0 {
        format!(
            "{}\n\n{}",
            summary,
            i18n_f(
                "{} connection(s) were skipped (unsupported protocol).",
                &[&result.skipped_count.to_string()]
            )
        )
    } else {
        summary
    }
}

/// Formats export result details into a displayable string
#[must_use]
fn format_export_details(result: &ExportResult) -> String {
    use std::fmt::Write;
    let mut details = String::new();

    // List output files
    if !result.output_files.is_empty() {
        details.push_str(&i18n("Output files:"));
        details.push('\n');
        for file in &result.output_files {
            let _ = writeln!(details, "  • {}", file.display());
        }
        details.push('\n');
    }

    // Summary
    let _ = writeln!(details, "{}:", i18n("Summary"));
    let _ = writeln!(
        details,
        "  • {}: {}",
        i18n("Exported"),
        result.exported_count
    );
    let _ = writeln!(details, "  • {}: {}", i18n("Skipped"), result.skipped_count);

    // List warnings
    if !result.warnings.is_empty() {
        details.push('\n');
        // Same msgid as the import dialog's warnings section — one concept,
        // one string for translators.
        let _ = writeln!(
            details,
            "{}",
            i18n_f("Warnings ({}):", &[&result.warnings.len().to_string()])
        );
        for warning in &result.warnings {
            let _ = writeln!(details, "  • {warning}");
        }
    }

    if details.is_empty() {
        details = i18n("No connections were exported.");
    }

    details
}
