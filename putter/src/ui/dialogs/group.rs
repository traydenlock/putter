//! "New Group" and "Edit Group".

use rustconn_core::models::*;
use rustconn_core::sync::SyncMode;
use rustconn_core::secret::KeePassHierarchy;
use secrecy::{ExposeSecret as _, SecretString};
use uuid::Uuid;

use super::editor::tabs::{auto_scripts, login, rules};
use super::parts::*;
use super::{fail, read, win, write};
use crate::i18n::{i18n, i18n_f, ni18n_f};
use crate::ui::form::{Dialog, Form};
use crate::ui::{Look, alert};

const VAULT: usize = 1;
const VARIABLE: usize = 2;
const SOURCES: [&str; 5] = ["Prompt", "Vault", "Variable", "Inherit", "None"];

fn invalid(text: &str) {
    crate::alert::show_validation_error(&crate::gtk4::Widget, &i18n(text));
}
/// "(None - Root Level)" and the groups that `id` can be moved into.
fn parents(id: Option<Uuid>) -> Vec<(Option<Uuid>, String)> {
    let mut all = read(|s| {
        let mut v = group_choices(&s.list_groups_owned());
        if let Some(id) = id {
            v.retain(|g| {
                g.0.is_none_or(|g| g != id && !crate::window::operations::is_descendant_of_group(s, g, id))
            });
        }
        v
    })
    .unwrap_or_default();
    if let Some(root) = all.first_mut() {
        root.1 = i18n("(None - Root Level)");
    }
    all
}
fn load_password(id: Option<Uuid>, name: &str, profile: Option<Uuid>, job: &mut Job<Result<Option<String>, String>>) {
    let Some((settings, groups)) = read(|s| {
        let groups = s.list_groups_owned();
        let parent = id.and_then(|i| groups.iter().find(|g| g.id == i)).and_then(|g| g.parent_id);
        let profile = profile.or_else(|| rustconn_core::secret::resolve_group_secret_backend(parent, &groups));
        (crate::vault_ops::settings_for_profile(s.settings(), profile).into_owned(), groups)
    }) else {
        return;
    };
    let group = id.and_then(|i| groups.iter().find(|g| g.id == i));
    let key = group.map_or_else(|| format!("group:{}", name.replace('/', "-")), |g| g.id.to_string());
    let path = group
        .map_or_else(|| format!("Groups/{name}"), |g| KeePassHierarchy::build_group_entry_name(g, &groups));
    let name = group.map_or_else(|| name.to_string(), |g| g.name.clone());
    let s = settings.secrets.clone();
    if crate::state::select_backend_for_load(&s) == rustconn_core::config::SecretBackendType::KdbxFile {
        let db = id
            .and_then(|i| crate::vault_ops::kdbx_path_for_group(&settings, i, &groups))
            .or_else(|| s.kdbx_path.clone().filter(|_| id.is_none()));
        let Some(db) = db else { return invalid("KeePass database not configured") };
        job.start(move || {
            rustconn_core::secret::KeePassStatus::get_password_from_kdbx_scoped_then_root(
                &db,
                s.kdbx_password.as_ref(),
                s.kdbx_key_file.as_deref(),
                &path,
                &[name.as_str()],
                s.kdbx_root_search,
                s.kdbx_yubikey_slot.as_deref(),
            )
            .map(|p| p.map(|p| p.expose_secret().to_string()))
            .map_err(|e| e.to_string())
        });
    } else {
        job.start(move || {
            crate::state::dispatch_vault_op(&s, &key, crate::state::VaultOp::RetrieveFor { name: &name, host: "" })
                .map(|c| c.and_then(|c| c.expose_password().map(String::from)))
        });
    }
}
fn save_password(id: Uuid, username: &str, password: &str) {
    let Some(w) = win() else { return };
    let s = w.state.borrow();
    let groups = s.list_groups_owned();
    if let Some(g) = s.get_group(id) {
        let path = KeePassHierarchy::build_group_entry_path(g, &groups);
        crate::state::save_group_password_to_vault(
            s.settings(),
            &groups,
            id,
            &path,
            &id.to_string(),
            username,
            &SecretString::from(password.to_string()),
        );
    }
}

