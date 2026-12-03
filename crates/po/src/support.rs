//! "Ask for support of this version": when an engine or ComfyUI, in a version Po has not
//! checked, works badly or not at all with Po, one touch opens an issue on Po's repository with
//! what the developers need - which engine, which version, which Po, which system and card - and
//! nothing personal: no path, no name, no file, no conversation. The user sees it all before it
//! is sent and may add what is missing. The same version asked for again adds a comment to the
//! issue already open rather than a new one.

use serde::{Deserialize, Serialize};
use serde_json::json;

/// What will be sent.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Draft {
    pub title: String,
    pub body: String,
    /// Where: `owner/po`.
    pub repo: String,
}

/// The facts of an engine: its name, the version installed, the one Po checked, installed by Po.
#[derive(Debug, Clone, Default)]
pub struct EngineFacts {
    pub name: String,
    pub version: String,
    pub checked: Option<String>,
    pub by_po: bool,
}

/// What Po knows of an engine on this PC (`llama.cpp`, `strata`, `comfyui`).
pub async fn facts(kind: &str) -> Result<EngineFacts, String> {
    if kind.eq_ignore_ascii_case("comfyui") {
        let config = crate::video::load_config().ok_or("ComfyUI is not set up on this PC")?;
        return Ok(EngineFacts {
            name: "ComfyUI".into(),
            version: crate::video::comfy_version(&config.comfy_dir).unwrap_or_else(|| "unknown".into()),
            checked: None,
            by_po: std::path::Path::new(&config.comfy_dir).starts_with(po_local::install::root()),
        });
    }
    let (engines, _) = crate::engines_survey::survey().await;
    let engine = engines.into_iter().find(|e| e.kind.eq_ignore_ascii_case(kind) || e.name.eq_ignore_ascii_case(kind)).ok_or_else(|| format!("no engine {kind} on this PC"))?;
    Ok(EngineFacts {
        version: engine.version.clone().unwrap_or_else(|| "unknown".into()),
        checked: engine.certified.clone(),
        by_po: engine.installs.iter().any(|i| i.active) && engine.uses_po,
        name: engine.name,
    })
}

/// The system, as a developer needs it: the OS's version, the cards and their driver. Nothing
/// that names the user or their machine.
pub fn system_line() -> String {
    let os = os_version();
    let hardware = po_local::Hardware::detect();
    let cards: Vec<String> = hardware.gpus.iter().map(|g| format!("{} ({} MiB)", g.name, g.vram_total_mib)).collect();
    let driver = po_local::install::nvidia_driver().map(|d| format!(", NVIDIA driver {d}")).unwrap_or_default();
    format!("{os}, {} GiB RAM, {}{driver}", hardware.ram_total_mib / 1024, if cards.is_empty() { "no GPU".into() } else { cards.join(" + ") })
}

fn os_version() -> String {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("cmd").args(["/C", "ver"]).creation_flags(0x0800_0000).output().ok();
        let text = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default();
        // `Microsoft Windows [Version 10.0.26300.9974]`, `[version …]` on a French system.
        let version = text.rsplit("ersion ").next().filter(|v| v.starts_with(|c: char| c.is_ascii_digit())).unwrap_or("").trim_end_matches(']').trim().to_owned();
        if version.is_empty() { "Windows".into() } else { format!("Windows {version}") }
    }
    #[cfg(not(windows))]
    {
        std::env::consts::OS.to_owned()
    }
}

/// The issue as it will be sent; `extra` is what the user adds (missing features, what breaks).
pub fn draft(facts: &EngineFacts, system: &str, extra: &str) -> Draft {
    let config = crate::github::Config::from_env();
    let title = format!("Support request: {} {}", facts.name, facts.version);
    let mut body = format!(
        "A user asks Po to support **{} {}**.\n\n\
         | | |\n|---|---|\n\
         | Engine | {} |\n| Installed version | {} |\n| Version checked with this Po | {} |\n| Installed by Po | {} |\n\
         | Po | {} ({}) |\n| System | {} |\n",
        facts.name,
        facts.version,
        facts.name,
        facts.version,
        facts.checked.as_deref().unwrap_or("-"),
        if facts.by_po { "yes" } else { "no" },
        env!("CARGO_PKG_VERSION"),
        env!("PO_COMMIT"),
        system,
    );
    let extra = extra.trim();
    if !extra.is_empty() {
        body.push_str(&format!("\n### What the user says\n\n{extra}\n"));
    }
    body.push_str("\n_Sent from Po's \"ask for support\" button. No personal information (paths, names, files, conversations) is included._\n");
    Draft { title, body, repo: config.upstream }
}

/// Where an engine's installed version stands with Po.
pub struct Status {
    pub version: Option<String>,
    pub checked: Option<String>,
    pub supported: bool,
    /// The issue already asking for this version (open or closed), when there is one.
    pub issue: Option<String>,
}

