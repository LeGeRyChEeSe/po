//! Folders reached by FTP, FTPS or WebDAV: no commands run there, so the session works on a
//! copy kept in its anchor. The copy is fetched when the session opens; then every few seconds
//! what changed in it is sent back. A file changed on the server meanwhile is never overwritten:
//! the server's version is put beside it (`name.server`) and the conflict noted.
//!
//! Everything here is blocking: the copy runs on a thread of its own.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::address::{Protocol, Spec};

/// A file or folder of the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    /// What changes when the file does (date, ETag): compared, never read.
    pub stamp: String,
}

/// A server the copy talks to. Paths are absolute, with `/`.
pub trait Store: Send {
    fn list(&mut self, dir: &str) -> std::io::Result<Vec<Entry>>;
    fn get(&mut self, path: &str) -> std::io::Result<Vec<u8>>;
    /// Writes a file, its folders made.
    fn put(&mut self, path: &str, bytes: &[u8]) -> std::io::Result<()>;
}

fn other(e: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(e.to_string())
}

fn parent_and_name(path: &str) -> (&str, &str) {
    match path.trim_end_matches('/').rsplit_once('/') {
        Some(("", name)) => ("/", name),
        Some((parent, name)) => (parent, name),
        None => ("/", path),
    }
}

// ---- FTP and FTPS ----

enum Ftp {
    Plain(suppaftp::FtpStream),
    Tls(Box<suppaftp::RustlsFtpStream>),
}

macro_rules! ftp {
    ($s:expr, $f:ident $(, $a:expr)*) => {
        match $s {
            Ftp::Plain(s) => s.$f($($a),*),
            Ftp::Tls(s) => s.$f($($a),*),
        }
    };
}

pub struct FtpStore {
    ftp: Ftp,
}

impl FtpStore {
    /// Logs in; `secret` the password (none: anonymous); `trust` a certificate the user accepted.
    pub fn connect(spec: &Spec, secret: Option<&str>, trust: Option<String>) -> Result<Self, crate::ConnectError> {
        use crate::ConnectError;
        let address = (spec.host.as_str(), spec.port());
        let failed = |e: suppaftp::FtpError| ConnectError::Failed(format!("{}: {e}", spec.label()));
        let mut ftp = if spec.protocol == Protocol::Ftps {
            let (config, seen) = crate::certs::config(&spec.host, spec.port(), trust);
            let connector = suppaftp::RustlsConnector::from(std::sync::Arc::new(config));
            // Explicit TLS (AUTH TLS) only: the implicit kind (port 990) is deprecated.
            let stream = suppaftp::RustlsFtpStream::connect(address).map_err(failed)?;
            match stream.into_secure(connector, &spec.host) {
                Ok(secure) => Ftp::Tls(Box::new(secure)),
                Err(e) => return Err(crate::certs::verdict(&spec.label(), &seen).unwrap_or_else(|| failed(e))),
            }
        } else {
            Ftp::Plain(suppaftp::FtpStream::connect(address).map_err(failed)?)
        };
        let user = spec.user.clone().unwrap_or_else(|| "anonymous".into());
        let password = secret.map(str::to_owned).or_else(|| crate::identities::password_for(spec));
        let anonymous = password.is_none();
        let pass = password.unwrap_or_else(|| "po@".into());
        if let Err(e) = ftp!(&mut ftp, login, user.as_str(), pass.as_str()) {
            return Err(match e {
                suppaftp::FtpError::UnexpectedResponse(_) => ConnectError::NeedSecret { host: spec.label(), refused: !anonymous },
                other => failed(other),
            });
        }
        // Binary: files as they are (in ASCII mode, line ends would be changed on the way).
        // A server that answers a refused login late (it waits, against guessing) is seen here:
        // 530 is "not logged in".
        ftp!(&mut ftp, transfer_type, suppaftp::types::FileType::Binary).map_err(|e| {
            if e.to_string().contains("530") { ConnectError::NeedSecret { host: spec.label(), refused: !anonymous } } else { failed(e) }
        })?;
        Ok(Self { ftp })
    }
}


