//! SSH from the PC: one connection kept for the session (through a jump host if one is named),
//! each command on a channel of its own. The machine's key is checked against the user's
//! `~/.ssh/known_hosts` and Po's own list; a new machine is accepted only by its fingerprint, a
//! changed key always refused.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use po_tools::remote::{ExecOutput, Remote, RemoteHost, quote};
use russh::ChannelMsg;
use russh::client::{self, Handle};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};

use crate::address::Spec;

/// Why a connection did not open, for the user to act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    /// A machine never met: its key, to compare and accept.
    UnknownKey { host: String, algorithm: String, fingerprint: String },
    /// Not the key known for that machine: refused, whatever the user says.
    ChangedKey { host: String, fingerprint: String },
    /// No key fits, and no password is known or the one given was refused.
    NeedSecret { host: String, refused: bool },
    Failed(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::UnknownKey { host, fingerprint, .. } => write!(f, "{host}: unknown machine, key {fingerprint}"),
            ConnectError::ChangedKey { host, fingerprint } => {
                write!(f, "{host}: the machine's key changed ({fingerprint}) - refused; if that is expected, remove its old key from known_hosts")
            }
            ConnectError::NeedSecret { host, refused: true } => write!(f, "{host}: password refused"),
            ConnectError::NeedSecret { host, refused: false } => write!(f, "{host}: a password is needed"),
            ConnectError::Failed(why) => f.write_str(why),
        }
    }
}

/// What may open the connection beyond the keys of `~/.ssh`.
#[derive(Debug, Clone, Default)]
pub struct Access {
    /// A password, or the passphrase of the key.
    pub secret: Option<String>,
    /// The fingerprint (`SHA256:…`) of a new machine's key the user accepted.
    pub trust: Option<String>,
}

/// Po's own list of accepted machines (the user's `~/.ssh/known_hosts` is read, never written).
pub fn known_hosts_file() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("po").join("known_hosts"))
}

fn known_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Some(home) = dirs::home_dir() {
        files.push(home.join(".ssh").join("known_hosts"));
    }
    files.extend(known_hosts_file());
    files.into_iter().filter(|f| f.exists()).collect()
}

/// Forgets what Po accepted for `host` (its key will be asked again).
pub fn forget_host(host: &str, port: u16) {
    let Some(file) = known_hosts_file() else { return };
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    let name = if port == 22 { host.to_owned() } else { format!("[{host}]:{port}") };
    let kept: Vec<&str> = text.lines().filter(|l| l.split_whitespace().next() != Some(name.as_str())).collect();
    let _ = std::fs::write(&file, kept.join("\n") + "\n");
}

struct Client {
    host: String,
    port: u16,
    trust: Option<String>,
    verdict: Arc<Mutex<Option<ConnectError>>>,
}

impl Client {
    fn judge(&self, verdict: ConnectError) {
        *self.verdict.lock().unwrap_or_else(|e| e.into_inner()) = Some(verdict);
    }
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, server: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = server else {
            self.judge(ConnectError::Failed(format!("{}: host certificates are not supported", self.host)));
            return Ok(false);
        };
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        for file in known_files() {
            match russh::keys::check_known_hosts_path(&self.host, self.port, key, &file) {
                Ok(true) => return Ok(true),
                Err(russh::keys::Error::KeyChanged { .. }) => {
                    self.judge(ConnectError::ChangedKey { host: self.host.clone(), fingerprint });
                    return Ok(false);
                }
                _ => {}
            }
        }
        if self.trust.as_deref() == Some(fingerprint.as_str()) {
            if let Some(file) = known_hosts_file() {
                let _ = russh::keys::known_hosts::learn_known_hosts_path(&self.host, self.port, key, file);
            }
            return Ok(true);
        }
        self.judge(ConnectError::UnknownKey { host: self.host.clone(), algorithm: key.algorithm().to_string(), fingerprint });
        Ok(false)
    }
}

type Session = Handle<Client>;

/// An open connection, and the one it goes through.
struct Link {
    session: Arc<Session>,
    _through: Option<Arc<Session>>,
}

