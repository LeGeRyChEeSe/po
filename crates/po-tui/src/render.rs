//! Conversation layout: from logical lines to screen rows.
//!
//! The conversation reads in **blocks**: the user's message, the reasoning, the tool calls, the
//! answer, the command reports. Each block has its mark on the left and its color, and an empty
//! line separates it from the next. The tools of a same step fold into one line; so does the
//! reasoning. Ctrl+O expands everything. The verbosity (`/verbosity`) sets the default: `low`
//! keeps one live line of activity then only the final answer, `medium` folds each stretch of
//! work into a single line, `high` expands everything.
//!
//! Wrapping of overlong lines is done here, not by ratatui: the left mark must repeat on every
//! screen row of a block, otherwise the rest of a paragraph restarts against the edge and the
//! eye loses the block it belongs to.

use po_term::UnicodeLevel;
use po_term::width::display_width;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line as TuiLine, Span};

use crate::state::{Line, LineKind};
use crate::view::{Palette, markdown_line};

/// How much of the work of a turn the conversation shows by default (the three levels of agy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Verbosity {
    /// One line says what the model is doing now (thinking, calling a tool, analysing, writing);
    /// once the turn is over, only its final answer remains. Ctrl+O shows the work.
    Low,
    /// The work between two messages folds into one line; the model's messages stay.
    #[default]
    Medium,
    /// Everything expanded, as with Ctrl+O.
    High,
}

/// The verbosity in force; `u8::MAX` until read from the preferences.
static VERBOSITY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

impl Verbosity {
    pub const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];

    /// Accepts the English names, their French equivalents and the former names
    /// (quiet, normal, verbose).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_lowercase().as_str() {
            "low" | "faible" | "bas" | "basse" | "quiet" | "minimal" | "discret" | "calme" | "0" => Some(Self::Low),
            "medium" | "moyen" | "moyenne" | "normal" | "1" => Some(Self::Medium),
            "high" | "élevé" | "élevée" | "eleve" | "elevee" | "haut" | "haute" | "verbose" | "detailed" | "full"
            | "detaille" | "détaillé" | "complet" | "2" => Some(Self::High),
            _ => None,
        }
    }

    /// A level as stored in `ui.json`. Before the three levels of agy, "quiet" was what is now
    /// `medium` (one line per stretch of work) and "verbose" what is now `high`.
    fn stored(raw: &str) -> Option<Self> {
        match raw.trim() {
            "quiet" | "normal" => Some(Self::Medium),
            "verbose" => Some(Self::High),
            other => Self::parse(other),
        }
    }

    /// Stored name, the same in every language.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Low => po_i18n::t!("view.verbosity.low"),
            Self::Medium => po_i18n::t!("view.verbosity.medium"),
            Self::High => po_i18n::t!("view.verbosity.high"),
        }
    }

    /// The level in force, read once from the preferences (`ui.json`).
    pub fn current() -> Self {
        use std::sync::atomic::Ordering;
        match VERBOSITY.load(Ordering::Relaxed) {
            0 => Self::Low,
            1 => Self::Medium,
            2 => Self::High,
            _ => {
                let level = po_i18n::prefs::get_str("verbosity").and_then(|v| Self::stored(&v)).unwrap_or_default();
                VERBOSITY.store(level as u8, Ordering::Relaxed);
                level
            }
        }
    }

    /// Applies the level right away - the next frame redraws the whole conversation with it,
    /// turn in progress included - and keeps it for the next sessions.
    pub fn set(self) -> std::io::Result<()> {
        VERBOSITY.store(self as u8, std::sync::atomic::Ordering::Relaxed);
        po_i18n::prefs::set_str("verbosity", self.as_str())
    }
}

/// What decides the appearance, apart from the lines themselves.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub width: u16,
    pub unicode: UnicodeLevel,
    /// Ctrl+O: reasoning and tool groups expanded.
    pub expanded: bool,
    /// A turn is in progress: the last block is live (streamed reasoning, running tool).
    pub live: bool,
    /// Animation frame, for running tools.
    pub frame: usize,
    pub verbosity: Verbosity,
}

impl Options {
    /// Expansion as set by Ctrl+O, inverted at the `verbose` level: there, everything starts
    /// expanded and Ctrl+O folds.
    pub fn new(width: u16, unicode: UnicodeLevel, expanded: bool, live: bool, frame: usize) -> Self {
        let verbosity = Verbosity::current();
        Self { width, unicode, expanded: expanded ^ (verbosity == Verbosity::High), live, frame, verbosity }
    }
}

/// Family of a line: two consecutive lines of the same family form a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    User,
    Assistant,
    Thinking,
    Tools,
    /// Delegation to a subagent: its own block, so its goal stays readable.
    Agent,
    Meta,
    Card,
    TurnEnd,
    Image,
}

fn family(kind: LineKind) -> Family {
    match kind {
        LineKind::User => Family::User,
        LineKind::Assistant => Family::Assistant,
        LineKind::Thinking | LineKind::ThinkingSummary => Family::Thinking,
        LineKind::Tool | LineKind::ToolRunning | LineKind::ToolError => Family::Tools,
        LineKind::Delegation => Family::Agent,
        LineKind::Notice | LineKind::Error => Family::Meta,
        LineKind::CardTitle
            | LineKind::Card
            | LineKind::CardWarn
            | LineKind::CardSection
            | LineKind::CardItem
            | LineKind::CardField
            | LineKind::CardDim => Family::Card,
        LineKind::Summary => Family::TurnEnd,
        LineKind::Image => Family::Image,
    }
}

/// The work of a turn, as opposed to what is said: reasoning, tool calls, subagents.
fn is_work(family: Family) -> bool {
    matches!(family, Family::Thinking | Family::Tools | Family::Agent)
}

/// A block as laid out: lines `start..end`, and how the `low` level treats it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Part {
    start: usize,
    end: usize,
    /// At the `low` level: the work and the in-between messages of a turn, merged. Live, they
    /// show as a single line of activity; once the turn has a final answer, as nothing.
    low: bool,
    /// The turn this work belongs to has its final answer: folded, the work is not shown.
    answered: bool,
}

impl Part {
    fn plain(start: usize, end: usize) -> Self {
        Self { start, end, low: false, answered: false }
    }
}

/// Blocks for the given verbosity. At the `medium` level, consecutive work blocks merge into
/// one, folded into a single line. At the `low` level, everything a turn does before its final
/// answer - reasoning, tools, subagents, images, messages in between - merges into one part.
fn blocks_for(lines: &[Line], verbosity: Verbosity, live: bool) -> Vec<Part> {
    let all = blocks(lines);
    match verbosity {
        Verbosity::High => all.into_iter().map(|(s, e)| Part::plain(s, e)).collect(),
        Verbosity::Medium => {
            let mut out: Vec<Part> = Vec::with_capacity(all.len());
            for (start, end) in all {
                if let Some(last) = out.last_mut()
                    && is_work(family(lines[last.start].kind))
                    && is_work(family(lines[start].kind))
                {
                    last.end = end;
                } else {
                    out.push(Part::plain(start, end));
                }
            }
            out
        }
        Verbosity::Low => low_parts(lines, &all, live),
    }
}

/// The parts of the `low` level, turn by turn (a turn starts at a user message).
fn low_parts(lines: &[Line], all: &[(usize, usize)], live: bool) -> Vec<Part> {
    let fam = |i: usize| family(lines[all[i].0].kind);
    let mut out: Vec<Part> = Vec::with_capacity(all.len());
    let mut turn_start = 0;
    while turn_start < all.len() {
        let turn_end = (turn_start + 1..all.len()).find(|&i| fam(i) == Family::User).unwrap_or(all.len());
        // The final answer: the last message of the turn with no work after it. While the turn
        // runs, a message still being written at the very end may yet be followed by a tool.
        let still_writing = live && turn_end == all.len();
        let last_work = (turn_start..turn_end).rev().find(|&i| is_work(fam(i)));
        let answer = (turn_start..turn_end)
            .rev()
            .take_while(|&i| Some(i) != last_work)
            .find(|&i| fam(i) == Family::Assistant)
            .filter(|&i| !(still_writing && i + 1 == all.len()));
        // A turn that ended normally (its closing row is there) has said its last word: the last
        // message with text is the answer, even if some work row landed after it (a reasoning
        // header placed late, a delegation noted at the end). Without this the answer was merged
        // into the folded work line and the turn ended on a single line with nothing to read.
        let completed = (turn_start..turn_end).any(|i| fam(i) == Family::TurnEnd);
        let answer = answer.or_else(|| {
            completed
                .then(|| {
                    (turn_start..turn_end)
                        .rev()
                        .find(|&i| fam(i) == Family::Assistant && lines[all[i].0..all[i].1].iter().any(|l| !l.text.trim().is_empty()))
                })
                .flatten()
        });
        for (i, &(start, end)) in all.iter().enumerate().take(turn_end).skip(turn_start) {
            let merged = Some(i) != answer
                && (is_work(fam(i)) || matches!(fam(i), Family::Assistant | Family::Image));
            if merged {
                if let Some(last) = out.last_mut()
                    && last.low
                    && last.end == start
                {
                    last.end = end;
                    continue;
                }
                out.push(Part { start, end, low: true, answered: answer.is_some() });
            } else {
                out.push(Part::plain(start, end));
            }
        }
        turn_start = turn_end;
    }
    out
}

/// Block bounds, in order: `(start, end exclusive)`.
fn blocks(lines: &[Line]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 1..=lines.len() {
        let boundary = i == lines.len()
            || family(lines[i].kind) != family(lines[start].kind)
            // A title always opens a new card, a header a new reasoning block.
            || lines[i].kind == LineKind::CardTitle
            || lines[i].kind == LineKind::ThinkingSummary
            || lines[i].kind == LineKind::Summary
            || lines[i].kind == LineKind::Delegation;
        if boundary {
            if start < i {
                out.push((start, i));
            }
            start = i;
        }
    }
    out
}

/// Symbols, with their ASCII fallback.
struct Glyphs {
    gutter: &'static str,
    thought: &'static str,
    ok: &'static str,
    fail: &'static str,
    folded: &'static str,
    unfolded: &'static str,
    agent: &'static str,
    meta: &'static str,
    rule: &'static str,
    spinner: &'static [&'static str],
    boxed: bool,
}

impl Glyphs {
    fn for_level(unicode: UnicodeLevel) -> Self {
        if unicode >= UnicodeLevel::Bmp {
            Self {
                gutter: "▌ ",
                thought: "┊ ",
                ok: "✓",
                fail: "✗",
                folded: "▸",
                unfolded: "▾",
                agent: "◆",
                meta: "·",
                rule: "─",
                spinner: &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"],
                boxed: true,
            }
        } else {
            Self {
                gutter: "| ",
                thought: ": ",
                ok: "+",
                fail: "x",
                folded: ">",
                unfolded: "v",
                agent: "*",
                meta: "-",
                rule: "-",
                spinner: &["|", "/", "-", "\\"],
                boxed: false,
            }
        }
    }
}

