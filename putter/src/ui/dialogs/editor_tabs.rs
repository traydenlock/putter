//! The Data, Logging, Automation and Advanced pages of the connection editor.
use rustconn_core::activity_monitor::{ActivityMonitorConfig, MonitorMode};
use rustconn_core::automation::{ConnectionTask, ExpectRule, TaskCondition, builtin_templates};
use rustconn_core::config::keybindings::KeybindingSettings;
use rustconn_core::connection::RetryConfig;
use rustconn_core::connection::knock::{KnockSequence, SpaAllowIp, SpaConfig};
use rustconn_core::models::*;
use rustconn_core::monitoring::MonitoringOverride;
use rustconn_core::session::LogConfig;
use rustconn_core::variables::Variable;
use rustconn_core::wol::{DEFAULT_BROADCAST_ADDRESS, DEFAULT_WOL_PORT, DEFAULT_WOL_WAIT_SECONDS, MacAddress, WolConfig};

use super::super::parts::*;
use super::super::{fail, read};
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::Form;

const PATH: &str = "${connection_name}_${datetime}.log";
const TIMES: [&str; 5] =
    ["%Y-%m-%d %H:%M:%S", "%H:%M:%S", "%Y-%m-%d %H:%M:%S%.3f", "[%Y-%m-%d %H:%M:%S]", "%d/%m/%Y %H:%M:%S"];

struct Task {
    on: bool,
    command: String,
    timeout: u32,
    abort: bool,
    condition: bool,
}
impl Task {
    fn new(t: Option<&ConnectionTask>) -> Self {
        Task {
            on: t.is_some(),
            command: t.map(|t| t.command.clone()).unwrap_or_default(),
            timeout: t.and_then(|t| t.timeout_ms).unwrap_or(0),
            abort: t.is_none_or(|t| t.abort_on_failure),
            condition: t.is_some_and(|t| t.condition.only_first_in_folder || t.condition.only_last_in_folder),
        }
    }
    fn draw(&mut self, f: &mut Form, before: bool) {
        let title = if before { "Pre-Connect Task" } else { "Post-Disconnect Task" };
        f.group(title, "", |f| {
            let sub = if before { "Run command before connecting" } else { "Run command after disconnecting" };
            f.switch("Enable Task", sub, &mut self.on);
            f.enabled(self.on, |f| {
                f.entry_hint("Command", "Shell command to execute (supports ${variable} syntax)", &mut self.command, &i18n("e.g., /path/to/script.sh or vpn-connect ${host}"));
                f.number("Timeout (ms)", "0 = no timeout", &mut self.timeout, (0, 300_000), 1000);
                if before {
                    f.switch("Abort on Failure", "Cancel connection if this task fails", &mut self.abort);
                    f.switch("First Connection Only", "Only run when opening the first connection in a folder (useful for VPN setup)", &mut self.condition);
                } else {
                    f.switch("Last Connection Only", "Only run when closing the last connection in a folder (useful for cleanup)", &mut self.condition);
                }
            });
        });
    }
    fn build(&self, before: bool) -> Option<ConnectionTask> {
        let command = some_text(&self.command).filter(|_| self.on)?;
        let condition = TaskCondition {
            only_first_in_folder: before && self.condition,
            only_last_in_folder: !before && self.condition,
        };
        let mut t = if before {
            ConnectionTask::new_pre_connect(command).with_abort_on_failure(self.abort)
        } else {
            ConnectionTask::new_post_disconnect(command)
        }
        .with_condition(condition);
        if self.timeout > 0 {
            t = t.with_timeout(self.timeout);
        }
        Some(t)
    }
}

struct Var {
    v: Variable,
    description: String,
    inherited: bool,
    touched: bool,
}

pub struct Tabs {
    /// The connection is stored: the dialog closes.
    pub saved: bool,
    vars: Vec<Var>,
    log: LogConfig,
    log_on: bool,
    template: usize,
    rule_test: String,
    scripts: Vec<String>,
    login_timeout: u32,
    before: Task,
    after: Task,
    filter_command: String,
    filter_args: String,
    filter_on: bool,
    monitoring: usize,
    monitoring_seed: Option<rustconn_core::monitoring::MonitoringConfig>,
    activity: usize,
    quiet: u32,
    silence: u32,
    retry: RetryConfig,
    knock: String,
    spa: bool,
    spa_keys: [String; 2],
    spa_vault: [bool; 2],
    spa_access: String,
    spa_port: u16,
    spa_ip: usize,
    pub wol: bool,
    pub mac: String,
    wol_address: String,
    wol_port: u16,
    wol_wait: u32,
    mac_job: Job<Option<MacAddress>>,
}

