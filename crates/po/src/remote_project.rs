//! A project on another machine, reached over SSH from this PC.
//!
//! Each one has an *anchor*: a folder of Po's data (`%APPDATA%\po\remote\<name>`) holding a
//! marker that names the remote folder. A session opened in an anchor - from the terminal, or by
//! the service for the phone - connects first, then its tools work there: files read and written
//! through the connection, commands run on that machine. Sessions, the projects list and the
//! phone know the project by its anchor, like any folder.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use po_remote::{Access, ConnectError, Spec};
use po_tools::remote::Remote;
use serde::{Deserialize, Serialize};

/// The file of an anchor that names its remote folder.
pub const MARKER: &str = ".po-remote.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Marker {
    spec: Spec,
}

/// Where the anchors are kept.
pub fn anchors_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("po").join("remote"))
}

/// A folder name for the anchor of `spec`: readable (`atlas-bots`), and distinct for each
/// remote folder.
fn anchor_name(spec: &Spec) -> String {
    let last = spec.path.trim_end_matches('/').rsplit('/').next().unwrap_or("").trim_start_matches('~');
    let base = if last.is_empty() { spec.label() } else { format!("{}-{last}", spec.label()) };
    let clean: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' }).collect();
    let hash = spec.uri().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
    format!("{}-{:04x}", clean.trim_matches('-'), hash & 0xffff)
}

/// The remote folder an anchor stands for; `None` for any other folder. Only a folder Po made
/// among its anchors is one: a cloned project holding such a file must not connect Po anywhere.
pub fn spec_at(dir: &Path) -> Option<Spec> {
    anchor_spec(&anchors_dir()?, dir)
}

fn anchor_spec(anchors: &Path, dir: &Path) -> Option<Spec> {
    if dir.canonicalize().ok()?.parent()? != anchors.canonicalize().ok()? {
        return None;
    }
    let text = std::fs::read_to_string(dir.join(MARKER)).ok()?;
    serde_json::from_str::<Marker>(&text).ok().map(|m| m.spec)
}

/// The anchor of `spec`, made if needed.
pub fn prepare(spec: &Spec) -> Result<PathBuf, String> {
    let dir = anchors_dir().ok_or("no data folder")?.join(anchor_name(spec));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let marker = serde_json::to_string_pretty(&Marker { spec: spec.clone() }).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(MARKER), marker).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// The anchors made so far, with what they stand for.
pub fn all() -> Vec<(PathBuf, Spec)> {
    let Some(dir) = anchors_dir() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<(PathBuf, Spec)> = entries.flatten().filter_map(|e| spec_at(&e.path()).map(|s| (e.path(), s))).collect();
    found.sort_by_key(|a| a.1.uri());
    found
}

static CURRENT: OnceLock<Arc<Remote>> = OnceLock::new();

/// The remote folder this session works in, once connected.
pub fn current() -> Option<Arc<Remote>> {
    CURRENT.get().cloned()
}

/// Opens the connection when the session's folder is an anchor. In a terminal, a machine met
/// for the first time shows its key to accept, and a password is asked when no key fits; the
/// session opened for the phone has had those settled by the service before.
pub async fn connect_here(interactive: bool) -> Result<(), String> {
    let Some(spec) = std::env::current_dir().ok().and_then(|d| spec_at(&d)) else { return Ok(()) };
    if CURRENT.get().is_some() || MIRRORED.get().is_some() {
        return Ok(());
    }
    if is_copied(&spec) {
        return start_copy(&spec, interactive).await;
    }
    let remote = connect(&spec, interactive).await?;
    po_tools::shell::announce_remote_shell(remote.shell_description());
    let _ = CURRENT.set(remote);
    Ok(())
}

/// Connects to `spec`, asking the user what is missing when `interactive`.
pub async fn connect(spec: &Spec, interactive: bool) -> Result<Arc<Remote>, String> {
    use po_i18n::t;
    let mut access = Access::default();
    let mut remember = false;
    loop {
        match po_remote::open_project(spec, access.clone()).await {
            Ok(remote) => {
                if let Some(secret) = &access.secret {
                    // Kept for the session of Windows at least: what the phone opens next finds it.
                    let _ = po_remote::secrets::store(&spec.secret_key(), spec.user.as_deref().unwrap_or(""), secret, remember);
                }
                return Ok(remote);
            }
            Err(ConnectError::UnknownKey { host, algorithm, fingerprint }) if interactive && access.trust.is_none() => {
                println!("{}", t!("remote.unknown_key", host = host, algorithm = algorithm, fingerprint = fingerprint));
                if !ask_yes(t!("remote.accept_key")) {
                    return Err(t!("remote.key_refused").to_owned());
                }
                access.trust = Some(fingerprint);
            }
            Err(ConnectError::NeedSecret { host, refused }) if interactive => {
                if refused {
                    po_remote::secrets::forget(&spec.secret_key());
                    println!("{}", t!("remote.password_refused", host = host));
                }
                let Some(secret) = read_hidden(&t!("remote.password", host = host)) else {
                    return Err(t!("remote.no_password").to_owned());
                };
                remember = ask_yes(t!("remote.remember"));
                access.secret = Some(secret);
            }
            Err(err) => return Err(t!("remote.failed", error = err.to_string()).to_owned()),
        }
    }
}

