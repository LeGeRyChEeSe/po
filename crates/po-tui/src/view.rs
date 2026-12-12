//! ratatui rendering.
//!
//! Rendering adapts to what `po-term` detected: rounded frames and Unicode symbols are only
//! emitted when the terminal renders them correctly, and the refresh is wrapped in DECSET 2026
//! when the terminal supports it - which is what prevents the tearing observed under tmux.

use std::io::{self, BufWriter, Write};

use po_term::width::{display_width, truncate};
use po_term::{ColorDepth, RenderProfile, Terminal, UnicodeLevel};
use ratatui::Terminal as RatatuiTerminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line as TuiLine, Span};
use ratatui::buffer::Buffer;
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget, Wrap};

use crate::state::Picker;
use crate::{App, shortcuts};

/// Enough for a full frame of a large terminal: Rust's standard output only buffers 1 KiB and
/// flushes at every line break, so a frame went out in dozens of pieces. Without synchronized
/// output (conhost, many SSH clients), the terminal displayed those pieces as they came: that
/// is the tearing.
const FRAME_BUFFER: usize = 256 * 1024;

pub struct Backend {
    terminal: RatatuiTerminal<CrosstermBackend<BufWriter<io::Stdout>>>,
    transcript_height: usize,
    /// Maximum scroll measured at the last draw, in screen rows.
    max_scroll: usize,
    /// Can the terminal wrap a refresh?
    sync_output: bool,
    /// Conversation area at the last draw, and the block of each of its rows: enough to know
    /// what a touch or a click designates.
    transcript_area: Rect,
    row_keys: Vec<Option<usize>>,
    /// Rows of each subagent in the small frame, and big card, at the last draw.
    panel_entries: Vec<(Rect, usize)>,
    card: Option<CardLayout>,
    /// Last drawn frame, for remote control (`po_ecran`).
    screen: Option<ratatui::buffer::Buffer>,
    /// "Dictate" button at the last draw.
    voice_area: Option<Rect>,
    /// Po Labs indicator, which a touch opens.
    labs_area: Option<Rect>,
    /// "‹ prev · next ›" row of the deck.
    deck_nav: Option<Rect>,
    /// Po Labs: its card, the proposal's two buttons, and the cross back to the user's session.
    labs_card: Option<Rect>,
    labs_yes: Option<Rect>,
    labs_later: Option<Rect>,
    labs_close: Option<Rect>,
    /// The verdict buttons of the change on trial, in the notebook.
    labs_verdicts: Vec<(Rect, crate::labs::Verdict)>,
    /// The buttons of the contribution on review, and its page arrows.
    labs_contribs: Vec<(Rect, crate::labs::ContribAction)>,
    labs_review_nav: Option<(Rect, Rect)>,
    /// How far the notebook in the big card scrolls, when it is open.
    labs_max: Option<usize>,
    /// The button of the pause line (the hand back), and the jobs indicator.
    hold_button: Option<Rect>,
    jobs_area: Option<Rect>,
    /// The rows of the open menu or catalog list, and the item each one shows.
    overlay_rows: Vec<(Rect, usize)>,
}

impl Backend {
    pub fn new(terminal: &Terminal) -> io::Result<Self> {
        let backend = CrosstermBackend::new(BufWriter::with_capacity(FRAME_BUFFER, io::stdout()));
        let mut ratatui = RatatuiTerminal::new(backend)?;
        // Differential rendering assumes a blank screen and does not redraw empty cells. A
        // terminal without an alternate screen, or whose alternate screen keeps its content,
        // used to leave leftovers of the startup banner in the middle of the conversation
        // (observed under ConPTY). Clearing once at the start costs nothing and lifts the
        // assumption.
        ratatui.clear()?;
        Ok(Self {
            terminal: ratatui,
            transcript_height: terminal.caps().size.1.saturating_sub(6) as usize,
            max_scroll: 0,
            sync_output: terminal.caps().sync_output,
            transcript_area: Rect::default(),
            row_keys: Vec::new(),
            panel_entries: Vec::new(),
            card: None,
            screen: None,
            voice_area: None,
            labs_area: None,
            deck_nav: None,
            labs_card: None,
            labs_yes: None,
            labs_later: None,
            labs_close: None,
            labs_verdicts: Vec::new(),
            labs_contribs: Vec::new(),
            labs_review_nav: None,
            labs_max: None,
            hold_button: None,
            jobs_area: None,
            overlay_rows: Vec::new(),
        })
    }

    /// The item of the open menu or catalog list under a click or a finger.
    pub fn overlay_row(&self, column: u16, row: u16) -> Option<usize> {
        self.overlay_rows
            .iter()
            .find(|(r, _)| column >= r.x && column < r.x + r.width && row >= r.y && row < r.y + r.height)
            .map(|(_, item)| *item)
    }

    /// What a click hits outside the conversation: cross, big card, small frame.
    pub fn hit(&self, column: u16, row: u16) -> crate::Hit {
        let inside = |r: Option<Rect>| {
            r.is_some_and(|r| column >= r.x && column < r.x + r.width && row >= r.y && row < r.y + r.height)
        };
        // A navigation row: left half, the previous card; right half, the next one.
        let side = |nav: Rect| if column < nav.x + nav.width / 2 { crate::Hit::CardPrev } else { crate::Hit::CardNext };
        if let Some(card) = &self.card {
            return if inside(Some(card.close)) {
                crate::Hit::MonitorClose
            } else if let Some(nav) = card.nav.filter(|n| inside(Some(*n))) {
                side(nav)
            } else if inside(Some(card.card)) {
                crate::Hit::MonitorCard
            } else {
                crate::Hit::None
            };
        }
        if let Some((_, action)) = self.labs_contribs.iter().find(|(r, _)| inside(Some(*r))) {
            return crate::Hit::LabsContrib(*action);
        }
        if let Some((prev, next)) = self.labs_review_nav {
            if inside(Some(prev)) {
                return crate::Hit::LabsReviewPrev;
            }
            if inside(Some(next)) {
                return crate::Hit::LabsReviewNext;
            }
        }
        if let Some((_, verdict)) = self.labs_verdicts.iter().find(|(r, _)| inside(Some(*r))) {
            return crate::Hit::LabsVerdict(*verdict);
        }
        if inside(self.labs_close) {
            return crate::Hit::LabsBack;
        }
        if inside(self.hold_button) {
            return crate::Hit::TakeBack;
        }
        if inside(self.jobs_area) {
            return crate::Hit::Jobs;
        }
        if inside(self.labs_yes) {
            return crate::Hit::LabsYes;
        }
        if inside(self.labs_later) {
            return crate::Hit::LabsLater;
        }
        if inside(self.labs_card) {
            return crate::Hit::LabsCard;
        }
        if inside(self.voice_area) {
            return crate::Hit::Voice;
        }
        if inside(self.labs_area) {
            return crate::Hit::Labs;
        }
        if let Some(nav) = self.deck_nav.filter(|n| inside(Some(*n))) {
            return side(nav);
        }
        match self.panel_entries.iter().find(|(r, _)| inside(Some(*r))) {
            Some((_, index)) => crate::Hit::MonitorPanel(*index),
            None => crate::Hit::None,
        }
    }

    /// Maximum scroll of the big card, or of the conversation when it is closed.
    pub fn card_max_scroll(&self) -> Option<usize> {
        self.card.as_ref().map(|c| c.max_scroll).or(self.labs_max)
    }

    /// Expandable block displayed at this screen position, and the conversation row where it was
    /// touched.
    pub fn block_at(&self, column: u16, row: u16) -> Option<(usize, u16)> {
        // Big card open: the blocks are the subagent's.
        if let Some(card) = &self.card {
            let area = card.body;
            if column < area.x || column >= area.x + area.width || row < area.y || row >= area.y + area.height {
                return None;
            }
            let offset = row - area.y;
            return card.keys.get(offset as usize).copied().flatten().map(|key| (key, offset));
        }
        let area = self.transcript_area;
        if column < area.x || column >= area.x + area.width || row < area.y || row >= area.y + area.height {
            return None;
        }
        let offset = row - area.y;
        self.row_keys.get(offset as usize).copied().flatten().map(|key| (key, offset))
    }

    /// The screen as it has just been drawn, as text.
    /// The address of the link drawn under (`column`, `row`), if there is one: the underlined
    /// cells around it make its text, which [`crate::links`] knows.
    pub fn link_at(&self, column: u16, row: u16) -> Option<String> {
        let buffer = self.screen.as_ref()?;
        let area = buffer.area;
        if row < area.y || row >= area.y + area.height || column < area.x || column >= area.x + area.width {
            return None;
        }
        let linked = |x: u16| buffer[(x, row)].modifier.contains(Modifier::UNDERLINED);
        if !linked(column) {
            return None;
        }
        let mut start = column;
        while start > area.x && linked(start - 1) {
            start -= 1;
        }
        let mut end = column;
        while end + 1 < area.x + area.width && linked(end + 1) {
            end += 1;
        }
        let text: String = (start..=end).map(|x| buffer[(x, row)].symbol()).collect();
        crate::links::find(&text)
    }

    pub fn screen_text(&self) -> String {
        let Some(buffer) = &self.screen else { return String::new() };
        let area = buffer.area;
        let mut out = Vec::with_capacity(area.height as usize);
        for y in area.y..area.y + area.height {
            let mut row = String::new();
            for x in area.x..area.x + area.width {
                row.push_str(buffer[(x, y)].symbol());
            }
            out.push(row.trim_end().to_owned());
        }
        out.join("\n")
    }

    pub fn transcript_height(&self) -> usize {
        self.transcript_height.max(1)
    }

    pub fn max_scroll(&self) -> usize {
        self.max_scroll
    }

    /// Forgets what ratatui believes is displayed: the next frame is drawn in full. Used when
    /// someone else wrote on the screen (watchdog banner).
    pub fn invalidate(&mut self) -> io::Result<()> {
        self.terminal.clear()
    }