/// A colored wave was drawn: the loop then redraws regularly to animate it.
static WAVE_DRAWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True if a wave was drawn since the last call.
pub fn take_wave() -> bool {
    WAVE_DRAWN.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// Text in a scrolling wave of colors: reserved for what should stand out (Po Labs).
/// In true color, a continuous gradient; otherwise, the six basic colors.
pub fn wave(text: &str, colors: &Palette, bold: bool) -> Vec<Span<'static>> {
    WAVE_DRAWN.store(true, std::sync::atomic::Ordering::Relaxed);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f32();
    let modifier = if bold { Modifier::BOLD } else { Modifier::empty() };
    const BASIC: [Color; 6] = [Color::Red, Color::Yellow, Color::Green, Color::Cyan, Color::Blue, Color::Magenta];
    text.chars()
        .enumerate()
        .map(|(i, c)| {
            let phase = (i as f32 * 0.09 - now * 0.45).rem_euclid(1.0);
            let color = if colors.truecolor() {
                let (r, g, b) = hue(phase);
                Color::Rgb(r, g, b)
            } else {
                BASIC[(phase * 6.0) as usize % 6]
            };
            Span::styled(c.to_string(), colors.style(color, false).add_modifier(modifier))
        })
        .collect()
}

/// Hue (0 to 1) as a vivid color.
fn hue(h: f32) -> (u8, u8, u8) {
    let x = h * 6.0;
    let f = x - x.floor();
    let (r, g, b) = match x as u32 % 6 {
        0 => (1.0, f, 0.0),
        1 => (1.0 - f, 1.0, 0.0),
        2 => (0.0, 1.0, f),
        3 => (0.0, 1.0 - f, 1.0),
        4 => (f, 0.0, 1.0),
        _ => (1.0, 0.0, 1.0 - f),
    };
    // A bit of white: readable on dark and light backgrounds alike.
    let lift = |v: f32| (80.0 + v * 175.0) as u8;
    (lift(r), lift(g), lift(b))
}

/// Rows of a reasoning block in progress shown live.
const LIVE_THINKING_ROWS: usize = 4;

/// Screen rows of the last blocks, enough to fill `wanted` rows, and whether the start of the
/// conversation was reached. Laying out a whole long session at every frame would be costly for
/// lines nobody sees.
/// Screen rows and, for each, the key of the block a touch expands or folds.
pub struct Rows {
    pub rows: Vec<TuiLine<'static>>,
    /// Key of the block (absolute position of its first line) when it expands.
    pub keys: Vec<Option<usize>>,
    pub reached_start: bool,
}

/// A block that has something folded: reasoning, tools, subagent.
fn foldable(kind: LineKind) -> bool {
    matches!(family(kind), Family::Thinking | Family::Tools | Family::Agent | Family::Card)
}

/// Like [`tail_rows`], with blocks toggled one by one (touch, click): `toggled(key)` says
/// whether a block is in the opposite state of the global setting (Ctrl+O). `offset` converts
/// indices into absolute positions, stable when the oldest lines drop out.
pub fn tail_rows_keyed(
    lines: &[Line],
    opts: &Options,
    colors: &Palette,
    wanted: usize,
    offset: usize,
    toggled: &dyn Fn(usize) -> bool,
) -> Rows {
    let all = blocks_for(lines, opts.verbosity, opts.live);
    let glyphs = Glyphs::for_level(opts.unicode);
    let mut chunks: Vec<(Vec<TuiLine<'static>>, Option<usize>)> = Vec::new();
    let mut count = 0;
    let mut index = all.len();
    while index > 0 && count < wanted {
        index -= 1;
        let part = all[index];
        let block = &lines[part.start..part.end];
        let is_last = index + 1 == all.len();
        // "Po" is announced only once per turn: on the first answer following a user message.
        // The messages a `low` turn keeps for itself do not count.
        let po_header = !part.low
            && family(block[0].kind) == Family::Assistant
            && all[..index]
                .iter()
                .rev()
                .filter(|p| !p.low)
                .map(|p| family(lines[p.start].kind))
                .find(|f| matches!(f, Family::User | Family::Assistant))
                != Some(Family::Assistant);
        let key = (part.low || foldable(block[0].kind)).then_some(offset + part.start);
        let block_opts = Options { expanded: opts.expanded ^ key.is_some_and(toggled), ..*opts };
        let mut rows = if part.low {
            render_low(block, &block_opts, colors, &glyphs, is_last, part.answered)
        } else {
            render_block(block, &block_opts, colors, &glyphs, is_last, po_header)
        };
        // A part with nothing to show takes no room, not even its separator.
        if rows.is_empty() {
            continue;
        }
        if index > 0 {
            rows.insert(0, TuiLine::from(""));
        }
        count += rows.len();
        chunks.push((rows, key));
    }
    // The first chunk shown never starts with a separator.
    if index == 0
        && let Some((first, _)) = chunks.last_mut()
        && first.first().is_some_and(|r| r.spans.is_empty())
    {
        first.remove(0);
    }
    let mut out = Rows { rows: Vec::with_capacity(count), keys: Vec::with_capacity(count), reached_start: index == 0 };
    for (chunk, key) in chunks.into_iter().rev() {
        for (i, row) in chunk.into_iter().enumerate() {
            // The empty separator line belongs to no block.
            out.keys.push(if i == 0 && row.spans.is_empty() { None } else { key });
            out.rows.push(row);
        }
    }
    out
}

pub fn tail_rows(lines: &[Line], opts: &Options, colors: &Palette, wanted: usize) -> (Vec<TuiLine<'static>>, bool) {
    let laid = tail_rows_keyed(lines, opts, colors, wanted, 0, &|_| false);
    (laid.rows, laid.reached_start)
}

fn render_block(
    block: &[Line],
    opts: &Options,
    colors: &Palette,
    g: &Glyphs,
    is_last: bool,
    po_header: bool,
) -> Vec<TuiLine<'static>> {
    if opts.verbosity == Verbosity::Medium && is_work(family(block[0].kind)) {
        return render_work(block, opts, colors, g, is_last);
    }
    let width = opts.width.max(8) as usize;
    let dim = colors.style(Color::DarkGray, true);
    let mut rows = Vec::new();
    match family(block[0].kind) {
        Family::User => {
            let mark = colors.style(Color::Cyan, false);
            rows.push(TuiLine::from(vec![
                Span::styled(g.gutter, mark),
                Span::styled(po_i18n::t!("view.user.name"), mark.add_modifier(Modifier::BOLD)),
            ]));
            for line in block {
                push_wrapped(&mut rows, vec![Span::raw(line.text.clone())], Span::styled(g.gutter, mark), width);
            }
        }
        Family::Assistant => {
            let mark = colors.style(Color::Green, false);
            if po_header {
                rows.push(TuiLine::from(vec![
                    Span::styled(g.gutter, mark),
                    Span::styled("Po", mark.add_modifier(Modifier::BOLD)),
                ]));
            }
            let mut in_code = false;
            let mut index = 0;
            while index < block.len() {
                // A markdown table: its rows together, laid out in aligned columns.
                if !in_code && is_table_row(&block[index].text) {
                    let end = (index..block.len()).find(|&i| !is_table_row(&block[i].text)).unwrap_or(block.len());
                    let texts: Vec<&str> = block[index..end].iter().map(|l| l.text.as_str()).collect();
                    for spans in table_lines(&texts, width.saturating_sub(display_width(g.gutter, opts.unicode)), opts.unicode, colors) {
                        push_wrapped(&mut rows, spans, Span::styled(g.gutter, mark), width);
                    }
                    index = end;
                    continue;
                }
                let spans = markdown_line(&block[index].text, &mut in_code, opts.unicode, colors).spans;
                push_wrapped(&mut rows, spans, Span::styled(g.gutter, mark), width);
                index += 1;
            }
        }
        Family::Thinking => {
            let style = colors.style(Color::DarkGray, true).add_modifier(Modifier::ITALIC);
            let header = block
                .iter()
                .find(|l| l.kind == LineKind::ThinkingSummary)
                .map(|l| l.text.clone())
                .unwrap_or_else(|| po_i18n::t!("view.thinking.header").to_owned());
            // A reasoning block still being written: its header has no duration. The criterion does
            // not depend on the language: a closed header always carries "· duration · tokens".
            let thinking_now = opts.live && is_last && !header.contains(" · ");
            rows.push(TuiLine::from(vec![Span::styled(g.thought, dim), Span::styled(header, dim)]));
            if opts.expanded || thinking_now {
                // Streamed, the reasoning is made of lines; received in one piece, or kept folded
                // while it flows (`/thinking` off), it is stored in the header - shown only when
                // expanded, live included: folded, nothing of it shows.
                let folded = block
                    .iter()
                    .filter(|_| opts.expanded)
                    .filter_map(|l| l.detail.as_deref())
                    .flat_map(str::lines)
                    .map(str::to_owned);
                let streamed = block.iter().filter(|l| l.kind == LineKind::Thinking).map(|l| l.text.clone());
                let mut body = Vec::new();
                for text in streamed.chain(folded).collect::<Vec<_>>() {
                    push_wrapped(&mut body, vec![Span::styled(text, style)], Span::styled(g.thought, dim), width);
                }
                // Live, only its last lines: a long reasoning used to push everything else off the
                // screen, approval request included (observed). Once finished, it folds under its
                // header; Ctrl+O or a touch expands it entirely.
                if !opts.expanded && body.len() > LIVE_THINKING_ROWS {
                    body.drain(..body.len() - LIVE_THINKING_ROWS);
                }
                rows.extend(body);
            }
        }
        Family::Tools => render_tools(&mut rows, block, opts, colors, g, width),
        Family::Agent => {
            // "◆ explorer · model", then the goal: its first sentence, or the whole brief once
            // expanded.
            let accent = colors.style(Color::Magenta, false);
            for line in block {
                let (name, model) = line.text.split_once(" · ").unwrap_or((line.text.as_str(), ""));
                let mut head = vec![
                    Span::styled(format!("{} ", g.agent), accent),
                    Span::styled(name.to_owned(), accent.add_modifier(Modifier::BOLD)),
                ];
                if !model.is_empty() {
                    head.push(Span::styled(format!(" · {model}"), dim));
                }
                rows.push(TuiLine::from(head));
                let task = line.detail.as_deref().unwrap_or("");
                // Folded: what the subagent says it is doing, written by it live. The whole brief,
                // often long, is read expanded.
                let preview = match &line.progress {
                    _ if opts.expanded => None,
                    Some(progress) => Some(progress.clone()),
                    None if !task.is_empty() => Some(goal_summary(task)),
                    None => None,
                };
                if opts.expanded {
                    for part in task.lines().filter(|l| !l.trim().is_empty()) {
                        push_wrapped(&mut rows, vec![Span::styled(part.to_owned(), dim)], Span::raw("  "), width);
                    }
                } else if let Some(preview) = preview {
                    let mut wrapped = wrap_spans(
                        vec![Span::styled(preview, dim.add_modifier(Modifier::ITALIC))],
                        width.saturating_sub(2),
                    );
                    if wrapped.len() > 2 {
                        wrapped.truncate(2);
                        if let Some(last) = wrapped.last_mut() {
                            last.push(Span::styled(if g.boxed { "…" } else { "~" }, dim));
                        }
                    }
                    for mut row in wrapped {
                        row.insert(0, Span::raw("  "));
                        rows.push(TuiLine::from(row));
                    }
                }
            }
        }
        Family::Meta => {
            for line in block {
                let (mark, style) = match line.kind {
                    LineKind::Error => (g.fail, colors.style(Color::Yellow, false)),
                    _ => (g.meta, dim),
                };
                push_wrapped(
                    &mut rows,
                    vec![Span::styled(line.text.clone(), style)],
                    Span::styled(format!("  {mark} "), style),
                    width,
                );
            }
        }
        Family::Card => render_card(&mut rows, block, opts.expanded, colors, g, width),
        Family::Image => {
            for line in block {
                let path = line.text.as_str();
                let name = std::path::Path::new(path).file_name().map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned());
                if colors.shows_images()
                    && opts.unicode >= UnicodeLevel::Bmp
                    && let Some(pixels) = crate::thumbnail::pixels(path, (width as u32).saturating_sub(4))
                {
                    rows.extend(crate::thumbnail::lines(&pixels, "  ", colors.truecolor()));
                }
                // Underlined, it is a link: a click opens the image in the system's viewer.
                let label = format!("{} {name}", if g.boxed { "↗" } else { ">" });
                crate::thumbnail::remember_shown(path);
                crate::links::remember(&label, &format!("{}{path}", crate::thumbnail::LINK));
                push_wrapped(
                    &mut rows,
                    vec![
                        Span::styled(label, colors.style(Color::Cyan, false).add_modifier(Modifier::UNDERLINED)),
                        Span::styled(format!("  {}", po_i18n::t!("view.image.open")), dim),
                    ],
                    Span::raw("  "),
                    width,
                );
            }
        }
        Family::TurnEnd => {
            let text = format!(" {} ", block[0].text);
            let room = width.saturating_sub(display_width(&text, UnicodeLevel::Full) + 2);
            if room < 4 {
                push_wrapped(&mut rows, vec![Span::styled(block[0].text.clone(), dim)], Span::styled("  ", dim), width);
            } else {
                rows.push(TuiLine::from(Span::styled(
                    format!("{}{text}{}", g.rule.repeat(room), g.rule.repeat(2)),
                    dim,
                )));
            }
        }
    }
    rows
}

