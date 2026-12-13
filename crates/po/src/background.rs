//! Background server management: loading outside of a session, unloading on demand,
//! and handling session exit confirmation.

use std::io::Write;
use std::time::Duration;

use po_agent::Agent;
use po_local::BackgroundServerInfo;
use crate::engines_ui::Engines;
use crate::local_ui::LocalManager;

/// Kills a process and its child processes.
fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string(), "/T"])
            .creation_flags(0x0800_0000)
            .output();
    }
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .output();
    }
}

/// On Windows, finds any process listening on `port` and terminates it.
#[cfg(windows)]
fn kill_port_owner(port: u16) {
    use std::os::windows::process::CommandExt;
    if let Ok(output) = std::process::Command::new("cmd")
        .args(["/C", &format!("netstat -ano | findstr :{port}")])
        .creation_flags(0x0800_0000)
        .output()
    {
        for pid in listening_pids(&String::from_utf8_lossy(&output.stdout), port) {
            kill_process_tree(pid);
        }
    }
}

/// The processes `netstat -ano` shows listening on exactly `port` (its local address, never the
/// remote one, and never `:12345` for `:1234`). The system's own pids (0, 4) are left out.
#[cfg_attr(not(windows), allow(dead_code))]
fn listening_pids(netstat: &str, port: u16) -> Vec<u32> {
    let suffix = format!(":{port}");
    let mut pids: Vec<u32> = netstat
        .lines()
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            // TCP  127.0.0.1:8080  0.0.0.0:0  LISTENING  4076
            match words.as_slice() {
                [_, local, _, state, pid] if state.eq_ignore_ascii_case("LISTENING") && local.ends_with(&suffix) => pid.parse().ok(),
                _ => None,
            }
        })
        .filter(|pid| *pid > 4)
        .collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

#[cfg(test)]
mod port_owner_tests {
    #[test]
    fn only_the_exact_local_port_listening_is_its_owner() {
        let netstat = "  TCP    0.0.0.0:12345          0.0.0.0:0              LISTENING       111\n\
                       \x20 TCP    127.0.0.1:50000        127.0.0.1:1234         ESTABLISHED     222\n\
                       \x20 TCP    127.0.0.1:1234         0.0.0.0:0              LISTENING       333\n\
                       \x20 TCP    [::]:1234              [::]:0                 LISTENING       333\n\
                       \x20 TCP    0.0.0.0:1234           0.0.0.0:0              LISTENING       0\n";
        assert_eq!(super::listening_pids(netstat, 1234), vec![333]);
        assert!(super::listening_pids(netstat, 8080).is_empty());
    }
}

/// The Strata server Po started for `port`: its command line names the config copy in Po's
/// `po-strata\<port>` work folder, which only Po creates. The launcher at the top of its tree.
/// Found by command line, not by the port's owner: Windows can report the listening socket as
/// owned by PID 0 once the process that opened it handed it down (seen after a reload), and the
/// server was then left running, only emptied.
#[cfg(windows)]
fn po_started_strata_on(port: u16) -> Option<u32> {
    use std::os::windows::process::CommandExt;
    let script = format!(
        "$all = @(Get-CimInstance Win32_Process | Where-Object {{ $_.CommandLine -match 'po-strata[\\\\/]{port}[\\\\/]' }}); \
         $ids = $all | ForEach-Object {{ $_.ProcessId }}; \
         $all | Where-Object {{ $ids -notcontains $_.ParentProcessId }} | Select-Object -First 1 -ExpandProperty ProcessId"
    );
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

/// On Unix, terminates whatever listens on `port`.
#[cfg(unix)]
fn kill_port_owner(port: u16) {
    if let Ok(output) = std::process::Command::new("lsof").args(["-t", &format!("-iTCP:{port}"), "-sTCP:LISTEN"]).output() {
        for pid in String::from_utf8_lossy(&output.stdout).lines().filter_map(|l| l.trim().parse::<u32>().ok()) {
            kill_process_tree(pid);
        }
    }
}

/// Stops whatever server listens on `port`, whoever started it (Po or not): Strata, Ollama,
/// LM Studio, vLLM, llama.cpp. Po's own records of it are forgotten.
pub fn stop_server_on(port: u16) {
    #[cfg(windows)]
    if let Some(pid) = po_started_strata_on(port) {
        kill_process_tree(pid);
    }
    stop_llama_on(port);
    kill_port_owner(port);
}

/// Stops the llama-server listening on `port` (Windows or WSL), and forgets the background record
/// when it was that one.
pub fn stop_llama_on(port: u16) {
    // The server Po started there, with every model process of a router: by its job's name.
    po_local::supervisor::terminate_llama_on(port);
    if let Some(info) = BackgroundServerInfo::load()
        && info.port == port
    {
        if let Some(pid) = info.pid {
            kill_process_tree(pid);
        }
        BackgroundServerInfo::forget();
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("wsl.exe")
            .args(["--exec", "pkill", "-f", &format!("llama-server.*--port {port}")])
            .creation_flags(0x0800_0000)
            .output();
        kill_port_owner(port);
    }
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("pkill").args(["-f", &format!("llama-server.*--port {port}")]).output();
    }
}