    pub fn draw(&mut self, app: &App, terminal: &Terminal) -> io::Result<()> {
        // Every frame is a sign of life for the watchdog; if it wrote in the meantime, the
        // screen is redrawn in full.
        crate::watchdog::beat();
        if crate::watchdog::take_scribbled() {
            self.terminal.clear()?;
        }
        // Wrapping the refresh asks the terminal to display it as one block rather than line by
        // line: without it, a full redraw under tmux visibly tears. The markers go through the
        // same buffer as the frame: written elsewhere, they could arrive out of order.
        if self.sync_output {
            let _ = self.terminal.backend_mut().write_all(b"\x1b[?2026h");
        }

        let caps = terminal.caps();
        let unicode = caps.unicode;
        let colors = Palette::new(caps.color);
        let rounded = terminal.profile() == RenderProfile::Rich && unicode >= UnicodeLevel::Bmp;

        // The useful height drives page scrolling; it is read before drawing, because the
        // borrow of the drawing buffer is exclusive.
        self.transcript_height =
            self.terminal.size().map(|s| s.height.saturating_sub(if s.height >= 24 { 9 } else { 7 })).unwrap_or(20) as usize;

        let mut transcript_rows = self.transcript_height;
        let mut max_scroll = self.max_scroll;
        let mut transcript_area = self.transcript_area;
        let mut row_keys: Vec<Option<usize>> = Vec::new();
        let mut panel_entries = Vec::new();
        let mut card = None;
        let mut screen = None;
        let mut voice_area = None;
        let mut labs_area = None;
        let mut labs_card = None;
        let mut labs_yes = None;
        let mut labs_later = None;
        let mut labs_close = None;
        let mut labs_verdicts = Vec::new();
        let mut labs_contribs = Vec::new();
        let mut labs_review_nav = None;
        let mut labs_max = None;
        let mut hold_button = None;
        let mut jobs_area = None;
        let mut overlay_rows = Vec::new();
        let mut deck_nav = None;
        let result: io::Result<()> = self
            .terminal
            .draw(|frame| {
                let area = frame.area();
                // The input grows with its content, never taking more than a third of the screen.
                let inner = area.width.saturating_sub(2).max(1) as usize;
                let wanted = crate::input::rows(app.input.text(), inner).len() as u16;
                let input_height = wanted.clamp(1, (area.height / 3).max(1)) + 2;
                // Messages waiting for the next safe point stay in sight, right above the input.
                let waiting = (app.queued.len().min(3) as u16).min(area.height / 4);
                // The Po Labs proposal: one row, two when the screen is narrow.
                // A pause of the local engine takes the proposal's place: it is what the turn waits on.
                let hold = app.model_hold.as_ref().map(|h| hold_lines(h, area.width as usize, &colors));
                let proposal = app.labs_proposal().filter(|_| hold.is_none()).map(|ask| labs_proposal_lines(app, ask, area.width as usize, &colors));
                let proposal_rows = hold.as_ref().map(|(lines, _)| lines.len() as u16).or(proposal.as_ref().map(|(lines, _)| lines.len() as u16)).unwrap_or(0);
                let warning_rows = if app.context_warning.is_some() { 1 } else { 0 };
                // Some air around the status line, as in Claude Code: stacked against the
                // conversation and the input, the bottom of the screen read as one block
                // (reported). Small screens (phone, split pane) keep every row for the text.
                let gap = u16::from(area.height >= 24);
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(1),            // session title
                        Constraint::Min(1),               // conversation
                        Constraint::Length(waiting),      // waiting messages
                        Constraint::Length(proposal_rows), // Po Labs proposal
                        Constraint::Length(gap),          // air above the bottom
                        Constraint::Length(warning_rows), // context warning
                        Constraint::Length(1),            // status
                        Constraint::Length(gap),          // air above the input
                        Constraint::Length(input_height), // input
                        Constraint::Length(1),            // information
                    ])
                    .split(area);
                if waiting > 0 {
                    frame.render_widget(queued_widget(app, chunks[2].width as usize, &colors, unicode), chunks[2]);
                }
                if let Some((lines, button)) = hold {
                    let zone = chunks[3];
                    hold_button = button.map(|(x, y, w)| Rect { x: zone.x + x, y: zone.y + y, width: w, height: 1 });
                    frame.render_widget(Paragraph::new(lines), zone);
                }
                if let Some((lines, buttons)) = proposal {
                    let zone = chunks[3];
                    let (yes, later) = buttons;
                    labs_yes = Some(Rect { x: zone.x + yes.0, y: zone.y + yes.1, width: yes.2, height: 1 });
                    labs_later = Some(Rect { x: zone.x + later.0, y: zone.y + later.1, width: later.2, height: 1 });
                    frame.render_widget(Paragraph::new(lines), zone);
                }
                if let Some(warning) = &app.context_warning {
                    let zone = chunks[5];
                    // Aligned with the conversation's marks, the sign alone in bold: a whole line of
                    // bold yellow read as one dense block (reported).
                    let mark = if unicode >= UnicodeLevel::Bmp { "⚠" } else { "!" };
                    let spans = vec![
                        // Two spaces after the sign: many terminals draw ⚠ two columns wide, over a
                        // single space, and the text then stuck to it.
                        Span::styled(format!("  {mark}  "), colors.style(Color::Yellow, false).add_modifier(Modifier::BOLD)),
                        Span::styled(warning.clone(), colors.style(Color::Yellow, false)),
                        Span::styled(format!(" · {}", po_i18n::t!("view.context_warning.hint")), colors.style(Color::DarkGray, true)),
                    ];
                    frame.render_widget(
                        Paragraph::new(TuiLine::from(crate::render::clip(spans, zone.width as usize, unicode))),
                        zone,
                    );
                }
                let chunks = [chunks[1], chunks[6], chunks[8], chunks[0], chunks[9]];

                if app.labs_front {
                    // The Po Labs session in front: its name in colors, and a cross back to the
                    // user's session, which waits behind.
                    let mut spans = crate::render::wave("Po Labs", &colors, true);
                    if let Some(title) = app.title.as_ref().filter(|t| t.as_str() != "Po Labs") {
                        spans.push(Span::styled(format!(" · {title}"), colors.style(Color::DarkGray, true)));
                    }
                    let row = chunks[3];
                    frame.render_widget(Paragraph::new(TuiLine::from(spans)).alignment(ratatui::layout::Alignment::Center), row);
                    let label = format!(" {} ✕ ", po_i18n::t!("tui.labs.back"));
                    let width = (label.chars().count() as u16).min(row.width);
                    let close = Rect { x: row.x + row.width - width, width, ..row };
                    frame.render_widget(Paragraph::new(Span::styled(label, colors.style(Color::Yellow, false))), close);
                    labs_close = Some(close);
                } else {
                    // Po Labs, when it has something to show, says where it stands in one line at
                    // the right of the title row: a card of its own in the conversation's column
                    // took up to half of the screen (reported). A touch opens its big card.
                    let row = chunks[3];
                    let labs = app.labs_card_shown().then(|| labs_top_line(app, (row.width / 2) as usize, &colors));
                    let labs_width = labs.as_ref().map_or(0, |l| l.width() as u16);
                    let title_len = app.title.as_ref().map_or(2, |t| t.chars().count()) as u16 + 4;
                    // Centered on the row when there is room on both sides, else on what is left.
                    let title_zone =
                        if labs_width == 0 || title_len + 2 * labs_width <= row.width { row } else { Rect { width: row.width - labs_width, ..row } };
                    frame.render_widget(title_widget(app, title_zone.width as usize, &colors), title_zone);
                    if let Some(line) = labs {
                        let spot = Rect { x: row.x + row.width - labs_width, width: labs_width, ..row };
                        frame.render_widget(Paragraph::new(line), spot);
                        labs_card = Some(spot);
                    }
                }
                // A running subagent's card lies over the conversation, at the top right: the
                // conversation keeps its width, and what the card covers shows when scrolled
                // (reported: a column of its own left an empty band under the card).
                let conversation = chunks[0];
                let column = monitor_column(app, conversation);
                let (widget, max, keys) = transcript_widget(app, unicode, &colors, conversation);
                max_scroll = max;
                row_keys = keys;
                transcript_area = conversation;
                if app.welcome_shown() {
                    // An empty session: the mascot in the middle, the start notices under it.
                    let notices = app.transcript.len() as u16;
                    let below = if notices == 0 { 0 } else { (notices * 2 + 1).min(conversation.height / 3) };
                    let top = Rect { height: conversation.height - below, ..conversation };
                    let block = crate::mascot::welcome(
                        app.welcome.0.elapsed(),
                        app.welcome.1,
                        terminal.caps().color,
                        &crate::statusline::project(),
                        crate::statusline::git().and_then(|g| g.branch).as_deref(),
                        unicode >= UnicodeLevel::Bmp,
                    );
                    let height = (block.len() as u16).min(top.height);
                    let area = Rect { y: top.y + (top.height - height) / 2, height, ..top };
                    frame.render_widget(Paragraph::new(block).alignment(ratatui::layout::Alignment::Center), area);
                    if below > 0 {
                        let rest = Rect { y: top.y + top.height, height: below, ..conversation };
                        let (widget, max, keys) = transcript_widget(app, unicode, &colors, rest);
                        max_scroll = max;
                        row_keys = keys;
                        transcript_area = rest;
                        frame.render_widget(widget, rest);
                    }
                } else {
                    frame.render_widget(widget, conversation);
                }
                if let Some(column) = column
                    && let Some((deck, nav)) = monitor_panel(frame, app, column, rounded, &colors, unicode)
                {
                    panel_entries = vec![(deck, app.front_card())];
                    deck_nav = nav;
                }
                if app.monitor_open {
                    let zone = Rect { y: chunks[3].y + 1, height: chunks[1].y.saturating_sub(chunks[3].y + 1), ..area };
                    card = monitor_card(frame, app, zone, rounded, &colors, unicode);
                } else if let Some(review) = &app.labs_review {
                    let zone = Rect { y: chunks[3].y + 1, height: chunks[1].y.saturating_sub(chunks[3].y + 1), ..area };
                    let (close, buttons, nav) = labs_review_card(frame, app, review, zone, rounded, &colors);
                    labs_close = Some(close);
                    labs_contribs = buttons;
                    labs_review_nav = nav;
                } else if app.labs_notebook_open {
                    let zone = Rect { y: chunks[3].y + 1, height: chunks[1].y.saturating_sub(chunks[3].y + 1), ..area };
                    let (close, verdicts, follow, max) = labs_notebook(frame, app, zone, rounded, &colors);
                    labs_max = Some(max);
                    labs_close = Some(close);
                    labs_verdicts = verdicts;
                    if follow.is_some() {
                        labs_yes = follow;
                    }
                }
                frame.render_widget(
                    status_widget(app, chunks[1].width as usize, &colors, unicode >= UnicodeLevel::Bmp),
                    chunks[1],
                );
                transcript_rows = chunks[0].height as usize;
                frame.render_widget(
                    input_widget(app, rounded, &colors, inner, (input_height - 2) as usize),
                    chunks[2],
                );
                // The "dictate" button takes the right of the information row, wide enough for a
                // finger; the information keeps the rest.
                let button = voice_button(app, unicode >= UnicodeLevel::Bmp, &colors);
                let button_width = button.as_ref().map(|b| b.width() as u16).unwrap_or(0).min(chunks[4].width / 2);
                // The Po Labs indicator, discreet but always there: when off, it invites to try.
                let labs = labs_indicator(app.labs, unicode >= UnicodeLevel::Bmp, &colors);
                let labs_width = (labs.width() as u16).min(chunks[4].width.saturating_sub(button_width) / 3);
                // The jobs running detached, when there are: ↓ (or a touch) lists them.
                if let Some(jobs) = jobs_indicator(&colors) {
                    let width = (jobs.width() as u16).min(chunks[4].width.saturating_sub(button_width + labs_width) / 3);
                    if width > 0 {
                        let spot = Rect { x: chunks[4].x + chunks[4].width - button_width - labs_width - width, width, ..chunks[4] };
                        frame.render_widget(Paragraph::new(jobs), spot);
                        jobs_area = Some(spot);
                    }
                }
                let labs_rect = Rect {
                    x: chunks[4].x + chunks[4].width - button_width - labs_width,
                    width: labs_width,
                    ..chunks[4]
                };
                frame.render_widget(Paragraph::new(labs), labs_rect);
                labs_area = Some(labs_rect);
                let jobs_width = jobs_area.map_or(0, |r: Rect| r.width);
                let info = Rect { width: chunks[4].width - button_width - labs_width - jobs_width, ..chunks[4] };
                frame.render_widget(meta_widget(app, info.width as usize, &colors, unicode >= UnicodeLevel::Bmp), info);
                if let Some(button) = button {
                    let area = Rect { x: info.x + info.width, width: button_width, ..chunks[4] };
                    frame.render_widget(Paragraph::new(button), area);
                    voice_area = Some(area);
                }

                // Completion suggestions, right above the input.
                let suggestions = app.suggestions();
                if !suggestions.is_empty()
                    && app.pending_approval.is_none()
                    && app.picker.is_none()
                    && app.panel.is_none()
                {
                    let shown = suggestions.len().min(crate::complete::MAX_SUGGESTIONS);
                    let height = shown as u16 + 2;
                    let width = area.width.min(72);
                    if chunks[2].y >= height {
                        let popup = Rect { x: area.x, y: chunks[2].y - height, width, height };
                        frame.render_widget(Clear, popup);
                        frame.render_widget(
                            suggestions_widget(&suggestions, app.completion_selected(), rounded, &colors, width),
                            popup,
                        );
                    }
                }

                if let Some(pending) = &app.pending_question {
                // Anchored above the input, across the full width: the question is read where one
                // answers, and the conversation stays visible above.
                let width = area.width;
                let inner = width.saturating_sub(4) as usize;
                let preview = pending
                    .request
                    .question
                    .options
                    .get(pending.selected)
                    .and_then(|o| o.preview.clone());
                let side = preview.is_some() && inner >= 96;
                let left_width = if side { inner / 2 } else { inner };
                let mut lines = question_lines(pending, left_width, &colors, unicode);
                let preview_lines = preview.map(|p| preview_lines(&p, if side { inner - left_width - 3 } else { inner }, &colors, unicode));
                if let (Some(extra), false) = (&preview_lines, side) {
                    lines.push(TuiLine::from(""));
                    lines.extend(extra.iter().cloned());
                }
                // The footer takes the full width, below the two columns.
                let footer = if pending.typing.is_some() {
                    po_i18n::t!("view.question.footer_typing").to_owned()
                } else if inner >= 70 {
                    po_i18n::t!("view.question.footer_wide", n = pending.choices())
                } else {
                    po_i18n::t!("view.question.footer_narrow", n = pending.choices())
                };
                let wanted = lines.len().max(preview_lines.as_ref().map(|p| p.len()).unwrap_or(0)) as u16 + 4;
                let height = wanted.min(chunks[2].y.saturating_sub(area.y)).max(3);
                let popup = Rect { x: area.x, y: chunks[2].y.saturating_sub(height), width, height };
                frame.render_widget(Clear, popup);
                let block = frame_block(format!(" {} ", po_i18n::t!("view.question.title")), rounded, &colors).border_style(colors.style(Color::Magenta, false));
                let inner_area = block.inner(popup);
                frame.render_widget(block, popup);
                let inner_area = Rect { x: inner_area.x + 1, width: inner_area.width.saturating_sub(2), ..inner_area };
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Min(1), Constraint::Length(1)])
                    .split(inner_area);
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        truncate(&footer, rows[1].width as usize, UnicodeLevel::Full).to_owned(),
                        colors.style(Color::Cyan, false),
                    )),
                    rows[1],
                );
                let inner_area = rows[0];
                if let (Some(extra), true) = (preview_lines, side) {
                    let halves = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([Constraint::Length(left_width as u16), Constraint::Length(1), Constraint::Min(1)])
                        .split(inner_area);
                    frame.render_widget(Paragraph::new(lines), halves[0]);
                    frame.render_widget(Paragraph::new(extra), halves[2]);
                } else {
                    frame.render_widget(Paragraph::new(lines), inner_area);
                }
            }

            if let Some(panel) = &app.panel {
                    // On a narrow screen the panel takes the whole screen: a centered frame would leave
                    // columns too short to read a value.
                    let popup = if area.width < 60 {
                        area
                    } else {
                        let height = (panel.rows().len() as u16 + 7).max(12).min(area.height.saturating_sub(2));
                        centered(area, 72, height)
                    };
                    frame.render_widget(Clear, popup);
                    frame.render_widget(
                        panel_widget(
                            panel,
                            rounded,
                            &colors,
                            unicode,
                            popup.width.saturating_sub(2) as usize,
                            popup.height,
                        ),
                        popup,
                    );
                }

                if let Some(finder) = &app.finder {
                    let height = (finder.matches().len().min(crate::settings::FINDER_ROWS) as u16 + 4).min(area.height);
                    let width = area.width.min(72);
                    let popup =
                        Rect { x: area.x + (area.width - width) / 2, y: area.y + 1.min(area.height), width, height };
                    frame.render_widget(Clear, popup);
                    frame.render_widget(
                        finder_widget(finder, rounded, &colors, width.saturating_sub(2) as usize),
                        popup,
                    );
                }

                if app.show_help {
                    let popup = centered(area, 56, (shortcuts().len() + 2) as u16);
                    frame.render_widget(Clear, popup);
                    frame.render_widget(help_widget(rounded, &colors), popup);
                }

                if let Some(picker) = &app.picker {
                    // The picker adapts to the screen: on a phone, it must neither overflow nor
                    // entirely hide the conversation.
                    let inner = area.width.min(74).saturating_sub(2) as usize;
                    let rows: usize = (0..picker.entries.len()).map(|i| picker.rows(i, inner, unicode, ">").len()).sum();
                    let picker_height = (rows as u16 + 5).min(area.height.saturating_sub(2));
                    let popup = centered(area, 74, picker_height);
                    frame.render_widget(Clear, popup);
                    // Two columns go to the borders: the useful width is the content's, not the
                    // frame's.
                    let usable = popup.width.saturating_sub(2) as usize;
                    frame.render_widget(picker_widget(picker, rounded, &colors, unicode, usable), popup);
                }

                if let Some(browser) = &app.catalog {
                    // As tall as the screen allows: it is a list to walk, and on a phone every
                    // row counts.
                    let popup = centered(area, 96, area.height.saturating_sub(2).max(8));
                    frame.render_widget(Clear, popup);
                    let (widget, rows) = catalog_widget(browser, rounded, &colors, unicode, popup);
                    frame.render_widget(widget, popup);
                    overlay_rows = row_rects(popup, rows);
                }

                if let Some(menu) = &app.menu {
                    let width = area.width.min(76);
                    let inner = width.saturating_sub(2) as usize;
                    // A title too long for the frame (a model's name in it) goes inside, whole,
                    // over as many rows as it needs, rather than cut by the border.
                    let title_fits = display_width(&menu.title, unicode) + 2 <= inner;
                    let heading: Vec<TuiLine> = if title_fits {
                        Vec::new()
                    } else {
                        let mut heading: Vec<TuiLine> = crate::render::wrap_spans(vec![Span::styled(po_term::width::sanitize_line(&menu.title), colors.style(Color::Cyan, false).add_modifier(Modifier::BOLD))], inner.max(8))
                            .into_iter()
                            .map(TuiLine::from)
                            .collect();
                        heading.push(TuiLine::from(""));
                        heading
                    };
                    let room = (area.height.saturating_sub(4) as usize).saturating_sub(heading.len());
                    let (body, rows) = menu_lines(menu, &colors, unicode, inner, room, app.frame);
                    let shift = heading.len();
                    let mut lines = heading;
                    lines.extend(body);
                    let rows: Vec<(usize, usize)> = rows.into_iter().map(|(line, item)| (line + shift, item)).collect();
                    let popup = centered(area, width, lines.len() as u16 + 2);
                    overlay_rows = row_rects(popup, rows);
                    frame.render_widget(Clear, popup);
                    frame.render_widget(
                        Paragraph::new(lines).block(
                            Block::default()
                                .title(if title_fits { format!(" {} ", menu.title) } else { String::new() })
                                .borders(Borders::ALL)
                                .border_type(if rounded { ratatui::widgets::BorderType::Rounded } else { ratatui::widgets::BorderType::Plain })
                                .border_style(colors.style(Color::Cyan, false)),
                        ),
                        popup,
                    );
                }

                if let Some(request) = &app.pending_approval {
                    // Like a question: anchored above the input, across the full width, and as tall as
                    // the command requires - a cut command or invisible keys make the decision
                    // impossible (observed on a phone).
                    let inner = area.width.saturating_sub(4) as usize;
                    let lines = approval_lines(&request.summary, inner, &colors);
                    let height = (lines.len() as u16 + 2).min(chunks[2].y.saturating_sub(area.y)).max(3);
                    let popup = Rect { x: area.x, y: chunks[2].y.saturating_sub(height), width: area.width, height };
                    frame.render_widget(Clear, popup);
                    let title = format!(" {} ", po_i18n::t!("view.approval.title", tool = request.tool));
                    let block = Block::default()
                        .borders(Borders::ALL)
                        .border_type(if rounded {
                            ratatui::widgets::BorderType::Rounded
                        } else {
                            ratatui::widgets::BorderType::Plain
                        })
                        .border_style(colors.style(Color::Yellow, false))
                        .title(Span::styled(title, colors.style(Color::Yellow, false).add_modifier(Modifier::BOLD)));
                    let inner_area = block.inner(popup);
                    frame.render_widget(block, popup);
                    let inner_area = Rect { x: inner_area.x + 1, width: inner_area.width.saturating_sub(2), ..inner_area };
                    // The footer stays visible even when the command is too long for the screen.
                    let rows = Layout::default()
                        .direction(Direction::Vertical)
                        .constraints([Constraint::Min(1), Constraint::Length(1)])
                        .split(inner_area);
                    let body: Vec<TuiLine> = lines[..lines.len().saturating_sub(1)].to_vec();
                    frame.render_widget(Paragraph::new(body), rows[0]);
                    if let Some(footer) = lines.last() {
                        frame.render_widget(Paragraph::new(footer.clone()), rows[1]);
                    }
                }
            })
            .map(|completed| {
                screen = Some(completed.buffer.clone());
            });

        if self.sync_output {
            let _ = self.terminal.backend_mut().write_all(b"\x1b[?2026l");
        }
        let _ = self.terminal.backend_mut().flush();
        self.transcript_height = transcript_rows;
        self.max_scroll = max_scroll;
        self.transcript_area = transcript_area;
        self.row_keys = row_keys;
        self.panel_entries = panel_entries;
        self.card = card;
        if screen.is_some() {
            self.screen = screen;
        }
        self.voice_area = voice_area;
        self.labs_area = labs_area;
        self.labs_card = labs_card;
        self.labs_yes = labs_yes;
        self.labs_later = labs_later;
        self.labs_close = labs_close;
        self.labs_verdicts = labs_verdicts;
        self.labs_contribs = labs_contribs;
        self.overlay_rows = overlay_rows;
        self.labs_review_nav = labs_review_nav;
        self.labs_max = labs_max;
        self.hold_button = hold_button;
        self.jobs_area = jobs_area;
        self.deck_nav = deck_nav;
        result
    }
}

/// `text` as spans with the cursor drawn over the character at `cursor` (counted in characters
/// from its start), or on a blank after the last one. Nothing is added within the text.
fn with_cursor(text: &str, cursor: Option<usize>, style: Style) -> Vec<Span<'static>> {
    let Some(cursor) = cursor else { return vec![Span::styled(text.to_owned(), style)] };
    use unicode_segmentation::UnicodeSegmentation;
    let on = style.add_modifier(Modifier::REVERSED);
    let before = crate::input::slice(text, 0, cursor);
    let rest = &text[before.len()..];
    let under = rest.graphemes(true).next().unwrap_or("");
    let mut spans = vec![Span::styled(before.to_owned(), style)];
    spans.push(Span::styled(if under.is_empty() { " " } else { under }.to_owned(), on));
    spans.push(Span::styled(rest[under.len()..].to_owned(), style));
    spans.retain(|s| !s.content.is_empty());
    spans
}

/// Colors, reduced to what the terminal can display.
pub struct Palette {
    depth: ColorDepth,
}

impl Palette {
    pub fn new(depth: ColorDepth) -> Self {
        Self { depth }
    }

    pub fn truecolor(&self) -> bool {
        self.depth == ColorDepth::TrueColor
    }

    /// Enough colors for an image thumbnail (256 or more).
    pub fn shows_images(&self) -> bool {
        matches!(self.depth, ColorDepth::Ansi256 | ColorDepth::TrueColor)
    }

    pub fn style(&self, color: Color, dim: bool) -> Style {
        if self.depth == ColorDepth::None {
            // Without color, we distinguish by intensity rather than flattening everything.
            return if dim { Style::default().add_modifier(Modifier::DIM) } else { Style::default() };
        }
        // The theme gives each role its color (`/theme`).
        let color = crate::theme::Theme::current().color(color, self.depth == ColorDepth::TrueColor);
        let style = Style::default().fg(color);
        if dim { style.add_modifier(Modifier::DIM) } else { style }
    }
}

/// Conversation laid out by blocks, maximum possible scroll, and the block of each visible row
/// (for touch).
fn transcript_widget<'a>(
    app: &'a App,
    unicode: UnicodeLevel,
    colors: &Palette,
    area: Rect,
) -> (Paragraph<'a>, usize, Vec<Option<usize>>) {
    let opts = crate::render::Options::new(area.width, unicode, app.expanded, app.progress.is_some(), app.frame);
    conversation_widget(&app.transcript, &app.toggled, &app.anchor, &opts, colors, area.height as usize)
}