/// The steps of a merged part one after the other, each as at the `high` level: what Ctrl+O
/// shows of folded work.
fn render_steps(block: &[Line], opts: &Options, colors: &Palette, g: &Glyphs, is_last: bool) -> Vec<TuiLine<'static>> {
    let normal = Options { verbosity: Verbosity::High, ..*opts };
    let parts = blocks(block);
    let mut rows = Vec::new();
    for (i, &(start, end)) in parts.iter().enumerate() {
        if i > 0 {
            rows.push(TuiLine::from(""));
        }
        rows.extend(render_block(&block[start..end], &normal, colors, g, is_last && i + 1 == parts.len(), false));
    }
    rows
}

/// The work of a turn at the `low` level, as agy does it: while the turn runs, one line that
/// says what the model is doing now - thinking, calling a tool, analysing what came back,
/// writing - replaced in place at each step. Once the turn has its final answer, nothing: the
/// answer replaces the line. Expanded (Ctrl+O, a touch), every step and every message.
fn render_low(
    block: &[Line],
    opts: &Options,
    colors: &Palette,
    g: &Glyphs,
    is_last: bool,
    answered: bool,
) -> Vec<TuiLine<'static>> {
    let running = opts.live && is_last;
    let has_work = block.iter().any(|l| is_work(family(l.kind)));
    if opts.expanded || (!running && !has_work) {
        return render_steps(block, opts, colors, g, is_last);
    }
    if !running {
        // A turn cut short (interrupted, failed) has no answer: its work stays readable, folded.
        return if answered { Vec::new() } else { render_work(block, opts, colors, g, false) };
    }
    let Some(last) = block.last() else { return Vec::new() };
    let width = opts.width.max(8) as usize;
    let dim = colors.style(Color::DarkGray, true);
    let tail = |kind: LineKind| {
        block.iter().rev().take_while(|l| l.kind == kind).find(|l| !l.text.trim().is_empty()).map(|l| l.text.trim().to_owned())
    };
    let (label, detail) = match last.kind {
        // Only that it thinks: the low level says what the model does, not its reasoning (even
        // when `/thinking` shows it at the other levels).
        LineKind::Thinking | LineKind::ThinkingSummary => (po_i18n::t!("view.low.thinking").to_owned(), None),
        LineKind::ToolRunning => (now_doing(&last.text), None),
        LineKind::Assistant => (po_i18n::t!("view.low.writing").to_owned(), tail(LineKind::Assistant)),
        LineKind::Delegation => (
            po_i18n::t!("view.low.agent", name = last.text.split(" · ").next().unwrap_or(&last.text)),
            last.progress.clone(),
        ),
        _ => (po_i18n::t!("view.low.analysing").to_owned(), None),
    };
    let tools = block
        .iter()
        .filter(|l| matches!(l.kind, LineKind::Tool | LineKind::ToolRunning | LineKind::ToolError))
        .filter(|l| !l.text.starts_with("task "))
        .count();
    let count = match tools {
        0 => String::new(),
        1 => format!(" · {}", po_i18n::t!("view.tools.count_one", n = tools)),
        n => format!(" · {}", po_i18n::t!("view.tools.count_many", n = n)),
    };
    let icon = format!("  {} ", g.spinner[opts.frame % g.spinner.len()]);
    let fixed = display_width(&icon, opts.unicode) + display_width(&label, opts.unicode) + display_width(&count, opts.unicode);
    let mut row = vec![
        Span::styled(icon, colors.style(Color::Cyan, false)),
        Span::styled(label, colors.style(Color::Gray, false)),
    ];
    // What is being written or thought, by its end: the words coming out now.
    if let Some(detail) = detail {
        let room = width.saturating_sub(fixed + 3);
        if room >= 8 {
            row.push(Span::styled(" : ", dim));
            row.push(Span::styled(tail_fit(&detail, room, g), dim.add_modifier(Modifier::ITALIC)));
        }
    }
    row.push(Span::styled(count, dim));
    vec![TuiLine::from(truncate_spans(row, width, g))]
}

/// A running call in words, in the present: "Exécute cargo test", "Lit src/a.rs".
fn now_doing(text: &str) -> String {
    let (name, target) = text.split_once(' ').unwrap_or((text, ""));
    let target = target.trim_start().strip_prefix("$ ").unwrap_or(target.trim_start());
    let verb = match act(name) {
        Act::Ran => po_i18n::t!("view.now.ran").to_owned(),
        Act::Read => po_i18n::t!("view.now.read").to_owned(),
        Act::Searched => po_i18n::t!("view.now.searched").to_owned(),
        Act::Listed => po_i18n::t!("view.now.listed").to_owned(),
        Act::Edited => po_i18n::t!("view.now.edited").to_owned(),
        Act::Wrote => po_i18n::t!("view.now.wrote").to_owned(),
        Act::Other => po_i18n::t!("view.now.other", name = name),
    };
    if target.is_empty() { verb } else { format!("{verb} {target}") }
}

/// The end of a text in `room` columns, after "…" when its start is cut.
fn tail_fit(text: &str, room: usize, g: &Glyphs) -> String {
    // Markdown being written reads badly raw on one line: its markers go.
    let text: String = text
        .split_whitespace()
        .map(|w| w.trim_matches(|c| matches!(c, '*' | '`' | '|' | '#')))
        .filter(|w| !w.is_empty() && *w != "-")
        .collect::<Vec<_>>()
        .join(" ");
    if display_width(&text, UnicodeLevel::Full) <= room {
        return text;
    }
    let ellipsis = if g.boxed { "…" } else { "~" };
    let mut kept: Vec<char> = Vec::new();
    let mut left = room.saturating_sub(1);
    for c in text.chars().rev() {
        let cw = display_width(c.encode_utf8(&mut [0; 4]), UnicodeLevel::Full);
        if cw > left {
            break;
        }
        kept.push(c);
        left -= cw;
    }
    kept.reverse();
    format!("{ellipsis}{}", kept.into_iter().collect::<String>())
}

/// The work of a turn at the `medium` level: one line that counts it, then - while it runs -
/// what is happening now. Expanded, the steps are shown as at the `high` level.
fn render_work(block: &[Line], opts: &Options, colors: &Palette, g: &Glyphs, is_last: bool) -> Vec<TuiLine<'static>> {
    if opts.expanded {
        return render_steps(block, opts, colors, g, is_last);
    }

    let dim = colors.style(Color::DarkGray, true);
    // A delegation is counted once, as a subagent: its `task` call is not another tool.
    let tools = block
        .iter()
        .filter(|l| matches!(l.kind, LineKind::Tool | LineKind::ToolRunning | LineKind::ToolError))
        .filter(|l| !l.text.starts_with("task "))
        .count();
    let failures = block.iter().filter(|l| l.kind == LineKind::ToolError).count();
    let thoughts = block.iter().filter(|l| l.kind == LineKind::ThinkingSummary).count();
    let agents = block.iter().filter(|l| l.kind == LineKind::Delegation).count();
    let total: f64 = block.iter().filter_map(|l| l.secs).sum();
    let running = opts.live && is_last;

    let mut parts = Vec::new();
    if thoughts > 0 {
        parts.push(po_i18n::t!("view.desc.thinking").to_owned());
    }
    // The `bash` summary of a lone command already gives its duration ("code 0 en 2.2 s").
    let mut timed = false;
    if tools > 0
        && let Some(described) = describe_tools(block)
    {
        timed = tools == 1 && described.ends_with(" s") && (described.contains(" en ") || described.contains(" in "));
        parts.push(if parts.is_empty() { described } else { described_lower(&described) });
    }
    if agents > 0 {
        parts.push(if agents > 1 {
            po_i18n::t!("view.work.agents_many", n = agents)
        } else {
            po_i18n::t!("view.work.agents_one", n = agents)
        });
    }
    let icon = if running { g.spinner[opts.frame % g.spinner.len()] } else { g.folded };
    let label = if parts.is_empty() { po_i18n::t!("view.work.label").to_owned() } else { parts.join(", ") };
    let mut header = vec![
        Span::styled(format!("  {icon} "), if running { colors.style(Color::Cyan, false) } else { dim }),
        Span::styled(label, colors.style(Color::Gray, false)),
    ];
    if failures > 0 {
        header.push(Span::styled(
            format!(
                " · {}",
                if failures > 1 { po_i18n::t!("view.tools.fail_many", n = failures) } else { po_i18n::t!("view.tools.fail_one", n = failures) }
            ),
            colors.style(Color::Red, false),
        ));
    }
    if total >= 0.05 && !timed {
        header.push(Span::styled(format!(" · {}", seconds(total)), dim));
    }
    let (added, removed) = block
        .iter()
        .filter_map(|l| l.detail.as_deref().and_then(diff_header))
        .fold((0, 0), |(a, r), (x, y)| (a + x, r + y));
    header.extend(diff_counts(added, removed, colors, g));
    let width = opts.width.max(8) as usize;
    let mut rows = vec![TuiLine::from(truncate_spans(header, width, g))];

    // While it runs, the step in progress, on one line: a turn that only showed a counter would
    // look stuck.
    if running && let Some(last) = block.last() {
        let now = match last.kind {
            LineKind::Thinking | LineKind::ThinkingSummary => block
                .iter()
                .rev()
                .find(|l| l.kind == LineKind::ThinkingSummary)
                .map(|l| l.text.clone())
                .unwrap_or_else(|| po_i18n::t!("view.thinking.header").to_owned()),
            LineKind::Delegation => last.progress.clone().unwrap_or_else(|| last.text.clone()),
            _ => last.text.clone(),
        };
        // A step that says nothing more than the line above ("Réflexion" then "Réflexion…")
        // only stacks the bottom of the screen.
        let said = now.trim_end_matches(['…', '.']).trim();
        if !said.is_empty() && said != po_i18n::t!("view.desc.thinking") {
            let row = vec![Span::raw("    "), Span::styled(now, dim.add_modifier(Modifier::ITALIC))];
            rows.push(TuiLine::from(truncate_spans(row, width, g)));
        }
    }
    rows
}

