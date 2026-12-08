//! A short check of a model's answers: questions with one right answer each, asked at temperature
//! 0 with its thinking off, and facts to find back in a long text (what a smaller cache or a new
//! engine build damages first), then a paragraph to copy word for word after a long text and a
//! long answer to write (spelling and repetitions: what a setting that changes the experts a
//! word goes through damages first, 2026-12-08). Not a benchmark of the model: the same questions asked of the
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

/// A paragraph to copy as it is: accents, apostrophes, numbers, words a model may "correct".
const COPY: &str = "Le cache d'experts garde sur la carte graphique les parties du modèle qu'on utilise le plus souvent. \
Quand une requête arrive, le moteur vérifie d'abord si l'expert demandé est déjà présent ; sinon, il le lit en mémoire vive, \
ce qui coûte quelques millisecondes. Après 4 821 requêtes, la proportion d'experts trouvés atteignait 72 %, \
mais elle dépendait beaucoup du sujet : les questions de géographie, d'orthographe ou de cuisine sollicitaient \
des experts différents de ceux du code. Il faudrait réécrire régulièrement le profil appris, sans pour autant oublier \
les habitudes anciennes, afin que les conversations à venir bénéficient elles aussi de cet apprentissage.";

/// What is asked for the long written answer.
const ESSAY: &str = "Explique en français, en environ 400 mots et en plusieurs paragraphes, comment un navigateur web affiche une page, \
de la saisie de l'adresse jusqu'à l'affichage. Écris un texte suivi, sans liste ni titre.";

/// Words of a text as they are compared: punctuation around them left out, case kept.
fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_owned()).filter(|w| !w.is_empty()).collect()
}

/// How many words of `copy` differ from `source`: changed, missing or added (edit distance in words).
fn copy_errors(source: &str, copy: &str) -> u32 {
    let (a, b) = (words(source), words(copy));
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut diagonal = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let up = row[j];
            row[j] = if a[i - 1] == b[j - 1] { diagonal } else { 1 + diagonal.min(up).min(row[j - 1]) };
            diagonal = up;
        }
    }
    row[b.len()] as u32
}

/// The share of a text's 4-word runs that come again, in percent (0: none repeated).
fn repeats(text: &str) -> f32 {
    let w: Vec<String> = words(text).into_iter().map(|w| w.to_lowercase()).collect();
    if w.len() < 8 {
        return 0.0;
    }
    let runs: Vec<&[String]> = w.windows(4).collect();
    let distinct: std::collections::HashSet<&[String]> = runs.iter().copied().collect();
    let share = 100.0 * (runs.len() - distinct.len()) as f32 / runs.len() as f32;
    (share * 10.0).round() / 10.0
}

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
    // The paragraph copied after the long text: the answer only, a reply that failed is all wrong.
    let prompt = format!("{haystack}\n\nIgnore le texte ci-dessus. Recopie exactement le paragraphe suivant, mot pour mot, sans rien corriger ni ajouter :\n\n{COPY}");
    let copied = crate::bench::ask(&client, port, &prompt, 400).await.map(|r| r.text).unwrap_or_default();
    score.copy_errors = Some(copy_errors(COPY, copied.rsplit("</think>").next().unwrap_or(&copied)));
    let essay = crate::bench::ask(&client, port, ESSAY, 900).await.map(|r| r.text).unwrap_or_default();
    score.repeats = Some(repeats(essay.rsplit("</think>").next().unwrap_or(&essay)));
    Ok(score)
}

/// A picture with one right answer: its left half red, its right half blue, as PNG.
fn test_picture() -> Vec<u8> {
    let picture = image::RgbImage::from_fn(320, 200, |x, _| if x < 160 { image::Rgb([220, 20, 20]) } else { image::Rgb([20, 40, 220]) });
    let mut png = std::io::Cursor::new(Vec::new());
    let _ = picture.write_to(&mut png, image::ImageFormat::Png);
    png.into_inner()
}

/// Whether a reply names red then blue (in French or English).
fn colours_right(reply: &str) -> bool {
    let reply = reply.rsplit("</think>").next().unwrap_or(reply).to_lowercase();
    let at = |words: &[&str]| words.iter().filter_map(|w| reply.find(w)).min();
    matches!((at(&["rouge", "red"]), at(&["bleu", "blue"])), (Some(r), Some(b)) if r < b)
}

