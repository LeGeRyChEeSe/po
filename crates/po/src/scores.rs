//! `/scores`: how reliable each model has been per kind of task (see
//! [`po_agent::reliability`]) - an overview table of every model and role, a ranking with bars
//! for one role, a model's detail; and the same figures for the phone.

use po_agent::pack::Role;
use po_agent::reliability::{self, Book, Ranked, Score, Tally};
use po_i18n::t;

use crate::commands::Reply;

/// Width of a score bar, in cells.
const BAR: usize = 12;

/// A bar of `value` out of 100, in eighths of a cell.
fn bar(value: u8) -> String {
    const PARTS: [char; 8] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];
    let eighths = (usize::from(value) * BAR * 8).div_ceil(100);
    let mut out = "█".repeat(eighths / 8);
    if !eighths.is_multiple_of(8) {
        out.push(PARTS[eighths % 8 - 1]);
    }
    let cells = out.chars().count();
    out.push_str(&"·".repeat(BAR.saturating_sub(cells)));
    out
}

/// The trend of the latest runs: the share with a result over a sliding window, as a sparkline.
pub fn trend(recent: &[bool]) -> String {
    const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    const WINDOW: usize = 5;
    if recent.len() < 2 {
        return String::new();
    }
    let window = WINDOW.min(recent.len());
    recent
        .windows(window)
        .map(|w| {
            let share = w.iter().filter(|ok| **ok).count() as f64 / w.len() as f64;
            LEVELS[((share * 7.0).round() as usize).min(7)]
        })
        .collect()
}

/// How sure, in one sign: ○ little seen, ◐ some, ● much.
fn sure(score: &Score) -> char {
    match score.confidence {
        reliability::Confidence::Low => '○',
        reliability::Confidence::Medium => '◐',
        reliability::Confidence::High => '●',
    }
}

/// What a tally rests on, in one line.
fn detail(tally: &Tally, score: &Score) -> String {
    let mut parts = vec![t!("scores.runs", done = tally.completed, runs = tally.runs)];
    if tally.calls > 0 {
        parts.push(t!("scores.calls", faults = tally.faults, calls = tally.calls));
    }
    if tally.wins + tally.losses > 0 {
        parts.push(t!("scores.votes", wins = tally.wins, losses = tally.losses));
    }
    parts.push(score.confidence.label().to_owned());
    parts.join(" · ")
}

fn role_of(text: &str) -> Option<Role> {
    Role::parse(text).or_else(|| Role::ALL.into_iter().find(|r| r.label().eq_ignore_ascii_case(text.trim())))
}

/// `/scores [role | model]`.
pub fn command(argument: &str, reply: &mut Reply) {
    let book = reliability::load();
    let argument = argument.trim();
    if book.is_empty() {
        reply.dim(t!("scores.empty"));
        return;
    }
    if argument.is_empty() {
        overview(&book, reply);
    } else if let Some(role) = role_of(argument) {
        ranking(&book, role, reply);
    } else {
        model(&book, argument, reply);
    }
}

/// Every model in every role: a table, one score per cell.
fn overview(book: &Book, reply: &mut Reply) {
    reply.section(t!("scores.title"));
    // A field per model: the interface aligns the names; the cells are as wide as their
    // heading, left-aligned (a line's leading spaces do not survive), a score fits in "100●".
    let heads: Vec<String> = Role::ALL.iter().map(|r| r.label().to_owned()).collect();
    let widths: Vec<usize> = heads.iter().map(|h| h.chars().count().max(4)).collect();
    let row = |cells: Vec<String>| {
        cells.iter().zip(&widths).map(|(c, w)| format!("{c:<w$}")).collect::<Vec<_>>().join("  ").trim_end().to_owned()
    };
    // Names padded to the longest: the interface caps its own key column.
    let name_width = book.values().map(|m| m.name.chars().count()).chain([t!("scores.model").chars().count()]).max().unwrap_or(0);
    reply.field(format!("{:<name_width$}", t!("scores.model")), row(heads.clone()));
    let mut rows: Vec<(u32, String, String)> = Vec::new();
    for model in book.values() {
        let mut best = 0u32;
        let cells = Role::ALL
            .iter()
            .map(|role| match model.roles.get(role.key()).and_then(reliability::score) {
                Some(score) => {
                    best = best.max(u32::from(score.value));
                    format!("{}{}", score.value, sure(&score))
                }
                None => "·".to_owned(),
            })
            .collect();
        rows.push((best, model.name.clone(), row(cells)));
    }
    rows.sort_by_key(|row| std::cmp::Reverse(row.0));
    for (_, name, cells) in rows {
        reply.field(format!("{name:<name_width$}"), cells);
    }
    reply.dim(t!("scores.legend"));
}