/// A conversation laid out by blocks - the main agent's, or a subagent's in the big card - with
/// its scroll and its blocks toggled by touch.
fn conversation_widget<'a>(
    transcript: &crate::state::Transcript,
    toggled: &std::collections::HashSet<usize>,
    anchor: &std::cell::Cell<Option<(usize, u16)>>,
    opts: &crate::render::Options,
    colors: &Palette,
    height: usize,
) -> (Paragraph<'a>, usize, Vec<Option<usize>>) {
    let scroll = transcript.scroll();
    // One page more than needed: the next scroll finds it already laid out.
    let laid = crate::render::tail_rows_keyed(
        transcript.lines(),
        opts,
        colors,
        height * 2 + scroll,
        transcript.offset(),
        &|key| toggled.contains(&key),
    );
    let total = laid.rows.len();
    // A block has just been touched: we shift so its first row stays where the finger found it,
    // instead of letting the expansion push it off the screen.
    if let Some((key, offset)) = anchor.take()
        && let Some(index) = laid.keys.iter().position(|k| *k == Some(key))
    {
        let top = index.saturating_sub(offset as usize);
        transcript.set_scroll(total.saturating_sub(height).saturating_sub(top));
    } else if transcript.scroll() > 0
        && let Some((origin, within)) = transcript.reading_anchor()
        && let Some(first) = laid.origins.iter().position(|o| *o == origin)
    {
        // Reading higher up: the row at the top of the view stays there, whatever comes, grows or
        // goes below it - the screen used to jump at each change of the live bottom (2026-11-30).
        let top = first + within;
        transcript.set_scroll(total.saturating_sub(height).saturating_sub(top));
    }
    let scroll = transcript.scroll();
    let max =
        if laid.reached_start { total.saturating_sub(height) } else { total.saturating_sub(height).max(scroll + 1) };
    let scroll = scroll.min(total.saturating_sub(height));
    let end = total - scroll;
    let start = end.saturating_sub(height);
    // Remembered for the next frame: the block at the top of the view, and its rows above it.
    transcript.set_reading_anchor((scroll > 0 && start < laid.origins.len()).then(|| {
        let origin = laid.origins[start];
        let first = laid.origins.iter().position(|o| *o == origin).unwrap_or(start);
        (origin, start - first)
    }));
    (Paragraph::new(laid.rows[start..end].to_vec()), max, laid.keys[start..end].to_vec())
}

/// Session title, centered on the top row.
fn title_widget<'a>(app: &App, width: usize, colors: &Palette) -> Paragraph<'a> {
    let (text, style) = match &app.title {
        Some(title) => (title.clone(), colors.style(Color::Reset, false).add_modifier(Modifier::BOLD)),
        None if app.title_pending_display() => ("…".to_owned(), colors.style(Color::DarkGray, true)),
        None => ("Po".to_owned(), colors.style(Color::DarkGray, true)),
    };
    let text = truncate(&text, width.saturating_sub(4), UnicodeLevel::Full).to_owned();
    Paragraph::new(Span::styled(text, style)).alignment(ratatui::layout::Alignment::Center)
}

/// Information row under the input: time, context, speeds - small, permanent.
fn meta_widget<'a>(app: &App, width: usize, colors: &Palette, unicode: bool) -> Paragraph<'a> {
    let dim = colors.style(Color::DarkGray, true);
    let mut spans: Vec<Span<'static>> = vec![Span::raw(" ")];
    let mut used = 1;
    for segment in crate::statusline::current() {
        let value = segment_spans(app, &segment, width < 70, colors, unicode);
        if value.is_empty() {
            continue;
        }
        let sep_len = if spans.len() > 1 { 3 } else { 0 };
        let label_str = segment.text.as_deref().filter(|_| !matches!(segment.id.as_str(), "text" | "command"));
        let label_len = label_str.map(|l| po_term::width::display_width(l, UnicodeLevel::Full) + 1).unwrap_or(0);
        let val_len: usize = value.iter().map(|s| po_term::width::display_width(&s.content, UnicodeLevel::Full)).sum();
        let needed = sep_len + label_len + val_len;

        // Skip segments that overflow rather than slicing words or branch names mid-character
        if spans.len() > 1 && used + needed > width {
            continue;
        }

        if spans.len() > 1 {
            spans.push(Span::styled(" · ", dim));
        }
        if let Some(label) = label_str {
            spans.push(Span::styled(format!("{label} "), dim));
        }
        let color = segment.color.as_deref().and_then(color_named);
        spans.extend(value.into_iter().map(|span| match color {
            Some(color) => Span::styled(span.content, colors.style(color, false)),
            None => span,
        }));
        used += needed;
    }
    Paragraph::new(TuiLine::from(crate::render::clip(spans, width, UnicodeLevel::Full)))
}

fn color_named(name: &str) -> Option<Color> {
    Some(match name {
        "green" => Color::Green,
        "red" => Color::Red,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" => Color::Magenta,
        "cyan" => Color::Cyan,
        "gray" => Color::Gray,
        "white" => Color::White,
        _ => return None,
    })
}

/// The value of one status line segment, empty when there is nothing to show.
fn segment_spans(
    app: &App,
    segment: &crate::statusline::Segment,
    compact: bool,
    colors: &Palette,
    unicode: bool,
) -> Vec<Span<'static>> {
    let dim = colors.style(Color::DarkGray, true);
    let text = |value: String| if value.is_empty() { Vec::new() } else { vec![Span::styled(value, dim)] };
    match segment.id.as_str() {
        "time" => text(chrono::Local::now().format("%H:%M").to_string()),
        "project" => text(crate::statusline::project()),
        "branch" => {
            let branch = crate::statusline::git().and_then(|g| g.branch).unwrap_or_default();
            if branch.is_empty() {
                Vec::new()
            } else {
                vec![Span::styled(format!("{}{branch}", if unicode { "⎇ " } else { "" }), colors.style(Color::Magenta, false))]
            }
        }
        "diff" => {
            let Some(git) = crate::statusline::git() else { return Vec::new() };
            let (up, down) = if unicode { ("▲", "▼") } else { ("+", "-") };
            let mut out = Vec::new();
            if git.added > 0 {
                out.push(Span::styled(format!("{up}{}", git.added), colors.style(Color::Green, false)));
            }
            if git.removed > 0 {
                if !out.is_empty() {
                    out.push(Span::raw(" "));
                }
                out.push(Span::styled(format!("{down}{}", git.removed), colors.style(Color::Red, false)));
            }
            out
        }
        "context" => {
            let Some((used, window)) = app.status.context.filter(|(_, w)| *w > 0) else { return Vec::new() };
            let k = |n: u32| {
                if n >= 10_000 { format!("{}k", n / 1000) } else { format!("{:.1}k", n as f64 / 1000.0).replace('.', po_i18n::t!("view.meta.decimal")) }
            };
            let percent = po_i18n::t!("view.meta.percent", value = format!("{:.0}", (used as f64 * 100.0 / window as f64).round()));
            text(if compact {
                format!("{}/{} ({percent})", k(used), k(window))
            } else {
                format!("{} {}/{} ({percent})", po_i18n::t!("view.meta.context"), k(used), k(window))
            })
        }
        "prefill" => match app.speeds.filter(|s| s.prefill_tok_s > 0.0) {
            Some(stats) if compact => text(format!("↑{:.0}", stats.prefill_tok_s)),
            Some(stats) => text(po_i18n::t!("view.meta.prefill", value = format!("{:.0}", stats.prefill_tok_s))),
            None => Vec::new(),
        },
        "generation" => {
            // During generation, the live rate; otherwise, that of the last call.
            let live = app.progress.as_ref().and_then(|p| p.live_generation());
            match live.or(app.speeds.map(|s| s.generation_tok_s)).filter(|g| *g > 0.0) {
                Some(g) if compact => text(format!("↓{g:.0} t/s")),
                Some(g) => text(po_i18n::t!("view.meta.generation", value = format!("{g:.0}"))),
                None => Vec::new(),
            }
        }
        "tokens" if app.status.tokens > 0 && !compact => text(po_i18n::t!("view.meta.tokens", n = app.status.tokens)),
        "cost" if app.status.cost > 0.0 => text(format!("${:.2}", app.status.cost)),
        // The session's model, and those of the subagents at work when they are others.
        "model" => {
            let others = app.monitor.other_models(&app.status.model);
            if others.is_empty() {
                text(app.status.model.clone())
            } else {
                text(format!("{} · ↳ {}", app.status.model, others.join(", ")))
            }
        }
        "local_share" if app.status.tokens > 0 => text(format!("{:.0} % local", app.status.local_share * 100.0)),
        "text" => text(segment.text.clone().unwrap_or_default()),
        "command" => text(segment.command.as_deref().and_then(crate::statusline::command_output).unwrap_or_default()),
        _ => Vec::new(),
    }
}

/// The proposal above the input, and where its two buttons are: `(x, row, width)` each.
type ButtonSpot = (u16, u16, u16);

/// The pause a script put on the local engine, above the input: why, since when, and its
/// button - the hand back, asked of the script; forced once it let the patience run out.
fn hold_lines(hold: &crate::ModelHold, width: usize, colors: &Palette) -> (Vec<TuiLine<'static>>, Option<ButtonSpot>) {
    let dim = colors.style(Color::DarkGray, true);
    let amber = colors.style(Color::Yellow, false);
    let (text, button) = match hold.take_back {
        None => (
            po_i18n::t!("tui.hold.line", reason = hold.reason, minutes = hold.since.elapsed().as_secs() / 60),
            Some((po_i18n::t!("tui.hold.button").to_owned(), colors.style(Color::Green, false).add_modifier(Modifier::BOLD))),
        ),
        Some(at) if !hold.may_force() => (po_i18n::t!("tui.hold.asked", secs = at.elapsed().as_secs()), None),
        Some(at) => (
            po_i18n::t!("tui.hold.silent", secs = at.elapsed().as_secs()),
            Some((po_i18n::t!("tui.hold.force").to_owned(), colors.style(Color::Red, false).add_modifier(Modifier::BOLD))),
        ),
    };
    let head = format!("  ⏸ {text}");
    let head_width = display_width(&head, UnicodeLevel::Full);
    let Some((label, style)) = button else {
        return (vec![TuiLine::from(crate::render::clip(vec![Span::styled(head, amber)], width, UnicodeLevel::Full))], None);
    };
    let label = format!("[F4 {label}]");
    let label_width = label.chars().count() as u16;
    if head_width + 2 + label_width as usize <= width {
        let x = (head_width + 2) as u16;
        let line = TuiLine::from(vec![Span::styled(head, amber), Span::raw("  "), Span::styled(label, style)]);
        return (vec![line], Some((x, 0, label_width)));
    }
    let first = TuiLine::from(crate::render::clip(vec![Span::styled(head, amber)], width, UnicodeLevel::Full));
    let second = TuiLine::from(vec![Span::raw("    "), Span::styled(label, style), Span::styled("", dim)]);
    (vec![first, second], Some((4, 1, label_width)))
}

/// The jobs indicator under the input: how many run detached, `None` when none does. Counted
/// at most every two seconds: the records are files, and frames come often.
fn jobs_indicator(colors: &Palette) -> Option<TuiLine<'static>> {
    static SEEN: std::sync::Mutex<Option<(std::time::Instant, usize)>> = std::sync::Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let count = match *seen {
        Some((at, count)) if at.elapsed() < std::time::Duration::from_secs(2) => count,
        _ => {
            let count = po_tools::jobs::running();
            *seen = Some((std::time::Instant::now(), count));
            count
        }
    };
    (count > 0).then(|| TuiLine::from(Span::styled(format!(" {} ↓ ", po_i18n::t!("tui.jobs.indicator", n = count)), colors.style(Color::Cyan, false))))
}

fn labs_proposal_lines(app: &App, ask: crate::LabsAsk, width: usize, colors: &Palette) -> (Vec<TuiLine<'static>>, (ButtonSpot, ButtonSpot)) {
    let dim = colors.style(Color::DarkGray, true);
    let mut head = vec![Span::raw("  ")];
    head.extend(crate::render::wave("Po Labs", colors, true));
    let summary = app.labs_book.trial.as_ref().map(|t| truncate(&t.summary, 60, UnicodeLevel::Full).to_owned()).unwrap_or_default();
    let (text, answer) = match ask {
        crate::LabsAsk::Requests(n) => (po_i18n::t!("tui.labs.proposal", n = n), po_i18n::t!("tui.labs.yes")),
        crate::LabsAsk::Adjust => match app.labs_book.trial.as_ref().and_then(|t| t.contribution) {
            Some(n) => (po_i18n::t!("tui.labs.proposal_adjust_contribution", n = n), po_i18n::t!("tui.labs.yes")),
            None => (po_i18n::t!("tui.labs.proposal_adjust").to_owned(), po_i18n::t!("tui.labs.yes")),
        },
        crate::LabsAsk::Verdict => (po_i18n::t!("tui.labs.proposal_verdict", summary = summary), po_i18n::t!("tui.labs.see")),
        crate::LabsAsk::Draft => (po_i18n::t!("tui.labs.proposal_draft").to_owned(), po_i18n::t!("tui.labs.yes")),
        crate::LabsAsk::Share(n) => (po_i18n::t!("tui.labs.proposal_share", n = n), po_i18n::t!("tui.labs.see")),
    };
    let message = format!(" · {text}");
    head.push(Span::styled(message.clone(), dim));
    let yes = format!("[{} {}]", crate::labs::shortcut("labs").label(), answer);
    let later = format!("[{}]", po_i18n::t!("tui.labs.later"));
    let head_width = 2 + 7 + message.chars().count();
    let buttons_width = yes.chars().count() + 1 + later.chars().count();
    let green = colors.style(Color::Green, false).add_modifier(Modifier::BOLD);
    if head_width + 2 + buttons_width <= width {
        let x = (head_width + 2) as u16;
        head.push(Span::raw("  "));
        head.push(Span::styled(yes.clone(), green));
        head.push(Span::raw(" "));
        head.push(Span::styled(later.clone(), dim));
        let yes_spot = (x, 0, yes.chars().count() as u16);
        let later_spot = (x + yes.chars().count() as u16 + 1, 0, later.chars().count() as u16);
        return (vec![TuiLine::from(crate::render::clip(head, width, UnicodeLevel::Full))], (yes_spot, later_spot));
    }
    let second = TuiLine::from(vec![Span::raw("    "), Span::styled(yes.clone(), green), Span::raw(" "), Span::styled(later.clone(), dim)]);
    let yes_spot = (4, 1, yes.chars().count() as u16);
    let later_spot = (5 + yes.chars().count() as u16, 1, later.chars().count() as u16);
    (vec![TuiLine::from(crate::render::clip(head, width, UnicodeLevel::Full)), second], (yes_spot, later_spot))
}

/// Where Po Labs stands, in a few words: the top row's line and the head of its big card.
fn labs_state_text(app: &App) -> String {
    let pending = app.labs_book.pending();
    let paused = app.other_agent.as_ref().is_some_and(|a| a.is_paused()) && !app.labs_front;
    if let Some(other) = app.labs_elsewhere.as_ref() {
        // Held by another session: shown greyed, without intruding.
        if other.activity.is_empty() {
            po_i18n::t!("tui.labs.state_elsewhere", project = other.project)
        } else {
            po_i18n::t!("tui.labs.state_elsewhere_doing", project = other.project, activity = other.activity)
        }
    } else if app.labs_front {
        po_i18n::t!("tui.labs.state_back").to_owned()
    } else if let Some(activity) = &app.labs_activity {
        // No step yet: no dangling separator.
        po_i18n::t!("tui.labs.state_parallel", activity = activity).trim_end_matches([' ', '·']).to_owned()
    } else if paused {
        po_i18n::t!("tui.labs.state_paused", key = crate::labs::shortcut("labs").label())
    } else if let Some(busy) = &app.labs_busy {
        busy.clone()
    } else if app.labs_drafting.is_some() {
        po_i18n::t!("tui.labs.state_drafting").to_owned()
    } else if let Some(n) = app.labs_book.trial.as_ref().filter(|t| t.untouched()).and_then(|t| t.contribution) {
        po_i18n::t!("tui.labs.state_contribution", n = n)
    } else if let Some(n) = app.labs_book.trial.as_ref().filter(|_| app.labs_book.awaiting_verdict()).and_then(|t| t.contribution) {
        po_i18n::t!("tui.labs.state_contribution_trial", n = n)
    } else if app.labs_book.awaiting_verdict() {
        po_i18n::t!("tui.labs.state_trial").to_owned()
    } else if app.labs_book.trial.is_some() {
        po_i18n::t!("tui.labs.state_adjust").to_owned()
    } else if app.other_agent.is_some() {
        po_i18n::t!("tui.labs.state_open").to_owned()
    } else if pending.is_empty() && app.labs_book.undrafted().is_some() {
        po_i18n::t!("tui.labs.state_to_draft").to_owned()
    } else if pending.is_empty() && !app.labs_book.to_review().is_empty() {
        po_i18n::t!("tui.labs.state_share", n = app.labs_book.to_review().len())
    } else {
        po_i18n::t!("tui.labs.state_pending", n = pending.len())
    }
}

/// Po Labs in the title row: its name, where it stands and, while it does something else, how
/// many requests wait - at most `max` columns. A red dot when its last run alongside failed.
fn labs_top_line(app: &App, max: usize, colors: &Palette) -> TuiLine<'static> {
    let dim = colors.style(Color::DarkGray, true);
    let elsewhere = app.labs_elsewhere.is_some();
    let mut spans = Vec::new();
    if app.labs_failed.is_some() && app.labs_activity.is_none() {
        spans.push(Span::styled("● ", colors.style(Color::Red, false)));
    }
    if elsewhere {
        spans.push(Span::styled("Po Labs", dim));
    } else {
        spans.extend(crate::render::wave("Po Labs", colors, true));
    }
    let mut state = labs_state_text(app);
    let pending = app.labs_book.pending().len();
    if pending > 0 && state != po_i18n::t!("tui.labs.state_pending", n = pending) {
        state.push_str(&format!(" · {}", po_i18n::t!("tui.labs.pending_short", n = pending)));
    }
    let style = if app.labs_book.awaiting_verdict() && !elsewhere { colors.style(Color::Yellow, false) } else { dim };
    spans.push(Span::styled(format!(" · {state} "), style));
    TuiLine::from(crate::render::clip(spans, max, UnicodeLevel::Full))
}