/// What a tool call did, by its name (the first word of its line).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    Ran,
    Read,
    Searched,
    Listed,
    Edited,
    Wrote,
    Other,
}

fn act(name: &str) -> Act {
    match name {
        "bash" => Act::Ran,
        "read" | "web_fetch" => Act::Read,
        "glob" | "grep" | "web_search" => Act::Searched,
        "list" => Act::Listed,
        "edit" => Act::Edited,
        "write" => Act::Wrote,
        _ => Act::Other,
    }
}

/// A call's line split into its verb ("Lu", "Exécuté") and its target, or `None` for a tool
/// without a verb of its own (MCP, skills…), shown by its name.
fn verb_and_target(text: &str) -> (Option<String>, String, String) {
    let (name, target) = text.split_once(' ').unwrap_or((text, ""));
    let target = target.trim_start().strip_prefix("$ ").unwrap_or(target.trim_start()).to_owned();
    // A file tool says what it did itself ("modifié src/a.rs", "créé b.rs"): its word is the
    // verb, otherwise the row read "Modifié modifié src/a.rs" (observed).
    if matches!(act(name), Act::Edited | Act::Wrote) {
        for key in ["tools.edit.display", "tools.write.created", "tools.write.replaced"] {
            let said = po_i18n::format(key, &[("path", &"")]);
            let word = said.trim();
            if let Some(rest) = target.strip_prefix(word).and_then(|r| r.strip_prefix(' '))
                && !word.is_empty()
            {
                return (Some(capitalized(word)), name.to_owned(), rest.to_owned());
            }
        }
    }
    let verb = match act(name) {
        Act::Ran => Some(po_i18n::t!("view.desc.ran")),
        Act::Read => Some(po_i18n::t!("view.desc.read")),
        Act::Searched => Some(po_i18n::t!("view.desc.searched")),
        Act::Listed => Some(po_i18n::t!("view.desc.listed")),
        Act::Edited => Some(po_i18n::t!("view.desc.edited")),
        Act::Wrote => Some(po_i18n::t!("view.desc.wrote")),
        Act::Other => None,
    };
    (verb.map(str::to_owned), name.to_owned(), target)
}

/// A description following another in a list: its first letter lowered back ("Réflexion, lu
/// stats.py"), unless it starts with a number.
fn described_lower(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// What the calls of a block did, in words: "Lu stats.py" for one, "2 commandes exécutées,
/// 1 fichier lu" for several - read at a glance, as in Claude Code, instead of a count of
/// "tools". Subagents (`task`) are counted apart.
fn describe_tools(block: &[Line]) -> Option<String> {
    let calls: Vec<&Line> = block
        .iter()
        .filter(|l| matches!(l.kind, LineKind::Tool | LineKind::ToolRunning | LineKind::ToolError))
        .filter(|l| !l.text.starts_with("task "))
        .collect();
    if let [only] = calls.as_slice() {
        let (verb, name, target) = verb_and_target(&only.text);
        let verb = verb.unwrap_or(name);
        return Some(if target.is_empty() { verb } else { format!("{verb} {target}") });
    }
    if calls.is_empty() {
        return None;
    }
    let count = |wanted: &[Act]| calls.iter().filter(|l| wanted.contains(&act(l.text.split(' ').next().unwrap_or("")))).count();
    let plural = |n: usize, one: &'static str, many: &'static str| match n {
        0 => None,
        1 => Some(po_i18n::format(one, &[("n", &n as &dyn std::fmt::Display)])),
        _ => Some(po_i18n::format(many, &[("n", &n as &dyn std::fmt::Display)])),
    };
    let parts: Vec<String> = [
        plural(count(&[Act::Ran]), "view.desc.ran_one", "view.desc.ran_many"),
        plural(count(&[Act::Read, Act::Listed]), "view.desc.read_one", "view.desc.read_many"),
        plural(count(&[Act::Searched]), "view.desc.searched_one", "view.desc.searched_many"),
        plural(count(&[Act::Edited]), "view.desc.edited_one", "view.desc.edited_many"),
        plural(count(&[Act::Wrote]), "view.desc.wrote_one", "view.desc.wrote_many"),
        plural(count(&[Act::Other]), "view.tools.count_one", "view.tools.count_many"),
    ]
    .into_iter()
    .flatten()
    .collect();
    Some(capitalized(&parts.join(", ")))
}

/// A single call is displayed as is; several fold into one summary line, except while they run
/// or when the user has expanded everything.
fn render_tools(
    rows: &mut Vec<TuiLine<'static>>,
    block: &[Line],
    opts: &Options,
    colors: &Palette,
    g: &Glyphs,
    width: usize,
) {
    let dim = colors.style(Color::DarkGray, true);
    let running = block.iter().any(|l| l.kind == LineKind::ToolRunning);
    let calls = block.iter().filter(|l| l.kind != LineKind::Delegation).count();
    let failures = block.iter().filter(|l| l.kind == LineKind::ToolError).count();
    let total: f64 = block.iter().filter_map(|l| l.secs).sum();
    let unfold = opts.expanded || running || block.len() == 1;

    if block.len() > 1 {
        let mut header = vec![
            Span::styled(format!("  {} ", if unfold { g.unfolded } else { g.folded }), dim),
            Span::styled(
                describe_tools(block).unwrap_or_else(|| {
                    if calls > 1 { po_i18n::t!("view.tools.count_many", n = calls) } else { po_i18n::t!("view.tools.count_one", n = calls).to_owned() }
                }),
                colors.style(Color::Gray, false),
            ),
        ];
        if failures > 0 {
            header.push(Span::styled(
                format!(
                    " · {}",
                    if failures > 1 { po_i18n::t!("view.tools.fail_many", n = failures) } else { po_i18n::t!("view.tools.fail_one", n = failures) }
                ),
                colors.style(Color::Red, false),
            ));
        }
        if total >= 0.05 {
            header.push(Span::styled(format!(" · {}", seconds(total)), dim));
        }
        rows.push(TuiLine::from(header));
    }
    if !unfold {
        return;
    }
    let indent = if block.len() > 1 { "    " } else { "  " };
    for line in block {
        let (icon, icon_style) = match line.kind {
            LineKind::ToolRunning => (g.spinner[opts.frame % g.spinner.len()], colors.style(Color::Cyan, false)),
            LineKind::ToolError => (g.fail, colors.style(Color::Red, false)),
            LineKind::Delegation => (g.agent, colors.style(Color::Magenta, false)),
            _ => (g.ok, colors.style(Color::Green, false)),
        };
        let mut spans = vec![Span::styled(format!("{icon} "), icon_style)];
        if line.kind == LineKind::Delegation {
            spans.push(Span::styled(line.text.clone(), colors.style(Color::Magenta, false)));
        } else {
            let (verb, name, target) = verb_and_target(&line.text);
            let target = target.as_str();
            spans.push(Span::styled(verb.unwrap_or(name), Style::default().add_modifier(Modifier::BOLD)));
            if !target.is_empty() {
                spans.push(Span::styled(format!(" {target}"), dim));
            }
            // The `bash` summary already gives its duration ("code 0 in 0.8 s"): do not repeat it.
            let has_duration = target.ends_with(" s") && (target.contains(" en ") || target.contains(" in "));
            if let Some(secs) = line.secs.filter(|s| *s >= 0.05 && !has_duration) {
                spans.push(Span::styled(format!(" · {}", seconds(secs)), dim));
            }
            if let Some((added, removed)) = line.detail.as_deref().and_then(diff_header) {
                spans.extend(diff_counts(added, removed, colors, g));
            }
        }
        // A call fits on one line, cut with a "…"; Ctrl+O shows it in full.
        if opts.expanded {
            push_wrapped(rows, spans, Span::raw(indent), width);
            if let Some(diff) = line.detail.as_deref().filter(|d| d.starts_with("@@ ")) {
                render_diff(rows, diff, colors, width, indent.len() + 2);
            }
        } else {
            let mut row = vec![Span::raw(indent)];
            row.extend(truncate_spans(spans, width.saturating_sub(indent.len()), g));
            rows.push(TuiLine::from(row));
        }
    }
}

/// Counts in the header of a tool's diff (`@@ <line> +<added> -<removed>`, see
/// `po_tools::diff`): `(added, removed)`.
fn diff_header(diff: &str) -> Option<(usize, usize)> {
    let mut parts = diff.lines().next()?.strip_prefix("@@ ")?.split(' ').skip(1);
    let added = parts.next()?.strip_prefix('+')?.parse().ok()?;
    let removed = parts.next()?.strip_prefix('-')?.parse().ok()?;
    Some((added, removed))
}

/// `▲3 ▼1`: lines added in green, removed in red.
fn diff_counts(added: usize, removed: usize, colors: &Palette, g: &Glyphs) -> Vec<Span<'static>> {
    let (up, down) = if g.boxed { ("▲", "▼") } else { ("+", "-") };
    let mut spans = Vec::new();
    if added > 0 {
        spans.push(Span::styled(format!(" {up}{added}"), colors.style(Color::Green, false)));
    }
    if removed > 0 {
        spans.push(Span::styled(format!(" {down}{removed}"), colors.style(Color::Red, false)));
    }
    spans
}

/// The lines of a change, under its call: removed in red, added in green, context dimmed. Each
/// line is cut to the width rather than wrapped, like a terminal diff.
fn render_diff(rows: &mut Vec<TuiLine<'static>>, diff: &str, colors: &Palette, width: usize, indent: usize) {
    let dim = colors.style(Color::DarkGray, true);
    let mut number = diff.lines().next().and_then(|h| h.strip_prefix("@@ ")?.split(' ').next()?.parse::<usize>().ok()).unwrap_or(1);
    let room = width.saturating_sub(indent + 6).max(8);
    for line in diff.lines().skip(1) {
        let (mark, text) = line.split_at(line.char_indices().nth(1).map_or(line.len(), |(i, _)| i));
        let (style, shown_number) = match mark {
            "+" => (colors.style(Color::Green, false), None),
            "-" => (colors.style(Color::Red, false), Some(number)),
            " " => (dim, Some(number)),
            _ => {
                rows.push(TuiLine::from(Span::styled(format!("{}{line}", " ".repeat(indent + 5)), dim)));
                continue;
            }
        };
        if mark != "+" {
            number += 1;
        }
        let label = shown_number.map(|n| format!("{n:>4} ")).unwrap_or_else(|| "     ".to_owned());
        let body: String = text.chars().take(room).collect();
        rows.push(TuiLine::from(vec![
            Span::raw(" ".repeat(indent)),
            Span::styled(label, dim),
            Span::styled(format!("{mark}{body}"), style),
        ]));
    }
}

