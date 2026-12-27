//! 複数行の文字入力。長い行は幅に合わせて折り返す。

use crate::term::{self, Prompt, truncate_width};
use crate::text::{TextBuf, width_of};
use crate::theme::{self, DIM, ERROR, TEXT, WARN};
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use ratatui::text::{Line, Span};
use std::cell::Cell;
use std::ops::Range;

const MAX_ROWS: usize = 12;

#[derive(PartialEq)]
enum Status {
    Editing,
    /// 書きかけで Esc を押した。もう一度押すと捨てる
    Leaving,
    Empty,
}

pub struct Editor {
    label: &'static str,
    placeholder: &'static str,
    initial: String,
    buf: TextBuf,
    rows: usize,
    status: Status,
    /// 上下に動くときに保つ列
    goal: Option<usize>,
    /// 最後に描いたときの幅と、表示を始める行
    width: Cell<usize>,
    offset: Cell<usize>,
}

/// 改行だけを残して、制御文字を除く。
fn clean(text: &str) -> String {
    let text = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "  ");
    let shown = |c: &char| *c == '\n' || !c.is_control();
    text.chars().filter(shown).collect()
}

impl Editor {
    pub fn new(label: &'static str, placeholder: &'static str, initial: &str) -> Editor {
        let (_, rows) = term::size();
        let initial = clean(initial);
        Editor {
            label,
            placeholder,
            buf: TextBuf::new(&initial),
            initial,
            rows: MAX_ROWS.min(rows.saturating_sub(4)).max(1),
            status: Status::Editing,
            goal: None,
            width: Cell::new(60),
            offset: Cell::new(0),
        }
    }

    /// 折り返した後の各行の範囲(改行は含まない)。
    fn wrap(&self) -> Vec<Range<usize>> {
        let mut rows = Vec::new();
        let (mut start, mut w) = (0, 0);
        for (i, &c) in self.buf.chars.iter().enumerate() {
            if c == '\n' {
                rows.push(start..i);
                (start, w) = (i + 1, 0);
                continue;
            }
            if w + width_of(c) > self.width.get() && i > start {
                rows.push(start..i);
                (start, w) = (i, 0);
            }
            w += width_of(c);
        }
        rows.push(start..self.buf.chars.len());
        rows
    }

    fn columns(&self, range: Range<usize>) -> usize {
        self.buf.chars[range].iter().map(|c| width_of(*c)).sum()
    }

    /// カーソルの (行, 列)。
    fn cursor_at(&self, rows: &[Range<usize>]) -> (usize, usize) {
        let row = rows
            .iter()
            .rposition(|r| r.start <= self.buf.pos)
            .unwrap_or(0);
        (row, self.columns(rows[row].start..self.buf.pos))
    }

    fn move_rows(&mut self, down: bool) {
        let rows = self.wrap();
        let (row, col) = self.cursor_at(&rows);
        let goal = self.goal.unwrap_or(col);
        self.goal = Some(goal);
        let target = if down { row + 1 } else { row.wrapping_sub(1) };
        let Some(r) = rows.get(target) else {
            self.buf.pos = if down { self.buf.chars.len() } else { 0 };
            return;
        };
        let mut pos = r.start;
        while pos < row_end(&rows, target) && self.columns(r.start..pos + 1) <= goal {
            pos += 1;
        }
        self.buf.pos = pos;
    }

    fn hint(&self) -> Span<'static> {
        match self.status {
            Status::Editing => Span::styled("ctrl-s save · esc cancel", theme::fg(DIM)),
            Status::Leaving => {
                Span::styled("discard? esc again · any key to go back", theme::fg(WARN))
            }
            Status::Empty => {
                Span::styled("empty. write something or esc to cancel", theme::fg(ERROR))
            }
        }
    }
}