/// Whether the installed version is the one Po supports, and whether its support was already
/// asked for (an issue of that title on Po's repository, read without an account).
pub async fn status(kind: &str) -> Result<Status, String> {
    let facts = facts(kind).await?;
    let key = match kind.to_ascii_lowercase().as_str() {
        "strata" => "strata",
        "comfyui" => "comfyui",
        _ => "llama-cpp",
    };
    let certified = crate::engines_survey::certified_release(key);
    let supported = certified.as_ref().is_some_and(|c| facts.version == c.matches || facts.version.contains(&c.matches) || facts.version == c.release.trim_start_matches('v'));
    let mut status = Status { version: Some(facts.version.clone()).filter(|v| v != "unknown"), checked: certified.map(|c| c.release), supported, issue: None };
    if !supported && status.version.is_some() {
        let config = crate::github::Config::from_env();
        let title = draft(&facts, "", "").title;
        let url = format!("{}/repos/{}/issues?state=all&per_page=100", config.api, config.upstream);
        if let Ok(client) = reqwest::Client::builder().timeout(std::time::Duration::from_secs(8)).user_agent("po").build()
            && let Ok(response) = client.get(url).send().await
            && let Ok(issues) = response.json::<serde_json::Value>().await
        {
            status.issue = issues.as_array().into_iter().flatten().find(|i| i["title"].as_str() == Some(title.as_str())).and_then(|i| i["html_url"].as_str().map(str::to_owned));
        }
    }
    Ok(status)
}

/// How sending ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    /// The issue (new, or the open one commented on).
    Done { url: String, new: bool },
    /// Po is not connected to GitHub yet: the page and the code to enter there, once.
    Login { url: String, code: String },
}

/// Sends the request: a new issue, or a comment on the one already open for that version.
pub async fn send(kind: &str, extra: &str) -> Result<Sent, String> {
    let config = crate::github::Config::from_env();
    let facts = facts(kind).await?;
    let draft = draft(&facts, &system_line(), extra);
    let Some((api, _user)) = crate::github::connected(&config).await? else {
        let (url, code, _) = crate::github::login_in_background(&config, |_| {}).await?;
        return Ok(Sent::Login { url, code });
    };
    let err = |e: crate::github::Failure| e.to_string();
    // The same version already asked for: one issue, the new voice as a comment.
    let open = api.get(&format!("/repos/{}/issues?state=open&per_page=100", draft.repo)).await.map_err(err)?;
    if let Some(issue) = open.as_array().into_iter().flatten().find(|i| i["title"].as_str() == Some(draft.title.as_str())) {
        let number = issue["number"].as_u64().unwrap_or(0);
        let comment = format!("Another user asks for this version too.\n\n| System | {} |\n|---|---|\n{}", system_line(), if extra.trim().is_empty() { String::new() } else { format!("\n{}\n", extra.trim()) });
        api.post(&format!("/repos/{}/issues/{number}/comments", draft.repo), json!({"body": comment})).await.map_err(err)?;
        return Ok(Sent::Done { url: issue["html_url"].as_str().unwrap_or_default().to_owned(), new: false });
    }
    let created = api.post(&format!("/repos/{}/issues", draft.repo), json!({"title": draft.title, "body": draft.body})).await.map_err(err)?;
    Ok(Sent::Done { url: created["html_url"].as_str().unwrap_or_default().to_owned(), new: true })
}

/// `po support <engine> [what is missing…]`: shows what would be sent; `--send` sends it.
pub async fn command(argument: Option<&str>) -> Result<(), String> {
    let text = argument.unwrap_or("").trim();
    let send_it = text.contains("--send");
    let text = text.replace("--send", "");
    let (kind, extra) = text.trim().split_once(' ').map_or((text.trim(), ""), |(k, e)| (k, e.trim()));
    if kind.is_empty() {
        println!("{}", po_i18n::t!("support.usage"));
        return Ok(());
    }
    let facts = facts(kind).await?;
    let draft = draft(&facts, &system_line(), extra);
    println!("{}\n\n{}\n{}", po_i18n::t!("support.preview", repo = draft.repo), draft.title, draft.body);
    if !send_it {
        println!("{}", po_i18n::t!("support.how_to_send"));
        return Ok(());
    }
    match send(kind, extra).await? {
        Sent::Done { url, new } => println!("{}", if new { po_i18n::t!("support.created", url = url) } else { po_i18n::t!("support.commented", url = url) }),
        Sent::Login { url, code } => println!("{}", po_i18n::t!("support.login", url = url, code = code)),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The issue names the engine, its version and the system; nothing personal goes in.
    #[test]
    fn the_request_says_what_developers_need_and_nothing_personal() {
        let facts = EngineFacts { name: "ComfyUI".into(), version: "0.48.0".into(), checked: Some("0.47.0".into()), by_po: true };
        let draft = draft(&facts, "Windows 10.0.26300, 64 GiB RAM, RTX 4070 SUPER (12282 MiB)", "  the SaveVideo node fails  ");
        assert_eq!(draft.title, "Support request: ComfyUI 0.48.0");
        assert!(draft.body.contains("| Version checked with this Po | 0.47.0 |"));
        assert!(draft.body.contains("the SaveVideo node fails"));
        let home = dirs::home_dir().map(|h| h.display().to_string()).unwrap_or_default();
        let user = std::env::var("USERNAME").unwrap_or_default();
        assert!(!home.is_empty() && !draft.body.contains(&home), "no path of the user's");
        assert!(user.is_empty() || !draft.body.to_lowercase().contains(&user.to_lowercase()), "no name of the user's");
    }
}

#[cfg(test)]
mod real {
    /// On this PC (network): the engines and where each stands with Po.
    #[tokio::test]
    #[ignore]
    async fn every_engine_and_its_support() {
        let (engines, _) = crate::engines_survey::survey().await;
        for e in engines.iter().filter(|e| e.recommended) {
            let s = super::status(&e.kind).await;
            eprintln!("  {} {:?} certified {:?} latest {:?} installs {} -> {:?}", e.name, e.version, e.certified, e.latest, e.installs.len(), s.map(|s| (s.version, s.checked, s.supported, s.issue)));
        }
    }
}