/// The notebook in the big card: the change on trial with its verdict buttons, then the requests
/// waiting for Po Labs, as the model wrote them, under where it stands. Returns where its cross,
/// its verdict buttons and its button to follow its session are.
fn labs_notebook(
    frame: &mut ratatui::Frame,
    app: &App,
    zone: Rect,
    rounded: bool,
    colors: &Palette,
) -> (Rect, Vec<(Rect, crate::labs::Verdict)>, Option<Rect>, usize) {
    let buf = frame.buffer_mut();
    Clear.render(zone, buf);
    let mut title = vec![Span::raw(" ")];
    title.extend(crate::render::wave("Po Labs", colors, true));
    title.push(Span::styled(format!(" · {} ", po_i18n::t!("tui.labs.notebook")), colors.style(Color::Reset, false)));
    let block = card_block(TuiLine::from(title), colors.style(Color::Yellow, false), rounded);
    let body = block.inner(zone);
    block.render(zone, buf);
    let width = body.width.saturating_sub(2) as usize;
    let dim = colors.style(Color::DarkGray, true);
    let mut lines = Vec::new();
    let mut buttons = Vec::new();
    // Where it stands first, the card standing in for the small one of the title row; its
    // session, open or working alongside, can be followed from here.
    let mut state = vec![Span::styled(labs_state_text(app), colors.style(Color::Cyan, false))];
    let mut follow = None;
    if !app.labs_front && app.labs_elsewhere.is_none() && (app.other_agent.is_some() || app.labs_activity.is_some()) {
        let label = format!("[{} {}]", crate::labs::shortcut("labs").label(), po_i18n::t!("tui.labs.follow"));
        let x = display_width(&labs_state_text(app), UnicodeLevel::Full) + 2;
        if x + label.chars().count() <= width {
            follow = Some((x, label.chars().count()));
            state.push(Span::raw("  "));
            state.push(Span::styled(label, colors.style(Color::Green, false).add_modifier(Modifier::BOLD)));
        }
    }
    lines.push(TuiLine::from(state));
    if let Some(failed) = app.labs_failed.as_ref().filter(|_| app.labs_activity.is_none()) {
        let error = vec![Span::styled(po_i18n::t!("tui.labs.failed", error = failed), colors.style(Color::Red, false))];
        lines.extend(crate::render::wrap_spans(error, width).into_iter().map(TuiLine::from));
    }
    lines.push(TuiLine::from(""));
    if let Some(trial) = &app.labs_book.trial {
        let ids: Vec<String> = trial.ids.iter().map(|id| format!("#{id}")).collect();
        let heading = match trial.contribution {
            Some(n) => po_i18n::t!("tui.labs.trial_contribution", n = n),
            None => po_i18n::t!("tui.labs.trial").to_owned(),
        };
        if trial.untouched() {
            lines.push(TuiLine::from(Span::styled(po_i18n::t!("tui.labs.contribution_talk"), colors.style(Color::Cyan, false))));
        }
        lines.push(TuiLine::from(vec![
            Span::styled(format!("{heading} "), colors.style(Color::Yellow, false).add_modifier(Modifier::BOLD)),
            Span::styled(format!("{} · {}", ids.join(" "), trial.date), dim),
        ]));
        for row in crate::render::wrap_spans(vec![Span::raw(trial.summary.clone())], width.saturating_sub(2)) {
            let mut row = row;
            row.insert(0, Span::raw("  "));
            lines.push(TuiLine::from(row));
        }
        if app.labs_book.awaiting_verdict() && app.labs_elsewhere.is_none() {
            // One button per verdict, on one row (wrapped when narrow), each with its key.
            let mut row: Vec<Span> = vec![Span::raw("  ")];
            let mut x = 2usize;
            for verdict in crate::labs::Verdict::ALL {
                // Only a change built apart can wait to be tried (an older one was installed).
                if verdict == crate::labs::Verdict::Later && trial.binary.is_none() {
                    continue;
                }
                let label = format!("[{} {}]", verdict.key(), verdict.label());
                let w = label.chars().count();
                if x + w > width && x > 2 {
                    lines.push(TuiLine::from(std::mem::take(&mut row)));
                    row.push(Span::raw("  "));
                    x = 2;
                }
                let style = match verdict {
                    crate::labs::Verdict::Test => colors.style(Color::Yellow, false).add_modifier(Modifier::BOLD),
                    crate::labs::Verdict::Keep => colors.style(Color::Green, false).add_modifier(Modifier::BOLD),
                    crate::labs::Verdict::Undo => colors.style(Color::Red, false),
                    crate::labs::Verdict::Revise => colors.style(Color::Cyan, false),
                    crate::labs::Verdict::Later => colors.style(Color::Blue, false),
                };
                buttons.push((lines.len(), x, w, verdict));
                row.push(Span::styled(label, style));
                row.push(Span::raw("  "));
                x += w + 2;
            }
            lines.push(TuiLine::from(row));
        } else {
            for remark in &trial.revisions {
                lines.push(TuiLine::from(Span::styled(format!("  → {remark}"), colors.style(Color::Cyan, false))));
            }
            lines.push(TuiLine::from(Span::styled(format!("  {}", po_i18n::t!("tui.labs.adjusting")), dim)));
        }
        lines.push(TuiLine::from(""));
        lines.push(TuiLine::from(Span::styled(po_i18n::t!("tui.labs.waiting_title"), dim.add_modifier(Modifier::BOLD))));
    }
    // The open requests in the order they will be done; one on hold stays in its place, dimmed.
    let open: Vec<&crate::labs::Item> = app.labs_book.items.iter().filter(|i| i.open()).collect();
    if open.is_empty() {
        lines.push(TuiLine::from(Span::styled(po_i18n::t!("tui.labs.empty"), dim)));
    }
    for item in open {
        let mut tag = if item.kind.is_empty() { "idea".to_owned() } else { item.kind.clone() };
        if item.core {
            tag.push_str(" · core");
        }
        if item.status == crate::labs::Status::Held {
            tag.push_str(&format!(" · {}", po_i18n::t!("tui.labs.on_hold")));
        }
        lines.push(TuiLine::from(vec![
            Span::styled(format!("#{} ", item.id), colors.style(Color::Yellow, false).add_modifier(Modifier::BOLD)),
            Span::styled(format!("{tag} · {}", item.date), dim),
        ]));
        for row in crate::render::wrap_spans(vec![Span::raw(item.summary.clone())], width.saturating_sub(2)) {
            let mut row = row;
            row.insert(0, Span::raw("  "));
            lines.push(TuiLine::from(row));
        }
        lines.push(TuiLine::from(""));
    }
    if !app.labs_book.parked.is_empty() {
        lines.push(TuiLine::from(Span::styled(po_i18n::t!("tui.labs.parked_count", n = app.labs_book.parked.len()), colors.style(Color::Blue, false))));
    }
    let hint = if app.labs_book.awaiting_verdict() {
        po_i18n::t!("tui.labs.verdict_hint").to_owned()
    } else {
        po_i18n::t!("tui.labs.notebook_hint", key = crate::labs::shortcut("labs").label())
    };
    lines.push(TuiLine::from(Span::styled(hint, dim)));
    let text = Rect { x: body.x + 1, width: body.width.saturating_sub(1), ..body };
    // Longer than the card: it scrolls (wheel, finger, PgUp/PgDn), the rest announced by an
    // arrow on the frame - the requests below the fold were out of reach (reported).
    let max = lines.len().saturating_sub(text.height as usize);
    let offset = app.labs_notebook_scroll.min(max);
    Paragraph::new(lines).scroll((offset as u16, 0)).render(text, buf);
    let shown = |row: usize| row >= offset && row - offset < text.height as usize;
    let buttons = buttons
        .into_iter()
        .filter(|(row, ..)| shown(*row))
        .map(|(row, x, w, verdict)| (Rect { x: text.x + x as u16, y: text.y + (row - offset) as u16, width: w as u16, height: 1 }, verdict))
        .collect();
    let follow = follow.filter(|_| shown(0)).map(|(x, w)| Rect { x: text.x + x as u16, y: text.y, width: w as u16, height: 1 });
    let arrow = colors.style(Color::Yellow, false).add_modifier(Modifier::BOLD);
    if offset > 0 && zone.width > 12 {
        Paragraph::new(Span::styled(" ▲ ", arrow)).render(Rect { x: zone.x + zone.width - 9, y: zone.y, width: 3, height: 1 }, buf);
    }
    if offset < max && zone.width > 12 && zone.height > 1 {
        Paragraph::new(Span::styled(format!(" ▼ {} ", max - offset), arrow))
            .render(Rect { x: zone.x + zone.width.saturating_sub(12), y: zone.y + zone.height - 1, width: 10, height: 1 }, buf);
    }
    let close = Rect { x: zone.x + zone.width.saturating_sub(5), y: zone.y, width: 3, height: 1 };
    Paragraph::new(Span::styled(" ✕ ", colors.style(Color::Yellow, false))).render(close, buf);
    (close, buttons, follow, max)
}

/// Buttons and arrows of the review card.
type ReviewSpots = (Rect, Vec<(Rect, crate::labs::ContribAction)>, Option<(Rect, Rect)>);

/// The review of contributions in the big card: one page per contribution - its title, whether it
/// changes Po's core or extends it, what it changes in plain words, the details for the
/// developers - with its buttons; then the summary of what became of them. Returns where its
/// cross, its buttons and its arrows are.
fn labs_review_card(
    frame: &mut ratatui::Frame,
    app: &App,
    review: &crate::labs::Review,
    zone: Rect,
    rounded: bool,
    colors: &Palette,
) -> ReviewSpots {
    use crate::labs::ContribAction;
    let buf = frame.buffer_mut();
    Clear.render(zone, buf);
    let n = review.ids.len();
    let mut title = vec![Span::raw(" ")];
    title.extend(crate::render::wave("Po Labs", colors, true));
    let position = if review.finished() { String::new() } else { format!(" · {}/{n}", review.page + 1) };
    title.push(Span::styled(format!(" · {}{position} ", po_i18n::t!("tui.labs.contrib_title")), colors.style(Color::Reset, false)));
    let block = card_block(TuiLine::from(title), colors.style(Color::Yellow, false), rounded);
    let body = block.inner(zone);
    block.render(zone, buf);
    let text = Rect { x: body.x + 1, width: body.width.saturating_sub(2), ..body };
    let width = text.width as usize;
    let dim = colors.style(Color::DarkGray, true);
    let bold = colors.style(Color::Reset, false).add_modifier(Modifier::BOLD);
    let wrap = |text: &str, style: Style, lines: &mut Vec<TuiLine<'static>>| {
        for paragraph in text.lines() {
            for row in crate::render::wrap_spans(vec![Span::styled(paragraph.to_owned(), style)], width.max(1)) {
                lines.push(TuiLine::from(row));
            }
        }
    };
    let mut lines: Vec<TuiLine<'static>> = Vec::new();
    let mut buttons = Vec::new();
    let mut nav = None;
    let book = &app.labs_book;
    match review.current().and_then(|id| book.kept.iter().find(|k| k.id == id)) {
        None => {
            // The summary: what was sent, kept for later, deleted.
            lines.push(TuiLine::from(Span::styled(po_i18n::t!("tui.labs.recap_title"), bold)));
            lines.push(TuiLine::from(""));
            for (id, action) in &review.done {
                let name = book.kept.iter().find(|k| k.id == *id).and_then(|k| k.draft.as_ref()).map(|d| d.title.clone()).unwrap_or_default();
                let (mark, style) = match action {
                    ContribAction::Share => (po_i18n::t!("tui.labs.done_shared"), colors.style(Color::Green, false)),
                    ContribAction::Later => (po_i18n::t!("tui.labs.done_aside"), colors.style(Color::Yellow, false)),
                    _ => (po_i18n::t!("tui.labs.done_deleted"), dim),
                };
                wrap(&format!("{mark} · {name}"), style, &mut lines);
            }
            lines.push(TuiLine::from(""));
            wrap(po_i18n::t!("tui.labs.recap_hint"), dim, &mut lines);
        }
        Some(kept) => {
            let draft = kept.draft.clone().unwrap_or_default();
            wrap(&draft.title, bold, &mut lines);
            let (badge, badge_style) = if kept.core {
                (po_i18n::t!("tui.labs.core_badge"), colors.style(Color::Yellow, false).add_modifier(Modifier::BOLD))
            } else {
                (po_i18n::t!("tui.labs.extension_badge"), colors.style(Color::Cyan, false).add_modifier(Modifier::BOLD))
            };
            let ids: Vec<String> = kept.ids.iter().map(|i| format!("#{i}")).collect();
            lines.push(TuiLine::from(vec![
                Span::styled(badge.to_owned(), badge_style),
                Span::styled(format!(" · {} · {}", po_i18n::t!("tui.labs.category", category = crate::labs::category_label(&draft.category)), ids.join(" ")), dim),
            ]));
            lines.push(TuiLine::from(""));
            wrap(&draft.user_summary, colors.style(Color::Reset, false), &mut lines);
            lines.push(TuiLine::from(""));
            if let Some(action) = review.outcome(kept.id) {
                let mark = match action {
                    ContribAction::Share => po_i18n::t!("tui.labs.done_shared"),
                    ContribAction::Later => po_i18n::t!("tui.labs.done_aside"),
                    _ => po_i18n::t!("tui.labs.done_deleted"),
                };
                lines.push(TuiLine::from(Span::styled(format!("→ {mark}"), colors.style(Color::Green, false))));
                if action == ContribAction::Share {
                    // What becomes of it: in a future version for the core, in the catalog for an extension.
                    let next = if kept.core { po_i18n::t!("tui.labs.shared_core") } else { po_i18n::t!("tui.labs.shared_extension") };
                    wrap(next, colors.style(Color::Green, false), &mut lines);
                }
                lines.push(TuiLine::from(""));
            }
            if review.rewriting == Some(kept.id) {
                lines.push(TuiLine::from(Span::styled(po_i18n::t!("tui.labs.rewriting"), colors.style(Color::Cyan, false))));
            }
            if let Some(busy) = &app.labs_busy {
                // How the sending goes, and the code to enter on GitHub the first time.
                wrap(busy, colors.style(Color::Cyan, false), &mut lines);
                lines.push(TuiLine::from(""));
            }
            if review.confirming {
                // What leaves, and where, before anything does.
                let files = if kept.files.is_empty() { "-".to_owned() } else { kept.files.join(", ") };
                wrap(po_i18n::t!("tui.labs.confirm_title"), bold, &mut lines);
                wrap(&po_i18n::t!("tui.labs.confirm_where", target = review.target), colors.style(Color::Reset, false), &mut lines);
                wrap(&po_i18n::t!("tui.labs.confirm_what", n = kept.files.len(), files = files), colors.style(Color::Reset, false), &mut lines);
                wrap(po_i18n::t!("tui.labs.confirm_not"), colors.style(Color::Reset, false), &mut lines);
                wrap(po_i18n::t!("tui.labs.confirm_account"), dim, &mut lines);
                lines.push(TuiLine::from(""));
            }
            lines.push(TuiLine::from(Span::styled(po_i18n::t!("tui.labs.for_devs"), dim.add_modifier(Modifier::BOLD))));
            wrap(&draft.description, dim, &mut lines);
            if !kept.files.is_empty() {
                wrap(&po_i18n::t!("tui.labs.files", files = kept.files.join(", ")), dim, &mut lines);
            }
        }
    }
    // The buttons and the arrows keep the last rows, whatever the length of the text.
    let reserved: u16 = if review.finished() { 0 } else { 2 };
    let room = text.height.saturating_sub(reserved) as usize;
    if lines.len() > room {
        lines.truncate(room.saturating_sub(1));
        lines.push(TuiLine::from(Span::styled("…", dim)));
    }
    Paragraph::new(lines).render(Rect { height: text.height.saturating_sub(reserved), ..text }, buf);
    if !review.finished() && text.height >= 2 {
        let row = text.y + text.height - 2;
        let mut x = text.x;
        let mut spans = Vec::new();
        // Edit chosen: its text, or its code.
        let choices = review.choices();
        if review.choosing || review.confirming {
            let ask = format!("{} ", if review.confirming { po_i18n::t!("tui.labs.send_which") } else { po_i18n::t!("tui.labs.edit_which") });
            x += ask.chars().count() as u16;
            spans.push(Span::styled(ask, colors.style(Color::Reset, false)));
        }
        for &action in choices {
            let label = format!("[{} {}]", action.key(), action.label());
            let w = label.chars().count() as u16;
            if x + w > text.x + text.width {
                break;
            }
            let style = match action {
                ContribAction::Share | ContribAction::Send => colors.style(Color::Green, false).add_modifier(Modifier::BOLD),
                ContribAction::Later => colors.style(Color::Yellow, false),
                ContribAction::Delete | ContribAction::Back => colors.style(Color::Red, false),
                ContribAction::Edit | ContribAction::EditText | ContribAction::EditCode => colors.style(Color::Cyan, false),
            };
            buttons.push((Rect { x, y: row, width: w, height: 1 }, action));
            spans.push(Span::styled(label, style));
            spans.push(Span::raw(" "));
            x += w + 1;
        }
        Paragraph::new(TuiLine::from(spans)).render(Rect { y: row, height: 1, ..text }, buf);
        if n > 1 {
            let prev = format!("‹ {}", po_i18n::t!("tui.labs.prev"));
            let next = format!("{} ›", po_i18n::t!("tui.labs.next"));
            let nav_row = row + 1;
            let half = text.width / 2;
            Paragraph::new(Span::styled(prev, colors.style(Color::Yellow, false))).render(Rect { y: nav_row, height: 1, width: half, ..text }, buf);
            Paragraph::new(Span::styled(next, colors.style(Color::Yellow, false)))
                .alignment(ratatui::layout::Alignment::Right)
                .render(Rect { x: text.x + half, y: nav_row, width: text.width - half, height: 1 }, buf);
            nav = Some((Rect { y: nav_row, height: 1, width: half, ..text }, Rect { x: text.x + half, y: nav_row, width: text.width - half, height: 1 }));
        } else {
            Paragraph::new(Span::styled(po_i18n::t!("tui.labs.review_hint"), dim)).render(Rect { y: row + 1, height: 1, ..text }, buf);
        }
    }
    let close = Rect { x: zone.x + zone.width.saturating_sub(5), y: zone.y, width: 3, height: 1 };
    Paragraph::new(Span::styled(" ✕ ", colors.style(Color::Yellow, false))).render(close, buf);
    (close, buttons, nav)
}

/// Po Labs indicator: a dimmed "○ Labs" when off, a colorful "● Labs" when on.
fn labs_indicator(on: bool, fancy: bool, colors: &Palette) -> TuiLine<'static> {
    let label = po_i18n::t!("labs.indicator");
    if on {
        let mut spans = vec![Span::styled(if fancy { " ● " } else { " * " }, colors.style(Color::Green, false))];
        spans.extend(crate::render::wave(&format!("{label} "), colors, true));
        TuiLine::from(spans)
    } else {
        TuiLine::from(Span::styled(format!(" {} {label} ", if fancy { "○" } else { "o" }), colors.style(Color::DarkGray, true)))
    }
}

