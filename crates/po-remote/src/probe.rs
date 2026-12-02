//! Auto mode: what a machine answers on the usual ports, read from its first words only (an SSH
//! or FTP banner, an HTTP header). Nothing is ever logged into while probing, so that no
//! intrusion guard (fail2ban) takes Po for an attacker.

use std::time::Duration;

use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::address::Protocol;

const WAIT: Duration = Duration::from_millis(1500);

/// What the machine offers, the likeliest first.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Probe {
    /// Protocols found, in the order Po would use them.
    pub found: Vec<Protocol>,
    /// The SSH server's banner (`SSH-2.0-dropbear_2022.83`).
    pub ssh: Option<String>,
    /// The FTP server's greeting.
    pub ftp: Option<String>,
    /// The ports that answered.
    pub open: Vec<u16>,
}

async fn first_line(host: &str, port: u16, send: Option<&[u8]>) -> Option<String> {
    let mut stream = tokio::time::timeout(WAIT, tokio::net::TcpStream::connect((host, port))).await.ok()?.ok()?;
    if let Some(bytes) = send {
        stream.write_all(bytes).await.ok()?;
    }
    let mut buffer = vec![0u8; 2048];
    let n = tokio::time::timeout(WAIT, stream.read(&mut buffer)).await.ok().and_then(Result::ok).unwrap_or(0);
    Some(String::from_utf8_lossy(&buffer[..n]).into_owned())
}

/// Probes `host`: SSH (22, or `ssh_port`), FTP (21), FTPS (990), SMB (445), WebDAV (443, 80).
pub async fn probe(host: &str, ssh_port: Option<u16>) -> Probe {
    let ssh_port = ssh_port.unwrap_or(22);
    let options = format!("OPTIONS / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    let (ssh, ftp, ftps, smb, https, http) = tokio::join!(
        first_line(host, ssh_port, None),
        first_line(host, 21, None),
        first_line(host, 990, None),
        first_line(host, 445, None),
        first_line(host, 443, None),
        first_line(host, 80, Some(options.as_bytes())),
    );
    let mut probe = Probe::default();
    for (port, answer) in [(ssh_port, &ssh), (21, &ftp), (990, &ftps), (445, &smb), (443, &https), (80, &http)] {
        if answer.is_some() {
            probe.open.push(port);
        }
    }
    if let Some(banner) = ssh.as_deref().filter(|b| b.starts_with("SSH-")) {
        probe.ssh = Some(banner.lines().next().unwrap_or(banner).trim().to_owned());
        probe.found.push(Protocol::Ssh);
    }
    if smb.is_some() {
        probe.found.push(Protocol::Smb);
    }
    if let Some(greeting) = ftp.as_deref().filter(|g| g.starts_with("220")) {
        probe.ftp = Some(greeting.lines().next().unwrap_or(greeting).trim().to_owned());
        probe.found.push(Protocol::Ftp);
    }
    if ftps.is_some() {
        probe.found.push(Protocol::Ftps);
    }
    // A web server is WebDAV only if it says so; HTTPS cannot be asked without TLS, so it is
    // offered as a possibility.
    let dav = http.as_deref().is_some_and(|h| h.lines().any(|l| l.to_ascii_lowercase().starts_with("dav:")));
    if dav || https.is_some() {
        probe.found.push(Protocol::Webdav);
    }
    probe
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine that answers like the Raspberry Pi: an SSH banner, nothing else.
    #[tokio::test]
    async fn an_ssh_banner_makes_the_machine_an_ssh_one() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let _ = socket.write_all(b"SSH-2.0-dropbear_2022.83\r\n").await;
            }
        });
        let found = probe("127.0.0.1", Some(port)).await;
        assert_eq!(found.ssh.as_deref(), Some("SSH-2.0-dropbear_2022.83"));
        assert_eq!(found.found.first(), Some(&Protocol::Ssh));
        assert!(found.open.contains(&port));
    }
}