/// One role: the models ranked, a bar each, and what each score rests on.
fn ranking(book: &Book, role: Role, reply: &mut Reply) {
    let ranked = reliability::ranking(book, role);
    reply.section(t!("scores.role_title", role = role.label()));
    if ranked.is_empty() {
        reply.dim(t!("scores.role_empty"));
        return;
    }
    for Ranked { name, tally, score, .. } in &ranked {
        let trend = trend(&tally.recent);
        reply.item(
            name,
            format!(
                "{} {:>3} {}{}",
                bar(score.value),
                score.value,
                sure(score),
                if trend.is_empty() { String::new() } else { format!("   {trend}") }
            ),
        );
        reply.dim(format!("    {}", detail(tally, score)));
    }
    reply.dim(t!("scores.formula"));
}

/// One model: its score in each role, and what each rests on.
fn model(book: &Book, wanted: &str, reply: &mut Reply) {
    let key = reliability::model_key(wanted);
    let found = book.get(&key).map(|m| (key.clone(), m)).or_else(|| {
        let needle = wanted.to_lowercase();
        book.iter().find(|(k, _)| k.contains(&needle)).map(|(k, m)| (k.clone(), m))
    });
    let Some((_, entry)) = found else {
        reply.warn(t!("scores.unknown", what = wanted));
        return;
    };
    reply.section(entry.name.clone());
    for role in Role::ALL {
        let Some(tally) = entry.roles.get(role.key()) else { continue };
        let Some(score) = reliability::score(tally) else { continue };
        let trend = trend(&tally.recent);
        reply.item(
            role.label(),
            format!(
                "{} {:>3} {}{}",
                bar(score.value),
                score.value,
                sure(&score),
                if trend.is_empty() { String::new() } else { format!("   {trend}") }
            ),
        );
        reply.dim(format!("    {}", detail(tally, &score)));
    }
}

/// The figures for the phone.
pub fn infos() -> (Vec<po_wire::ReliabilityEntry>, Vec<String>, Vec<String>) {
    let book = reliability::load();
    let mut entries = Vec::new();
    for role in Role::ALL {
        for Ranked { name, tally, score, .. } in reliability::ranking(&book, role) {
            entries.push(po_wire::ReliabilityEntry {
                model: name,
                role: role.key().to_owned(),
                score: u32::from(score.value),
                confidence: score.confidence.key().to_owned(),
                runs: tally.runs,
                completed: tally.completed,
                calls: tally.calls,
                faults: tally.faults,
                wins: tally.wins,
                losses: tally.losses,
                recent: tally.recent,
            });
        }
    }
    let roles = Role::ALL.iter().map(|r| r.key().to_owned()).collect();
    let labels = Role::ALL.iter().map(|r| r.label().to_owned()).collect();
    (entries, roles, labels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_and_a_trend_read_at_a_glance() {
        assert_eq!(bar(0), "·".repeat(BAR));
        assert_eq!(bar(100), "█".repeat(BAR));
        assert_eq!(bar(50).chars().count(), BAR);
        assert!(bar(50).starts_with("██████"));
        assert_eq!(trend(&[true]), "", "one run is no trend");
        assert_eq!(trend(&[true, true, true, true, true, false, false, false, false, false]).chars().next(), Some('█'));
        assert_eq!(trend(&[true, true, true, true, true, false, false, false, false, false]).chars().last(), Some('▁'));
    }
}