fn config() -> Arc<client::Config> {
    Arc::new(client::Config {
        inactivity_timeout: None,
        keepalive_interval: Some(Duration::from_secs(20)),
        keepalive_max: 3,
        nodelay: true,
        ..client::Config::default()
    })
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);

/// The private keys tried, in order: the one named, then the usual ones of `~/.ssh`.
fn key_files(spec: &Spec) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = spec.key.iter().filter(|k| !k.starts_with(crate::keys::PREFIX)).map(|k| PathBuf::from(crate::ssh_config::expand_home(k))).collect();
    if let Some(ssh) = dirs::home_dir().map(|h| h.join(".ssh")) {
        for name in ["id_ed25519", "id_ecdsa", "id_rsa"] {
            let file = ssh.join(name);
            if !files.contains(&file) {
                files.push(file);
            }
        }
    }
    files.into_iter().filter(|f| f.is_file()).collect()
}

fn local_user() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "root".into())
}

fn open<'a>(spec: &'a Spec, access: &'a Access) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Link, ConnectError>> + Send + 'a>> {
    Box::pin(async move {
        // The identity's user and key, as they are now.
        let mut resolved = spec.clone();
        crate::identities::apply(&mut resolved);
        let spec = &resolved;
        let verdict = Arc::new(Mutex::new(None));
        let client = Client { host: spec.host.clone(), port: spec.port(), trust: access.trust.clone(), verdict: verdict.clone() };
        let failed = |why: String| verdict.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or(ConnectError::Failed(why));
        let (mut session, through) = match &spec.jump {
            Some(jump) => {
                let mut hop = crate::address::parse(jump).map_err(|e| ConnectError::Failed(format!("jump host: {e}")))?;
                hop.protocol = crate::address::Protocol::Ssh;
                // The key named for the machine opens the one in between too, unless its own is named.
                if hop.key.is_none() {
                    hop.key.clone_from(&spec.key);
                }
                // The jump host's own password, if Po keeps one; the key accepted fits either.
                let hop_access = Access { secret: crate::secrets::load(&hop.secret_key()), trust: access.trust.clone() };
                let hop_link = open(&hop, &hop_access).await?;
                let channel = hop_link
                    .session
                    .channel_open_direct_tcpip(spec.host.clone(), u32::from(spec.port()), "127.0.0.1", 0)
                    .await
                    .map_err(|e| ConnectError::Failed(format!("{} cannot reach {}: {e}", hop.label(), spec.host)))?;
                let session = tokio::time::timeout(CONNECT_TIMEOUT, client::connect_stream(config(), channel.into_stream(), client))
                    .await
                    .map_err(|_| ConnectError::Failed(format!("{}: no answer", spec.host)))?
                    .map_err(|e| failed(format!("{}: {e}", spec.host)))?;
                (session, Some(hop_link.session))
            }
            None => {
                let session = tokio::time::timeout(CONNECT_TIMEOUT, client::connect(config(), (spec.host.as_str(), spec.port()), client))
                    .await
                    .map_err(|_| ConnectError::Failed(format!("{}:{}: no answer", spec.host, spec.port())))?
                    .map_err(|e| failed(format!("{}:{}: {e}", spec.host, spec.port())))?;
                (session, None)
            }
        };
        authenticate(&mut session, spec, access).await?;
        Ok(Link { session: Arc::new(session), _through: through })
    })
}

