pub fn manage() {}
/// The scripts of the library.
pub fn library_ids() -> Vec<String> {
    super::read(|s| rustconn_core::script::ScriptManager::new(s.config_manager().clone()).list_scripts())
        .unwrap_or_default()
}