fn ask_yes(question: &str) -> bool {
    use std::io::Write;
    print!("{question} ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).is_ok() && matches!(line.trim().to_lowercase().as_str(), "o" | "oui" | "y" | "yes")
}

/// Reads a line without showing it.
fn read_hidden(prompt: &str) -> Option<String> {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, read};
    use std::io::Write;
    print!("{prompt} ");
    let _ = std::io::stdout().flush();
    crossterm::terminal::enable_raw_mode().ok()?;
    let mut text = String::new();
    let done = loop {
        match read() {
            Ok(Event::Key(key)) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Enter => break true,
                KeyCode::Esc => break false,
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break false,
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char(c) => text.push(c),
                _ => {}
            },
            Ok(_) => {}
            Err(_) => break false,
        }
    };
    let _ = crossterm::terminal::disable_raw_mode();
    println!();
    (done && !text.is_empty()).then_some(text)
}

/// SFTP, FTP, FTPS and WebDAV: no commands there, the session works on a copy (see
/// [`po_remote::mirror`]).
pub fn is_copied(spec: &Spec) -> bool {
    matches!(spec.protocol, po_remote::Protocol::Sftp | po_remote::Protocol::Ftp | po_remote::Protocol::Ftps | po_remote::Protocol::Webdav)
}

/// Where a copied folder starts when none is given: the home folder over SFTP, the root else.
fn copy_root(spec: &Spec) -> String {
    match (spec.path.is_empty(), spec.protocol) {
        (false, _) => spec.path.clone(),
        (true, po_remote::Protocol::Sftp) => "~".into(),
        (true, _) => "/".into(),
    }
}

/// The server this session's folder is a copy of.
static MIRRORED: OnceLock<Spec> = OnceLock::new();
/// The copy, shared by its thread and the last sending when Po ends.
static COPY: OnceLock<Arc<std::sync::Mutex<po_remote::mirror::Mirror>>> = OnceLock::new();

/// Sends what changed in the copy now (Po is ending).
pub fn flush() {
    let (Some(copy), Ok(anchor)) = (COPY.get(), std::env::current_dir()) else { return };
    let mut mirror = copy.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(round) = mirror.send() {
        po_remote::mirror::log_round(&anchor, &round);
    }
}

pub fn mirrored() -> Option<&'static Spec> {
    MIRRORED.get()
}

