//! Replaying a task with other models: while a pack's model does a subagent's task in place of
//! the session's, the user may ask for the same task to be done again, from the same starting
//! point, by other models - each in its own copy of the workspace. The session then waits for
//! them, the user compares, and the result kept is the one the session goes on with.
//!
//! The desk below is where the interface and the agent meet: the agent opens an offer when such a
//! task starts, the interface (`/replay`, from the keyboard or the phone) takes it up and chooses
//! the models, the agent waits for that choice once the task is done. One per process: a session
//! has one main agent.

use std::sync::{Mutex, OnceLock};

use tokio::sync::Notify;

use crate::pack::Role;

/// Models that may replay one task, besides the one that did it: four results compared at most,
/// what a question shows at a glance (see [`crate::question::MAX_OPTIONS`]).
pub const MAX_OTHERS: usize = crate::question::MAX_OPTIONS - 1;

/// A task that may be replayed, as the interface shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub call_id: String,
    pub role: Role,
    /// The model doing it.
    pub model: String,
    /// The user took it up: the session waits for the models to be chosen.
    pub accepted: bool,
    /// The models that can replay it, in the order shown.
    pub choices: Vec<String>,
    /// Those chosen so far.
    pub picked: Vec<String>,
    /// Run together when the cards hold them, else one after the other.
    pub parallel: bool,
    /// Where it stands once chosen.
    pub stage: Stage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// The first run works; nothing asked yet, or models being chosen.
    Open,
    /// The replays run: `done` of `total` finished.
    Running { done: usize, total: usize },
    /// The results wait for the user's choice.
    Comparing,
}

/// What the user decided about the models.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Replay with the models picked.
    Go,
    /// No replay: the session goes on with the first result.
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeskError {
    /// No task can be replayed now.
    NoOffer,
    /// Already as many models as can be compared.
    Full,
    /// Not a model offered.
    Unknown(String),
    /// No model picked.
    NonePicked,
}

impl std::fmt::Display for DeskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            DeskError::NoOffer => po_i18n::t!("replay.error.no_offer").to_owned(),
            DeskError::Full => po_i18n::t!("replay.error.full", max = MAX_OTHERS),
            DeskError::Unknown(model) => po_i18n::t!("replay.error.unknown", model = model),
            DeskError::NonePicked => po_i18n::t!("replay.error.none_picked").to_owned(),
        };
        f.write_str(&text)
    }
}

#[derive(Default)]
struct State {
    offer: Option<Offer>,
    verdict: Option<Verdict>,
}

#[derive(Default)]
pub struct Desk {
    state: Mutex<State>,
    changed: Notify,
}

static DESK: OnceLock<Desk> = OnceLock::new();

/// The process's desk.
pub fn desk() -> &'static Desk {
    DESK.get_or_init(Desk::default)
}