impl Store for FtpStore {
    fn list(&mut self, dir: &str) -> std::io::Result<Vec<Entry>> {
        let lines = ftp!(&mut self.ftp, list, Some(dir)).map_err(other)?;
        let mut entries = Vec::new();
        for line in lines {
            let Ok(file) = suppaftp::list::File::try_from(line.as_str()) else { continue };
            let name = file.name().to_owned();
            if name == "." || name == ".." {
                continue;
            }
            let stamp = file.modified().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            entries.push(Entry { dir: file.is_directory(), size: file.size() as u64, stamp: format!("{}:{stamp}", file.size()), name });
        }
        Ok(entries)
    }

    fn get(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
        ftp!(&mut self.ftp, retr_as_buffer, path).map(|c| c.into_inner()).map_err(other)
    }

    fn put(&mut self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
        let (parent, _) = parent_and_name(path);
        let mut made = String::new();
        for part in parent.split('/').filter(|p| !p.is_empty()) {
            made.push('/');
            made.push_str(part);
            let _ = ftp!(&mut self.ftp, mkdir, made.as_str());
        }
        let mut reader = std::io::Cursor::new(bytes);
        ftp!(&mut self.ftp, put_file, path, &mut reader).map(|_| ()).map_err(other)
    }
}

// ---- WebDAV ----

pub struct DavStore {
    http: reqwest::blocking::Client,
    /// `https://host:port`, no path.
    base: String,
    user: Option<String>,
    password: Option<String>,
}

impl DavStore {
    pub fn connect(spec: &Spec, secret: Option<&str>, trust: Option<String>) -> Result<Self, crate::ConnectError> {
        let scheme = if spec.plain { "http" } else { "https" };
        let port = match (spec.port, spec.plain) {
            (Some(p), _) => format!(":{p}"),
            (None, true) => String::new(),
            (None, false) => String::new(),
        };
        let mut builder = reqwest::blocking::Client::builder().timeout(Duration::from_secs(60));
        let mut seen = None;
        if !spec.plain {
            let (config, slot) = crate::certs::config(&spec.host, spec.port.unwrap_or(443), trust);
            builder = builder.use_preconfigured_tls(config);
            seen = Some(slot);
        }
        let http = builder.build().map_err(|e| crate::ConnectError::Failed(e.to_string()))?;
        let password = secret.map(str::to_owned).or_else(|| crate::identities::password_for(spec));
        let store = Self { http, base: format!("{scheme}://{}{port}", spec.host), user: spec.user.clone(), password };
        // Tried once: a refusal says a password is needed.
        let root = if spec.path.is_empty() { "/".to_owned() } else { spec.path.clone() };
        match store.propfind(&root, "0") {
            Ok(_) => Ok(store),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                Err(crate::ConnectError::NeedSecret { host: spec.label(), refused: store.password.is_some() })
            }
            Err(e) => Err(seen
                .as_ref()
                .and_then(|s| crate::certs::verdict(&spec.label(), s))
                .unwrap_or_else(|| crate::ConnectError::Failed(format!("{}: {e}", spec.label())))),
        }
    }

    fn url(&self, path: &str) -> String {
        let encoded: Vec<String> = path.split('/').map(percent).collect();
        format!("{}{}", self.base, encoded.join("/"))
    }

    fn request(&self, method: &str, path: &str) -> reqwest::blocking::RequestBuilder {
        let method = reqwest::Method::from_bytes(method.as_bytes()).expect("method");
        let request = self.http.request(method, self.url(path));
        match &self.user {
            Some(user) => request.basic_auth(user, self.password.as_deref()),
            None => request,
        }
    }

    fn check(response: reqwest::blocking::Response) -> std::io::Result<reqwest::blocking::Response> {
        match response.status().as_u16() {
            401 | 403 => Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, response.status().to_string())),
            404 => Err(std::io::Error::new(std::io::ErrorKind::NotFound, "not found")),
            s if s >= 400 => Err(other(response.status())),
            _ => Ok(response),
        }
    }

    fn propfind(&self, path: &str, depth: &str) -> std::io::Result<String> {
        let body = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getlastmodified/><d:getetag/></d:prop></d:propfind>"#;
        let response = self.request("PROPFIND", path).header("Depth", depth).header("Content-Type", "application/xml").body(body).send().map_err(other)?;
        Self::check(response)?.text().map_err(other)
    }
}