/// The model served on `port` reads a picture: the seconds its answer took (the reader started
/// once before, as it is in use), and whether it was right. An error when it cannot read pictures.
pub async fn picture_probe(port: u16) -> Result<(f64, bool), String> {
    use base64::Engine;
    let url = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(test_picture()));
    let client = reqwest::Client::new();
    let ask = || async {
        let body = serde_json::json!({
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": "Quelles sont les deux couleurs de cette image, de gauche à droite ? Réponds par deux mots."},
                {"type": "image_url", "image_url": {"url": url}}
            ]}],
            "max_tokens": 48, "temperature": 0, "reasoning_effort": "off",
            "chat_template_kwargs": {"enable_thinking": false}, "cache_prompt": false, "stream": false,
        });
        let started = std::time::Instant::now();
        let reply: serde_json::Value = client
            .post(format!("http://127.0.0.1:{port}/v1/chat/completions"))
            .json(&body)
            .timeout(std::time::Duration::from_secs(600))
            .send()
            .await
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        let text = reply["choices"][0]["message"]["content"].as_str().map(str::to_owned);
        text.map(|t| (started.elapsed().as_secs_f64(), t)).ok_or_else(|| reply["error"]["message"].as_str().unwrap_or("no answer").to_owned())
    };
    // The first one starts the reader (an on-demand reader starts with the first picture).
    ask().await?;
    let (seconds, text) = ask().await?;
    Ok(((seconds * 10.0).round() / 10.0, colours_right(&text)))
}

/// Whether `new` answers worse than `reference`: two questions more missed, or a fact of the long
/// text lost (one question may flip between two runs; a fact found is found).
pub fn worse(new: &QualityScore, reference: &QualityScore) -> bool {
    let lost_needle = new.missed.iter().any(|m| m.starts_with("needle") && !reference.missed.contains(m));
    // A word may flip between two runs; two more wrong is a setting that writes worse.
    let misspells = matches!((new.copy_errors, reference.copy_errors), (Some(n), Some(r)) if n > r + 1);
    // Repetitions: five points more of the answer said again.
    let repeats = matches!((new.repeats, reference.repeats), (Some(n), Some(r)) if n > r + 5.0);
    new.right + 1 < reference.right || lost_needle || misspells || repeats
}

/// "11/12" and what was missed.
pub fn text(q: &QualityScore) -> String {
    let mut out = if q.missed.is_empty() { format!("{}/{}", q.right, q.total) } else { format!("{}/{} ({})", q.right, q.total, q.missed.join(", ")) };
    if let Some(errors) = q.copy_errors {
        out.push_str(&po_i18n::t!("quality.copy_errors", n = errors));
    }
    if let Some(share) = q.repeats {
        out.push_str(&po_i18n::t!("quality.repeats", share = format!("{share:.0}")));
    }
    out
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
        let q = |right: u32, missed: &[&str]| QualityScore { right, total: 12, missed: missed.iter().map(|m| (*m).to_owned()).collect(), ..Default::default() };
        assert!(!worse(&q(10, &["a", "b"]), &q(11, &["a"])), "one flip");
        assert!(worse(&q(9, &["a", "b", "c"]), &q(11, &["a"])));
        assert!(worse(&q(11, &["needle-end"]), &q(11, &["a"])), "a fact lost");
        assert!(!worse(&q(11, &["needle-end"]), &q(11, &["needle-end"])), "lost before too");
    }

    #[test]
    fn a_copy_is_judged_by_its_wrong_words_and_an_answer_by_what_it_says_again() {
        assert_eq!(copy_errors(COPY, COPY), 0);
        assert_eq!(copy_errors(COPY, &format!("« {COPY} »")), 0, "quotes around it are not words");
        let typo = COPY.replace("modèle", "modéle").replace("vérifie", "verifie");
        assert_eq!(copy_errors(COPY, &typo), 2);
        assert_eq!(copy_errors(COPY, &COPY.replace(" sinon,", "")), 1);
        assert_eq!(copy_errors(COPY, ""), words(COPY).len() as u32);
        assert_eq!(repeats("un deux trois quatre cinq six sept huit neuf dix"), 0.0);
        let looping = "le moteur lit la page puis ".repeat(10);
        assert!(repeats(&looping) > 50.0);
        let base = QualityScore { right: 12, total: 12, copy_errors: Some(0), repeats: Some(1.0), ..Default::default() };
        assert!(!worse(&QualityScore { copy_errors: Some(1), repeats: Some(4.0), ..base.clone() }, &base), "one word may flip");
        assert!(worse(&QualityScore { copy_errors: Some(3), ..base.clone() }, &base));
        assert!(worse(&QualityScore { repeats: Some(12.0), ..base.clone() }, &base));
        assert!(!worse(&QualityScore { copy_errors: None, repeats: None, ..base.clone() }, &base), "not measured: not judged");
    }

    #[test]
    fn the_test_picture_is_red_then_blue_and_its_answer_read_so() {
        let picture = image::load_from_memory(&test_picture()).unwrap().to_rgb8();
        assert_eq!(picture.get_pixel(10, 10).0, [220, 20, 20]);
        assert_eq!(picture.get_pixel(310, 190).0, [20, 40, 220]);
        assert!(colours_right("Rouge et bleu."));
        assert!(colours_right("Red, blue"));
        assert!(!colours_right("Bleu et rouge"));
        assert!(!colours_right("Je ne vois pas d'image."));
    }
}