impl Tabs {
    pub fn new(c: &Connection) -> Self {
        let globals = read(|s| s.settings().global_variables.clone()).unwrap_or_default();
        let mut vars: Vec<Var> = globals
            .into_iter()
            .map(|g| {
                let own = c.local_variables.get(&g.name).cloned();
                let touched = own.is_some();
                let v = own.unwrap_or_else(|| {
                    let mut v = g.clone();
                    v.value = String::new();
                    v
                });
                Var { description: v.description.clone().unwrap_or_default(), v, inherited: true, touched }
            })
            .collect();
        let mut own: Vec<&Variable> =
            c.local_variables.values().filter(|v| !vars.iter().any(|g| g.v.name == v.name)).collect();
        own.sort_by(|a, b| a.name.cmp(&b.name));
        vars.extend(own.into_iter().cloned().map(|v| Var {
            description: v.description.clone().unwrap_or_default(),
            v,
            inherited: false,
            touched: true,
        }));
        let log = c.log_config.clone();
        let spa = c.spa_config.clone();
        let wol = c.wol_config.clone();
        let monitoring = match MonitoringOverride::from_config(c.monitoring_config.as_ref()) {
            MonitoringOverride::Inherit => 0,
            MonitoringOverride::Enabled => 1,
            MonitoringOverride::Disabled => 2,
        };
        let act = c.activity_monitor_config.clone();
        Tabs {
            saved: false,
            vars,
            log_on: log.as_ref().is_some_and(|l| l.enabled),
            log: log.unwrap_or(LogConfig {
                enabled: true,
                path_template: String::new(),
                timestamp_format: TIMES[0].into(),
                max_size_mb: 10,
                retention_days: 30,
                max_files: None,
                log_activity: true,
                log_input: false,
                log_output: false,
                log_timestamps: false,
            }),
            template: 0,
            rule_test: String::new(),
            scripts: super::super::scripts::library_ids(),
            login_timeout: c.automation.login_timeout_secs.unwrap_or(0),
            before: Task::new(c.pre_connect_task.as_ref()),
            after: Task::new(c.post_disconnect_task.as_ref()),
            filter_command: c.postpend.as_ref().map(|p| p.command.clone()).unwrap_or_default(),
            filter_args: c.postpend.as_ref().map(|p| p.args.join(" ")).unwrap_or_default(),
            filter_on: c.postpend.as_ref().is_some_and(|p| p.enabled),
            monitoring,
            monitoring_seed: c.monitoring_config.clone(),
            activity: crate::monitor_mode::index_of(act.as_ref().and_then(|a| a.mode).unwrap_or(MonitorMode::Off))
                as usize,
            quiet: act.as_ref().and_then(|a| a.quiet_period_secs).unwrap_or(10),
            silence: act.as_ref().and_then(|a| a.silence_timeout_secs).unwrap_or(30),
            retry: c.retry_config.clone().unwrap_or(RetryConfig {
                max_attempts: 3,
                initial_delay_ms: 1000,
                max_delay_ms: 30_000,
                backoff_multiplier: rustconn_core::connection::DEFAULT_BACKOFF_MULTIPLIER,
                enabled: true,
            }),
            knock: c.knock_sequence.as_ref().map(KnockSequence::display).unwrap_or_default(),
            spa: spa.is_some(),
            spa_vault: spa.as_ref().map_or([false; 2], |s| [s.rijndael_key_in_vault, s.hmac_key_in_vault]),
            spa_ip: match spa.as_ref().map(|s| &s.allow_ip) {
                Some(SpaAllowIp::ResolvePublic) => 1,
                Some(SpaAllowIp::Explicit(_)) => 2,
                _ => 0,
            },
            spa_access: spa.as_ref().map_or_else(|| "tcp/22".into(), |s| s.access.clone()),
            spa_port: spa.as_ref().map_or(62201, |s| s.dest_port),
            spa_keys: spa.map_or_else(Default::default, |s| {
                [s.rijndael_key_ref.unwrap_or_default(), s.hmac_key_ref.unwrap_or_default()]
            }),
            wol: wol.is_some(),
            mac: wol.as_ref().map(|w| w.mac_address.to_string()).unwrap_or_default(),
            wol_address: wol
                .as_ref()
                .map_or_else(|| DEFAULT_BROADCAST_ADDRESS.to_string(), |w| w.broadcast_address.clone()),
            wol_port: wol.as_ref().map_or(DEFAULT_WOL_PORT, |w| w.port),
            wol_wait: wol.as_ref().map_or(DEFAULT_WOL_WAIT_SECONDS, |w| w.wait_seconds),
            mac_job: Job::default(),
        }
    }