async fn authenticate(session: &mut Session, spec: &Spec, access: &Access) -> Result<(), ConnectError> {
    let user = spec.user.clone().unwrap_or_else(local_user);
    let hash = session.best_supported_rsa_hash().await.ok().flatten().flatten();
    // A key of Po's keychain, named for this connection, first.
    if let Some(id) = spec.key.as_deref().and_then(|k| k.strip_prefix(crate::keys::PREFIX)) {
        let key = crate::keys::load(id).map_err(ConnectError::Failed)?;
        let attempt = session.authenticate_publickey(user.clone(), PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await;
        if attempt.is_ok_and(|r| r.success()) {
            return Ok(());
        }
    }
    for file in key_files(spec) {
        let key = match russh::keys::load_secret_key(&file, None) {
            Ok(key) => key,
            // A key with a passphrase: the secret given may be it.
            Err(_) => match access.secret.as_deref().map(|s| russh::keys::load_secret_key(&file, Some(s))) {
                Some(Ok(key)) => key,
                _ => continue,
            },
        };
        let attempt = session.authenticate_publickey(user.clone(), PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await;
        if attempt.is_ok_and(|r| r.success()) {
            return Ok(());
        }
    }
    let secret = access.secret.clone().or_else(|| crate::identities::password_for(spec));
    let Some(secret) = secret else {
        return Err(ConnectError::NeedSecret { host: spec.label(), refused: false });
    };
    match session.authenticate_password(user, secret).await {
        Ok(result) if result.success() => Ok(()),
        Ok(_) => Err(ConnectError::NeedSecret { host: spec.label(), refused: true }),
        Err(e) => Err(ConnectError::Failed(format!("{}: {e}", spec.label()))),
    }
}

/// Files over SFTP (a server without a shell): the copy's store. Its connection runs on a
/// runtime of its own, the copy being made from threads that wait.
pub struct SftpStore {
    runtime: Option<tokio::runtime::Runtime>,
    sftp: russh_sftp::client::SftpSession,
    _link: Link,
    /// The home folder, for `~` and relative paths.
    home: String,
}

impl SftpStore {
    pub fn connect(spec: &Spec, access: Access) -> Result<Self, ConnectError> {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().map_err(|e| ConnectError::Failed(e.to_string()))?;
        let (link, sftp, home) = runtime.block_on(async {
            let link = open(spec, &access).await?;
            let channel = link.session.channel_open_session().await.map_err(|e| ConnectError::Failed(e.to_string()))?;
            channel.request_subsystem(true, "sftp").await.map_err(|e| ConnectError::Failed(format!("{}: no SFTP there ({e})", spec.label())))?;
            let sftp = russh_sftp::client::SftpSession::new(channel.into_stream()).await.map_err(|e| ConnectError::Failed(format!("{}: SFTP: {e}", spec.label())))?;
            let home = sftp.canonicalize(".").await.map(|h| h.to_string()).unwrap_or_else(|_| "/".into());
            Ok::<_, ConnectError>((link, sftp, home))
        })?;
        Ok(Self { runtime: Some(runtime), sftp, _link: link, home })
    }

    fn wait<T>(&self, work: impl std::future::Future<Output = T>) -> T {
        self.runtime.as_ref().expect("alive until dropped").block_on(work)
    }

    fn path(&self, path: &str) -> String {
        match path {
            "" | "~" => self.home.clone(),
            p if p.starts_with("~/") => format!("{}/{}", self.home.trim_end_matches('/'), &p[2..]),
            p if !p.starts_with('/') => format!("{}/{p}", self.home.trim_end_matches('/')),
            p => p.to_owned(),
        }
    }
}

impl crate::mirror::Store for SftpStore {
    fn list(&mut self, dir: &str) -> std::io::Result<Vec<crate::mirror::Entry>> {
        let dir = self.path(dir);
        let entries = self.wait(self.sftp.read_dir(dir)).map_err(std::io::Error::other)?;
        Ok(entries
            .filter_map(|e| {
                let name = e.file_name().to_string();
                if name == "." || name == ".." {
                    return None;
                }
                let meta = e.metadata();
                let size = meta.size.unwrap_or(0);
                Some(crate::mirror::Entry { dir: meta.is_dir(), size, stamp: format!("{size}:{}", meta.mtime.unwrap_or(0)), name })
            })
            .collect())
    }

    fn get(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
        let path = self.path(path);
        self.wait(self.sftp.read(path)).map_err(std::io::Error::other)
    }

    fn put(&mut self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
        let path = self.path(path);
        let parent = path.rsplit_once('/').map(|(p, _)| p.to_owned()).unwrap_or_default();
        let mut made = String::new();
        for part in parent.split('/').filter(|p| !p.is_empty()) {
            made.push('/');
            made.push_str(part);
            let _ = self.wait(self.sftp.create_dir(made.clone()));
        }
        self.wait(self.sftp.write(path, bytes)).map_err(std::io::Error::other)
    }
}

impl Drop for SftpStore {
    /// Its runtime stops without waiting: the store may be dropped where nothing may wait.
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// A machine reached over SSH, the connection opened again when it dropped.
pub struct SshHost {
    spec: Spec,
    access: Access,
    link: tokio::sync::Mutex<Option<Link>>,
}

impl SshHost {
    pub async fn connect(spec: Spec, access: Access) -> Result<Self, ConnectError> {
        let link = open(&spec, &access).await?;
        Ok(Self { spec, access, link: tokio::sync::Mutex::new(Some(link)) })
    }

    async fn session(&self, fresh: bool) -> std::io::Result<Arc<Session>> {
        let mut link = self.link.lock().await;
        if fresh || link.as_ref().is_none_or(|l| l.session.is_closed()) {
            *link = None;
            let opened = open(&self.spec, &self.access).await.map_err(|e| std::io::Error::other(e.to_string()))?;
            *link = Some(opened);
        }
        Ok(link.as_ref().map(|l| l.session.clone()).expect("just opened"))
    }
}

/// Kills what a command started when it was given up (time limit, turn interrupted).
struct Reaper {
    session: Arc<Session>,
    pid: Option<u32>,
    done: bool,
}

impl Drop for Reaper {
    fn drop(&mut self) {
        if let (false, Some(pid)) = (self.done, self.pid)
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let session = self.session.clone();
            runtime.spawn(async move { kill(&session, pid).await });
        }
    }
}

/// Stops a process and all it started (frozen first, so none starts another meanwhile).
async fn kill(session: &Session, pid: u32) {
    let script = format!(
        "k(){{ kill -STOP \"$1\" 2>/dev/null; for c in $(pgrep -P \"$1\" 2>/dev/null || ps -o pid= --ppid \"$1\" 2>/dev/null); do k \"$c\"; done; kill -KILL \"$1\" 2>/dev/null; }}; k {pid}"
    );
    let Ok(mut channel) = session.channel_open_session().await else { return };
    if channel.exec(true, format!("/bin/sh -c {}", quote(&script))).await.is_err() {
        return;
    }
    let _ = tokio::time::timeout(Duration::from_secs(5), async { while channel.wait().await.is_some() {} }).await;
}

/// The longest whole-character start of `pending`, taken out of it.
fn whole_chars(pending: &mut Vec<u8>) -> String {
    let end = match std::str::from_utf8(pending) {
        Ok(_) => pending.len(),
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        Err(_) => pending.len(),
    };
    let text = String::from_utf8_lossy(&pending[..end]).into_owned();
    pending.drain(..end);
    text
}

#[async_trait]
impl RemoteHost for SshHost {
    async fn exec(
        &self,
        script: &str,
        stdin: Option<Vec<u8>>,
        timeout: Duration,
        live: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    ) -> std::io::Result<ExecOutput> {
        let mut session = self.session(false).await?;
        let mut channel = match session.channel_open_session().await {
            Ok(channel) => channel,
            // Dropped since (the machine restarted, the network changed): once more, afresh.
            Err(_) => {
                session = self.session(true).await?;
                session.channel_open_session().await.map_err(std::io::Error::other)?
            }
        };
        // The pid first, on the error stream: to stop the command and what it starts if needed.
        let wrapped = format!("/bin/sh -c {}", quote(&format!("echo $$ >&2; exec /bin/sh -c {}", quote(script))));
        channel.exec(true, wrapped).await.map_err(std::io::Error::other)?;
        if let Some(bytes) = stdin {
            channel.data(&bytes[..]).await.map_err(std::io::Error::other)?;
        }
        channel.eof().await.map_err(std::io::Error::other)?;

        let mut reaper = Reaper { session: session.clone(), pid: None, done: false };
        let mut out = ExecOutput::default();
        let (mut head, mut live_out, mut live_err) = (Vec::new(), Vec::new(), Vec::new());
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let message = match tokio::time::timeout_at(deadline, channel.wait()).await {
                Ok(Some(message)) => message,
                Ok(None) => break,
                Err(_) => {
                    out.timed_out = true;
                    if let Some(pid) = reaper.pid {
                        kill(&session, pid).await;
                    }
                    break;
                }
            };
            match message {
                ChannelMsg::Data { data } => {
                    out.stdout.extend_from_slice(&data);
                    if let Some(live) = &live {
                        live_out.extend_from_slice(&data);
                        let text = whole_chars(&mut live_out);
                        if !text.is_empty() {
                            let _ = live.send(text);
                        }
                    }
                }
                ChannelMsg::ExtendedData { data, .. } => {
                    let mut data: &[u8] = &data;
                    if reaper.pid.is_none() {
                        head.extend_from_slice(data);
                        let Some(end) = head.iter().position(|b| *b == b'\n') else { continue };
                        reaper.pid = std::str::from_utf8(&head[..end]).ok().and_then(|p| p.trim().parse().ok()).or(Some(0));
                        head.drain(..=end);
                        data = &head;
                    }
                    out.stderr.extend_from_slice(data);
                    if let Some(live) = &live {
                        live_err.extend_from_slice(data);
                        let text = whole_chars(&mut live_err);
                        if !text.is_empty() {
                            let _ = live.send(text);
                        }
                    }
                    if reaper.pid.is_some() {
                        head.clear();
                    }
                }
                ChannelMsg::ExitStatus { exit_status } => out.status = Some(exit_status),
                // The command itself refused: no shell for this account.
                ChannelMsg::Failure => {
                    reaper.done = true;
                    return Err(std::io::Error::other(NO_SHELL));
                }
                _ => {}
            }
        }
        reaper.done = true;
        Ok(out)
    }
}

/// What the probe of a connected machine found.
struct Found {
    system: String,
    home: String,
    root: Option<String>,
    shell: String,
    rg: bool,
}

const PROBE: &str = r#"uname -sm 2>/dev/null || echo unknown
. /etc/os-release 2>/dev/null; echo "${PRETTY_NAME:-}"
printf '%s\n' "$HOME"
p=$1; case "$p" in "~") p=$HOME;; "~/"*) p="$HOME/${p#??}";; "") p=$HOME;; esac
(cd -- "$p" 2>/dev/null && pwd -P) || echo "?"
command -v bash >/dev/null 2>&1 && echo bash || echo sh
command -v rg >/dev/null 2>&1 && echo rg || echo no"#;

