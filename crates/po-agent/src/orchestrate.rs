//! Fixed orchestration schemes, run by Po itself (never a script the model writes): the model
//! names the scheme and the goal, Po runs the subagents, in parallel within each server's slots,
//! and hands back one report.
//!
//! - `review`: finders, one per angle (correctness, security, edge cases...), each reporting the
//!   defects it can show; then each defect handed to a verifier told to refute it. Only those
//!   that survive are reported - a plausible but wrong finding does not reach the user.
//! - `compare`: several independent approaches to one problem, each from its own angle, then a
//!   judge that picks one and says what to take from the others.
//! - `sweep`: rounds of search, each told what was found already, until a round finds nothing
//!   new (or the rounds allowed are spent) - what one search misses, the next finds.

use po_core::ToolSpec;
use serde_json::{Value, json};

pub const TOOL: &str = "orchestrate";

/// Verified at most, in one review: the rest is listed as not verified, never dropped silently.
pub const MAX_VERIFIED: usize = 12;
/// Rounds of a sweep at most.
pub const MAX_ROUNDS: usize = 5;

pub fn spec() -> ToolSpec {
    ToolSpec::new(
        TOOL,
        "Runs a fixed orchestration of subagents for you, and returns one report:\n\
         - review: finders look at the goal from several angles, then every defect found is handed to a \
           verifier told to refute it; only the confirmed ones come back (use it to review a change, a \
           file, a design before saying it is right);\n\
         - compare: several independent approaches to a problem, then a judge picks one (use it when \
           the solution space is wide);\n\
         - sweep: rounds of search until one finds nothing new (use it to list every place, every \
           case, every occurrence).\n\
         Describe the goal completely (files, what to look at): the subagents do not see the conversation.",
        json!({
            "type": "object",
            "properties": {
                "pattern": {"type": "string", "enum": ["review", "compare", "sweep"]},
                "goal": {"type": "string", "description": "Complete, self-contained description of what to review, solve or find"},
                "angles": {"type": "array", "items": {"type": "string"}, "description": "review: the angles (default: correctness, security, edge cases); compare: the approaches' angles (default: simplest, most robust, fastest)"}
            },
            "required": ["pattern", "goal"]
        }),
    )
}

/// The angles asked, or the scheme's own.
pub fn angles(input: &Value, pattern: &str) -> Vec<String> {
    let asked: Vec<String> = input["angles"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect())
        .unwrap_or_default();
    if !asked.is_empty() {
        return asked.into_iter().take(5).collect();
    }
    let defaults: &[&str] = match pattern {
        "compare" => &["the simplest that works", "the most robust (errors, edge cases)", "the fastest to run"],
        _ => &["correctness (wrong results, crashes, broken invariants)", "security (injection, secrets, permissions)", "edge cases (empty, huge, concurrent, failing inputs)"],
    };
    defaults.iter().map(|s| (*s).to_owned()).collect()
}

pub fn finder_task(goal: &str, angle: &str) -> String {
    format!(
        "Review the following, through one angle only: {angle}.\n\n{goal}\n\n\
         Read the code itself. Report only real defects you can show with a concrete scenario, one per line, \
         exactly in this form:\nFINDING: <file:line or place> | <what is wrong> | <scenario that shows it>\n\
         No other line starting with FINDING. If you find nothing real, write: FINDING: none"
    )
}

pub fn verifier_task(goal: &str, finding: &str) -> String {
    format!(
        "Someone reported this defect while reviewing the following. Try hard to REFUTE it by reading the \
         actual code (callers, guards, other branches). Default to refuted when the scenario cannot happen as \
         described.\n\nWhat was reviewed:\n{goal}\n\nReported defect:\n{finding}\n\n\
         Your first line must be exactly `VERDICT: real` or `VERDICT: refuted`, then the reason in a few lines, \
         and if real, the fix."
    )
}

pub fn approach_task(goal: &str, angle: &str) -> String {
    format!(
        "Propose a solution to the following problem, aiming for {angle}. Do not change any file: describe \
         the solution precisely (steps, code where it matters), its costs and its risks.\n\n{goal}"
    )
}

pub fn judge_task(goal: &str, proposals: &[(String, String)]) -> String {
    let mut text = format!("Several solutions were proposed to this problem:\n\n{goal}\n");
    for (i, (angle, proposal)) in proposals.iter().enumerate() {
        text.push_str(&format!("\n--- Solution {} (aiming for {angle}) ---\n{proposal}\n", i + 1));
    }
    text.push_str(
        "\nJudge them on correctness first, then simplicity, then cost. Name the best one (`CHOSEN: <number>`), \
         say why in a few lines, and list what is worth taking from the others.",
    );
    text
}

pub fn sweep_task(goal: &str, found: &[String]) -> String {
    let mut text = format!(
        "Find every item asked below. Search thoroughly (several ways: by name, by content, by usage).\n\n{goal}\n\n\
         Report each item on its own line, exactly: ITEM: <item>\n"
    );
    if found.is_empty() {
        text.push_str("Nothing was found yet.");
    } else {
        text.push_str("Already found (do not report them again; look for what is MISSING):\n");
        for f in found {
            text.push_str(&format!("- {f}\n"));
        }
        text.push_str("If you find nothing new, write: ITEM: none");
    }
    text
}

/// The lines `PREFIX: ...` of a subagent's report, `none` left out, duplicates merged.
pub fn tagged(report: &str, prefix: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in report.lines() {
        let line = line.trim().trim_start_matches(['-', '*', ' ']);
        let Some(rest) = line.strip_prefix(prefix).and_then(|r| r.strip_prefix(':')) else { continue };
        let rest = rest.trim();
        if rest.is_empty() || rest.eq_ignore_ascii_case("none") || rest.eq_ignore_ascii_case("none.") {
            continue;
        }
        if !out.iter().any(|o| same_item(o, rest)) {
            out.push(rest.to_owned());
        }
    }
    out
}

/// Two items alike: the same text, case and spaces aside, or the same place (`file:line |`).
fn same_item(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let place = |s: &str| s.split('|').next().map(norm).filter(|p| p.contains(':'));
    norm(a) == norm(b) || (place(a).is_some() && place(a) == place(b))
}

/// Whether a verifier confirmed the defect (its first `VERDICT:` line says `real`).
pub fn confirmed(report: &str) -> bool {
    report
        .lines()
        .find_map(|l| l.trim().trim_start_matches(['*', '`']).strip_prefix("VERDICT:").map(|v| v.trim().to_lowercase()))
        .is_some_and(|v| v.starts_with("real"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_read_line_by_line() {
        let report = "Looking...\nFINDING: src/a.rs:10 | off by one | len 0\n- FINDING: src/a.rs:10 | same place | other words\nFINDING: none\nFINDING: src/b.rs:3 | leak | never closed";
        assert_eq!(tagged(report, "FINDING").len(), 2, "same place merged, none left out");
        assert!(tagged("FINDING: none", "FINDING").is_empty());
        assert_eq!(tagged("ITEM: a\nITEM: A\nITEM: b", "ITEM"), ["a", "b"]);
        assert!(confirmed("VERDICT: real\nbecause"));
        assert!(confirmed("**VERDICT: Real**"));
        assert!(!confirmed("VERDICT: refuted\nthe guard at line 3"));
        assert!(!confirmed("no verdict"));
    }

    #[test]
    fn angles_default_by_scheme() {
        assert_eq!(angles(&json!({}), "review").len(), 3);
        assert!(angles(&json!({}), "compare")[0].contains("simplest"));
        assert_eq!(angles(&json!({"angles": ["perf", " "]}), "review"), ["perf"]);
    }
}