/// Voice dictation button, when enabled: "dictate", then the recording duration (touch to
/// finish), then "transcribing…".
fn voice_button(app: &App, fancy: bool, colors: &Palette) -> Option<TuiLine<'static>> {
    if !app.voice_enabled && app.voice_started.is_none() && !app.voice_busy {
        return None;
    }
    let dot = if fancy { "●" } else { "*" };
    let line = if let Some(started) = app.voice_started {
        TuiLine::from(Span::styled(
            format!(" {dot} {} s · {} ", started.elapsed().as_secs(), po_i18n::t!("view.voice.stop")),
            colors.style(Color::Red, false).add_modifier(Modifier::BOLD),
        ))
    } else if app.voice_busy {
        TuiLine::from(Span::styled(format!(" {} ", po_i18n::t!("view.voice.transcribing")), colors.style(Color::Yellow, false)))
    } else {
        TuiLine::from(Span::styled(format!(" {dot} {} ", po_i18n::t!("view.voice.dictate")), colors.style(Color::Cyan, false)))
    };
    Some(line)
}

/// Colors of the subagent cards, in order of arrival: two neighboring cards of the deck are
/// never confused.
const CARD_COLORS: [Color; 6] = [Color::Magenta, Color::Cyan, Color::Yellow, Color::Green, Color::Blue, Color::LightRed];

pub fn card_color(index: usize) -> Color {
    CARD_COLORS[index % CARD_COLORS.len()]
}

/// Where the subagents' deck lies over the conversation, when one is to be displayed: the top of
/// a column on the right (a bit less than half the width), or a band across the top on a screen
/// too narrow for two. The deck takes only the rows its card needs, at most half of them: the
/// conversation runs under it, whole, and what it covers shows when scrolled.
fn monitor_column(app: &App, area: Rect) -> Option<Rect> {
    if app.visible_deck().is_empty() || area.height < 6 {
        return None;
    }
    if area.width >= 50 {
        let width = (area.width * 9 / 20).clamp(28, 56);
        return Some(Rect { x: area.x + area.width - width, width, height: (area.height / 2).max(5), ..area });
    }
    Some(Rect { height: (area.height / 3).max(7).min(area.height), ..area })
}

/// Content of a small card: the subagent, for how long, and what it says it is doing, in full -
/// the card grows with its summary instead of cutting it.
fn small_card_lines(
    app: &App,
    view: &crate::monitor::SubagentView,
    inner: usize,
    colors: &Palette,
    unicode: UnicodeLevel,
) -> Vec<TuiLine<'static>> {
    let fancy = unicode >= UnicodeLevel::Bmp;
    let dim = colors.style(Color::DarkGray, true);
    let accent = colors.style(card_color(view.color), false);
    let spinner: &[&str] = if fancy { &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"] } else { &["|", "/", "-", "\\"] };
    let (state, state_style) = match view.finished {
        None if view.paused.is_some() => ((if fancy { "‖" } else { "=" }).to_owned(), colors.style(Color::Yellow, false)),
        None => (spinner[app.frame % spinner.len()].to_owned(), colors.style(Color::Cyan, false)),
        Some((_, true)) => ((if fancy { "✓" } else { "+" }).to_owned(), colors.style(Color::Green, false)),
        Some((_, false)) => ((if fancy { "✗" } else { "x" }).to_owned(), colors.style(Color::Red, false)),
    };
    let elapsed = view.elapsed();
    let mut head = vec![
        Span::styled(format!("{state} "), state_style),
        Span::styled(view.agent.clone(), accent.add_modifier(Modifier::BOLD)),
        Span::styled(format!(" · {} s", elapsed.as_secs()), dim),
    ];
    if view.background {
        head.push(Span::styled(format!(" · {}", po_i18n::t!("view.card.in_background")), dim));
    }
    let mut lines = vec![TuiLine::from(crate::render::clip(head, inner, unicode))];
    let style = if view.progress.is_some() || view.finished.is_some() {
        Style::default()
    } else {
        dim.add_modifier(Modifier::ITALIC)
    };
    for mut row in crate::render::wrap_spans(vec![Span::styled(view.status_line(), style)], inner.saturating_sub(2)) {
        row.insert(0, Span::raw("  "));
        lines.push(TuiLine::from(row));
    }
    lines
}

fn card_block(title: TuiLine<'static>, color: Style, rounded: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(if rounded { ratatui::widgets::BorderType::Rounded } else { ratatui::widgets::BorderType::Plain })
        .border_style(color)
        .title(title)
}

/// Draws a small card into a buffer (the screen, or an animation buffer).
#[allow(clippy::too_many_arguments)]
fn draw_small_card(
    buf: &mut Buffer,
    rect: Rect,
    app: &App,
    view: &crate::monitor::SubagentView,
    lines: Vec<TuiLine<'static>>,
    rank: Option<(usize, usize)>,
    rounded: bool,
    colors: &Palette,
) -> Option<Rect> {
    let accent = colors.style(card_color(view.color), false);
    Clear.render(rect, buf);
    let block = card_block(TuiLine::from(Span::styled(format!(" {} ", po_i18n::t!("view.card.title")), accent.add_modifier(Modifier::BOLD))), accent, rounded);
    let inner = block.inner(rect);
    block.render(rect, buf);
    let mut inner = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
    // Several subagents: a "‹ prev · 2/4 · next ›" row at the bottom of the card, to touch.
    // The horizontal swipe does not always reach Po (Termius does not forward it, observed);
    // wide zones work everywhere.
    let nav = match rank {
        Some((k, n)) if inner.height >= 2 => {
            let row = Rect { y: inner.y + inner.height - 1, height: 1, ..inner };
            inner.height -= 1;
            let (prev, next) = (format!("‹ {}", po_i18n::t!("view.card.prev_short")), format!("{} ›", po_i18n::t!("view.card.next_short")));
            nav_row(buf, row, &prev, &format!("{k}/{n}"), &next, accent, colors);
            Some(Rect { x: rect.x, width: rect.width, ..row })
        }
        _ => None,
    };
    // Too tall for the column: the last rows, the most recent.
    let skip = lines.len().saturating_sub(inner.height as usize);
    Paragraph::new(lines.into_iter().skip(skip).collect::<Vec<_>>()).render(inner, buf);
    let _ = app;
    nav
}

/// Navigation row: left, middle, right.
fn nav_row(buf: &mut Buffer, row: Rect, left: &str, middle: &str, right: &str, accent: Style, colors: &Palette) {
    let width = row.width as usize;
    let dim = colors.style(Color::DarkGray, true);
    let (lw, mw, rw) = (display_width(left, UnicodeLevel::Full), display_width(middle, UnicodeLevel::Full), display_width(right, UnicodeLevel::Full));
    if lw + mw + rw + 2 > width {
        let short = format!("‹ {middle} ›");
        let pad = width.saturating_sub(display_width(&short, UnicodeLevel::Full)) / 2;
        Paragraph::new(Span::styled(format!("{}{short}", " ".repeat(pad)), accent)).render(row, buf);
        return;
    }
    let gap = width - lw - mw - rw;
    let spans = vec![
        Span::styled(left.to_owned(), accent.add_modifier(Modifier::BOLD)),
        Span::raw(" ".repeat(gap / 2)),
        Span::styled(middle.to_owned(), dim),
        Span::raw(" ".repeat(gap - gap / 2)),
        Span::styled(right.to_owned(), accent.add_modifier(Modifier::BOLD)),
    ];
    Paragraph::new(TuiLine::from(spans)).render(row, buf);
}

/// Deck of the running subagents, at the top of its column: the one in front shows its summary
/// in full; the following ones stick out behind it, each in its color, like a deck of cards. A
/// swipe changes the front card (page turning). Returns the deck's area, which a touch or a
/// swipe designates.
fn monitor_panel(
    frame: &mut ratatui::Frame,
    app: &App,
    area: Rect,
    rounded: bool,
    colors: &Palette,
    unicode: UnicodeLevel,
) -> Option<(Rect, Option<Rect>)> {
    let deck = app.visible_deck();
    if deck.is_empty() {
        return None;
    }
    let front = app.front_card();
    let position = deck.iter().position(|i| *i == front).unwrap_or(0);
    let n = deck.len();
    // One column and one row of offset per card behind, three at most: enough to see the deck,
    // without eating the summary's room.
    let depth = (n - 1).min(3) as u16;
    let card_width = area.width.saturating_sub(depth);
    let inner = card_width.saturating_sub(4) as usize;
    let view = &app.monitor.views[front];
    let lines = small_card_lines(app, view, inner, colors, unicode);
    let nav_rows = u16::from(n > 1);
    let height = (lines.len() as u16 + 2 + nav_rows).min(area.height.saturating_sub(depth)).max(3);
    let buf = frame.buffer_mut();
    for j in (1..=depth).rev() {
        let behind = &app.monitor.views[deck[(position + j as usize) % n]];
        let rect = Rect { x: area.x + j, y: area.y + depth - j, width: card_width, height };
        let color = colors.style(card_color(behind.color), false);
        Clear.render(rect, buf);
        card_block(TuiLine::from(""), color, rounded).render(rect, buf);
    }
    let rect = Rect { x: area.x, y: area.y + depth, width: card_width, height };
    let rank = (n > 1).then_some((position + 1, n));
    let nav = match app.card_turn() {
        Some((progress, from, dir)) if from != front && from < app.monitor.views.len() => {
            let old_view = &app.monitor.views[from];
            let old_lines = small_card_lines(app, old_view, inner, colors, unicode);
            let old_rank = deck.iter().position(|i| *i == from).map(|p| (p + 1, n)).filter(|_| n > 1);
            let mut old = Buffer::empty(rect);
            draw_small_card(&mut old, rect, app, old_view, old_lines, old_rank, rounded, colors);
            let mut new = Buffer::empty(rect);
            let nav = draw_small_card(&mut new, rect, app, view, lines, rank, rounded, colors);
            turn_page(buf, rect, &old, &new, progress, dir, colors.style(card_color(view.color), false));
            nav
        }
        _ => draw_small_card(buf, rect, app, view, lines, rank, rounded, colors),
    };
    Some((Rect { x: area.x, y: area.y, width: area.width, height: height + depth }, nav))
}

/// Page-turning effect: the new card covers the old one from the edge it comes from (right for
/// the next, left for the previous), with a fold of its color.
fn turn_page(target: &mut Buffer, rect: Rect, old: &Buffer, new: &Buffer, progress: f32, dir: i8, fold: Style) {
    let width = rect.width;
    // Fast at the start, soft at the end: the gesture "settles".
    let eased = 1.0 - (1.0 - progress.clamp(0.0, 1.0)).powi(3);
    let shown = ((eased * f32::from(width)).round() as u16).min(width);
    for y in rect.y..rect.y + rect.height {
        for dx in 0..width {
            let from_new = if dir > 0 { dx >= width - shown } else { dx < shown };
            let source = if from_new { new } else { old };
            let x = rect.x + dx;
            target[(x, y)] = source[(x, y)].clone();
        }
    }
    if shown > 0 && shown < width {
        let edge = if dir > 0 { rect.x + width - shown } else { rect.x + shown - 1 };
        let color = fold.fg.unwrap_or(Color::Magenta);
        for y in rect.y..rect.y + rect.height {
            let cell = &mut target[(edge, y)];
            cell.set_style(Style::default().bg(color));
        }
    }
}

/// What the big card drew: its area, its cross, the area of the subagent's conversation, the
/// block of each of its rows and its maximum scroll.
pub struct CardLayout {
    pub card: Rect,
    pub close: Rect,
    pub body: Rect,
    pub keys: Vec<Option<usize>>,
    pub max_scroll: usize,
    /// "‹ previous · … · next ›" row, when there are several subagents.
    pub nav: Option<Rect>,
}

/// Big card of a subagent: the whole conversation area, its own conversation laid out like the
/// main agent's (reasoning, tools, text, foldable by touch), a cross at the top right. Switching
/// to another subagent turns the page.
fn monitor_card(
    frame: &mut ratatui::Frame,
    app: &App,
    area: Rect,
    rounded: bool,
    colors: &Palette,
    unicode: UnicodeLevel,
) -> Option<CardLayout> {
    let count = app.monitor.views.len();
    let selected = app.monitor_selected.min(count.checked_sub(1)?);
    let buf = frame.buffer_mut();
    match app.card_turn() {
        Some((progress, from, dir)) if from != selected && from < count => {
            let mut old = Buffer::empty(area);
            draw_big_card(&mut old, app, from, area, rounded, colors, unicode);
            let mut new = Buffer::empty(area);
            let layout = draw_big_card(&mut new, app, selected, area, rounded, colors, unicode);
            let fold = colors.style(card_color(app.monitor.views[selected].color), false);
            turn_page(buf, area, &old, &new, progress, dir, fold);
            Some(layout)
        }
        _ => Some(draw_big_card(buf, app, selected, area, rounded, colors, unicode)),
    }
}

fn draw_big_card(
    buf: &mut Buffer,
    app: &App,
    index: usize,
    card: Rect,
    rounded: bool,
    colors: &Palette,
    unicode: UnicodeLevel,
) -> CardLayout {
    let count = app.monitor.views.len();
    let view = &app.monitor.views[index];
    let accent = colors.style(card_color(view.color), false);
    let dim = colors.style(Color::DarkGray, true);
    let state = match view.finished {
        None if view.paused.is_some() => po_i18n::t!("view.card.state_paused"),
        None => po_i18n::t!("view.card.state_running"),
        Some((_, true)) => po_i18n::t!("view.card.state_done"),
        Some((_, false)) => po_i18n::t!("view.card.state_stopped"),
    };
    let elapsed = view.elapsed();
    let mut title = vec![
        Span::styled(format!(" {} ", view.agent), accent.add_modifier(Modifier::BOLD)),
        Span::styled(format!("· {state} · {} s ", elapsed.as_secs()), dim),
    ];
    if count > 1 {
        let (left, right) = if unicode >= UnicodeLevel::Bmp { ("‹", "›") } else { ("<", ">") };
        title.push(Span::styled(format!("{left} {}/{count} {right} ", index + 1), accent));
    }
    Clear.render(card, buf);
    let block = card_block(TuiLine::from(crate::render::clip(title, card.width.saturating_sub(7) as usize, unicode)), accent, rounded);
    let inner_area = block.inner(card);
    block.render(card, buf);
    let inner_area = Rect { x: inner_area.x + 1, width: inner_area.width.saturating_sub(2), ..inner_area };
    // The footer says how to leave and how to switch from one subagent to another.
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner_area);
    let nav = if count > 1 {
        // The longest middle text that leaves both arrows readable.
        let (prev, next) = (format!("‹ {}", po_i18n::t!("view.card.prev")), format!("{} ›", po_i18n::t!("view.card.next")));
        let room = (rows[1].width as usize).saturating_sub(prev.chars().count() + next.chars().count() + 2);
        let middle = [po_i18n::t!("view.card.close_hint_long"), po_i18n::t!("view.card.close_hint_mid"), po_i18n::t!("view.card.esc"), ""]
            .into_iter()
            .find(|m| m.chars().count() <= room)
            .unwrap_or("");
        nav_row(buf, rows[1], &prev, middle, &next, accent, colors);
        Some(rows[1])
    } else {
        let footer = if inner_area.width >= 50 {
            po_i18n::t!("view.card.footer_wide")
        } else {
            po_i18n::t!("view.card.footer_narrow")
        };
        Paragraph::new(Span::styled(truncate(footer, rows[1].width as usize, UnicodeLevel::Full).to_owned(), dim))
            .render(rows[1], buf);
        None
    };
    let opts = crate::render::Options::new(rows[0].width, unicode, app.expanded, view.running(), app.frame);
    let (widget, max_scroll, keys) =
        conversation_widget(&view.transcript, &view.toggled, &view.anchor, &opts, colors, rows[0].height as usize);
    widget.render(rows[0], buf);
    // The cross, wide enough for a finger.
    let close = Rect { x: card.x + card.width.saturating_sub(5), y: card.y, width: 4, height: 1 };
    Paragraph::new(Span::styled(" ✕ ", colors.style(Color::Red, false).add_modifier(Modifier::BOLD))).render(close, buf);
    CardLayout { card, close, body: rows[0], keys, max_scroll, nav }
}

/// Last lines needed to fill `height` screen rows plus `scroll` rows of scrolling, and the
/// offset from the top of that window.
pub fn bottom_window(lines: Vec<TuiLine<'_>>, width: u16, height: usize, scroll: usize) -> (Vec<TuiLine<'_>>, usize) {
    let wanted = height + scroll;
    let mut rows = 0;
    let mut start = lines.len();
    while start > 0 && rows < wanted {
        start -= 1;
        rows += Paragraph::new(lines[start].clone()).wrap(Wrap { trim: false }).line_count(width.max(1)).max(1);
    }
    let top = rows.saturating_sub(height).saturating_sub(scroll);
    let mut lines = lines;
    (lines.split_off(start), top)
}

/// Renders an answer line in light markdown: headings, lists, bold, inline code and code
/// blocks. No tables or links: their width is unpredictable during streaming, and a rendering
/// that jumps at every fragment is worse than plain text. An unclosed marker stays as is: in
/// the middle of streaming, the rest has not arrived yet.
pub fn markdown_line<'a>(text: &str, in_code: &mut bool, unicode: UnicodeLevel, colors: &Palette) -> TuiLine<'a> {
    let code_style = colors.style(Color::Cyan, false);
    let trimmed = text.trim_start();
    if trimmed.starts_with("```") {
        *in_code = !*in_code;
        let rule = if unicode >= UnicodeLevel::Bmp { "──" } else { "--" };
        let lang = trimmed.trim_start_matches('`').trim();
        let label = if lang.is_empty() { rule.to_owned() } else { format!("{rule} {lang}") };
        return TuiLine::from(Span::styled(label, colors.style(Color::DarkGray, true)));
    }
    if *in_code {
        return TuiLine::from(Span::styled(format!("  {text}"), code_style));
    }
    // Outside code blocks, no emoji: the user does not want any.
    let stripped = po_term::width::strip_emoji(text);
    let text = stripped.as_str();
    // Recomputed on the cleaned text: the indentation is measured by length difference.
    let trimmed = text.trim_start();
    let bold = Style::default().add_modifier(Modifier::BOLD);
    if let Some(title) = heading(trimmed) {
        // A heading keeps its inner formatting: "### `D:\Projects` - …" used to show its
        // backticks (observed).
        let spans: Vec<Span> = inline_markdown(title)
            .into_iter()
            .map(|(piece, emphasis)| match emphasis {
                Emphasis::Code => Span::styled(piece, code_style.add_modifier(Modifier::BOLD)),
                _ => Span::styled(piece, bold),
            })
            .collect();
        return TuiLine::from(spans);
    }
    let mut spans = Vec::new();
    let mut body = text;
    let indent = text.len() - trimmed.len();
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(bullet) {
            let bullet_mark = if unicode >= UnicodeLevel::Bmp { "• " } else { "- " };
            spans.push(Span::raw(format!("{}{bullet_mark}", &text[..indent])));
            body = rest;
            break;
        }
    }
    for (piece, emphasis) in inline_markdown(body) {
        spans.push(match emphasis {
            Emphasis::Plain => Span::raw(piece),
            Emphasis::Bold => Span::styled(piece, bold),
            Emphasis::Code => Span::styled(piece, code_style),
            Emphasis::Link => Span::styled(piece, link_style(colors)),
        });
    }
    TuiLine::from(spans)
}

