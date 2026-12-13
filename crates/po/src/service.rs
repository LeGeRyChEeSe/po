//! Po's service: a small process without a window, started at logon, that keeps the phone's
//! link alive even when no Po is open.
//!
//! It holds the link (QUIC endpoint, the account's directory), lists the projects (the folders
//! of the saved sessions) and the open sessions (the `live` registry), and bridges the phone to
//! each of them through their local control server. It can also open a session itself, without
//! a terminal (`po --headless`), in the project the phone chose. It keeps no conversation: the
//! sessions do.
//!
//! `po service install` registers it at logon (a scheduled task, else the user's Run key: no
//! administrator rights), `uninstall` removes it, `start`/`stop` start and stop it, `status`
//! says how it is, `run` is the service itself.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use po_i18n::t;
use po_link::link::Backend;
use po_link::tls::Peer;
use po_wire::{Feed, ProjectInfo, Reply, Request, SessionInfo, Subscribe};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// `%APPDATA%\po\link`: the PC's keys, its directory, the service's state.
pub fn link_dir() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("po").join("link"))
}

fn file(name: &str) -> Option<PathBuf> {
    link_dir().map(|d| d.join(name))
}

/// Where a program the service started writes (see [`spawn_program`]).
pub(crate) fn log_file(name: &str) -> Option<PathBuf> {
    file(name)
}

/// What the user chose for the link: the PC's name, its UDP port.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub name: Option<String>,
    pub port: Option<u16>,
}

impl Settings {
    pub fn load() -> Self {
        file("settings.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = file("settings.json").ok_or_else(|| std::io::Error::other("no config folder"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default())
    }

    /// The PC's name: the one chosen, else the machine's.
    pub fn name(&self) -> String {
        self.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(hostname)
    }

    /// The port: chosen once at random, then kept (a router's opening and the phones' last known
    /// address stay valid) - unless it can no longer be opened: Windows reserves ranges of ports
    /// for Hyper-V and WSL, different after a restart, and another program may hold it. Then
    /// another is chosen and kept.
    pub fn port(&mut self) -> u16 {
        if let Some(port) = self.port {
            // A service restarting: the previous one may still be letting the port go. Changing
            // it would send every phone back through the directory before it reconnects.
            for _ in 0..12 {
                if port_free(port) {
                    return port;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
        let mut port = random_port();
        for _ in 0..50 {
            if port_free(port) {
                break;
            }
            port = random_port();
        }
        self.port = Some(port);
        let _ = self.save();
        port
    }
}

/// A port under Windows' dynamic range (49152 and up), where Hyper-V and WSL take theirs.
fn random_port() -> u16 {
    let random = u16::from_le_bytes(po_link::identity::random::<2>());
    30_000 + random % 19_000
}

/// Where a port is tried: every address, but the loopback in tests, as the link does there
/// (`po_link::net::LOOPBACK_ONLY`: no firewall question for each new test binary).
const ANY_V4: std::net::Ipv4Addr = if cfg!(test) { std::net::Ipv4Addr::LOCALHOST } else { std::net::Ipv4Addr::UNSPECIFIED };
const ANY_V6: std::net::Ipv6Addr = if cfg!(test) { std::net::Ipv6Addr::LOCALHOST } else { std::net::Ipv6Addr::UNSPECIFIED };

/// Can the link open this UDP port, on IPv6 and IPv4 alike?
fn port_free(port: u16) -> bool {
    // One after the other (each closed at once): on Linux an IPv6 socket also takes the IPv4 port.
    let v6 = std::net::UdpSocket::bind((ANY_V6, port)).is_ok();
    let v4 = std::net::UdpSocket::bind((ANY_V4, port)).is_ok();
    // A machine without IPv6 still has a usable port if IPv4 opens it.
    v4 && (v6 || std::net::UdpSocket::bind((std::net::Ipv6Addr::LOCALHOST, 0)).is_err())
}

pub fn hostname() -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok().filter(|h| !h.is_empty()).unwrap_or_else(|| "PC".into())
}

/// What the running service says about itself, rewritten every few seconds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub pid: u32,
    /// `running`, `signed_out`, `error`.
    pub state: String,
    pub updated: u64,
    pub started: u64,
    pub login: String,
    pub id: String,
    pub name: String,
    pub port: u16,
    pub addresses: Vec<String>,
    pub mapping: Option<String>,
    /// (id, name, kind, last seen).
    pub devices: Vec<(String, String, String, u64)>,
    pub error: Option<String>,
}

/// The service's state, if it is running (it wrote it recently).
pub fn running() -> Option<State> {
    // Its lock free: no service, even if one that ended abruptly wrote its state a moment ago.
    if let Some(path) = file("service.lock")
        && let Ok(lock) = std::fs::OpenOptions::new().write(true).open(path)
        && lock.try_lock().is_ok()
    {
        return None;
    }
    let state: State = serde_json::from_str(&std::fs::read_to_string(file("service.json")?).ok()?).ok()?;
    (po_link::directory::now().saturating_sub(state.updated) <= 20).then_some(state)
}

/// Something for the running service to do: it reads the folder every few seconds.
pub fn ask(op: &str, value: &str) -> std::io::Result<()> {
    let dir = link_dir().ok_or_else(|| std::io::Error::other("no config folder"))?.join("requests");
    std::fs::create_dir_all(&dir)?;
    let name = format!("{}-{}.json", po_link::directory::now(), u32::from_le_bytes(po_link::identity::random::<4>()));
    std::fs::write(dir.join(name), json!({"op": op, "value": value}).to_string())
}

fn take_requests() -> Vec<(String, String)> {
    let Some(dir) = link_dir().map(|d| d.join("requests")) else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(v) = serde_json::from_str::<Value>(&text)
        {
            out.push((v["op"].as_str().unwrap_or_default().to_owned(), v["value"].as_str().unwrap_or_default().to_owned()));
        }
        let _ = std::fs::remove_file(path);
    }
    out
}

/// The GitHub account the link uses: Po's own remembered connection (not GitHub CLI's: the
/// phone must sign in with an account the user chose for Po).
pub fn token() -> Option<String> {
    crate::github::stored_token(&crate::github::Config::from_env())
}

pub fn github_config() -> po_link::github::Config {
    let c = crate::github::Config::from_env();
    po_link::github::Config { api: c.api, web: c.web, client_id: c.client_id }
}

/// `po service …`.
pub async fn command(arg: Option<&str>) -> Result<(), String> {
    match arg {
        Some("run") => run().await,
        Some("install" | "installer") => {
            let how = install()?;
            println!("{}", t!("service.installed", how = how));
            start()?;
            wait_started().await;
            println!("{}", t!("service.started"));
            Ok(())
        }
        Some("uninstall" | "retirer" | "desinstaller" | "désinstaller") => {
            let _ = stop().await;
            uninstall();
            println!("{}", t!("service.uninstalled"));
            Ok(())
        }
        Some("start" | "demarrer" | "démarrer") => {
            if running().is_some() {
                println!("{}", t!("service.already"));
                return Ok(());
            }
            start()?;
            wait_started().await;
            println!("{}", t!("service.started"));
            Ok(())
        }
        Some("stop" | "arreter" | "arrêter") => {
            stop().await?;
            println!("{}", t!("service.stopped"));
            Ok(())
        }
        None | Some("status" | "etat" | "état") => {
            for line in status_lines() {
                println!("{line}");
            }
            Ok(())
        }
        Some(other) => Err(t!("service.unknown", arg = other)),
    }
}

/// The service's state in a few lines, for `po service status` and `/rc`.
pub fn status_lines() -> Vec<String> {
    let mut out = Vec::new();
    match running() {
        Some(state) => {
            out.push(t!("service.status.running", pid = state.pid, port = state.port));
            match state.state.as_str() {
                "signed_out" => out.push(t!("service.status.signed_out").to_owned()),
                _ if !state.login.is_empty() => out.push(t!("service.status.account", login = state.login, name = state.name)),
                _ => {}
            }
            if !state.addresses.is_empty() {
                out.push(t!("service.status.addresses", list = state.addresses.join(", ")));
            }
            if let Some(mapping) = &state.mapping {
                out.push(t!("service.status.mapping", how = mapping));
            }
            for (_, name, kind, seen) in &state.devices {
                out.push(t!("service.status.device", name = name, kind = kind, ago = ago(*seen)));
            }
            if let Some(error) = &state.error {
                out.push(t!("service.status.error", error = error));
            }
        }
        None => out.push(t!("service.status.stopped").to_owned()),
    }
    out.push(if installed() { t!("service.status.at_logon").to_owned() } else { t!("service.status.not_at_logon").to_owned() });
    out
}

/// "3 min ago", for a device's last sign of life.
pub fn ago(when: u64) -> String {
    let secs = po_link::directory::now().saturating_sub(when);
    match secs {
        0..60 => t!("service.ago.now").to_owned(),
        60..3600 => t!("service.ago.minutes", n = secs / 60),
        3600..86_400 => t!("service.ago.hours", n = secs / 3600),
        _ => t!("service.ago.days", n = secs / 86_400),
    }
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// Starts `po` with `args` in the background, without a window, its output in `log`.
fn spawn_background(args: &[&str], dir: Option<&Path>, log: &str) -> Result<u32, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    spawn_program(&exe, args, dir, log)
}

/// Starts the service again from `program`, the binary an update just put in place (once the
/// running one stepped aside, `current_exe` may name the old one).
pub fn start_from(program: &Path) -> Result<(), String> {
    spawn_program(program, &["service", "run"], None, "service.log").map(|_| ())
}

fn spawn_program(program: &Path, args: &[&str], dir: Option<&Path>, log: &str) -> Result<u32, String> {
    spawn_program_with(program, args, dir, log, &[])
}

fn spawn_program_with(program: &Path, args: &[&str], dir: Option<&Path>, log: &str, envs: &[(&str, &str)]) -> Result<u32, String> {
    let mut command = std::process::Command::new(program);
    command.args(args).stdin(std::process::Stdio::null());
    for (key, value) in envs {
        command.env(key, value);
    }
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    if let Some(path) = file(log) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(out) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            if let Ok(err) = out.try_clone() {
                command.stderr(err);
            }
            command.stdout(out);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    command.spawn().map(|c| c.id()).map_err(|e| e.to_string())
}

pub fn start() -> Result<(), String> {
    // Started from session 0 (a remote shell, an agent's shell after the PC restarted), the
    // service would run there, without the user's Credential Manager: it is started in the
    // user's own session instead, as at logon. With no one signed in, here after all.
    #[cfg(windows)]
    if po_term::in_services_session() && start_in_user_session() {
        return Ok(());
    }
    spawn_background(&["service", "run"], None, "service.log").map(|_| ())
}

/// `po service start` run in the signed-in user's session, through a one-off interactive task of
/// the Task Scheduler (removed at once); true once the service runs.
#[cfg(windows)]
fn start_in_user_session() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let exe = exe.display().to_string().replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         $me = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value; \
         $action = New-ScheduledTaskAction -Execute '{exe}' -Argument 'service start'; \
         $principal = New-ScheduledTaskPrincipal -UserId $me -LogonType Interactive; \
         Register-ScheduledTask -TaskName '{USER_SESSION_TASK}' -Action $action -Principal $principal -Force | Out-Null; \
         Start-ScheduledTask -TaskName '{USER_SESSION_TASK}'"
    );
    let started = quiet("powershell", &["-NoProfile", "-NonInteractive", "-Command", &script]);
    let mut running = false;
    if started {
        for _ in 0..40 {
            if self::running().is_some() {
                running = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    let _ = quiet(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &format!("Unregister-ScheduledTask -TaskName '{USER_SESSION_TASK}' -Confirm:$false")],
    );
    running
}

#[cfg(windows)]
const USER_SESSION_TASK: &str = "Po service (user session)";

/// Waits until the service just started says it runs (a few seconds at most): a status read
/// right after `start` used to say "stopped".
async fn wait_started() {
    for _ in 0..40 {
        if running().is_some() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Asks the service to stop, and waits for it.
pub async fn stop() -> Result<(), String> {
    if running().is_none() {
        return Ok(());
    }
    ask("stop", "").map_err(|e| e.to_string())?;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if running().is_none() {
            return Ok(());
        }
    }
    Err(t!("service.stop_timeout").to_owned())
}

#[cfg(windows)]
const TASK: &str = "Po service";
#[cfg(windows)]
const RUN_VALUE: &str = "PoService";

#[cfg(windows)]
fn quiet(program: &str, args: &[&str]) -> bool {
    let mut command = std::process::Command::new(program);
    command.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.status().is_ok_and(|s| s.success())
}

/// Registers the service at logon; how it was done.
pub fn install() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        let line = format!("\"{}\" service start", exe.display());
        // A task at logon, if Windows lets a user make one; else the user's Run key, which needs
        // no rights at all.
        if quiet("schtasks", &["/Create", "/F", "/SC", "ONLOGON", "/TN", TASK, "/TR", &line, "/RL", "LIMITED"]) {
            return Ok(t!("service.how.task").to_owned());
        }
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        if quiet("reg", &["add", key, "/v", RUN_VALUE, "/t", "REG_SZ", "/d", &line, "/f"]) {
            return Ok(t!("service.how.run_key").to_owned());
        }
        Err(t!("service.install_failed").to_owned())
    }
    #[cfg(target_os = "macos")]
    {
        let dir = PathBuf::from(std::env::var_os("HOME").ok_or("no HOME")?).join("Library/LaunchAgents");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>dev.po.service</string>\
             <key>ProgramArguments</key><array><string>{}</string><string>service</string><string>run</string></array>\
             <key>RunAtLoad</key><true/></dict></plist>\n",
            exe.display()
        );
        std::fs::write(dir.join("dev.po.service.plist"), plist).map_err(|e| e.to_string())?;
        Ok("LaunchAgent".into())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dir = PathBuf::from(std::env::var_os("HOME").ok_or("no HOME")?).join(".config/autostart");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let entry = format!("[Desktop Entry]\nType=Application\nName=Po service\nExec=\"{}\" service run\nNoDisplay=true\n", exe.display());
        std::fs::write(dir.join("po-service.desktop"), entry).map_err(|e| e.to_string())?;
        Ok("autostart".into())
    }
}