/// Stops the server a record names (a record whose server no longer answers is only forgotten:
/// after a reboot its pid may belong to any other program). True when the record must be kept:
/// the stop failed or was not to be done (an optimization measures with it, it writes).
async fn stop_record(info: &BackgroundServerInfo, probe_known_ports: bool) -> bool {
    let alive = info.is_alive().await;
    // The Strata Po installed is stopped by itself (its server and engine together), else by
    // its port, Po's alone. The record goes only once the port is free: a stop that failed
    // leaves it, for a retry to find the server.
    let mut keep_record = false;
    if alive && info.engine == "strata" && info.port == po_local::install::PO_STRATA_PORT {
        // An optimization measures with it: never cut. At a session's exit (no probe asked),
        // not while it writes. A record another start replaced is only forgotten.
        let replaced = crate::po_strata::read().is_some_and(|s| s.model != info.model && s.state != crate::po_strata::OPTIMIZING);
        if crate::po_strata::busy() == Some(crate::po_strata::Busy::Optimizing) {
            keep_record = true;
            eprintln!("{}", po_i18n::t!("engines.strata.po_optimizing"));
        } else if replaced {
            // forgotten below, nothing stopped
        } else if !probe_known_ports && crate::engines_ui::server_writing(info.port).await {
            keep_record = true;
        } else if !crate::engines_ui::stop_po_strata_port().await {
            keep_record = true;
            eprintln!("{}", po_i18n::t!("engines.strata.po_not_stopped", port = info.port));
        }
    } else if alive && info.engine == "strata" {
        // Asked to unload first, then stopped: only the tree Po started, never every
        // strata.exe of the machine (the user may run their own).
        let client = reqwest::Client::builder().timeout(Duration::from_secs(2)).build().ok();
        if let Some(c) = client {
            let _ = c.post(format!("http://127.0.0.1:{}/v1/unload", info.port)).json(&serde_json::json!({})).send().await;
        }
        if let Some(pid) = info.pid {
            kill_process_tree(pid);
        }
    } else if alive && info.engine == "llama.cpp" {
        if let Some(pid) = info.pid {
            kill_process_tree(pid);
        }
        stop_llama_on(info.port);
    }
    keep_record
}

/// Unloads the model left in the background, without printing; with `probe_known_ports`, also
/// what answers on Strata's and Po's llama.cpp ports (only `po unload`, asked by the user: a
/// session that ends must not unload a model another session or the user started).
/// Returns true if at least one server/model was unloaded.
pub async fn unload_internal(probe_known_ports: bool) -> bool {
    let mut any = false;
    // Everything stopped by the user: the pack started as a model is no longer in use.
    if probe_known_ports {
        crate::packs_cmd::end_active(&mut po_local::prefs::LocalPrefs::load());
    }

    // A record whose server no longer answers is only forgotten: after a reboot its pid may
    // belong to any other program.
    if let Some(info) = BackgroundServerInfo::load() {
        any = true;
        // Put back when the stop failed (a fallback may have forgotten it): a retry finds the server.
        if stop_record(&info, probe_known_ports).await {
            let _ = info.save();
        } else {
            BackgroundServerInfo::forget();
        }
    }
    // The models kept beside it are Po's too: `po unload` stops them all; a session's end
    // leaves them, as it leaves the latest.
    if probe_known_ports {
        for other in BackgroundServerInfo::others() {
            any = true;
            if !stop_record(&other, true).await {
                BackgroundServerInfo::forget_port(other.port);
            }
        }
    }

    if !probe_known_ports {
        return any;
    }

    // Check if Strata answers on 8080:
    let client = reqwest::Client::builder().timeout(Duration::from_millis(500)).build().ok();
    if let Some(c) = &client
        && let Ok(res) = c.get("http://127.0.0.1:8080/v1/status").send().await
            && let Ok(status) = res.json::<serde_json::Value>().await
                && status["loaded"].as_bool().unwrap_or(false) {
                    any = true;
                    let _ = c.post("http://127.0.0.1:8080/v1/unload").json(&serde_json::json!({})).send().await;
                }

    // A Strata Po started itself (its config copy lives in Po's `po-strata` folder) is stopped,
    // not only unloaded, even when its record was lost: `po unload` must free the machine. One
    // the user started stays running, emptied.
    #[cfg(windows)]
    if let Some(pid) = po_started_strata_on(8080) {
        any = true;
        kill_process_tree(pid);
    }

    // The Strata Po installed, on its own port, even with its record lost (a session that
    // started it and ended without asking): `po unload` must free the machine.
    let po_port = po_local::install::PO_STRATA_PORT;
    if crate::po_strata::busy() != Some(crate::po_strata::Busy::Optimizing)
        && !po_local::supervisor::port_is_free(po_port)
        && !po_local::strata::probe(&[po_port]).await.is_empty()
        && crate::engines_ui::stop_po_strata_port().await
    {
        any = true;
    }

    // Check if llama.cpp answers on 18080:
    if let Some(c) = &client
        && let Ok(res) = c.get("http://127.0.0.1:18080/health").send().await
            && res.status().is_success() {
                any = true;
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    let _ = std::process::Command::new("wsl.exe")
                        .args(["--exec", "pkill", "-f", "llama-server.*--port 18080"])
                        .creation_flags(0x0800_0000)
                        .output();
                    kill_port_owner(18080);
                }
                #[cfg(unix)]
                {
                    let _ = std::process::Command::new("pkill")
                        .args(["-f", "llama-server.*--port 18080"])
                        .output();
                }
            }

    any
}