/// その行の中でカーソルを置ける最後の位置。折り返した行の末尾は、次の行の先頭と同じ位置になる。
fn row_end(rows: &[Range<usize>], i: usize) -> usize {
    match rows.get(i + 1) {
        Some(next) if next.start == rows[i].end => rows[i].end - 1,
        _ => rows[i].end,
    }
}

impl Prompt for Editor {
    type Output = String;

    fn height(&self) -> usize {
        let hint = 1;
        self.rows + hint
    }

    fn lines(&self, width: u16, height: u16) -> Vec<Line<'static>> {
        let indent = term::label_indent(self.label);
        // 行末にカーソルを置く幅を1つ空ける
        self.width
            .set((width as usize).saturating_sub(indent + 1).max(2));
        let page = self.rows.min((height as usize).saturating_sub(1)).max(1);
        let rows = self.wrap();
        let (row, _) = self.cursor_at(&rows);
        self.offset
            .set(self.offset.get().clamp((row + 1).saturating_sub(page), row));

        let mut out: Vec<Line> = if self.buf.chars.is_empty() {
            let shown = truncate_width(self.placeholder, self.width.get());
            vec![Line::styled(shown, theme::fg(DIM))]
        } else {
            rows.iter()
                .skip(self.offset.get())
                .take(page)
                .map(|r| {
                    Line::styled(
                        self.buf.chars[r.clone()].iter().collect::<String>(),
                        theme::fg(TEXT),
                    )
                })
                .collect()
        };
        out.push(Line::from(self.hint()));
        term::with_label(self.label, &mut out);
        out
    }

    fn cursor(&self, width: u16) -> Option<(u16, u16)> {
        let (row, col) = self.cursor_at(&self.wrap());
        let x = (term::label_indent(self.label) + col) as u16;
        Some((
            x.min(width.saturating_sub(1)),
            (row - self.offset.get()) as u16,
        ))
    }

    fn on_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Option<Option<String>> {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        if code == KeyCode::Esc || (ctrl && code == KeyCode::Char('c')) {
            if self.status == Status::Leaving || self.buf.text() == self.initial {
                return Some(None);
            }
            self.status = Status::Leaving;
            return None;
        }
        self.status = Status::Editing;
        if ctrl && code == KeyCode::Char('s') {
            let text = self.buf.text();
            if text.trim().is_empty() {
                self.status = Status::Empty;
                return None;
            }
            return Some(Some(text.trim_end().to_string()));
        }
        if matches!(code, KeyCode::Up | KeyCode::Down) {
            self.move_rows(code == KeyCode::Down);
            return None;
        }
        self.goal = None;
        match code {
            KeyCode::Enter => self.buf.insert("\n"),
            KeyCode::Tab => self.buf.insert("  "),
            KeyCode::Home | KeyCode::End => {
                let rows = self.wrap();
                let (row, _) = self.cursor_at(&rows);
                self.buf.pos = if code == KeyCode::Home {
                    rows[row].start
                } else {
                    row_end(&rows, row)
                };
            }
            KeyCode::Char(c) if !ctrl => self.buf.insert(c.encode_utf8(&mut [0; 4])),
            _ => {
                self.buf.edit(code);
            }
        }
        None
    }

    fn on_paste(&mut self, text: &str) {
        self.buf.insert(&clean(text));
        self.status = Status::Editing;
        self.goal = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDENT: u16 = 15;

    fn editor(initial: &str) -> Editor {
        let mut e = Editor::new("prompt", "hint", initial);
        e.rows = 3;
        e
    }

    fn key(e: &mut Editor, code: KeyCode) -> Option<Option<String>> {
        e.on_key(code, KeyModifiers::NONE)
    }

    fn ctrl(e: &mut Editor, c: char) -> Option<Option<String>> {
        e.on_key(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    /// 本文の幅 `w` で描き、(各行の本文, カーソル) を返す。
    fn draw(e: &Editor, w: u16) -> (Vec<String>, (u16, u16)) {
        let width = INDENT + w + 1;
        let lines = e.lines(width, 4);
        assert!(lines.len() <= 4);
        let body = &lines[..lines.len() - 1];
        assert!(body.iter().all(|l| l.width() <= width as usize));
        let (x, y) = e.cursor(width).unwrap();
        (
            body.iter()
                .map(|l| l.spans[1..].iter().map(|s| s.content.as_ref()).collect())
                .collect(),
            (x - INDENT, y),
        )
    }

    #[test]
    fn enter_adds_a_line_and_ctrl_s_saves() {
        let mut e = editor("");
        key(&mut e, KeyCode::Char('a'));
        key(&mut e, KeyCode::Enter);
        key(&mut e, KeyCode::Char('b'));
        key(&mut e, KeyCode::Enter);
        assert_eq!(
            draw(&e, 10),
            (vec!["a".into(), "b".into(), "".into()], (0, 2))
        );
        assert_eq!(ctrl(&mut e, 's'), Some(Some("a\nb".into())));
    }

    #[test]
    fn long_lines_wrap_by_display_width() {
        let mut e = editor("あいうえお");
        assert_eq!(draw(&e, 7), (vec!["あいう".into(), "えお".into()], (4, 1)));
        key(&mut e, KeyCode::Up);
        assert_eq!(draw(&e, 7).1, (4, 0));
        key(&mut e, KeyCode::End);
        assert_eq!(draw(&e, 7).1, (4, 0));
        key(&mut e, KeyCode::Right);
        assert_eq!(draw(&e, 7).1, (0, 1));
    }

    #[test]
    fn vertical_moves_keep_the_column() {
        let mut e = editor("abcdef\nx\nabcdef");
        draw(&e, 20);
        for want in [(1, 1), (6, 0), (0, 0)] {
            key(&mut e, KeyCode::Up);
            assert_eq!(draw(&e, 20).1, want);
        }
        for want in [(1, 1), (6, 2), (6, 2)] {
            key(&mut e, KeyCode::Down);
            assert_eq!(draw(&e, 20).1, want);
        }
    }

    #[test]
    fn scrolls_to_the_cursor() {
        let mut e = editor("1\n2\n3\n4\n5");
        assert_eq!(
            draw(&e, 10),
            (vec!["3".into(), "4".into(), "5".into()], (1, 2))
        );
        for _ in 0..4 {
            key(&mut e, KeyCode::Up);
        }
        assert_eq!(
            draw(&e, 10),
            (vec!["1".into(), "2".into(), "3".into()], (1, 0))
        );
    }

    #[test]
    fn leaving_with_changes_needs_a_second_esc() {
        assert_eq!(key(&mut editor("a"), KeyCode::Esc), Some(None));
        let mut e = editor("a");
        key(&mut e, KeyCode::Char('b'));
        assert_eq!(key(&mut e, KeyCode::Esc), None);
        key(&mut e, KeyCode::Left);
        assert_eq!(key(&mut e, KeyCode::Esc), None);
        assert_eq!(ctrl(&mut e, 'c'), Some(None));
    }

    #[test]
    fn empty_is_not_saved() {
        let mut e = editor("");
        key(&mut e, KeyCode::Enter);
        assert_eq!(ctrl(&mut e, 's'), None);
        assert!(e.status == Status::Empty);
    }

    #[test]
    fn paste_keeps_line_breaks() {
        let mut e = editor("");
        e.on_paste("a\r\nb\rc\td\x1b");
        assert_eq!(e.buf.text(), "a\nb\nc  d");
        e.on_paste("\ne\n");
        assert_eq!(e.buf.text(), "a\nb\nc  d\ne\n");
    }

    #[test]
    fn narrow_terminal_does_not_panic() {
        let mut e = editor("あい\nabc");
        for w in [0, 1, 5, 16, 18] {
            e.lines(w, 1);
            e.cursor(w);
            key(&mut e, KeyCode::Up);
        }
    }
}