/// Opens the server, fetches the copy into the anchor, then keeps sending what changes in it
/// (every 4 s) and fetching what changes there (every minute), on a thread of its own.
async fn start_copy(spec: &Spec, interactive: bool) -> Result<(), String> {
    use po_i18n::t;
    let anchor = std::env::current_dir().map_err(|e| e.to_string())?;
    let mut secret: Option<String> = None;
    let store = loop {
        let (attempt, given) = (spec.clone(), secret.clone());
        let opened = tokio::task::spawn_blocking(move || po_remote::mirror::open_store(&attempt, given.as_deref()))
            .await
            .map_err(|e| e.to_string())?;
        match opened {
            Ok(store) => break store,
            Err(ConnectError::NeedSecret { host, refused }) if interactive => {
                if refused {
                    po_remote::secrets::forget(&spec.secret_key());
                    println!("{}", t!("remote.password_refused", host = host));
                }
                let Some(given) = read_hidden(&t!("remote.password", host = host)) else {
                    return Err(t!("remote.no_password").to_owned());
                };
                let remember = ask_yes(t!("remote.remember"));
                po_remote::secrets::store(&spec.secret_key(), spec.user.as_deref().unwrap_or(""), &given, remember)?;
                secret = Some(given);
            }
            Err(err) => return Err(t!("remote.failed", error = err.to_string()).to_owned()),
        }
    };
    let root = spec.path.clone();
    let place = anchor.clone();
    let mirror = tokio::task::spawn_blocking(move || {
        let mut mirror = po_remote::mirror::Mirror::new(store, &root, &place);
        mirror.fetch().map(|round| (mirror, round))
    })
    .await
    .map_err(|e| e.to_string())?
    .map(|(mirror, round)| {
        po_remote::mirror::log_round(&anchor, &round);
        mirror
    })
    .map_err(|e| t!("remote.failed", error = e.to_string()).to_owned())?;
    let _ = MIRRORED.set(spec.clone());
    let mirror = Arc::new(std::sync::Mutex::new(mirror));
    let _ = COPY.set(mirror.clone());
    std::thread::Builder::new()
        .name("po-copy".into())
        .spawn(move || {
            let mut turns = 0u32;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(4));
                turns += 1;
                let mut mirror = mirror.lock().unwrap_or_else(|e| e.into_inner());
                if let Ok(round) = mirror.send() {
                    po_remote::mirror::log_round(&anchor, &round);
                }
                if turns.is_multiple_of(15)
                    && let Ok(round) = mirror.fetch()
                {
                    po_remote::mirror::log_round(&anchor, &round);
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// What the model is told of a folder copied from a server.
pub fn copy_environment(spec: &Spec, here: &Path) -> String {
    format!(
        "Environment:\n\
         - workspace: {here} - a copy of {uri} ({protocol}). What you write in it is sent to the server within a few \
         seconds; what changes on the server comes back within a minute. A file changed on both sides is not \
         overwritten: the server's version appears beside it as `<name>.server`.\n\
         - system: Windows (this PC); the server runs no commands: `bash` works on the copy, here.\n\
         - `bash` tool: {shell}\n\
         - commands already run at the root of the workspace: give the tools relative paths.",
        here = here.display(),
        uri = spec.uri(),
        protocol = spec.protocol.name().to_uppercase(),
        shell = po_tools::shell::detected_shell().description,
    )
}

/// What the model is told of the machine it works on.
pub fn environment(remote: &Remote) -> String {
    format!(
        "Environment:\n\
         - workspace: {label}:{root} - a folder of another machine, reached over SSH from the user's PC. Every tool works \
         there: `read`, `write`, `edit`, `list`, `glob` and `grep` act on that machine's files, `bash` runs there.\n\
         - system: {system}\n\
         - `bash` tool: {shell}\n\
         - commands already run at the root of the workspace: do not use `cd` to go there, and give the tools relative \
         paths (or absolute paths of that machine).{home}",
        label = remote.label,
        root = remote.root,
        system = remote.system,
        shell = remote.shell_description(),
        home = if remote.root == remote.home {
            "\n- warning: the workspace is the user's home folder there, not a project. Do not search the whole folder \
             recursively: target a subfolder."
        } else {
            ""
        },
    )
}

/// The project's own instructions there (`AGENTS.md`, `CLAUDE.md`, `PO.md` at its root).
pub async fn instructions(remote: &Remote) -> (String, Vec<PathBuf>) {
    let mut text = String::new();
    let mut files = Vec::new();
    for name in ["AGENTS.md", "CLAUDE.md", "PO.md"] {
        let path = format!("{}/{name}", remote.root.trim_end_matches('/'));
        let Ok(bytes) = remote.read(&path).await else { continue };
        let content = String::from_utf8_lossy(&bytes);
        let content = content.trim();
        if content.is_empty() || text.len() + content.len() > 40 * 1024 {
            continue;
        }
        text.push_str(&format!("\n\n## Instructions - {}:{path}\n{content}", remote.label));
        files.push(PathBuf::from(path));
    }
    (text, files)
}

/// `po remote …`: list the remote projects, forget one, or open a session on an address.
pub async fn command(argument: Option<&str>, identity: Option<&str>) -> Result<Option<PathBuf>, String> {
    use po_i18n::t;
    let argument = argument.unwrap_or("").trim();
    let (verb, rest) = argument.split_once(' ').map_or((argument, ""), |(v, r)| (v, r.trim()));
    match verb {
        "" | "list" | "liste" => {
            let all = all();
            if all.is_empty() {
                println!("{}", t!("remote.none"));
            }
            for (dir, spec) in all {
                println!("  {:<28} {}", spec.label(), spec.uri());
                println!("  {:<28} {}", "", dir.display());
            }
            println!("\n{}", t!("remote.usage"));
            Ok(None)
        }
        "forget" | "oublier" => {
            let Some((dir, spec)) = all().into_iter().find(|(_, s)| s.uri() == rest || s.label() == rest) else {
                return Err(t!("remote.unknown", name = rest).to_owned());
            };
            po_remote::secrets::forget(&spec.secret_key());
            po_remote::ssh::forget_host(&spec.host, spec.port());
            let _ = std::fs::remove_file(dir.join(MARKER));
            println!("{}", t!("remote.forgotten", name = spec.label()));
            Ok(None)
        }
        address => {
            let address = if rest.is_empty() { address.to_owned() } else { format!("{address} {rest}") };
            let mut spec = po_remote::parse(&address)?;
            if spec.protocol == po_remote::Protocol::Auto {
                spec.protocol = po_remote::Protocol::Ssh;
            }
            if spec.protocol == po_remote::Protocol::Smb {
                return Err(t!("remote.ssh_only", protocol = spec.protocol.name()).to_owned());
            }
            if let Some(key) = identity {
                spec.key = Some(key.to_owned());
            }
            Ok(Some(prepare(&spec)?))
        }
    }
}

// ---- From the phone, through the service ----

use po_wire::{PlaceInfo, RemoteProbeInfo, RemoteSpecInfo, RemoteState};

/// The spec the phone describes: its address read in Auto mode, the fields given overriding it.
pub fn spec_from(info: &RemoteSpecInfo) -> Result<Spec, String> {
    let mut spec = po_remote::parse(&info.address)?;
    if let Some(protocol) = po_remote::Protocol::from_name(&info.protocol).filter(|p| *p != po_remote::Protocol::Auto) {
        spec.protocol = protocol;
    }
    if spec.protocol == po_remote::Protocol::Auto {
        spec.protocol = po_remote::Protocol::Ssh;
    }
    let given = |v: &Option<String>| v.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
    if let Some(user) = given(&info.user) {
        spec.user = Some(user);
    }
    if info.port.is_some() {
        spec.port = info.port;
    }
    if let Some(path) = given(&info.path) {
        spec.path = path;
    }
    if let Some(key) = given(&info.key) {
        spec.key = Some(key);
    }
    if let Some(jump) = given(&info.jump) {
        spec.jump = Some(jump);
    }
    if let Some(identity) = given(&info.identity) {
        if po_remote::identities::get(&identity).is_none() {
            return Err(format!("no identity {identity}"));
        }
        spec.identity = Some(identity);
    }
    Ok(spec)
}

/// Reads an address and asks the machine what it offers.
pub async fn probe_info(address: &str) -> RemoteProbeInfo {
    let aliases = po_remote::ssh_config::aliases().into_iter().map(|(name, _)| name).collect();
    let spec = match po_remote::parse(address) {
        Ok(spec) => spec,
        Err(error) => return RemoteProbeInfo { error: Some(error), aliases, ..RemoteProbeInfo::default() },
    };
    let found = po_remote::probe::probe(&spec.host, spec.port).await;
    let mut protocols: Vec<String> = found.found.iter().map(|p| p.name().to_owned()).collect();
    if spec.protocol != po_remote::Protocol::Auto {
        protocols.retain(|p| p != spec.protocol.name());
        protocols.insert(0, spec.protocol.name().to_owned());
    }
    RemoteProbeInfo {
        host: spec.host.clone(),
        user: spec.user.clone(),
        port: spec.port,
        path: spec.path.clone(),
        alias: spec.alias.clone(),
        key: spec.key.clone(),
        jump: spec.jump.clone(),
        protocols,
        ssh: found.ssh,
        ftp: found.ftp,
        aliases,
        error: None,
    }
}

/// Connections the service keeps, by machine: browsing its folders does not log in each time.
static OPEN: std::sync::Mutex<Vec<(String, Arc<Remote>)>> = std::sync::Mutex::new(Vec::new());

fn connection_key(spec: &Spec) -> String {
    format!("{} {} {}", spec.secret_key(), spec.key.as_deref().unwrap_or(""), spec.jump.as_deref().unwrap_or(""))
}

fn kept(spec: &Spec) -> Option<Arc<Remote>> {
    let key = connection_key(spec);
    OPEN.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == key).map(|(_, r)| r.clone())
}

fn keep(spec: &Spec, remote: Arc<Remote>) {
    let key = connection_key(spec);
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    open.retain(|(k, _)| *k != key);
    open.push((key, remote));
}

/// Connects from the phone's request; what is missing (a key to accept, a password) is said in
/// the state, for the phone to ask and try again.
pub async fn connect_for_phone(
    info: &RemoteSpecInfo,
    secret: Option<String>,
    remember: bool,
    trust: Option<String>,
    add: bool,
    name: Option<String>,
) -> Result<RemoteState, String> {
    use po_i18n::t;
    let spec = spec_from(info)?;
    match spec.protocol {
        po_remote::Protocol::Smb => return Err(t!("remote.smb_as_share").to_owned()),
        _ if is_copied(&spec) => return connect_copy_for_phone(spec, secret, remember, trust, add, name).await,
        _ => {}
    }
    let access = Access { secret: secret.clone(), trust };
    let remote = match po_remote::open_project(&spec, access).await {
        Ok(remote) => remote,
        Err(ConnectError::UnknownKey { host, algorithm, fingerprint }) => {
            return Ok(RemoteState { status: "key".into(), host, algorithm, fingerprint, ..RemoteState::default() });
        }
        Err(ConnectError::ChangedKey { host, fingerprint }) => {
            return Ok(RemoteState { status: "changed".into(), host, fingerprint, ..RemoteState::default() });
        }
        Err(ConnectError::NeedSecret { host, refused }) => {
            if refused && secret.is_none() {
                po_remote::secrets::forget(&spec.secret_key());
            }
            return Ok(RemoteState { status: if refused { "refused" } else { "secret" }.into(), host, ..RemoteState::default() });
        }
        Err(ConnectError::Failed(why)) => return Err(why),
    };
    if let Some(secret) = &secret {
        // At least for this Windows session: the session opened next reads it there.
        po_remote::secrets::store(&spec.secret_key(), spec.user.as_deref().unwrap_or(""), secret, remember)?;
    }
    let mut state = RemoteState {
        status: "ok".into(),
        host: spec.label(),
        root: Some(remote.root.clone()),
        system: Some(remote.system.clone()),
        ..RemoteState::default()
    };
    keep(&spec, remote.clone());
    if add {
        let mut fixed = spec.clone();
        fixed.path = remote.root.clone();
        let anchor = prepare(&fixed)?;
        let name = name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| folder_of(&remote.root));
        let project = crate::projects::add(&anchor.display().to_string(), Some(&name), false, false)?;
        state.project = Some(project.path);
    }
    Ok(state)
}

/// FTP, FTPS, WebDAV from the phone: logged in once to check, added as a project to copy.
async fn connect_copy_for_phone(spec: Spec, secret: Option<String>, remember: bool, trust: Option<String>, add: bool, name: Option<String>) -> Result<RemoteState, String> {
    let (attempt, given) = (spec.clone(), secret.clone());
    let opened = tokio::task::spawn_blocking(move || po_remote::mirror::open_store_trusting(&attempt, given.as_deref(), trust)).await.map_err(|e| e.to_string())?;
    match opened {
        Ok(_) => {}
        Err(ConnectError::UnknownKey { host, algorithm, fingerprint }) => {
            return Ok(RemoteState { status: "key".into(), host, algorithm, fingerprint, ..RemoteState::default() });
        }
        Err(ConnectError::ChangedKey { host, fingerprint }) => {
            return Ok(RemoteState { status: "changed".into(), host, fingerprint, ..RemoteState::default() });
        }
        Err(ConnectError::NeedSecret { host, refused }) => {
            if refused && secret.is_none() {
                po_remote::secrets::forget(&spec.secret_key());
            }
            return Ok(RemoteState { status: if refused { "refused" } else { "secret" }.into(), host, ..RemoteState::default() });
        }
        Err(err) => return Err(err.to_string()),
    }
    if let Some(secret) = &secret {
        po_remote::secrets::store(&spec.secret_key(), spec.user.as_deref().unwrap_or(""), secret, remember)?;
    }
    let root = copy_root(&spec);
    let mut state = RemoteState {
        status: "ok".into(),
        host: spec.label(),
        root: Some(root.clone()),
        system: Some(format!("{} · {}", spec.protocol.name().to_uppercase(), spec.host)),
        ..RemoteState::default()
    };
    if add {
        let anchor = prepare(&spec)?;
        let name = name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| folder_of(&root));
        let project = crate::projects::add(&anchor.display().to_string(), Some(&name), false, false)?;
        state.project = Some(project.path);
    }
    Ok(state)
}

