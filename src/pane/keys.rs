//! 利用者の操作を、エージェントが端末から受け取る形に直す。

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use vt100::{MouseProtocolEncoding, MouseProtocolMode};

/// `kitty` は、修飾キーを区別する入力(kitty keyboard protocol)を求められているか。
/// `app_cursor` は、矢印キーを別の形で求められているか。
pub fn key(key: &KeyEvent, kitty: bool, app_cursor: bool) -> Vec<u8> {
    let mods = key.modifiers;
    let m = modifier_number(mods);
    let csi_u = |code: u32| format!("\x1b[{code};{m}u").into_bytes();
    let letter = |c: char, ss3: bool| match (m, ss3) {
        (1, true) => format!("\x1bO{c}"),
        (1, false) => format!("\x1b[{c}"),
        _ => format!("\x1b[1;{m}{c}"),
    };
    let tilde = |n: u8| match m {
        1 => format!("\x1b[{n}~"),
        _ => format!("\x1b[{n};{m}~"),
    };
    // 制御文字で表すキー。修飾キーは、区別を求められたときだけ伝えられる
    let control = |code: u8| match kitty && m != 1 {
        true => csi_u(code as u32),
        false => with_alt(mods, vec![code]),
    };
    match key.code {
        KeyCode::Char(c) => char_key(c, mods, kitty),
        KeyCode::Enter => control(b'\r'),
        KeyCode::Tab => control(b'\t'),
        KeyCode::Backspace if !kitty && mods.contains(KeyModifiers::CONTROL) => {
            with_alt(mods, vec![0x08])
        }
        KeyCode::Backspace => control(0x7f),
        KeyCode::Esc if kitty && m == 1 => b"\x1b[27u".to_vec(),
        KeyCode::Esc => control(0x1b),
        KeyCode::BackTab => match kitty {
            true => format!("\x1b[9;{}u", modifier_number(mods | KeyModifiers::SHIFT)).into(),
            false => b"\x1b[Z".to_vec(),
        },
        KeyCode::Up => letter('A', app_cursor).into(),
        KeyCode::Down => letter('B', app_cursor).into(),
        KeyCode::Right => letter('C', app_cursor).into(),
        KeyCode::Left => letter('D', app_cursor).into(),
        KeyCode::Home => letter('H', app_cursor).into(),
        KeyCode::End => letter('F', app_cursor).into(),
        KeyCode::Insert => tilde(2).into(),
        KeyCode::Delete => tilde(3).into(),
        KeyCode::PageUp => tilde(5).into(),
        KeyCode::PageDown => tilde(6).into(),
        KeyCode::F(3) if kitty => tilde(13).into(),
        KeyCode::F(n @ 1..=4) => letter((b'P' + n - 1) as char, true).into(),
        KeyCode::F(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][n as usize - 5]).into(),
        _ => vec![],
    }
}

/// 修飾キーを表す番号。なければ 1。
fn modifier_number(mods: KeyModifiers) -> u8 {
    let bits = [
        (KeyModifiers::SHIFT, 1),
        (KeyModifiers::ALT, 2),
        (KeyModifiers::CONTROL, 4),
        (KeyModifiers::SUPER, 8),
    ];
    let on = bits.iter().filter(|(m, _)| mods.contains(*m));
    1 + on.map(|(_, n)| n).sum::<u8>()
}

fn with_alt(mods: KeyModifiers, mut bytes: Vec<u8>) -> Vec<u8> {
    if mods.contains(KeyModifiers::ALT) {
        bytes.insert(0, 0x1b);
    }
    bytes
}

fn char_key(c: char, mods: KeyModifiers, kitty: bool) -> Vec<u8> {
    let special = KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER;
    if !mods.intersects(special) {
        return c.to_string().into_bytes();
    }
    if kitty {
        let mods = match c.is_uppercase() {
            true => mods | KeyModifiers::SHIFT,
            false => mods,
        };
        let base = c.to_lowercase().next().unwrap_or(c) as u32;
        return format!("\x1b[{base};{}u", modifier_number(mods)).into_bytes();
    }
    let bytes = match mods.contains(KeyModifiers::CONTROL) {
        true => control_byte(c).map(|b| vec![b]),
        false => None,
    };
    with_alt(mods, bytes.unwrap_or_else(|| c.to_string().into_bytes()))
}

/// Ctrl と一緒に押したときの制御文字。数字は、crossterm が 0x1c から 0x1f を Ctrl-4 から 7 と読むため。
fn control_byte(c: char) -> Option<u8> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 - b'a' + 1,
        ' ' | '@' | '2' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '/' | '-' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    // 貼り付けの中身で、貼り付けを終わらせたことにされないようにする
    let text = text.replace('\x1b', "");
    match bracketed {
        true => format!("\x1b[200~{text}\x1b[201~").into_bytes(),
        false => text.replace("\r\n", "\r").replace('\n', "\r").into_bytes(),
    }
}