/// Unloads any active local model from outside a session.
pub async fn unload() -> Result<(), String> {
    let unloaded = unload_internal(true).await;
    if unloaded {
        println!("{}", po_i18n::t!("chat.background.unloaded"));
    } else {
        println!("{}", po_i18n::t!("chat.background.none_running"));
    }
    Ok(())
}

/// The model the local server on `port` serves, as it names it.
async fn served_model(port: u16) -> Option<String> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(3)).build().ok()?;
    let models: serde_json::Value = client.get(format!("http://127.0.0.1:{port}/v1/models")).send().await.ok()?.json().await.ok()?;
    models["data"][0]["id"].as_str().map(str::to_owned)
}

/// `po hold "<reason>"`: a script needs the card and the memory (a video generation). The pause
/// is written first - the sessions then wait for the engine instead of failing, and none starts
/// it again - then the local model is stopped, as `po unload` does. `po release` ends it.
pub async fn hold(reason: Option<&str>) -> Result<(), String> {
    // From a command a session runs in the foreground of its turn: that session would wait for
    // the engine it just stopped, and nobody would start it again. A script started in the
    // background (`bash` with `background`) may pause it; the turn ends meanwhile.
    // Only while that command runs: a server it started with `&` inherits the variable, but may
    // pause the engine once the command is over (seen: an app started from a session).
    if std::env::var(po_tools::shell::FOREGROUND_MARK).is_ok_and(|mark| po_tools::shell::foreground_command_running(&mark)) {
        return Err(po_i18n::t!("chat.hold.from_foreground").to_owned());
    }
    let reason = reason.map(str::trim).filter(|r| !r.is_empty()).map_or_else(|| po_i18n::t!("chat.hold.default_reason").to_owned(), str::to_owned);
    let record = BackgroundServerInfo::load();
    let po_strata_port = po_local::install::PO_STRATA_PORT;
    let (port, running) = if let Some(b) = record {
        let model = served_model(b.port).await.or(Some(b.model));
        (b.port, model)
    } else if let Some(model) = served_model(po_strata_port).await {
        (po_strata_port, Some(model))
    } else if let Some(s) = crate::po_strata::read().filter(|s| !s.model.is_empty()) {
        (po_strata_port, Some(s.model))
    } else {
        (8080, served_model(8080).await)
    };
    // Held already (a second script, a call repeated): the model it will start again stays the
    // one that ran first.
    let prev = po_local::hold::active();
    let port = if running.is_some() { port } else { prev.as_ref().map_or(port, |h| h.port) };
    let model = running.or_else(|| prev.and_then(|h| h.model));
    po_local::hold::set(&po_local::hold::Hold::new(reason.clone(), port, model.clone())).map_err(|e| e.to_string())?;
    unload_internal(true).await;
    println!("{}", po_i18n::t!("chat.hold.done", reason = reason));
    match model {
        Some(model) => println!("{}", po_i18n::t!("chat.hold.release_hint", model = model)),
        None => println!("{}", po_i18n::t!("chat.hold.release_hint_unknown")),
    }
    println!("{}", po_i18n::t!("chat.hold.take_back_hint"));
    Ok(())
}

/// `po hold-state`: one word for a script that holds the engine - `none`, `held`, or
/// `take-back` when the user wants the hand back (stop the work, give the memory back, then
/// `po release`).
pub fn hold_state() -> Result<(), String> {
    println!(
        "{}",
        match po_local::hold::active() {
            None => "none",
            Some(hold) if hold.take_back => "take-back",
            Some(_) => "held",
        }
    );
    Ok(())
}

/// `po release [<model>]`: the end of a `po hold` - the model that ran is started again, then the
/// pause is lifted, whether the start worked or not (the sessions must not wait for ever).
pub async fn release(target: Option<&str>) -> Result<(), String> {
    let held = po_local::hold::active();
    let model = target.map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned).or_else(|| held.as_ref().and_then(|h| h.model.clone()));
    let result = match &model {
        Some(model) => load(Some(model)).await,
        None => {
            println!("{}", po_i18n::t!("chat.hold.no_model"));
            Ok(())
        }
    };
    po_local::hold::clear();
    if held.is_some() {
        println!("{}", po_i18n::t!("chat.hold.released"));
    }
    result
}