/// Cuts a screen row to `width` columns (status bar, headers).
pub fn clip(spans: Vec<Span<'static>>, width: usize, unicode: UnicodeLevel) -> Vec<Span<'static>> {
    truncate_spans(spans, width, &Glyphs::for_level(unicode))
}

/// Cuts styled fragments to `width` columns, ending with "…" when text is missing.
fn truncate_spans(spans: Vec<Span<'static>>, width: usize, g: &Glyphs) -> Vec<Span<'static>> {
    let ellipsis = if g.boxed { "…" } else { "~" };
    let total: usize = spans.iter().map(|s| display_width(&s.content, UnicodeLevel::Full)).sum();
    if total <= width {
        return spans;
    }
    let mut out = Vec::new();
    let mut left = width.saturating_sub(1);
    for span in spans {
        if left == 0 {
            break;
        }
        let mut text = String::new();
        for c in span.content.chars() {
            let cw = display_width(c.encode_utf8(&mut [0; 4]), UnicodeLevel::Full);
            if cw > left {
                left = 0;
                break;
            }
            text.push(c);
            left -= cw;
        }
        out.push(Span::styled(text, span.style));
    }
    out.push(Span::raw(ellipsis));
    out
}

/// Items shown of a folded list; a touch (or Ctrl+O) shows the rest.
const FOLDED_ITEMS: usize = 8;
/// Rows of a folded description.
const FOLDED_DETAIL_ROWS: usize = 2;

/// Command report: boxed when space allows, simply indented otherwise.
///
/// Structured lines adapt to the width: an item (name and description) fits on two columns when
/// the screen is wide, and stacks - name, then indented description - on a phone. Folded, the
/// card shows the first items and cuts long descriptions; a touch expands it fully.
fn render_card(rows: &mut Vec<TuiLine<'static>>, block: &[Line], expanded: bool, colors: &Palette, g: &Glyphs, width: usize) {
    let border = colors.style(Color::DarkGray, true);
    let title_style = colors.style(Color::Cyan, false).add_modifier(Modifier::BOLD);
    let title = block.iter().find(|l| l.kind == LineKind::CardTitle).map(|l| l.text.clone()).unwrap_or_default();
    let body: Vec<&Line> = block.iter().filter(|l| l.kind != LineKind::CardTitle).collect();
    let boxed = g.boxed && width >= 30;
    let inner = if boxed { width - 4 } else { width.saturating_sub(2) };
    let content = card_body(&body, inner, expanded, colors, g);

    if !boxed {
        if !title.is_empty() {
            rows.push(TuiLine::from(vec![
                Span::styled(format!("{} ", g.folded), border),
                Span::styled(title, title_style),
            ]));
        }
        for mut row in content {
            row.insert(0, Span::raw("  "));
            rows.push(TuiLine::from(row));
        }
        return;
    }

    // A too long title (command with arguments) is cut: it must not break through the frame.
    let title = po_term::width::truncate(&title, width.saturating_sub(6), UnicodeLevel::Full).to_owned();
    let title_text = if title.is_empty() { String::new() } else { format!(" {title} ") };
    let used = display_width(&title_text, UnicodeLevel::Full);
    let mut top = vec![Span::styled("╭─", border)];
    if title == po_i18n::t!("labs.card_title") {
        top.extend(wave(&title_text, colors, true));
    } else {
        top.push(Span::styled(title_text, title_style));
    }
    top.push(Span::styled(format!("{}╮", "─".repeat((width - 3).saturating_sub(used))), border));
    rows.push(TuiLine::from(top));
    for mut row in content {
        let filled: usize = row.iter().map(|s| display_width(&s.content, UnicodeLevel::Full)).sum();
        row.insert(0, Span::styled("│ ", border));
        row.push(Span::raw(" ".repeat(inner.saturating_sub(filled))));
        row.push(Span::styled(" │", border));
        rows.push(TuiLine::from(row));
    }
    rows.push(TuiLine::from(Span::styled(format!("╰{}╯", "─".repeat(width - 2)), border)));
}

/// Screen rows of a card's content, without its frame.
fn card_body(body: &[&Line], inner: usize, expanded: bool, colors: &Palette, g: &Glyphs) -> Vec<Vec<Span<'static>>> {
    let dim = colors.style(Color::DarkGray, true);
    let name_style = colors.style(Color::Cyan, false).add_modifier(Modifier::BOLD);
    let ellipsis = if g.boxed { "…" } else { "~" };
    let width_of = |text: &str| display_width(text, UnicodeLevel::Full);
    // Two columns when the screen is wide and the name leaves real width to its description; a
    // name that is too long goes above, without making the others stack.
    let name_limit = (inner / 3).min(26);
    let name_column = body
        .iter()
        .filter(|l| l.kind == LineKind::CardItem)
        .map(|l| width_of(&l.text))
        .filter(|w| *w <= name_limit)
        .max()
        .unwrap_or(0);
    let key_column = body.iter().filter(|l| l.kind == LineKind::CardField).map(|l| width_of(&l.text)).max().unwrap_or(0).min(20);
    let fields_inline = key_column + 2 < inner / 2;

    let folded = |mut rows: Vec<Vec<Span<'static>>>| {
        if !expanded && rows.len() > FOLDED_DETAIL_ROWS {
            rows.truncate(FOLDED_DETAIL_ROWS);
            if let Some(last) = rows.last_mut() {
                last.push(Span::styled(ellipsis, dim));
            }
        }
        rows
    };

    let mut out: Vec<Vec<Span<'static>>> = Vec::new();
    // The cap applies per section: a long first section must not empty the others.
    let mut items = 0;
    let mut hidden = 0;
    let more = |out: &mut Vec<Vec<Span<'static>>>, hidden: &mut usize| {
        if *hidden > 0 {
            out.push(vec![Span::styled(
                format!("{ellipsis} {}", po_i18n::t!("view.card.more", n = hidden)),
                dim.add_modifier(Modifier::ITALIC),
            )]);
            *hidden = 0;
        }
    };
    for line in body {
        if line.kind != LineKind::CardItem {
            more(&mut out, &mut hidden);
        }
        match line.kind {
            LineKind::CardSection => {
                items = 0;
                if !out.is_empty() {
                    out.push(Vec::new());
                }
                out.push(vec![Span::styled(line.text.clone(), colors.style(Color::Magenta, false).add_modifier(Modifier::BOLD))]);
            }
            LineKind::CardItem => {
                items += 1;
                if !expanded && items > FOLDED_ITEMS {
                    hidden += 1;
                    continue;
                }
                let detail = line.detail.clone().unwrap_or_default();
                if inner >= 56 && width_of(&line.text) <= name_column {
                    let room = inner.saturating_sub(name_column + 2).max(8);
                    let desc = folded(if detail.is_empty() { vec![Vec::new()] } else { wrap_spans(vec![Span::styled(detail, dim)], room) });
                    for (i, mut row) in desc.into_iter().enumerate() {
                        let lead = if i == 0 {
                            let pad = name_column.saturating_sub(width_of(&line.text));
                            vec![Span::styled(line.text.clone(), name_style), Span::raw(" ".repeat(pad + 2))]
                        } else {
                            vec![Span::raw(" ".repeat(name_column + 2))]
                        };
                        let mut full = lead;
                        full.append(&mut row);
                        out.push(full);
                    }
                } else {
                    for row in wrap_spans(vec![Span::styled(line.text.clone(), name_style)], inner) {
                        out.push(row);
                    }
                    if !detail.is_empty() {
                        for mut row in folded(wrap_spans(vec![Span::styled(detail, dim)], inner.saturating_sub(2))) {
                            row.insert(0, Span::raw("  "));
                            out.push(row);
                        }
                    }
                }
            }
            LineKind::CardField => {
                let value = line.detail.clone().unwrap_or_default();
                if fields_inline {
                    let room = inner.saturating_sub(key_column + 2).max(8);
                    for (i, mut row) in wrap_spans(vec![Span::raw(value)], room).into_iter().enumerate() {
                        let mut full = if i == 0 {
                            let pad = key_column.saturating_sub(width_of(&line.text));
                            vec![Span::styled(line.text.clone(), dim), Span::raw(" ".repeat(pad + 2))]
                        } else {
                            vec![Span::raw(" ".repeat(key_column + 2))]
                        };
                        full.append(&mut row);
                        out.push(full);
                    }
                } else {
                    out.push(vec![Span::styled(line.text.clone(), dim)]);
                    for mut row in wrap_spans(vec![Span::raw(value)], inner.saturating_sub(2)) {
                        row.insert(0, Span::raw("  "));
                        out.push(row);
                    }
                }
            }
            kind => {
                let style = match kind {
                    LineKind::CardWarn => colors.style(Color::Yellow, false),
                    LineKind::CardDim => dim.add_modifier(Modifier::ITALIC),
                    _ => Style::default(),
                };
                out.extend(wrap_spans(vec![Span::styled(line.text.clone(), style)], inner));
            }
        }
    }
    more(&mut out, &mut hidden);
    out
}

/// Goal of a subagent in one sentence: the first of its brief, bounded.
pub fn goal_summary(task: &str) -> String {
    let flat = task.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = flat
        .char_indices()
        .find(|&(i, c)| matches!(c, '.' | '!' | '?') && flat[i + c.len_utf8()..].starts_with(' '))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(flat.len());
    let sentence = flat[..end].trim_end_matches(['.', '!', '?']);
    // Details in parentheses or after a comma (paths, formatting instructions) lengthen the
    // text without saying anything about the goal: observed, "Analyze the Strata code, located
    // in D:\AI\Strata (bash path: … " overflowed onto three lines.
    // Parentheses are removed, not cut at: "In the workspace (…), read a.txt" lost its verb when
    // cutting before them (observed).
    let mut stripped = String::new();
    let mut depth = 0usize;
    for c in sentence.chars() {
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            _ if depth == 0 => stripped.push(c),
            _ => {}
        }
    }
    let stripped = stripped.split_whitespace().collect::<Vec<_>>().join(" ").replace(" ,", ",");
    let core = stripped.as_str();
    const MAX: usize = 80;
    if core.chars().count() <= MAX {
        return core.to_owned();
    }
    // Cut at the last whole word.
    let cut: String = core.chars().take(MAX).collect();
    let cut = cut.rsplit_once(' ').map(|(head, _)| head).unwrap_or(&cut);
    format!("{}…", cut.trim_end_matches([',', ';', ':', ' ']))
}

fn seconds(secs: f64) -> String {
    if secs < 10.0 { format!("{secs:.1} s").replace('.', po_i18n::t!("view.meta.decimal")) } else { format!("{secs:.0} s") }
}

/// Adds the screen rows of a logical line, each preceded by the block's mark.
/// A line of a markdown table: `| a | b |`.
fn is_table_row(text: &str) -> bool {
    let t = text.trim();
    t.len() > 2 && t.starts_with('|') && t.ends_with('|')
}

/// The cells of a table row, trimmed.
fn table_cells(text: &str) -> Vec<String> {
    let t = text.trim();
    t[1..t.len() - 1].split('|').map(|c| c.trim().to_owned()).collect()
}

/// The `|---|:--:|` line under a table's header.
fn is_table_rule(cells: &[String]) -> bool {
    cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')))
}