fn folder_of(path: &str) -> String {
    path.trim_end_matches('/').rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("/").to_owned()
}

/// The folders in `path` of the machine (its home without), `..` first to go up.
pub async fn browse_for_phone(info: &RemoteSpecInfo, path: Option<&str>) -> Result<Vec<PlaceInfo>, String> {
    let spec = spec_from(info)?;
    if is_copied(&spec) {
        let at = path.map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned).unwrap_or_else(|| copy_root(&spec));
        let names = tokio::task::spawn_blocking({
            let (spec, at) = (spec.clone(), at.clone());
            move || -> Result<Vec<String>, String> {
                let mut store = po_remote::mirror::open_store(&spec, None).map_err(|e| e.to_string())?;
                po_remote::mirror::folders(store.as_mut(), &at).map_err(|e| e.to_string())
            }
        })
        .await
        .map_err(|e| e.to_string())??;
        let here = if at.starts_with('~') { at.trim_end_matches('/').to_owned() } else { format!("/{}", at.trim_matches('/')) };
        return Ok(places_of(&here, names));
    }
    let remote = match kept(&spec) {
        Some(remote) => remote,
        None => {
            let remote = po_remote::open_project(&spec, Access::default()).await.map_err(|e| e.to_string())?;
            keep(&spec, remote.clone());
            remote
        }
    };
    let at = path.map(str::trim).filter(|p| !p.is_empty()).unwrap_or(&remote.root).to_owned();
    let (here, names) = po_remote::ssh::folders(remote.host.as_ref(), &at).await?;
    Ok(places_of(&here, names))
}

