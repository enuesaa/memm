//! エージェントの画面を描く。端末への問い合わせには、memm が代わりに答える。

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use vt100::{Callbacks, Screen};

/// エージェントから見た端末。画面の中身以外の状態を持つ。
#[derive(Default)]
pub struct Host {
    /// エージェントへの返事
    pub reply: Vec<u8>,
    /// 外側の端末に、そのまま渡すもの
    pub forward: Vec<u8>,
    /// 画面をまとめて書き換えている途中
    pub sync: bool,
    /// フォーカスの変化を知りたがっている
    pub focus: bool,
    /// 拡張キー入力(kitty keyboard protocol)の設定。最後のものが有効
    kitty: Vec<u16>,
}

impl Host {
    /// 修飾キーを区別する入力を求めているか。
    pub fn kitty(&self) -> bool {
        self.kitty.last().is_some_and(|flags| flags & 1 != 0)
    }

    fn pass(&mut self, params: &[&[u8]]) {
        self.forward.extend(b"\x1b]");
        self.forward.extend(params.join(&b';'));
        self.forward.push(0x07);
    }
}

impl Callbacks for Host {
    fn audible_bell(&mut self, _: &mut Screen) {
        self.forward.push(0x07);
    }

    fn set_window_title(&mut self, _: &mut Screen, title: &[u8]) {
        self.pass(&[b"2", title]);
    }

    fn copy_to_clipboard(&mut self, _: &mut Screen, kind: &[u8], data: &[u8]) {
        self.pass(&[b"52", kind, data]);
    }

    fn unhandled_osc(&mut self, _: &mut Screen, params: &[&[u8]]) {
        // 通知と進み具合
        if matches!(params.first(), Some(&(b"9" | b"99" | b"777"))) {
            self.pass(params);
        }
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut Screen,
        i1: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let param = |i: usize| params.get(i).and_then(|p| p.first()).copied().unwrap_or(0);
        let (row, col) = screen.cursor_position();
        let (row, col) = (row + 1, col + 1);
        match (i1, c) {
            (Some(b'?'), 'h' | 'l') => {
                for mode in params.iter().filter_map(|p| p.first()) {
                    match mode {
                        1004 => self.focus = c == 'h',
                        2026 => self.sync = c == 'h',
                        _ => {}
                    }
                }
            }
            (Some(b'?'), 'u') => {
                let flags = self.kitty() as u8;
                self.reply.extend(format!("\x1b[?{flags}u").bytes());
            }
            (Some(b'>'), 'u') => {
                // 積むだけのエージェントでも、増え続けないようにする
                if self.kitty.len() >= 32 {
                    self.kitty.remove(0);
                }
                self.kitty.push(param(0));
            }
            (Some(b'<'), 'u') => {
                let left = self.kitty.len().saturating_sub(param(0).max(1) as usize);
                self.kitty.truncate(left);
            }
            (Some(b'='), 'u') => {
                let now = self.kitty.pop().unwrap_or(0);
                self.kitty.push(match param(1) {
                    2 => now | param(0),
                    3 => now & !param(0),
                    _ => param(0),
                });
            }
            (None, 'c') => self.reply.extend(b"\x1b[?62;22c"),
            (None, 'n') if param(0) == 5 => self.reply.extend(b"\x1b[0n"),
            (None, 'n') if param(0) == 6 => {
                self.reply.extend(format!("\x1b[{row};{col}R").bytes());
            }
            (Some(b'?'), 'n') if param(0) == 6 => {
                self.reply.extend(format!("\x1b[?{row};{col}R").bytes());
            }
            _ => {}
        }
    }
}

/// 端末のカーソルを置く位置。過去の出力を見ている間は None。
pub fn caret(screen: &Screen, area: Rect) -> Option<Position> {
    let (row, col) = screen.cursor_position();
    // 右端まで書いた直後は、列が幅と同じになる
    let col = col.min(area.width.saturating_sub(1));
    let inside = row < area.height && area.width > 0 && screen.scrollback() == 0;
    inside.then(|| Position::new(area.x + col, area.y + row))
}

