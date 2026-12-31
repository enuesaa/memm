//! 端末の低い層。インライン表示の対話を動かすループと、1行の出力、表示幅の計算。

use crate::theme::{self, TEXT};
use nix::sys::termios::{SetArg, Termios, tcgetattr, tcsetattr};
use ratatui::backend::{CrosstermBackend, IntoCrossterm};
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use ratatui::crossterm::style::Stylize;
use ratatui::crossterm::{cursor, execute, terminal};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{Terminal, TerminalOptions, Viewport};
use std::io::{IsTerminal, stderr, stdin, stdout};
use std::sync::Mutex;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// その場の数行に描く対話。描画とキー操作を、端末から切り離して書く(テストできるように)。
pub trait Prompt {
    type Output;
    /// 使う行数の上限
    fn height(&self) -> usize;
    /// `height` は実際に描ける行数。端末が低いと `height()` より小さい。
    fn lines(&self, width: u16, height: u16) -> Vec<Line<'static>>;
    /// 端末のカーソルを置く位置(列, 行)。None なら隠す。
    /// 文字の入力では必ず返す(IME の変換中の文字がここに出る)。
    fn cursor(&self, _width: u16) -> Option<(u16, u16)> {
        None
    }
    /// 決まったら Some(結果)。結果の None はキャンセル。
    fn on_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Option<Option<Self::Output>>;
    fn on_paste(&mut self, text: &str);
}

/// 対話できる端末か。どれか1つでも違うと、crossterm がカーソル位置を待ち続けて固まる。
pub fn require_terminal() -> Result<(), String> {
    if stdin().is_terminal() && stdout().is_terminal() && stderr().is_terminal() {
        Ok(())
    } else {
        Err("This command needs an interactive terminal".to_string())
    }
}

/// 制御文字を空白にする。ファイルの中身で端末の表示を壊されないようにする。
pub fn plain(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// 対話を出す場所。
pub trait Stage {
    fn ask<P: Prompt>(&mut self, prompt: P) -> Option<P::Output>;
}

/// カーソルのある行から、その場に出す。
pub struct Inline;

impl Stage for Inline {
    fn ask<P: Prompt>(&mut self, prompt: P) -> Option<P::Output> {
        run(prompt)
    }
}

/// 全画面の表示を閉じた後に出すもの。(内容, 標準エラーか)。全画面でなければ None
static HELD: Mutex<Option<Vec<(String, bool)>>> = Mutex::new(None);

/// 全画面の間は、出力を溜める。閉じたら出す。
pub fn hold(on: bool) {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    let waiting = std::mem::replace(&mut *held, on.then(Vec::new));
    drop(held);
    for (text, to_stderr) in waiting.into_iter().flatten() {
        say(text, to_stderr);
    }
}

/// 1行以上を出す。
pub fn say(text: String, to_stderr: bool) {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    match &mut *held {
        Some(held) => held.push((text, to_stderr)),
        None if to_stderr => eprintln!("{text}"),
        None => println!("{text}"),
    }
}

/// 対話を最後まで動かす。キャンセルか、端末でない場合は None。
/// 描いた行は消す。結果の1行は呼び出し側が出す。
pub fn run<P: Prompt>(mut prompt: P) -> Option<P::Output> {
    require_terminal().ok()?;
    let raw = RawMode::enable().ok()?;
    let mut term = Terminal::with_options(
        CrosstermBackend::new(stderr()),
        TerminalOptions {
            viewport: Viewport::Inline(prompt.height() as u16),
        },
    )
    .ok()?;

    let mut top = None;
    let result = loop {
        let drawn = term.draw(|f| {
            let area = f.area();
            top = Some(area.as_position());
            f.render_widget(Paragraph::new(prompt.lines(area.width, area.height)), area);
            if let Some((x, y)) = prompt.cursor(area.width) {
                f.set_cursor_position((area.x + x, area.y + y));
            }
        });
        if drawn.is_err() {
            break None;
        }
        let Ok(ev) = event::read() else { break None };
        match ev {
            Event::Paste(text) => prompt.on_paste(&text),
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if let Some(done) = prompt.on_key(k.code, k.modifiers) {
                    break done;
                }
            }
            _ => {}
        }
    };

    let _ = term.clear();
    // 続きの出力を、消した行の頭から始める
    if let Some(at) = top {
        let _ = term.set_cursor_position(at);
    }
    let _ = term.show_cursor();
    drop(raw);
    result
}

/// raw モードの後始末を、途中で抜けても必ず行う。
struct RawMode;

