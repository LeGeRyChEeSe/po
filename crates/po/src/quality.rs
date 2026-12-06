//! A short check of a model's answers: questions with one right answer each, asked at temperature
//! 0 with its thinking off, and facts to find back in a long text (what a smaller cache or a new
//! engine build damages first). Not a benchmark of the model: the same questions asked of the
//! same model under two settings, or two engine builds, tell whether one answers worse.

use po_wire::QualityScore;

/// One question: what is asked, the right answer, and its name when it is missed.
struct Question {
    name: &'static str,
    prompt: &'static str,
    answer: &'static str,
}

const QUESTIONS: &[Question] = &[
    Question { name: "multiplication", prompt: "What is 47 * 23? Reply with the number only.", answer: "1081" },
    Question { name: "seconds", prompt: "How many seconds are there in 3 hours? Reply with the number only.", answer: "10800" },
    Question { name: "python", prompt: "What does this Python code print?\n\nx = [3, 1, 4, 1, 5, 9]\nprint(sorted(x)[-2] + len(x))\n\nReply with the printed value only.", answer: "11" },
    Question { name: "json", prompt: "In this JSON, what is the value of \"port\"?\n\n{\"host\": \"10.0.0.2\", \"port\": 18090, \"tls\": false, \"retries\": 3}\n\nReply with the value only.", answer: "18090" },
    Question { name: "days", prompt: "Today is Tuesday. What day of the week is it 10 days from today? Reply with one word.", answer: "friday" },
    Question { name: "sort", prompt: "Sort these words alphabetically: pear, apple, fig, banana. Reply with the words separated by commas, nothing else.", answer: "apple,banana,fig,pear" },
    Question { name: "capital", prompt: "What is the capital city of Australia? Reply with one word.", answer: "canberra" },
    Question { name: "logic", prompt: "Alice is taller than Bob. Bob is taller than Carol. Who is the shortest? Reply with the name only.", answer: "carol" },
    Question { name: "rust", prompt: "In Rust, what is the value of `(7u8).pow(2) % 10`? Reply with the number only.", answer: "9" },
    Question { name: "count", prompt: "How many letters are in the word \"engine\"? Reply with the number only.", answer: "6" },
];

/// The two facts hidden in a long text, and what is asked of each.
const NEEDLES: &[(&str, &str, &str)] = &[
    ("needle-start", "The blue key of the archive is 4821.", "4821"),
    ("needle-end", "The red key of the archive is 9055.", "9055"),
];