const NO_SHELL: &str = "this machine gives no shell (an account for files only?): choose SFTP, Po then works on a copy of the folder";

async fn probe(host: &dyn RemoteHost, path: &str) -> Result<Found, String> {
    let script = format!("set -- {}\n{PROBE}", quote(path));
    let out = host.exec(&script, None, Duration::from_secs(20), None).await.map_err(|e| e.to_string())?;
    if out.timed_out && out.stdout.is_empty() {
        return Err(NO_SHELL.into());
    }
    let text = out.stdout_text();
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() < 6 {
        let said = out.stderr_text();
        // Nothing at all: the account gives no shell (SFTP only, a hosting's).
        if text.trim().is_empty() && said.trim().is_empty() {
            return Err(NO_SHELL.into());
        }
        return Err(format!("the machine did not answer as a POSIX system: {said}"));
    }
    let system = match lines[1].trim() {
        "" => lines[0].trim().to_owned(),
        pretty => format!("{} ({pretty})", lines[0].trim()),
    };
    Ok(Found {
        system,
        home: lines[2].trim().to_owned(),
        root: Some(lines[3].trim()).filter(|r| *r != "?").map(str::to_owned),
        shell: lines[4].trim().to_owned(),
        rg: lines[5].trim() == "rg",
    })
}