/// How a link is drawn: what [`Backend::link_at`] recognizes under a click.
pub fn link_style(colors: &Palette) -> Style {
    colors.style(Color::Cyan, false).add_modifier(Modifier::UNDERLINED)
}

fn heading(line: &str) -> Option<&str> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') { Some(line[hashes..].trim()) } else { None }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Emphasis {
    Plain,
    Bold,
    Code,
    /// A link's text; where it points is remembered by [`crate::links`].
    Link,
}

/// Splits `**bold**`, `` `code` `` and links (`[text](https://…)`, or an address as is). A
/// marker without a partner stays literal.
pub fn inline_markdown(text: &str) -> Vec<(String, Emphasis)> {
    let mut out: Vec<(String, Emphasis)> = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('[')
            && let Some(close) = after.find("](")
            && let Some(end) = after[close + 2..].find(')')
            && !after[..close].trim().is_empty()
            && !after[..close].contains('[')
            && crate::links::safe(&after[close + 2..close + 2 + end]).is_some()
        {
            if !plain.is_empty() {
                out.push((std::mem::take(&mut plain), Emphasis::Plain));
            }
            let label: String = after[..close].replace("**", "").replace('`', "");
            crate::links::remember(&label, &after[close + 2..close + 2 + end]);
            out.push((label, Emphasis::Link));
            rest = &after[close + 2 + end + 1..];
            continue;
        }
        if (plain.is_empty() || plain.ends_with([' ', '(', '\t']))
            && let Some(len) = crate::links::bare_at(rest)
        {
            if !plain.is_empty() {
                out.push((std::mem::take(&mut plain), Emphasis::Plain));
            }
            crate::links::remember(&rest[..len], &rest[..len]);
            out.push((rest[..len].to_owned(), Emphasis::Link));
            rest = &rest[len..];
            continue;
        }
        if let Some(after) = rest.strip_prefix('`')
            && let Some(end) = after.find('`')
        {
            if !plain.is_empty() {
                out.push((std::mem::take(&mut plain), Emphasis::Plain));
            }
            out.push((after[..end].to_owned(), Emphasis::Code));
            rest = &after[end + 1..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
            && end > 0
        {
            if !plain.is_empty() {
                out.push((std::mem::take(&mut plain), Emphasis::Plain));
            }
            // Bold often contains code (`**`path`**`): without this analysis, the backticks stayed
            // displayed (observed).
            for (piece, emphasis) in inline_markdown(&after[..end]) {
                out.push((piece, if matches!(emphasis, Emphasis::Code | Emphasis::Link) { emphasis } else { Emphasis::Bold }));
            }
            rest = &after[end + 2..];
            continue;
        }
        let c = rest.chars().next().expect("non-empty");
        plain.push(c);
        rest = &rest[c.len_utf8()..];
    }
    if !plain.is_empty() {
        out.push((plain, Emphasis::Plain));
    }
    out
}

fn suggestions_widget<'a>(
    suggestions: &[crate::complete::Suggestion],
    selected: usize,
    rounded: bool,
    colors: &Palette,
    width: u16,
) -> Paragraph<'a> {
    let inner = width.saturating_sub(2) as usize;
    // The window follows the selection when the list exceeds what the frame shows.
    let shown = crate::complete::MAX_SUGGESTIONS;
    let first = selected.saturating_sub(shown - 1).min(suggestions.len().saturating_sub(shown));
    let lines: Vec<TuiLine> = suggestions
        .iter()
        .enumerate()
        .skip(first)
        .take(shown)
        .map(|(i, s)| {
            let name = s.replacement.clone();
            let room = inner.saturating_sub(display_width(&name, UnicodeLevel::Full) + 3);
            let detail = truncate(&s.detail, room, UnicodeLevel::Full).to_owned();
            let style = if i == selected {
                colors.style(Color::Cyan, false).add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::default()
            };
            if name == "/labs" {
                let mut spans = crate::render::wave(&name, colors, true);
                spans.push(Span::raw("  "));
                spans.extend(crate::render::wave(&detail, colors, false));
                return TuiLine::from(spans);
            }
            TuiLine::from(vec![
                Span::styled(name, style),
                Span::raw("  "),
                Span::styled(detail, colors.style(Color::DarkGray, true)),
            ])
        })
        .collect();
    let title = if suggestions.len() > shown {
        format!(" {} · {}/{} ", po_i18n::t!("view.suggest.keys"), selected + 1, suggestions.len())
    } else {
        format!(" {} ", po_i18n::t!("view.suggest.keys"))
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(if rounded { ratatui::widgets::BorderType::Rounded } else { ratatui::widgets::BorderType::Plain })
        .border_style(colors.style(Color::DarkGray, true))
        .title(title);
    Paragraph::new(lines).block(block)
}

fn status_widget<'a>(app: &'a App, width: usize, colors: &Palette, unicode: bool) -> Paragraph<'a> {
    // During a turn, progress comes first: it is what the user looks for when nothing moves. A
    // brief message comes next, then the session state.
    let sep = if unicode { " · " } else { " | " };
    let mut spans: Vec<Span> = vec![Span::raw(" ")];
    let mut used = 1;
    let mut separated = false;
    // The work mode comes first: it tells what the model is allowed to do.
    if let Some(mode) = app.work_mode.as_ref().map(|h| h.get()) {
        let (label, color) = match mode {
            po_agent::work_mode::WorkMode::Auto => ("auto", Color::Magenta),
            po_agent::work_mode::WorkMode::AutoBypass => ("auto · bypass", Color::Red),
            po_agent::work_mode::WorkMode::Plan => ("plan", Color::Cyan),
            po_agent::work_mode::WorkMode::Build => ("builder", Color::Green),
            po_agent::work_mode::WorkMode::Bypass => ("bypass", Color::Red),
        };
        spans.push(Span::styled(format!(" {label} "), colors.style(color, false).add_modifier(Modifier::REVERSED | Modifier::BOLD)));
        spans.push(Span::raw(" "));
        used += label.len() + 3;
    }
    // The brief message goes first: it is often a request ("Esc again to stop…") that would
    // otherwise be hidden behind the progress.
    if let Some(toast) = app.current_toast() {
        let room = width.saturating_sub(used + 1);
        let text = truncate(toast, room, UnicodeLevel::Full).to_owned();
        used += display_width(&text, UnicodeLevel::Full) + 3;
        spans.push(Span::styled(text, colors.style(Color::Yellow, false).add_modifier(Modifier::BOLD)));
        separated = true;
    }
    // A task other models may replay: said discreetly, while it stands, gone once settled.
    if let Some(hint) = po_agent::replay::desk().hint() {
        let room = width.saturating_sub(used + 3);
        if room > 12 {
            let text = truncate(&hint, room, UnicodeLevel::Full).to_owned();
            used += display_width(&text, UnicodeLevel::Full) + 3;
            spans.push(Span::styled(text, colors.style(Color::Magenta, true)));
            separated = true;
        }
    }
    // A separator between two items only: the mode badge stands apart on its own.
    let dim_sep = || Span::styled(sep, colors.style(Color::DarkGray, true));
    let own_loading = crate::control::mirror().current_loading().is_some();
    let (activity, activity_style) = if let Some(loading) = crate::control::mirror().shown_loading() {
        let glyphs: &[&str] = if unicode {
            &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
        } else {
            &["|", "/", "-", "\\"]
        };
        let spinner = glyphs[app.frame % glyphs.len()];
        let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let secs = now_ms.saturating_sub(loading.since_ms) / 1000;
        let desc = if loading.stage.is_empty() {
            po_i18n::t!("setup.starting_now", model = loading.model).to_owned()
        } else if loading.stage.contains(&loading.model) {
            loading.stage.clone()
        } else {
            format!("{} - {}", loading.model, loading.stage)
        };
        // Only this session's own loading is cancelled with Esc: another Po's is said, not held.
        let cancel = if own_loading { format!(" · [Esc] {}", po_i18n::t!("setup.cancel_load")) } else { String::new() };
        (Some(format!("{spinner} {desc} ({secs}s){cancel}")), colors.style(Color::Yellow, false).add_modifier(Modifier::BOLD))
    } else if let Some(p) = crate::progress() {
        let glyphs: &[&str] = if unicode {
            &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
        } else {
            &["|", "/", "-", "\\"]
        };
        let spinner = glyphs[app.frame % glyphs.len()];
        (Some(format!("{spinner} {p} · [Esc] {}", po_i18n::t!("setup.cancel_load"))), colors.style(Color::Yellow, false).add_modifier(Modifier::BOLD))
    } else if let Some(progress) = &app.progress {
        (Some(progress.line(app.frame, unicode)), colors.style(Color::Cyan, false))
    } else if app.status.busy {
        let glyphs: &[&str] = if unicode {
            &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
        } else {
            &["|", "/", "-", "\\"]
        };
        (Some(format!("{} {}", glyphs[app.frame % glyphs.len()], po_i18n::t!("view.status.running"))), colors.style(Color::Cyan, false))
    } else {
        (None, colors.style(Color::Cyan, false))
    };
    if let Some(line) = activity {
        if separated {
            spans.push(dim_sep());
        }
        used += line.chars().count();
        spans.push(Span::styled(line, activity_style));
        separated = true;
    }
    // The task goals, at a glance: "◎ 2/3" (green when all met, amber otherwise). The full list
    // with each goal's state is printed by `/objectifs`.
    if !app.goals.is_empty() {
        let met = app.goals.iter().filter(|(_, p)| *p == Some(true)).count();
        let total = app.goals.len();
        let mark = if unicode { "◎" } else { "*" };
        let all = met == total;
        let seg = format!("{mark} {met}/{total}");
        used += seg.chars().count();
        if separated {
            spans.push(dim_sep());
        }
        spans.push(Span::styled(seg, colors.style(if all { Color::Green } else { Color::Yellow }, false)));
        separated = true;
    }
    let rest = app.status.render(width.saturating_sub(used + 4));
    if !rest.is_empty() && width > used + 8 {
        if separated {
            spans.push(dim_sep());
        }
        spans.push(Span::styled(rest, colors.style(Color::DarkGray, true)));
    }
    // Nothing must overflow: on a phone, an abruptly cut end ("(st") read poorly.
    let level = if unicode { UnicodeLevel::Bmp } else { UnicodeLevel::Ascii };
    let owned: Vec<Span<'static>> = spans.into_iter().map(|s| Span::styled(s.content.into_owned(), s.style)).collect();
    Paragraph::new(TuiLine::from(crate::render::clip(owned, width, level)))
}

/// The messages typed during a turn, until the agent takes them: the last one first in line for
/// ↑ (edit) and Esc (cancel).
fn queued_widget(app: &App, width: usize, colors: &Palette, unicode: UnicodeLevel) -> Paragraph<'static> {
    let dim = colors.style(Color::DarkGray, true);
    let accent = colors.style(Color::Yellow, false);
    let mark = if unicode >= UnicodeLevel::Bmp { "⏸" } else { "|" };
    let count = app.queued.len();
    let lines: Vec<ratatui::text::Line<'static>> = app
        .queued
        .iter()
        .enumerate()
        .skip(count.saturating_sub(3))
        .map(|(i, text)| {
            let first = text.lines().next().unwrap_or("").to_owned();
            let mut spans = vec![
                Span::styled(format!("  {mark} "), accent),
                Span::styled(format!("{} · ", po_i18n::t!("tui.queued.label")), accent),
                Span::raw(first),
            ];
            if i + 1 == count {
                spans.push(Span::styled(format!("  {}", po_i18n::t!("tui.queued.hint")), dim));
            }
            ratatui::text::Line::from(crate::render::clip(spans, width, unicode))
        })
        .collect();
    Paragraph::new(lines)
}

fn input_widget<'a>(
    app: &'a App,
    rounded: bool,
    colors: &Palette,
    width: usize,
    visible: usize,
) -> Paragraph<'a> {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(if rounded { ratatui::widgets::BorderType::Rounded } else { ratatui::widgets::BorderType::Plain })
        .border_style(match app.work_mode.as_ref().map(|h| h.get()) {
            Some(po_agent::work_mode::WorkMode::Plan) => colors.style(Color::Cyan, false),
            Some(po_agent::work_mode::WorkMode::Bypass) => colors.style(Color::Red, false),
            _ => colors.style(Color::DarkGray, true),
        });

    // A cursor drawn in the text stays visible even when the terminal hides its own, which
    // happens behind some multiplexers.
    let text = app.input.text();
    let cursor = app.input.cursor();
    app.input.set_width(width);
    if text.is_empty() {
        // Empty input: what can be done, in place of the text. Disappears as soon as typing starts.
        let hint: String = if app.labs_rewriting.is_some() {
            po_i18n::t!("view.input.hint_contrib_edit").to_owned()
        } else if app.labs_revising {
            po_i18n::t!("view.input.hint_revise").to_owned()
        } else if width >= 70 && app.status.busy {
            // During a turn: how to pause and stop it, which nothing else shows.
            po_i18n::t!("view.input.hint_turn", pause = crate::labs::shortcut("pause").label())
        } else if width >= 70 && app.labs_alongside {
            po_i18n::t!(
                "view.input.hint_labs",
                pause = crate::labs::shortcut("pause").label(),
                hand = crate::labs::shortcut("labs").label()
            )
        } else if width >= 70 {
            po_i18n::t!("view.input.hint_wide").to_owned()
        } else if width >= 36 {
            po_i18n::t!("view.input.hint_mid").to_owned()
        } else {
            po_i18n::t!("view.input.hint_short").to_owned()
        };
        // The cursor waits over its first letter.
        let line = TuiLine::from(with_cursor(&hint, Some(0), colors.style(Color::DarkGray, true)));
        return Paragraph::new(line).block(block);
    }

    // When the input exceeds the visible height, we scroll to keep the cursor in view.
    let rows = crate::input::rows(text, width);
    let on = crate::input::row_of(&rows, cursor);
    let first = (on + 1).saturating_sub(visible);
    let lines: Vec<TuiLine> = rows
        .iter()
        .enumerate()
        .skip(first)
        .take(visible)
        .map(|(i, row)| TuiLine::from(with_cursor(crate::input::slice(text, row.start, row.end), (i == on).then(|| cursor - row.start), Style::default())))
        .collect();
    Paragraph::new(lines).block(block)
}

/// Question and proposed answers, wrapped to `width` columns.
fn question_lines(pending: &crate::question::Pending, width: usize, colors: &Palette, unicode: UnicodeLevel) -> Vec<TuiLine<'static>> {
    let fancy = unicode >= UnicodeLevel::Bmp;
    let accent = colors.style(Color::Cyan, false);
    let dim = colors.style(Color::DarkGray, true);
    let question = &pending.request.question;
    let mut lines: Vec<TuiLine<'static>> = crate::render::wrap_spans(
        vec![Span::styled(question.question.clone(), Style::default().add_modifier(Modifier::BOLD))],
        width,
    )
    .into_iter()
    .map(TuiLine::from)
    .collect();
    lines.push(TuiLine::from(""));
    let pointer = if fancy { "› " } else { "> " };
    let mut entries: Vec<(String, String)> =
        question.options.iter().map(|o| (o.label.clone(), o.description.clone())).collect();
    entries.push((po_i18n::t!("view.question.other_label").to_owned(), po_i18n::t!("view.question.other_desc").to_owned()));
    for (i, (label, description)) in entries.into_iter().enumerate() {
        let selected = i == pending.selected;
        let head = format!("{}{}. ", if selected { pointer } else { "  " }, i + 1);
        let label_style = if selected { accent.add_modifier(Modifier::BOLD) } else { Style::default() };
        let mut row = vec![Span::styled(head, accent), Span::styled(label, label_style)];
        if selected && i + 1 == pending.choices() && let Some(text) = &pending.typing {
            row.push(Span::raw(" : "));
            row.extend(with_cursor(text.text(), Some(text.cursor()), Style::default()));
        }
        for wrapped in crate::render::wrap_spans(row, width) {
            lines.push(TuiLine::from(wrapped));
        }
        if !description.is_empty() {
            for wrapped in crate::render::wrap_spans(vec![Span::styled(format!("     {description}"), dim)], width) {
                lines.push(TuiLine::from(wrapped));
            }
        }
    }
    lines
}

/// Preview of the highlighted answer, under a titled rule.
fn preview_lines(preview: &str, width: usize, colors: &Palette, unicode: UnicodeLevel) -> Vec<TuiLine<'static>> {
    let rule = if unicode >= UnicodeLevel::Bmp { "─" } else { "-" };
    let mut lines = vec![TuiLine::from(Span::styled(
        {
            let label = po_i18n::t!("view.question.preview");
            format!("{} {label} {}", rule.repeat(2), rule.repeat(width.saturating_sub(display_width(label, UnicodeLevel::Full) + 4)))
        },
        colors.style(Color::DarkGray, true),
    ))];
    for line in preview.lines() {
        let clean = po_term::width::sanitize_line(line);
        for wrapped in crate::render::wrap_spans(vec![Span::styled(clean, colors.style(Color::Cyan, false))], width) {
            lines.push(TuiLine::from(wrapped));
        }
    }
    lines
}

fn frame_block<'a>(title: String, rounded: bool, colors: &Palette) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(if rounded { ratatui::widgets::BorderType::Rounded } else { ratatui::widgets::BorderType::Plain })
        .border_style(colors.style(Color::DarkGray, true))
        .title(Span::styled(title, colors.style(Color::Cyan, false).add_modifier(Modifier::BOLD)))
}