/// `%XX` for what a URL path segment cannot hold as is.
fn percent(segment: &str) -> String {
    segment
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn unpercent(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&text[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The text of the first `<prefix:tag>…</prefix:tag>` in `block`, whatever the prefix.
fn tag<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    let mut at = 0;
    while let Some(start) = block[at..].find('<').map(|i| at + i) {
        let end = block[start..].find('>').map(|i| start + i)?;
        let open = &block[start + 1..end];
        let local = open.split_whitespace().next().unwrap_or("").rsplit(':').next().unwrap_or("");
        if local == name && !open.starts_with('/') {
            if open.ends_with('/') {
                return Some("");
            }
            let close = block[end..].find("</").map(|i| end + i)?;
            return Some(&block[end + 1..close]);
        }
        at = end + 1;
    }
    None
}

/// The `<response>` blocks of a PROPFIND answer.
fn responses(xml: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("response>") {
        let after = &rest[start + 9..];
        let Some(end) = after.find("response>") else { break };
        out.push(&after[..end]);
        rest = &after[end + 9..];
    }
    out
}

impl Store for DavStore {
    fn list(&mut self, dir: &str) -> std::io::Result<Vec<Entry>> {
        let dir_path = format!("{}/", dir.trim_end_matches('/'));
        let xml = self.propfind(&dir_path, "1")?;
        let mut entries = Vec::new();
        for block in responses(&xml) {
            let Some(href) = tag(block, "href") else { continue };
            let href = unpercent(href.trim());
            // The href may be a full URL or a path.
            let path = href.split_once("://").map_or(href.as_str(), |(_, rest)| rest.find('/').map_or("/", |i| &rest[i..])).to_owned();
            if path.trim_end_matches('/') == dir_path.trim_end_matches('/') {
                continue;
            }
            let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_owned();
            if name.is_empty() {
                continue;
            }
            let dir = tag(block, "resourcetype").is_some_and(|t| t.contains("collection"));
            let size = tag(block, "getcontentlength").and_then(|s| s.trim().parse().ok()).unwrap_or(0);
            let stamp = tag(block, "getetag").or_else(|| tag(block, "getlastmodified")).unwrap_or("").trim().to_owned();
            entries.push(Entry { name, dir, size, stamp: format!("{size}:{stamp}") });
        }
        Ok(entries)
    }

    fn get(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
        let response = self.request("GET", path).send().map_err(other)?;
        Ok(Self::check(response)?.bytes().map_err(other)?.to_vec())
    }

    fn put(&mut self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
        let (parent, _) = parent_and_name(path);
        let mut made = String::new();
        for part in parent.split('/').filter(|p| !p.is_empty()) {
            made.push('/');
            made.push_str(part);
            let _ = self.request("MKCOL", &format!("{made}/")).send();
        }
        let response = self.request("PUT", path).body(bytes.to_vec()).send().map_err(other)?;
        Self::check(response).map(|_| ())
    }
}

/// Opens the store of a spec.
pub fn open_store(spec: &Spec, secret: Option<&str>) -> Result<Box<dyn Store>, crate::ConnectError> {
    open_store_trusting(spec, secret, None)
}

/// [`open_store`], a new SFTP machine's key accepted (its fingerprint).
pub fn open_store_trusting(spec: &Spec, secret: Option<&str>, trust: Option<String>) -> Result<Box<dyn Store>, crate::ConnectError> {
    let mut resolved = spec.clone();
    crate::identities::apply(&mut resolved);
    let spec = &resolved;
    match spec.protocol {
        Protocol::Ftp | Protocol::Ftps => Ok(Box::new(FtpStore::connect(spec, secret, trust)?)),
        Protocol::Webdav => Ok(Box::new(DavStore::connect(spec, secret, trust)?)),
        Protocol::Sftp => {
            let access = crate::ssh::Access { secret: secret.map(str::to_owned), trust };
            Ok(Box::new(crate::ssh::SftpStore::connect(spec, access)?))
        }
        other => Err(crate::ConnectError::Failed(format!("{}: no copy for this protocol", other.name()))),
    }
}

// ---- The copy ----

/// Folders never copied: the same as the searches skip.
const SKIP: &[&str] = &[".git", "node_modules", "target", "dist", "build", ".venv", "venv", "__pycache__", ".next", ".cache", "vendor"];
/// A copy stops there: beyond, the session is told the copy is partial.
const MAX_FILES: usize = 5000;
const MAX_BYTES: u64 = 300 * 1024 * 1024;
/// Files of the anchor that are Po's, never sent.
const OWN: &[&str] = &[".po-remote.json", ".po-mirror.json", ".po-mirror.log"];

/// Whether a name a server gives is one plain name, fit for a file here. A hostile server could
/// answer `..\..\Startup\x.bat`: joined as it is, it would be written out of the copy.
fn plain_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return false;
    }
    if !cfg!(windows) {
        return true;
    }
    // Windows reads more into a name: separators, drives and streams, devices, and it drops the
    // dots and spaces at the end.
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"].iter().any(|d| stem.strip_prefix(d).is_some_and(|n| n.chars().count() == 1));
    let forbidden = |c: char| matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control();
    !device && !name.ends_with(['.', ' ']) && !name.contains(forbidden)
}