/// A cell's spans, with its inline markdown (bold, code) and its width once drawn.
fn cell_spans(text: &str, colors: &Palette) -> (Vec<Span<'static>>, String) {
    use crate::view::{Emphasis, inline_markdown};
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let mut plain = String::new();
    let spans = inline_markdown(text)
        .into_iter()
        .map(|(piece, emphasis)| {
            plain.push_str(&piece);
            match emphasis {
                Emphasis::Bold => Span::styled(piece, bold),
                Emphasis::Code => Span::styled(piece, colors.style(Color::Cyan, false)),
                Emphasis::Link => Span::styled(piece, crate::view::link_style(colors)),
                Emphasis::Plain => Span::raw(piece),
            }
        })
        .collect();
    (spans, plain)
}

/// A markdown table in aligned columns, its header in bold and underlined by a rule, as Claude's
/// interfaces show it. Wider than `width`: each row on its own line, cells separated by a bar,
/// rather than columns cut or wrapped into each other.
fn table_lines(texts: &[&str], width: usize, unicode: UnicodeLevel, colors: &Palette) -> Vec<Vec<Span<'static>>> {
    let rich = unicode >= UnicodeLevel::Bmp;
    let (bar, rule_ch, cross) = if rich { (" │ ", '─', "─┼─") } else { (" | ", '-', "-+-") };
    let dim = colors.style(Color::DarkGray, false);
    let rows: Vec<Vec<String>> = texts.iter().map(|t| table_cells(t)).collect();
    let header_rule = rows.get(1).is_some_and(|r| is_table_rule(r));
    let rows: Vec<Vec<String>> = rows.into_iter().filter(|r| !is_table_rule(r)).collect();
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let rendered: Vec<Vec<(Vec<Span<'static>>, usize)>> = rows
        .iter()
        .map(|row| {
            (0..columns)
                .map(|i| {
                    let (spans, plain) = cell_spans(row.get(i).map(String::as_str).unwrap_or(""), colors);
                    let w = display_width(&plain, unicode);
                    (spans, w)
                })
                .collect()
        })
        .collect();
    let widths: Vec<usize> = (0..columns).map(|i| rendered.iter().map(|r| r[i].1).max().unwrap_or(0)).collect();
    let total = widths.iter().sum::<usize>() + 3 * columns.saturating_sub(1);
    let fits = total <= width;
    let mut out = Vec::new();
    for (n, row) in rendered.into_iter().enumerate() {
        let header = header_rule && n == 0;
        let mut spans = Vec::new();
        for (i, (cell, w)) in row.into_iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(bar, dim));
            }
            let cell = if header {
                cell.into_iter().map(|s| { let style = s.style.add_modifier(Modifier::BOLD); Span::styled(s.content, style) }).collect()
            } else {
                cell
            };
            spans.extend(cell);
            if fits && i + 1 < columns {
                spans.push(Span::raw(" ".repeat(widths[i].saturating_sub(w))));
            }
        }
        out.push(spans);
        if header && fits {
            let rule: Vec<String> = widths.iter().map(|w| rule_ch.to_string().repeat(*w)).collect();
            out.push(vec![Span::styled(rule.join(cross), dim)]);
        }
    }
    out
}

fn push_wrapped(rows: &mut Vec<TuiLine<'static>>, spans: Vec<Span<'static>>, prefix: Span<'static>, width: usize) {
    let room = width.saturating_sub(display_width(&prefix.content, UnicodeLevel::Full)).max(4);
    for mut row in wrap_spans(spans, room) {
        row.insert(0, prefix.clone());
        rows.push(TuiLine::from(row));
    }
}

/// Wraps styled fragments to `width` columns, at spaces only. A word can change style in its
/// middle (`` `Parser`, `` : code then a comma): the break is decided on the text, not on the
/// fragments - otherwise the comma went alone onto the next line (observed). A word longer than
/// the line is cut: better a cut path than an overflowing one. An empty line gives an empty
/// screen row, to keep paragraphs.
pub fn wrap_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Vec<Span<'static>>> {
    let width = width.max(1);
    // Indent of continuation lines: the continuation of a bullet or indented line aligns under
    // its text, not against the edge - otherwise a wrapped list reads like running text.
    let hang = hanging_indent(&spans).min(width / 2);

    // Words: leading spaces then non-blank characters, each keeping its style.
    type Word = Vec<(char, Style)>;
    let mut words: Vec<Word> = Vec::new();
    let mut current: Word = Vec::new();
    for span in &spans {
        for c in span.content.chars() {
            if c == ' ' && current.iter().any(|(ch, _)| *ch != ' ') {
                words.push(std::mem::take(&mut current));
            }
            current.push((c, span.style));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }

    let char_width = |c: char| display_width(c.encode_utf8(&mut [0; 4]), UnicodeLevel::Full);
    let mut rows: Vec<Vec<(char, Style)>> = vec![Vec::new()];
    let mut used = 0usize;
    for word in words {
        let room = if rows.len() == 1 { width } else { (width - hang).max(1) };
        let w: usize = word.iter().map(|(c, _)| char_width(*c)).sum();
        if used + w <= room {
            used += w;
            rows.last_mut().expect("at least one row").extend(word);
            continue;
        }
        // The word does not fit: onto a new row, without its leading spaces.
        let word: Word = word.into_iter().skip_while(|(c, _)| *c == ' ').collect();
        if used > 0 {
            rows.push(Vec::new());
            used = 0;
        }
        for (c, style) in word {
            let room = if rows.len() == 1 { width } else { (width - hang).max(1) };
            let cw = char_width(c);
            if used + cw > room && used > 0 {
                rows.push(Vec::new());
                used = 0;
            }
            rows.last_mut().expect("at least one row").push((c, style));
            used += cw;
        }
    }

    // Back to fragments: consecutive characters of the same style are grouped.
    rows.into_iter()
        .enumerate()
        .map(|(index, row)| {
            let mut out: Vec<Span<'static>> = Vec::new();
            if index > 0 && hang > 0 {
                out.push(Span::raw(" ".repeat(hang)));
            }
            let mut text = String::new();
            let mut style: Option<Style> = None;
            for (c, s) in row {
                if style.is_some_and(|current| current != s) {
                    out.push(Span::styled(std::mem::take(&mut text), style.expect("checked")));
                }
                style = Some(s);
                text.push(c);
            }
            if let Some(style) = style {
                out.push(Span::styled(text, style));
            }
            out
        })
        .collect()
}