/// Settings panel: tabs, "label · value" rows, explanation of the selected row.
fn panel_widget<'a>(
    panel: &'a crate::settings::Panel,
    rounded: bool,
    colors: &Palette,
    unicode: UnicodeLevel,
    width: usize,
    height: u16,
) -> Paragraph<'a> {
    use crate::settings::Action;
    let fancy = unicode >= UnicodeLevel::Bmp;
    let dim = colors.style(Color::DarkGray, true);
    let accent = colors.style(Color::Cyan, false);
    let mut lines: Vec<TuiLine> = Vec::new();

    // Tabs: the current one in relief, the others numbered to jump to with one key.
    let mut tabs: Vec<Span> = vec![Span::raw(" ")];
    for (i, tab) in panel.tabs.iter().enumerate() {
        let label = format!(" {} {} ", i + 1, tab.title);
        if i == panel.tab {
            tabs.push(Span::styled(label, accent.add_modifier(Modifier::REVERSED | Modifier::BOLD)));
        } else {
            tabs.push(Span::styled(label, dim));
        }
        tabs.push(Span::raw(" "));
    }
    lines.push(TuiLine::from(tabs));
    lines.push(TuiLine::from(Span::styled(if fancy { "─".repeat(width) } else { "-".repeat(width) }, dim)));

    let rows = panel.rows();
    // Room for the rows: frame, tabs, rules and footer removed.
    let room = (height as usize).saturating_sub(7).max(1);
    let first = panel.row.saturating_sub(room.saturating_sub(1));
    // A row without a value has the whole line for its name: it does not widen the column.
    let label_width =
        rows.iter().filter(|r| !r.value.is_empty()).map(|r| display_width(&r.label, UnicodeLevel::Full)).max().unwrap_or(0).min(width / 2).max(8);
    for (i, row) in rows.iter().enumerate().skip(first).take(room) {
        let selected = i == panel.row;
        let pointer = if selected { if fancy { "› " } else { "> " } } else { "  " };
        let label_room = if row.value.is_empty() { width.saturating_sub(8).max(label_width) } else { label_width };
        let label = truncate(&row.label, label_room, UnicodeLevel::Full).to_owned();
        let pad = " ".repeat(label_width.saturating_sub(display_width(&label, UnicodeLevel::Full)) + 2);
        let value_room = width.saturating_sub(label_width + 8);
        let value = truncate(&row.value, value_room, UnicodeLevel::Full).to_owned();
        let (left, right) = match row.action {
            Action::Choice { .. } if selected => {
                if fancy {
                    ("◂ ", " ▸")
                } else {
                    ("< ", " >")
                }
            }
            Action::Run(_) | Action::Prompt(_) | Action::Open(_) if selected => ("", if fancy { "  ↵" } else { "  <-" }),
            _ => ("", ""),
        };
        let label_style = if selected { Style::default().add_modifier(Modifier::BOLD) } else { Style::default() };
        let value_style = match row.action {
            Action::None => dim,
            _ if selected => accent,
            _ => Style::default(),
        };
        let mut spans = vec![Span::styled(pointer, accent)];
        if row.featured {
            spans.extend(crate::render::wave(&label, colors, true));
        } else {
            spans.push(Span::styled(label, label_style));
        }
        spans.extend([
            Span::raw(pad),
            Span::styled(left, accent),
            Span::styled(value, value_style),
            Span::styled(right, accent),
        ]);
        lines.push(TuiLine::from(spans));
    }
    if rows.is_empty() {
        lines.push(TuiLine::from(Span::styled(format!("  {}", po_i18n::t!("view.panel.empty")), dim)));
    }

    // Footer: the explanation of the selected row, then the keys.
    let filler = (height as usize).saturating_sub(lines.len() + 5);
    for _ in 0..filler {
        lines.push(TuiLine::from(""));
    }
    lines.push(TuiLine::from(Span::styled(if fancy { "─".repeat(width) } else { "-".repeat(width) }, dim)));
    let hint = panel.current().map(|r| r.hint.as_str()).unwrap_or("");
    let hint = format!(" {}", truncate(hint, width.saturating_sub(2), UnicodeLevel::Full));
    if panel.current().is_some_and(|r| r.featured) {
        lines.push(TuiLine::from(crate::render::wave(&hint, colors, false)));
    } else {
        lines.push(TuiLine::from(Span::styled(hint, dim)));
    }
    let keys = if width >= 60 {
        format!(" {}", po_i18n::t!("view.panel.keys_wide"))
    } else {
        format!(" {}", po_i18n::t!("view.panel.keys_narrow"))
    };
    lines.push(TuiLine::from(Span::styled(
        if fancy {
            keys
        } else {
            keys.replace('↑', "^").replace('↓', "v").replace('←', "<").replace('→', ">").replace('·', "|")
        },
        accent,
    )));
    Paragraph::new(lines).block(frame_block(format!(" {} ", po_i18n::t!("view.panel.title")), rounded, colors))
}

/// Palette: the search, then the best matches.
fn finder_widget<'a>(
    finder: &'a crate::settings::Finder,
    rounded: bool,
    colors: &Palette,
    width: usize,
) -> Paragraph<'a> {
    let dim = colors.style(Color::DarkGray, true);
    let accent = colors.style(Color::Cyan, false);
    let mut search = vec![Span::styled(" › ", accent)];
    if finder.query.text().is_empty() {
        search.extend(with_cursor(po_i18n::t!("view.finder.placeholder"), Some(0), dim));
    } else {
        search.extend(with_cursor(finder.query.text(), Some(finder.query.cursor()), Style::default()));
    }
    let mut lines = vec![TuiLine::from(search)];
    let matches = finder.matches();
    if matches.is_empty() {
        lines.push(TuiLine::from(Span::styled(format!("   {}", po_i18n::t!("view.finder.none")), dim)));
    }
    for (i, item) in matches.iter().take(crate::settings::FINDER_ROWS).enumerate() {
        let selected = i == finder.selected;
        let label = truncate(&item.label, width.saturating_sub(4), UnicodeLevel::Full).to_owned();
        let room = width.saturating_sub(display_width(&label, UnicodeLevel::Full) + 6);
        let detail = truncate(&item.detail, room, UnicodeLevel::Full).to_owned();
        lines.push(TuiLine::from(vec![
            Span::styled(if selected { " › " } else { "   " }, accent),
            Span::styled(label, if selected { accent.add_modifier(Modifier::BOLD) } else { Style::default() }),
            Span::raw("  "),
            Span::styled(detail, dim),
        ]));
    }
    Paragraph::new(lines).block(frame_block(format!(" {} ", po_i18n::t!("view.finder.title")), rounded, colors))
}

fn help_widget<'a>(rounded: bool, colors: &Palette) -> Paragraph<'a> {
    let lines: Vec<TuiLine> = shortcuts()
        .into_iter()
        .map(|(key, description)| {
            TuiLine::from(vec![
                Span::styled(format!(" {key:<12}"), colors.style(Color::Cyan, false)),
                Span::raw(description.to_string()),
            ])
        })
        .collect();

    Paragraph::new(lines).block(Block::default().title(format!(" {} ", po_i18n::t!("view.help.title"))).borders(Borders::ALL).border_type(if rounded {
        ratatui::widgets::BorderType::Rounded
    } else {
        ratatui::widgets::BorderType::Plain
    }))
}

/// Body of an approval request: the command (or path) wrapped at spaces, an empty line, then
/// the keys. The last row is always the footer.
pub fn approval_lines(summary: &str, width: usize, colors: &Palette) -> Vec<TuiLine<'static>> {
    let mut lines: Vec<TuiLine<'static>> = Vec::new();
    for part in summary.lines() {
        let clean = po_term::width::sanitize_line(part);
        for row in crate::render::wrap_spans(vec![Span::styled(clean, colors.style(Color::Cyan, false))], width.max(8)) {
            lines.push(TuiLine::from(row));
        }
    }
    lines.push(TuiLine::from(""));
    lines.push(TuiLine::from(vec![
        Span::styled(po_i18n::t!("view.approval.key_allow"), colors.style(Color::Green, false).add_modifier(Modifier::BOLD)),
        Span::raw(format!(" {}   ", po_i18n::t!("view.approval.allow"))),
        Span::styled(po_i18n::t!("view.approval.key_deny"), colors.style(Color::Red, false).add_modifier(Modifier::BOLD)),
        Span::raw(format!(" {} ", po_i18n::t!("view.approval.or"))),
        Span::styled(po_i18n::t!("view.approval.esc"), colors.style(Color::Red, false).add_modifier(Modifier::BOLD)),
        Span::raw(format!(" {}", po_i18n::t!("view.approval.deny"))),
    ]));
    lines
}

/// List of local models, with the highlighted row and the server state at the foot.
fn picker_widget<'a>(
    picker: &Picker,
    rounded: bool,
    colors: &Palette,
    unicode: UnicodeLevel,
    width: usize,
) -> Paragraph<'a> {
    // The cursor must stay visible on a terminal without Unicode: the arrow gives way to an
    // ASCII chevron rather than a white square.
    let pointer = if unicode >= UnicodeLevel::Bmp { "›" } else { ">" };

    let mut lines: Vec<TuiLine> = picker
        .entries
        .iter()
        .enumerate()
        .flat_map(|(index, entry)| {
            let chosen = index == picker.selected();
            let tone = if !entry.viable {
                Color::DarkGray
            } else if entry.loaded {
                Color::Green
            } else {
                Color::Reset
            };
            picker
                .rows(index, width, unicode, pointer)
                .into_iter()
                .map(|(left, right)| TuiLine::from(vec![Span::styled(left, colors.style(tone, chosen)), Span::styled(right, colors.style(Color::DarkGray, false))]))
                .collect::<Vec<_>>()
        })
        .collect();

    // The server state is not sacrificed: it is the information the user comes looking for. If
    // the two do not fit side by side, they go on two rows rather than dropping one of them.
    let keys = po_i18n::t!("view.picker.keys");
    let server = format!(" {}", po_i18n::t!("view.picker.server", server = picker.server));
    lines.push(TuiLine::from(""));
    if display_width(&server, unicode) + display_width(keys, unicode) + 4 <= width {
        lines.push(TuiLine::from(Span::styled(format!("{server}    {keys}"), colors.style(Color::Cyan, false))));
    } else {
        lines.push(TuiLine::from(Span::styled(
            truncate(&server, width, unicode).to_owned(),
            colors.style(Color::Cyan, false),
        )));
        lines.push(TuiLine::from(Span::styled(
            truncate(&format!(" {keys}"), width, unicode).to_owned(),
            colors.style(Color::Cyan, false),
        )));
    }

    Paragraph::new(lines).block(
        Block::default()
            .title(format!(" {} ", po_i18n::t!("view.picker.title")))
            .borders(Borders::ALL)
            .border_type(if rounded {
                ratatui::widgets::BorderType::Rounded
            } else {
                ratatui::widgets::BorderType::Plain
            })
            .border_style(colors.style(Color::Cyan, false)),
    )
}

/// A command's menu: the note, the items (the one in force marked), the keys; at most `room`
/// rows, the list scrolled to keep the highlighted item in sight.
fn menu_lines<'a>(menu: &crate::menu::Menu, colors: &Palette, unicode: UnicodeLevel, width: usize, room: usize, frame: usize) -> (Vec<TuiLine<'a>>, Vec<(usize, usize)>) {
    let wrap = |text: &str, style: Style| -> Vec<TuiLine<'a>> {
        crate::render::wrap_spans(vec![Span::styled(po_term::width::sanitize_line(text), style)], width.max(8))
            .into_iter()
            .map(TuiLine::from)
            .collect()
    };
    let pointer = if unicode >= UnicodeLevel::Bmp { "›" } else { ">" };
    let spinner: &[&str] = if unicode >= UnicodeLevel::Bmp { &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"] } else { &["|", "/", "-", "\\"] };
    let mut head = Vec::new();
    if let Some(note) = &menu.note {
        for (i, line) in note.lines().enumerate() {
            // A line starting with "~ " is the one under way: its spinner turns.
            match line.strip_prefix("~ ") {
                Some(rest) if menu.busy => head.extend(wrap(&format!("{} {rest}", spinner[frame % spinner.len()]), colors.style(Color::Cyan, false))),
                Some(rest) => head.extend(wrap(rest, colors.style(Color::DarkGray, false))),
                // The first line of a note says the state: in the text's colour, the rest discreet.
                None if i == 0 => head.extend(wrap(line, colors.style(Color::Reset, false))),
                None => head.extend(wrap(line, colors.style(Color::DarkGray, false))),
            }
        }
        head.push(TuiLine::from(""));
    }
    let mut foot = vec![TuiLine::from("")];
    let keys = if menu.back.is_some() { po_i18n::t!("tui.menu.keys_back") } else { po_i18n::t!("tui.menu.keys") };
    foot.extend(wrap(keys, colors.style(Color::Cyan, false)));

    // Pieces of a text at most `room` columns wide, cut between words (a long name without
    // spaces is cut where the room ends): nothing of it is lost.
    let pieces = |text: &str, room: usize| -> Vec<String> {
        crate::render::wrap_spans(vec![Span::raw(po_term::width::sanitize_line(text))], room.max(4))
            .into_iter()
            .map(|spans| spans.iter().map(|s| s.content.as_ref()).collect::<String>().trim_end().to_owned())
            .collect()
    };
    // Each item takes one row when its name and its detail fit side by side, else as many as it
    // needs: the name whole on its own rows, the detail under it.
    let rows: Vec<Vec<TuiLine>> = menu
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let chosen = index == menu.selected();
            let number = match item.key {
                Some(key) => key.to_ascii_uppercase().to_string(),
                None if index < 9 => format!("{}", index + 1),
                None => " ".into(),
            };
            let mut right = item.detail.clone();
            if item.current {
                let mark = format!("● {}", po_i18n::t!("tui.menu.in_force"));
                right = if right.is_empty() { mark } else { format!("{right} · {mark}") };
            }
            let prefix = format!("{} {number} ", if chosen { pointer } else { " " });
            let left = format!("{prefix}{}", item.label);
            let tone = if item.current { Color::Green } else { Color::Reset };
            let style = if chosen { colors.style(tone, false).add_modifier(Modifier::BOLD) } else { colors.style(tone, false) };
            let dim = colors.style(Color::DarkGray, false);
            let (left_width, right_width) = (display_width(&left, unicode), display_width(&right, unicode));
            if left_width + right_width + usize::from(!right.is_empty()) <= width {
                let gap = width.saturating_sub(left_width + right_width);
                return vec![TuiLine::from(vec![Span::styled(left, style), Span::raw(" ".repeat(gap)), Span::styled(right, dim)])];
            }
            let indent = display_width(&prefix, unicode);
            let pad = " ".repeat(indent);
            let room = width.saturating_sub(indent).max(4);
            let mut lines: Vec<TuiLine> = pieces(&item.label, room)
                .into_iter()
                .enumerate()
                .map(|(i, piece)| TuiLine::from(Span::styled(format!("{}{piece}", if i == 0 { &prefix } else { &pad }), style)))
                .collect();
            if !right.is_empty() {
                lines.extend(pieces(&right, room).into_iter().map(|piece| TuiLine::from(vec![Span::raw(pad.clone()), Span::styled(piece, dim)])));
            }
            lines
        })
        .collect();
    // A note as tall as the screen (a QR code on a small one) leaves room for the choices and the
    // keys: hidden below it, nothing could be chosen. The rest of it is a page away.
    let list_min = rows.iter().map(Vec::len).sum::<usize>().min(3);
    if head.len() + list_min + foot.len() > room {
        foot.remove(0);
        if head.len() + 1 + foot.len() > room {
            let shown = room.saturating_sub(2 + foot.len()).max(1);
            let from = menu.note_from.min(head.len().saturating_sub(shown));
            head = head.into_iter().skip(from).take(shown).collect();
            head.push(TuiLine::from(Span::styled(po_i18n::t!("tui.menu.note_more"), colors.style(Color::Cyan, false))));
        }
    }
    let list_room = room.saturating_sub(head.len() + foot.len()).max(1);
    // The first item shown: the highlighted one and as many before it as the room holds.
    let selected = menu.selected().min(rows.len().saturating_sub(1));
    let mut first = selected;
    let mut used = rows.get(selected).map_or(0, Vec::len);
    while first > 0 && used + rows[first - 1].len() <= list_room {
        first -= 1;
        used += rows[first].len();
    }
    let mut at: Vec<(usize, usize)> = Vec::new();
    let mut lines = head;
    let mut taken = 0;
    for (index, item_lines) in rows.into_iter().enumerate().skip(first) {
        for line in item_lines {
            if taken == list_room {
                break;
            }
            at.push((lines.len(), index));
            lines.push(line);
            taken += 1;
        }
    }
    lines.extend(foot);
    (lines, at)
}

/// Screen rows of a popup's lines (`(line, item)`, lines counted inside its border).
fn row_rects(popup: Rect, rows: Vec<(usize, usize)>) -> Vec<(Rect, usize)> {
    rows.into_iter()
        .filter(|(line, _)| (*line as u16) < popup.height.saturating_sub(2))
        .map(|(line, item)| (Rect { x: popup.x + 1, y: popup.y + 1 + line as u16, width: popup.width.saturating_sub(2), height: 1 }, item))
        .collect()
}