    pub fn check(&self, _: &Connection) -> Result<(), String> {
        if !self.knock.trim().is_empty() && KnockSequence::parse(self.knock.trim()).is_err() {
            return Err(i18n("Invalid format. Use: 7000 8000/tcp 9000/udp"));
        }
        if self.spa && (0..2).any(|i| self.spa_keys[i].is_empty() && !self.spa_vault[i]) {
            return Err(i18n("Both the Rijndael key and the HMAC key are required for fwknop SPA"));
        }
        Ok(())
    }
    pub fn check_macros(&self, c: &Connection, k: &KeybindingSettings) -> Result<(), String> {
        crate::command_macros::validate_for_save(&c.automation.command_macros, k)
    }
    pub fn build(&self, c: &mut Connection) {
        c.local_variables = self
            .vars
            .iter()
            .filter(|v| v.touched && !v.v.name.trim().is_empty())
            .map(|v| {
                let mut n = Variable::new(v.v.name.trim(), v.v.value.clone());
                n.is_secret = v.v.is_secret;
                n.description = some_text(&v.description);
                (n.name.clone(), n)
            })
            .collect();
        c.custom_properties.retain(|p| !p.name.trim().is_empty());
        c.log_config = self.log_on.then(|| LogConfig {
            enabled: true,
            path_template: some_text(&self.log.path_template).unwrap_or_else(|| PATH.into()),
            ..self.log.clone()
        });
        let a = &mut c.automation;
        a.expect_rules.retain(|r| !r.pattern.is_empty());
        a.auto_scripts.retain(|s| !s.trim().is_empty());
        a.command_macros.retain(|m| !m.is_blank());
        trimmed(&mut a.username_prompt);
        trimmed(&mut a.password_prompt);
        a.login_timeout_secs = Some(self.login_timeout).filter(|t| *t > 0);
        c.pre_connect_task = self.before.build(true);
        c.post_disconnect_task = self.after.build(false);
        c.postpend = some_text(&self.filter_command).map(|command| PostpendCommand {
            command,
            args: rustconn_core::dialog_utils::parse_args(&self.filter_args),
            enabled: self.filter_on,
        });
        c.highlight_rules.retain(|r| !r.pattern.is_empty());
        let choice = [MonitoringOverride::Inherit, MonitoringOverride::Enabled, MonitoringOverride::Disabled]
            [self.monitoring.min(2)];
        c.monitoring_config = choice.apply(self.monitoring_seed.as_ref());
        let mode = Some(crate::monitor_mode::from_index(self.activity as u32)).filter(|m| *m != MonitorMode::Off);
        c.activity_monitor_config =
            (mode.is_some() || self.quiet != 10 || self.silence != 30).then(|| ActivityMonitorConfig {
                mode,
                quiet_period_secs: Some(self.quiet).filter(|q| *q != 10),
                silence_timeout_secs: Some(self.silence).filter(|s| *s != 30),
            });
        let r = &self.retry;
        let plain = r.enabled && r.max_attempts == 3 && r.initial_delay_ms == 1000 && r.max_delay_ms == 30_000;
        c.retry_config = (!plain).then(|| RetryConfig {
            backoff_multiplier: rustconn_core::connection::DEFAULT_BACKOFF_MULTIPLIER,
            max_delay_ms: r.max_delay_ms.max(r.initial_delay_ms),
            ..r.clone()
        });
        c.knock_sequence = some_text(&self.knock).and_then(|k| KnockSequence::parse(&k).ok());
        c.spa_config = self.spa.then(|| SpaConfig {
            rijndael_key_ref: Some(self.spa_keys[0].clone()).filter(|k| !k.is_empty()),
            hmac_key_ref: Some(self.spa_keys[1].clone()).filter(|k| !k.is_empty()),
            rijndael_key_in_vault: self.spa_vault[0] && self.spa_keys[0].is_empty(),
            hmac_key_in_vault: self.spa_vault[1] && self.spa_keys[1].is_empty(),
            access: some_text(&self.spa_access).unwrap_or_else(|| "tcp/22".into()),
            dest_port: self.spa_port,
            allow_ip: match self.spa_ip {
                1 => SpaAllowIp::ResolvePublic,
                2 => SpaAllowIp::Explicit(String::new()),
                _ => SpaAllowIp::SourceIp,
            },
        });
        c.wol_config =
            MacAddress::parse(self.mac.trim()).ok().filter(|_| self.wol).map(|mac_address| WolConfig {
                mac_address,
                broadcast_address: some_text(&self.wol_address)
                    .unwrap_or_else(|| DEFAULT_BROADCAST_ADDRESS.to_string()),
                port: self.wol_port,
                wait_seconds: self.wol_wait,
            });
    }

