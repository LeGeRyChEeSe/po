//! Po managing itself from a session: the `studio` and `engines` tools give the model what the
//! phone's Studio and Engines screens and the `po video` / `po engines` / `po models` commands
//! give the user - the same functions, so that a session, the terminal and the app can all do
//! the same things. Looking is free; anything that changes the PC (installing, switching,
//! removing, downloading, adding a workflow, asking GitHub for support) is the user's call.

use std::path::Path;

use po_core::ToolOutcome;
use po_core::tool::Permission;
use serde_json::{Value, json};

fn text<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn pretty(value: &impl serde::Serialize) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn answer(id: &str, done: Result<String, String>) -> ToolOutcome {
    match done {
        Ok(text) => ToolOutcome::ok(id, text),
        Err(message) => ToolOutcome::error(id, message),
    }
}

// ---- Studio ----

pub struct StudioTool;

const STUDIO_READS: &[&str] = &["status", "workflows", "models", "gallery", "task", "missing_models", "node_info"];

#[async_trait::async_trait]
impl po_tools::Tool for StudioTool {
    fn name(&self) -> &str {
        "studio"
    }

    fn spec(&self) -> po_core::ToolSpec {
        po_core::ToolSpec::new(
            "studio",
            "ComfyUI and the Studio of Po on this PC: which ComfyUI and version Po uses, installing or updating it, the video \
             workflows (list, add, remove, default, where their files are), the model files ComfyUI reads, the generated \
             videos. The same as the Studio screen of Po's app; prefer it to reading Po's files. To generate, use `generate`. \
             ComfyUI's output folder is the user's gallery: write nothing there yourself - frames, sheets of frames, trial \
             files go in the project or a temporary folder. To look at a result: `watch_video` for a video, `read` for an \
             image. \
             Actions: \
             `status` (ComfyUI: version, installed by Po or the user's own, running, card, folders, the generation running); \
             `workflows` (each with its file's path, kind, models and missing ones, size/length; to change one, edit its file \
             with your file tools - Po reads it again at each use); \
             `add_workflow` (`name`, and `json` or `path`: a ComfyUI workflow, interface or API format; `draft`: true to \
             save it as `drafts/<name>`, tried with `generate` before it is offered - always for a workflow you make); \
             `keep_draft` (`name`: a draft that works joins the Studio); \
             `node_info` (`name` of a ComfyUI node, or part of it: its inputs, their types and the values a choice \
             accepts, as ComfyUI says - before writing a node, rather than guessing a name or a value); \
             `remove_workflow` (`name`; kept in the workflows folder's `.removed`); \
             `default_workflow` (`name`); \
             `models` (the model files ComfyUI reads, by kind); \
             `gallery` (`limit`; what was generated, latest first, with its prompt); \
             `remove_item` (`path` of a generated file); \
             `add_sound` (`path` of a video of the gallery, `sound`: what is heard, in English; MMAudio, as a job that pauses \
             the local engine like a generation); \
             `install_comfy` (installs or updates ComfyUI to the latest stable, in the background; follow it with `task`); \
             `use_comfy` (`which`: \"po\" for Po's own, or \"own\" for the user's own ComfyUI); \
             `missing_models` (`name` of a workflow: the model files it lacks, where Po finds each on Hugging Face - exact \
             name, checked - and its size, or why not); \
             `fetch_models` (`name`: downloads them in the background, checked, into the folders ComfyUI reads; or `file` \
             and `url`: that file from an address the user gives, e.g. Civitai; several GB: only when the user asked, \
             after telling them the sizes); \
             `task` (how the ComfyUI install and the models download go).",
            json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["status", "workflows", "node_info", "add_workflow", "keep_draft", "remove_workflow", "default_workflow", "models", "gallery", "remove_item", "install_comfy", "use_comfy", "missing_models", "fetch_models", "add_sound", "task"]},
                    "sound": {"type": "string", "description": "add_sound: what is heard"},
                    "file": {"type": "string", "description": "fetch_models: one model file the workflow names"},
                    "url": {"type": "string", "description": "fetch_models: where to take that file from"},
                    "name": {"type": "string", "description": "A workflow's name"},
                    "json": {"type": "string", "description": "add_workflow: the workflow itself"},
                    "draft": {"type": "boolean", "description": "add_workflow: save it as a draft to try first"},
                    "path": {"type": "string", "description": "add_workflow: a workflow file; remove_item: a generated file"},
                    "which": {"type": "string", "enum": ["po", "own"]},
                    "limit": {"type": "integer"}
                },
                "required": ["action"]
            }),
        )
    }

    /// Installing ComfyUI, downloading models: asked even in bypass (nothing installed unasked).
    fn always_ask(&self, input: &Value) -> bool {
        matches!(text(input, "action"), Some("install_comfy" | "fetch_models"))
    }

    fn permission(&self, input: &Value) -> Permission {
        match text(input, "action") {
            Some(action) if STUDIO_READS.contains(&action) => Permission::Allow,
            // A draft is not in the Studio: writing it changes nothing the user sees.
            Some("add_workflow") if input.get("draft").and_then(Value::as_bool) == Some(true) => Permission::Allow,
            _ => Permission::Ask,
        }
    }

    async fn run(&self, id: &str, input: Value, ctx: &po_tools::ToolContext) -> ToolOutcome {
        let action = text(&input, "action").unwrap_or("status").to_owned();
        let needs_setup = || "ComfyUI is not set up on this PC yet: `install_comfy` installs it (or the user runs `po studio setup` for their own)".to_owned();
        let config = crate::video::load_config();
        let done: Result<String, String> = match action.as_str() {
            "status" => {
                let info = crate::studio::info().await;
                Ok(pretty(&json!({
                    "set_up": info.set_up,
                    "comfy_dir": info.comfy_dir,
                    "comfy_version": info.comfy_version,
                    "installed_by_po": info.comfy_managed,
                    "po_versions": info.comfy_installs,
                    "users_own": info.comfy_outside,
                    "ready": info.comfy_ready,
                    "running": info.comfy_running,
                    "card": info.gpu,
                    "output_dir": info.output_dir,
                    "workflows_dir": config.as_ref().map(|c| c.workflows_dir.clone()),
                    "default_workflow": config.as_ref().and_then(|c| c.default_workflow.clone()),
                    "extra_nodes": info.nodes,
                    "generation_running": info.job,
                    "install_running": crate::engine_installs::comfy_task(),
                })))
            }
            "workflows" => match &config {
                None => Err(needs_setup()),
                Some(config) => {
                    let info = crate::studio::info().await;
                    let list: Vec<Value> = info
                        .workflows
                        .iter()
                        .map(|w| {
                            json!({
                                "name": w.name,
                                "path": Path::new(&config.workflows_dir).join(format!("{}.json", w.name)).display().to_string(),
                                "kind": w.kind,
                                "from_an_image": w.needs_image,
                                "default": w.default,
                                "models": w.models,
                                "missing_models": w.missing,
                                "width": w.width, "height": w.height, "frames": w.frames, "fps": w.fps,
                            })
                        })
                        .collect();
                    let drafts: Vec<String> = crate::video::drafts(config).into_iter().map(|(n, _)| n).collect();
                    Ok(pretty(&json!({"workflows_dir": config.workflows_dir, "workflows": list, "drafts": drafts})))
                }
            },
            "add_workflow" => {
                let body = match (text(&input, "json"), text(&input, "path")) {
                    (Some(json), _) => Ok(json.to_owned()),
                    (None, Some(path)) => ctx.workspace.resolve_for_read(path).map_err(|e| e.to_string()).and_then(|p| std::fs::read_to_string(p).map_err(|e| format!("{path}: {e}"))),
                    (None, None) => Err("give the workflow: `json`, or `path` to its file".to_owned()),
                };
                let name = text(&input, "name").map(str::to_owned).or_else(|| text(&input, "path").and_then(|p| Path::new(p).file_stem()).map(|s| s.to_string_lossy().into_owned()));
                match (body, name) {
                    (Ok(body), Some(name)) => {
                        let draft = input.get("draft").and_then(Value::as_bool).unwrap_or(false);
                        crate::studio::save_workflow(&name, &body, draft).map(|n| {
                            if draft {
                                format!("draft {n} saved: try it with `generate` (workflow \"{n}\", small and short), look at what it makes, fix it with `add_workflow` again (same name, draft), then `keep_draft` once it does what the user asked")
                            } else {
                                format!("workflow {n} added")
                            }
                        })
                    }
                    (Err(e), _) => Err(e),
                    (_, None) => Err("give it a `name`".into()),
                }
            }
            "node_info" => match text(&input, "name") {
                None => Err("which node? (`name`)".into()),
                Some(name) => crate::video::node_info(name).map(|v| pretty(&v)),
            },
            "keep_draft" => match text(&input, "name") {
                None => Err("which draft? (`name`)".into()),
                Some(name) => crate::studio::keep_draft(name).map(|n| format!("workflow {n} is now in the Studio")),
            },
            "remove_workflow" => match (&config, text(&input, "name")) {
                (None, _) => Err(needs_setup()),
                (_, None) => Err("which workflow? (`name`)".into()),
                (Some(config), Some(name)) => remove_workflow(config, name),
            },
            "default_workflow" => match text(&input, "name") {
                None => Err("which workflow? (`name`)".into()),
                Some(name) => set_default_workflow(name),
            },
            "models" => match &config {
                None => Err(needs_setup()),
                Some(config) => Ok(pretty(&crate::studio::models(config))),
            },
            "gallery" => match &config {
                None => Err(needs_setup()),
                Some(config) => {
                    let limit = input.get("limit").and_then(Value::as_u64).unwrap_or(20).clamp(1, 200) as usize;
                    Ok(pretty(&crate::studio::gallery(config, limit)))
                }
            },
            "add_sound" => match text(&input, "path") {
                None => Err("which video? (`path`, from `gallery`)".into()),
                Some(path) => crate::studio::add_sound(path, text(&input, "sound").map(str::to_owned)).map(|job| format!("the sound is being added (job {job}): the new video appears in the gallery when it is done")),
            },
            "remove_item" => match text(&input, "path") {
                None => Err("which file? (`path`, from `gallery`)".into()),
                Some(path) => crate::studio::remove(path).map(|()| format!("{path} removed")),
            },
            "install_comfy" => crate::engine_installs::start_comfy_install().map(|()| "ComfyUI's install has started (the latest stable): follow it with `task`; Po uses it once it is done".into()),
            "use_comfy" => match text(&input, "which") {
                Some("own") => crate::video::use_comfy(None).map(|()| "the user's own ComfyUI is used again".into()),
                Some("po") => match po_local::install::active_comfy() {
                    Some(paths) => crate::video::use_comfy(Some(paths)).map(|()| "Po's ComfyUI is used".into()),
                    None => Err("Po has not installed ComfyUI: `install_comfy` first".into()),
                },
                _ => Err("`which`: \"po\" or \"own\"".into()),
            },
            "missing_models" => match (&config, text(&input, "name")) {
                (None, _) => Err(needs_setup()),
                (_, None) => Err("which workflow? (`name`)".into()),
                (Some(config), Some(name)) => crate::studio_models::missing(config, name).await.map(|list| if list.is_empty() { format!("{name} has all its models") } else { pretty(&list) }),
            },
            "fetch_models" => match text(&input, "name") {
                None => Err("which workflow? (`name`)".into()),
                Some(name) => {
                    let given = text(&input, "file").zip(text(&input, "url")).map(|(f, u)| (f.to_owned(), u.to_owned()));
                    crate::studio_models::start_fetch(name.to_owned(), given).map(|()| "the download has started: follow it with `task`".into())
                }
            },
            "task" => Ok(pretty(&json!({
                "comfyui_install": crate::engine_installs::comfy_task(),
                "models_download": crate::studio_models::task(),
            }))),
            other => Err(format!("unknown action {other}")),
        };
        answer(id, done)
    }
}

