//! What a turn changed, to undo it (`/rewind`): before `write` or `edit` touches a file, its
//! content as it was when the turn began is kept (once per turn and file), with where the
//! conversation stood. Undoing a turn puts the files back and tells where to cut the
//! conversation. What the shell changes is not seen: said when undoing.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::remote::Remote;

/// A file as a turn found it: its path, its content (`None`: it did not exist), and the machine
/// it is on when not this one.
type Kept = (PathBuf, Option<Vec<u8>>, Option<Arc<Remote>>);

/// Turns kept, the most recent last.
const KEEP_TURNS: usize = 20;
/// A bigger file is not kept (undoing it is then refused for that file, and said).
const MAX_FILE: u64 = 5 * 1024 * 1024;

#[derive(Debug, Default)]
struct Turn {
    /// Messages in the conversation when the turn began.
    messages: usize,
    /// Each file the turn changed, with its content before (`None`: it did not exist), and the
    /// machine it is on when it is not this one.
    files: Vec<Kept>,
    /// Files too big to keep.
    skipped: Vec<PathBuf>,
}

/// The turns kept, the most recent last. One for the whole process (see the functions below);
/// a test makes its own, out of reach of the other tests' writes.
#[derive(Debug, Default)]
pub struct Checkpoints {
    turns: Vec<Turn>,
}

static TURNS: std::sync::Mutex<Checkpoints> =
    std::sync::Mutex::new(Checkpoints { turns: Vec::new() });

fn global() -> std::sync::MutexGuard<'static, Checkpoints> {
    TURNS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A turn begins, the conversation holding `messages` messages.
pub fn begin_turn(messages: usize) {
    global().begin_turn(messages);
}

/// Folders whose files a turn does not keep: the copies a replay works in (see
/// [`crate::replica`]), thrown away after it - undoing the turn must not write them again.
static APART: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Files under `root` are no longer kept (`apart`), or kept again.
pub fn set_apart(root: &Path, apart: bool) {
    let mut list = APART.lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|r| r != root);
    if apart {
        list.push(root.to_path_buf());
    }
}

/// `path` is about to change: its content now is kept, if it is the first change this turn.
pub fn remember(path: &Path) {
    if APART.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|root| path.starts_with(root)) {
        return;
    }
    global().remember(path);
}

/// A file of a remote project is about to change; `before` is its content now (`None`: it does
/// not exist), read through the connection.
pub fn remember_remote(remote: Arc<Remote>, path: String, before: Option<Vec<u8>>) {
    global().remember_remote(remote, path, before);
}

/// Undoes the last `n` turns: their files as they were before the first of them. `None` when
/// no turn is kept.
pub fn rewind(n: usize) -> Option<Rewound> {
    global().rewind(n)
}

/// How many turns can be undone.
pub fn turns_kept() -> usize {
    global().turns.len()
}

/// Undoes every turn that began with the conversation holding `messages` messages or more: the
/// files as they were before the first of them. `None` when no such turn is kept.
pub fn rewind_since(messages: usize) -> Option<Rewound> {
    let mut all = global();
    let n = all.turns.iter().filter(|t| t.messages >= messages).count();
    if n == 0 { None } else { all.rewind(n) }
}

/// Forgets the turns from that point on without touching any file: the conversation goes back,
/// what was done stays (and is no longer undone by a later rewind).
pub fn forget_since(messages: usize) {
    global().turns.retain(|t| t.messages < messages);
}

impl Checkpoints {
    pub fn begin_turn(&mut self, messages: usize) {
        self.turns.push(Turn {
            messages,
            ..Turn::default()
        });
        let excess = self.turns.len().saturating_sub(KEEP_TURNS);
        self.turns.drain(..excess);
    }

    pub fn remember(&mut self, path: &Path) {
        let Some(turn) = self.turns.last_mut() else {
            return;
        };
        if turn.files.iter().any(|(p, _, _)| p == path) || turn.skipped.iter().any(|p| p == path) {
            return;
        }
        match std::fs::metadata(path) {
            Ok(meta) if meta.len() > MAX_FILE => turn.skipped.push(path.to_path_buf()),
            Ok(_) => match std::fs::read(path) {
                Ok(bytes) => turn.files.push((path.to_path_buf(), Some(bytes), None)),
                Err(_) => turn.skipped.push(path.to_path_buf()),
            },
            Err(_) => turn.files.push((path.to_path_buf(), None, None)),
        }
    }