    // ---- pages --------------------------------------------------------------------------

    pub fn data(&mut self, f: &mut Form, c: &mut Connection) {
        let vars = &mut self.vars;
        f.group("Local Variables", "Use ${variable_name} syntax in connection fields", |f| {
            if vars.is_empty() {
                f.info("No variables defined", "");
            }
            let mut gone = None;
            for (i, v) in vars.iter_mut().enumerate() {
                f.scope(("var", i), |f| {
                    let (hint, sub) = if v.inherited {
                        ("Remove override", i18n("(Inherited from global - override value below)"))
                    } else {
                        ("Delete variable", String::new())
                    };
                    let name = if v.v.name.is_empty() { i18n("Variable") } else { v.v.name.clone() };
                    if f.item("head", "braces", &name, &sub, &[], &[("trash-2", hint)], false).button.is_some() {
                        gone = Some(i);
                    }
                    let mut hit = false;
                    f.enabled(!v.inherited, |f| hit |= f.entry_hint("Name", "", &mut v.v.name, "variable_name"));
                    if v.v.is_secret {
                        hit |= f.password("Secret Value", &mut v.v.value);
                    } else {
                        hit |= f.entry_hint("Value", "", &mut v.v.value, &i18n("Variable value"));
                    }
                    hit |= f.switch("Secret (mask value)", "", &mut v.v.is_secret);
                    hit |= f.entry_hint("Description", "", &mut v.description, &i18n("Optional description"));
                    v.touched |= hit;
                });
            }
            if let Some(i) = gone {
                if vars[i].inherited {
                    vars[i].touched = false;
                    vars[i].v.value.clear();
                } else {
                    vars.remove(i);
                }
                f.changed = true;
            }
        });
        if f.button("Add Variable", Look::Default) {
            vars.push(Var { v: Variable::new("", ""), description: String::new(), inherited: false, touched: true });
        }
        f.group("Custom Properties", "Text, URL (clickable), or Protected (masked) metadata", |f| {
            let all = &mut c.custom_properties;
            if all.is_empty() {
                f.info("No custom properties", "");
            }
            let mut gone = None;
            for (i, p) in all.iter_mut().enumerate() {
                f.scope(("prop", i), |f| {
                    let name = if p.name.is_empty() { i18n("Property") } else { p.name.clone() };
                    if f.item("head", "tag", &name, "", &[], &[("trash-2", "Delete property")], false).button.is_some() {
                        gone = Some(i);
                    }
                    f.entry_hint("Name", "", &mut p.name, &i18n("Property name (e.g., asset_tag, docs_url)"));
                    let kinds = [
                        (PropertyType::Text, i18n("Text")),
                        (PropertyType::Url, i18n("URL")),
                        (PropertyType::Protected, i18n("Protected")),
                    ];
                    f.pick("Type", "", &mut p.property_type, &kinds);
                    if p.property_type == PropertyType::Protected {
                        f.password("Value", &mut p.value);
                    } else {
                        f.entry_hint("Value", "", &mut p.value, &i18n("Property value"));
                    }
                });
            }
            if let Some(i) = gone {
                all.remove(i);
                f.changed = true;
            }
        });
        if f.button("Add Property", Look::Default) {
            c.custom_properties.push(CustomProperty::new_text("", ""));
        }
    }
    pub fn logging(&mut self, f: &mut Form, _: &mut Connection) {
        f.group("Session Logging", "Record terminal output to files", |f| {
            f.switch("Enable Logging", "When off, the global setting in Settings → Terminal → Logging applies", &mut self.log_on);
        });
        let l = &mut self.log;
        f.enabled(self.log_on, |f| {
            f.group("Log Settings", "", |f| {
                f.entry_hint("Log Path", "A relative path is kept in the log directory from Settings", &mut l.path_template, PATH);
                let mut at = TIMES.iter().position(|t| *t == l.timestamp_format).unwrap_or(0);
                if f.combo("Timestamp Format", "Format for timestamps in log entries", &mut at, &TIMES) {
                    l.timestamp_format = TIMES[at].into();
                }
                f.number("Max Size (MB)", "Maximum log file size (0 = no limit)", &mut l.max_size_mb, (0, 1000), 1);
                f.number("Retention (days)", "Days to keep old log files (0 = keep forever)", &mut l.retention_days, (0, 365), 1);
                let mut n = l.max_files.unwrap_or(0);
                f.number("Max Files", "Newest log files to keep per connection in the log directory (0 = keep all)", &mut n, (0, 1000), 1);
                l.max_files = Some(n).filter(|n| *n > 0);
            });
            f.group("Content Options", "What to include in log files", |f| {
                f.switch("Log Connection Events", "Record connection and disconnection events", &mut l.log_activity);
                f.switch("Log Input", "Record keyboard input sent to remote", &mut l.log_input);
                f.switch("Log Output", "Record terminal output from remote", &mut l.log_output);
                f.switch("Add Timestamps", "Prepend timestamp to each log line", &mut l.log_timestamps);
            });
        });
    }
    pub fn automation(&mut self, f: &mut Form, c: &mut Connection) {
        rules(f, &mut c.automation.expect_rules, &mut self.template, &mut self.rule_test);
        auto_scripts(f, &mut c.automation.auto_scripts, &self.scripts, "Scripts from the script library to run after this connection's session starts");
        let macros = &mut c.automation.command_macros;
        let keys = read(|s| s.settings().keybindings.clone()).unwrap_or_default();
        f.group("Command Macros", "Commands sent with a shortcut while this connection's terminal has keyboard focus", |f| {
            if macros.is_empty() {
                f.info("No command macros", "");
            }
            let mut gone = None;
            for i in 0..macros.len() {
                let problem = crate::command_macros::macro_problem(macros, i, &keys).unwrap_or_default();
                let m = &mut macros[i];
                f.scope(("macro", i), |f| {
                    let name = if m.name.is_empty() { i18n("Macro") } else { m.name.clone() };
                    if f.item("head", "keyboard", &name, &problem, &[], &[("trash-2", "Delete macro")], false).button.is_some() {
                        gone = Some(i);
                    }
                    f.entry_hint("Name", "", &mut m.name, &i18n("Macro name"));
                    f.entry_hint("Command", "", &mut m.command, &i18n("Command to send, e.g. sudo -i"));
                    let mut k = m.keybind.clone().unwrap_or_default();
                    if f.recorder("Shortcut", "", &mut k, true) {
                        m.keybind = some_text(&k);
                    }
                    f.switch("Run (append Enter)", "Append a newline so the command runs rather than only being typed", &mut m.send_newline);
                });
            }
            if let Some(i) = gone {
                macros.remove(i);
            }
        });
        if f.button("Add Macro", Look::Default) {
            c.automation.command_macros.push(CommandMacro { send_newline: true, ..CommandMacro::default() });
        }
        login(f, &mut c.automation, &mut self.login_timeout);
        self.before.draw(f, true);
        self.after.draw(f, false);
        f.group("Output Filter", "Pipe terminal output through an external command for highlighting or processing", |f| {
            f.switch("Enable", "Pipe session output through this command", &mut self.filter_on);
            f.enabled(self.filter_on, |f| {
                f.entry_hint("Command", "Executable name or path (e.g., chromaterm, pv, ccze)", &mut self.filter_command, "chromaterm");
                f.entry_hint("Arguments", "Space-separated arguments to pass to the command", &mut self.filter_args, "--config /path/to/config.yml");
            });
        });
    }
    pub fn advanced(&mut self, f: &mut Form, c: &mut Connection) {
        f.group("Terminal Theme", "Override terminal colors for this connection. Without an override, the group's terminal theme applies", |f| {
            theme(f, &mut c.theme_override);
        });
        f.group("Remote Monitoring", "Override global monitoring settings for this connection. Works for SSH only; not available for RDP, VNC, Telnet and other protocols", |f| {
            f.combo("Enable Monitoring", "Collect CPU, RAM, disk and network metrics via SSH", &mut self.monitoring, &["Use global setting", "Enabled", "Disabled"].map(i18n));
        });
        f.group("Session Recording", "", |f| {
            f.switch("Record Session", "Save terminal output to file", &mut c.session_recording_enabled);
        });
        f.group("Activity Monitor", "Detect terminal output activity or silence", |f| {
            f.combo("Mode", &crate::monitor_mode::mode_row_subtitle(), &mut self.activity, &crate::monitor_mode::labels());
            match crate::monitor_mode::from_index(self.activity as u32) {
                MonitorMode::Activity => {
                    f.number("Quiet Period", "Seconds of silence before activity notification", &mut self.quiet, (1, 300), 1);
                }
                MonitorMode::Silence => {
                    f.number("Silence Timeout", "Seconds of no output before silence notification", &mut self.silence, (1, 600), 1);
                }
                _ => {}
            }
        });
        let r = &mut self.retry;
        f.group("Automatic Reconnection", "Retry connection with exponential backoff on failure", |f| {
            f.switch("Enable auto-reconnect", "Automatically retry when connection drops", &mut r.enabled);
            f.enabled(r.enabled, |f| {
                f.number("Maximum attempts", "Number of reconnection attempts before giving up", &mut r.max_attempts, (1, 10), 1);
                f.number("Initial delay (ms)", "Delay before first reconnection attempt", &mut r.initial_delay_ms, (100, 30_000), 100);
                f.number("Maximum delay (ms)", "Upper limit for backoff delay between attempts", &mut r.max_delay_ms, (1000, 120_000), 1000);
            });
        });
        f.group("Connection Behavior", "", |f| {
            f.switch("Skip port check before connecting", "Bypass TCP probe of the host. Useful for low-bandwidth links or hosts only reachable via a gateway.", &mut c.skip_port_check);
            let bad = !self.knock.trim().is_empty() && KnockSequence::parse(self.knock.trim()).is_err();
            let sub = if bad {
                "Invalid format. Use: 7000 8000/tcp 9000/udp"
            } else {
                "Send TCP/UDP packets to open firewall before connecting"
            };
            f.entry_hint("Port Knock Sequence", sub, &mut self.knock, &i18n("e.g., 7000 8000/tcp 9000/udp"));
        });
        f.group("Single Packet Authorization (fwknop)", "Send encrypted UDP packet to open firewall before connecting", |f| {
            f.switch("Enable SPA", "Send fwknop packet before connecting", &mut self.spa);
            f.enabled(self.spa, |f| {
                for (i, t) in ["Rijndael Key", "HMAC Key"].into_iter().enumerate() {
                    let kept = ["Rijndael Key (in vault)", "HMAC Key (in vault)"][i];
                    f.password(if self.spa_vault[i] { kept } else { t }, &mut self.spa_keys[i]);
                }
                f.entry("Access", &mut self.spa_access);
                f.number("Destination Port", "UDP port for the SPA packet (default: 62201)", &mut self.spa_port, (1, 65535), 1);
                f.combo("Allow IP", "IP address to authorize in the SPA packet", &mut self.spa_ip, &["Source IP", "Resolve Public", "Explicit"].map(i18n));
            });
        });
        highlight(f, &mut c.highlight_rules);
        self.wake(f, c);
    }
    fn wake(&mut self, f: &mut Form, c: &Connection) {
        if let Some(r) = self.mac_job.done() {
            match r {
                Some(mac) => {
                    self.mac = mac.to_string();
                    if mac.is_locally_administered() {
                        fail("MAC address may be temporary", &i18n("This looks like a randomized (private) address, which changes periodically. Wake-on-LAN will stop working once it rotates — turn off the private address for this network on the target device, or read it again later."));
                    }
                }
                None => fail("MAC address not found", &i18n("The host is not in this computer's ARP cache. It must be powered on and on the same local network. For a host beyond a router, read its MAC over an SSH session instead.")),
            }
        }
        f.group("Wake-on-LAN", "Send magic packet before connecting", |f| {
            f.switch("Enable WOL", "Send magic packet before connecting", &mut self.wol);
            f.enabled(self.wol, |f| {
                let bad = !self.mac.trim().is_empty() && MacAddress::parse(self.mac.trim()).is_err();
                let sub = if bad { "Format: AA:BB:CC:DD:EE:FF" } else { "" };
                f.entry_hint("MAC Address", sub, &mut self.mac, &i18n("AA:BB:CC:DD:EE:FF"));
                f.enabled(self.wol && !self.mac_job.busy, |f| {
                    if f.row_button("Detect the MAC address from this network", "", "Detect") {
                        let host = c.host.trim().to_string();
                        if host.is_empty() {
                            fail("No host set", &i18n("Enter the host address first, then detect its MAC."));
                        } else {
                            self.mac_job.start(move || rustconn_core::wol::lookup_mac_for_host(&host));
                        }
                    }
                });
                f.entry("Broadcast Address", &mut self.wol_address);
                f.number("UDP Port", "Default: 9", &mut self.wol_port, (1, 65535), 1);
                f.number("Wait Time (sec)", "Time to wait for boot", &mut self.wol_wait, (0, 300), 1);
            });
        });
    }
}