impl RawMode {
    fn enable() -> std::io::Result<RawMode> {
        terminal::enable_raw_mode()?;
        // 複数行を貼り付けたとき、途中の改行で確定させない
        let _ = execute!(stderr(), EnableBracketedPaste);
        Ok(RawMode)
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = execute!(stderr(), DisableBracketedPaste);
        let _ = terminal::disable_raw_mode();
    }
}

/// 標準エラーに出す。端末でなければ色を付けない。
pub fn emit(line: Line) {
    if !stderr().is_terminal() {
        say(plain(&line.to_string()), true);
        return;
    }
    let mut out = String::new();
    for span in &line.spans {
        let mut s = plain(&span.content).stylize();
        if let Some(c) = span.style.fg {
            s = s.with(c.into_crossterm());
        }
        if span.style.add_modifier.contains(Modifier::BOLD) {
            s = s.bold();
        }
        out.push_str(&s.to_string());
    }
    say(out, true);
}

/// エージェントを起動する前の端末の状態。
pub struct Screen {
    mode: Option<Termios>,
    row: Option<u16>,
}

impl Screen {
    /// エージェントが終わり際に出す案内(再開のコマンドなど)の行数の上限
    const NOTICE: u16 = 4;

    pub fn save() -> Screen {
        let mode = tcgetattr(stdin()).ok();
        let row = require_terminal().ok().and_then(|()| {
            // 先に行を空けておく。案内が出ても画面が送られず、消す位置がずれない
            let room = Self::NOTICE + 1;
            eprint!("{}", "\n".repeat(room as usize));
            execute!(stderr(), cursor::MoveUp(room)).ok()?;
            cursor::position().ok().map(|(_, row)| row)
        });
        Screen { mode, row }
    }

    /// 後始末をせずに終わったエージェントの代わりに、画面の切り替えや入力の設定を戻す。
    pub fn reset_modes() {
        let _ = execute!(
            stderr(),
            event::PopKeyboardEnhancementFlags,
            event::DisableBracketedPaste,
            event::DisableFocusChange,
            event::DisableMouseCapture,
            terminal::LeaveAlternateScreen
        );
    }

    /// 端末の設定を戻す。`tidy` なら、エージェントが最後に残した数行の案内を消す。
    pub fn restore(self, tidy: bool) {
        if let Some(mode) = self.mode {
            let _ = tcsetattr(stdin(), SetArg::TCSAFLUSH, &mode);
        }
        show_cursor();
        if !tidy {
            return;
        }
        if let (Some(before), Ok((_, now))) = (self.row, cursor::position())
            && (before..=before + Self::NOTICE).contains(&now)
        {
            let clear = terminal::Clear(terminal::ClearType::FromCursorDown);
            let _ = execute!(stderr(), cursor::MoveTo(0, before), clear);
        }
    }
}

pub fn show_cursor() {
    if stderr().is_terminal() {
        let _ = execute!(stderr(), cursor::Show);
    }
}

/// 表示幅 `max` に収める。超えたら末尾を … にする。
pub fn truncate_width(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw > max.saturating_sub(1) {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

/// ラベルの列の幅。質問、答え、補足の値を、すべて同じ桁から始める。
pub const LABEL_W: usize = 13;

/// ラベルを列の幅に揃える。長いラベルでも、値との間を1つは空ける。
pub fn label_cell(s: &str) -> String {
    pad(s, LABEL_W.max(s.width() + 1))
}

/// 1行目の左にラベルを置き、残りの行を同じ幅だけ字下げする。
pub fn with_label(label: &str, lines: &mut [Line<'static>]) {
    let head = format!("  {}", label_cell(label));
    let blank = " ".repeat(head.width());
    for (i, line) in lines.iter_mut().enumerate() {
        let text = if i == 0 { head.clone() } else { blank.clone() };
        line.spans.insert(0, Span::styled(text, theme::bold(TEXT)));
    }
}

/// `with_label` が使う幅。
pub fn label_indent(label: &str) -> usize {
    2 + label_cell(label).width()
}

/// 端末の (幅, 高さ)。
pub fn size() -> (usize, usize) {
    let (w, h) = terminal::size().unwrap_or((80, 24));
    (w as usize, h as usize)
}

pub fn pad(s: &str, width: usize) -> String {
    format!("{s}{}", " ".repeat(width.saturating_sub(s.width())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_removes_escape_sequences() {
        assert_eq!(plain("a\x1b[2Jb\tc\nd"), "a [2Jb c d");
    }

    #[test]
    fn truncate_by_display_width() {
        assert_eq!(truncate_width("abc", 20), "abc");
        assert_eq!(
            truncate_width("あいうえおかきくけこ", 20),
            "あいうえおかきくけこ"
        );
        let t = truncate_width("あいうえおかきくけこさ", 20);
        assert!(t.width() <= 20);
        assert!(t.ends_with('…'));
    }
}
