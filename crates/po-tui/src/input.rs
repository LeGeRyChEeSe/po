//! Input area: the text being written, its cursor, its editing keys, and how it lies on screen.
//!
//! How the text wraps never depends on the cursor, and the cursor is drawn *over* a character:
//! moving it moves nothing else. (It was a glyph inserted in the text, which pushed whatever
//! followed one column to the right.)

use std::cell::Cell;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;

/// A screen row of the input: the characters `[start, end)` of the text, the line break that
/// ends it left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub start: usize,
    pub end: usize,
}

/// Columns of a grapheme, counted as the terminal library draws it.
fn cells(grapheme: &str) -> usize {
    ratatui::text::Span::raw(grapheme).width()
}

/// Lays the text out in `width` columns, by words, a word longer than a row being cut.
///
/// The last column is kept free of words: only the space that ends a row goes there, or the
/// cursor when the text stops at the edge - it always has a cell of its own.
pub fn rows(text: &str, width: usize) -> Vec<Row> {
    let limit = width.saturating_sub(1).max(1);
    let mut rows = Vec::new();
    let (mut start, mut col, mut at) = (0usize, 0usize, 0usize);
    // Where the row may be cut: the position after its last space, and the column there.
    let mut cut: Option<(usize, usize)> = None;
    for grapheme in text.graphemes(true) {
        let begin = at;
        at += grapheme.chars().count();
        if grapheme.contains('\n') {
            rows.push(Row { start, end: begin });
            (start, col, cut) = (at, 0, None);
            continue;
        }
        let wide = cells(grapheme);
        let space = grapheme.chars().all(char::is_whitespace);
        let room = if space { limit + 1 } else { limit };
        if col + wide > room && begin > start {
            match cut.filter(|_| !space) {
                // The word goes whole to the next row.
                Some((position, column)) if position > start => {
                    rows.push(Row { start, end: position });
                    (start, col) = (position, col - column);
                }
                _ => {
                    rows.push(Row { start, end: begin });
                    (start, col) = (begin, 0);
                }
            }
            cut = None;
            // What was carried over may already fill the row (a wide character at the edge).
            if col + wide > room && begin > start {
                rows.push(Row { start, end: begin });
                (start, col) = (begin, 0);
            }
        }
        col += wide;
        if space {
            cut = Some((at, col));
        }
    }
    rows.push(Row { start, end: at });
    // The space typed last took the last column: the cursor waits on the next row.
    if col > limit && width > 1 {
        rows.push(Row { start: at, end: at });
    }
    rows
}

/// The row the cursor is on.
pub fn row_of(rows: &[Row], cursor: usize) -> usize {
    rows.iter().rposition(|row| row.start <= cursor).unwrap_or(0)
}

/// The piece of text between two positions counted in characters.
pub fn slice(text: &str, start: usize, end: usize) -> &str {
    let offset = |index: usize| text.char_indices().nth(index).map_or(text.len(), |(offset, _)| offset);
    &text[offset(start)..offset(end.max(start))]
}

/// What a character belongs to, for the moves by word. An apostrophe is part of its word.
#[derive(PartialEq, Eq, Clone, Copy)]
enum Class {
    Space,
    Word,
    Sign,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if po_term::input::word_char(c) {
        Class::Word
    } else {
        Class::Sign
    }
}

/// What the last change was: a run of the same kind is undone at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edit {
    Typing,
    Erasing,
    Other,
}

/// States kept for Ctrl+Z.
const UNDO_DEPTH: usize = 200;

/// Input area: a buffer with a cursor, and a recallable history.
#[derive(Debug, Clone, Default)]
pub struct Input {
    buffer: String,
    /// Counted in characters, not bytes: inserting after an accent must land in the right place.
    cursor: usize,
    history: Vec<String>,
    /// Position in the history; `None` means a fresh input is being edited.
    history_index: Option<usize>,
    /// The text being written when the history was opened, given back on the way down.
    draft: String,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    last_edit: Option<Edit>,
    /// Columns it was last drawn in: Up and Down follow the rows seen.
    width: Cell<usize>,
    /// Column kept while Up and Down cross shorter rows.
    column: Option<usize>,
}