/// マウスの操作。`at` はエージェントの画面の中での (列, 行)。求められていないものは空。
pub fn mouse(
    ev: &MouseEvent,
    at: (u16, u16),
    mode: MouseProtocolMode,
    encoding: MouseProtocolEncoding,
) -> Vec<u8> {
    let button = |b: MouseButton| match b {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    };
    use MouseProtocolMode::*;
    let (wanted, code) = match ev.kind {
        MouseEventKind::Down(b) => (true, button(b)),
        MouseEventKind::Up(b) => (mode != Press, button(b)),
        MouseEventKind::Drag(b) => (matches!(mode, ButtonMotion | AnyMotion), button(b) + 32),
        MouseEventKind::Moved => (mode == AnyMotion, 3 + 32),
        MouseEventKind::ScrollUp => (true, 64),
        MouseEventKind::ScrollDown => (true, 65),
        MouseEventKind::ScrollLeft => (true, 66),
        MouseEventKind::ScrollRight => (true, 67),
    };
    if !wanted || mode == MouseProtocolMode::None {
        return vec![];
    }
    let mods = [
        (KeyModifiers::SHIFT, 4),
        (KeyModifiers::ALT, 8),
        (KeyModifiers::CONTROL, 16),
    ];
    let mods: u8 = mods
        .iter()
        .filter(|(m, _)| ev.modifiers.contains(*m))
        .map(|(_, n)| n)
        .sum();
    let up = matches!(ev.kind, MouseEventKind::Up(_));
    let (x, y) = (at.0 + 1, at.1 + 1);
    if encoding == MouseProtocolEncoding::Sgr {
        let end = if up { 'm' } else { 'M' };
        return format!("\x1b[<{};{x};{y}{end}", code + mods).into_bytes();
    }
    // 古い形式では、離したボタンを区別できない
    let code = if up { 3 } else { code } + mods + 32;
    let mut out = vec![0x1b, b'[', b'M', code];
    for n in [x, y] {
        match (encoding, u8::try_from(n + 32)) {
            (MouseProtocolEncoding::Utf8, _) => {
                let c = char::from_u32(n as u32 + 32).unwrap_or(' ');
                out.extend(c.to_string().bytes());
            }
            (_, Ok(b)) => out.push(b),
            // 表せない位置は伝えない
            (_, Err(_)) => return vec![],
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;
    const SHIFT: KeyModifiers = KeyModifiers::SHIFT;
    const CTRL: KeyModifiers = KeyModifiers::CONTROL;
    const ALT: KeyModifiers = KeyModifiers::ALT;

    fn send(code: KeyCode, mods: KeyModifiers, kitty: bool) -> String {
        String::from_utf8(key(&KeyEvent::new(code, mods), kitty, false)).unwrap()
    }

    #[test]
    fn text_is_sent_as_is() {
        for kitty in [false, true] {
            assert_eq!(send(KeyCode::Char('あ'), NONE, kitty), "あ");
            assert_eq!(send(KeyCode::Char('A'), SHIFT, kitty), "A");
            assert_eq!(send(KeyCode::Enter, NONE, kitty), "\r");
            assert_eq!(send(KeyCode::Backspace, NONE, kitty), "\x7f");
        }
    }

    #[test]
    fn modified_keys_without_the_protocol() {
        assert_eq!(send(KeyCode::Char('c'), CTRL, false), "\x03");
        assert_eq!(send(KeyCode::Char('7'), CTRL, false), "\x1f");
        assert_eq!(send(KeyCode::Char('b'), ALT, false), "\x1bb");
        assert_eq!(send(KeyCode::Enter, ALT, false), "\x1b\r");
        assert_eq!(send(KeyCode::Enter, SHIFT, false), "\r");
        assert_eq!(send(KeyCode::Esc, NONE, false), "\x1b");
        assert_eq!(send(KeyCode::BackTab, SHIFT, false), "\x1b[Z");
    }

    #[test]
    fn modified_keys_with_the_protocol() {
        assert_eq!(send(KeyCode::Char('c'), CTRL, true), "\x1b[99;5u");
        assert_eq!(send(KeyCode::Char('C'), CTRL, true), "\x1b[99;6u");
        assert_eq!(send(KeyCode::Enter, SHIFT, true), "\x1b[13;2u");
        assert_eq!(send(KeyCode::Esc, NONE, true), "\x1b[27u");
        assert_eq!(send(KeyCode::BackTab, SHIFT, true), "\x1b[9;2u");
    }

    #[test]
    fn cursor_and_function_keys() {
        assert_eq!(send(KeyCode::Left, NONE, false), "\x1b[D");
        assert_eq!(send(KeyCode::Left, ALT, false), "\x1b[1;3D");
        assert_eq!(
            key(&KeyEvent::new(KeyCode::Up, NONE), false, true),
            b"\x1bOA"
        );
        assert_eq!(send(KeyCode::PageUp, NONE, false), "\x1b[5~");
        assert_eq!(send(KeyCode::F(1), NONE, false), "\x1bOP");
        assert_eq!(send(KeyCode::F(12), CTRL, false), "\x1b[24;5~");
    }

    #[test]
    fn a_paste_cannot_end_itself() {
        assert_eq!(paste("a\nb", true), b"\x1b[200~a\nb\x1b[201~");
        assert_eq!(paste("a\x1b[201~b", true), b"\x1b[200~a[201~b\x1b[201~");
        assert_eq!(paste("a\nb", false), b"a\rb");
    }

    #[test]
    fn mouse_reports_only_what_is_wanted() {
        let send = |kind, mode, encoding| {
            let ev = MouseEvent {
                kind,
                column: 99,
                row: 99,
                modifiers: NONE,
            };
            mouse(&ev, (4, 2), mode, encoding)
        };
        let down = MouseEventKind::Down(MouseButton::Left);
        let up = MouseEventKind::Up(MouseButton::Left);
        use MouseProtocolEncoding::{Default, Sgr};
        use MouseProtocolMode::*;
        assert_eq!(send(down, PressRelease, Sgr), b"\x1b[<0;5;3M");
        assert_eq!(send(up, PressRelease, Sgr), b"\x1b[<0;5;3m");
        assert_eq!(send(up, PressRelease, Default), b"\x1b[M#%#");
        assert_eq!(send(MouseEventKind::ScrollUp, Press, Sgr), b"\x1b[<64;5;3M");
        assert!(send(MouseEventKind::Moved, ButtonMotion, Sgr).is_empty());
        assert!(send(down, MouseProtocolMode::None, Sgr).is_empty());
    }
}