/// The catalog's browser: the list (or the extension highlighted, in detail), what the last
/// action said, and the keys at the foot.
fn catalog_widget<'a>(
    browser: &crate::catalog::Browser,
    rounded: bool,
    colors: &Palette,
    unicode: UnicodeLevel,
    area: Rect,
) -> (Paragraph<'a>, Vec<(usize, usize)>) {
    use po_i18n::t;
    let width = area.width.saturating_sub(2) as usize;
    let height = area.height.saturating_sub(2) as usize;
    let wrap = |text: &str, style: Style| -> Vec<TuiLine<'a>> {
        crate::render::wrap_spans(vec![Span::styled(po_term::width::sanitize_line(text), style)], width.max(8))
            .into_iter()
            .map(TuiLine::from)
            .collect()
    };
    let pointer = if unicode >= UnicodeLevel::Bmp { "›" } else { ">" };
    let thumb = |n: u64| if unicode >= UnicodeLevel::Full { format!("👍 {n}") } else { format!("+{n}") };
    let marks = |entry: &crate::catalog::Entry| {
        let mut marks = Vec::new();
        if entry.certified {
            marks.push(t!("tui.catalog.certified").to_owned());
        }
        marks.push(thumb(entry.votes));
        if entry.installed {
            marks.push(t!("tui.catalog.installed").to_owned());
        }
        marks.join(" · ")
    };

    // The foot: what happened, then the keys.
    let mut foot = Vec::new();
    if browser.busy {
        foot.extend(wrap(t!("tui.catalog.working"), colors.style(Color::Yellow, false)));
    } else if let Some((message, failed)) = &browser.message {
        for line in message.lines() {
            foot.extend(wrap(line, colors.style(if *failed { Color::Red } else { Color::Green }, false)));
        }
    }
    let keys = if browser.details.is_some() { t!("tui.catalog.keys_details") } else { t!("tui.catalog.keys") };
    foot.extend(wrap(keys, colors.style(Color::Cyan, false)));
    let room = height.saturating_sub(foot.len() + 1);

    let mut body: Vec<TuiLine> = Vec::new();
    // The list's rows on screen, and the extension of each.
    let mut at = Vec::new();
    if browser.loading {
        body.push(TuiLine::from(t!("tui.catalog.loading")));
    } else if let (Some(files), Some(entry)) = (&browser.details, browser.current()) {
        let mut lines = Vec::new();
        lines.extend(wrap(&format!("{} ({})", entry.title, entry.name), Style::default().add_modifier(Modifier::BOLD)));
        lines.extend(wrap(entry.description.trim(), Style::default()));
        let status = if entry.certified { t!("tui.catalog.certified") } else { t!("tui.catalog.not_certified") };
        let mut facts = vec![crate::labs::category_label(&entry.category), t!("tui.catalog.by", author = entry.author), thumb(entry.votes), status.to_owned()];
        if entry.installed {
            facts.push(t!("tui.catalog.installed").to_owned());
        }
        lines.extend(wrap(&facts.join(" · "), colors.style(Color::DarkGray, false)));
        for (path, text) in files {
            lines.push(TuiLine::from(""));
            lines.extend(wrap(&format!("── {path}"), colors.style(Color::Cyan, false).add_modifier(Modifier::BOLD)));
            for line in text.lines() {
                lines.extend(wrap(line, Style::default()));
            }
        }
        let skip = (browser.scroll as usize).min(lines.len().saturating_sub(room));
        body.extend(lines.into_iter().skip(skip).take(room));
    } else if browser.visible().is_empty() {
        if browser.message.is_none() {
            body.push(TuiLine::from(t!("tui.catalog.empty")));
        }
    } else {
        // The description of the one highlighted, under the list.
        let mut about = Vec::new();
        if let Some(entry) = browser.current() {
            about.push(TuiLine::from(""));
            about.extend(wrap(entry.description.trim(), Style::default()).into_iter().take(3));
            if !entry.author.is_empty() {
                about.extend(wrap(&t!("tui.catalog.by", author = entry.author), colors.style(Color::DarkGray, false)));
            }
        }
        let mut rows = Vec::new();
        let mut row_entry: Vec<Option<usize>> = Vec::new();
        let mut chosen_row = 0;
        let mut category = "";
        for (index, entry) in browser.visible().into_iter().enumerate() {
            if browser.category.is_none() && entry.category != category {
                category = &entry.category;
                rows.push(TuiLine::from(Span::styled(crate::labs::category_label(category), colors.style(Color::Cyan, false).add_modifier(Modifier::BOLD))));
                row_entry.push(None);
            }
            let chosen = index == browser.selected();
            if chosen {
                chosen_row = rows.len();
            }
            let right = marks(entry);
            let right_width = display_width(&right, unicode);
            let left = format!("{} {}", if chosen { pointer } else { " " }, entry.title);
            let left = po_term::width::truncate_with_ellipsis(&left, width.saturating_sub(right_width + 1), unicode);
            let gap = width.saturating_sub(display_width(&left, unicode) + right_width);
            let style = if chosen { Style::default().add_modifier(Modifier::BOLD) } else { Style::default() };
            let tone = if entry.installed { Color::Green } else { Color::Reset };
            row_entry.push(Some(index));
            rows.push(TuiLine::from(vec![
                Span::styled(left, colors.style(tone, false).patch(style)),
                Span::raw(" ".repeat(gap)),
                Span::styled(right, colors.style(Color::DarkGray, false)),
            ]));
        }
        let list_room = room.saturating_sub(about.len()).max(1);
        let first = (chosen_row + 1).saturating_sub(list_room);
        for (line, entry) in row_entry.iter().skip(first).take(list_room).enumerate() {
            if let Some(entry) = entry {
                at.push((line, *entry));
            }
        }
        body.extend(rows.into_iter().skip(first).take(list_room));
        body.extend(about);
    }

    let mut lines: Vec<TuiLine> = body.into_iter().take(room).collect();
    while lines.len() < room {
        lines.push(TuiLine::from(""));
    }
    lines.push(TuiLine::from(""));
    lines.extend(foot);

    let shown = match &browser.category {
        Some(category) => crate::labs::category_label(category),
        None => t!("tui.catalog.all").to_owned(),
    };
    let widget = Paragraph::new(lines).block(
        Block::default()
            .title(format!(" {} · {shown} ", t!("tui.catalog.title")))
            .borders(Borders::ALL)
            .border_type(if rounded { ratatui::widgets::BorderType::Rounded } else { ratatui::widgets::BorderType::Plain })
            .border_style(colors.style(Color::Cyan, false)),
    );
    (widget, at)
}

/// Centered area, bounded to what the screen can actually display.
pub fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moving the cursor changes the look of one cell and moves no character (reported: a gap
    /// opened to its right at every step).
    #[test]
    fn moving_the_cursor_moves_no_character() {
        let colors = Palette::new(ColorDepth::Ansi256);
        let mut app = App::new();
        app.input.insert_str("ouvre « l'été » puis src/main.rs et 日本語 à la fin\nseconde ligne");
        let draw = |app: &App| {
            let area = Rect { x: 0, y: 0, width: 24, height: 10 };
            let mut buf = Buffer::empty(area);
            input_widget(app, true, &colors, 22, 8).render(area, &mut buf);
            let cells = || (0..area.height).flat_map(|y| (0..area.width).map(move |x| (x, y)));
            let text: String = cells().map(|p| buf[p].symbol().to_owned()).collect();
            let on: Vec<(u16, u16)> = cells().filter(|&p| buf[p].modifier.contains(Modifier::REVERSED)).collect();
            (text, on)
        };
        let (still, _) = draw(&app);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..app.input.text().chars().count() {
            let (text, on) = draw(&app);
            assert_eq!(text, still, "cursor at {}", app.input.cursor());
            assert!(!on.is_empty() && seen.insert(on[0]), "a cursor, in a place of its own");
            app.input.move_left();
        }
    }

    /// Po Labs in the title row: where it stands, the requests waiting while it does something
    /// else, never wider than given.
    #[test]
    fn po_labs_says_where_it_stands_in_one_line_of_the_title_row() {
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let colors = Palette::new(ColorDepth::Ansi256);
        let text = |line: TuiLine| line.spans.iter().map(|s| s.content.to_string()).collect::<String>();
        let mut app = App::new();
        app.labs = true;
        let mut book = crate::labs::Notebook::default();
        book.add("Show videos inline", "improvement", false);
        book.add("A GIF freezes", "bug", true);
        app.labs_book = book;
        assert_eq!(text(labs_top_line(&app, 80, &colors)), "Po Labs · 2 demande(s) en attente ");

        app.labs_activity = Some(String::new());
        assert_eq!(text(labs_top_line(&app, 80, &colors)), "Po Labs · travaille en parallèle · 2 en attente ", "no step yet: no dangling separator");
        app.labs_activity = Some("lit main.rs".into());
        let line = text(labs_top_line(&app, 30, &colors));
        assert!(line.starts_with("Po Labs · travaille"), "{line}");
        assert!(display_width(&line, UnicodeLevel::Full) <= 30, "{line}");

        app.labs_activity = None;
        app.labs_failed = Some("transport".into());
        assert!(text(labs_top_line(&app, 80, &colors)).starts_with("● Po Labs"), "a failed run shows");
    }

    #[test]
    fn a_touch_on_a_menu_row_finds_its_item_even_scrolled_and_under_a_note() {
        use crate::menu::{Item, Menu};
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let items = (0..20).map(|i| Item::run(format!("item {i}"), format!("/x {i}"))).collect();
        let mut menu = Menu::new("t", items).note("a note");
        menu.move_by(15);
        let colors = Palette::new(ColorDepth::Ansi256);
        let (lines, rows) = menu_lines(&menu, &colors, UnicodeLevel::Full, 50, 12, 0);
        // The note and its blank line come first; the item highlighted is among the rows shown.
        assert_eq!(rows.first().map(|r| r.0), Some(2));
        assert!(rows.iter().any(|(_, item)| *item == 15));
        for (line, item) in &rows {
            let text: String = lines[*line].spans.iter().map(|s| s.content.as_ref()).collect();
            assert!(text.contains(&format!("item {item}")), "{text}");
        }
        let rects = row_rects(Rect { x: 0, y: 0, width: 52, height: lines.len() as u16 + 2 }, rows);
        assert_eq!(rects[0].0.y, 3, "under the border, the note and its blank line");
    }

    #[test]
    fn a_long_name_is_shown_whole_over_several_rows_and_every_row_belongs_to_its_item() {
        use crate::menu::{Item, Menu};
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let long = "Qwen3.8-Flash-Next-GSQ-RCO-IQ3_XXS-00001-of-00002-un-nom-vraiment-long";
        let items = vec![
            Item::run("court", "/x a").detail("d"),
            Item::run(format!("★ {long}"), "/x b").detail("recommandé · Strata · 33.4 GB · un détail qui ne tient pas à côté"),
            Item::run("dernier", "/x c"),
        ];
        let menu = Menu::new("t", items).at(1);
        let colors = Palette::new(ColorDepth::Ansi256);
        let (lines, rows) = menu_lines(&menu, &colors, UnicodeLevel::Full, 40, 30, 0);
        let text: Vec<String> = lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
        let of = |item: usize| -> String { rows.iter().filter(|(_, i)| *i == item).map(|(l, _)| text[*l].trim().to_owned()).collect::<Vec<_>>().join("") };
        let joined = of(1).replace(' ', "");
        assert!(joined.contains(&long.replace(' ', "")), "the whole name: {text:?}");
        assert!(joined.contains("undétailquinetientpas"), "the detail under it: {text:?}");
        assert!(rows.iter().filter(|(_, i)| *i == 1).count() >= 3, "{text:?}");
        assert!(text.iter().all(|l| po_term::width::display_width(l, UnicodeLevel::Full) <= 40), "{text:?}");
        assert!(!text.iter().any(|l| l.contains('…')), "nothing cut: {text:?}");
        // A short item keeps its single row, name and detail side by side.
        assert_eq!(rows.iter().filter(|(_, i)| *i == 0).count(), 1);
        // Scrolled in a small room, the highlighted item stays whole in sight.
        let (_, few) = menu_lines(&menu, &colors, UnicodeLevel::Full, 40, 9, 0);
        assert!(few.iter().any(|(_, i)| *i == 1), "{few:?}");
    }

    #[test]
    fn a_note_taller_than_the_screen_leaves_the_choices_and_the_keys_in_sight() {
        use crate::menu::{Item, Menu};
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let note = (0..30).map(|i| format!("ligne {i}")).collect::<Vec<_>>().join("\n");
        let mut menu = Menu::new("t", vec![Item::run("ouvrir", "/x a"), Item::run("retour", "/x b")]).note(note);
        let colors = Palette::new(ColorDepth::Ansi256);
        let shown = |menu: &Menu, room: usize| -> Vec<String> {
            let (lines, rows) = menu_lines(menu, &colors, UnicodeLevel::Full, 50, room, 0);
            assert!(!rows.is_empty() && lines.len() <= room, "{} rows in {room}", lines.len());
            lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
        };
        for room in [8, 12, 20] {
            let text = shown(&menu, room).join("\n");
            assert!(text.contains("ligne 0") && text.contains("ouvrir") && text.contains("Échap"), "{text}");
        }
        menu.page(5);
        let text = shown(&menu, 12).join("\n");
        assert!(!text.contains("ligne 4\n") && text.contains("ligne 5"), "{text}");
        menu.page(99);
        assert!(shown(&menu, 12).join("\n").contains("ligne 29"));
    }

    #[test]
    fn a_busy_menu_turns_its_spinner_and_a_letter_replaces_the_number() {
        use crate::menu::{Item, Menu};
        po_i18n::set_lang(po_i18n::Lang::Fr);
        let menu = Menu::new("t", vec![Item::close("Quitter"), Item::run("Activer", "/x on").key('o')]).note("État\n~ En attente").busy(true).back("/x");
        let colors = Palette::new(ColorDepth::Ansi256);
        let text = |frame| -> Vec<String> {
            let (lines, _) = menu_lines(&menu, &colors, UnicodeLevel::Full, 50, 20, frame);
            lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
        };
        let (first, second) = (text(0), text(1));
        assert!(first[1].starts_with("⠋ En attente") && second[1].starts_with("⠙ En attente"), "{first:?}");
        assert!(first.iter().any(|l| l.contains("O Activer")), "{first:?}");
        assert!(first.iter().any(|l| l.contains("1 Quitter")));
        assert!(first.last().unwrap().contains("retour"), "Esc goes back: {first:?}");
    }

    #[test]
    fn the_centered_area_stays_within_the_screen() {
        let area = Rect { x: 0, y: 0, width: 80, height: 24 };
        let popup = centered(area, 40, 10);
        assert_eq!(popup.width, 40);
        assert_eq!(popup.x, 20);
        assert_eq!(popup.y, 7);
    }

    #[test]
    fn a_window_larger_than_the_screen_is_bounded() {
        // On a phone in portrait mode, a 70-column window does not fit.
        let area = Rect { x: 0, y: 0, width: 30, height: 8 };
        let popup = centered(area, 70, 20);
        assert_eq!(popup.width, 30);
        assert_eq!(popup.height, 8);
        assert_eq!(popup.x, 0);
    }

    #[test]
    fn without_color_the_style_stays_neutral() {
        let palette = Palette::new(ColorDepth::None);
        assert_eq!(palette.style(Color::Yellow, false).fg, None);
        let colored = Palette::new(ColorDepth::TrueColor);
        assert_eq!(colored.style(Color::Yellow, false).fg, Some(Color::Yellow));
    }
}

#[cfg(test)]
mod markdown_tests {
    use super::*;

    #[test]
    fn bold_and_code_are_recognized() {
        let pieces = inline_markdown("It declares **1 server** : `fs`.");
        assert_eq!(
            pieces,
            vec![
                ("It declares ".into(), Emphasis::Plain),
                ("1 server".into(), Emphasis::Bold),
                (" : ".into(), Emphasis::Plain),
                ("fs".into(), Emphasis::Code),
                (".".into(), Emphasis::Plain),
            ]
        );
    }

    #[test]
    fn code_inside_bold_and_headings_loses_its_backticks() {
        let pieces = inline_markdown(r"**`D:\AI\`** : production");
        assert_eq!(pieces[0], (r"D:\AI\".to_owned(), Emphasis::Code));
        assert_eq!(pieces[1], (" : production".to_owned(), Emphasis::Plain));
        let mut in_code = false;
        let heading_line = markdown_line(r"### `D:\Projects\` - main", &mut in_code, UnicodeLevel::Full, &Palette::new(ColorDepth::None));
        let text: String = heading_line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, r"D:\Projects\ - main");
    }

    #[test]
    fn an_unclosed_marker_stays_literal() {
        let pieces = inline_markdown("start **mid-stream");
        assert_eq!(pieces, vec![("start **mid-stream".into(), Emphasis::Plain)]);
        assert_eq!(inline_markdown("a ` b"), vec![("a ` b".into(), Emphasis::Plain)]);
    }

    #[test]
    fn no_text_is_lost() {
        for text in ["**a** `b` c", "`x`**y**", "****", "``", "é**è**à", "- **list**"] {
            let rendered: String = inline_markdown(text).into_iter().map(|(t, _)| t).collect();
            let expected = text.replace("**", "").replace('`', "");
            // Only paired markers disappear; the text never does.
            assert!(rendered.len() >= expected.len(), "{text} → {rendered}");
        }
    }

    #[test]
    fn code_blocks_span_lines() {
        let palette = Palette::new(ColorDepth::TrueColor);
        let mut in_code = false;
        markdown_line("```rust", &mut in_code, UnicodeLevel::Full, &palette);
        assert!(in_code);
        let line = markdown_line("let **x** = 1;", &mut in_code, UnicodeLevel::Full, &palette);
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains("**x**"), "no markdown inside a code block: {text}");
        markdown_line("```", &mut in_code, UnicodeLevel::Full, &palette);
        assert!(!in_code);
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;

    fn rows_of(n: usize, width: usize) -> Vec<TuiLine<'static>> {
        (0..n).map(|i| TuiLine::from(format!("{i:03} {}", "x".repeat(width)))).collect()
    }

    #[test]
    fn without_scrolling_the_end_is_visible() {
        // 50 lines of 2 rows each at 20 columns, a 10-row screen.
        let (window, top) = bottom_window(rows_of(50, 30), 20, 10, 0);
        let last = window.last().unwrap().spans[0].content.to_string();
        assert!(last.starts_with("049"), "{last}");
        let rows: usize =
            window.iter().map(|l| Paragraph::new(l.clone()).wrap(Wrap { trim: false }).line_count(20)).sum();
        assert_eq!(rows - top, 10, "the screen is filled to the bottom");
    }

    #[test]
    fn scrolling_goes_up_by_as_many_rows() {
        let (window, top) = bottom_window(rows_of(50, 5), 40, 10, 4);
        // One-row lines: the window holds 14 lines, 0 are skipped at the top and the last 4 are
        // below the screen.
        assert_eq!(window.len(), 14);
        assert_eq!(top, 0);
    }

    #[test]
    fn a_short_conversation_stays_at_the_top() {
        let (window, top) = bottom_window(rows_of(3, 5), 40, 10, 0);
        assert_eq!(window.len(), 3);
        assert_eq!(top, 0);
    }
}