pub fn render(screen: &Screen, area: Rect, buf: &mut Buffer) {
    let area = area.intersection(buf.area);
    for row in 0..area.height {
        for col in 0..area.width {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            let out = &mut buf[(area.x + col, area.y + row)];
            out.reset();
            out.set_style(style(cell));
            // 右端で半分だけになる全角文字は描かない
            let cut = cell.is_wide() && col + 1 >= area.width;
            if cell.has_contents() && !cut {
                // 幅が変わる異体字の指定を残すと、隣の桁とずれる
                match cell.is_wide() {
                    true => out.set_symbol(cell.contents()),
                    false => out.set_symbol(cell.contents().trim_end_matches('\u{fe0f}')),
                };
            }
        }
    }
}

fn style(cell: &vt100::Cell) -> Style {
    let mut style = Style::new()
        .fg(color(cell.fgcolor()))
        .bg(color(cell.bgcolor()));
    for (on, modifier) in [
        (cell.bold(), Modifier::BOLD),
        (cell.dim(), Modifier::DIM),
        (cell.italic(), Modifier::ITALIC),
        (cell.underline(), Modifier::UNDERLINED),
        (cell.inverse(), Modifier::REVERSED),
    ] {
        if on {
            style = style.add_modifier(modifier);
        }
    }
    style
}

/// エージェントが選んだ色を、そのまま出す。
fn color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser(bytes: &str) -> vt100::Parser<Host> {
        let mut parser = vt100::Parser::new_with_callbacks(3, 10, 0, Host::default());
        parser.process(bytes.as_bytes());
        parser
    }

    #[test]
    fn wide_characters_keep_their_columns() {
        let parser = parser("日本a\x1b[31mb");
        let mut buf = Buffer::empty(Rect::new(0, 0, 14, 3));
        let area = Rect::new(4, 0, 10, 3);
        render(parser.screen(), area, &mut buf);
        assert_eq!(buf[(4, 0)].symbol(), "日");
        assert_eq!(buf[(6, 0)].symbol(), "本");
        assert_eq!(buf[(8, 0)].symbol(), "a");
        assert_eq!(buf[(9, 0)].fg, Color::Indexed(1));
        assert_eq!(caret(parser.screen(), area), Some(Position::new(10, 0)));
    }

    #[test]
    fn a_wide_character_never_leaves_the_pane() {
        let parser = parser("abcd日");
        let mut buf = Buffer::empty(Rect::new(0, 0, 8, 1));
        render(parser.screen(), Rect::new(0, 0, 5, 1), &mut buf);
        assert_eq!(buf[(4, 0)].symbol(), " ");
    }

    #[test]
    fn keyboard_modes_are_stacked() {
        let mut p = parser("\x1b[?u\x1b[>5u\x1b[?u");
        assert_eq!(p.callbacks().reply, b"\x1b[?0u\x1b[?1u");
        assert!(p.callbacks().kitty());
        p.process(b"\x1b[<u");
        assert!(!p.callbacks().kitty());
        p.process(b"\x1b[<9u\x1b[=1u");
        assert!(p.callbacks().kitty());
    }

    #[test]
    fn modes_and_reports() {
        let mut p = parser("ab\x1b[6n\x1b[?1004;2026h");
        assert_eq!(p.callbacks().reply, b"\x1b[1;3R");
        assert!(p.callbacks().focus && p.callbacks().sync);
        p.process(b"\x1b[?2026l");
        assert!(!p.callbacks().sync);
    }

    #[test]
    fn copies_and_notices_go_to_the_real_terminal() {
        let p = parser("\x1b]52;c;YQ==\x07\x1b]9;done\x1b\\\x1b]8;;http://x\x07");
        assert_eq!(p.callbacks().forward, b"\x1b]52;c;YQ==\x07\x1b]9;done\x07");
    }
}