impl Desk {
    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let out = f(&mut self.state.lock().unwrap_or_else(|e| e.into_inner()));
        self.changed.notify_waiters();
        out
    }

    /// A task that may be replayed starts.
    pub fn open(&self, call_id: &str, role: Role, model: &str, choices: Vec<String>) {
        self.with(|s| {
            s.verdict = None;
            s.offer = Some(Offer {
                call_id: call_id.to_owned(),
                role,
                model: model.to_owned(),
                accepted: false,
                choices,
                picked: Vec::new(),
                parallel: false,
                stage: Stage::Open,
            });
        });
    }

    /// The offer as it stands.
    pub fn offer(&self) -> Option<Offer> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).offer.clone()
    }

    /// The user takes the offer up: the session will wait for the choice of models.
    pub fn accept(&self) -> Result<Offer, DeskError> {
        self.with(|s| {
            let offer = s.offer.as_mut().ok_or(DeskError::NoOffer)?;
            offer.accepted = true;
            Ok(offer.clone())
        })
    }

    /// A model picked, or no longer. Returns whether it is picked now.
    pub fn toggle(&self, model: &str) -> Result<bool, DeskError> {
        self.with(|s| {
            let offer = s.offer.as_mut().filter(|o| o.stage == Stage::Open).ok_or(DeskError::NoOffer)?;
            let Some(name) = offer.choices.iter().find(|c| c.eq_ignore_ascii_case(model)).cloned() else {
                return Err(DeskError::Unknown(model.to_owned()));
            };
            offer.accepted = true;
            if let Some(at) = offer.picked.iter().position(|p| *p == name) {
                offer.picked.remove(at);
                return Ok(false);
            }
            if offer.picked.len() >= MAX_OTHERS {
                return Err(DeskError::Full);
            }
            offer.picked.push(name);
            Ok(true)
        })
    }

    pub fn set_parallel(&self, parallel: bool) -> Result<(), DeskError> {
        self.with(|s| {
            let offer = s.offer.as_mut().filter(|o| o.stage == Stage::Open).ok_or(DeskError::NoOffer)?;
            offer.accepted = true;
            offer.parallel = parallel;
            Ok(())
        })
    }

    /// The user decides: replay with the models picked, or not at all.
    pub fn decide(&self, verdict: Verdict) -> Result<Offer, DeskError> {
        self.with(|s| {
            let offer = s.offer.as_mut().filter(|o| o.stage == Stage::Open).ok_or(DeskError::NoOffer)?;
            if verdict == Verdict::Go && offer.picked.is_empty() {
                return Err(DeskError::NonePicked);
            }
            offer.accepted = true;
            let shown = offer.clone();
            s.verdict = Some(verdict);
            Ok(shown)
        })
    }

    /// The first run is over. Returns whether the user took the offer up (the session then waits
    /// for [`Self::verdict`]); the offer goes otherwise.
    pub fn first_done(&self, call_id: &str) -> bool {
        self.with(|s| match &s.offer {
            Some(offer) if offer.call_id == call_id && (offer.accepted || s.verdict.is_some()) => true,
            Some(offer) if offer.call_id == call_id => {
                s.offer = None;
                false
            }
            _ => false,
        })
    }

    /// Waits for the user's decision on `call_id`'s offer. `Cancel` when the offer went.
    pub async fn verdict(&self, call_id: &str) -> Verdict {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
                match (&s.offer, s.verdict) {
                    (Some(offer), Some(verdict)) if offer.call_id == call_id => return verdict,
                    (Some(offer), _) if offer.call_id == call_id => {}
                    _ => return Verdict::Cancel,
                }
            }
            notified.await;
        }
    }

    /// The user already decided about `call_id`'s offer.
    pub fn decided(&self, call_id: &str) -> bool {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.verdict.is_some() && s.offer.as_ref().is_some_and(|o| o.call_id == call_id)
    }

    pub fn set_stage(&self, call_id: &str, stage: Stage) {
        self.with(|s| {
            if let Some(offer) = s.offer.as_mut().filter(|o| o.call_id == call_id) {
                offer.stage = stage;
            }
        });
    }

    /// The task is settled: the offer goes.
    pub fn close(&self, call_id: &str) {
        self.with(|s| {
            if s.offer.as_ref().is_some_and(|o| o.call_id == call_id) {
                s.offer = None;
                s.verdict = None;
            }
        });
    }

    /// The discreet line the interface shows while an offer stands; `None` otherwise.
    pub fn hint(&self) -> Option<String> {
        let offer = self.offer()?;
        Some(match offer.stage {
            Stage::Open if offer.accepted => po_i18n::t!("replay.hint.choosing").to_owned(),
            Stage::Open => po_i18n::t!("replay.hint.offer", model = offer.model, role = offer.role.label()),
            Stage::Running { done, total } => po_i18n::t!("replay.hint.running", done = done, total = total),
            Stage::Comparing => po_i18n::t!("replay.hint.comparing").to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_offer_taken_up_keeps_the_session_waiting_for_the_choice() {
        let desk = Desk::default();
        desk.open("c1", Role::Review, "gemma", vec!["qwen".into(), "granite".into(), "nemo".into(), "lfm".into()]);
        assert!(desk.hint().is_some_and(|h| h.contains("gemma")));
        assert_eq!(desk.toggle("QWEN"), Ok(true));
        assert_eq!(desk.toggle("granite"), Ok(true));
        assert_eq!(desk.toggle("nemo"), Ok(true));
        assert_eq!(desk.toggle("lfm"), Err(DeskError::Full));
        assert_eq!(desk.toggle("granite"), Ok(false), "touched again, no longer picked");
        assert_eq!(desk.toggle("other"), Err(DeskError::Unknown("other".into())));
        assert!(desk.first_done("c1"), "taken up: the session waits");
        let waiting = async { desk.verdict("c1").await };
        let deciding = async {
            tokio::task::yield_now().await;
            desk.decide(Verdict::Go).unwrap();
        };
        let (verdict, ()) = tokio::join!(waiting, deciding);
        assert_eq!(verdict, Verdict::Go);
        assert_eq!(desk.offer().unwrap().picked, vec!["qwen".to_owned(), "nemo".to_owned()]);
        desk.close("c1");
        assert!(desk.offer().is_none() && desk.hint().is_none());
    }

    #[tokio::test]
    async fn an_offer_not_taken_up_goes_with_the_task() {
        let desk = Desk::default();
        desk.open("c2", Role::Review, "gemma", vec!["qwen".into()]);
        assert!(!desk.first_done("c2"));
        assert!(desk.offer().is_none());
        assert_eq!(desk.verdict("c2").await, Verdict::Cancel);
        assert_eq!(desk.decide(Verdict::Go), Err(DeskError::NoOffer));
    }
}