/// The numbers of a text in order, thousands written apart read whole ("10,800", "10 800").
fn numbers(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut current = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() {
            current.push(c);
        } else if matches!(c, ',' | ' ' | '\u{202f}' | '\u{a0}')
            && !current.is_empty()
            && chars.get(i + 1..i + 4).is_some_and(|next| next.iter().all(char::is_ascii_digit))
            && !chars.get(i + 4).is_some_and(char::is_ascii_digit)
        {
            // A group of three after a separator: the same number.
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
        i += 1;
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Whether `reply` ends on `answer` (many models work it out before answering, "the number only"
/// asked or not): its last number, the words in order, or the word near its end.
fn right(reply: &str, answer: &str) -> bool {
    let reply = reply.rsplit("</think>").next().unwrap_or(reply).to_lowercase();
    if answer.chars().all(|c| c.is_ascii_digit()) {
        return numbers(&reply).last().map(String::as_str) == Some(answer);
    }
    if answer.contains(',') {
        let squeezed: String = reply.chars().filter(|c| c.is_alphanumeric() || *c == ',').collect();
        return squeezed.contains(answer);
    }
    let words: Vec<&str> = reply.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    words.iter().rev().take(12).any(|w| *w == answer)
}

/// Asks every question of the model served on `port`, then the long text (about 10k tokens).
pub async fn probe(port: u16) -> Result<QualityScore, String> {
    let client = reqwest::Client::new();
    let mut score = QualityScore::default();
    // A question the server fails on (an error, a crash on the long text) is a missed one, not
    // the end of the check; no answer at all is an error.
    let mut answered = 0;
    for q in QUESTIONS {
        // Room to work it out: an answer cut before its end is not a wrong one.
        let reply = crate::bench::ask(&client, port, q.prompt, 384).await;
        score.total += 1;
        answered += usize::from(reply.is_ok());
        if reply.is_ok_and(|r| right(&r.text, q.answer)) {
            score.right += 1;
        } else {
            score.missed.push(q.name.to_owned());
        }
    }
    if answered == 0 {
        return Err(po_i18n::t!("optimize.no_answer").to_owned());
    }
    // The facts near the start and near the end of a long text, asked one at a time.
    let haystack = format!("{}\n{}\n{}\n{}\n{}", crate::bench::slice(400, 0), NEEDLES[0].1, crate::bench::slice(9_000, 3_000), NEEDLES[1].1, crate::bench::slice(400, 60_000));
    for (name, fact, answer) in NEEDLES {
        let what = fact.split(" is ").next().unwrap_or(fact).to_lowercase();
        let prompt = format!("{haystack}\n\nIn the text above, what is {what}? Reply with the number only.");
        let reply = crate::bench::ask(&client, port, &prompt, 64).await;
        score.total += 1;
        if reply.is_ok_and(|r| right(&r.text, answer)) {
            score.right += 1;
        } else {
            score.missed.push((*name).to_owned());
        }
    }
    Ok(score)
}

/// Whether `new` answers worse than `reference`: two questions more missed, or a fact of the long
/// text lost (one question may flip between two runs; a fact found is found).
pub fn worse(new: &QualityScore, reference: &QualityScore) -> bool {
    let lost_needle = new.missed.iter().any(|m| m.starts_with("needle") && !reference.missed.contains(m));
    new.right + 1 < reference.right || lost_needle
}

/// "11/12" and what was missed.
pub fn text(q: &QualityScore) -> String {
    if q.missed.is_empty() { format!("{}/{}", q.right, q.total) } else { format!("{}/{} ({})", q.right, q.total, q.missed.join(", ")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read_as_a_person_would() {
        assert!(right("1081", "1081"));
        assert!(right("40*23 = 920, 7*23 = 161, so 920 + 161 = 1081.", "1081"));
        assert!(!right("1081? No: 1080", "1081"));
        assert!(right("3 hours = 3 x 3600 = 10,800 seconds", "10800"));
        assert!(right("3 x 3,600 = 10 800", "10800"));
        assert!(right("Tuesday + 10 days: 10 mod 7 = 3, Tuesday + 3 = **Friday**", "friday"));
        assert!(right("The answer is **1081**.", "1081"));
        assert!(!right("10810", "1081"));
        assert!(right("<think>hmm 1080</think>1081", "1081"));
        assert!(!right("<think>1081?</think>1080", "1081"));
        assert!(right("Friday.", "friday"));
        assert!(!right("Fridays", "friday"));
        assert!(right("apple, banana, fig, pear", "apple,banana,fig,pear"));
        assert!(!right("apple, fig, banana, pear", "apple,banana,fig,pear"));
    }

    #[test]
    fn worse_is_two_questions_more_missed_or_a_fact_lost() {
        let q = |right: u32, missed: &[&str]| QualityScore { right, total: 12, missed: missed.iter().map(|m| (*m).to_owned()).collect() };
        assert!(!worse(&q(10, &["a", "b"]), &q(11, &["a"])), "one flip");
        assert!(worse(&q(9, &["a", "b", "c"]), &q(11, &["a"])));
        assert!(worse(&q(11, &["needle-end"]), &q(11, &["a"])), "a fact lost");
        assert!(!worse(&q(11, &["needle-end"]), &q(11, &["needle-end"])), "lost before too");
    }
}
