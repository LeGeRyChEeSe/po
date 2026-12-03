//! An engine's health, checked on demand: its program is there and starts, it sees the cards, its
//! models are complete, its ports are its own, its version is the one Po supports. Each check
//! says what it found; nothing is changed.

use po_i18n::t;
use po_wire::HealthCheck;
use std::path::Path;
use std::time::Duration;

fn check(label: impl Into<String>, ok: bool, detail: impl Into<String>) -> HealthCheck {
    HealthCheck { label: label.into(), ok, detail: detail.into(), fix: None }
}

/// The repair a failed check of `engine` (a key of `po_local::install`) calls for: Po's own copy
/// of the supported version when it has one, else installing it - where Po can install that engine.
fn repair(engine: &str) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let certified = crate::engines_survey::certified_release(if engine == po_local::install::LLAMA { "llama-cpp" } else { "comfyui" });
    let installs = po_local::install::installs(engine);
    let own = installs.iter().find(|i| certified.as_ref().is_some_and(|c| i.receipt.release == c.release)).or(installs.first());
    // Po's copy, unless it is the one running now (then it needs installing again).
    match own {
        Some(i) if !(i.active && uses_po(engine)) => Some(format!("use:{}", i.folder)),
        _ => Some("install".into()),
    }
}

/// The engine running is Po's own copy (not one of the user's found on the PC).
fn uses_po(engine: &str) -> bool {
    if engine == po_local::install::LLAMA {
        let prefs = po_local::prefs::LocalPrefs::load();
        let found = po_local::llama::detect(&po_local::llama::Choice::from_prefs(&prefs), &po_local::llama::Env::system(&prefs));
        matches!(found.located.map(|l| l.origin), Some(po_local::llama::Origin::Po))
    } else {
        crate::video::load_config().is_some_and(|c| Path::new(&c.comfy_dir).starts_with(po_local::install::root()))
    }
}

/// Sets the repair on every failed check, the version's own: support when Po cannot install it.
fn with_repairs(mut checks: Vec<HealthCheck>, engine: Option<&str>) -> Vec<HealthCheck> {
    for c in checks.iter_mut().filter(|c| !c.ok) {
        c.fix = match engine {
            Some(engine) => repair(engine),
            None if c.label == po_i18n::t!("health.version") => Some("support".into()),
            None => None,
        };
    }
    checks
}

/// Runs `program` with `args`, its output (stdout then stderr), given up after `limit`.
fn run(program: &Path, args: &[&str], limit: Duration) -> Option<String> {
    let mut command = std::process::Command::new(program);
    command.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let child = command.spawn().ok()?;
    let (tx, rx) = std::sync::mpsc::channel();
    let id = child.id();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(limit) {
        Ok(Ok(output)) => Some(format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))),
        _ => {
            kill(id);
            None
        }
    }
}

fn kill(pid: u32) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill").args(["/F", "/T", "/PID", &pid.to_string()]).creation_flags(0x0800_0000).output();
    }
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill").args(["-9", &pid.to_string()]).output();
    }
}

/// The version an engine has against the one Po supports.
fn supported(key: &str, version: Option<&str>) -> HealthCheck {
    let certified = crate::engines_survey::certified_release(key);
    match (certified, version) {
        (Some(c), Some(v)) if v == c.matches || v.contains(&c.matches) => check(t!("health.version"), true, t!("health.version_ok", version = c.release)),
        (Some(c), Some(v)) => check(t!("health.version"), false, t!("health.version_other", version = v, checked = c.release)),
        (_, None) => check(t!("health.version"), false, t!("health.version_unknown")),
        (None, Some(v)) => check(t!("health.version"), true, v.to_owned()),
    }
}

/// The checks of the engine `kind`: "llama.cpp", "strata" or "comfyui".
pub async fn of(kind: &str) -> Result<Vec<HealthCheck>, String> {
    match kind {
        "llama.cpp" | "llama" | "llama-cpp" => Ok(with_repairs(tokio::task::spawn_blocking(llama).await.map_err(|e| e.to_string())?, Some(po_local::install::LLAMA))),
        // Strata is the user's: Po does not install it, a version it does not support is asked for.
        "strata" => Ok(with_repairs(strata().await, None)),
        "comfyui" => Ok(with_repairs(tokio::task::spawn_blocking(comfy).await.map_err(|e| e.to_string())?, Some(po_local::install::COMFY))),
        other => Err(format!("no health check for {other}")),
    }
}

fn llama() -> Vec<HealthCheck> {
    let prefs = po_local::prefs::LocalPrefs::load();
    let found = po_local::llama::detect(&po_local::llama::Choice::from_prefs(&prefs), &po_local::llama::Env::system(&prefs));
    let Some(located) = found.located else {
        return vec![check(t!("health.program"), false, t!("health.llama_missing"))];
    };
    let exe = located.path;
    let mut out = vec![check(t!("health.program"), exe.is_file(), exe.display().to_string())];
    let version = run(&exe, &["--version"], Duration::from_secs(20));
    let said = version.as_deref().and_then(|v| v.lines().rev().find(|l| l.contains("version") || l.contains("build"))).map(str::trim).map(str::to_owned);
    out.push(match &said {
        Some(line) => check(t!("health.starts"), true, line.clone()),
        None => check(t!("health.starts"), false, t!("health.no_answer", program = "llama-server --version")),
    });
    let devices = run(&exe, &["--list-devices"], Duration::from_secs(30)).unwrap_or_default();
    let cards: Vec<String> = devices
        .lines()
        .filter(|l| l.to_ascii_lowercase().contains("cuda") && l.contains(':') && !l.to_ascii_lowercase().contains("available"))
        .map(|l| l.split_once(':').map(|(_, rest)| rest.trim()).unwrap_or(l).to_owned())
        .collect();
    let cuda_build = exe.display().to_string().to_ascii_lowercase().contains("cuda") || devices.to_ascii_lowercase().contains("cuda");
    out.push(if !cards.is_empty() {
        check(t!("health.cards"), true, cards.join(" · "))
    } else if cuda_build {
        check(t!("health.cards"), false, t!("health.no_cards"))
    } else {
        check(t!("health.cards"), true, t!("health.cpu_build"))
    });
    let version = po_local::llama::version(&exe, Duration::from_secs(5));
    out.push(supported("llama-cpp", version.as_deref()));
    out
}