/// Moves a workflow aside (`.removed` in its folder): nothing the user made is lost.
fn remove_workflow(config: &crate::video::VideoConfig, name: &str) -> Result<String, String> {
    let dir = Path::new(&config.workflows_dir);
    let file = dir.join(format!("{}.json", name.trim_end_matches(".json")));
    if !file.is_file() || file.parent() != Some(dir) {
        return Err(format!("no workflow {name} in {}", dir.display()));
    }
    let aside = dir.join(".removed");
    std::fs::create_dir_all(&aside).map_err(|e| e.to_string())?;
    let target = aside.join(file.file_name().unwrap_or_default());
    std::fs::rename(&file, &target).map_err(|e| e.to_string())?;
    if config.default_workflow.as_deref() == Some(name) {
        let mut changed = config.clone();
        changed.default_workflow = None;
        save(&changed)?;
    }
    Ok(format!("workflow {name} removed (kept in {})", target.display()))
}

fn set_default_workflow(name: &str) -> Result<String, String> {
    let mut config = crate::video::load_config().ok_or("ComfyUI is not set up on this PC")?;
    let names = crate::video::workflows(&config);
    let found = names.iter().find(|(n, _)| n == name).or_else(|| names.iter().find(|(n, _)| n.to_lowercase().contains(&name.to_lowercase()))).map(|(n, _)| n.clone());
    let Some(found) = found else {
        return Err(format!("no workflow {name} - there are: {}", names.iter().map(|n| n.0.as_str()).collect::<Vec<_>>().join(", ")));
    };
    config.default_workflow = Some(found.clone());
    save(&config)?;
    Ok(format!("{found} is now the default workflow"))
}