pub fn uninstall() {
    #[cfg(windows)]
    {
        quiet("schtasks", &["/Delete", "/F", "/TN", TASK]);
        quiet("reg", &["delete", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", RUN_VALUE, "/f"]);
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        let _ = std::fs::remove_file(PathBuf::from(home).join("Library/LaunchAgents/dev.po.service.plist"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(home) = std::env::var_os("HOME") {
        let _ = std::fs::remove_file(PathBuf::from(home).join(".config/autostart/po-service.desktop"));
    }
}

pub fn installed() -> bool {
    #[cfg(windows)]
    {
        quiet("schtasks", &["/Query", "/TN", TASK]) || quiet("reg", &["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", RUN_VALUE])
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").is_some_and(|h| PathBuf::from(h).join("Library/LaunchAgents/dev.po.service.plist").exists())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("HOME").is_some_and(|h| PathBuf::from(h).join(".config/autostart/po-service.desktop").exists())
    }
}

fn write_state(state: &State) {
    if let Some(path) = file("service.json") {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = po_link::write_private(&path, serde_json::to_string_pretty(state).unwrap_or_default().as_bytes());
    }
}

/// The service itself.
pub async fn run() -> Result<(), String> {
    if let Some(state) = running()
        && state.pid != std::process::id()
    {
        return Err(t!("service.already").to_owned());
    }
    let dir = link_dir().ok_or("no config folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // One service at a time, even while the first one is between two attempts (its state file
    // then a little old): the lock is the system's, released when the process ends however.
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("service.lock")).map_err(|e| e.to_string())?;
    // `running()` takes it for an instant to check: a few tries before concluding another
    // service holds it.
    let mut held = false;
    for _ in 0..10 {
        if lock.try_lock().is_ok() {
            held = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if !held {
        return Err(t!("service.already").to_owned());
    }
    // Old requests are not for this run.
    take_requests();
    let identity = po_link::Identity::load_or_create(&dir.join("identity.json")).map_err(|e| e.to_string())?;
    let mut settings = Settings::load();
    let started = po_link::directory::now();
    let mut state = State { pid: std::process::id(), started, id: identity.id(), name: settings.name(), ..State::default() };
    let backend = Arc::new(Service::new(settings.name()));
    crate::update::spawn_service_checks();
    // Po Labs runs on its own, next to the service, whatever session is open.
    tokio::spawn(labs_host_watchdog());
    // Po's own engine installs follow its recommended versions (unless the user turned it off):
    // looked at a little after the start (Po may just have been updated), then every 6 hours.
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(120)).await;
        loop {
            let started = crate::engine_installs::keep_recommended();
            if !started.is_empty() {
                eprintln!("{}", t!("installs.auto.started", what = started.join(", ")));
            }
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        }
    });
    let mut failures = 0u32;
    loop {
        let Some(token) = token() else {
            state.state = "signed_out".into();
            state.login.clear();
            state.devices.clear();
            if wait_for_requests(Duration::from_secs(5), &mut state).await {
                break;
            }
            continue;
        };
        // Checked at each attempt: the port may have been taken or reserved meanwhile.
        let port = settings.port();
        state.port = port;
        let options = po_link::pc::Options {
            port,
            name: settings.name(),
            state: Some(dir.join("directory.json")),
            extra: extra_addresses(port),
            ..po_link::pc::Options::default()
        };
        let gh = po_link::github::GitHub::new(&github_config(), token.clone());
        let pc = match po_link::pc::Pc::start(identity.clone(), gh, options, backend.clone()).await {
            Ok(pc) => pc,
            Err(err) => {
                failures += 1;
                state.state = "error".into();
                state.error = Some(err);
                // GitHub unreachable at logon (no network yet): try again, less and less often.
                if wait_for_requests(Duration::from_secs((5 * failures as u64).min(120)), &mut state).await {
                    break;
                }
                continue;
            }
        };
        failures = 0;
        state.error = None;
        let mut stop = false;
        // The account changed (signed out, another one): the link starts again with it.
        while self::token().as_deref() == Some(token.as_str()) {
            let status = pc.status();
            state.state = "running".into();
            state.login = status.login.clone();
            state.name = settings.name();
            state.port = status.port;
            state.addresses = status.addresses.candidates().iter().map(|a| a.to_string()).collect();
            state.mapping = status.mapping.clone();
            state.devices = status
                .devices
                .iter()
                .map(|(id, name, kind, seen)| (id.clone(), name.clone(), format!("{kind:?}").to_lowercase(), *seen))
                .collect();
            state.error = status.last_error.clone();
            state.updated = po_link::directory::now();
            write_state(&state);
            tokio::time::sleep(Duration::from_secs(2)).await;
            for (op, value) in take_requests() {
                match op.as_str() {
                    "stop" => stop = true,
                    "revoke" => {
                        if let Err(e) = pc.revoke(&value).await {
                            state.error = Some(e);
                        }
                    }
                    "rename" => {
                        settings = Settings::load();
                        backend.set_name(settings.name());
                        let _ = pc.rename(&settings.name()).await;
                    }
                    "sync" => {
                        let _ = pc.sync_now().await;
                    }
                    _ => {}
                }
            }
            if stop {
                break;
            }
        }
        drop(pc);
        if stop {
            break;
        }
    }
    if let Some(path) = file("service.json") {
        let _ = std::fs::remove_file(path);
    }
    drop(lock);
    Ok(())
}

/// Waits, reading the requests and saying every few seconds that the service is still there
/// (else `status` and `/rc` would think it stopped between two attempts); true if asked to stop.
async fn wait_for_requests(total: Duration, state: &mut State) -> bool {
    let steps = (total.as_millis() / 500).max(1);
    for step in 0..steps {
        if step % 10 == 0 {
            state.updated = po_link::directory::now();
            write_state(state);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        if take_requests().iter().any(|(op, _)| op == "stop") {
            return true;
        }
    }
    false
}

/// Addresses published on top of those found: `PO_LINK_EXTRA` (comma-separated hosts), for an
/// emulator reaching this PC through its own address for it (10.0.2.2) or a test on localhost.
fn extra_addresses(port: u16) -> Vec<std::net::SocketAddr> {
    std::env::var("PO_LINK_EXTRA")
        .unwrap_or_default()
        .split(',')
        .filter_map(|h| h.trim().parse::<std::net::IpAddr>().ok())
        .map(|ip| std::net::SocketAddr::new(ip, port))
        .collect()
}

/// An open session, from the `live` registry.
#[derive(Debug, Clone)]
pub(crate) struct Live {
    pub(crate) pid: u32,
    url: String,
    pub(crate) workspace: String,
    pub(crate) kind: String,
}

/// Po Labs' host, if it runs (see `headless::run_labs`).
fn labs_host() -> Option<Live> {
    live_sessions().into_iter().find(|l| l.kind == "labs")
}

/// Starts Po Labs' host from the installed Po (the newest: a change kept replaces it, and the host
/// ends to come back on it), in Po Labs' workspace. Not while a session runs Po Labs the old way.
fn start_labs_host() -> Result<u32, String> {
    if po_tui::labs::lease().is_some_and(|l| l.session != po_tui::labs::HOST_SESSION && l.working) {
        return Err(t!("service.labs_old_holder").to_owned());
    }
    let dir = crate::labs::workspace().ok_or_else(|| t!("tui.labs.no_source").to_owned())?;
    spawn_program(&crate::labs::installed_binary(), &["--labs-host"], Some(&dir), "labs-host.log")
}

/// Keeps Po Labs' host running while Po Labs is on: started at once, started again if it ended.
async fn labs_host_watchdog() {
    loop {
        if crate::labs::enabled() && labs_host().is_none() && crate::labs::workspace().is_some() {
            let _ = start_labs_host();
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}

impl Live {
    /// Its control address (Po's MCP server, with its token).
    pub(crate) fn url(&self) -> &str {
        &self.url
    }
}

/// Sends `text` to an open session as if typed there (its first message, for a test window).
pub(crate) async fn send_prompt(live: &Live, text: &str) -> Result<(), String> {
    reqwest::Client::new()
        .post(format!("{}/input", live.url))
        .json(&json!({"kind": "prompt", "text": text}))
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub(crate) fn live_sessions() -> Vec<Live> {
    let Some(dir) = po_tui::control::live_dir() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Value>(&t).ok())
        .filter_map(|v| {
            Some(Live {
                pid: v["pid"].as_u64()? as u32,
                url: v["url"].as_str()?.to_owned(),
                workspace: v["workspace"].as_str().unwrap_or_default().to_owned(),
                kind: v["kind"].as_str().unwrap_or("tui").to_owned(),
            })
        })
        // An entry left by a process that ended without cleaning up (killed, crashed): removed,
        // or a later process given the same number would pass for that session.
        .filter(|l| {
            let alive = po_tools::jobs::process_alive(l.pid);
            if !alive && let Some(dir) = po_tui::control::live_dir() {
                let _ = std::fs::remove_file(dir.join(format!("{}.json", l.pid)));
            }
            alive
        })
        .collect()
}

/// Two spellings of one folder (Windows: case and separators do not matter).
pub(crate) fn same_folder(a: &str, b: &str) -> bool {
    let tidy = |p: &str| p.trim_end_matches(['\\', '/']).replace('\\', "/");
    if cfg!(windows) { tidy(a).eq_ignore_ascii_case(&tidy(b)) } else { tidy(a) == tidy(b) }
}

fn folder_name(path: &str) -> String {
    path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(path).to_owned()
}

/// What the service does with the phone's requests.
pub struct Service {
    name: std::sync::Mutex<String>,
    http: reqwest::Client,
    /// The saved session each open one had when last asked, by process: one that goes on in
    /// another Po (taken over at the keyboard) is found there under the key the phone knows.
    held: Arc<std::sync::Mutex<std::collections::HashMap<u32, String>>>,
}

impl Service {
    pub fn new(name: String) -> Self {
        Self { name: std::sync::Mutex::new(name), http: reqwest::Client::builder().no_proxy().build().unwrap_or_default(), held: Arc::default() }
    }

    fn set_name(&self, name: String) {
        *self.name.lock().unwrap_or_else(|e| e.into_inner()) = name;
    }

    /// The open sessions that answer, with what they say about themselves. An entry whose
    /// session no longer listens at all (its process died without removing it) is removed: it
    /// would show as an open session forever.
    async fn live(&self) -> Vec<(Live, Value)> {
        let asks = live_sessions().into_iter().map(|live| async move {
            let base = live.url.clone();
            let response = match self.http.get(format!("{base}/info")).timeout(Duration::from_millis(1500)).send().await {
                Ok(response) => response,
                Err(e) => {
                    if e.is_connect()
                        && !e.is_timeout()
                        && let Some(dir) = po_tui::control::live_dir()
                    {
                        let _ = std::fs::remove_file(dir.join(format!("{}.json", live.pid)));
                    }
                    return None;
                }
            };
            let info = response.json::<Value>().await.ok()?;
            if let Some(id) = info["session"].as_str() {
                self.held.lock().unwrap_or_else(|e| e.into_inner()).insert(live.pid, id.to_owned());
            }
            Some((live, info))
        });
        futures_util::future::join_all(asks).await.into_iter().flatten().collect()
    }

    async fn find(&self, key: &str) -> Option<Live> {
        // Po Labs' own session, served by the session holding it under `/labs`.
        if let Some(pid) = key.strip_prefix("labs:") {
            let pid: u32 = pid.parse().ok()?;
            return live_sessions().into_iter().find(|l| l.pid == pid).map(|l| Live { url: format!("{}/labs", l.url), ..l });
        }
        let pid: u32 = key.strip_prefix("live:")?.parse().ok()?;
        if let Some(live) = live_sessions().into_iter().find(|l| l.pid == pid) {
            return Some(live);
        }
        let id = self.held.lock().unwrap_or_else(|e| e.into_inner()).get(&pid).cloned()?;
        crate::handover::holder(&self.http, &id).await.map(|(live, _)| live)
    }

    /// Po Labs on this PC: as the session holding it publishes it, else from its notebook.
    /// What the PC is using now: processor, memory, cards, disks, the models loaded.
    async fn usage(&self) -> po_wire::MachineUsage {
        let live = self.live().await;
        Self::usage_of(&live).await
    }

    /// The same, the open sessions' servers taken from `live` (already asked).
    async fn usage_of(live: &[(Live, Value)]) -> po_wire::MachineUsage {
        let extra: Vec<String> = live
            .iter()
            .flat_map(|(_, info)| info["endpoints"].as_array().cloned().unwrap_or_default())
            .filter_map(|e| e.as_str().map(str::to_owned))
            .collect();
        // The measure (a quarter of a second of processor sampling, then `nvidia-smi`) and the
        // models' servers (network questions) wait on different things: together, the gauges
        // come in the time of the longer one instead of both added.
        let (measured, models) = tokio::join!(tokio::task::spawn_blocking(po_local::usage::measure), crate::running::loaded_with(&extra));
        let measured = measured.unwrap_or_default();
        let model = models.first().map(|m| m.id.clone());
        po_wire::MachineUsage {
            cpu_percent: measured.cpu_percent,
            ram_used_mib: measured.ram_used_mib,
            ram_total_mib: measured.ram_total_mib,
            gpus: measured
                .gpus
                .into_iter()
                .map(|g| po_wire::GpuUsage { name: g.name, percent: g.percent, vram_used_mib: g.vram_used_mib, vram_total_mib: g.vram_total_mib, temperature_c: g.temperature_c })
                .collect(),
            disks: measured.disks.into_iter().map(|d| po_wire::DiskUsage { name: d.name, free_gib: d.free_gib, total_gib: d.total_gib }).collect(),
            model,
            models,
            load: crate::model_catalog::progress(),
            pack: crate::packs_cmd::active().map(|p| po_wire::PackRef { id: p.id, name: p.name }),
            engines: crate::engines_ops::shown_activity(&po_local::activity::current()).map(po_tui::control::named),
        }
    }

    /// The cockpit in one answer. Given the stamp of the last one, it waits for the sessions,
    /// Po Labs or a model's load to change - looked at twice a second - and answers at the latest
    /// after [`COCKPIT_GAUGES`], when the gauges are due.
    async fn cockpit(&self, since: Option<String>) -> po_wire::CockpitInfo {
        let started = std::time::Instant::now();
        loop {
            // The open sessions asked once for both the list and Po Labs (each `/info` is a request
            // to every session, twice a second while the phone shows the cockpit).
            let live = self.live().await;
            let sessions = self.sessions_of(&live, None);
            let labs = Self::labs_overview_of(&live);
            let studio = tokio::task::spawn_blocking(crate::studio_live::read).await.ok().flatten();
            let stamp = cockpit_stamp(&sessions, &labs, crate::model_catalog::progress().as_ref(), studio.as_ref());
            if since.as_deref() != Some(stamp.as_str()) || started.elapsed() >= COCKPIT_GAUGES {
                return po_wire::CockpitInfo { stamp, sessions, labs, usage: Self::usage_of(&live).await, studio };
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    async fn labs_overview(&self) -> po_wire::LabsOverview {
        Self::labs_overview_of(&self.live().await)
    }

    /// Po Labs as told by `live`, the open sessions already asked.
    fn labs_overview_of(live: &[(Live, Value)]) -> po_wire::LabsOverview {
        let mut overview = po_wire::LabsOverview { enabled: crate::labs::enabled(), ..Default::default() };
        for (live, info) in live {
            if live.kind == "labs" {
                if let Ok(state) = serde_json::from_value::<po_wire::LabsState>(info["status"]["labs_state"].clone()) {
                    overview.holder = Some(format!("live:{}", live.pid));
                    overview.project = Some("Po Labs".to_owned());
                    overview.live = Some(format!("live:{}", live.pid));
                    overview.state = state;
                    return overview;
                }
                continue;
            }
            let published = &info["status"]["labs_state"];
            let Ok(state) = serde_json::from_value::<po_wire::LabsState>(published.clone()) else { continue };
            if published.is_null() || state.state == "elsewhere" {
                continue;
            }
            overview.holder = Some(format!("live:{}", live.pid));
            overview.project = Some(folder_name(&live.workspace));
            if matches!(state.state.as_str(), "working" | "front" | "paused" | "busy") {
                overview.live = Some(format!("labs:{}", live.pid));
            }
            overview.state = state;
            return overview;
        }
        overview.state = po_tui::labs_notebook_state(&po_tui::labs::Notebook::load());
        overview.state.state = if overview.enabled { "idle" } else { "off" }.to_owned();
        overview
    }

    /// An action from Po Labs' screen: the notebook's order at once (every Po reads it again
    /// within a second), the rest by the session holding Po Labs, as its own buttons would.
    async fn labs_act(&self, action: &str, id: Option<u32>, text: Option<String>) -> Result<String, String> {
        if let Some(done) = po_tui::labs_order(action, id, text.as_deref()) {
            return done;
        }
        let text = text.filter(|t| !t.trim().is_empty());
        match (action, id, text.as_deref()) {
            ("add", _, Some(summary)) => {
                po_tui::labs::Notebook::modify(|b| b.add(summary, "idea", false)).map_err(|e| e.to_string())?;
                return Ok(t!("tui.labs.request_added").to_owned());
            }
            ("drop", Some(id), _) => {
                po_tui::labs::Notebook::modify(|b| b.set_status(id, po_tui::labs::Status::Dropped)).map_err(|e| e.to_string())?;
                return Ok(t!("tui.labs.request_dropped").to_owned());
            }
            _ => {}
        }
        let mut overview = self.labs_overview().await;
        if overview.holder.is_none() && overview.enabled {
            let pid = start_labs_host()?;
            for _ in 0..120 {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if live_sessions().iter().any(|l| l.pid == pid) {
                    break;
                }
            }
            overview = self.labs_overview().await;
        }
        let holder = overview.holder.ok_or_else(|| t!("service.labs_no_holder").to_owned())?;
        let live = self.find(&holder).await.ok_or_else(|| t!("service.session_gone").to_owned())?;
        let input = po_wire::Input::Labs { action: action.to_owned(), id, text };
        let answer = self.post(&live, "input", serde_json::to_value(&input).unwrap_or_default()).await?;
        let said = answer["text"].as_str().unwrap_or_default().to_owned();
        if answer["error"].as_bool().unwrap_or(false) { Err(said) } else { Ok(said) }
    }

    async fn projects(&self) -> Vec<ProjectInfo> {
        // The user's list first, with their names, colours and icons; then the folders where Po
        // worked, unless they are Po's own or the user took them off the list.
        let registry = crate::projects::load();
        let shown = |path: &str| !crate::projects::technical(path) && !registry.iter().any(|p| p.hidden && same_folder(&p.path, path));
        let mut projects: Vec<ProjectInfo> = registry
            .iter()
            .filter(|p| !p.hidden && !crate::projects::technical(&p.path))
            .map(|p| ProjectInfo {
                path: p.path.clone(),
                name: p.name.clone(),
                last: p.added.clone(),
                color: p.color.clone(),
                icon: p.icon.clone(),
                icon_image: p.icon_image.clone(),
                background: p.background.clone(),
                ..Default::default()
            })
            .collect();
        for saved in po_agent::SessionStore::default_location().summaries().into_iter().filter(|s| shown(&s.workspace)) {
            match projects.iter_mut().find(|p| same_folder(&p.path, &saved.workspace)) {
                Some(p) => {
                    p.saved += 1;
                    if saved.saved_at > p.last {
                        p.last = saved.saved_at.clone();
                    }
                }
                None => projects.push(ProjectInfo { name: folder_name(&saved.workspace), path: saved.workspace.clone(), saved: 1, last: saved.saved_at.clone(), ..Default::default() }),
            }
        }
        for (live, info) in self.live().await.into_iter().filter(|(l, _)| l.kind != "labs" && shown(&l.workspace)) {
            let loading = serde_json::from_value::<po_wire::Loading>(info["status"]["loading"].clone()).ok();
            match projects.iter_mut().find(|p| same_folder(&p.path, &live.workspace)) {
                Some(p) => {
                    p.live += 1;
                    p.loading = p.loading.take().or(loading);
                }
                None if !live.workspace.is_empty() => projects.push(ProjectInfo {
                    name: folder_name(&live.workspace),
                    path: live.workspace.clone(),
                    live: 1,
                    loading,
                    ..Default::default()
                }),
                None => {}
            }
        }
        // A folder that no longer exists is no project to open a session in.
        projects.retain(|p| Path::new(&p.path).is_dir());
        // A folder of another machine is shown as that folder, not as its anchor here.
        for project in &mut projects {
            if let Some((remote, name)) = crate::remote_project::shown(Path::new(&project.path)) {
                if project.name.is_empty() || project.name == folder_name(&project.path) {
                    project.name = name;
                }
                project.remote = Some(remote);
            }
        }
        projects.sort_by(|a, b| (b.live > 0).cmp(&(a.live > 0)).then(b.last.cmp(&a.last)));
        projects
    }

    async fn sessions(&self, project: Option<&str>) -> Vec<SessionInfo> {
        let live = self.live().await;
        self.sessions_of(&live, project)
    }

    /// The sessions, the open ones as told by `live` (already asked).
    fn sessions_of(&self, live: &[(Live, Value)], project: Option<&str>) -> Vec<SessionInfo> {
        let mut out = Vec::new();
        let mut open_ids = Vec::new();
        // The saved ones of Po's own folders (Po Labs' trials, a temporary folder) stay out; an
        // open session is always listed, wherever it runs - the phone follows and closes it.
        let hidden = |workspace: &str| project.is_none() && crate::projects::technical(workspace);
        for (live, info) in live {
            if live.kind == "labs" || project.is_some_and(|p| !same_folder(p, &live.workspace)) {
                continue;
            }
            let saved = info["session"].as_str().map(str::to_owned);
            if let Some(id) = &saved {
                open_ids.push(id.clone());
            }
            out.push(SessionInfo {
                key: format!("live:{}", live.pid),
                live: true,
                headless: live.kind == "headless",
                saved_id: saved,
                title: info["status"]["title"].as_str().unwrap_or_default().to_owned(),
                project: live.workspace.clone(),
                model: info["status"]["model"].as_str().unwrap_or_default().to_owned(),
                model_label: po_tui::model_label(info["status"]["model"].as_str().unwrap_or_default()),
                busy: info["busy"].as_bool().unwrap_or(false),
                loading: info["status"]["loading"].is_object(),
                updated: String::new(),
                exchanges: info["exchanges"].as_u64().unwrap_or(0) as u32,
                approval: serde_json::from_value(info["pending_approval"].clone()).ok().flatten(),
                question: serde_json::from_value(info["pending_question"].clone()).ok().flatten(),
                tok_s: if info["busy"].as_bool().unwrap_or(false) { info["status"]["generation_tok_s"].as_f64().unwrap_or(0.0).round() as u32 } else { 0 },
            });
        }
        let store = po_agent::SessionStore::default_location();
        let saved = match project {
            Some(p) => store.summaries_for(Path::new(p)),
            None => store.summaries(),
        };
        for s in saved.into_iter().filter(|s| !open_ids.contains(&s.id) && !hidden(&s.workspace)).take(60) {
            out.push(SessionInfo {
                key: format!("saved:{}", s.id),
                live: false,
                headless: false,
                saved_id: Some(s.id.clone()),
                title: s.title.clone(),
                project: s.workspace.clone(),
                model: s.settings.last_model.clone().or(s.settings.model.clone()).unwrap_or_default(),
                model_label: po_tui::model_label(&s.settings.last_model.clone().or(s.settings.model.clone()).unwrap_or_default()),
                busy: false,
                loading: false,
                updated: s.saved_at.clone(),
                exchanges: s.exchange_count() as u32,
                approval: None,
                question: None,
                tok_s: 0,
            });
        }
        out
    }

    /// Opens a session without a terminal in `dir`; its key once it answers.
    async fn open(&self, dir: &str, resume: Option<&str>) -> Result<String, String> {
        if !Path::new(dir).is_dir() {
            return Err(t!("service.no_folder", path = dir));
        }
        let mut args = vec!["--headless"];
        if let Some(id) = resume {
            args.push("--resume");
            args.push(id);
        }
        let pid = spawn_background(&args, Some(Path::new(dir)), "headless.log")?;
        // It probes the models and loads the project first: a few seconds, more for a cold disk.
        for _ in 0..120 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if live_sessions().iter().any(|l| l.pid == pid) {
                return Ok(format!("live:{pid}"));
            }
        }
        Err(t!("service.open_timeout").to_owned())
    }

    /// The change of Po Labs on trial, tried from the phone: its build runs without a terminal in
    /// the change's own folder, told which change (it knows how to try it), and starts at once.
    async fn labs_test(&self, head: Option<&str>) -> Result<String, String> {
        let book = po_tui::labs::Notebook::load();
        let trial = match head {
            Some(head) => book.parked(head).cloned(),
            None => book.trial,
        }
        .ok_or_else(|| t!("labs.test.none").to_owned())?;
        let binary = trial.binary.clone().filter(|b| Path::new(b).is_file()).ok_or_else(|| t!("labs.test.no_build").to_owned())?;
        let sandbox = Path::new(&binary).parent().map(|d| d.join("sandbox")).ok_or("no folder")?;
        std::fs::create_dir_all(&sandbox).map_err(|e| e.to_string())?;
        // One test at a time: the one running already (opened from the terminal or before).
        if let Some(live) = crate::labs::running_test(&sandbox) {
            return Ok(format!("live:{}", live.pid));
        }
        // With tmux, in a window of its own there: seen from the terminal too (Termius), and
        // from here as a session in a terminal. It starts the test by itself.
        // The change and its test plan are in the build's context from the start (the brief beside
        // it); a build older than the brief cannot read them (nor a newer notebook, 2026-12-05):
        // it is sent them as its first message instead.
        let reads_brief = crate::labs::reads_brief(&binary);
        let first = if reads_brief { t!("labs.test.start").to_owned() } else { crate::labs::brief_text(&trial) };
        if crate::labs::tmux_running() {
            crate::labs::open_in_tmux(&trial, None, false)?;
            for _ in 0..120 {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if let Some(live) = crate::labs::running_test(&sandbox) {
                    // A terminal window that reads the brief starts the test by itself.
                    if !reads_brief {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        let _ = send_prompt(&live, &first).await;
                    }
                    return Ok(format!("live:{}", live.pid));
                }
            }
            return Err(t!("service.open_timeout").to_owned());
        }
        let brief = crate::labs::write_brief(&trial)?;
        let brief = brief.display().to_string();
        let pid = spawn_program_with(Path::new(&binary), &["--headless"], Some(&sandbox), "labs-test.log", &[(po_tui::labs::TEST_MARK, &trial.head), (po_tui::labs::TEST_BRIEF, &brief)])?;
        for _ in 0..120 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if live_sessions().iter().any(|l| l.pid == pid) {
                let key = format!("live:{pid}");
                if let Some(live) = self.find(&key).await {
                    let _ = send_prompt(&live, &first).await;
                }
                return Ok(key);
            }
        }
        Err(t!("service.open_timeout").to_owned())
    }

    /// A new conversation from the start of `session` (open or saved): its key, `saved:<id>`.
    async fn fork(&self, session: &str, users: usize) -> Result<String, String> {
        let id = match session.strip_prefix("saved:") {
            Some(id) => id.to_owned(),
            None => {
                let live = self.find(session).await.ok_or_else(|| t!("service.session_gone").to_owned())?;
                let info = self.http.get(format!("{}/info", live.url)).timeout(Duration::from_secs(3)).send().await.map_err(|e| e.to_string())?;
                let info: Value = info.json().await.map_err(|e| e.to_string())?;
                info["session"].as_str().filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| t!("service.fork_unsaved").to_owned())?
            }
        };
        let store = po_agent::SessionStore::default_location();
        let saved = store.load(&id).map_err(|e| e.to_string())?;
        let copy = saved.fork(users).ok_or_else(|| t!("service.fork_compacted").to_owned())?;
        store.save(&copy).map_err(|e| e.to_string())?;
        Ok(format!("saved:{}", copy.id))
    }

    /// Writes a file from the phone into the session's folder, under `.po/uploads`; the mention
    /// that attaches it to a message.
    async fn upload(&self, session: &str, name: &str, data: &str) -> Result<String, String> {
        use base64::Engine;
        let workspace = match session.strip_prefix("saved:") {
            Some(id) => po_agent::SessionStore::default_location().load(id).map_err(|e| e.to_string())?.workspace,
            None => self.find(session).await.ok_or_else(|| t!("service.session_gone").to_owned())?.workspace,
        };
        if workspace.is_empty() || !Path::new(&workspace).is_dir() {
            return Err(t!("service.no_folder", path = workspace));
        }
        // Base64 is a third longer than what it carries: a longer text is refused unread.
        if data.len() > po_wire::MAX_UPLOAD / 3 * 4 + 8 {
            return Err(t!("service.upload_too_big", max = po_wire::MAX_UPLOAD / (1024 * 1024)));
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(data.trim()).map_err(|_| t!("service.upload_invalid").to_owned())?;
        if bytes.len() > po_wire::MAX_UPLOAD {
            return Err(t!("service.upload_too_big", max = po_wire::MAX_UPLOAD / (1024 * 1024)));
        }
        let dir = Path::new(&workspace).join(".po").join("uploads");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        // What is sent from a phone stays out of the project's history.
        let ignore = dir.join(".gitignore");
        if !ignore.exists() {
            let _ = std::fs::write(&ignore, "*\n");
        }
        let file = format!("{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"), safe_file_name(name));
        std::fs::write(dir.join(&file), &bytes).map_err(|e| e.to_string())?;
        Ok(format!("@.po/uploads/{file}"))
    }

    /// An image of a session's conversation, in base64, for the phone to show it. Only an image
    /// file (by its extension), of a size a phone can take; a relative path is from the
    /// session's folder.
    async fn image(&self, session: &str, path: &str) -> Result<String, String> {
        use base64::Engine;
        let is_image = Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "mp4" | "m4v" | "webm" | "mov"));
        if !is_image {
            return Err(t!("service.image_refused").to_owned());
        }
        let full = if Path::new(path).is_absolute() {
            PathBuf::from(path)
        } else {
            let workspace = match session.strip_prefix("saved:") {
                Some(id) => po_agent::SessionStore::default_location().load(id).map_err(|e| e.to_string())?.workspace,
                None => self.find(session).await.ok_or_else(|| t!("service.session_gone").to_owned())?.workspace,
            };
            Path::new(&workspace).join(path)
        };
        // Reaching for a share gives this PC's login to its server: only for an open project there.
        if po_agent::is_network_path(&full.to_string_lossy()) && !crate::projects::load().iter().any(|p| full.starts_with(&p.path)) {
            return Err(t!("service.image_refused").to_owned());
        }
        let size = std::fs::metadata(&full).map_err(|e| format!("{}: {e}", full.display()))?.len();
        if size > po_wire::MAX_UPLOAD as u64 {
            return Err(t!("service.upload_too_big", max = po_wire::MAX_UPLOAD / (1024 * 1024)));
        }
        let bytes = tokio::fs::read(&full).await.map_err(|e| format!("{}: {e}", full.display()))?;
        Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    async fn post(&self, live: &Live, route: &str, body: Value) -> Result<Value, String> {
        let response = self.http.post(format!("{}/{route}", live.url)).json(&body).timeout(Duration::from_secs(130)).send().await.map_err(|e| e.to_string())?;
        response.json::<Value>().await.map_err(|e| e.to_string())
    }
}

/// A file name from the phone, made harmless: letters, digits, `.`, `-` and `_` only (no path,
/// no space a mention would cut at), not too long, never empty.
fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let mut out: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    out = out.trim_start_matches('.').to_owned();
    if out.chars().count() > 80 {
        // The extension is kept: it says what the file is.
        let ext = out.rsplit_once('.').map(|(_, e)| e.to_owned()).filter(|e| e.len() <= 8).unwrap_or_default();
        out = out.chars().take(70).collect();
        if !ext.is_empty() {
            out = format!("{out}.{ext}");
        }
    }
    if out.is_empty() { "file".into() } else { out }
}

/// Speech to text with the PC's own whisper (the one `/voice install` set up): nothing leaves
/// the PC.
async fn transcribe(audio: &str) -> Result<String, String> {
    use base64::Engine;
    let settings = po_tui::voice::Settings::load();
    if let Some(missing) = settings.missing() {
        return Err(t!("service.voice_missing", what = missing));
    }
    // Three minutes of 16 kHz mono 16-bit sound, and some room.
    if audio.len() > 8 * 1024 * 1024 {
        return Err(t!("service.voice_too_long").to_owned());
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(audio.trim()).map_err(|_| t!("service.upload_invalid").to_owned())?;
    if bytes.len() < 44 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(t!("service.voice_not_wav").to_owned());
    }
    let path = std::env::temp_dir().join(format!("po-phone-{}-{}.wav", std::process::id(), chrono::Local::now().format("%H%M%S%3f")));
    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    let result = po_tui::voice::transcribe(&settings, &path).await;
    let _ = std::fs::remove_file(&path);
    let text = result?;
    if text.trim().is_empty() {
        return Err(t!("service.voice_nothing").to_owned());
    }
    Ok(text)
}

/// Moves a saved session to the bin of sessions next to them: out of the lists, but not lost.
fn forget(id: &str) -> Result<(), String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(t!("service.session_gone").to_owned());
    }
    // A session open somewhere is not taken from under it.
    let store = po_agent::SessionStore::default_location();
    let from = store.root().join(format!("{id}.json"));
    if !from.is_file() {
        return Err(t!("service.session_gone").to_owned());
    }
    let bin = store.root().with_file_name("sessions-bin");
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    std::fs::rename(&from, bin.join(format!("{id}.json"))).map_err(|e| e.to_string())
}

fn identity_info(i: po_remote::identities::Identity) -> po_wire::IdentityInfo {
    po_wire::IdentityInfo { id: i.id, label: i.label, user: i.user, key: i.key, password: i.password }
}

fn key_info(k: po_remote::keys::KeyInfo) -> po_wire::KeyInfo {
    po_wire::KeyInfo { id: k.id, label: k.label, kind: k.kind, fingerprint: k.fingerprint, public: k.public, encrypted: k.encrypted, added: k.added }
}

fn done(answer: Result<Value, String>) -> Reply {
    match answer {
        Ok(v) if v["error"].as_bool() == Some(true) => Reply::Error { message: v["text"].as_str().unwrap_or_default().to_owned() },
        Ok(v) => Reply::Done { text: v["text"].as_str().unwrap_or_default().to_owned() },
        Err(e) => Reply::Error { message: e },
    }
}

#[async_trait]
impl Backend for Service {
    fn name(&self) -> String {
        self.name.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    async fn request(&self, _peer: &Peer, request: Request) -> Reply {
        let gone = || Reply::Error { message: t!("service.session_gone").to_owned() };
        match request {
            Request::Projects => Reply::Projects { projects: self.projects().await },
            Request::Sessions { project } => Reply::Sessions { sessions: self.sessions(project.as_deref()).await },
            Request::Input { session, input, .. } => match self.find(&session).await {
                Some(live) => done(self.post(&live, "input", serde_json::to_value(&input).unwrap_or_default()).await),
                None => gone(),
            },
            Request::Menu { session, line } => match self.find(&session).await {
                Some(live) => match self.post(&live, "menu", json!({"line": line})).await {
                    Ok(v) => Reply::Menu { menu: serde_json::from_value(v).ok() },
                    Err(e) => Reply::Error { message: e },
                },
                None => gone(),
            },
            Request::Commands { session } => match self.find(&session).await {
                Some(live) => match self.http.get(format!("{}/commands", live.url)).timeout(Duration::from_secs(10)).send().await {
                    Ok(r) => Reply::Commands { commands: r.json().await.unwrap_or_default() },
                    Err(e) => Reply::Error { message: e.to_string() },
                },
                None => gone(),
            },
            Request::NewSession { project, prompt } => match self.open(&project, None).await {
                Ok(key) => {
                    if let (Some(text), Some(live)) = (prompt.filter(|p| !p.trim().is_empty()), self.find(&key).await) {
                        let _ = self.post(&live, "input", json!({"kind": "prompt", "text": text})).await;
                    }
                    Reply::Session { key }
                }
                Err(message) => Reply::Error { message },
            },
            Request::LabsTest { head } => match self.labs_test(head.as_deref()).await {
                Ok(key) => Reply::Session { key },
                Err(message) => Reply::Error { message },
            },
            Request::Labs => Reply::Labs { labs: Box::new(self.labs_overview().await) },
            Request::LabsAct { action, id, text } => match self.labs_act(&action, id, text).await {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::Resume { saved } => {
                // Named as the phone followed it: a terminal session that has ended since.
                let saved = match saved.strip_prefix("live:").and_then(|p| p.parse::<u32>().ok()) {
                    Some(pid) => match self.held.lock().unwrap_or_else(|e| e.into_inner()).get(&pid).cloned() {
                        Some(id) => id,
                        None => return Reply::Error { message: t!("service.session_gone").to_owned() },
                    },
                    None => saved,
                };
                if let Some((live, _)) = self.live().await.into_iter().find(|(_, info)| info["session"].as_str() == Some(saved.as_str())) {
                    return Reply::Session { key: format!("live:{}", live.pid) };
                }
                match po_agent::SessionStore::default_location().load(&saved) {
                    Ok(session) => match self.open(&session.workspace, Some(&saved)).await {
                        Ok(key) => Reply::Session { key },
                        Err(message) => Reply::Error { message },
                    },
                    Err(e) => Reply::Error { message: e.to_string() },
                }
            }
            // A session closes from the phone wherever it was opened: a terminal one ends as with
            // `/quit` typed there.
            Request::Close { session } => match self.find(&session).await {
                Some(live) => done(self.post(&live, "close", json!({})).await),
                None => gone(),
            },
            Request::ProjectAdd { path, name, create, git } => match crate::projects::add(&path, name.as_deref(), create, git) {
                Ok(project) => Reply::Done { text: project.path },
                Err(message) => Reply::Error { message },
            },
            Request::ProjectEdit { path, name, color, icon } => match crate::projects::edit(&path, name.as_deref(), color.as_deref(), icon.as_deref()) {
                Ok(project) => Reply::Done { text: project.path },
                Err(message) => Reply::Error { message },
            },
            Request::ProjectRemove { path } => match crate::projects::remove(&path) {
                Ok(()) => Reply::Done { text: path },
                Err(message) => Reply::Error { message },
            },
            Request::Models => Reply::Models { models: crate::model_catalog::choices().await },
            Request::Reliability => {
                let (entries, roles, role_labels) = crate::scores::infos();
                Reply::Reliability { entries, roles, role_labels }
            }
            Request::Packs => {
                let (packs, roles) = crate::packs_cmd::infos().await;
                Reply::Packs { packs, roles }
            }
            Request::PackSave { pack } => match crate::packs_cmd::save(pack).await {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::PackRemove { id } => match crate::packs_cmd::remove(&id) {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::LoadModel { id, mode } => {
                let binary = crate::labs::installed_binary();
                match crate::model_catalog::start(id.as_deref(), mode.as_deref(), |args| spawn_program(&binary, args, None, "po-load.log")) {
                    Ok(model) => Reply::Done { text: t!("service.loading_model", model = po_tui::model_label(&model)) },
                    Err(message) => Reply::Error { message },
                }
            }
            // One release exactly, chosen in its list.
            Request::EngineInstall { kind, release: Some(release), .. } => match crate::engine_installs::start_release(&kind, release) {
                Ok(()) => Reply::Done { text: String::new() },
                Err(message) => Reply::Error { message },
            },
            Request::EngineReleases { kind } => match crate::engine_installs::releases(&kind).await {
                Ok(releases) => Reply::EngineReleases { releases },
                Err(message) => Reply::Error { message },
            },
            Request::EngineInstall { kind, latest, newest, .. } if kind == "llama.cpp" => {
                let which = if newest {
                    crate::engine_installs::Which::Newest
                } else if latest {
                    crate::engine_installs::Which::Latest
                } else {
                    crate::engine_installs::Which::Checked
                };
                match crate::engine_installs::start(which) {
                    Ok(()) => Reply::Done { text: String::new() },
                    Err(message) => Reply::Error { message },
                }
            }
            // ComfyUI: the release checked with Po, or the latest stable one.
            Request::EngineInstall { kind, latest, .. } if kind == "comfyui" => {
                let release = if latest { None } else { crate::engines_survey::certified_release("comfyui").map(|c| c.release) };
                match crate::engine_installs::start_comfy_release(release) {
                    Ok(()) => Reply::Done { text: String::new() },
                    Err(message) => Reply::Error { message },
                }
            }
            // Strata: the release checked with Po, in Po's folder; the user's own is left as it is.
            // Strata: the release checked with Po, or the latest stable one.
            Request::EngineInstall { kind, latest, .. } if kind == "strata" => match crate::engine_installs::start_strata_install(latest.then(|| "latest".to_owned())) {
                Ok(()) => Reply::Done { text: String::new() },
                Err(message) => Reply::Error { message },
            },
            Request::EngineInstall { .. } => Reply::Error { message: t!("installs.not_this").to_owned() },
            Request::ModelSettings { model } => Reply::ModelSettings { values: crate::engines_ops::model_settings(&model) },
            Request::ModelSettingSet { model, key, value } => match crate::engines_ops::set_model_setting(&model, &key, &value) {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::EngineLocate { kind, path } => match crate::engines_ui::locate(&kind, &path) {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::EngineHealth { kind } => match crate::engines_health::of(&kind).await {
                Ok(checks) => Reply::EngineHealth { checks },
                Err(message) => Reply::Error { message },
            },
            Request::SupportStatus { kind } => match crate::support::status(&kind).await {
                Ok(s) => Reply::SupportStatus { version: s.version, checked: s.checked, supported: s.supported, issue: s.issue },
                Err(message) => Reply::Error { message },
            },
            Request::EngineTask { kind } if kind == "model" => Reply::EngineTask { task: crate::engine_installs::model_task() },
            Request::EngineTask { kind } if kind == "studio-models" => Reply::EngineTask { task: crate::studio_models::task() },
            Request::StudioSources { workflow } => match crate::video::load_config() {
                None => Reply::Error { message: "no Studio set up".into() },
                Some(config) => match crate::studio_models::missing(&config, &workflow).await {
                    Ok(sources) => Reply::StudioSources { sources },
                    Err(message) => Reply::Error { message },
                },
            },
            Request::StudioFetchModels { workflow, file, url } => match crate::studio_models::start_fetch(workflow, file.zip(url)) {
                Ok(()) => Reply::Done { text: String::new() },
                Err(message) => Reply::Error { message },
            },
            Request::EngineTask { kind } if kind == "comfyui" => Reply::EngineTask { task: crate::engine_installs::comfy_task() },
            Request::EngineTask { kind } if kind == "strata" => Reply::EngineTask { task: crate::engine_installs::strata_task() },
            Request::StudioInstallComfy => match crate::engine_installs::start_comfy_install() {
                Ok(()) => Reply::Done { text: String::new() },
                Err(message) => Reply::Error { message },
            },
            Request::StudioUseComfy { folder } => {
                let paths = folder.and_then(|f| po_local::install::use_version(po_local::install::COMFY, &f).ok()).and_then(|()| po_local::install::active_comfy());
                match crate::video::use_comfy(paths) {
                    Ok(()) => Reply::Done { text: String::new() },
                    Err(message) => Reply::Error { message },
                }
            }
            Request::EngineTask { .. } => Reply::EngineTask { task: crate::engine_installs::task() },
            Request::Studio => Reply::Studio { studio: Box::new(crate::studio::info().await) },
            Request::StudioLive { preview } => {
                let (live, image) = tokio::task::spawn_blocking(move || {
                    let live = crate::studio_live::read();
                    let image = live.as_ref().filter(|l| l.preview > preview).and_then(|_| crate::studio_live::preview_image());
                    (live, image)
                })
                .await
                .unwrap_or_default();
                use base64::Engine;
                Reply::StudioLive { live: live.map(Box::new), image: image.map(|b| base64::engine::general_purpose::STANDARD.encode(b)) }
            }
            Request::StudioThumb { path } => match tokio::task::spawn_blocking(move || crate::studio::thumbnail(Path::new(&path))).await {
                Ok(Ok(bytes)) => {
                    use base64::Engine;
                    Reply::Done { text: base64::engine::general_purpose::STANDARD.encode(bytes) }
                }
                Ok(Err(message)) => Reply::Error { message },
                Err(e) => Reply::Error { message: e.to_string() },
            },
            Request::StudioFile { path } => {
                use base64::Engine;
                let inside = crate::video::load_config().is_some_and(|c| Path::new(&path).starts_with(&c.output_dir));
                match std::fs::metadata(&path) {
                    _ if !inside => Reply::Error { message: format!("{path}: not a file of the Studio") },
                    Ok(m) if m.len() > po_wire::MAX_UPLOAD as u64 => Reply::Error { message: t!("service.upload_too_big", max = po_wire::MAX_UPLOAD / (1024 * 1024)) },
                    Ok(_) => match tokio::fs::read(&path).await {
                        Ok(bytes) => Reply::Done { text: base64::engine::general_purpose::STANDARD.encode(bytes) },
                        Err(e) => Reply::Error { message: e.to_string() },
                    },
                    Err(e) => Reply::Error { message: e.to_string() },
                }
            }
            Request::SupportDraft { kind, extra } => match crate::support::facts(&kind).await {
                Ok(facts) => {
                    let draft = crate::support::draft(&facts, &tokio::task::spawn_blocking(crate::support::system_line).await.unwrap_or_default(), &extra);
                    Reply::SupportDraft { title: draft.title, body: draft.body, repo: draft.repo }
                }
                Err(message) => Reply::Error { message },
            },
            Request::SupportSend { kind, extra } => match crate::support::send(&kind, &extra).await {
                Ok(crate::support::Sent::Done { url, new }) => Reply::SupportSent { url: Some(url), new, login_url: None, login_code: None },
                Ok(crate::support::Sent::Login { url, code }) => Reply::SupportSent { url: None, new: false, login_url: Some(url), login_code: Some(code) },
                Err(message) => Reply::Error { message },
            },
            Request::StudioImportWorkflow { name, text } => match crate::studio::import_workflow(&name, &text) {
                Ok(name) => Reply::Done { text: name },
                Err(message) => Reply::Error { message },
            },
            Request::StudioAddSound { path, sound } => match crate::studio::add_sound(&path, sound) {
                Ok(id) => Reply::Done { text: id },
                Err(message) => Reply::Error { message },
            },
            Request::StudioGenerate { prompt, negative, workflow, image, data, name, width, height, seconds, sound, steps, cfg, seed, fps, models } => match crate::studio::generate(
                prompt,
                negative,
                workflow,
                image,
                data,
                name,
                width.zip(height),
                seconds.map(|s| s as f32),
                sound,
                crate::video::Tuning { steps, cfg: cfg.and_then(|c| c.replace(',', ".").parse().ok()), seed, fps: fps.map(|f| f as f32), models },
            ) {
                Ok(id) => Reply::Done { text: id },
                Err(message) => Reply::Error { message },
            },
            Request::StudioRemove { path } => match crate::studio::remove(&path) {
                Ok(()) => Reply::Done { text: String::new() },
                Err(message) => Reply::Error { message },
            },
            Request::ModelSearch { query } => match crate::engine_installs::search_models(&query).await {
                Ok(found) => Reply::ModelFound { found },
                Err(message) => Reply::Error { message },
            },
            Request::ModelDownloadFile { repo, file } => match crate::engine_installs::start_file_download(repo, file) {
                Ok(()) => Reply::Done { text: String::new() },
                Err(message) => Reply::Error { message },
            },
            Request::ModelOffers => Reply::ModelOffers { offers: tokio::task::spawn_blocking(crate::engine_installs::offers).await.unwrap_or_default() },
            Request::ModelDownload { id, quant } => match crate::engine_installs::start_download(id, quant) {
                Ok(()) => Reply::Done { text: String::new() },
                Err(message) => Reply::Error { message },
            },
            Request::EngineSelect { kind, path } if kind == "llama.cpp" => match crate::engine_installs::select_llama(&path) {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::EngineSelect { kind, path } if kind == "strata" => match crate::engine_installs::select_strata(&path) {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::EngineSelect { kind, .. } => Reply::Error { message: t!("installs.auto.unknown", kind = kind).to_owned() },
            Request::EngineAutoUpdate { kind, on } => match crate::engine_installs::set_auto_update(&kind, on) {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::EngineUse { kind, folder } if kind == "comfyui" => {
                let paths = folder.and_then(|f| po_local::install::use_version(po_local::install::COMFY, &f).ok()).and_then(|()| po_local::install::active_comfy());
                match crate::video::use_comfy(paths) {
                    Ok(()) => Reply::Done { text: String::new() },
                    Err(message) => Reply::Error { message },
                }
            }
            Request::EngineRemove { kind, folder } if kind == "strata" => match po_local::install::remove(po_local::install::STRATA, &folder) {
                Ok(()) => Reply::Done { text: t!("installs.removed", folder = folder).to_owned() },
                Err(message) => Reply::Error { message },
            },
            Request::EngineRemove { kind, folder } if kind == "comfyui" => match po_local::install::remove(po_local::install::COMFY, &folder) {
                Ok(()) => Reply::Done { text: t!("installs.removed", folder = folder).to_owned() },
                Err(message) => Reply::Error { message },
            },
            // A Strata Po installed (its versions are switched like llama.cpp's).
            Request::EngineUse { kind, folder: Some(folder) } if kind == "strata" => match crate::engine_installs::use_po_strata(&folder) {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::EngineUse { folder, .. } => match crate::engine_installs::use_from_phone(folder.as_deref()) {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::EngineRemove { folder, .. } => match po_local::install::remove(po_local::install::LLAMA, &folder) {
                Ok(()) => Reply::Done { text: t!("installs.removed", folder = folder).to_owned() },
                Err(message) => Reply::Error { message },
            },
            Request::Engines => {
                let (engines, millis) = crate::engines_survey::survey().await;
                Reply::Engines { engines, millis }
            }
            Request::ProjectImage { path, kind, name, data, source } => {
                use base64::Engine;
                let done = match (data, source) {
                    (Some(data), _) => match base64::engine::general_purpose::STANDARD.decode(data.trim()) {
                        Ok(bytes) if bytes.len() <= po_wire::MAX_UPLOAD => crate::projects::set_image(&path, &kind, &name, &bytes),
                        Ok(_) => Err(t!("service.upload_too_big", max = po_wire::MAX_UPLOAD / (1024 * 1024))),
                        Err(_) => Err(t!("service.upload_invalid").to_owned()),
                    },
                    (None, Some(source)) => crate::projects::set_image_from(&path, &kind, &source),
                    (None, None) => crate::projects::set_image(&path, &kind, "", &[]),
                };
                match done {
                    Ok((_, size)) => {
                        let (w, h) = if kind == "icon" { crate::projects::ICON_SIZE } else { crate::projects::BACKGROUND_SIZE };
                        let own = size.map(|(a, b)| format!("{a}x{b}")).unwrap_or_default();
                        Reply::Done { text: format!("{w}x{h} {own}").trim().to_owned() }
                    }
                    Err(message) => Reply::Error { message },
                }
            }
            Request::Browse { path, keys: true, .. } => match crate::projects::browse_keys(path.as_deref()) {
                Ok(places) => Reply::Places { places },
                Err(message) => Reply::Error { message },
            },
            Request::Keys => Reply::Keys { keys: po_remote::keys::list().into_iter().map(key_info).collect() },
            Request::KeyImport { label, text, path, passphrase } => {
                let done = match (text, path) {
                    (Some(text), _) => po_remote::keys::import(&label, &text, passphrase.as_deref()),
                    (None, Some(path)) => po_remote::keys::import_file(&path, &label, passphrase.as_deref()),
                    (None, None) => Err(po_remote::keys::ImportError::Failed("no key given".into())),
                };
                match done {
                    Ok(key) => Reply::KeyImported { key: Some(key_info(key)), need: None },
                    Err(po_remote::keys::ImportError::NeedPassphrase) => Reply::KeyImported { key: None, need: Some("passphrase".into()) },
                    Err(po_remote::keys::ImportError::WrongPassphrase) => Reply::KeyImported { key: None, need: Some("wrong".into()) },
                    Err(other) => Reply::Error { message: other.to_string() },
                }
            }
            Request::Identities => Reply::Identities { identities: po_remote::identities::list().into_iter().map(identity_info).collect() },
            Request::IdentitySave { id, label, user, key, password } => {
                match po_remote::identities::save(id.as_deref(), &label, &user, key.as_deref(), password.as_deref()) {
                    Ok(identity) => Reply::Done { text: identity.id },
                    Err(message) => Reply::Error { message },
                }
            }
            Request::IdentityRemove { id } => match po_remote::identities::remove(&id) {
                Ok(()) => Reply::Done { text: String::new() },
                Err(message) => Reply::Error { message },
            },
            Request::KeyRemove { id } => match po_remote::keys::remove(&id) {
                Ok(()) => Reply::Done { text: String::new() },
                Err(message) => Reply::Error { message },
            },
            Request::Browse { path, images, .. } => match crate::projects::browse_with(path.as_deref(), images) {
                Ok(places) => Reply::Places { places },
                Err(message) => Reply::Error { message },
            },
            Request::RemoteProbe { address } => Reply::RemoteProbe { probe: crate::remote_project::probe_info(&address).await },
            Request::RemoteConnect { spec, secret, remember, trust, add, name } => {
                match crate::remote_project::connect_for_phone(&spec, secret, remember, trust, add, name).await {
                    Ok(state) => Reply::Remote { state },
                    Err(message) => Reply::Error { message },
                }
            }
            Request::RemoteBrowse { spec, path } => match crate::remote_project::browse_for_phone(&spec, path.as_deref()).await {
                Ok(places) => Reply::Places { places },
                Err(message) => Reply::Error { message },
            },
            Request::ShareConnect { path, user, password, remember } => {
                match tokio::task::spawn_blocking(move || crate::projects::connect_share(&path, user.as_deref(), password.as_deref(), remember).map(|()| path)).await {
                    Ok(Ok(path)) => Reply::Done { text: path },
                    Ok(Err(message)) => Reply::Error { message },
                    Err(e) => Reply::Error { message: e.to_string() },
                }
            }
            Request::Fork { session, users } => match self.fork(&session, users as usize).await {
                Ok(key) => Reply::Session { key },
                Err(message) => Reply::Error { message },
            },
            Request::Upload { session, name, data } => match self.upload(&session, &name, &data).await {
                Ok(mention) => Reply::Done { text: mention },
                Err(message) => Reply::Error { message },
            },
            Request::Image { session, path } => match self.image(&session, &path).await {
                Ok(data) => Reply::Done { text: data },
                Err(message) => Reply::Error { message },
            },
            Request::Transcribe { audio } => match transcribe(&audio).await {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::Usage => Reply::Usage { usage: self.usage().await },
            // The model named as people read it; its file stays in the id.
            Request::Optimize { model, context, full, vision } => match crate::optimize::start(crate::optimize::Ask { model, context, full, vision }) {
                Ok(()) => Reply::Done { text: String::new() },
                Err(message) => Reply::Error { message },
            },
            // The run in memory, unless a newer one of its model was kept since (by a terminal).
            Request::OptimizeState => Reply::Optimize { state: tokio::task::spawn_blocking(crate::optimize::state_or_newer).await.ok().flatten().map(Box::new) },
            Request::OptimizeApply => match crate::optimize::apply() {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            // Kept optimizations: read from disk (an engine's version asked: blocking, briefly).
            Request::OptimizeSaved { model } => {
                let state = tokio::task::spawn_blocking(move || crate::optimize::saved(&model)).await.ok().flatten();
                Reply::Optimize { state: state.map(Box::new) }
            }
            Request::OptimizeApplySaved { model } => match tokio::task::spawn_blocking(move || crate::optimize::apply_saved(&model)).await.unwrap_or_else(|e| Err(e.to_string())) {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::OptimizeCheck { model } => match tokio::task::spawn_blocking(move || crate::optimize::start_check(&model)).await.unwrap_or_else(|e| Err(e.to_string())) {
                Ok(()) => Reply::Done { text: String::new() },
                Err(message) => Reply::Error { message },
            },
            Request::OptimizeEngineBack { model } => match tokio::task::spawn_blocking(move || crate::optimize::engine_back(&model)).await.unwrap_or_else(|e| Err(e.to_string())) {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::Optimizations => Reply::Optimizations { list: tokio::task::spawn_blocking(crate::optimize::saved_all).await.unwrap_or_default() },
            // Sent by a newer phone: said, the link kept.
            Request::Unknown => Reply::Error { message: t!("rc.unknown_request").to_owned() },
            Request::OptimizeCancel => {
                crate::optimize::cancel();
                Reply::Done { text: String::new() }
            }
            Request::Benches => Reply::Benches {
                benches: crate::bench::all().into_iter().map(|mut b| { b.model = po_tui::model_label(&b.model); b }).collect(),
                running: crate::bench::running(),
            },
            Request::BenchRun { label } => match crate::bench::start(label) {
                Ok(()) => Reply::Done { text: String::new() },
                Err(message) => Reply::Error { message },
            },
            Request::Cockpit { since } => Reply::Cockpit { cockpit: Box::new(self.cockpit(since).await) },
            Request::Forget { saved } if self.live().await.iter().any(|(_, info)| info["session"].as_str() == Some(saved.as_str())) => {
                Reply::Error { message: t!("service.forget_open").to_owned() }
            }
            Request::Forget { saved } => match forget(&saved) {
                Ok(()) => Reply::Done { text: t!("service.forgotten").to_owned() },
                Err(message) => Reply::Error { message },
            },
            Request::Unload { port: Some(port), model } => match crate::running::unload(port, model.as_deref().unwrap_or("")).await {
                Ok(text) => Reply::Done { text },
                Err(message) => Reply::Error { message },
            },
            Request::Unload { port: None, .. } => Reply::Done {
                text: if crate::background::unload_internal(true).await {
                    t!("chat.background.unloaded").to_owned()
                } else {
                    t!("chat.background.none_running").to_owned()
                },
            },
            Request::Hello { .. } | Request::Ping { .. } => Reply::Error { message: "handled by the link".into() },
        }
    }

    async fn subscribe(&self, _peer: &Peer, subscribe: Subscribe) -> mpsc::Receiver<Feed> {
        let (tx, rx) = mpsc::channel(1024);
        // A saved session, not open: shown as it was saved, to read before opening it again.
        if let Some(id) = subscribe.session.strip_prefix("saved:") {
            let feed = match po_agent::SessionStore::default_location().load(id) {
                Ok(saved) => {
                    // The whole conversation, archived part included: compaction must not cut it off.
                    let all: Vec<po_core::Message> = saved.archive.iter().chain(saved.messages.iter()).cloned().collect();
                    let mut conversation = po_wire::Conversation::new(po_tui::control::items_from_messages(&all));
                    conversation.status.title = Some(saved.title.clone());
                    conversation.status.workspace = saved.workspace.clone();
                    conversation.closed = true;
                    Feed::Snapshot { epoch: format!("saved-{id}"), seq: 0, conversation: Box::new(conversation) }
                }
                Err(e) => Feed::Gone { reason: e.to_string() },
            };
            let _ = tx.send(feed).await;
            return rx;
        }
        let Some(live) = self.find(&subscribe.session).await else {
            let _ = tx.send(Feed::Gone { reason: t!("service.session_gone").to_owned() }).await;
            return rx;
        };
        let mut url = format!("{}/events?epoch={}&since={}", live.url, subscribe.epoch.unwrap_or_default(), subscribe.since);
        let http = self.http.clone();
        let held = self.held.clone();
        let knows_live = subscribe.live;
        tokio::spawn(async move {
            let mut live = live;
            // Known from the start: the session may be taken over before any list asked for it.
            if let Ok(response) = http.get(format!("{}/info", live.url)).timeout(Duration::from_millis(1500)).send().await
                && let Ok(info) = response.json::<Value>().await
                && let Some(id) = info["session"].as_str()
            {
                held.lock().unwrap_or_else(|e| e.into_inner()).insert(live.pid, id.to_owned());
            }
            loop {
                match relay(&http, &url, knows_live, &tx).await {
                    Relayed::Left => return,
                    Relayed::Ended(reason) => {
                        let _ = tx.send(Feed::Gone { reason }).await;
                        return;
                    }
                    // Taken over at the keyboard: followed there, as if nothing had happened.
                    Relayed::HandedOver => {
                        let id = held.lock().unwrap_or_else(|e| e.into_inner()).get(&live.pid).cloned();
                        let Some(next) = next_holder(&http, id.as_deref(), &tx).await else {
                            let _ = tx.send(Feed::Gone { reason: t!("service.session_ended").to_owned() }).await;
                            return;
                        };
                        url = format!("{}/events?epoch=&since=0", next.url);
                        live = next;
                    }
                }
            }
        });
        rx
    }
}


/// How a session's feed ended.
enum Relayed {
    /// The phone stopped following.
    Left,
    Ended(String),
    HandedOver,
}

/// Passes a session's events on to the phone, until one of the two ends.
async fn relay(http: &reqwest::Client, url: &str, knows_live: bool, tx: &mpsc::Sender<Feed>) -> Relayed {
    use futures_util::StreamExt;
    let response = match http.get(url).send().await {
        Ok(r) => r,
        Err(e) => return Relayed::Ended(e.to_string()),
    };
    let mut stream = response.bytes_stream();
    let mut pending = Vec::new();
    loop {
        tokio::select! {
            chunk = stream.next() => {
                let Some(Ok(chunk)) = chunk else { break };
                pending.extend_from_slice(&chunk);
                while let Some(end) = pending.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = pending.drain(..=end).collect();
                    match serde_json::from_slice::<Feed>(&line) {
                        Ok(Feed::Gone { reason }) if reason == po_wire::HANDED_OVER => return Relayed::HandedOver,
                        // An older app cannot read it: its whole output comes when the tool ends.
                        Ok(Feed::Event { event: po_wire::Event::ToolLive { .. }, .. }) if !knows_live => {}
                        Ok(feed) => {
                            if tx.send(feed).await.is_err() {
                                return Relayed::Left;
                            }
                        }
                        Err(_) => {}
                    }
                }
            }
            // The phone stopped following: the session's stream is let go too.
            _ = tx.closed() => return Relayed::Left,
        }
    }
    Relayed::Ended(t!("service.session_ended").to_owned())
}

/// The Po that takes the session `id` over, once it has it: the other one saves and leaves first,
/// and a Po that just starts looks for its engines. `None` when none comes.
async fn next_holder(http: &reqwest::Client, id: Option<&str>, tx: &mpsc::Sender<Feed>) -> Option<Live> {
    let id = id?;
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_secs(180) && !tx.is_closed() {
        // The one leaving answers no more: its server is gone, or says it handed over.
        if let Some((live, info)) = crate::handover::holder(http, id).await
            && !info["handed_over"].as_bool().unwrap_or(false)
        {
            return Some(live);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    None
}

/// The longest a cockpit waits for a change: its gauges (processor, cards) are due by then.
const COCKPIT_GAUGES: Duration = Duration::from_secs(3);

/// What the cockpit's sessions, Po Labs and model load are, in a few characters: equal when
/// nothing the phone shows of them changed.
/// A generation counts by its phase, step and end, not its clock: the cockpit is not sent again
/// every second for the time alone (the gauges' round brings it).
fn cockpit_stamp(sessions: &[SessionInfo], labs: &po_wire::LabsOverview, load: Option<&po_wire::LoadProgress>, studio: Option<&po_wire::StudioLiveInfo>) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let studio = studio.map(|s| (&s.job, s.phase, &s.pass, s.step, s.steps, &s.node, s.done, &s.error, &s.result));
    serde_json::to_string(&(sessions, labs, load, studio)).unwrap_or_default().hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}
#[cfg(test)]
mod tests {
    use super::*;

    /// What the phone is given of this PC's open sessions, right now (`--ignored --nocapture`).
    #[tokio::test]
    #[ignore]
    async fn the_open_sessions_of_this_pc() {
        let service = Service::new("PC".into());
        for live in live_sessions() {
            let started = std::time::Instant::now();
            let answer = service.http.get(format!("{}/info", live.url)).timeout(Duration::from_secs(10)).send().await;
            println!("{} {} {} -> {:?} in {:?}", live.pid, live.kind, live.workspace, answer.map(|r| r.status()).map_err(|e| format!("{e:?}")), started.elapsed());
        }
        for s in service.sessions(None).await.into_iter().filter(|s| s.live) {
            println!("shown: {} « {} » {} model={} busy={}", s.key, s.title, s.project, s.model, s.busy);
        }
    }

    /// Follows the session `PO_FOLLOW` (`live:<pid>`) as a phone does and prints what comes: taken
    /// over at a terminal meanwhile, it must go on there (`--ignored --nocapture`).
    #[tokio::test]
    #[ignore]
    async fn a_session_followed_as_a_phone_does() {
        let service = Service::new("PC".into());
        let key = std::env::var("PO_FOLLOW").unwrap();
        let peer = Peer { id: "test".into(), name: "test".into(), ed: [0; 32] };
        let mut feed = service.subscribe(&peer, Subscribe { session: key.clone(), epoch: None, since: 0, live: true }).await;
        let started = std::time::Instant::now();
        while let Ok(Some(feed)) = tokio::time::timeout(Duration::from_secs(25), feed.recv()).await {
            let at = started.elapsed().as_secs_f32();
            match feed {
                Feed::Snapshot { conversation, .. } => println!("{at:.1} snapshot: {} rows, busy {}, closed {}", conversation.items.len(), conversation.busy, conversation.closed),
                Feed::Event { event: po_wire::Event::Status { .. }, .. } => {}
                Feed::Event { event, .. } => println!("{at:.1} {}", serde_json::to_string(&event).unwrap_or_default().chars().take(110).collect::<String>()),
                Feed::Gone { reason } => println!("{at:.1} gone: {reason}"),
            }
        }
        println!("found under its old key: {:?}", service.find(&key).await.map(|l| (l.pid, l.kind)));
    }

    /// A cockpit's stamp holds while nothing shown changes, and moves when a session does.
    #[test]
    fn a_cockpit_stamp_follows_what_is_shown() {
        let labs = po_wire::LabsOverview::default();
        let mut session = SessionInfo { title: "a".into(), ..Default::default() };
        let first = super::cockpit_stamp(std::slice::from_ref(&session), &labs, None, None);
        assert_eq!(first, super::cockpit_stamp(std::slice::from_ref(&session), &labs, None, None));
        session.busy = true;
        assert_ne!(first, super::cockpit_stamp(std::slice::from_ref(&session), &labs, None, None));
    }

    /// The cockpit asks the open sessions once a round and reads both its list and Po Labs from
    /// that one answer: each must see in it what it saw when asking on its own.
    #[test]
    fn the_sessions_and_po_labs_are_read_from_one_asking() {
        let folder = tempfile::tempdir().unwrap();
        let project = folder.path().display().to_string();
        let live = |pid: u32, kind: &str| Live { pid, url: format!("http://127.0.0.1:1/{pid}"), workspace: project.clone(), kind: kind.into() };
        let labs = po_wire::LabsState { state: "working".into(), ..Default::default() };
        let asked = vec![
            (live(11, "tui"), json!({"session": "s11", "busy": true, "status": {"title": "fixing", "labs_state": labs}})),
            (live(12, "labs"), json!({"status": {}})),
        ];
        let service = Service::new("PC".into());
        let sessions = service.sessions_of(&asked, Some(&project));
        assert_eq!(sessions.len(), 1, "Po Labs' own session is no session of the list");
        assert_eq!((sessions[0].key.as_str(), sessions[0].title.as_str(), sessions[0].busy), ("live:11", "fixing", true));
        let overview = Service::labs_overview_of(&asked);
        assert_eq!(overview.holder.as_deref(), Some("live:11"));
        assert_eq!(overview.live.as_deref(), Some("labs:11"), "working: followed under the session holding it");
        assert_eq!(overview.state.state, "working");
    }

    #[test]
    fn a_held_port_is_seen_and_new_ones_stay_under_the_dynamic_range() {
        let held = std::net::UdpSocket::bind((ANY_V4, 0)).unwrap();
        let port = held.local_addr().unwrap().port();
        assert!(!port_free(port), "a port another program holds is not free");
        drop(held);
        for _ in 0..1000 {
            let p = random_port();
            assert!((30_000..49_000).contains(&p), "{p}");
        }
    }
}