/// A folder's subfolders for the phone's picker, `..` first to go up.
fn places_of(here: &str, names: Vec<String>) -> Vec<PlaceInfo> {
    let mut places = Vec::new();
    if here != "/" {
        let parent = here.trim_end_matches('/').rsplit_once('/').map(|(p, _)| if p.is_empty() { "/" } else { p }).unwrap_or("/");
        places.push(PlaceInfo { name: "..".into(), path: parent.to_owned(), file: false });
    }
    let base = here.trim_end_matches('/');
    places.extend(names.into_iter().map(|name| PlaceInfo { path: format!("{base}/{name}"), name, file: false }));
    places
}

/// How a project on another machine is shown: `atlas:/home/alex/bots`.
pub fn shown(dir: &Path) -> Option<(String, String)> {
    let spec = spec_at(dir)?;
    let shown = if is_copied(&spec) { spec.uri() } else { format!("{}:{}", spec.label(), spec.path) };
    Some((shown, folder_of(&spec.path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_anchor_is_named_after_its_machine_and_folder_and_reads_back() {
        let spec = po_remote::ssh_config::without_config(|| po_remote::parse("alex@192.168.1.2:~/bots").unwrap());
        let name = anchor_name(&spec);
        assert!(name.starts_with("alex-192.168.1.2-bots-"), "{name}");
        let other = po_remote::ssh_config::without_config(|| po_remote::parse("alex@192.168.1.2:~/dashboard").unwrap());
        assert_ne!(anchor_name(&other), name);

        let anchors = tempfile::tempdir().unwrap();
        let dir = anchors.path().join(&name);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(MARKER), serde_json::to_string(&Marker { spec: spec.clone() }).unwrap()).unwrap();
        assert_eq!(anchor_spec(anchors.path(), &dir), Some(spec));
        assert_eq!(anchor_spec(anchors.path(), &anchors.path().join("nothing")), None);
        // A marker in a folder that is not one of Po's anchors: a cloned project's.
        assert_eq!(spec_at(&dir), None);
    }
}

#[cfg(test)]
mod protocols {
    //! Every protocol on real servers (`PO_TEST_SERVERS` = the test servers' data folder, their
    //! keys in `PO_TEST_KEYS`): connected as the phone does, a folder browsed, a copy fetched
    //! and a change sent back. `PO_TEST_PI`: also SSH on the Raspberry Pi with a key of the
    //! keychain.
    use super::*;
    use po_wire::RemoteSpecInfo;

    fn info(address: &str, protocol: &str, user: Option<&str>, key: Option<&str>) -> RemoteSpecInfo {
        RemoteSpecInfo {
            address: address.into(),
            protocol: protocol.into(),
            user: user.map(str::to_owned),
            port: None,
            path: None,
            key: key.map(str::to_owned),
            jump: None,
            identity: None,
        }
    }

    /// Connects as the phone does: a new machine's key accepted, the password given when asked.
    async fn connect(info: &RemoteSpecInfo, password: Option<&str>) -> RemoteState {
        let mut trust = None;
        let mut secret = None;
        for _ in 0..4 {
            let state = connect_for_phone(info, secret.clone(), false, trust.clone(), false, None).await.unwrap_or_else(|e| panic!("{}: {e}", info.address));
            eprintln!("  {} {} -> {}", info.protocol, info.address, state.status);
            match state.status.as_str() {
                "key" => trust = Some(state.fingerprint.clone()),
                "secret" | "refused" => {
                    secret = Some(password.unwrap_or_else(|| panic!("{}: a password asked", info.address)).to_owned());
                }
                _ => return state,
            }
        }
        panic!("{}: never connected", info.address)
    }

    /// Fetches `projet` into a folder, changes a file there, sends it, and reads it on the server.
    fn copy_round_trip(spec: &Spec, root: &str, served: &std::path::Path, secret: Option<&str>) {
        let local = tempfile::tempdir().unwrap();
        let store = po_remote::mirror::open_store(spec, secret).unwrap_or_else(|e| panic!("{}: {e}", spec.uri()));
        let mut mirror = po_remote::mirror::Mirror::new(store, root, local.path());
        mirror.fetch().unwrap();
        assert!(local.path().join("src").join("main.py").is_file(), "{}: the copy came", spec.uri());
        std::fs::write(local.path().join("NOTES.md"), "écrit depuis Po\n").unwrap();
        mirror.send().unwrap();
        let back = std::fs::read_to_string(served.join("projet").join("NOTES.md")).unwrap_or_default();
        assert_eq!(back, "écrit depuis Po\n", "{}: the change reached the server", spec.uri());
        let _ = std::fs::remove_file(served.join("projet").join("NOTES.md"));
    }

    async fn round_trip(spec: Spec, root: &'static str, served: std::path::PathBuf, secret: Option<&'static str>) {
        tokio::task::spawn_blocking(move || copy_round_trip(&spec, root, &served, secret)).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn every_protocol_on_real_servers() {
        let (Ok(data), Ok(keys)) = (std::env::var("PO_TEST_SERVERS"), std::env::var("PO_TEST_KEYS")) else { return };
        let data = std::path::PathBuf::from(data);
        let keychain = tempfile::tempdir().unwrap();
        // SAFETY: this test alone sets it.
        unsafe {
            std::env::set_var("PO_KEYCHAIN_DIR", keychain.path());
            std::env::set_var("PO_KNOWN_CERTS", keychain.path().join("known_certs"));
            std::env::set_var("PO_IDENTITIES", keychain.path().join("identities.json"));
        }
        let began = std::time::Instant::now();
        let lap = |what: &str| eprintln!("  [{:>5.1} s] {what}", began.elapsed().as_secs_f32());

        // SFTP alone, with an encrypted key of the keychain.
        let text = std::fs::read_to_string(std::path::Path::new(&keys).join("id_po_chiffree")).unwrap();
        assert_eq!(po_remote::keys::import("t", &text, None).unwrap_err(), po_remote::keys::ImportError::NeedPassphrase);
        let key = po_remote::keys::import("chiffrée", &text, Some("po-test-pass")).unwrap();
        let keyed = format!("{}{}", po_remote::keys::PREFIX, key.id);
        let sftp = info("po@127.0.0.1:2222", "sftp", None, Some(&keyed));
        let state = connect(&sftp, None).await;
        assert_eq!((state.status.as_str(), state.root.as_deref()), ("ok", Some("~")));
        let places = browse_for_phone(&sftp, None).await.unwrap();
        assert!(places.iter().any(|p| p.name == "projet"), "{places:?}");
        round_trip(spec_from(&sftp).unwrap(), "/projet", data.join("sftp"), None).await;
        lap("sftp, encrypted key");
        // An RSA key from a file of the PC, unencrypted.
        let rsa = po_remote::keys::import_file(&std::path::Path::new(&keys).join("id_po_rsa").display().to_string(), "", None).unwrap();
        assert_eq!(rsa.kind, "RSA");
        let state = connect(&info("po@127.0.0.1:2222", "sftp", None, Some(&format!("{}{}", po_remote::keys::PREFIX, rsa.id))), None).await;
        assert_eq!(state.status, "ok");
        // SFTP with a password, no key.
        let state = connect(&info("po@127.0.0.1:2222", "sftp", None, None), Some("po-pass")).await;
        assert_eq!(state.status, "ok");
        // SSH where there is no shell: said plainly.
        let shell = connect_for_phone(&info("po@127.0.0.1:2222", "ssh", None, Some(&keyed)), None, false, None, false, None).await;
        eprintln!("  ssh on an SFTP-only server: {shell:?}");
        assert!(shell.as_ref().is_err_and(|e| e.contains("choose SFTP")), "no shell there, said plainly");
        lap("sftp, rsa, password, ssh refused");

        // FTP, FTPS, WebDAV, with a password.
        let ftp = info("ftp://po@127.0.0.1:2121/projet", "ftp", None, None);
        assert_eq!(connect(&ftp, Some("po-pass")).await.status, "ok");
        assert!(browse_for_phone(&info("ftp://po@127.0.0.1:2121/", "ftp", None, None), None).await.unwrap().iter().any(|p| p.name == "projet"));
        round_trip(spec_from(&ftp).unwrap(), "/projet", data.join("ftp"), Some("po-pass")).await;
        lap("ftp");
        let ftps = info("ftps://po@127.0.0.1:2990/projet", "ftps", None, None);
        let first = connect_for_phone(&ftps, Some("po-pass".into()), false, None, false, None).await.unwrap();
        assert_eq!((first.status.as_str(), first.algorithm.as_str()), ("key", "TLS certificate"), "a self-signed certificate is shown to accept");
        assert_eq!(connect(&ftps, Some("po-pass")).await.status, "ok");
        round_trip(spec_from(&ftps).unwrap(), "/projet", data.join("ftps"), Some("po-pass")).await;
        lap("ftps");
        let dav = info("dav://po@127.0.0.1:8085/projet", "webdav", None, None);
        assert_eq!(connect(&dav, Some("po-pass")).await.status, "ok");
        round_trip(spec_from(&dav).unwrap(), "/projet", data.join("dav"), Some("po-pass")).await;
        lap("webdav");
        let davs = info("davs://po@127.0.0.1:8443/projet", "webdav", None, None);
        assert_eq!(connect(&davs, Some("po-pass")).await.status, "ok");
        round_trip(spec_from(&davs).unwrap(), "/projet", data.join("davs"), Some("po-pass")).await;
        lap("webdav https");

        // The Raspberry Pi over SSH with a key of the keychain only.
        if let Ok(pi_key) = std::env::var("PO_TEST_PI") {
            let bare = info("alex@192.168.1.2", "ssh", None, None);
            let without = connect_for_phone(&bare, None, false, None, false, None).await.unwrap();
            eprintln!("  pi without the key: {}", without.status);
            let mine = po_remote::keys::import_file(&pi_key, "pi", None).unwrap();
            let with = info("alex@192.168.1.2", "ssh", None, Some(&format!("{}{}", po_remote::keys::PREFIX, mine.id)));
            let state = connect(&with, None).await;
            assert_eq!(state.status, "ok");
            eprintln!("  pi: {:?} {:?}", state.root, state.system);
            po_remote::keys::remove(&mine.id).unwrap();
            lap("pi");
        }
        // Identities: the user and the key, or the user and the password, from an identity only.
        let keyed_identity = po_remote::identities::save(None, "test sftp", "po", Some(&key.id), None).unwrap();
        let mut by_identity = info("127.0.0.1:2222", "sftp", None, None);
        by_identity.identity = Some(keyed_identity.id.clone());
        assert_eq!(connect(&by_identity, None).await.status, "ok");
        let passworded = po_remote::identities::save(None, "test ftp", "po", None, Some("po-pass")).unwrap();
        po_remote::secrets::forget(&spec_from(&ftp).unwrap().secret_key());
        let mut ftp_identity = info("ftp://127.0.0.1:2121/projet", "ftp", None, None);
        ftp_identity.identity = Some(passworded.id.clone());
        assert_eq!(connect(&ftp_identity, None).await.status, "ok", "the identity's password, never typed");
        // The project keeps the identity, not its secrets: a copy opens from it alone.
        round_trip(spec_from(&ftp_identity).unwrap(), "/projet", data.join("ftp"), None).await;
        po_remote::identities::remove(&keyed_identity.id).unwrap();
        po_remote::identities::remove(&passworded.id).unwrap();
        lap("identities");
        // SMB: a share of the network, used as a folder of this PC (read only here).
        if let Ok(share) = std::env::var("PO_TEST_SHARE") {
            crate::projects::connect_share(&share, None, None, false).unwrap_or_else(|e| panic!("{share}: {e}"));
            let inside = crate::projects::browse_with(Some(&share), false).unwrap();
            eprintln!("  smb {share}: {} folders", inside.len());
            assert!(crate::projects::connect_share(r"\\no-such-server-po\x", None, None, false).is_err());
            lap("smb");
        }
        for k in po_remote::keys::list() {
            po_remote::keys::remove(&k.id).unwrap();
        }
        po_remote::ssh::forget_host("127.0.0.1", 2222);
        for s in [&ftp, &ftps, &dav, &davs, &info("po@127.0.0.1:2222", "sftp", None, None)] {
            po_remote::secrets::forget(&spec_from(s).unwrap().secret_key());
        }
    }
}