fn save(config: &crate::video::VideoConfig) -> Result<(), String> {
    let path = crate::video::config_path().ok_or("no data folder")?;
    std::fs::write(&path, toml::to_string_pretty(config).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

// ---- Engines ----

pub struct EnginesTool;

const ENGINE_READS: &[&str] = &["list", "task", "model_offers", "model_task", "support_draft", "health"];

#[async_trait::async_trait]
impl po_tools::Tool for EnginesTool {
    fn name(&self) -> &str {
        "engines"
    }

    fn spec(&self) -> po_core::ToolSpec {
        po_core::ToolSpec::new(
            "engines",
            "Po's local engines (llama.cpp, Strata...) and models on this PC: which version is in use and whether it is the \
             one Po checked, installing, updating, switching or removing a version, the models Po recommends and downloading \
             one, asking Po's developers to support a version. The same as the Engines and Models screens of Po's app; \
             prefer it to reading Po's files. Actions: \
             `list` (each engine: version, the version checked with this Po, the latest, ports, loaded models, the versions \
             Po installed); \
             `install` (llama.cpp: `latest` false = the version checked with Po, true = the latest stable; in the background, \
             follow it with `task`); \
             `use` (`version`: a folder Po installed, from `list`; none = the user's own engine found on the PC); \
             `remove` (`version`, not the one in use); \
             `locate` (`engine`, `path`: where an engine Po did not find is - a folder holding it, or its executable; \
             checked before it is kept); \
             `task` (how the engine install goes); \
             `model_offers` (models Po recommends for this PC, with their quantizations and sizes); \
             `model_download` (`id`, `quant`; several GB: only when the user asked; follow it with `model_task`); \
             `model_task`; \
             `support_draft` (`engine`: llama.cpp, strata or comfyui, `extra`: what breaks or is missing - shows the GitHub \
             issue that would ask Po's developers to support that version; nothing personal goes in it); \
             `support_send` (sends it: only once the user saw the draft and wants it sent).",
            json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["list", "health", "locate", "install", "use", "remove", "task", "model_offers", "model_download", "model_task", "support_draft", "support_send"]},
                    "latest": {"type": "boolean"},
                    "version": {"type": "string", "description": "A version's folder, as `list` gives it"},
                    "id": {"type": "string", "description": "A model's id, from `model_offers`"},
                    "quant": {"type": "string"},
                    "engine": {"type": "string", "enum": ["llama.cpp", "strata", "comfyui"]},
                    "path": {"type": "string", "description": "locate: a folder that holds the engine, or its executable"},
                    "extra": {"type": "string"}
                },
                "required": ["action"]
            }),
        )
    }

    /// Installing an engine, downloading a model: asked even in bypass.
    fn always_ask(&self, input: &Value) -> bool {
        matches!(text(input, "action"), Some("install" | "model_download"))
    }

    fn permission(&self, input: &Value) -> Permission {
        match text(input, "action") {
            Some(action) if ENGINE_READS.contains(&action) => Permission::Allow,
            _ => Permission::Ask,
        }
    }

    async fn run(&self, id: &str, input: Value, _ctx: &po_tools::ToolContext) -> ToolOutcome {
        use crate::engine_installs as installs;
        let action = text(&input, "action").unwrap_or("list").to_owned();
        let done: Result<String, String> = match action.as_str() {
            "list" => {
                let (engines, _) = crate::engines_survey::survey().await;
                Ok(pretty(&engines))
            }
            "install" => {
                let which = if input.get("latest").and_then(Value::as_bool).unwrap_or(false) { installs::Which::Latest } else { installs::Which::Checked };
                installs::start(which).map(|()| "llama.cpp's install has started: follow it with `task`; Po uses it once it is done".into())
            }
            "use" => installs::use_from_phone(text(&input, "version")),
            "remove" => match text(&input, "version") {
                None => Err("which version? (`version`, from `list`)".into()),
                Some(folder) => po_local::install::remove(po_local::install::LLAMA, folder).map(|()| format!("{folder} removed")),
            },
            "task" => Ok(installs::task().map(|t| pretty(&t)).unwrap_or_else(|| "no engine install running".into())),
            "model_offers" => Ok(pretty(&tokio::task::spawn_blocking(installs::offers).await.unwrap_or_default())),
            "model_download" => match text(&input, "id") {
                None => Err("which model? (`id`, from `model_offers`)".into()),
                Some(model) => installs::start_download(model.to_owned(), text(&input, "quant").map(str::to_owned)).map(|()| "the download has started: follow it with `model_task`".into()),
            },
            "model_task" => Ok(installs::model_task().map(|t| pretty(&t)).unwrap_or_else(|| "no model download running".into())),
            "locate" => match (text(&input, "engine"), text(&input, "path")) {
                (Some(engine), Some(path)) => crate::engines_ui::locate(engine, path),
                _ => Err("`engine` (llama.cpp or strata) and `path`: a folder that holds it, or its executable".into()),
            },
            "health" => match text(&input, "engine") {
                None => Err("which engine? (`engine`: llama.cpp, strata or comfyui)".into()),
                Some(kind) => crate::engines_health::of(kind).await.map(|checks| {
                    checks
                        .iter()
                        .map(|c| {
                            let fix = match c.fix.as_deref() {
                                Some("install") => " - fix: `install` (the version Po supports, in its own folder; ask the user first)".to_owned(),
                                Some(f) if f.starts_with("use:") => format!(" - fix: `use` with folder {} (Po's copy, already installed)", &f[4..]),
                                Some("support") => " - fix: `support_draft` then, with the user's agreement, `support_send`".to_owned(),
                                _ => String::new(),
                            };
                            format!("{} {}: {}{fix}", if c.ok { "ok" } else { "PROBLEM" }, c.label, c.detail)
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }),
            },
            "support_draft" => match text(&input, "engine") {
                None => Err("which engine? (`engine`)".into()),
                Some(engine) => match crate::support::facts(engine).await {
                    Ok(facts) => {
                        let system = tokio::task::spawn_blocking(crate::support::system_line).await.unwrap_or_default();
                        let draft = crate::support::draft(&facts, &system, text(&input, "extra").unwrap_or(""));
                        Ok(format!("To github.com/{}:\n\n{}\n\n{}\nShow it to the user; send it with `support_send` only if they want it sent.", draft.repo, draft.title, draft.body))
                    }
                    Err(e) => Err(e),
                },
            },
            "support_send" => match text(&input, "engine") {
                None => Err("which engine? (`engine`)".into()),
                Some(engine) => match crate::support::send(engine, text(&input, "extra").unwrap_or("")).await {
                    Ok(crate::support::Sent::Done { url, new: true }) => Ok(format!("issue created: {url}")),
                    Ok(crate::support::Sent::Done { url, new: false }) => Ok(format!("this version was already asked for: the request was added to {url}")),
                    Ok(crate::support::Sent::Login { url, code }) => Ok(format!("Po must first be connected to GitHub (once): the user opens {url} and enters the code {code}, then you send again")),
                    Err(e) => Err(e),
                },
            },
            other => Err(format!("unknown action {other}")),
        };
        answer(id, done)
    }
}

// ---- Connections ----

pub struct ConnectionsTool;

const CONNECTION_READS: &[&str] = &["projects", "keys", "identities"];

#[async_trait::async_trait]
impl po_tools::Tool for ConnectionsTool {
    fn name(&self) -> &str {
        "connections"
    }

    fn spec(&self) -> po_core::ToolSpec {
        po_core::ToolSpec::new(
            "connections",
            "Po's connections to other machines (SSH, SFTP, FTP, FTPS, WebDAV, SMB), its keychain of private keys and its \
             identities (a user with a key and/or a password, under a name), as the app's remote project screen has them. \
             Actions: `projects` (the remote projects: address, protocol, identity); `keys` (the keychain: name, type, \
             fingerprint, public key - never the private key); `identities`; `import_key` (`path` of a private key file of \
             this PC, `label`; an encrypted key needs its passphrase: the user adds it from the app, never you); \
             `save_identity` (`label`, `user`, `key` id - a password is typed by the user in the app, never by you); \
             `remove_key` / `remove_identity` (`id`).",
            json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["projects", "keys", "identities", "import_key", "save_identity", "remove_key", "remove_identity"]},
                    "path": {"type": "string"},
                    "label": {"type": "string"},
                    "user": {"type": "string"},
                    "key": {"type": "string"},
                    "id": {"type": "string"}
                },
                "required": ["action"]
            }),
        )
    }

    fn permission(&self, input: &Value) -> Permission {
        match text(input, "action") {
            Some(action) if CONNECTION_READS.contains(&action) => Permission::Allow,
            _ => Permission::Ask,
        }
    }

    async fn run(&self, id: &str, input: Value, ctx: &po_tools::ToolContext) -> ToolOutcome {
        let action = text(&input, "action").unwrap_or("projects").to_owned();
        let done: Result<String, String> = match action.as_str() {
            "projects" => Ok(pretty(
                &crate::remote_project::all()
                    .into_iter()
                    .map(|(dir, spec)| json!({"address": spec.uri(), "protocol": spec.protocol.name(), "identity": spec.identity, "folder": dir.display().to_string()}))
                    .collect::<Vec<_>>(),
            )),
            "keys" => Ok(pretty(&po_remote::keys::list())),
            "identities" => Ok(pretty(&po_remote::identities::list())),
            "import_key" => match text(&input, "path") {
                None => Err("which file? (`path`)".into()),
                Some(path) => {
                    let path = ctx.workspace.resolve_for_read(path).map(|p| p.display().to_string()).unwrap_or_else(|_| path.to_owned());
                    match po_remote::keys::import_file(&path, text(&input, "label").unwrap_or(""), None) {
                        Ok(key) => Ok(format!("key added to Po's keychain: {} ({}, {})", key.label, key.kind, key.fingerprint)),
                        Err(po_remote::keys::ImportError::NeedPassphrase) => Err("this key is encrypted: the user adds it from the app (Remote project, Private key, From the PC), which asks for its passphrase".into()),
                        Err(e) => Err(e.to_string()),
                    }
                }
            },
            "save_identity" => match text(&input, "user") {
                None => Err("which user? (`user`)".into()),
                Some(user) => po_remote::identities::save(None, text(&input, "label").unwrap_or(""), user, text(&input, "key"), None)
                    .map(|i| format!("identity {} saved ({})", i.label, i.id))
                    .map_err(|e| if e.contains("key or a password") { format!("{e}: give a `key` of the keychain, or the user adds a password from the app") } else { e }),
            },
            "remove_key" => match text(&input, "id") {
                None => Err("which key? (`id`)".into()),
                Some(key) => po_remote::keys::remove(key).map(|()| "key removed from Po's keychain".into()),
            },
            "remove_identity" => match text(&input, "id") {
                None => Err("which identity? (`id`)".into()),
                Some(identity) => po_remote::identities::remove(identity).map(|()| "identity removed".into()),
            },
            other => Err(format!("unknown action {other}")),
        };
        answer(id, done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use po_tools::Tool;

    /// Looking is free; changing the PC is the user's call.
    #[test]
    fn only_looking_runs_without_asking() {
        assert_eq!(StudioTool.permission(&json!({"action": "workflows"})), Permission::Allow);
        assert_eq!(StudioTool.permission(&json!({"action": "install_comfy"})), Permission::Ask);
        // Installing is asked even in bypass; reading is not.
        assert!(StudioTool.always_ask(&json!({"action": "install_comfy"})));
        assert!(!StudioTool.always_ask(&json!({"action": "status"})));
        assert!(EnginesTool.always_ask(&json!({"action": "install"})) && EnginesTool.always_ask(&json!({"action": "model_download"})));
        assert_eq!(StudioTool.permission(&json!({"action": "remove_workflow", "name": "x"})), Permission::Ask);
        assert_eq!(EnginesTool.permission(&json!({"action": "list"})), Permission::Allow);
        assert_eq!(EnginesTool.permission(&json!({"action": "support_draft"})), Permission::Allow);
        assert_eq!(EnginesTool.permission(&json!({"action": "support_send"})), Permission::Ask);
        assert_eq!(EnginesTool.permission(&json!({"action": "model_download", "id": "x"})), Permission::Ask);
        assert_eq!(EnginesTool.permission(&json!({"action": "nonsense"})), Permission::Ask);
    }

    /// A workflow removed is moved aside, and no longer the default one.
    #[test]
    fn a_removed_workflow_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("w.json"), "{}").unwrap();
        let config = crate::video::VideoConfig { workflows_dir: dir.path().display().to_string(), ..Default::default() };
        assert!(remove_workflow(&config, "nope").is_err());
        assert!(remove_workflow(&config, "../w").is_err(), "only a workflow of the folder");
        remove_workflow(&config, "w").unwrap();
        assert!(!dir.path().join("w.json").exists());
        assert!(dir.path().join(".removed").join("w.json").exists());
    }
}