/// The highlight rules of a connection or of all terminals.
pub fn highlight(f: &mut Form, all: &mut Vec<HighlightRule>) {
    f.group("Highlight Rules", "Regex-based text highlighting for this connection", |f| highlight_rows(f, all));
    if f.scope("highlight", |f| f.button("Add Rule", Look::Default)) {
        all.push(HighlightRule::new(String::new(), String::new()));
    }
}
pub fn highlight_rows(f: &mut Form, all: &mut Vec<HighlightRule>) {
    if all.is_empty() {
        f.info("No highlight rules", "");
    }
    let mut gone = None;
    for (i, r) in all.iter_mut().enumerate() {
        f.scope(("highlight", i), |f| {
            let name = if r.name.is_empty() { i18n("Rule name") } else { r.name.clone() };
            if f.item("head", "highlighter", &name, "", &[], &[("trash-2", "Delete rule")], false).button.is_some() {
                gone = Some(i);
            }
            f.entry("Name", &mut r.name);
            let bad = regex::Regex::new(&r.pattern).err().map(|_| i18n("Invalid regular expression"));
            let sub = bad.unwrap_or_else(|| {
                i18n("Regular expression, for example (?i)\\bINFO\\b. Set the colour in the fields to the right.")
            });
            f.entry_hint("Pattern (regex)", &sub, &mut r.pattern, "");
            f.color("Underline", &mut r.foreground_color);
            f.color("Background", &mut r.background_color);
            f.switch("Enable rule", "", &mut r.enabled);
        });
    }
    if let Some(i) = gone {
        all.remove(i);
        f.changed = true;
    }
}