/// What the default credentials rows edit.
struct Login {
    username: String,
    domain: String,
    source: usize,
    variable: String,
    password: String,
    load: Job<Result<Option<String>, String>>,
}
impl Login {
    fn new(g: Option<&ConnectionGroup>) -> Self {
        let mut variable = String::new();
        let source = match g.map(|g| &g.password_source) {
            None => VAULT,
            Some(Some(PasswordSource::Prompt)) => 0,
            Some(Some(PasswordSource::Vault)) => VAULT,
            Some(Some(PasswordSource::Variable(v))) => {
                variable.clone_from(v);
                VARIABLE
            }
            Some(Some(PasswordSource::Inherit)) => 3,
            Some(_) => 4,
        };
        let text = |v: Option<&Option<String>>| v.cloned().flatten().unwrap_or_default();
        Login {
            username: text(g.map(|g| &g.username)),
            domain: text(g.map(|g| &g.domain)),
            source,
            variable,
            password: String::new(),
            load: Job::default(),
        }
    }
    fn source(&self) -> PasswordSource {
        match self.source {
            0 => PasswordSource::Prompt,
            VAULT => PasswordSource::Vault,
            VARIABLE => PasswordSource::Variable(self.variable.clone()),
            3 => PasswordSource::Inherit,
            _ => PasswordSource::None,
        }
    }
    fn draw(&mut self, f: &mut Form, id: Option<Uuid>, name: &str, profile: Option<Uuid>) {
        f.entry("Username", &mut self.username);
        f.combo("Password", "", &mut self.source, &SOURCES.map(i18n));
        if self.source == VAULT {
            f.password("Value", &mut self.password);
            if f.row_button("Load password from vault", "", "Load") && !self.load.busy {
                if name.trim().is_empty() {
                    invalid("Enter group name first");
                } else {
                    load_password(id, name, profile, &mut self.load);
                }
            }
        }
        if self.source == VARIABLE {
            let mut names = read(|s| {
                let v = &s.settings().global_variables;
                v.iter().filter(|v| v.is_secret).map(|v| v.name.clone()).collect::<Vec<_>>()
            })
            .unwrap_or_default();
            if !self.variable.is_empty() && !names.contains(&self.variable) {
                names.push(self.variable.clone());
            }
            if names.is_empty() {
                f.info("Variable", &i18n("(no secret variables)"));
            } else {
                let mut at = names.iter().position(|n| *n == self.variable).unwrap_or(0);
                f.combo("Variable", "Create secret variables in Tools → Variables", &mut at, &names);
                self.variable = names.swap_remove(at);
            }
            if f.row_button("Manage global variables", "", "Open") {
                super::variables::manage();
            }
        }
        f.entry("Domain", &mut self.domain);
        match self.load.done() {
            Some(Ok(Some(p))) => self.password = p,
            Some(Ok(None)) => invalid("No password found for this group"),
            Some(Err(e)) => fail("Load Error", &e),
            None => {}
        }
    }
}
fn icon_error(icon: &str) -> bool {
    match rustconn_core::dialog_utils::validate_icon(icon.trim()) {
        Err(e) if !icon.trim().is_empty() => {
            invalid(&e.to_string());
            true
        }
        _ => false,
    }
}
const ICON_HINT: &str = "Enter an emoji (e.g. 🇺🇦) or GTK icon name (e.g. starred-symbolic)";

struct NewGroup {
    name: String,
    icon: String,
    parent: Option<Uuid>,
    another: bool,
    login: Login,
    description: String,
    sub: bool,
}
impl NewGroup {
    fn create(&mut self) -> bool {
        if self.name.trim().is_empty() {
            invalid("Group name cannot be empty");
            return false;
        }
        if icon_error(&self.icon) {
            return false;
        }
        let made = write(|s| match self.parent {
            Some(p) => s.create_group_with_parent(self.name.clone(), p),
            None => s.create_group(self.name.clone()),
        });
        let id = match made {
            Some(Ok(id)) => id,
            Some(Err(e)) => {
                fail("Error", &e);
                return false;
            }
            None => return false,
        };
        let updated = write(|s| {
            let mut g = s.get_group(id).cloned()?;
            g.username = some_text(&self.login.username);
            g.domain = some_text(&self.login.domain);
            g.description = (!self.description.trim().is_empty()).then(|| self.description.clone());
            g.icon = some_text(&self.icon);
            g.password_source = Some(self.login.source());
            Some(s.update_group(id, g))
        });
        if let Some(Some(Err(e))) = updated {
            fail("Error Updating Group", &e);
        }
        if self.login.source == VAULT && !self.login.password.is_empty() {
            save_password(id, &self.login.username, &self.login.password);
        }
        if let (Some(w), Some(p)) = (win(), self.parent) {
            w.sidebar.expanded.borrow_mut().insert(p);
        }
        super::reload();
        true
    }
}
impl Dialog for NewGroup {
    fn size(&self) -> (f32, f32) {
        (450., 620.)
    }
    fn guarded(&self) -> bool {
        true
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n(if self.sub { "New Subgroup" } else { "New Group" }));
        let mut go = f.header_end("Create", true);
        f.group("Group Details", "", |f| {
            go |= f.entry_enter("Name", &mut self.name);
            f.entry_hint("Icon", "", &mut self.icon, &i18n(ICON_HINT));
            f.pick("Parent", "Optional - leave empty for root level", &mut self.parent, &parents(None));
            f.switch("Create Another", "", &mut self.another);
        });
        f.group("Default Credentials", "Credentials inherited by connections in this group", |f| {
            self.login.draw(f, None, &self.name, None);
        });
        f.group("Description", "Notes, contacts, project info", |f| {
            f.area("Description", &mut self.description, 5);
        });
        if go && self.create() {
            if self.another {
                crate::toast::show_success(&i18n_f("Group ‘{}’ created", &[&self.name]));
                self.name.clear();
            } else {
                f.close = true;
            }
        }
    }
}