/// Inside a script Po started, or one of its commands, an engine started here would belong to
/// that script's job and die when the script is stopped (2026-11-30: Strata gone at the second
/// its script was). The load is then handed to a `po load` that Windows itself starts (WMI),
/// outside any job, and waited for as a load here would be. `None`: not inside a script, or the
/// hand-off could not be made - the load is done here.
#[cfg(windows)]
async fn load_outside_job(target: &str) -> Option<Result<(), String>> {
    use std::os::windows::process::CommandExt;
    if std::env::var_os(po_tools::jobs::JOB_MARK).is_none() && std::env::var_os(po_tools::shell::FOREGROUND_MARK).is_none() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let flag = match load_mode() {
        Some(LoadMode::Beside) => " --beside",
        Some(LoadMode::Replace) => " --replace",
        None => "",
    };
    let flag = format!("{flag}{}", if for_session() { " --for-session" } else { "" });
    let line = format!("\"{}\" load{flag} \"{}\"", exe.display(), target.replace('"', ""));
    let script = format!(
        "$r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{CommandLine='{}'}}; if ($r.ReturnValue -eq 0) {{ $r.ProcessId }} else {{ exit 1 }}",
        // PowerShell takes the curly quotes for straight ones too.
        line.chars()
            .flat_map(|c| std::iter::repeat_n(c, if matches!(c, '\'' | '‘' | '’' | '‚' | '‛') { 2 } else { 1 }))
            .collect::<String>()
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    let pid: u32 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
    println!("{}", po_i18n::t!("chat.background.handed_out", model = target));
    // `po load` ends once the model answers, or on a failure.
    let deadline = std::time::Instant::now() + Duration::from_secs(1800);
    while po_tools::jobs::process_alive(pid) && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Some(match BackgroundServerInfo::load() {
        Some(info) if info.is_alive().await => {
            println!("{}", po_i18n::t!("chat.background.handed_out_done", model = info.model, port = info.port));
            Ok(())
        }
        _ => Err(po_i18n::t!("chat.background.handed_out_failed").to_owned()),
    })
}

/// How `po load` treats the models already loaded (`--beside`, `--replace`; none: the one it
/// kept before is stopped).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadMode {
    Beside,
    Replace,
}

static LOAD_MODE: std::sync::Mutex<Option<LoadMode>> = std::sync::Mutex::new(None);

/// Set from the command line, before [`load`].
pub fn set_load_mode(mode: LoadMode) {
    *LOAD_MODE.lock().unwrap_or_else(|e| e.into_inner()) = Some(mode);
}

