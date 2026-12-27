//! 1行の文字入力。確認(y/N)もこれで聞く。
//! 幅を超えた入力は折り返さず、カーソルが見えるように横に送る。

use crate::term::{Prompt, label_cell, plain, truncate_width};
use crate::text::{TextBuf, width_of};
use crate::theme::{self, ACCENT, DIM, ERROR, TEXT};
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

type Validator = Box<dyn Fn(&str) -> Result<(), String>>;

pub struct Input {
    label: String,
    placeholder: &'static str,
    validate: Validator,
    buf: TextBuf,
    error: Option<String>,
}

impl Input {
    pub fn new(
        label: &str,
        placeholder: &'static str,
        validate: impl Fn(&str) -> Result<(), String> + 'static,
    ) -> Input {
        Input {
            label: plain(label),
            placeholder,
            validate: Box::new(validate),
            buf: TextBuf::default(),
            error: None,
        }
    }

    pub fn with_value(mut self, value: &str) -> Input {
        self.buf = TextBuf::new(&plain(value));
        self
    }

    fn insert(&mut self, text: &str) {
        self.buf.insert(&plain(text));
        self.error = None;
    }

    /// 表示する質問(値との間の空白を含む)。入力欄に少なくとも幅10を残す。
    fn shown_label(&self, width: u16) -> String {
        label_cell(&truncate_width(
            &self.label,
            (width as usize).saturating_sub(13),
        ))
    }

    /// 入力のうち、見える範囲の文字と、その中でのカーソルの列。
    fn window(&self, width: u16) -> (String, usize) {
        // 字下げ2 + ラベル。末尾のカーソルのために1つ空ける
        let used = 2 + self.shown_label(width).width();
        let avail = (width as usize).saturating_sub(used + 1);
        let mut start = self.buf.pos;
        let mut col = 0;
        while start > 0 && col + width_of(self.buf.chars[start - 1]) <= avail {
            start -= 1;
            col += width_of(self.buf.chars[start]);
        }
        let mut w = 0;
        let shown = self.buf.chars[start..]
            .iter()
            .take_while(|c| {
                w += width_of(**c);
                w <= avail
            })
            .collect();
        (shown, col)
    }
}

impl Prompt for Input {
    type Output = String;

    fn height(&self) -> usize {
        let (input, error) = (1, 1);
        input + error
    }

    fn lines(&self, width: u16, _height: u16) -> Vec<Line<'static>> {
        let value = if self.buf.chars.is_empty() {
            Span::styled(self.placeholder, theme::fg(DIM))
        } else {
            Span::styled(self.window(width).0, theme::fg(ACCENT))
        };
        let mut out = vec![Line::from(vec![
            Span::raw("  "),
            Span::styled(self.shown_label(width), theme::bold(TEXT)),
            value,
        ])];
        if let Some(e) = &self.error {
            let e = truncate_width(e, (width as usize).saturating_sub(2));
            out.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(e, theme::fg(ERROR)),
            ]));
        }
        out
    }

    fn cursor(&self, width: u16) -> Option<(u16, u16)> {
        let x = 2 + self.shown_label(width).width() + self.window(width).1;
        Some(((x as u16).min(width.saturating_sub(1)), 0))
    }

    fn on_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Option<Option<String>> {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        match code {
            KeyCode::Char('c') | KeyCode::Char('d') if ctrl => return Some(None),
            KeyCode::Esc => return Some(None),
            KeyCode::Enter => {
                let text = self.buf.text();
                match (self.validate)(&text) {
                    Ok(()) => return Some(Some(text)),
                    Err(e) => self.error = Some(e),
                }
            }
            KeyCode::Home => self.buf.pos = 0,
            KeyCode::End => self.buf.pos = self.buf.chars.len(),
            KeyCode::Char(c) if !ctrl => self.insert(c.encode_utf8(&mut [0; 4])),
            _ => {
                if self.buf.edit(code) {
                    self.error = None;
                }
            }
        }
        None
    }

    fn on_paste(&mut self, text: &str) {
        self.insert(text.trim_end());
    }
}

