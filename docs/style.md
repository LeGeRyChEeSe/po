# Writing Po's texts

Rules for every text Po shows: the terminal (`crates/po-i18n/locales/*.toml`) and the phone
(`mobile/android/app/src/main/res/values*/strings.xml`). The aim is text that reads as written by a
person who knows the tool, not by a model filling space.

The test `no_text_reads_as_written_by_a_model` (in `po-i18n`) checks the strongest signs below on
every text, in French and in English. The rest is up to whoever writes or reviews the text.

## Say the thing

- One label or one sentence per element. Show what something does rather than explain it: a screen
  that needs a paragraph of help usually needs a better layout.
- State the fact directly. "Plan reads the code and proposes changes without editing files" rather
  than "Ideal for analysis and preparation".
- No staging. Drop run-ups ("Here's what you need to know", "Let's dive in"), one-line closers that
  repeat the point, and "not just X, but Y" contrasts where nobody said X.
- No selling. "The most efficient mode", "seamless", "powerful", "ideal for": say what it does and
  what it costs instead. Po's mode descriptions give measured costs ("about 3 times longer").
- No chat leftovers: "Great question", "I hope this helps", "Certainly!", "Feel free to".

## Punctuation and form

- No long dashes (— or –). Use a comma, a colon, parentheses, or " - " as the rest of Po does.
- Sentence case for titles and buttons. No bold labels with colons in lists, no decorative emoji;
  a symbol that carries meaning (✓, ✕, 👍 for a vote) is fine.
- Numbers as numbers, units as people read them: "4.9k / 131k", "3 s".

## French

- Same rules. Words the test refuses: "n'hésitez pas", "il est important de noter", "incontournable",
  "sans effort", "en toute simplicité", "révolutionnaire", "non seulement", "pas seulement",
  "idéal pour", "le plus efficace".
- Use the French typography Po already uses: a space before ":" "?" "!" and « guillemets ».

## Words the test refuses

English: delve, crucial, seamless, leverage, showcase, testament, tapestry, vibrant, pivotal,
meticulous, effortless, game-changer, and the phrases "not just", "not only", "not merely",
"great question", "I hope this helps", "let's dive", "here's what you need", "ideal for",
"the most efficient".

A word on the list can be right in context (a "crucial" section of a legal text). Po's interface is
not that context: rewrite the sentence.

## Source

The patterns come from Wikipedia's
[Signs of AI writing](https://en.wikipedia.org/wiki/Wikipedia:Signs_of_AI_writing) (WikiProject AI
Cleanup), as the [humanizer](https://github.com/blader/humanizer) skill organizes them.