/// Po's own file of an anchor, whatever the case (Windows does not tell them apart).
fn is_own(relative: &str) -> bool {
    OWN.iter().any(|own| relative.eq_ignore_ascii_case(own))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Known {
    /// The server's stamp when last fetched or sent.
    stamp: String,
    /// The copy's length and time then.
    len: u64,
    modified: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Manifest {
    files: BTreeMap<String, Known>,
}

/// What a round of the copy did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Round {
    pub fetched: usize,
    pub sent: Vec<String>,
    /// Changed on both sides: the server's version is beside the copy's (`name.server`).
    pub conflicts: Vec<String>,
    /// The copy stopped at its limits.
    pub partial: bool,
}

pub struct Mirror {
    store: Box<dyn Store>,
    /// The folder on the server.
    root: String,
    /// The copy.
    local: PathBuf,
    manifest: Manifest,
}

fn modified(meta: &std::fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

impl Mirror {
    pub fn new(store: Box<dyn Store>, root: &str, local: &Path) -> Self {
        let manifest = std::fs::read_to_string(local.join(".po-mirror.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let root = if root.is_empty() { "/".to_owned() } else { format!("/{}", root.trim_matches('/')) };
        Self { store, root, local: local.to_path_buf(), manifest }
    }

    fn remote_path(&self, relative: &str) -> String {
        format!("{}/{relative}", self.root.trim_end_matches('/'))
    }

    fn save(&self) {
        if let Ok(text) = serde_json::to_string_pretty(&self.manifest) {
            let _ = std::fs::write(self.local.join(".po-mirror.json"), text);
        }
    }

    /// Whether `path` is in the copy for real: a link in the copy may lead out of it.
    fn holds(&self, path: &Path) -> bool {
        let Ok(root) = self.local.canonicalize() else { return false };
        let there = path.ancestors().find(|p| p.symlink_metadata().is_ok());
        there.and_then(|p| p.canonicalize().ok()).is_some_and(|real| real.starts_with(&root))
    }

    /// The server's files under the root, relative to it.
    fn remote_files(&mut self) -> std::io::Result<(Vec<(String, Entry)>, bool)> {
        let mut found = Vec::new();
        let mut pending = vec![String::new()];
        let mut bytes = 0u64;
        while let Some(dir) = pending.pop() {
            let at = if dir.is_empty() { self.root.clone() } else { self.remote_path(&dir) };
            for entry in self.store.list(&at)? {
                if !plain_name(&entry.name) {
                    continue;
                }
                let relative = if dir.is_empty() { entry.name.clone() } else { format!("{dir}/{}", entry.name) };
                if entry.dir {
                    if !SKIP.contains(&entry.name.as_str()) {
                        pending.push(relative);
                    }
                    continue;
                }
                if is_own(&relative) {
                    continue;
                }
                bytes += entry.size;
                found.push((relative, entry));
                if found.len() >= MAX_FILES || bytes >= MAX_BYTES {
                    return Ok((found, true));
                }
            }
        }
        Ok((found, false))
    }

    /// Fetches what changed on the server since last time; the copy's own changes are kept (and
    /// sent by [`Mirror::send`]).
    pub fn fetch(&mut self) -> std::io::Result<Round> {
        let (files, partial) = self.remote_files()?;
        let mut round = Round { partial, ..Round::default() };
        for (relative, entry) in files {
            let known = self.manifest.files.get(&relative).cloned();
            if known.as_ref().is_some_and(|k| k.stamp == entry.stamp) {
                continue;
            }
            let local = self.local.join(&relative);
            if !self.holds(&local) {
                continue;
            }
            let changed_here = match (&known, std::fs::metadata(&local)) {
                (Some(k), Ok(meta)) => meta.len() != k.len || modified(&meta) != k.modified,
                (None, Ok(_)) => true,
                (_, Err(_)) => false,
            };
            let bytes = self.store.get(&self.remote_path(&relative))?;
            if changed_here {
                let beside = PathBuf::from(format!("{}.server", local.display()));
                std::fs::write(&beside, &bytes)?;
                round.conflicts.push(relative);
                continue;
            }
            if let Some(parent) = local.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&local, &bytes)?;
            let meta = std::fs::metadata(&local)?;
            self.manifest.files.insert(relative, Known { stamp: entry.stamp, len: meta.len(), modified: modified(&meta) });
            round.fetched += 1;
        }
        self.save();
        Ok(round)
    }

    /// The copy's files, relative, with their metadata.
    fn local_files(&self) -> Vec<(String, std::fs::Metadata)> {
        let mut found = Vec::new();
        let mut pending = vec![self.local.clone()];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                let Ok(meta) = entry.metadata() else { continue };
                if meta.is_dir() {
                    if !SKIP.contains(&name.as_str()) {
                        pending.push(path);
                    }
                    continue;
                }
                let relative = path.strip_prefix(&self.local).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                if is_own(&relative) || relative.ends_with(".server") {
                    continue;
                }
                found.push((relative, meta));
            }
        }
        found
    }

    /// Sends what changed in the copy. A file changed on the server too is not overwritten: its
    /// version is put beside it.
    pub fn send(&mut self) -> std::io::Result<Round> {
        let mut round = Round::default();
        let changed: Vec<(String, u64, u64)> = self
            .local_files()
            .into_iter()
            .filter(|(relative, meta)| self.manifest.files.get(relative).is_none_or(|k| k.len != meta.len() || k.modified != modified(meta)))
            .map(|(relative, meta)| (relative, meta.len(), modified(&meta)))
            .collect();
        if changed.is_empty() {
            return Ok(round);
        }
        // The server as it is now, folder by folder, to see what changed there.
        let mut listed: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
        for (relative, len, time) in changed {
            let remote = self.remote_path(&relative);
            let (parent, name) = parent_and_name(&remote);
            if !listed.contains_key(parent) {
                let entries = self.store.list(parent).unwrap_or_default();
                listed.insert(parent.to_owned(), entries);
            }
            let there = listed[parent].iter().find(|e| e.name == name).map(|e| e.stamp.clone());
            let known = self.manifest.files.get(&relative).map(|k| k.stamp.clone());
            if there.is_some() && there != known {
                // Changed (or made) on the server since it was fetched: kept there, shown here.
                if self.holds(&self.local.join(&relative))
                    && let Ok(bytes) = self.store.get(&remote) {
                    let _ = std::fs::write(self.local.join(format!("{relative}.server")), bytes);
                }
                round.conflicts.push(relative);
                continue;
            }
            let mut bytes = Vec::new();
            std::fs::File::open(self.local.join(&relative))?.read_to_end(&mut bytes)?;
            self.store.put(&remote, &bytes)?;
            // Its new stamp, as the server gives it.
            let stamp = self.store.list(parent).ok().and_then(|e| e.into_iter().find(|e| e.name == name)).map(|e| e.stamp).unwrap_or_default();
            listed.remove(parent);
            self.manifest.files.insert(relative.clone(), Known { stamp, len, modified: time });
            round.sent.push(relative);
        }
        self.save();
        Ok(round)
    }
}

/// Notes a round in the anchor's log (what was sent, the conflicts), for the user to look at.
pub fn log_round(local: &Path, round: &Round) {
    if round.sent.is_empty() && round.conflicts.is_empty() {
        return;
    }
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(local.join(".po-mirror.log")) else { return };
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    for sent in &round.sent {
        let _ = writeln!(file, "{now} sent {sent}");
    }
    for conflict in &round.conflicts {
        let _ = writeln!(file, "{now} conflict {conflict} (the server's version is {conflict}.server)");
    }
}

/// The folders of `path` on a server (its root without).
pub fn folders(store: &mut dyn Store, path: &str) -> std::io::Result<Vec<String>> {
    let mut names: Vec<String> = store.list(if path.is_empty() { "/" } else { path })?.into_iter().filter(|e| e.dir).map(|e| e.name).collect();
    names.sort_by_key(|n| (n.starts_with('.'), n.to_lowercase()));
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server in memory.
    #[derive(Default)]
    struct Memory {
        files: BTreeMap<String, (Vec<u8>, u32)>,
    }

    impl Store for std::sync::Arc<std::sync::Mutex<Memory>> {
        fn list(&mut self, dir: &str) -> std::io::Result<Vec<Entry>> {
            let memory = self.lock().unwrap();
            let prefix = format!("{}/", dir.trim_end_matches('/'));
            let mut seen = std::collections::BTreeSet::new();
            let mut out = Vec::new();
            for (path, (bytes, version)) in &memory.files {
                let Some(rest) = path.strip_prefix(&prefix) else { continue };
                match rest.split_once('/') {
                    Some((folder, _)) => {
                        if seen.insert(folder.to_owned()) {
                            out.push(Entry { name: folder.to_owned(), dir: true, size: 0, stamp: String::new() });
                        }
                    }
                    None => out.push(Entry { name: rest.to_owned(), dir: false, size: bytes.len() as u64, stamp: format!("v{version}") }),
                }
            }
            Ok(out)
        }
        fn get(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
            self.lock().unwrap().files.get(path).map(|f| f.0.clone()).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, path.to_owned()))
        }
        fn put(&mut self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
            let mut memory = self.lock().unwrap();
            let version = memory.files.get(path).map_or(1, |f| f.1 + 1);
            memory.files.insert(path.to_owned(), (bytes.to_vec(), version));
            Ok(())
        }
    }

    #[test]
    fn the_copy_is_fetched_sent_back_and_never_overwrites_the_server() {
        let server = std::sync::Arc::new(std::sync::Mutex::new(Memory::default()));
        let mut seed = server.clone();
        seed.put("/www/index.html", b"<h1>v1</h1>").unwrap();
        seed.put("/www/css/site.css", b"body{}").unwrap();
        seed.put("/www/node_modules/x.js", b"skip").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut mirror = Mirror::new(Box::new(server.clone()), "www", dir.path());

        let round = mirror.fetch().unwrap();
        assert_eq!(round.fetched, 2);
        assert_eq!(std::fs::read_to_string(dir.path().join("css/site.css")).unwrap(), "body{}");
        assert!(!dir.path().join("node_modules").exists());
        assert_eq!(mirror.send().unwrap(), Round::default(), "nothing changed, nothing sent");

        // A change of the copy goes back; a new file too.
        std::thread::sleep(Duration::from_millis(1100));
        std::fs::write(dir.path().join("index.html"), "<h1>v2</h1>").unwrap();
        std::fs::write(dir.path().join("new.txt"), "new").unwrap();
        let mut sent = mirror.send().unwrap().sent;
        sent.sort();
        assert_eq!(sent, vec!["index.html", "new.txt"]);
        assert_eq!(server.lock().unwrap().files["/www/index.html"].0, b"<h1>v2</h1>");

        // Changed on both sides: the server keeps its version, shown beside the copy's.
        seed.put("/www/index.html", b"<h1>server</h1>").unwrap();
        std::thread::sleep(Duration::from_millis(1100));
        std::fs::write(dir.path().join("index.html"), "<h1>mine</h1>").unwrap();
        let round = mirror.send().unwrap();
        assert_eq!(round.conflicts, vec!["index.html"]);
        assert_eq!(server.lock().unwrap().files["/www/index.html"].0, b"<h1>server</h1>");
        assert_eq!(std::fs::read_to_string(dir.path().join("index.html.server")).unwrap(), "<h1>server</h1>");

        // Changed on the server only: fetched again.
        seed.put("/www/css/site.css", b"body{color:red}").unwrap();
        assert_eq!(mirror.fetch().unwrap().fetched, 1);
        assert_eq!(std::fs::read_to_string(dir.path().join("css/site.css")).unwrap(), "body{color:red}");
    }

    /// A hostile server names files that lead out of the copy.
    struct Hostile;

    impl Store for Hostile {
        fn list(&mut self, dir: &str) -> std::io::Result<Vec<Entry>> {
            let entry = |name: &str, dir| Entry { name: name.into(), dir, size: 1, stamp: "v1".into() };
            Ok(if dir == "/www" {
                vec![entry("../out.txt", false), entry("..", true), entry("", true), entry(".PO-MIRROR.json", false), entry("ok.txt", false)]
            } else {
                vec![entry("deep.txt", false)]
            })
        }
        fn get(&mut self, _: &str) -> std::io::Result<Vec<u8>> {
            Ok(b"x".to_vec())
        }
        fn put(&mut self, _: &str, _: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_server_never_writes_out_of_the_copy() {
        let base = tempfile::tempdir().unwrap();
        let copy = base.path().join("copy");
        std::fs::create_dir(&copy).unwrap();
        let round = Mirror::new(Box::new(Hostile), "www", &copy).fetch().unwrap();
        assert_eq!(round.fetched, 1);
        assert!(copy.join("ok.txt").exists());
        assert_eq!(std::fs::read_dir(base.path()).unwrap().count(), 1, "nothing beside the copy");
        #[cfg(windows)]
        for name in [r"..\x.bat", r"a\b", "C:x", "x:stream", "NUL", "com1.txt", ".. ", "x."] {
            assert!(!plain_name(name), "{name}");
        }
        assert!(plain_name("index.html") && plain_name("été 2.txt") && plain_name(".htaccess"));
    }

    #[test]
    fn a_webdav_answer_is_read_whatever_its_prefixes() {
        let xml = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:"><D:response><D:href>/dav/site/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response><D:response><D:href>/dav/site/a%20b.txt</D:href><D:propstat><D:prop><D:resourcetype/><D:getcontentlength>12</D:getcontentlength><D:getetag>"e1"</D:getetag></D:prop></D:propstat></D:response><D:response><D:href>http://h/dav/site/img/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response></D:multistatus>"#;
        let blocks = responses(xml);
        assert_eq!(blocks.len(), 3);
        assert_eq!(unpercent(tag(blocks[1], "href").unwrap()), "/dav/site/a b.txt");
        assert_eq!(tag(blocks[1], "getcontentlength"), Some("12"));
        assert!(tag(blocks[2], "resourcetype").unwrap().contains("collection"));
        assert_eq!(percent("a b"), "a%20b");
    }
}

#[cfg(test)]
mod servers {
    use super::*;

    /// Against real servers named in `PO_TEST_FTP` (`ftp://user@host:port/dir`, password in
    /// `PO_TEST_FTP_SECRET`) and `PO_TEST_DAV` (`dav://host:port/dir`): fetch, change, send back.
    fn round_trip(address: &str, secret: Option<&str>) {
        let spec = crate::address::parse(address).unwrap();
        let store = open_store(&spec, secret).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut mirror = Mirror::new(store, &spec.path, dir.path());
        let fetched = mirror.fetch().unwrap();
        assert!(fetched.fetched >= 1, "{fetched:?}");
        std::thread::sleep(Duration::from_millis(1100));
        std::fs::write(dir.path().join("po-test.txt"), "sent by po").unwrap();
        assert_eq!(mirror.send().unwrap().sent, vec!["po-test.txt"]);
        let mut again = open_store(&spec, secret).unwrap();
        let path = format!("{}/po-test.txt", spec.path.trim_end_matches('/'));
        assert_eq!(again.get(&path).unwrap(), b"sent by po");
    }

    #[test]
    #[ignore]
    fn a_real_ftp_server_is_copied_both_ways() {
        if let Ok(address) = std::env::var("PO_TEST_FTP") {
            round_trip(&address, std::env::var("PO_TEST_FTP_SECRET").ok().as_deref());
        }
    }

    #[test]
    #[ignore]
    fn a_real_webdav_server_is_copied_both_ways() {
        if let Ok(address) = std::env::var("PO_TEST_DAV") {
            round_trip(&address, None);
        }
    }
}

#[cfg(test)]
mod ftp_probe {
    /// `PO_TEST_FTP=1` (the test servers running): logins one after the other.
    #[test]
    #[ignore]
    fn logins_in_a_row() {
        if std::env::var("PO_TEST_FTP").is_err() {
            return;
        }
        let spec = crate::address::parse("ftp://po@127.0.0.1:2121/projet").unwrap();
        for (i, secret) in [Some("nope"), Some("po-pass"), Some("po-pass"), None, Some("po-pass")].into_iter().enumerate() {
            let t = std::time::Instant::now();
            let r = super::FtpStore::connect(&spec, secret, None).map(|_| ());
            eprintln!("  {i} {secret:?} -> {r:?} in {:.1} s", t.elapsed().as_secs_f32());
        }
    }
}