struct Proxmox {
    host: String,
    port: u16,
    user: String,
    jump: bool,
    serial: bool,
}
struct EditGroup {
    tab: usize,
    old: ConnectionGroup,
    g: ConnectionGroup,
    icon: String,
    description: String,
    login_on: bool,
    login: Login,
    backend: BackendPicker,
    ssh_on: bool,
    auth: usize,
    key: String,
    add_jump: usize,
    /// "Clear SSH Settings?" and "Clear Automation?" were answered.
    clear_ssh: Slot<()>,
    clear_auto: Slot<()>,
    sync: usize,
    sync_set: Slot<()>,
    sync_wait: bool,
    dynamic: bool,
    is_proxmox: usize,
    px: Proxmox,
    script: String,
    folder: String,
    timeout: u64,
    refresh: u64,
    auto_on: bool,
    auto: AutomationConfig,
    login_timeout: u32,
    template: usize,
    rule_test: String,
    library: Vec<String>,
}
const METHODS: [(&str, Option<SshAuthMethod>); 6] = [
    ("None", None),
    ("Password", Some(SshAuthMethod::Password)),
    ("Public Key", Some(SshAuthMethod::PublicKey)),
    ("Agent", Some(SshAuthMethod::Agent)),
    ("Keyboard Interactive", Some(SshAuthMethod::KeyboardInteractive)),
    ("Security Key", Some(SshAuthMethod::SecurityKey)),
];
impl EditGroup {
    fn new(g: ConnectionGroup) -> Self {
        let d = g.dynamic_folder.as_ref();
        let x = d.and_then(|d| d.proxmox.as_ref());
        EditGroup {
            tab: 0,
            icon: g.icon.clone().unwrap_or_default(),
            description: g.description.clone().unwrap_or_default(),
            login_on: g.username.is_some() || g.domain.is_some() || g.password_source.is_some(),
            login: Login::new(Some(&g)),
            backend: BackendPicker::new(g.secret_backend, g.secret_backend_off, g.kdbx_path_override.clone()),
            ssh_on: g.ssh_auth_method.is_some()
                || g.ssh_key_path.is_some()
                || g.ssh_proxy_jump.is_some()
                || g.ssh_jump_host_id.is_some()
                || g.ssh_agent_socket.is_some(),
            auth: METHODS.iter().position(|m| m.1 == g.ssh_auth_method).unwrap_or(0),
            key: g.ssh_key_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            add_jump: 0,
            clear_ssh: Slot::default(),
            clear_auto: Slot::default(),
            sync: match g.sync_mode {
                SyncMode::None => 0,
                SyncMode::Master => 1,
                SyncMode::Import => 2,
            },
            sync_set: Slot::default(),
            sync_wait: false,
            dynamic: d.is_some(),
            is_proxmox: usize::from(x.is_some()),
            px: Proxmox {
                host: x.map(|x| x.host.clone()).unwrap_or_default(),
                port: x.map_or(22, |x| x.port),
                user: x.map_or_else(|| "root".into(), |x| x.username.clone().unwrap_or_default()),
                jump: x.is_none_or(|x| x.ssh_through_host),
                serial: x.is_none_or(|x| x.serial_fallback),
            },
            script: d.map(|d| d.script.clone()).unwrap_or_default(),
            folder: d
                .and_then(|d| d.working_directory.as_ref())
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            timeout: d.map_or(30, |d| d.timeout_secs),
            refresh: d.and_then(|d| d.refresh_interval_secs).unwrap_or(0),
            auto_on: !g.expect_rules.is_empty()
                || !g.post_login_scripts.is_empty()
                || !g.auto_scripts.is_empty()
                || g.username_prompt.is_some()
                || g.password_prompt.is_some()
                || g.login_timeout_secs.is_some(),
            auto: AutomationConfig {
                expect_rules: g.expect_rules.clone(),
                username_prompt: g.username_prompt.clone(),
                password_prompt: g.password_prompt.clone(),
                ..AutomationConfig::default()
            },
            login_timeout: g.login_timeout_secs.unwrap_or(0),
            template: 0,
            rule_test: String::new(),
            library: super::scripts::library_ids(),
            old: g.clone(),
            g,
        }
    }
    /// The value of the nearest parent that has one, and its name.
    fn inherited<T>(&self, get: impl Fn(&ConnectionGroup) -> Option<T>) -> Option<T> {
        read(|s| {
            let mut at = self.g.parent_id;
            for _ in 0..64 {
                let g = s.get_group(at?)?;
                if let Some(v) = get(g) {
                    return Some(v);
                }
                at = g.parent_id;
            }
            None
        })
        .flatten()
    }
    fn from_parent(v: Option<String>) -> String {
        v.filter(|v| !v.is_empty())
            .map(|v| i18n_f("Inherited from a parent group: {}", &[&v]))
            .unwrap_or_default()
    }
    fn identity(&mut self, f: &mut Form) {
        f.group("Group Details", "", |f| {
            f.entry("Name", &mut self.g.name);
            f.entry_hint("Icon", "", &mut self.icon, &i18n(ICON_HINT));
            environment(f, "Inherit takes the environment of the parent group", &mut self.g.environment);
            f.pick("Parent", "Moving a group moves all its content", &mut self.g.parent_id, &parents(Some(self.g.id)));
        });
        let groups = read(|s| s.list_groups_owned()).unwrap_or_default();
        f.group("Default Credentials", "Credentials inherited by connections in this group", |f| {
            f.switch("Default Credentials", "", &mut self.login_on);
            if self.login_on {
                let profile = self.backend.selected();
                self.login.draw(f, Some(self.g.id), &self.g.name, profile);
            }
        });
        f.group("Password Backend", "Connections in this group that do not choose a backend use this one. Saved passwords stay where they are until moved.", |f| {
            self.backend.draw(f, &groups, self.g.parent_id);
            let unsaved = self.backend.choice() != (self.old.secret_backend, self.old.secret_backend_off);
            let many = read(|s| !s.settings().secrets.backend_profiles.is_empty()).unwrap_or(false);
            if many {
                let sub = if unsaved {
                    "Save the group first to move passwords into its new backend"
                } else {
                    "From another backend into the one this group uses"
                };
                f.enabled(!unsaved, |f| {
                    if f.action("arrow-right-left", "Move Saved Passwords…", sub) && !unsaved {
                        move_passwords(self.g.id);
                    }
                });
            }
        });
        f.group("Description", "Notes, contacts, project info", |f| {
            f.area("Description", &mut self.description, 5);
        });
        theme(f, &mut self.g.theme_override);
    }
    fn ssh(&mut self, f: &mut Form) {
        if self.clear_ssh.take().is_some() {
            self.ssh_on = false;
        }
        f.group("SSH Settings", "SSH settings inherited by connections in this group", |f| {
            let mut on = self.ssh_on;
            if f.switch("SSH Settings", "", &mut on) {
                if on {
                    self.ssh_on = true;
                } else {
                    ask_clear(
                        "Clear SSH Settings?",
                        "Disabling will clear all SSH settings for this group. This cannot be undone.",
                        &self.clear_ssh,
                    );
                }
            }
            if !self.ssh_on {
                return;
            }
            let up = Self::from_parent(self.inherited(|g| {
                let m = g.ssh_auth_method.as_ref()?;
                METHODS.iter().find(|x| x.1.as_ref() == Some(m)).map(|x| i18n(x.0))
            }));
            f.combo("SSH Authentication Method", &up, &mut self.auth, &METHODS.each_ref().map(|m| i18n(m.0)));
            if matches!(self.auth, 0 | 2 | 5) {
                let up = Self::from_parent(self.inherited(|g| g.ssh_key_path.as_ref().map(|p| p.display().to_string())));
                f.path("SSH Key Path", &up, &mut self.key, false);
            }
            let mut hosts = jump_hosts(None, &self.g.ssh_jump_host_id.into_iter().collect::<Vec<_>>());
            if let Some(h) = hosts.first_mut() {
                h.1 = i18n("(None)");
            }
            let up = self.inherited(|g| g.ssh_jump_host_id).map(|id| {
                hosts
                    .iter()
                    .find(|h| h.0 == Some(id))
                    .map_or_else(|| i18n("(unknown connection)"), |h| h.1.clone())
            });
            let up = up.map_or_else(|| i18n("Connect via another SSH connection"), |u| Self::from_parent(Some(u)));
            f.pick("Jump Host", &up, &mut self.g.ssh_jump_host_id, &hosts);
            if self.g.ssh_jump_host_id.is_some() {
                fallbacks(f, None, &mut self.g.ssh_fallback_jump_host_ids, &mut self.add_jump);
            }
            let up = self
                .inherited(|g| g.ssh_proxy_jump.clone())
                .map_or_else(|| i18n("Manual ProxyJump (-J) — used when Jump Host is (None)"), |p| Self::from_parent(Some(p)));
            f.opt_entry_hint("SSH Proxy Jump", &up, &mut self.g.ssh_proxy_jump, "");
            if matches!(self.auth, 0 | 3) {
                let up = Self::from_parent(self.inherited(|g| g.ssh_agent_socket.clone()));
                f.opt_entry_hint("SSH Agent Socket", &up, &mut self.g.ssh_agent_socket, "");
            }
        });
        f.group("", "", |f| {
            let sub = if self.inherited(|g| g.offer_as_jump_host) == Some(false) {
                "Inherited from a parent group: not offered"
            } else {
                "Whether SSH connections in this group are listed when choosing a jump host"
            };
            let all = [(None, i18n("Inherit")), (Some(true), i18n("Offer")), (Some(false), i18n("Don't offer"))];
            f.pick("Offer as Jump Host", sub, &mut self.g.offer_as_jump_host, &all);
        });
    }
    fn cloud(&mut self, f: &mut Form) {
        if self.sync_set.take().is_some() {
            self.sync = 1;
            self.sync_wait = false;
        }
        let dir = read(|s| s.settings().sync.sync_dir.clone()).flatten();
        f.group("Cloud Sync", "", |f| {
            let mut at = self.sync;
            let all = ["Not synced", "Master", "Import"].map(i18n);
            if f.combo("Cloud Sync", "", &mut at, &all) {
                self.sync_wait = false;
                match (&dir, at) {
                    (_, 0 | 2) => self.sync = at,
                    (_, _) if self.sync == 1 => {}
                    (Some(d), _) => confirm_sync(&d.display().to_string(), &self.sync_set),
                    (None, _) => self.sync_wait = true,
                }
            }
            if self.g.sync_mode != SyncMode::None {
                if let Some(file) = &self.g.sync_file {
                    let p = dir.as_ref().map_or_else(|| file.clone(), |d| d.join(file).display().to_string());
                    f.info("Sync File", &p);
                }
                if let Some(t) = self.g.last_synced_at {
                    f.info("Last Synced", &t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string());
                }
            }
        });
        if self.sync_wait {
            f.empty("folder", "Set Up Cloud Sync", "Choose a directory synced with your cloud service (Google Drive, Nextcloud, Syncthing, etc.)");
            if f.button("Choose Directory", Look::Suggested) {
                f.choose_files("sync", true, false);
            }
            if let Some(d) = f.chosen("sync").and_then(|v| v.into_iter().next()) {
                write(|s| {
                    s.settings_mut().sync.sync_dir = Some(d.clone());
                    if let Err(e) = s.save_settings() {
                        fail("Error", &e);
                    }
                });
                confirm_sync(&d.display().to_string(), &self.sync_set);
            }
        }
    }
    fn dynamic(&mut self, f: &mut Form) {
        f.group("Dynamic Folder", "Generate connections from a script or a Proxmox VE host", |f| {
            f.switch("Dynamic Folder", "", &mut self.dynamic);
            if !self.dynamic {
                return;
            }
            let sub = if self.is_proxmox == 1 {
                "Lists the guests of a cluster node over SSH, with the folder's key or password. Log in as root, or as a user that may use sudo"
            } else {
                ""
            };
            f.combo("Source", sub, &mut self.is_proxmox, &["Script", "Proxmox VE"].map(i18n));
            if self.is_proxmox == 1 {
                f.entry("Proxmox Host", &mut self.px.host);
                f.number("SSH Port", "", &mut self.px.port, (1, 65535), 1);
                f.entry("SSH User", &mut self.px.user);
                f.switch("SSH Through the Host", "Open a VM the host reaches over SSH with the host as jump host", &mut self.px.jump);
                f.switch("Serial Console Fallback", "Open a VM with no SSH route on its serial console", &mut self.px.serial);
            } else {
                f.entry_hint("Script", "", &mut self.script, &i18n("Shell command executed via sh -c"));
                f.path("Working Directory", "", &mut self.folder, true);
            }
            f.number("Timeout (seconds)", "", &mut self.timeout, (1, 300), 1);
            f.number("Refresh Interval (seconds)", "0 = manual only", &mut self.refresh, (0, 86400), 10);
        });
    }
    fn automation(&mut self, f: &mut Form) {
        if self.clear_auto.take().is_some() {
            self.auto_on = false;
        }
        f.group("Automation", "Expect rules and post-login scripts inherited by connections", |f| {
            let mut on = self.auto_on;
            if f.switch("Automation", "", &mut on) {
                if on {
                    self.auto_on = true;
                } else {
                    ask_clear(
                        "Clear Automation?",
                        "Disabling will clear all expect rules and post-login scripts for this group. This cannot be undone.",
                        &self.clear_auto,
                    );
                }
            }
        });
        if !self.auto_on {
            return;
        }
        login(f, &mut self.auto, &mut self.login_timeout);
        rules(f, &mut self.auto.expect_rules, &mut self.template, &mut self.rule_test);
        let own = &mut self.g.post_login_scripts;
        f.group("Post-login Scripts", "Commands executed after login (inherited by connections)", |f| {
            if own.is_empty() {
                f.info("No post-login scripts", "");
            }
            let mut gone = None;
            for (i, s) in own.iter_mut().enumerate() {
                f.scope(("post", i), |f| {
                    f.entry("Command", s);
                    if f.row_button("Remove from this list", "", "Remove") {
                        gone = Some(i);
                    }
                });
            }
            if let Some(i) = gone {
                own.remove(i);
            }
        });
        f.scope("post", |f| {
            if f.button("Add Script", Look::Default) {
                own.push(String::new());
            }
        });
        auto_scripts(
            f,
            &mut self.g.auto_scripts,
            &self.library,
            "Script library ids run after a connection in this group starts (inherited by connections)",
        );
    }
    /// The group as it is saved, or what is wrong with it.
    fn build(&self) -> Result<ConnectionGroup, String> {
        let mut g = self.g.clone();
        if g.name.trim().is_empty() {
            return Err(i18n("Group name cannot be empty"));
        }
        let moved = g.name != self.old.name || g.parent_id != self.old.parent_id;
        if moved && read(|s| s.sibling_group_exists(&g.name, g.parent_id, Some(g.id))).unwrap_or(false) {
            return Err(i18n_f("Group with name '{}' already exists", &[&g.name]));
        }
        if self.login_on && self.login.source == VARIABLE && self.login.variable.is_empty() {
            return Err(i18n("Select a variable"));
        }
        let icon = self.icon.trim();
        if !icon.is_empty() {
            rustconn_core::dialog_utils::validate_icon(icon).map_err(|e| i18n(&e.to_string()))?;
        }
        g.icon = some_text(icon);
        g.description = (!self.description.trim().is_empty()).then(|| self.description.clone());
        g.username = some_text(&self.login.username).filter(|_| self.login_on);
        g.domain = some_text(&self.login.domain).filter(|_| self.login_on);
        g.password_source = self.login_on.then(|| self.login.source());
        let groups = read(|s| s.list_groups_owned()).unwrap_or_default();
        g.kdbx_path_override = self.backend.database(&groups, g.parent_id);
        (g.secret_backend, g.secret_backend_off) = self.backend.choice();
        if self.ssh_on {
            g.ssh_auth_method.clone_from(&METHODS[self.auth].1);
            g.ssh_key_path = some_text(&self.key).map(|k| expand(&k));
            trimmed(&mut g.ssh_proxy_jump);
            trimmed(&mut g.ssh_agent_socket);
            if g.ssh_jump_host_id.is_none() {
                g.ssh_fallback_jump_host_ids.clear();
            }
        } else {
            g.ssh_auth_method = None;
            g.ssh_key_path = None;
            g.ssh_proxy_jump = None;
            g.ssh_jump_host_id = None;
            g.ssh_fallback_jump_host_ids.clear();
            g.ssh_agent_socket = None;
        }
        let mode = match self.sync {
            1 => SyncMode::Master,
            2 => SyncMode::Import,
            _ => SyncMode::None,
        };
        if g.sync_mode != SyncMode::None && mode == SyncMode::None {
            g.sync_file = None;
            g.last_synced_at = None;
        }
        g.sync_mode = mode;
        if mode == SyncMode::Master && g.sync_file.is_none() {
            g.sync_file = Some(rustconn_core::sync::group_export::group_name_to_filename(&g.name));
        }
        g.dynamic_folder = None;
        if self.dynamic {
            let px = (self.is_proxmox == 1).then(|| ProxmoxSource {
                ssh_through_host: self.px.jump,
                serial_fallback: self.px.serial,
                ..ProxmoxSource::new(self.px.host.trim(), self.px.port, some_text(&self.px.user))
            });
            if let Some(p) = &px {
                p.validate().map_err(|e| super::wizard::proxmox_error(&e))?;
            }
            let script = if px.is_some() { "" } else { self.script.trim() };
            if script.is_empty() && px.is_none() {
                return Err(i18n("Dynamic Folder script cannot be empty"));
            }
            let mut d = rustconn_core::DynamicFolderConfig::new(script.to_string());
            if px.is_none() {
                d.working_directory = some_text(&self.folder).map(|p| expand(&p));
            }
            d.proxmox = px;
            d.timeout_secs = self.timeout;
            d.refresh_interval_secs = (self.refresh > 0).then_some(self.refresh);
            if let Some(old) = &self.old.dynamic_folder {
                d.keep_refresh_state(old);
            }
            g.dynamic_folder = Some(d);
        }
        if self.auto_on {
            g.username_prompt = self.auto.username_prompt.as_deref().and_then(some_text);
            g.password_prompt = self.auto.password_prompt.as_deref().and_then(some_text);
            g.login_timeout_secs = (self.login_timeout > 0).then_some(self.login_timeout);
            g.expect_rules = self.auto.expect_rules.iter().filter(|r| !r.pattern.is_empty()).cloned().collect();
            g.post_login_scripts.retain(|s| !s.trim().is_empty());
            g.auto_scripts.retain(|s| !s.trim().is_empty());
        } else {
            g.username_prompt = None;
            g.password_prompt = None;
            g.login_timeout_secs = None;
            g.expect_rules.clear();
            g.post_login_scripts.clear();
            g.auto_scripts.clear();
        }
        Ok(g)
    }
    fn save(&self) -> bool {
        let g = match self.build() {
            Ok(g) => g,
            Err(e) => {
                crate::alert::show_validation_error(&crate::gtk4::Widget, &e);
                return false;
            }
        };
        let id = g.id;
        let moved = g.name != self.old.name
            || g.parent_id != self.old.parent_id
            || g.secret_backend != self.old.secret_backend;
        let r = write(|s| {
            let before = s.list_groups_owned();
            let route = s.remembered_route_snapshot();
            s.update_group(id, g)?;
            s.absorb_local_route_change(&route);
            if moved {
                crate::state::migrate_vault_entries_on_group_change(
                    s.settings(),
                    &before,
                    &s.list_groups_owned(),
                    &s.list_connections_owned(),
                    id,
                );
            }
            Ok::<_, String>(())
        });
        if let Some(Err(e)) = r {
            fail("Error", &e);
            return false;
        }
        if self.login_on && self.login.source == VAULT && !self.login.password.is_empty() {
            save_password(id, &self.login.username, &self.login.password);
        }
        super::reload();
        crate::ui::refresh_terminals();
        true
    }
}
fn ask_clear(heading: &str, body: &str, slot: &Slot<()>) {
    let set = slot.setter();
    alert(
        &i18n(heading),
        &i18n(body),
        vec![("cancel", i18n("Keep"), Look::Default), ("clear", i18n("Clear"), Look::Destructive)],
        move |r| {
            if r == "clear" {
                set(());
            }
        },
    );
}
fn confirm_sync(dir: &str, slot: &Slot<()>) {
    let set = slot.setter();
    alert(
        &i18n("Enable Cloud Sync?"),
        &i18n_f("This group will be exported to {}. Other team members with read access can import it.", &[dir]),
        vec![("cancel", i18n("Cancel"), Look::Default), ("enable", i18n("Enable"), Look::Suggested)],
        move |r| {
            if r == "enable" {
                set(());
            }
        },
    );
}
impl Dialog for EditGroup {
    fn size(&self) -> (f32, f32) {
        (600., 680.)
    }
    fn guarded(&self) -> bool {
        true
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Edit Group"));
        let save = f.header_end("Save", true);
        let mut all = vec![
            ("user", "Identity"),
            ("server", "SSH"),
            ("folder-plus", "Dynamic"),
            ("cog", "Automation"),
        ];
        if self.g.parent_id.is_none() {
            all.push(("refresh-cw", "Cloud Sync"));
        }
        self.tab = self.tab.min(all.len() - 1);
        f.tabs(&mut self.tab, &all);
        let tab = self.tab;
        f.scope(tab, |f| match tab {
            0 => self.identity(f),
            1 => self.ssh(f),
            2 => self.dynamic(f),
            3 => self.automation(f),
            _ => self.cloud(f),
        });
        if save && self.save() {
            f.close = true;
        }
    }
}