/// Whether a session starts this model for itself: no choice of the user for the PC.
static FOR_SESSION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_for_session() {
    FOR_SESSION.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// What the user asked for did not start: nothing is in use. Its pack stayed shown as running,
/// with no way to start it again (2026-12-13).
pub async fn load_failed() {
    if for_session() {
        return;
    }
    let before = BEFORE.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(before) = before
        && let Some(model) = before.model()
        && crate::running::loaded().await.iter().any(|m| crate::pack_switch::key(&m.id) == crate::pack_switch::key(model))
    {
        before.record();
        return;
    }
    crate::packs_cmd::end_active(&mut po_local::prefs::LocalPrefs::load());
}

/// What the user had started before this load: said again if it fails while that still runs.
static BEFORE: std::sync::Mutex<Option<crate::packs_cmd::Launch>> = std::sync::Mutex::new(None);

fn for_session() -> bool {
    FOR_SESSION.load(std::sync::atomic::Ordering::Relaxed)
}

fn load_mode() -> Option<LoadMode> {
    *LOAD_MODE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Every model loaded now is stopped before another starts (asked: `--replace`), a model writing
/// included (the phone asked the user first). Waits until they are gone, a minute at most.
async fn stop_every_loaded() {
    for model in crate::running::loaded().await.into_iter().filter(|m| m.unloadable) {
        println!("{}", po_i18n::t!("chat.background.stopping_prev"));
        if let Err(e) = crate::running::unload(model.port, &model.id).await {
            eprintln!("{e}");
        }
    }
    // Their records go with them (a Strata emptied, a server stopped).
    let _ = unload_internal(true).await;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !crate::running::loaded().await.is_empty() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Loads a model in the background outside of a session.
pub async fn load(target: Option<&str>) -> Result<(), String> {
    // Handed out as asked: the `po load` started outside the job resolves a pack itself.
    #[cfg(windows)]
    if let Some(target) = target.map(str::trim).filter(|t| !t.is_empty())
        && let Some(done) = load_outside_job(target).await
    {
        return done;
    }
    // A pack is started as a model is: its default model, the pack kept for the new sessions.
    let before = crate::packs_cmd::Launch::kept();
    let resolved = match target.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) if for_session() => Some(t.to_owned()),
        Some(t) => Some(crate::packs_cmd::launch_target(t)?),
        None => None,
    };
    let target = resolved.as_deref();
    let mut local = LocalManager::detect();
    let mut engines = Engines::default();
    crate::engines_ui::detect(&mut local, &mut engines).await;
    let all = crate::engines_ops::all_models(&local, engines.report.as_ref());

    let Some(target) = target.map(str::trim).filter(|s| !s.is_empty()) else {
        println!("{}", po_i18n::t!("chat.background.available"));
        if all.is_empty() {
            println!("  {}", po_i18n::t!("cmd.local.none"));
        } else {
            for (i, m) in all.iter().enumerate() {
                println!("  [{}] {}", i + 1, m.name());
            }
        }
        println!("\n{}", po_i18n::t!("chat.background.usage_load"));
        return Ok(());
    };

    let matched = if let Ok(idx) = target.parse::<usize>() {
        if idx >= 1 && idx <= all.len() {
            vec![all[idx - 1].clone()]
        } else {
            Vec::new()
        }
    } else {
        crate::engines_ops::find(&all, target)
    };

    // Nothing starts then: what was started before stays so.
    if matched.len() != 1 {
        before.record();
    }
    if matched.is_empty() {
        println!("{}", po_i18n::t!("chat.background.not_found", target = target));
        println!("\n{}", po_i18n::t!("chat.background.available"));
        for (i, m) in all.iter().enumerate() {
            println!("  [{}] {}", i + 1, m.name());
        }
        return Ok(());
    }

    if matched.len() > 1 {
        println!("{}", po_i18n::t!("chat.background.ambiguous", target = target));
        for m in &matched {
            println!("  - {}", m.name());
        }
        return Ok(());
    }

    let model = &matched[0];
    let model_name = model.name().to_owned();
    *BEFORE.lock().unwrap_or_else(|e| e.into_inner()) = Some(before);
    // Said to the open sessions before anything stops: the one whose model goes shows what comes.
    // A session starting one for itself leaves what the user started as it was.
    let launch = if for_session() { crate::packs_cmd::Launch::kept() } else { crate::packs_cmd::launched(&model_name) };

    // Check if this model is already active:
    if let Some(info) = BackgroundServerInfo::load()
        && info.model == model_name && info.is_alive().await {
            // A Strata still up with its model taken out of memory (`/model unload`, a script's
            // pause): the model is put back, not reported as running (2026-12-02).
            if info.engine == "strata" && po_local::strata::probe(&[info.port]).await.first().is_some_and(|live| !live.loaded) {
                println!("{}", po_i18n::t!("chat.background.loading", model = model_name));
                let started = std::time::Instant::now();
                let client = reqwest::Client::builder().timeout(Duration::from_secs(900)).build().map_err(|e| e.to_string())?;
                let root = info.endpoint.trim_end_matches('/').trim_end_matches("/v1").to_owned();
                let response = client.post(format!("{root}/v1/load")).json(&serde_json::json!({})).send().await.map_err(|e| e.to_string())?;
                if !response.status().is_success() {
                    return Err(po_i18n::t!("cmd.server.refused", status = response.status()));
                }
                po_local::hold::clear();
                let secs = format!("{:.1}", started.elapsed().as_secs_f64());
                println!("{}", po_i18n::t!("chat.background.loaded", model = model_name, port = info.port, secs = secs));
                return Ok(());
            }
            println!("{}", po_i18n::t!("chat.background.already_running", model = model_name, port = info.port));
            println!("{}", po_i18n::t!("chat.background.unload_hint"));
            return Ok(());
        }

    // From the first stop to the model's answer: every session shows it loading, whatever the
    // engine (the Strata Po installed said nothing while it started, 2026-12-13).
    let _activity = po_local::activity::begin(model_name.clone(), po_local::activity::Action::Start, po_i18n::t!("engines.progress.starting"));
    match load_mode() {
        // Kept running: its record moves beside the new one's, still listed and stopped by `po unload`.
        Some(LoadMode::Beside) => {
            if let Some(prev) = BackgroundServerInfo::load() {
                if prev.is_alive().await {
                    prev.keep_beside();
                }
                BackgroundServerInfo::forget();
            }
        }
        Some(LoadMode::Replace) => stop_every_loaded().await,
        // Stop any previous model:
        None => {
            if BackgroundServerInfo::load().is_some() {
                println!("{}", po_i18n::t!("chat.background.stopping_prev"));
                let _ = unload_internal(false).await;
            }
        }
    }

    // Stopping what ran forgot what was started, its pack too: said again.
    launch.record();
    println!("{}", po_i18n::t!("chat.background.loading", model = model_name));
    let start_time = std::time::Instant::now();

    match model {
        crate::engines_ops::Model::Llama(idx, label) => {
            let Some(entry) = local.catalog.get(*idx) else {
                return Err(po_i18n::t!("chat.localui.no_such_model", index = idx + 1).to_owned());
            };
            // As a session starts it: its settings (cards, context, cache, flags an optimization
            // kept, pictures) - `po load` started the bare plan, so a kept setting was not used.
            let prefs = po_local::prefs::LocalPrefs::load();
            let profile = prefs.model(label);
            let mut hardware = po_local::Hardware::detect();
            let mut profile = profile;
            if let Some(placement) = &profile.placement
                && placement.check(&hardware).is_err()
            {
                // Its cards are not all here: the plan decides, without the counts measured on them.
                profile.placement = None;
                profile.tuned = profile.tuned.as_deref().and_then(po_local::prefs::tuned_without_layers);
                hardware = po_local::Hardware::detect();
            }
            let (plan, _, _) = po_local::supervisor::profile_launch(&entry.info, &entry.path, &hardware, &profile, prefs.game_mode);
            if !plan.viable {
                return Err(po_i18n::t!("chat.localui.does_not_fit_now", label = label).to_owned());
            }
            let Some(supervisor) = local.supervisor.as_mut() else {
                return Err(po_i18n::t!("chat.localui.server_missing_install").to_owned());
            };
            let (port, _, fell_back) = po_local::supervisor::start_profile(supervisor, &entry.info, &entry.path, &hardware, &profile, prefs.game_mode).await.map_err(|e| format!("{label}: {e}"))?;
            if fell_back {
                println!("{}", po_i18n::t!("optimize.kept_too_tight", model = label.clone()));
            }
            let pid = supervisor.running().and_then(|r| r.pid());
            supervisor.detach();
            let info = BackgroundServerInfo {
                pid,
                port,
                engine: "llama.cpp".to_string(),
                model: label.clone(),
                endpoint: format!("http://127.0.0.1:{port}/v1"),
                started_at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs(),
            };
            let _ = info.save();
            // Started again: a pause a script put on the engine is over.
            po_local::hold::clear();
            let secs = format!("{:.1}", start_time.elapsed().as_secs_f64());
            println!("{}", po_i18n::t!("chat.background.loaded", model = label, port = port, secs = secs));
            println!("{}", po_i18n::t!("chat.background.unload_hint"));
        }
        crate::engines_ops::Model::Strata(idx, name) => {
            let Some(report) = engines.report.as_ref() else {
                return Err(po_i18n::t!("engines.strata.missing").to_owned());
            };
            let Some(install) = report.strata_install() else {
                return Err(po_i18n::t!("engines.strata.missing").to_owned());
            };
            let Some(config) = install.configs.get(*idx) else {
                return Err(format!("Strata config not found at index {idx}"));
            };
            let prefs = po_local::prefs::LocalPrefs::load();
            let profile = prefs.model(name);
            // The Strata Po installed, chosen by the user: the same files, started by it on its port.
            // A model the Strata Po installed prepared itself never goes to the user's Strata.
            if config.po_launch.is_some() && po_local::install::active_strata().is_none() {
                return Err(po_i18n::t!("optimize.strata_needs_po").to_owned());
            }
            if (crate::engine_installs::uses_po_strata() || config.po_launch.is_some())
                && let Some(program) = po_local::install::active_strata()
            {
                let model = po_local::install::StrataModel::of(config).ok_or_else(|| po_i18n::t!("engines.strata.missing").to_owned())?;
                let context_k = profile.context.map(|c| (c / 1024).max(8)).unwrap_or_else(|| po_local::install::default_context_k(config));
                let port = po_local::install::PO_STRATA_PORT;
                println!("{}", po_i18n::t!("engines.strata.po_starting", model = name, port = port));
                let extra = profile.tuned.as_deref().map(|t| t.split_whitespace().map(str::to_owned).collect::<Vec<_>>()).unwrap_or_default();
                let extra = crate::engine_share::with_session_slots(&model, extra, crate::engine_share::open_sessions());
                crate::po_strata::begin(name, crate::po_strata::LOADING);
                let launched = tokio::task::spawn_blocking(move || po_local::install::launch_strata(&program, &model, context_k, port, &extra))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|why| po_i18n::t!("engines.strata.po_failed", why = why).to_owned()));
                if let Err(e) = launched {
                    crate::po_strata::clear_if_mine();
                    return Err(e);
                }
                // Kept in the background: no process holds it, `po unload` or the next start stops it.
                crate::po_strata::keep_in_background(name);
                let info = BackgroundServerInfo {
                    pid: None,
                    port,
                    engine: "strata".to_string(),
                    model: name.clone(),
                    endpoint: format!("http://127.0.0.1:{port}/v1"),
                    started_at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs(),
                };
                let _ = info.save();
                po_local::hold::clear();
                let secs = format!("{:.1}", start_time.elapsed().as_secs_f64());
                println!("{}", po_i18n::t!("chat.background.loaded", model = name, port = port, secs = secs));
                println!("{}", po_i18n::t!("chat.background.unload_hint"));
                return Ok(());
            }
            let port = config.port;
            let overrides = crate::engines_ops::strata_overrides(&profile, prefs.game_mode);
            po_local::strata::preflight(config, port).await.map_err(|e| e.to_string())?;
            let mut server = po_local::strata::start_watch(install, config, port, po_local::strata::READY_TIMEOUT, &overrides, None)
                .await
                .map_err(|e| e.to_string())?;
            let pid = server.pid();
            server.detach();
            let info = BackgroundServerInfo {
                pid,
                port,
                engine: "strata".to_string(),
                model: name.clone(),
                endpoint: format!("http://127.0.0.1:{port}/v1"),
                started_at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs(),
            };
            let _ = info.save();
            // Started again: a pause a script put on the engine is over.
            po_local::hold::clear();
            let secs = format!("{:.1}", start_time.elapsed().as_secs_f64());
            println!("{}", po_i18n::t!("chat.background.loaded", model = name, port = port, secs = secs));
            println!("{}", po_i18n::t!("chat.background.unload_hint"));
        }
    }
    Ok(())
}