/// Opens a remote project: connected, its folder found there (`~` worked out, links resolved).
pub async fn open_project(spec: &Spec, access: Access) -> Result<Arc<Remote>, ConnectError> {
    let host = SshHost::connect(spec.clone(), access).await?;
    let found = probe(&host, &spec.path).await.map_err(ConnectError::Failed)?;
    let Some(root) = found.root else {
        return Err(ConnectError::Failed(format!("{}: no folder {}", spec.label(), if spec.path.is_empty() { "~" } else { &spec.path })));
    };
    Ok(Arc::new(Remote {
        host: Arc::new(host),
        root,
        home: found.home,
        label: spec.label(),
        uri: spec.uri(),
        system: found.system,
        shell: found.shell,
        rg: found.rg,
    }))
}

/// The folders in `path` there (`~` for the home): its full path, and the names of its
/// folders, hidden ones last.
pub async fn folders(host: &dyn RemoteHost, path: &str) -> Result<(String, Vec<String>), String> {
    let script = format!(
        "p={}; case \"$p\" in \"~\") p=$HOME;; \"~/\"*) p=\"$HOME/${{p#??}}\";; \"\") p=$HOME;; esac\n\
         cd -- \"$p\" || exit 2; pwd -P; for f in */ .[!.]*/; do [ -d \"$f\" ] && printf '%s\\n' \"${{f%/}}\"; done; exit 0",
        quote(path)
    );
    let out = host.exec(&script, None, Duration::from_secs(20), None).await.map_err(|e| e.to_string())?;
    if !out.success() {
        return Err(format!("{path}: {}", out.stderr_text()));
    }
    let text = out.stdout_text();
    let mut lines = text.lines();
    let here = lines.next().unwrap_or("/").to_owned();
    let mut names: Vec<String> = lines.map(str::to_owned).collect();
    names.sort_by_key(|n| (n.starts_with('.'), n.to_lowercase()));
    Ok((here, names))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_characters_leave_for_the_screens() {
        let mut pending = "é".as_bytes()[..1].to_vec();
        assert_eq!(whole_chars(&mut pending), "");
        pending.extend_from_slice(&"é".as_bytes()[1..]);
        pending.extend_from_slice(b"ok");
        assert_eq!(whole_chars(&mut pending), "éok");
        assert!(pending.is_empty());
    }

    /// Against the real machine named in `PO_TEST_SSH` (`user@host:path`), with the key in
    /// `PO_TEST_SSH_KEY`: read-only checks.
    #[tokio::test]
    #[ignore]
    async fn a_real_machine_is_reached_and_worked_on() {
        let (Ok(address), Ok(key)) = (std::env::var("PO_TEST_SSH"), std::env::var("PO_TEST_SSH_KEY")) else { return };
        let mut spec = crate::address::parse(&address).unwrap();
        spec.key = Some(key);
        let remote = open_project(&spec, Access::default()).await.unwrap();
        assert!(remote.root.starts_with('/'), "{}", remote.root);
        let files = remote.list(&remote.root).await.unwrap();
        assert!(!files.is_empty());
        let started = std::time::Instant::now();
        let out = remote.host.exec("sleep 30", None, Duration::from_secs(1), None).await.unwrap();
        assert!(out.timed_out && started.elapsed() < Duration::from_secs(10));
        let left = remote.host.exec("pgrep -f 'slee[p] 30' || true", None, Duration::from_secs(10), None).await.unwrap();
        assert_eq!(left.stdout_text().trim(), "", "the command stopped at the limit is killed there");
        let (here, names) = folders(remote.host.as_ref(), "~").await.unwrap();
        assert!(here.starts_with('/') && !names.is_empty());
    }
}