/// Answers to prompts, with templates and a tester.
pub fn rules(f: &mut Form, all: &mut Vec<ExpectRule>, template: &mut usize, test: &mut String) {
    f.group("Expect Rules", "Auto-respond to terminal patterns (priority order)", |f| {
        if all.is_empty() {
            f.info("No expect rules", "");
        }
        let mut act = None;
        for (i, r) in all.iter_mut().enumerate() {
            f.scope(("rule", i), |f| {
                let b = [
                    ("arrow-up", "Move up (higher priority)"),
                    ("arrow-down", "Move down (lower priority)"),
                    ("trash-2", "Delete rule"),
                ];
                let name = i18n_f("Rule {}", &[&(i + 1).to_string()]);
                let bad = match regex::Regex::new(&r.pattern) {
                    Err(e) => e.to_string().lines().last().unwrap_or_default().to_string(),
                    Ok(_) => String::new(),
                };
                if let Some(b) = f.item("head", "message-square", &name, &bad, &[], &b, false).button {
                    act = Some((i, b));
                }
                f.entry_hint("Pattern", "", &mut r.pattern, &i18n("Regex pattern (e.g., password:\\s*$)"));
                f.entry_hint("Response", "Responses support ${password}, ${username}, and ${VARIABLE_NAME} placeholders resolved at connection time", &mut r.response, &i18n("Text to send (e.g., ${password}\\n)"));
                f.number("Priority", "Higher priority rules are checked first", &mut r.priority, (-1000, 1000), 1);
                let mut t = r.timeout_ms.unwrap_or(0);
                if f.number("Timeout", "Timeout in milliseconds (0 = no timeout)", &mut t, (0, 60_000), 100) {
                    r.timeout_ms = Some(t).filter(|t| *t > 0);
                }
                f.switch("Enabled", "", &mut r.enabled);
                f.switch("One-shot", "Fire only once, then remove the rule", &mut r.one_shot);
            });
        }
        let n = all.len();
        match act {
            Some((i, 0)) if i > 0 => all.swap(i, i - 1),
            Some((i, 1)) if i + 1 < n => all.swap(i, i + 1),
            Some((i, 2)) => {
                all.remove(i);
            }
            _ => {}
        }
        if act.is_some_and(|a| a.1 < 2) {
            // The order is the priority.
            for (i, r) in all.iter_mut().enumerate() {
                r.priority = ((n - i) * 10) as i32;
            }
        }
        if act.is_some() {
            f.changed = true;
        }
    });
    if f.button("Add Rule", Look::Default) {
        all.push(ExpectRule::new("", ""));
    }
    f.group("", "", |f| {
        let names: Vec<String> = builtin_templates().iter().map(|t| i18n(t.name)).collect();
        let sub = builtin_templates().get(*template).map_or("", |t| t.description);
        f.combo("From Template", sub, template, &names);
        if f.row_button("Add rules from a built-in template", "", "Add")
            && let Some(t) = builtin_templates().get(*template)
        {
            all.extend(t.rules());
            f.changed = true;
        }
    });
    f.group("Pattern Tester", "Test text against expect rule patterns", |f| {
        f.entry_hint("Test Input", "", test, &i18n("Test text against patterns"));
        let result = tested(all, test);
        f.info("Result", &result);
    });
}
fn tested(all: &[ExpectRule], text: &str) -> String {
    let text = rustconn_core::session::strip_ansi_escapes(text);
    if text.is_empty() {
        return i18n("Enter text above to test patterns");
    }
    let mut sorted: Vec<_> = all.iter().filter(|r| r.enabled && !r.pattern.is_empty()).collect();
    sorted.sort_by_key(|r| std::cmp::Reverse(r.priority));
    for r in sorted {
        match regex::Regex::new(&r.pattern) {
            Ok(re) if re.is_match(&text) => {
                return i18n_f("Matched pattern: “{}”\nResponse: “{}”", &[&r.pattern, &r.response]);
            }
            Ok(_) => {}
            Err(e) => return i18n_f("Invalid pattern “{}”: {}", &[&r.pattern, &e.to_string()]),
        }
    }
    i18n("No patterns matched")
}
/// The texts that an automatic login waits for.
pub fn login(f: &mut Form, a: &mut AutomationConfig, timeout: &mut u32) {
    f.group("Automatic Login", "Telnet and serial sessions log in by typing at the device's own prompts. SSH types only the password.", |f| {
        f.opt_entry_hint("Username Prompt", "Expected text; empty detects login:, Username: and >>User name:", &mut a.username_prompt, "User name:");
        f.opt_entry_hint("Password Prompt", "Expected text; empty detects Password: in every supported language", &mut a.password_prompt, "Password:");
        f.number("Login Timeout (seconds)", "How long to watch for the prompt; 0 = default (10 s)", timeout, (0, 600), 5);
    });
}
/// The list of library scripts that run when a session starts.
pub fn auto_scripts(f: &mut Form, own: &mut Vec<String>, scripts: &[String], description: &str) {
    f.group("Auto-run Scripts", description, |f| {
        if own.is_empty() {
            f.info("No auto-run scripts", "");
        }
        let mut gone = None;
        for (i, s) in own.iter_mut().enumerate() {
            f.scope(("auto", i), |f| {
                let mut names = vec![i18n("(None)")];
                names.extend(scripts.iter().cloned());
                if !s.is_empty() && !scripts.contains(s) {
                    names.push(i18n_f("{} (not in this library)", &[s]));
                }
                let mut at = scripts
                    .iter()
                    .position(|n| n == s)
                    .map_or(if s.is_empty() { 0 } else { names.len() - 1 }, |i| i + 1);
                if f.combo("Script", "", &mut at, &names) {
                    *s = at.checked_sub(1).and_then(|i| scripts.get(i)).cloned().unwrap_or_default();
                }
                if f.row_button("Remove from this list", "", "Remove") {
                    gone = Some(i);
                }
            });
        }
        if let Some(i) = gone {
            own.remove(i);
        }
    });
    if f.button("Add Script", Look::Default) {
        own.push(String::new());
    }
}