/// Handles session exit: asks the user whether to unload or keep the model in memory.
pub async fn handle_session_exit(
    local: &mut LocalManager,
    agent: &mut Agent,
    interactive: bool,
) -> Result<(), String> {
    let mut model_name: Option<String> = None;
    let mut engine: Option<&'static str> = None;
    let mut port: u16 = 18080;
    let mut pid: Option<u32> = None;

    if let Some(s) = local.supervisor.as_ref().and_then(|s| s.running()) {
        model_name = Some(s.model_label());
        engine = Some("llama.cpp");
        port = s.port;
        pid = s.pid();
    } else if let Some(s) = local.engines.strata_server.as_ref() {
        model_name = Some(s.config.model_name.clone());
        engine = Some("strata");
        port = s.port;
        pid = s.pid();
    } else if let Some(m) = local.engines.po_strata.clone()
        // Still held by this session, as the shared record says (another may have replaced or
        // restarted it).
        && crate::po_strata::mine(&m)
    {
        // Started by this session with the Strata Po installed, on its own port.
        model_name = Some(m);
        engine = Some("strata");
        port = po_local::install::PO_STRATA_PORT;
        pid = None;
    } else if let Some(id) = &local.active_model_id {
        model_name = Some(id.clone());
    } else if let Some(bg) = BackgroundServerInfo::load()
        && bg.is_alive().await {
            model_name = Some(bg.model.clone());
            engine = if bg.engine == "strata" { Some("strata") } else { Some("llama.cpp") };
            port = bg.port;
            pid = bg.pid;
        }

    let Some(name) = model_name else {
        return Ok(());
    };

    let is_background = BackgroundServerInfo::load().is_some_and(|b| b.model == name);

    // Already kept in the background (`po load`, or "keep" chosen at an earlier exit): nobody to
    // ask, so it outlives the session as meant. With someone at the keyboard the question is still
    // asked, keeping as the default: skipping it there meant that answering "keep" once silenced
    // the question for good (observed 2026-11-10).
    // Closed from the phone: its choice is made already - "close and unload" unloads the model
    // first, so a model still here is one to keep, in the background.
    let remote = po_tui::control::closed_remotely();
    if is_background && (!interactive || remote) {
        local.detach();
        return Ok(());
    }

    // Nobody to ask: a model this session started stops with it, as before.
    if !interactive && !remote {
        local.deactivate(agent).await;
        if let Some(server) = local.engines.strata_server.take() {
            server.stop().await;
        }
        if let Some(model) = local.engines.po_strata.take() {
            let _ = crate::engines_ui::stop_own_po_strata(&model).await;
        }
        return Ok(());
    }

    let default_choice = if is_background { 2 } else { 1 };
    let prompt_name = name.clone();

    let choice = if remote { 2 } else { tokio::task::spawn_blocking(move || {
        // From the cursor down, what the full screen left is cleared: the question was printed
        // over the input box otherwise.
        print!("[J");
        println!();
        println!("  {}", po_i18n::t!("chat.exit.prompt_title", model = &prompt_name));
        println!("  {}", po_i18n::t!("chat.exit.prompt_question"));
        println!("  {}", po_i18n::t!("chat.exit.prompt_hint"));
        println!();
        println!("    1. {}", po_i18n::t!("chat.exit.option_unload"));
        println!("    2. {}", po_i18n::t!("chat.exit.option_keep"));
        println!();
        print!("  {} [{default_choice}] : ", po_i18n::t!("chat.exit.choice"));
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        let trimmed = line.trim().to_lowercase();
        if trimmed.is_empty() {
            default_choice
        } else if trimmed == "2" || trimmed == "g" || trimmed == "garder" || trimmed == "k" || trimmed == "keep" {
            2
        } else {
            1
        }
    })
    .await
    .unwrap_or(default_choice) };

    if choice == 2 && is_background {
        // Its record already says where it runs: the fallbacks above (a default port, no pid)
        // must not overwrite it.
        local.detach();
        println!("  {}", po_i18n::t!("chat.exit.kept", model = &name));
        println!("  {}", po_i18n::t!("chat.exit.kept_hint"));
    } else if choice == 2 {
        local.detach();
        // The Strata Po installed: no session holds it any more, `po unload` or the next start stops it.
        if engine == Some("strata") && port == po_local::install::PO_STRATA_PORT {
            crate::po_strata::keep_in_background(&name);
        }
        // One record of a model kept in the background: another server it names (kept before,
        // `po load`) is stopped first - written over, it ran on with no one to unload it.
        if let Some(old) = BackgroundServerInfo::load()
            && old.port != port
            && old.is_alive().await
        {
            unload_internal(false).await;
        }
        let info = BackgroundServerInfo {
            pid,
            port,
            engine: engine.unwrap_or("llama.cpp").to_string(),
            model: name.clone(),
            endpoint: format!("http://127.0.0.1:{port}/v1"),
            started_at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs(),
        };
        let _ = info.save();
        println!("  {}", po_i18n::t!("chat.exit.kept", model = &name));
        println!("  {}", po_i18n::t!("chat.exit.kept_hint"));
    } else {
        local.deactivate(agent).await;
        if let Some(server) = local.engines.strata_server.take() {
            server.stop().await;
        }
        let mut kept = false;
        if let Some(model) = local.engines.po_strata.take() {
            kept = crate::engines_ui::stop_own_po_strata(&model).await == crate::engines_ui::OwnStop::Kept;
        }
        unload_internal(false).await;
        if kept {
            // Another session is writing with it: handed to the background rather than cut.
            println!("  {}", po_i18n::t!("chat.exit.kept_busy", model = &name));
        } else {
            println!("  {}", po_i18n::t!("chat.exit.unloaded", model = &name));
        }
    }

    Ok(())
}

