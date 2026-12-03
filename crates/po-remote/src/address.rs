//! What the user types to name a remote folder, read in Auto mode: a URI (`ssh://`, `sftp://`,
//! `ftp://`, `ftps://`, `smb://`, `dav://`, `davs://`, `https://`), a share (`\\server\share`),
//! `user@host:path` as `scp` writes it, `user@host`, or a `~/.ssh/config` alias.

use serde::{Deserialize, Serialize};

/// How a remote folder is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    /// Found by Po: SSH when the machine answers on its port, else what it answers.
    #[default]
    Auto,
    /// SSH: files and commands there.
    Ssh,
    /// SFTP alone: files only, over SSH - for the servers that give no shell (hostings,
    /// chrooted accounts). The session works on a copy, as with FTP.
    Sftp,
    Ftp,
    Ftps,
    /// A Windows share, used as a folder of this PC.
    Smb,
    /// WebDAV (Nextcloud, a NAS…).
    Webdav,
}

impl Protocol {
    pub fn name(self) -> &'static str {
        match self {
            Protocol::Auto => "auto",
            Protocol::Ssh => "ssh",
            Protocol::Sftp => "sftp",
            Protocol::Ftp => "ftp",
            Protocol::Ftps => "ftps",
            Protocol::Smb => "smb",
            Protocol::Webdav => "webdav",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "auto" | "" => Protocol::Auto,
            "ssh" => Protocol::Ssh,
            "sftp" | "scp" => Protocol::Sftp,
            "ftp" => Protocol::Ftp,
            "ftps" => Protocol::Ftps,
            "smb" | "cifs" => Protocol::Smb,
            "webdav" | "dav" | "davs" | "http" | "https" => Protocol::Webdav,
            _ => return None,
        })
    }

    pub fn default_port(self) -> u16 {
        match self {
            Protocol::Auto | Protocol::Ssh | Protocol::Sftp => 22,
            Protocol::Ftp => 21,
            Protocol::Ftps => 21,
            Protocol::Smb => 445,
            Protocol::Webdav => 443,
        }
    }
}

/// A remote folder, without any secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Spec {
    pub protocol: Protocol,
    #[serde(default)]
    pub user: Option<String>,
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    /// The folder there (`~/x`, `/srv/app`; empty: the home folder).
    #[serde(default)]
    pub path: String,
    /// A private key file on this PC (SSH).
    #[serde(default)]
    pub key: Option<String>,
    /// A machine to go through first (`user@host[:port]`): an SSH tunnel.
    #[serde(default)]
    pub jump: Option<String>,
    /// The `~/.ssh/config` alias it came from.
    #[serde(default)]
    pub alias: Option<String>,
    /// HTTP rather than HTTPS (WebDAV), FTPS with TLS from the start.
    #[serde(default)]
    pub plain: bool,
    /// An identity of Po (its id): its user, key and password, read at each connection.
    #[serde(default)]
    pub identity: Option<String>,
}

impl Spec {
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(self.protocol.default_port())
    }

    /// `ssh://user@host:port/path`: how the project is named and found again. No secret in it.
    pub fn uri(&self) -> String {
        let scheme = match (self.protocol, self.plain) {
            (Protocol::Webdav, true) => "dav",
            (Protocol::Webdav, false) => "davs",
            (Protocol::Auto, _) => "ssh",
            (p, _) => p.name(),
        };
        let user = self.user.as_deref().map(|u| format!("{u}@")).unwrap_or_default();
        let port = match self.port {
            Some(p) if p != self.protocol.default_port() => format!(":{p}"),
            _ => String::new(),
        };
        let path = if self.path.is_empty() || self.path.starts_with('/') { self.path.clone() } else { format!("/{}", self.path) };
        format!("{scheme}://{user}{}{port}{path}", self.host)
    }

    /// `user@host`, as the user knows it.
    pub fn label(&self) -> String {
        if let Some(alias) = &self.alias {
            return alias.clone();
        }
        match &self.user {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        }
    }

    /// The key a secret of this machine is kept under (Credential Manager).
    pub fn secret_key(&self) -> String {
        format!("po:{}://{}@{}:{}", self.protocol.name(), self.user.as_deref().unwrap_or(""), self.host, self.port())
    }
}