impl Input {
    /// An input holding `text`, cursor at its end.
    pub fn with_text(text: impl Into<String>) -> Self {
        let buffer = text.into();
        Self { cursor: buffer.chars().count(), buffer, ..Self::default() }
    }

    pub fn text(&self) -> &str {
        &self.buffer
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.trim().is_empty()
    }

    /// Told by the drawing: the columns the text has.
    pub fn set_width(&self, width: usize) {
        self.width.set(width);
    }

    fn len(&self) -> usize {
        self.buffer.chars().count()
    }

    fn chars(&self) -> Vec<char> {
        self.buffer.chars().collect()
    }

    fn byte_offset(&self, char_index: usize) -> usize {
        self.buffer.char_indices().nth(char_index).map(|(offset, _)| offset).unwrap_or(self.buffer.len())
    }

    /// Moves the cursor, which ends the run of keys Ctrl+Z undoes at once.
    fn go(&mut self, position: usize) {
        self.cursor = position;
        self.column = None;
        self.last_edit = None;
    }

    /// Keeps the text as it is before a change.
    fn keep(&mut self, edit: Edit) {
        self.column = None;
        self.redo.clear();
        if edit == Edit::Other || self.last_edit != Some(edit) {
            self.undo.push((self.buffer.clone(), self.cursor));
            if self.undo.len() > UNDO_DEPTH {
                self.undo.remove(0);
            }
        }
        self.last_edit = Some(edit);
    }

    fn put(&mut self, c: char) {
        let byte = self.byte_offset(self.cursor);
        self.buffer.insert(byte, c);
        self.cursor += 1;
    }

    /// Removes the characters `[start, end)`, the cursor left where they were.
    fn cut(&mut self, start: usize, end: usize, edit: Edit) {
        if start >= end {
            return;
        }
        self.keep(edit);
        let bytes = self.byte_offset(start)..self.byte_offset(end);
        self.buffer.replace_range(bytes, "");
        self.cursor = start;
    }

    pub fn insert(&mut self, c: char) {
        // A word at a time: Ctrl+Z takes back what was typed word by word.
        let new_word = !c.is_whitespace() && self.cursor > 0 && self.chars().get(self.cursor - 1).is_some_and(|p| p.is_whitespace());
        if new_word {
            self.last_edit = None;
        }
        self.keep(Edit::Typing);
        self.put(c);
    }

