//! The user's `~/.ssh/config`: an alias (`Host pi`) gives its machine, user, port, key and the
//! machine to go through (`ProxyJump`), as `ssh pi` would.

use std::cell::Cell;

use crate::address::Spec;

/// One `Host` block, with what Po uses of it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Entry {
    pub patterns: Vec<String>,
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity: Option<String>,
    pub jump: Option<String>,
}

thread_local! {
    static IGNORED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `work` as if there were no `~/.ssh/config` (tests: the machine's own must not count).
pub fn without_config<T>(work: impl FnOnce() -> T) -> T {
    IGNORED.with(|i| i.set(true));
    let out = work();
    IGNORED.with(|i| i.set(false));
    out
}

pub fn read(text: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (k.to_ascii_lowercase(), v.trim().trim_start_matches('=').trim().trim_matches('"').to_owned()),
            None => continue,
        };
        if key == "host" {
            entries.push(Entry { patterns: value.split_whitespace().map(str::to_owned).collect(), ..Entry::default() });
            continue;
        }
        if key == "match" {
            // Not followed: what comes after belongs to no `Host` of ours.
            entries.push(Entry::default());
            continue;
        }
        let Some(entry) = entries.last_mut() else { continue };
        // The first value given wins, as in `ssh`.
        match key.as_str() {
            "hostname" if entry.host_name.is_none() => entry.host_name = Some(value),
            "user" if entry.user.is_none() => entry.user = Some(value),
            "port" if entry.port.is_none() => entry.port = value.parse().ok(),
            "identityfile" if entry.identity.is_none() => entry.identity = Some(value),
            "proxyjump" if entry.jump.is_none() && value != "none" => entry.jump = Some(value),
            _ => {}
        }
    }
    entries
}

/// `*` and `?` as `ssh` reads them in a `Host` line; `!` refuses.
fn matches(patterns: &[String], host: &str) -> bool {
    let mut hit = false;
    for pattern in patterns {
        let (negated, pattern) = match pattern.strip_prefix('!') {
            Some(p) => (true, p),
            None => (false, pattern.as_str()),
        };
        if wildcard(pattern, host) {
            if negated {
                return false;
            }
            hit = true;
        }
    }
    hit
}

fn wildcard(pattern: &str, text: &str) -> bool {
    fn go(p: &[u8], t: &[u8]) -> bool {
        match (p.first(), t.first()) {
            (None, None) => true,
            (Some(b'*'), _) => go(&p[1..], t) || (!t.is_empty() && go(p, &t[1..])),
            (Some(b'?'), Some(_)) => go(&p[1..], &t[1..]),
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => go(&p[1..], &t[1..]),
            _ => false,
        }
    }
    go(pattern.as_bytes(), text.as_bytes())
}

/// `~/` in a path of the config.
pub fn expand_home(path: &str) -> String {
    match (path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest).to_string_lossy().into_owned(),
        _ => path.to_owned(),
    }
}

/// What the config says of the spec's machine, filled where the address said nothing.
pub fn apply(spec: &mut Spec) {
    if IGNORED.with(Cell::get) {
        return;
    }
    let Some(text) = dirs::home_dir().and_then(|h| std::fs::read_to_string(h.join(".ssh").join("config")).ok()) else {
        return;
    };
    apply_from(spec, &read(&text));
}

pub fn apply_from(spec: &mut Spec, entries: &[Entry]) {
    let name = spec.host.clone();
    let mut aliased = false;
    for entry in entries.iter().filter(|e| matches(&e.patterns, &name)) {
        if let Some(host) = &entry.host_name
            && !aliased
            && host != &name
        {
            spec.host = host.replace("%h", &name);
            aliased = true;
        }
        if spec.user.is_none() {
            spec.user.clone_from(&entry.user);
        }
        if spec.port.is_none() {
            spec.port = entry.port;
        }
        if spec.key.is_none() {
            spec.key = entry.identity.as_deref().map(expand_home);
        }
        if spec.jump.is_none() {
            spec.jump.clone_from(&entry.jump);
        }
    }
    if aliased {
        spec.alias = Some(name);
    }
}

/// The aliases the config names (no pattern), for the user to pick from.
pub fn aliases() -> Vec<(String, Entry)> {
    let Some(text) = dirs::home_dir().and_then(|h| std::fs::read_to_string(h.join(".ssh").join("config")).ok()) else {
        return Vec::new();
    };
    read(&text)
        .into_iter()
        .flat_map(|e| e.patterns.clone().into_iter().filter(|p| !p.contains(['*', '?', '!'])).map(move |p| (p, e.clone())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::Protocol;

    const CONFIG: &str = "Host atlas\n\tHostName 192.168.1.2\n\tUser alex\n\tIdentitiesOnly yes\n\n\
        Host far\n    HostName far.example\n    Port 2222\n    IdentityFile ~/.ssh/far_key\n    ProxyJump atlas\n\
        Host *\n    User someone\n";

    #[test]
    fn an_alias_gives_its_machine_user_port_key_and_tunnel() {
        let entries = read(CONFIG);
        let mut spec = Spec { protocol: Protocol::Auto, host: "atlas".into(), path: "~/bots".into(), ..Spec::default() };
        apply_from(&mut spec, &entries);
        assert_eq!((spec.host.as_str(), spec.user.as_deref(), spec.alias.as_deref()), ("192.168.1.2", Some("alex"), Some("atlas")));
        assert_eq!(spec.label(), "atlas");

        let mut far = Spec { host: "far".into(), user: Some("me".into()), ..Spec::default() };
        apply_from(&mut far, &entries);
        assert_eq!((far.host.as_str(), far.port, far.user.as_deref(), far.jump.as_deref()), ("far.example", Some(2222), Some("me"), Some("atlas")));
        assert!(far.key.as_deref().is_some_and(|k| k.ends_with("far_key") && !k.starts_with('~')));

        let mut other = Spec { host: "10.0.0.9".into(), ..Spec::default() };
        apply_from(&mut other, &entries);
        assert_eq!((other.host.as_str(), other.user.as_deref(), other.alias.as_deref()), ("10.0.0.9", Some("someone"), None));
    }
}