#[cfg(test)]
mod through {
    use super::*;

    /// Through a machine in between (`PO_TEST_SSH_JUMP`, `user@host`): here the same machine,
    /// reached again from itself on 127.0.0.1.
    #[tokio::test]
    #[ignore]
    async fn a_machine_is_reached_through_another() {
        let (Ok(jump), Ok(key)) = (std::env::var("PO_TEST_SSH_JUMP"), std::env::var("PO_TEST_SSH_KEY")) else { return };
        let user = jump.split('@').next().unwrap().to_owned();
        let spec = Spec {
            protocol: crate::address::Protocol::Ssh,
            user: Some(user),
            host: "127.0.0.1".into(),
            path: "~".into(),
            key: Some(key),
            jump: Some(jump),
            ..Spec::default()
        };
        let access = Access::default();
        let remote = match open_project(&spec, access.clone()).await {
            Err(ConnectError::UnknownKey { fingerprint, .. }) => {
                open_project(&spec, Access { trust: Some(fingerprint), ..access }).await.unwrap()
            }
            other => other.unwrap(),
        };
        let out = remote.host.exec("echo $SSH_CONNECTION", None, Duration::from_secs(10), None).await.unwrap();
        assert!(out.stdout_text().starts_with("127.0.0.1"), "{}", out.stdout_text());
    }
}