/// 確認の答え。空は No。読み取れなければ None。
pub fn parse_yes_no(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Some(true),
        "" | "n" | "no" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> Input {
        Input::new("name", "my-project", |s| {
            if s.contains('!') {
                Err("bad".into())
            } else {
                Ok(())
            }
        })
    }

    fn key(i: &mut Input, code: KeyCode) -> Option<Option<String>> {
        i.on_key(code, KeyModifiers::NONE)
    }

    fn type_str(i: &mut Input, s: &str) {
        for c in s.chars() {
            assert_eq!(key(i, KeyCode::Char(c)), None);
        }
    }

    #[test]
    fn edits_in_the_middle() {
        let mut i = input();
        type_str(&mut i, "あうx");
        key(&mut i, KeyCode::Backspace);
        key(&mut i, KeyCode::Left);
        type_str(&mut i, "い");
        key(&mut i, KeyCode::Home);
        key(&mut i, KeyCode::Delete);
        assert_eq!(key(&mut i, KeyCode::Enter), Some(Some("いう".into())));
    }

    #[test]
    fn keys_at_the_edges_are_safe() {
        let mut i = input();
        for k in [
            KeyCode::Backspace,
            KeyCode::Delete,
            KeyCode::Left,
            KeyCode::Right,
        ] {
            assert_eq!(key(&mut i, k), None);
        }
        assert_eq!(key(&mut i, KeyCode::Enter), Some(Some(String::new())));
    }

    #[test]
    fn combining_marks_are_removed_with_the_base() {
        let mut i = input();
        type_str(&mut i, "かか\u{3099}");
        key(&mut i, KeyCode::Backspace);
        assert_eq!(key(&mut i, KeyCode::Enter), Some(Some("か".into())));
    }

    #[test]
    fn invalid_input_shows_the_reason_until_edited() {
        let mut i = input();
        type_str(&mut i, "a!");
        assert_eq!(key(&mut i, KeyCode::Enter), None);
        assert_eq!(i.lines(40, 2)[1].to_string(), "  bad");
        key(&mut i, KeyCode::Backspace);
        assert_eq!(i.lines(40, 2).len(), 1);
        assert_eq!(key(&mut i, KeyCode::Enter), Some(Some("a".into())));
    }

    #[test]
    fn cancel_keys() {
        assert_eq!(key(&mut input(), KeyCode::Esc), Some(None));
        assert_eq!(
            input().on_key(KeyCode::Char('c'), KeyModifiers::CONTROL),
            Some(None)
        );
        let mut i = input();
        i.on_key(KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert!(i.buf.chars.is_empty());
    }

    #[test]
    fn long_input_scrolls_and_keeps_the_cursor_visible() {
        let mut i = input();
        assert_eq!(i.cursor(30), Some((15, 0)));
        type_str(&mut i, &"あ".repeat(50));
        for _ in 0..=50 {
            for w in [5, 20, 30] {
                assert!(i.cursor(w).unwrap().0 < w);
            }
            assert!(i.lines(30, 2)[0].width() <= 30);
            key(&mut i, KeyCode::Left);
        }
        assert_eq!(i.cursor(30), Some((15, 0)));
    }

    #[test]
    fn paste_goes_to_the_cursor() {
        let mut i = input();
        type_str(&mut i, "ad");
        key(&mut i, KeyCode::Left);
        i.on_paste("b c");
        assert_eq!(key(&mut i, KeyCode::Enter), Some(Some("ab cd".into())));
    }

    #[test]
    fn yes_no() {
        assert_eq!(parse_yes_no("Y"), Some(true));
        assert_eq!(parse_yes_no("yes"), Some(true));
        assert_eq!(parse_yes_no(""), Some(false));
        assert_eq!(parse_yes_no("n"), Some(false));
        assert_eq!(parse_yes_no("maybe"), None);
    }
}