/// Reads an address. `Err` says what could not be understood.
pub fn parse(address: &str) -> Result<Spec, String> {
    let address = address.trim();
    if address.is_empty() {
        return Err("empty address".into());
    }
    // A Windows share: `\\server\share\dir` or `//server/share/dir`.
    if let Some(rest) = address.strip_prefix(r"\\").or_else(|| address.strip_prefix("//")) {
        let mut parts = rest.split(['\\', '/']).filter(|p| !p.is_empty());
        let host = parts.next().ok_or("no server in the share")?.to_owned();
        let path: Vec<&str> = parts.collect();
        return Ok(Spec { protocol: Protocol::Smb, host, path: format!("/{}", path.join("/")), ..Spec::default() });
    }
    if let Some((scheme, rest)) = address.split_once("://") {
        let protocol = Protocol::from_name(scheme).ok_or_else(|| format!("unknown protocol: {scheme}"))?;
        let plain = matches!(scheme.to_ascii_lowercase().as_str(), "dav" | "http");
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let (user, hostport) = match authority.rsplit_once('@') {
            Some((user, hostport)) => (Some(user.to_owned()), hostport),
            None => (None, authority),
        };
        let (host, port) = split_port(hostport)?;
        if host.is_empty() {
            return Err("no machine in the address".into());
        }
        // `ssh://h/~/x` names a folder of the home.
        let path = path.strip_prefix("/~").map(|p| format!("~{p}")).unwrap_or_else(|| path.to_owned());
        return Ok(Spec { protocol, user, host, port, path, plain, ..Spec::default() });
    }
    // `user@host:path`, `host:path`, `user@host`, `host`, or an alias.
    let (user, rest) = match address.split_once('@') {
        Some((user, rest)) => (Some(user.to_owned()), rest),
        None => (None, address),
    };
    let (hostport, path) = match rest.split_once(':') {
        // `host:22` alone is a port, `host:path` a folder.
        Some((host, after)) if after.chars().all(|c| c.is_ascii_digit()) && !after.is_empty() => (format!("{host}:{after}"), String::new()),
        Some((host, after)) => (host.to_owned(), after.to_owned()),
        None => (rest.to_owned(), String::new()),
    };
    let (host, port) = split_port(&hostport)?;
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err(format!("not an address: {address}"));
    }
    let mut spec = Spec { protocol: Protocol::Auto, user, host, port, path, ..Spec::default() };
    crate::ssh_config::apply(&mut spec);
    Ok(spec)
}

fn split_port(hostport: &str) -> Result<(String, Option<u16>), String> {
    // `[::1]:22`
    if let Some(rest) = hostport.strip_prefix('[') {
        let (host, after) = rest.split_once(']').ok_or("unclosed [ in the address")?;
        let port = after.strip_prefix(':').map(|p| p.parse::<u16>().map_err(|_| format!("bad port: {p}"))).transpose()?;
        return Ok((host.to_owned(), port));
    }
    match hostport.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => {
            Ok((host.to_owned(), Some(port.parse::<u16>().map_err(|_| format!("bad port: {port}"))?)))
        }
        _ => Ok((hostport.to_owned(), None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(address: &str) -> Spec {
        crate::ssh_config::without_config(|| parse(address).unwrap())
    }

    #[test]
    fn every_way_of_writing_an_address_is_understood() {
        let pi = read("alex@192.168.1.2:~/bots");
        assert_eq!((pi.protocol, pi.user.as_deref(), pi.host.as_str(), pi.port, pi.path.as_str()), (Protocol::Auto, Some("alex"), "192.168.1.2", None, "~/bots"));
        assert_eq!(pi.uri(), "ssh://alex@192.168.1.2/~/bots");
        assert_eq!(read(&pi.uri()).path, "~/bots", "a URI reads back as it was");

        let ssh = read("ssh://u@h:2222/srv/app");
        assert_eq!((ssh.protocol, ssh.port(), ssh.path.as_str()), (Protocol::Ssh, 2222, "/srv/app"));
        assert_eq!(ssh.uri(), "ssh://u@h:2222/srv/app");
        assert_eq!(read("sftp://h/p").protocol, Protocol::Sftp);
        assert_eq!(read("ftp://u@h/www").protocol, Protocol::Ftp);
        assert_eq!(read("ftps://h:990/").port(), 990);
        let dav = read("https://cloud.example/remote.php/dav/files/u/");
        assert_eq!((dav.protocol, dav.plain, dav.path.as_str()), (Protocol::Webdav, false, "/remote.php/dav/files/u/"));
        assert!(read("dav://nas/p").plain);

        let share = read(r"\\nas\share\proj");
        assert_eq!((share.protocol, share.host.as_str(), share.path.as_str()), (Protocol::Smb, "nas", "/share/proj"));
        assert_eq!(read("//nas/share").path, "/share");

        let bare = read("pi.local");
        assert_eq!((bare.protocol, bare.host.as_str(), bare.path.as_str()), (Protocol::Auto, "pi.local", ""));
        assert_eq!(read("pi.local:2200").port, Some(2200));
        assert!(parse("ftpx://h").is_err());
        assert!(parse("").is_err());
    }
}