    pub fn remember_remote(&mut self, remote: Arc<Remote>, path: String, before: Option<Vec<u8>>) {
        let Some(turn) = self.turns.last_mut() else {
            return;
        };
        let path = PathBuf::from(path);
        if turn.files.iter().any(|(p, _, _)| *p == path) || turn.skipped.contains(&path) {
            return;
        }
        if before.as_ref().is_some_and(|b| b.len() as u64 > MAX_FILE) {
            turn.skipped.push(path);
        } else {
            turn.files.push((path, before, Some(remote)));
        }
    }
}

/// What undoing gave back.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rewound {
    /// Turns undone.
    pub turns: usize,
    /// Where to cut the conversation: the messages it held when the first undone turn began.
    pub messages: usize,
    /// Files put back as they were, and files removed (created by those turns).
    pub restored: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
    /// Files that could not be put back (too big to keep, or the write failed).
    pub failed: Vec<PathBuf>,
}

impl Checkpoints {
    pub fn rewind(&mut self, n: usize) -> Option<Rewound> {
        let turns = &mut self.turns;
        if turns.is_empty() {
            return None;
        }
        let n = n.clamp(1, turns.len());
        let from = turns.len() - n;
        let undone: Vec<Turn> = turns.drain(from..).collect();
        let mut out = Rewound {
            turns: n,
            messages: undone.first().map_or(0, |t| t.messages),
            ..Rewound::default()
        };
        // From the latest turn back to the oldest: what each file was before the oldest turn wins.
        let mut before: Vec<Kept> = Vec::new();
        for turn in undone.iter().rev() {
            for (path, content, remote) in &turn.files {
                before.retain(|(p, _, _)| p != path);
                before.push((path.clone(), content.clone(), remote.clone()));
            }
            out.failed.extend(turn.skipped.iter().cloned());
        }
        for (path, content, remote) in before {
            if let Some(remote) = remote {
                let at = path.to_string_lossy().replace('\\', "/");
                let existed = content.is_some();
                let done = remote.blocking(move |r| {
                    Box::pin(async move {
                        match content {
                            Some(bytes) => r.write(&at, &bytes).await,
                            None => r.remove(&at).await,
                        }
                    })
                });
                match (done, existed) {
                    (Some(Ok(())), true) => out.restored.push(path),
                    (Some(Ok(())), false) => out.removed.push(path),
                    _ => out.failed.push(path),
                }
                continue;
            }
            match content {
                Some(bytes) => match std::fs::write(&path, bytes) {
                    Ok(()) => out.restored.push(path),
                    Err(_) => out.failed.push(path),
                },
                None => match std::fs::remove_file(&path) {
                    Ok(()) => out.removed.push(path),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => out.failed.push(path),
                },
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn going_back_to_a_message_undoes_the_turns_after_it_only() {
        let mut c = Checkpoints::default();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "v1").unwrap();
        c.begin_turn(0);
        c.remember(&file);
        std::fs::write(&file, "v2").unwrap();
        c.begin_turn(4);
        c.remember(&file);
        std::fs::write(&file, "v3").unwrap();
        // Back to the message at 4: only the second turn is undone.
        let n = c.turns.iter().filter(|t| t.messages >= 4).count();
        let done = c.rewind(n).unwrap();
        assert_eq!(done.messages, 4);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "v2");
        assert_eq!(c.turns.len(), 1, "the first turn can still be undone");
    }

    use super::*;

    #[test]
    fn undoing_turns_puts_files_back_as_they_were_and_says_where_the_conversation_stood() {
        let mut c = Checkpoints::default();
        let dir = tempfile::tempdir().unwrap();
        let kept = dir.path().join("main.rs");
        let created = dir.path().join("new.rs");
        std::fs::write(&kept, "v1").unwrap();

        c.begin_turn(4);
        c.remember(&kept);
        std::fs::write(&kept, "v2").unwrap();
        c.remember(&kept);
        std::fs::write(&kept, "v3").unwrap();

        c.begin_turn(9);
        c.remember(&kept);
        std::fs::write(&kept, "v4").unwrap();
        c.remember(&created);
        std::fs::write(&created, "new").unwrap();
        assert_eq!(c.turns.len(), 2);

        let one = c.rewind(1).unwrap();
        assert_eq!((one.turns, one.messages), (1, 9));
        assert_eq!(
            std::fs::read_to_string(&kept).unwrap(),
            "v3",
            "back to before the last turn"
        );
        assert!(!created.exists(), "a file the turn created goes");

        let other = c.rewind(5).unwrap();
        assert_eq!((other.turns, other.messages), (1, 4), "only what is kept");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "v1");
        assert!(c.rewind(1).is_none());
    }
}
