//! What starts the models of a session's pack (see `po_agent::pack`): `po load`, as the phone's
//! cockpit and the terminal do, beside the models loaded when the cards hold it without spilling
//! into the PC's memory, in their place otherwise. The session then gets the models served, by
//! the same discovery that finds them at its start.

use std::sync::Arc;

use async_trait::async_trait;
use po_agent::pack::{SwitchHow, Switched, Switcher};

/// One switch at a time: two loads at once would each judge the room as it was before the other.
pub struct PoSwitcher {
    lock: tokio::sync::Mutex<()>,
}

impl PoSwitcher {
    pub fn new() -> Arc<Self> {
        Arc::new(Self { lock: tokio::sync::Mutex::new(()) })
    }
}

/// A model's name as every list may write it: a llama.cpp server names it by its file's path, a
/// catalog by its file's name without `.gguf`.
pub(crate) fn key(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    file.strip_suffix(".gguf").or_else(|| file.strip_suffix(".GGUF")).unwrap_or(file).to_lowercase()
}

/// What to do for `model`, given the models loaded and whether it fits beside them.
pub(crate) fn decide(model: &str, loaded: &[String], fits_beside: bool) -> SwitchHow {
    if loaded.iter().any(|m| key(m) == key(model)) {
        SwitchHow::Already
    } else if loaded.is_empty() {
        SwitchHow::Fresh
    } else if fits_beside {
        SwitchHow::Beside
    } else {
        SwitchHow::Replaced
    }
}

async fn loaded_names() -> Vec<String> {
    crate::running::loaded().await.into_iter().flat_map(|m| [m.id, m.label]).collect()
}

/// Whether `model` can start beside the models loaded, on the cards alone.
async fn fits_beside(model: &str) -> bool {
    crate::model_catalog::choices().await.into_iter().find(|c| key(&c.id) == key(model)).is_some_and(|c| c.fits_beside)
}

/// Runs `po load` and waits for it: it ends once the model answers, or on a failure.
async fn load(model: &str, how: SwitchHow) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut args = vec!["load"];
    match how {
        SwitchHow::Beside => args.push("--beside"),
        SwitchHow::Replaced => args.push("--replace"),
        SwitchHow::Fresh | SwitchHow::Already => {}
    }
    // The session's own work: what the user started on the PC stays what they started.
    args.push("--for-session");
    args.push(model);
    let mut command = tokio::process::Command::new(exe);
    command.args(&args).env("PO_NO_UPDATE", "1").stdin(std::process::Stdio::null());
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    // Po's own output kept from it: the server it starts would hold it open, and `po -p … | tail`
    // never ended (2026-12-07).
    let child = po_local::spawn_detached(|| command.spawn()).map_err(|e| e.to_string())?;
    let output = child.wait_with_output().await.map_err(|e| e.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    Err(text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("po load failed").trim().to_owned())
}

#[async_trait]
impl Switcher for PoSwitcher {
    async fn how(&self, model: &str) -> SwitchHow {
        let loaded = loaded_names().await;
        let fits = !loaded.is_empty() && !loaded.iter().any(|m| key(m) == key(model)) && fits_beside(model).await;
        decide(model, &loaded, fits)
    }

    async fn ready(&self, model: &str) -> Result<Switched, String> {
        if let Some(hold) = po_local::hold::active() {
            return Err(format!("local engine is held ({})", hold.reason));
        }
        let _one = self.lock.lock().await;
        // Being started already (from the phone, another session): waited for, not started twice.
        if crate::follow::wait(model).await.is_err() {
            return Err(po_i18n::t!("setup.load_cancelled").to_owned());
        }
        let how = self.how(model).await;
        let before: Vec<String> = crate::config::discover_local().await.into_iter().map(|m| m.spec.id).collect();
        if how != SwitchHow::Already {
            load(model, how).await?;
        }
        let served = crate::config::discover_local().await;
        let Some(id) = served.iter().find(|m| key(&m.spec.id) == key(model)).map(|m| m.spec.id.clone()) else {
            return Err(po_i18n::t!("running.not_loaded", id = model).to_owned());
        };
        let gone = before.into_iter().filter(|b| !served.iter().any(|m| m.spec.id == *b)).collect();
        let added = served.iter().map(|m| (m.spec.clone(), crate::chat::build_provider(m))).collect();
        Ok(Switched { id, added, gone, how })
    }

    async fn loaded(&self, models: &[String]) -> Vec<String> {
        let loaded = loaded_names().await;
        models.iter().filter(|m| loaded.iter().any(|l| key(l) == key(m))).cloned().collect()
    }

    async fn choices(&self) -> Vec<String> {
        crate::model_catalog::choices().await.into_iter().map(|c| c.id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_started_alone_beside_or_in_place_of_the_others() {
        let loaded = vec!["D:\\Models\\Qwen3.5-4B-Q4_K_M.gguf".to_owned(), "qwen3.8-flash-next-iq3_xxs".to_owned()];
        assert_eq!(decide("qwen3.5-4b-q4_k_m", &loaded, false), SwitchHow::Already, "named by its path, found by its name");
        assert_eq!(decide("Qwen3.8-Flash-Next-IQ3_XXS", &loaded, true), SwitchHow::Already);
        assert_eq!(decide("other", &[], false), SwitchHow::Fresh);
        assert_eq!(decide("other", &loaded, true), SwitchHow::Beside);
        assert_eq!(decide("other", &loaded, false), SwitchHow::Replaced);
    }
}
