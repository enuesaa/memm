//! 色の定義。端末に出す色は、すべてここで決める。
//!
//! 1つの色には1つの役割だけを持たせる。迷ったら「利用者が今そこを見るべきか」で選ぶ。
//! 端末の「灰色」(色番号7)は白に近く描かれることがあるので、すべて RGB で指定する。

use ratatui::style::{Color, Modifier, Style};

/// 今操作しているところ(カーソルの行、選んだ行、入力中の文字)。カーソルの行だけ太字にする
pub const ACCENT: Color = Color::Rgb(0xE5, 0xC0, 0x7B);
/// 済んだもの(作成の完了)
pub const DONE: Color = Color::Rgb(0x98, 0xC3, 0x79);
/// memm の進行と、開けるもの(手順の見出しの印、URL)
pub const PROGRESS: Color = Color::Rgb(0x61, 0xAF, 0xEF);
/// 読ませる文字(質問、案内、確定した値、選択肢)
pub const TEXT: Color = Color::Rgb(0xF0, 0xF2, 0xF5);
/// 補助の内容(一覧の本文、パス)。TEXT より一段暗い
pub const SUB: Color = Color::Rgb(0xCD, 0xD2, 0xDA);
/// 読めなくても困らないもの(済んだ質問のラベル、時刻、プレースホルダー)
pub const DIM: Color = Color::Rgb(0x7F, 0x84, 0x8E);
/// 警告。ACCENT と見分けられるように橙に寄せる
pub const WARN: Color = Color::Rgb(0xD1, 0x9A, 0x66);
pub const ERROR: Color = Color::Rgb(0xE0, 0x6C, 0x75);

pub fn fg(color: Color) -> Style {
    Style::new().fg(color)
}

pub fn bold(color: Color) -> Style {
    fg(color).add_modifier(Modifier::BOLD)
}