async fn strata() -> Vec<HealthCheck> {
    let prefs = po_local::prefs::LocalPrefs::load();
    let found = tokio::task::spawn_blocking(move || po_local::strata::detect(&crate::engines_ui::strata_choice(&prefs), &po_local::strata::Places::system())).await.ok();
    let Some(install) = found.and_then(|f| f.install) else {
        return vec![check(t!("health.program"), false, t!("health.strata_missing"))];
    };
    let mut out = vec![check(
        t!("health.program"),
        install.launchable(),
        if install.launchable() { install.dir.display().to_string() } else { t!("health.strata_broken", dir = install.dir.display().to_string()).to_owned() },
    )];
    // Its configurations: each one's model files on disk.
    let broken: Vec<String> = install.configs.iter().filter(|c| !c.missing.is_empty()).map(|c| format!("{} ({})", c.model_name, c.missing.len())).collect();
    out.push(if install.configs.is_empty() {
        check(t!("health.models"), false, t!("health.no_configs"))
    } else if broken.is_empty() {
        check(t!("health.models"), true, t!("health.configs_ok", count = install.configs.len()))
    } else {
        check(t!("health.models"), false, t!("health.configs_missing", list = broken.join(", ")))
    });
    // Its ports: free, or held by Strata itself - never by another program.
    let mut ports: Vec<u16> = install.configs.iter().map(|c| c.port).collect();
    ports.sort_unstable();
    ports.dedup();
    let live = po_local::strata::probe(&ports).await;
    let taken: Vec<String> = ports
        .iter()
        .filter(|p| !po_local::supervisor::port_is_free(**p) && !live.iter().any(|l| l.port == **p))
        .map(|p| p.to_string())
        .collect();
    out.push(if taken.is_empty() {
        check(t!("health.ports"), true, ports.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", "))
    } else {
        check(t!("health.ports"), false, t!("health.ports_taken", ports = taken.join(", ")))
    });
    out.push(supported("strata", install.product.as_deref().or(install.version.as_deref())));
    out
}

fn comfy() -> Vec<HealthCheck> {
    let Some(config) = crate::video::load_config().filter(|c| !c.comfy_dir.is_empty()) else {
        return vec![check(t!("health.program"), false, t!("health.comfy_missing"))];
    };
    let dir = Path::new(&config.comfy_dir);
    let mut out = vec![check(t!("health.program"), dir.join("main.py").is_file(), dir.display().to_string())];
    let python = Path::new(&config.python);
    if !python.is_file() {
        out.push(check(t!("health.python"), false, t!("health.python_missing", path = config.python.clone())));
        return out;
    }
    // PyTorch and CUDA, as ComfyUI's own Python sees them.
    let said = run(python, &["-c", "import torch; print(torch.__version__, torch.cuda.is_available(), torch.cuda.device_count())"], Duration::from_secs(90));
    let words: Vec<String> = said.as_deref().and_then(|s| s.lines().rev().find(|l| l.split_whitespace().count() == 3)).map(|l| l.split_whitespace().map(str::to_owned).collect()).unwrap_or_default();
    out.push(match words.as_slice() {
        [torch, cuda, count] if cuda == "True" => check(t!("health.cards"), true, t!("health.torch_cuda", torch = torch.clone(), count = count.clone())),
        [torch, _, _] => check(t!("health.cards"), false, t!("health.torch_cpu", torch = torch.clone())),
        _ => check(t!("health.cards"), false, t!("health.no_answer", program = "python -c \"import torch\"")),
    });
    // The node packs Po adds when a workflow needs them.
    let custom = dir.join("custom_nodes");
    let present: Vec<&str> = ["ComfyUI-GGUF", "ComfyUI-VideoHelperSuite", "ComfyUI-MMAudio"].into_iter().filter(|n| custom.join(n).is_dir()).collect();
    out.push(check(t!("health.nodes"), true, if present.is_empty() { t!("health.nodes_none").to_owned() } else { present.join(", ") }));
    out.push(supported("comfyui", crate::video::comfy_version(&config.comfy_dir).as_deref()));
    out
}

#[cfg(test)]
mod tests {
    /// A program that does not answer in time is given up, and killed.
    #[test]
    fn a_program_that_hangs_is_given_up() {
        #[cfg(windows)]
        let (program, args) = (std::path::PathBuf::from("ping"), ["-n", "30", "127.0.0.1"]);
        #[cfg(unix)]
        let (program, args) = (std::path::PathBuf::from("sleep"), ["30", "", ""]);
        let started = std::time::Instant::now();
        assert!(super::run(&program, &args[..if cfg!(windows) { 3 } else { 1 }], std::time::Duration::from_millis(500)).is_none());
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    /// On this PC: every engine's checks.
    #[tokio::test]
    #[ignore]
    async fn every_engine_and_its_health() {
        for kind in ["llama.cpp", "strata", "comfyui"] {
            for c in super::of(kind).await.unwrap() {
                eprintln!("  {kind:<10} {} {:<10} {} {:?}", if c.ok { "✓" } else { "✗" }, c.label, c.detail, c.fix);
            }
        }
    }
}
