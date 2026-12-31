//! The importers of the import dialog. From the original.
use rustconn_core::export::NativeExport;

use crate::i18n::i18n;
use rustconn_core::import::*;

/// Converts an import result or error into an `ImportResult`.
///
/// On success, returns the result as-is. On error, logs the technical
/// details via `tracing` and returns an `ImportResult` with the error
/// preserved in the `errors` vec so the UI can display it.
pub fn import_or_error(
    result: Result<ImportResult, rustconn_core::error::ImportError>,
    source_name: &str,
) -> ImportResult {
    match result {
        Ok(r) => r.with_validation_warnings(),
        Err(e) => {
            tracing::error!(?e, "Import failed for {}", source_name);
            let mut failed = ImportResult::default();
            failed.add_error(e);
            failed
        }
    }
}

/// Performs the import operation on a background thread.
///
/// This is the `Send`-safe variant used by `spawn_blocking_with_callback`.
/// Does not reference any GTK widgets.
#[must_use]
pub fn do_import_blocking(source_id: &str) -> ImportResult {
    match source_id {
        "ssh_config" => {
            let importer = SshConfigImporter::new();
            import_or_error(importer.import(), "SSH config")
        }
        "asbru" => {
            let importer = AsbruImporter::new().with_password_import(true);
            import_or_error(importer.import(), "Asbru-CM")
        }
        "remmina" => {
            let importer = RemminaImporter::new();
            import_or_error(importer.import(), "Remmina")
        }
        "ansible" => {
            let importer = AnsibleInventoryImporter::new();
            import_or_error(importer.import(), "Ansible inventory")
        }
        "libvirt" => {
            let importer = LibvirtXmlImporter::new();
            import_or_error(importer.import(), "Libvirt")
        }
        "libvirt_daemon" => {
            let importer = LibvirtDaemonImporter::new();
            import_or_error(importer.import(), "Libvirt Daemon")
        }
        _ => ImportResult::default(),
    }
}

pub fn get_source_display_name(source_id: &str) -> String {
    match source_id {
        "ssh_config" => i18n("SSH Config"),
        "ssh_config_file" => i18n("SSH Config File"),
        "asbru" => i18n("Asbru-CM"),
        "asbru_file" => i18n("Asbru-CM File"),
        "remmina" => i18n("Remmina"),
        "ansible" => i18n("Ansible"),
        "ansible_file" => i18n("Ansible File"),
        "native_file" => i18n("RustConn Native"),
        "royalts_file" => i18n("Royal TS"),
        "rdm_file" => i18n("Remote Desktop Manager"),
        "mobaxterm_file" => i18n("MobaXterm"),
        "putty_file" => i18n("PuTTY"),
        "mremoteng_file" => i18n("mRemoteNG"),
        "vv_file" => i18n("Virt-Viewer"),
        "multi_file" => i18n("Multiple Files"),
        "libvirt" => i18n("Libvirt / GNOME Boxes"),
        "libvirt_file" => i18n("Libvirt XML"),
        "libvirt_daemon" => i18n("Libvirt Daemon"),
        "rdp_file" => i18n("RDP File"),
        "csv_file" => i18n("CSV"),
        _ => i18n("Unknown"),
    }
}

/// Imports a single file based on its extension.
///
/// Detects the format from the file extension and uses the appropriate importer.
pub fn import_file_by_extension(path: &std::path::Path) -> ImportResult {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "csv" | "tsv" => {
            let delimiter = if ext == "tsv" { b'\t' } else { b',' };
            let options = CsvParseOptions {
                delimiter,
                ..CsvParseOptions::default()
            };
            let importer = CsvImporter::with_options(options);
            import_or_error(importer.import_from_path(path), "CSV")
        }
        "rdp" => {
            let importer = RdpFileImporter::new();
            import_or_error(importer.import_from_path(path), "RDP")
        }
        "vv" => {
            let importer = VirtViewerImporter::new();
            import_or_error(importer.import_from_path(path), "Virt-Viewer")
        }
        "rcn" => {
            // Native RustConn format
            match NativeExport::from_file(path) {
                Ok(native_export) => {
                    let mut warnings = Vec::new();
                    if !native_export.templates.is_empty() {
                        warnings.push(ImportWarning::TemplatesNotImported {
                            count: native_export.templates.len(),
                        });
                    }
                    if !native_export.clusters.is_empty() {
                        warnings.push(ImportWarning::ClustersNotImported {
                            count: native_export.clusters.len(),
                        });
                    }
                    if !native_export.variables.is_empty() {
                        warnings.push(ImportWarning::VariablesNotImported {
                            count: native_export.variables.len(),
                        });
                    }
                    ImportResult {
                        connections: native_export.connections,
                        groups: native_export.groups,
                        skipped: Vec::new(),
                        errors: Vec::new(),
                        credentials: std::collections::HashMap::new(),
                        snippets: native_export.snippets,
                        smart_folders: native_export.smart_folders,
                        warnings,
                    }
                    .with_validation_warnings()
                }
                Err(e) => {
                    let mut r = ImportResult::default();
                    r.add_error(rustconn_core::error::ImportError::InvalidEntry {
                        source_name: "RustConn Native".to_string(),
                        reason: e.to_string(),
                    });
                    r
                }
            }
        }
        "json" => {
            // Try RDM JSON format
            let importer = RdmImporter::new();
            import_or_error(importer.import_from_path(path), "RDM JSON")
        }
        "rtsz" | "rtsx" => {
            let importer = RoyalTsImporter::new();
            import_or_error(importer.import_from_path(path), "Royal TS")
        }
        "mxtsessions" => {
            let importer = MobaXtermImporter::new();
            import_or_error(importer.import_from_path(path), "MobaXterm")
        }
        "reg" => {
            let importer = PuttyImporter::with_paths(vec![path.to_path_buf()]);
            import_or_error(importer.import_from_path(path), "PuTTY")
        }
        "xml" => {
            let importer = LibvirtXmlImporter::new();
            import_or_error(importer.import_from_path(path), "Libvirt XML")
        }
        "yaml" | "yml" => {
            // Try Asbru format first, then Ansible
            let importer = AsbruImporter::new().with_password_import(true);
            let result = importer.import_from_path(path);
            if result.is_ok() {
                import_or_error(result, "Asbru-CM")
            } else {
                let importer = AnsibleInventoryImporter::new();
                import_or_error(importer.import_from_path(path), "Ansible")
            }
        }
        "ini" => {
            let importer = SecureCrtImporter::new();
            import_or_error(importer.import_from_path(path), "SecureCRT")
        }
        _ => {
            // Try SSH config as fallback
            let importer = SshConfigImporter::new();
            import_or_error(importer.import_from_path(path), "SSH Config")
        }
    }
}
