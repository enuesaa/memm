//! 編集中の文字列とカーソル。1行の入力と複数行の入力で共有する。

use ratatui::crossterm::event::KeyCode;
use unicode_width::UnicodeWidthChar;

pub fn width_of(c: char) -> usize {
    c.width().unwrap_or(0)
}

#[derive(Default)]
pub struct TextBuf {
    pub chars: Vec<char>,
    /// chars の中のカーソルの位置
    pub pos: usize,
}

impl TextBuf {
    /// カーソルは末尾に置く。
    pub fn new(text: &str) -> TextBuf {
        let chars: Vec<char> = text.chars().collect();
        TextBuf {
            pos: chars.len(),
            chars,
        }
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn insert(&mut self, text: &str) {
        let at = self.pos;
        self.chars.splice(at..at, text.chars());
        self.pos += text.chars().count();
    }

    /// 前の文字に付く、幅のない文字(結合文字)か。
    fn joins_previous(&self, i: usize) -> bool {
        self.chars[i] != '\n' && width_of(self.chars[i]) == 0
    }

    fn prev(&self) -> usize {
        let mut p = self.pos.saturating_sub(1);
        while p > 0 && self.joins_previous(p) {
            p -= 1;
        }
        p
    }

    fn next(&self) -> usize {
        let mut p = (self.pos + 1).min(self.chars.len());
        while p < self.chars.len() && self.joins_previous(p) {
            p += 1;
        }
        p
    }

    /// 左右の移動と削除。文字列が変わったら true。
    pub fn edit(&mut self, code: KeyCode) -> bool {
        let before = self.chars.len();
        match code {
            KeyCode::Left => self.pos = self.prev(),
            KeyCode::Right => self.pos = self.next(),
            KeyCode::Backspace => {
                let p = self.prev();
                self.chars.drain(p..self.pos);
                self.pos = p;
            }
            KeyCode::Delete => {
                self.chars.drain(self.pos..self.next());
            }
            _ => {}
        }
        self.chars.len() != before
    }
}