/// Continuation indent of a line: its indentation, plus the width of its bullet if it has one
/// (`- `, `• `, `* `, `1. `).
fn hanging_indent(spans: &[Span<'static>]) -> usize {
    let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
    let rest = text.trim_start_matches(' ');
    let lead = text.len() - rest.len();
    let bullet = ["- ", "• ", "* ", "+ "].iter().find(|b| rest.starts_with(**b)).map(|b| b.chars().count());
    let numbered = {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        (digits > 0 && rest[digits..].starts_with(". ")).then_some(digits + 2)
    };
    lead + bullet.or(numbered).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use po_term::ColorDepth;

    #[test]
    fn a_markdown_table_is_laid_out_in_columns() {
        let colors = Palette::new(ColorDepth::TrueColor);
        let rows = ["| Méthode | Réussite |", "|---|---|", "| builder | **6/6** |", "| auto | 4/6 |"];
        let lines: Vec<String> = table_lines(&rows, 80, UnicodeLevel::Bmp, &colors)
            .into_iter()
            .map(|spans| spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert_eq!(lines, ["Méthode │ Réussite", "────────┼─────────", "builder │ 6/6", "auto    │ 4/6"]);
        // Too wide: one row per line, nothing cut.
        let narrow: Vec<String> = table_lines(&rows, 10, UnicodeLevel::Bmp, &colors)
            .into_iter()
            .map(|spans| spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert_eq!(narrow, ["Méthode │ Réussite", "builder │ 6/6", "auto │ 4/6"]);
    }

    #[test]
    fn an_image_shows_as_a_thumbnail_with_a_link_to_open_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shot.png");
        image::RgbImage::from_pixel(80, 40, image::Rgb([200, 30, 30])).save(&path).unwrap();
        let path = path.display().to_string();
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let opts = Options { width: 60, unicode: UnicodeLevel::Full, expanded: false, live: false, frame: 0, verbosity: Verbosity::High };
        let lines = [Line::new(LineKind::Image, path.clone())];
        let (rows, _) = tail_rows(&lines, &opts, &Palette::new(ColorDepth::TrueColor), usize::MAX);
        let thumbnail = rows.iter().filter(|r| text_of(r).contains('▀')).count();
        assert!(thumbnail >= 5, "a thumbnail of several rows: {thumbnail}");
        assert!(rows.iter().any(|r| r.spans.iter().any(|s| s.style.bg == Some(Color::Rgb(200, 30, 30)))));
        let link = rows.iter().map(text_of).find(|t| t.contains("shot.png")).expect("the line to open it");
        assert!(link.contains("cliquer pour ouvrir"), "{link}");
        assert_eq!(crate::links::find("↗ shot.png"), Some(format!("{}{path}", crate::thumbnail::LINK)));
        // Without colors: only the line, no thumbnail.
        let (plain, _) = tail_rows(&lines, &opts, &Palette::new(ColorDepth::None), usize::MAX);
        assert!(!plain.iter().any(|r| text_of(r).contains('▀')));
    }

    fn text_of(row: &TuiLine) -> String {
        row.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn rendered(lines: &[Line], width: u16, expanded: bool) -> Vec<String> {
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let opts = Options { width, unicode: UnicodeLevel::Full, expanded, live: false, frame: 0, verbosity: Verbosity::High };
        let (rows, start) = tail_rows(lines, &opts, &Palette::new(ColorDepth::None), usize::MAX);
        assert!(start);
        rows.iter().map(text_of).collect()
    }

    fn rendered_at(lines: &[Line], verbosity: Verbosity, expanded: bool, live: bool) -> Vec<String> {
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let opts = Options { width: 70, unicode: UnicodeLevel::Full, expanded, live, frame: 0, verbosity };
        let (rows, _) = tail_rows(lines, &opts, &Palette::new(ColorDepth::None), usize::MAX);
        rows.iter().map(text_of).collect()
    }

    fn a_busy_turn() -> Vec<Line> {
        vec![
            Line::new(LineKind::User, "add a setting"),
            Line::new(LineKind::ThinkingSummary, "Thought · 4 s · 300 tokens"),
            Line::new(LineKind::Tool, "read a.rs").with_secs(0.2),
            Line::new(LineKind::Tool, "grep verbosity").with_secs(0.1),
            Line::new(LineKind::ThinkingSummary, "Thought · 2 s · 120 tokens"),
            Line::new(LineKind::ToolError, "bash cargo test").with_secs(3.0),
            Line::new(LineKind::Assistant, "Done: the setting is in."),
        ]
    }

    #[test]
    fn medium_folds_the_work_of_a_turn_into_one_line() {
        let rows = rendered_at(&a_busy_turn(), Verbosity::Medium, false, false);
        // Checked without the words: another test may switch the language meanwhile.
        let work: Vec<_> = rows.iter().filter(|r| r.contains("▸")).collect();
        assert_eq!(work.len(), 1, "{rows:#?}");
        // Said in words: the reasoning, then what the three calls did, and the failure.
        assert!(work[0].matches(", ").count() >= 3, "{rows:#?}");
        assert!(!rows.iter().any(|r| r.contains("a.rs") || r.contains("Thought ·")), "steps hidden: {rows:#?}");
        assert!(rows.iter().any(|r| r.contains("Done: the setting is in.")), "the answer stays");
    }

    #[test]
    fn medium_expanded_shows_the_steps_and_live_shows_the_current_one() {
        let rows = rendered_at(&a_busy_turn(), Verbosity::Medium, true, false);
        assert!(rows.iter().any(|r| r.contains("a.rs")) && rows.iter().any(|r| r.contains("Thought")), "{rows:#?}");

        let mut running = a_busy_turn();
        running.pop();
        running.push(Line::new(LineKind::ToolRunning, "bash cargo build"));
        let rows = rendered_at(&running, Verbosity::Medium, false, true);
        assert!(rows.iter().any(|r| r.contains("bash cargo build")), "{rows:#?}");
    }

    #[test]
    fn an_edit_shows_its_counts_folded_and_its_lines_expanded() {
        let diff = "@@ 3 +1 -1\n b\n-old line\n+new line\n c";
        let lines = vec![
            Line::new(LineKind::Tool, "edit src/a.rs").with_secs(0.1).with_detail(diff),
            Line::new(LineKind::Tool, "read b.rs").with_secs(0.1),
        ];
        let folded = rendered_at(&lines, Verbosity::High, false, false);
        assert!(!folded.iter().any(|r| r.contains("old line")), "{folded:#?}");
        let expanded = rendered_at(&lines, Verbosity::High, true, false);
        let edit = expanded.iter().find(|r| r.contains("src/a.rs")).unwrap();
        assert!(edit.contains("▲1") && edit.contains("▼1"), "{expanded:#?}");
        assert!(expanded.iter().any(|r| r.contains("   4 -old line")), "numbered from the hunk: {expanded:#?}");
        assert!(expanded.iter().any(|r| r.contains("+new line")));
        let quiet = rendered_at(&lines, Verbosity::Medium, false, false);
        assert!(quiet.iter().any(|r| r.contains("▲1 ▼1")), "the work line sums the changes: {quiet:#?}");
    }

    #[test]
    fn high_starts_expanded_and_ctrl_o_folds() {
        assert_eq!(Verbosity::parse("détaillé"), Some(Verbosity::High));
        assert_eq!(Verbosity::parse("élevée"), Some(Verbosity::High));
        assert_eq!(Verbosity::parse("discret"), Some(Verbosity::Low));
        assert_eq!(Verbosity::parse("medium"), Some(Verbosity::Medium));
        assert_eq!(Verbosity::parse("loud"), None);
        let folded = rendered_at(&a_busy_turn(), Verbosity::High, false, false);
        let expanded = rendered_at(&a_busy_turn(), Verbosity::High, true, false);
        assert!(expanded.len() > folded.len(), "expanded shows more than folded");
    }

    #[test]
    fn the_former_stored_levels_keep_what_they_showed() {
        // "quiet" folded each stretch of work into a line: that is `medium` now.
        assert_eq!(Verbosity::stored("quiet"), Some(Verbosity::Medium));
        assert_eq!(Verbosity::stored("normal"), Some(Verbosity::Medium));
        assert_eq!(Verbosity::stored("verbose"), Some(Verbosity::High));
        assert_eq!(Verbosity::stored("low"), Some(Verbosity::Low));
        assert_eq!(Verbosity::default(), Verbosity::Medium);
    }

    /// A turn that talks between its tools, as local models do.
    fn a_chatty_turn() -> Vec<Line> {
        vec![
            Line::new(LineKind::User, "fix the map"),
            Line::new(LineKind::ThinkingSummary, "Thought · 4 s · 300 tokens"),
            Line::new(LineKind::Tool, "read a.ts").with_secs(0.2),
            Line::new(LineKind::Assistant, "I clean the test map now."),
            Line::new(LineKind::Tool, "edit a.ts").with_secs(0.1),
            Line::new(LineKind::Assistant, "Rebuild and final check."),
            Line::new(LineKind::Tool, "bash npm run build").with_secs(3.0),
            Line::new(LineKind::Assistant, "Done: the map is cleaned."),
            Line::new(LineKind::Summary, "55 tok/s · 1200 tokens"),
        ]
    }

    #[test]
    fn low_keeps_only_the_final_answer_of_a_finished_turn() {
        let rows = rendered_at(&a_chatty_turn(), Verbosity::Low, false, false);
        assert!(rows.iter().any(|r| r.contains("Done: the map is cleaned.")), "{rows:#?}");
        assert!(!rows.iter().any(|r| r.contains("I clean") || r.contains("Rebuild")), "no message in between: {rows:#?}");
        assert!(!rows.iter().any(|r| r.contains("a.ts") || r.contains("npm") || r.contains("▸")), "no work: {rows:#?}");
        // "Po" heads the answer, once.
        assert_eq!(rows.iter().filter(|r| r.trim_start_matches(['▌', ' ']) == "Po").count(), 1, "{rows:#?}");
        // The same turn at `medium` keeps the messages in between.
        let medium = rendered_at(&a_chatty_turn(), Verbosity::Medium, false, false);
        assert!(medium.iter().any(|r| r.contains("I clean")), "{medium:#?}");
        // Ctrl+O shows everything again.
        let expanded = rendered_at(&a_chatty_turn(), Verbosity::Low, true, false);
        assert!(expanded.iter().any(|r| r.contains("I clean")) && expanded.iter().any(|r| r.contains("npm run build")));
    }

    #[test]
    fn low_shows_one_line_of_what_the_model_does_now() {
        let mut lines = a_chatty_turn();
        lines.truncate(6);
        let at = |lines: &[Line]| -> Vec<String> {
            let rows = rendered_at(lines, Verbosity::Low, false, true);
            rows.into_iter().filter(|r| !r.is_empty() && !r.contains("fix the map") && !r.contains("Vous") && !r.contains("You")).collect()
        };
        // Writing between two tools: one line, what is being written by its end.
        let rows = at(&lines);
        assert_eq!(rows.len(), 1, "{rows:#?}");
        // Checked mostly without the words: another test may switch the language meanwhile.
        assert!(rows[0].contains("final check") && rows[0].contains(" 2 "), "{rows:#?}");
        // A tool running: what it does, in the present.
        lines.push(Line::new(LineKind::ToolRunning, "bash npm run build"));
        let rows = at(&lines);
        assert_eq!(rows.len(), 1, "{rows:#?}");
        assert!(rows[0].contains(" npm run build"), "{rows:#?}");
        // Back from the tool: the model reads what came back.
        lines.pop();
        lines.push(Line::new(LineKind::Tool, "bash npm run build").with_secs(3.0));
        let rows = at(&lines);
        assert!(rows.len() == 1 && rows[0].contains("Analys"), "{rows:#?}");
        // Thinking, streamed: only that it thinks, never the reasoning itself.
        lines.push(Line::new(LineKind::ThinkingSummary, "Réflexion…"));
        lines.push(Line::new(LineKind::Thinking, "the build passed, now the tests"));
        let rows = at(&lines);
        assert!(rows.len() == 1 && !rows[0].contains("now the tests") && rows[0].contains(" 3 "), "{rows:#?}");
    }

    #[test]
    fn low_shows_the_answer_of_a_finished_turn_even_when_work_lands_after_it() {
        let mut lines = a_chatty_turn();
        // A reasoning header placed after the answer, before the closing row.
        lines.insert(8, Line::new(LineKind::ThinkingSummary, "Thought · 1 s"));
        let rows = rendered_at(&lines, Verbosity::Low, false, false);
        assert!(rows.iter().any(|r| r.contains("Done: the map is cleaned.")), "the answer is shown: {rows:#?}");
        assert!(!rows.iter().any(|r| r.contains("▸")), "no folded work line left: {rows:#?}");
    }

    #[test]
    fn low_keeps_the_work_of_a_turn_without_answer() {
        let mut lines = a_chatty_turn();
        lines.truncate(7);
        let rows = rendered_at(&lines, Verbosity::Low, false, false);
        assert!(rows.iter().any(|r| r.contains("▸")), "a cut turn shows its work folded: {rows:#?}");
        assert!(!rows.iter().any(|r| r.contains("Rebuild")), "{rows:#?}");
    }

    #[test]
    fn a_file_tool_says_its_verb_once() {
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let lines = vec![Line::new(LineKind::Tool, "edit modifié src/scenes/GameScene.ts").with_secs(0.1)];
        let rows = rendered_at(&lines, Verbosity::Medium, false, false);
        let row = rows.iter().find(|r| r.contains("src/scenes/GameScene.ts")).expect("the row");
        assert!(row.to_lowercase().matches("modifié").count() <= 1, "{rows:#?}");
    }

    #[test]
    fn wrapping_keeps_the_mark_on_every_row_and_never_overflows() {
        let lines = vec![Line::new(LineKind::User, "a message long enough to have to wrap on a narrow screen")];
        for row in rendered(&lines, 24, false) {
            assert!(row.starts_with("▌ "), "{row}");
            assert!(display_width(&row, UnicodeLevel::Full) <= 24, "{row}");
        }
    }

    #[test]
    fn blocks_are_separated_and_po_announces_itself_only_once() {
        let lines = vec![
            Line::new(LineKind::User, "hello"),
            Line::new(LineKind::Assistant, "let me look"),
            Line::new(LineKind::Tool, "read a.rs").with_secs(0.1),
            Line::new(LineKind::Assistant, "it is done"),
        ];
        let rows = rendered(&lines, 60, false);
        assert_eq!(rows.iter().filter(|r| r.trim_end() == "▌ Po").count(), 1, "{rows:#?}");
        assert!(rows.contains(&String::new()), "an empty line between two blocks");
        assert!(rows.iter().any(|r| r.contains("✓ ") && r.contains("a.rs")));
    }

    #[test]
    fn tool_calls_are_described_in_words() {
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let one = vec![Line::new(LineKind::Tool, "read stats.py")];
        assert_eq!(describe_tools(&one).as_deref(), Some("Lu stats.py"));
        let ran = vec![Line::new(LineKind::Tool, "bash $ python -m unittest")];
        assert_eq!(describe_tools(&ran).as_deref(), Some("Exécuté python -m unittest"));
        let mixed = vec![
            Line::new(LineKind::Tool, "bash ls"),
            Line::new(LineKind::Tool, "bash cat a"),
            Line::new(LineKind::Tool, "read stats.py"),
            Line::new(LineKind::Tool, "edit stats.py"),
            Line::new(LineKind::Tool, "mcp__fs__stat x"),
        ];
        assert_eq!(
            describe_tools(&mixed).as_deref(),
            Some("2 commandes exécutées, 1 fichier lu, 1 fichier modifié, 1 outil")
        );
        let tasks = vec![Line::new(LineKind::Tool, "task explorer")];
        assert_eq!(describe_tools(&tasks), None, "a subagent is counted apart");
    }

    #[test]
    fn several_tools_fold_into_a_summary() {
        let lines = vec![
            Line::new(LineKind::Tool, "read a.rs").with_secs(0.2),
            Line::new(LineKind::ToolError, "bash cargo test").with_secs(3.0),
            Line::new(LineKind::Tool, "grep fn main").with_secs(0.1),
        ];
        let folded = rendered(&lines, 60, false);
        assert_eq!(folded.len(), 1, "{folded:#?}");
        assert!(
            folded[0].matches(", ").count() == 2 && folded[0].contains("1 échec") && folded[0].contains("3,3 s"),
            "{}",
            folded[0]
        );
        let expanded = rendered(&lines, 60, true);
        assert_eq!(expanded.len(), 4);
        assert!(expanded[2].contains("✗") && expanded[2].contains("cargo test"));
    }

    #[test]
    fn reasoning_stays_folded_unless_requested() {
        let lines = vec![
            Line::new(LineKind::ThinkingSummary, "Réflexion · 12 s · ~840 tokens"),
            Line::new(LineKind::Thinking, "weighing the options"),
        ];
        assert_eq!(rendered(&lines, 60, false), ["┊ Réflexion · 12 s · ~840 tokens"]);
        assert_eq!(rendered(&lines, 60, true).len(), 2);
    }

    #[test]
    fn a_card_is_boxed_at_the_exact_width() {
        let lines = vec![
            Line::new(LineKind::CardTitle, "/cache"),
            Line::new(LineKind::Card, "slot 0: free · 2436 tokens kept in cache"),
        ];
        let rows = rendered(&lines, 40, false);
        assert!(rows[0].starts_with("╭─ /cache "));
        for row in &rows {
            assert_eq!(display_width(row, UnicodeLevel::Full), 40, "{row}");
        }
        let long = vec![Line::new(LineKind::CardTitle, "/agents create a subagent that rereads every commit of the repository")];
        for row in rendered(&long, 40, false) {
            assert_eq!(display_width(&row, UnicodeLevel::Full), 40, "{row}");
        }
        let narrow = rendered(&lines, 20, false);
        assert!(narrow[0].contains("/cache") && !narrow[0].contains('╭'));
    }

    #[test]
    fn without_unicode_everything_stays_ascii() {
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let lines = vec![
            Line::new(LineKind::User, "hello"),
            Line::new(LineKind::Tool, "read a.rs"),
            Line::new(LineKind::Notice, "note"),
        ];
        let opts = Options { width: 40, unicode: UnicodeLevel::Ascii, expanded: false, live: false, frame: 0, verbosity: Verbosity::High };
        let (rows, _) = tail_rows(&lines, &opts, &Palette::new(ColorDepth::None), usize::MAX);
        for row in rows {
            assert!(text_of(&row).is_ascii(), "{}", text_of(&row));
        }
    }

    #[test]
    fn the_continuation_of_a_bullet_aligns_under_its_text() {
        let rows = wrap_spans(vec![Span::raw("  - read the code before editing it and respect its style")], 20);
        let texts: Vec<String> = rows.iter().map(|r| r.iter().map(|s| s.content.as_ref()).collect()).collect();
        assert!(texts.len() >= 3, "{texts:?}");
        for row in &texts[1..] {
            assert!(row.starts_with("    ") && !row.starts_with("     "), "{row:?}");
            assert!(display_width(row, UnicodeLevel::Full) <= 20, "{row:?}");
        }
        let numbered = wrap_spans(vec![Span::raw("12. a numbered list item that is rather long")], 16);
        let rest: String = numbered[1].iter().map(|s| s.content.as_ref()).collect();
        assert!(rest.starts_with("    "), "{rest:?}");
    }

    #[test]
    fn a_subagents_goal_stays_short() {
        assert_eq!(
            goal_summary(r"Analyze the Strata project code, located in D:\AI\Strata (bash path: /d/AI/Strata). Then report."),
            r"Analyze the Strata project code, located in D:\AI\Strata"
        );
        assert_eq!(
            goal_summary("In the workspace (test-project folder), read a.txt then b.txt. Return the content."),
            "In the workspace, read a.txt then b.txt"
        );
        let long = goal_summary(&"word ".repeat(60));
        assert!(long.ends_with('…') && long.chars().count() <= 81, "{long}");
        assert_eq!(goal_summary("Explore the project."), "Explore the project");
    }

    fn card(rows: Vec<Line>, width: u16, expanded: bool) -> Vec<String> {
        let mut all = vec![Line::new(LineKind::CardTitle, "/skills")];
        all.extend(rows);
        rendered(&all, width, expanded)
    }

    #[test]
    fn an_item_fits_on_two_columns_when_the_screen_allows() {
        let item = |n: &str, d: &str| Line::new(LineKind::CardItem, n).with_detail(d);
        let wide = card(vec![item("review", "rereads the code"), item("tests", "runs the tests")], 90, false);
        assert!(wide.iter().any(|l| l.contains("review") && l.contains("rereads the code")), "{wide:?}");
        // On a phone, the long name goes above its description.
        let long = "qwencloud-image-generation";
        let narrow = card(vec![item(long, "generates images")], 40, false);
        let i = narrow.iter().position(|l| l.contains(long)).unwrap();
        assert!(!narrow[i].contains("generates") && narrow[i + 1].contains("generates"), "{narrow:?}");
    }

    #[test]
    fn a_long_list_folds_section_by_section() {
        let mut lines = vec![Line::new(LineKind::CardSection, "Session")];
        lines.extend((0..12).map(|i| Line::new(LineKind::CardItem, format!("/c{i}")).with_detail("x")));
        lines.push(Line::new(LineKind::CardSection, "Models"));
        lines.push(Line::new(LineKind::CardItem, "/models").with_detail("list"));
        let folded = card(lines.clone(), 60, false).join("\n");
        assert!(folded.contains("4 de plus") && folded.contains("/models"), "{folded}");
        assert!(folded.find("4 de plus") < folded.find("Models"), "the mention follows its section");
        let expanded = card(lines, 60, true).join("\n");
        assert!(expanded.contains("/c11") && !expanded.contains("de plus"));
    }

    #[test]
    fn a_long_description_is_cut_then_read_in_full() {
        let desc = "word ".repeat(60);
        let lines = vec![Line::new(LineKind::CardItem, "name").with_detail(desc.trim())];
        let folded = card(lines.clone(), 40, false);
        assert!(folded.iter().filter(|l| l.contains("word")).count() <= FOLDED_DETAIL_ROWS);
        assert!(card(lines, 40, true).iter().filter(|l| l.contains("word")).count() > FOLDED_DETAIL_ROWS);
    }

    #[test]
    fn a_finished_reasoning_folds_even_mid_turn() {
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let mut lines = vec![Line::new(LineKind::ThinkingSummary, "Réflexion…")];
        lines.extend((0..20).map(|i| Line::new(LineKind::Thinking, format!("thought {i}"))));
        let opts = Options { width: 60, unicode: UnicodeLevel::Full, expanded: false, live: true, frame: 0, verbosity: Verbosity::High };
        let (rows, _) = tail_rows(&lines, &opts, &Palette::new(ColorDepth::None), usize::MAX);
        assert_eq!(rows.len(), 1 + LIVE_THINKING_ROWS, "live: only the last rows");
        assert!(text_of(rows.last().unwrap()).contains("thought 19"));
        // Once the header is closed (duration known), it folds, approval request or not.
        lines[0] = Line::new(LineKind::ThinkingSummary, "Réflexion · 11 s · ~434 tokens");
        let (rows, _) = tail_rows(&lines, &opts, &Palette::new(ColorDepth::None), usize::MAX);
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn a_subagent_shows_its_goal_and_expands_on_touch() {
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let task = "Explore the project and list the points to improve. First read the README, then src/.";
        let lines = vec![Line::new(LineKind::Delegation, "explorer · qwen").with_detail(task)];
        let folded = rendered(&lines, 60, false);
        assert!(folded[0].contains("◆ explorer") && folded[0].contains("qwen"));
        let flat = folded.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("Explore the project and list the points to improve"), "{flat}");
        assert!(!flat.contains("README"));
        // As soon as the subagent says what it is doing, that is what is displayed, not the brief.
        let followed = vec![lines[0].clone().with_progress("I am reading the README")];
        let flat = rendered(&followed, 60, false).join(" ");
        assert!(flat.contains("I am reading the README") && !flat.contains("Explore"), "{flat}");
        let opts = Options { width: 60, unicode: UnicodeLevel::Full, expanded: false, live: false, frame: 0, verbosity: Verbosity::High };
        let rows = tail_rows_keyed(&lines, &opts, &Palette::new(ColorDepth::None), usize::MAX, 100, &|key| key == 100);
        assert!(rows.keys.iter().all(|k| *k == Some(100)));
        let texts: Vec<String> = rows.rows.iter().map(text_of).collect();
        assert!(texts.join(" ").contains("README"), "toggled by touch: the whole brief");
    }

    #[test]
    fn blocks_with_nothing_to_expand_have_no_key() {
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let lines = vec![Line::new(LineKind::User, "hello"), Line::new(LineKind::ThinkingSummary, "Réflexion · 1 s")];
        let opts = Options { width: 60, unicode: UnicodeLevel::Full, expanded: false, live: false, frame: 0, verbosity: Verbosity::High };
        let rows = tail_rows_keyed(&lines, &opts, &Palette::new(ColorDepth::None), usize::MAX, 0, &|_| false);
        assert_eq!(rows.keys, vec![None, None, None, Some(1)], "You (2 rows), separator, reasoning");
    }

    #[test]
    fn a_tool_call_fits_on_one_row_without_a_duplicate_duration() {
        let lines = vec![
            Line::new(LineKind::Tool, "bash $ ls -d /d/Documents/Programmation/Projets/*/ 2>/dev/null - code 0 in 0.8 s")
                .with_secs(0.8),
        ];
        let folded = rendered(&lines, 40, false);
        assert_eq!(folded.len(), 1, "{folded:?}");
        assert!(folded[0].ends_with('…') && display_width(&folded[0], UnicodeLevel::Full) <= 40, "{}", folded[0]);
        assert!(!folded[0].contains('$'));
        let expanded = rendered(&lines, 40, true).join(" ");
        assert!(expanded.contains("in 0.8 s") && !expanded.contains("0,8 s"), "{expanded}");
    }

    #[test]
    fn punctuation_stays_attached_to_its_word_even_if_the_style_changes() {
        let code = Style::default().add_modifier(Modifier::BOLD);
        let spans = vec![
            Span::raw("Others: Apollo, "),
            Span::styled("Parser", code),
            Span::raw(", RestoreImagerPro, Unity"),
        ];
        let rows = wrap_spans(spans, 24);
        for row in &rows {
            let text: String = row.iter().map(|s| s.content.as_ref()).collect();
            assert!(!text.trim_start().starts_with(','), "{rows:?}");
        }
        let joined: String = rows.iter().flatten().map(|s| s.content.as_ref()).collect();
        assert!(joined.contains("Parser,"));
    }

    #[test]
    fn a_word_longer_than_the_line_is_cut() {
        let rows = wrap_spans(vec![Span::raw("crates/po-agent/src/subagents.rs")], 10);
        assert!(rows.len() >= 4);
        for row in rows {
            let w: usize = row.iter().map(|s| display_width(&s.content, UnicodeLevel::Full)).sum();
            assert!(w <= 10);
        }
    }

    #[test]
    fn only_the_last_lines_are_laid_out() {
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let lines: Vec<Line> = (0..500).map(|i| Line::new(LineKind::Notice, format!("note {i}"))).collect();
        let lines: Vec<Line> = lines.into_iter().flat_map(|l| [l, Line::new(LineKind::User, "x")]).collect();
        let opts = Options { width: 40, unicode: UnicodeLevel::Full, expanded: false, live: false, frame: 0, verbosity: Verbosity::High };
        let (rows, start) = tail_rows(&lines, &opts, &Palette::new(ColorDepth::None), 30);
        assert!(!start && rows.len() < 60);
    }
}