#[cfg(test)]
// The lock only serialises the tests that share the prefs file; they run on one thread.
#[allow(clippy::await_holding_lock)]
mod tests {
    use super::*;

    fn test_agent() -> Agent {
        let dir = std::env::temp_dir();
        let router = po_router::Router::new(Vec::new(), po_router::BudgetMode::Balanced);
        let ctx = po_tools::ToolContext::new(po_tools::Workspace::new(&dir));
        Agent::new(router, po_tools::Registry::with_builtins(), ctx, "system", std::sync::Arc::new(po_agent::ReadOnly))
    }

    #[tokio::test]
    async fn exit_when_no_model_running_is_noop() {
        let mut local = LocalManager::empty();
        let mut agent = test_agent();
        assert!(handle_session_exit(&mut local, &mut agent, false).await.is_ok());
    }

    #[tokio::test]
    async fn exit_non_interactive_keeps_background_model() {
        let _guard = crate::PREFS_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let prefs_file = dir.path().join("local.json");
        unsafe { std::env::set_var("PO_LOCAL_PREFS", &prefs_file); }

        let bg = BackgroundServerInfo {
            pid: Some(999999),
            port: 18080,
            engine: "llama.cpp".to_string(),
            model: "test-bg-model".to_string(),
            endpoint: "http://127.0.0.1:18080/v1".to_string(),
            started_at: 100,
        };
        bg.save().unwrap();

        let mut local = LocalManager::empty();
        local.active_model_id = Some("test-bg-model".to_string());
        let mut agent = test_agent();

        let res = handle_session_exit(&mut local, &mut agent, false).await;
        assert!(res.is_ok());
        // Background file is still there because it was preserved
        assert!(BackgroundServerInfo::load().is_some());

        BackgroundServerInfo::forget();
        unsafe { std::env::remove_var("PO_LOCAL_PREFS"); }
    }

    #[tokio::test]
    async fn unload_cleans_background_server_info() {
        let _guard = crate::PREFS_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let prefs_file = dir.path().join("local.json");
        unsafe { std::env::set_var("PO_LOCAL_PREFS", &prefs_file); }

        let bg = BackgroundServerInfo {
            pid: None,
            port: 19999, // inactive port
            engine: "llama.cpp".to_string(),
            model: "dummy".to_string(),
            endpoint: "http://127.0.0.1:19999/v1".to_string(),
            started_at: 100,
        };
        bg.save().unwrap();
        assert!(BackgroundServerInfo::load().is_some());

        let unloaded = unload_internal(false).await;
        assert!(unloaded);
        assert!(BackgroundServerInfo::load().is_none());

        unsafe { std::env::remove_var("PO_LOCAL_PREFS"); }
    }
}