/// "Move Saved Passwords?".
struct MovePasswords {
    id: Uuid,
    sources: Vec<(Option<Uuid>, String)>,
    from: usize,
    to: String,
}
impl Dialog for MovePasswords {
    fn size(&self) -> (f32, f32) {
        (460., 0.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.alert = true;
        f.title(i18n("Move Saved Passwords?"));
        let names: Vec<&str> = self.sources.iter().map(|s| s.1.as_str()).collect();
        let mut at = self.from;
        let from = names[at.min(names.len() - 1)].to_string();
        let Some(plan) = read(|s| {
            crate::state::group_password_move(
                &s.list_groups_owned(),
                &s.list_connections_owned(),
                self.id,
                self.sources[at].0,
            )
        }) else {
            return;
        };
        f.text(if plan.is_empty() {
            i18n("No connection of this group keeps a password there.")
        } else {
            let n = u32::try_from(plan.len()).unwrap_or(u32::MAX);
            ni18n_f(
                "Up to {} saved password is copied from {} to {} and then removed from {}. One not found there is skipped; one that cannot be moved stays where it is.",
                "Up to {} saved passwords are copied from {} to {} and then removed from {}. One not found there is skipped; one that cannot be moved stays where it is.",
                n,
                &[&n.to_string(), &from, &self.to, &from],
            )
        });
        f.group("", "", |f| {
            f.combo("From", "", &mut at, &names);
        });
        self.from = at;
        if f.footer_button("Cancel", Look::Default, true) {
            f.close = true;
        }
        if f.footer_button("Move", Look::Suggested, !plan.is_empty()) {
            f.close = true;
            let Some(settings) = read(|s| s.settings().clone()) else { return };
            crate::state::move_group_passwords(&settings, plan, |r| match r {
                Err(labels) => fail(
                    "Passwords Not Moved",
                    &format!(
                        "{}\n\n{}",
                        i18n("These entries would end up in the same place in the destination, so one would overwrite the other. Rename one of them, or choose a destination that keeps groups apart."),
                        labels.join("\n")
                    ),
                ),
                Ok((failed, partial)) => {
                    if !partial.is_empty() {
                        crate::toast::show_warning_toast_on_active_window(&partial.join("\n"));
                    }
                    if !failed.is_empty() {
                        crate::state::report_unmoved_passwords(&failed);
                    }
                }
            });
        }
    }
}
fn move_passwords(id: Uuid) {
    let Some(d) = read(|s| {
        let secrets = &s.settings().secrets;
        let to = rustconn_core::secret::resolve_group_secret_backend(Some(id), &s.list_groups_owned());
        let mut all = vec![(None, crate::dialogs::backend_profiles::default_backend_label(secrets))];
        all.extend(secrets.backend_profiles.iter().map(|p| (Some(p.id), p.name.clone())));
        let to_name = all.iter().find(|a| a.0 == to).map(|a| a.1.clone()).unwrap_or_default();
        all.retain(|a| a.0 != to);
        MovePasswords { id, sources: all, from: 0, to: to_name }
    }) else {
        return;
    };
    if d.sources.is_empty() {
        fail("No Other Backend", &i18n("This group's passwords can only be in the backend it uses now."));
    } else {
        crate::ui::open(d);
    }
}

/// Edits the group `edit`, or makes a new one in `parent`.
pub fn open(edit: Option<Uuid>, parent: Option<Uuid>) {
    if let Some(id) = edit {
        if let Some(g) = read(|s| s.get_group(id).cloned()).flatten() {
            crate::ui::open(EditGroup::new(g));
        }
        return;
    }
    crate::ui::open(NewGroup {
        name: String::new(),
        icon: String::new(),
        parent,
        another: false,
        login: Login::new(None),
        description: String::new(),
        sub: parent.is_some(),
    });
}