    /// Inserts pasted text. Windows line endings are reduced to `\n`, a tab becomes four
    /// spaces, and any other control character is dropped: a paste must not be able to drive
    /// the terminal through the input area.
    pub fn insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.keep(Edit::Other);
        let mut clean = String::with_capacity(text.len());
        for c in text.replace("\r\n", "\n").replace('\r', "\n").chars() {
            match c {
                '\n' => clean.push('\n'),
                '\t' => clean.push_str("    "),
                c if c.is_control() => {}
                c => clean.push(c),
            }
        }
        let byte = self.byte_offset(self.cursor);
        self.buffer.insert_str(byte, &clean);
        self.cursor += clean.chars().count();
    }

    /// Replaces the whole input, cursor included (completion).
    pub fn replace(&mut self, text: String, cursor: usize) {
        self.keep(Edit::Other);
        self.cursor = cursor.min(text.chars().count());
        self.buffer = text;
    }

    /// Ctrl+Z.
    pub fn undo(&mut self) {
        if let Some((text, cursor)) = self.undo.pop() {
            self.redo.push((std::mem::replace(&mut self.buffer, text), self.cursor));
            self.go(cursor);
        }
    }

    /// Ctrl+Shift+Z.
    pub fn redo(&mut self) {
        if let Some((text, cursor)) = self.redo.pop() {
            self.undo.push((std::mem::replace(&mut self.buffer, text), self.cursor));
            self.go(cursor);
        }
    }

    // --- Positions -------------------------------------------------------------------------

    /// The character before the cursor as seen: an accent or an emoji of several code points is
    /// crossed, and erased, in one go.
    fn previous(&self) -> usize {
        let head = slice(&self.buffer, 0, self.cursor);
        self.cursor - head.graphemes(true).next_back().map_or(0, |g| g.chars().count())
    }

    fn next(&self) -> usize {
        let tail = &self.buffer[self.byte_offset(self.cursor)..];
        self.cursor + tail.graphemes(true).next().map_or(0, |g| g.chars().count())
    }

    /// Start of the word before the cursor.
    fn word_start(&self) -> usize {
        let chars = self.chars();
        let mut at = self.cursor;
        while at > 0 && class(chars[at - 1]) == Class::Space {
            at -= 1;
        }
        if at > 0 {
            let kind = class(chars[at - 1]);
            while at > 0 && class(chars[at - 1]) == kind {
                at -= 1;
            }
        }
        at
    }

    /// Start of the word after the one under the cursor.
    fn next_word(&self) -> usize {
        let chars = self.chars();
        let mut at = self.cursor;
        if at < chars.len() {
            let kind = class(chars[at]);
            while at < chars.len() && kind != Class::Space && class(chars[at]) == kind {
                at += 1;
            }
            while at < chars.len() && class(chars[at]) == Class::Space {
                at += 1;
            }
        }
        at
    }

    fn line_start(&self) -> usize {
        self.chars()[..self.cursor].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self) -> usize {
        let chars = self.chars();
        chars[self.cursor..].iter().position(|c| *c == '\n').map_or(chars.len(), |i| self.cursor + i)
    }

    // --- Moves -----------------------------------------------------------------------------

    pub fn move_left(&mut self) {
        self.go(self.previous());
    }

    pub fn move_right(&mut self) {
        self.go(self.next());
    }

    /// Ctrl+Left.
    pub fn move_word_left(&mut self) {
        self.go(self.word_start());
    }

    /// Ctrl+Right.
    pub fn move_word_right(&mut self) {
        self.go(self.next_word());
    }

    /// Start of the current line; the whole text's with [`Self::move_to_start`].
    pub fn move_home(&mut self) {
        self.go(self.line_start());
    }

    pub fn move_end(&mut self) {
        self.go(self.line_end());
    }

    pub fn move_to_start(&mut self) {
        self.go(0);
    }

    pub fn move_to_end(&mut self) {
        self.go(self.len());
    }

    /// One row up or down, in the same column; `false` when there is none on that side.
    pub fn move_row(&mut self, down: bool) -> bool {
        let width = match self.width.get() {
            0 => usize::MAX,
            width => width,
        };
        let rows = rows(&self.buffer, width);
        let current = row_of(&rows, self.cursor);
        let target = if down { current + 1 } else { current.wrapping_sub(1) };
        if target >= rows.len() {
            return false;
        }
        let column = self.column.unwrap_or_else(|| slice(&self.buffer, rows[current].start, self.cursor).graphemes(true).map(cells).sum());
        let row = rows[target];
        let (mut at, mut col, mut last) = (row.start, 0, row.start);
        for grapheme in slice(&self.buffer, row.start, row.end).graphemes(true) {
            if col + cells(grapheme) > column {
                break;
            }
            last = at;
            col += cells(grapheme);
            at += grapheme.chars().count();
        }
        // The end of a wrapped row is the start of the next one: stay on its last character.
        if at == row.end && rows.get(target + 1).is_some_and(|next| next.start == at) {
            at = last;
        }
        self.go(at);
        self.column = Some(column);
        true
    }

    // --- Deletions -------------------------------------------------------------------------

    pub fn backspace(&mut self) {
        self.cut(self.previous(), self.cursor, Edit::Erasing);
    }

    pub fn delete(&mut self) {
        self.cut(self.cursor, self.next(), Edit::Erasing);
    }

    /// Ctrl+W: the word before the cursor, up to the space that precedes it (a whole path).
    pub fn delete_word_back(&mut self) {
        let chars = self.chars();
        let mut start = self.cursor;
        while start > 0 && chars[start - 1].is_whitespace() {
            start -= 1;
        }
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        self.cut(start, self.cursor, Edit::Other);
    }

    /// Ctrl+Backspace: back to where Ctrl+Left goes.
    pub fn erase_word(&mut self) {
        self.cut(self.word_start(), self.cursor, Edit::Other);
    }

    /// Ctrl+Delete: up to where Ctrl+Right goes.
    pub fn delete_word(&mut self) {
        self.cut(self.cursor, self.next_word(), Edit::Other);
    }

    /// Ctrl+U: deletes from the start of the current line to the cursor.
    pub fn kill_to_start(&mut self) {
        self.cut(self.line_start(), self.cursor, Edit::Other);
    }

    /// Ctrl+K: deletes from the cursor to the end of the current line.
    pub fn kill_to_end(&mut self) {
        self.cut(self.cursor, self.line_end(), Edit::Other);
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
        self.history_index = None;
        self.draft.clear();
        self.undo.clear();
        self.redo.clear();
        self.go(0);
    }

    // --- History ---------------------------------------------------------------------------

    /// Submits the input: returns it, stores it in the history and empties the buffer.
    pub fn submit(&mut self) -> String {
        let text = self.buffer.trim().to_owned();
        if !text.is_empty() && self.history.last() != Some(&text) {
            self.history.push(text.clone());
        }
        self.clear();
        text
    }

    /// Recalls the previous input; the text being written is kept for the way back.
    pub fn history_previous(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let index = match self.history_index {
            None => {
                self.draft = self.buffer.clone();
                self.history.len() - 1
            }
            Some(0) => return,
            Some(current) => current - 1,
        };
        self.history_index = Some(index);
        self.show(self.history[index].clone());
    }

    /// Walking the history with the arrows.
    pub fn browsing_history(&self) -> bool {
        self.history_index.is_some()
    }

    /// Goes back down the history, until the text that was being written.
    pub fn history_next(&mut self) {
        let Some(current) = self.history_index else {
            return;
        };
        if current + 1 >= self.history.len() {
            self.history_index = None;
            let draft = std::mem::take(&mut self.draft);
            self.show(draft);
            return;
        }
        self.history_index = Some(current + 1);
        self.show(self.history[current + 1].clone());
    }

    fn show(&mut self, text: String) {
        self.keep(Edit::Other);
        self.buffer = text;
        self.go(self.len());
    }

    // --- Keys ------------------------------------------------------------------------------

    /// An editing key, the same gestures as in a shell and in a text field of the system.
    /// `false` when the key is not one: Enter, Escape, Tab, Up and Down belong to the caller.
    pub fn edit_key(&mut self, key: &KeyEvent) -> bool {
        let ctrl = po_term::input::is_shortcut_ctrl(key.modifiers);
        // Alt alone: with Ctrl it is AltGr, which types characters.
        let alt = key.modifiers.contains(KeyModifiers::ALT) && !key.modifiers.contains(KeyModifiers::CONTROL);
        let by_word = ctrl || alt;
        match key.code {
            KeyCode::Left if by_word => self.move_word_left(),
            KeyCode::Right if by_word => self.move_word_right(),
            KeyCode::Left => self.move_left(),
            KeyCode::Right => self.move_right(),
            KeyCode::Home if ctrl => self.move_to_start(),
            KeyCode::End if ctrl => self.move_to_end(),
            KeyCode::Home => self.move_home(),
            KeyCode::End => self.move_end(),
            KeyCode::Backspace if by_word => self.erase_word(),
            KeyCode::Delete if by_word => self.delete_word(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Char(c) if ctrl => match c.to_ascii_lowercase() {
                'a' => self.move_home(),
                'e' => self.move_end(),
                'u' => self.kill_to_start(),
                'k' => self.kill_to_end(),
                'w' => self.delete_word_back(),
                // How most terminals send Ctrl+Backspace.
                'h' => self.erase_word(),
                'd' => self.delete(),
                'z' if key.modifiers.contains(KeyModifiers::SHIFT) || c == 'Z' => self.redo(),
                'z' => self.undo(),
                _ => return false,
            },
            // How a terminal without named keys sends the moves by word (Alt is an escape before).
            KeyCode::Char('b' | 'B') if alt => self.move_word_left(),
            KeyCode::Char('f' | 'F') if alt => self.move_word_right(),
            KeyCode::Char('d' | 'D') if alt => self.delete_word(),
            KeyCode::Char(c) => self.insert(c),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Input {
        let mut input = Input::default();
        text.chars().for_each(|c| input.insert(c));
        input
    }

    fn press(input: &mut Input, code: KeyCode, modifiers: KeyModifiers) -> bool {
        input.edit_key(&KeyEvent::new(code, modifiers))
    }

    fn lines(text: &str, width: usize) -> Vec<&str> {
        rows(text, width).into_iter().map(|r| slice(text, r.start, r.end)).collect()
    }

    #[test]
    fn input_handles_accented_characters() {
        let mut input = typed("café");
        assert_eq!(input.text(), "café");
        assert_eq!(input.cursor(), 4);
        input.backspace();
        assert_eq!(input.text(), "caf");
    }

    #[test]
    fn insertion_happens_at_the_cursor() {
        let mut input = typed("ac");
        input.move_left();
        input.insert('b');
        assert_eq!(input.text(), "abc");
    }

    #[test]
    fn the_cursor_stays_within_bounds() {
        let mut input = Input::default();
        input.move_left();
        assert_eq!(input.cursor(), 0);
        input.insert('a');
        input.move_right();
        input.move_right();
        assert_eq!(input.cursor(), 1);
    }

    #[test]
    fn words_wrap_whole_and_the_last_column_stays_free_for_the_cursor() {
        assert_eq!(lines("hello world", 7), ["hello ", "world"]);
        // The space that ends a row may take the last column; a word may not.
        assert_eq!(lines("hello world", 6), ["hello ", "world"]);
        assert_eq!(lines("abcdefgh", 5), ["abcd", "efgh"], "a word longer than the row is cut");
        assert_eq!(lines("one\n\ntwo", 10), ["one", "", "two"]);
        assert_eq!(lines("", 10), [""]);
        assert_eq!(lines("日本語", 5), ["日本", "語"]);
        // After a space in the last column, the cursor is on the next row.
        assert_eq!(lines("hello ", 6), ["hello ", ""]);
    }

    /// Whatever the text and the width, the rows hold every character once, in order, and fit.
    #[test]
    fn rows_lose_nothing_and_fit() {
        let text = "un développement  très-long, 日本語 🚀🚀 e\u{301}te\u{301} supercalifragilistique\n\n  fin   de ligne    ";
        for width in 2..40 {
            let laid = rows(text, width);
            let mut seen = String::new();
            for row in &laid {
                assert!(slice(text, row.start, row.end).graphemes(true).map(cells).sum::<usize>() <= width, "width {width}");
                seen.push_str(slice(text, row.start, row.end));
            }
            assert_eq!(seen, text.replace('\n', ""), "width {width}");
            for cursor in 0..=text.chars().count() {
                assert!(laid[row_of(&laid, cursor)].start <= cursor);
            }
        }
    }

    #[test]
    fn ctrl_arrows_go_word_by_word() {
        let mut input = typed("ouvre l'été src/main.rs vite");
        let stops = |input: &mut Input, code| {
            let mut out = Vec::new();
            for _ in 0..20 {
                let before = input.cursor();
                assert!(press(input, code, KeyModifiers::CONTROL));
                if input.cursor() == before {
                    break;
                }
                out.push(input.cursor());
            }
            out
        };
        assert_eq!(stops(&mut input, KeyCode::Left), [24, 21, 20, 16, 15, 12, 6, 0]);
        assert_eq!(stops(&mut input, KeyCode::Right), [6, 12, 15, 16, 20, 21, 24, 28]);
        assert!(press(&mut input, KeyCode::Char('b'), KeyModifiers::ALT));
        assert_eq!((input.cursor(), input.text()), (24, "ouvre l'été src/main.rs vite"), "Alt+B moves, it types nothing");
    }

    #[test]
    fn words_are_deleted_on_either_side() {
        let mut input = typed("un deux src/main.rs");
        press(&mut input, KeyCode::Backspace, KeyModifiers::CONTROL);
        assert_eq!(input.text(), "un deux src/main.");
        press(&mut input, KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(input.text(), "un deux ", "Ctrl+W takes the whole path");
        press(&mut input, KeyCode::Home, KeyModifiers::CONTROL);
        press(&mut input, KeyCode::Delete, KeyModifiers::CONTROL);
        assert_eq!(input.text(), "deux ");
    }

    #[test]
    fn altgr_still_types() {
        let mut input = Input::default();
        assert!(press(&mut input, KeyCode::Char('#'), KeyModifiers::CONTROL | KeyModifiers::ALT));
        assert_eq!(input.text(), "#");
    }

    #[test]
    fn home_and_end_stay_on_the_line_with_ctrl_they_take_the_whole_text() {
        let mut input = typed("one\ntwo\nthree");
        input.move_row(false);
        press(&mut input, KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(input.cursor(), 4);
        press(&mut input, KeyCode::End, KeyModifiers::NONE);
        assert_eq!(input.cursor(), 7);
        press(&mut input, KeyCode::Home, KeyModifiers::CONTROL);
        assert_eq!(input.cursor(), 0);
        press(&mut input, KeyCode::End, KeyModifiers::CONTROL);
        assert_eq!(input.cursor(), 13);
    }

    #[test]
    fn up_and_down_follow_the_rows_and_keep_the_column() {
        let mut input = typed("abcdef\nab\nabcdef");
        input.set_width(40);
        input.move_left();
        assert!(input.move_row(false));
        assert_eq!(input.cursor(), 9, "a shorter row: its end");
        assert!(input.move_row(false));
        assert_eq!(input.cursor(), 5, "the column is found again");
        assert!(!input.move_row(false), "no row above");
        assert!(input.move_row(true));
        assert!(input.move_row(true));
        assert!(!input.move_row(true), "no row below");
        // Wrapped rows count too, and the cursor lands on the row aimed at.
        let mut input = typed("hello world again");
        input.set_width(7);
        assert!(input.move_row(false));
        let laid = rows(input.text(), 7);
        assert_eq!(row_of(&laid, input.cursor()), 1);
    }

    #[test]
    fn ctrl_z_takes_back_word_by_word_and_shift_gives_again() {
        let mut input = typed("un deux");
        input.undo();
        assert_eq!(input.text(), "un ");
        input.undo();
        assert_eq!(input.text(), "");
        input.redo();
        input.redo();
        assert_eq!((input.text(), input.cursor()), ("un deux", 7));
        input.kill_to_start();
        input.undo();
        assert_eq!(input.text(), "un deux");
    }

    #[test]
    fn an_emoji_of_several_code_points_is_one_step() {
        let mut input = typed("a👨‍👩‍👧b");
        input.move_left();
        input.move_left();
        assert_eq!(input.cursor(), 1);
        input.delete();
        assert_eq!(input.text(), "ab");
    }

    #[test]
    fn submitting_stores_in_history_and_empties_the_input() {
        let mut input = typed("salut");
        assert_eq!(input.submit(), "salut");
        assert!(input.is_empty());
        input.history_previous();
        assert_eq!(input.text(), "salut");
    }

    #[test]
    fn the_history_does_not_repeat_the_same_input() {
        let mut input = Input::default();
        for _ in 0..3 {
            input.insert_str("pareil");
            input.submit();
        }
        assert_eq!(input.history.len(), 1);
    }

    #[test]
    fn coming_back_from_the_history_gives_back_the_text_being_written() {
        let mut input = typed("un");
        input.submit();
        input.insert_str("brouillon");
        input.history_previous();
        assert_eq!(input.text(), "un");
        input.history_next();
        assert_eq!(input.text(), "brouillon");
        input.submit();
        input.history_previous();
        input.history_next();
        assert!(input.is_empty());
    }

    #[test]
    fn an_empty_input_does_not_enter_the_history() {
        let mut input = Input::default();
        input.submit();
        input.history_previous();
        assert!(input.is_empty());
    }

    #[test]
    fn a_paste_keeps_its_lines_and_loses_its_controls() {
        let mut input = Input::default();
        input.insert_str("one\r\ntwo\tend\x1b[2J");
        assert_eq!(input.text(), "one\ntwo    end[2J");
        assert_eq!(input.cursor(), input.text().chars().count());
    }

    #[test]
    fn line_editing_shortcuts_act_on_the_current_line() {
        let mut input = Input::default();
        input.insert_str("one two three");
        input.delete_word_back();
        assert_eq!(input.text(), "one two ");
        input.move_home();
        input.kill_to_end();
        assert_eq!(input.text(), "");
        input.insert_str(
            "a
bc",
        );
        input.kill_to_start();
        assert_eq!(
            input.text(),
            "a
",
            "only the current line is erased"
        );
    }
}
