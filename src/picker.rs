//! プロジェクトの一覧。ratatui のインライン表示で、全画面にせず、その場の数行に描く。
//!
//! - 見出しはない。一覧だけを出す
//! - `+ create new` の上は空行。選べない(矢印キーで飛ばす)
//! - 文字を打つと絞り込む。入力欄は、入力しているときだけ出す
//! - ↑↓ / Ctrl-P Ctrl-N で移動、Enter で決定、Esc で絞り込みを消す(空ならキャンセル)

use crate::ui::{pad, truncate_width};
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{Terminal, TerminalOptions, Viewport};
use unicode_width::UnicodeWidthStr;

const GAP: &str = "   ";
const TIME_W: usize = 10;
const MAX_PAGE: usize = 10;
/// 強調色。黄色寄りのオレンジ(#E5C07B)。暗い背景で読みやすい
const ACCENT: Color = Color::Rgb(0xE5, 0xC0, 0x7B);
/// 選んでいない名前やパス。明るめの灰色。太字にしない(強調は選択中の行だけ)
const TEXT: Color = Color::Rgb(0xD7, 0xDA, 0xE0);
/// 本文。TEXT より一段暗い
const SUB: Color = Color::Rgb(0xAB, 0xB2, 0xBF);
/// ラベル、時刻、状態の行。さらに暗い灰色。端末の「灰色」(色番号7)は白に近く描かれることがあるので、RGB で指定する
const DIM: Color = Color::Rgb(0x7F, 0x84, 0x8E);

pub struct Item {
    pub name: String,
    pub time: String,
    pub body: String,
}

#[derive(Debug, PartialEq)]
pub enum Picked {
    Item(usize),
    Create,
    /// 複数選択の結果(項目の位置、昇順)
    Many(Vec<usize>),
}

fn page_for(items: &[Item]) -> usize {
    let (_, rows) = terminal::size().unwrap_or((80, 24));
    items
        .len()
        .min(MAX_PAGE)
        .min((rows as usize).saturating_sub(5))
        .max(1)
}

/// 1つ選ばせる。キャンセルか、端末でない場合は None。
pub fn pick(items: &[Item], with_create: bool) -> Option<Picked> {
    run(State::new(items, with_create, page_for(items)))
}

/// 複数選ばせる。Space で選択を切り替え、Enter で確定。← → は使わない(全選択・全解除はしない)。
/// `enter_takes_cursor` なら、何も選ばずに Enter を押したときにカーソルの1つを選んだことにする。
/// false なら、何も選ばない(空)で確定する。
pub fn pick_many(items: &[Item], title: Option<&str>, enter_takes_cursor: bool) -> Option<Vec<usize>> {
    let mut st = State::new(items, false, page_for(items));
    st.multi = true;
    st.title = title.map(String::from);
    st.enter_takes_cursor = enter_takes_cursor;
    match run(st)? {
        Picked::Many(v) => Some(v),
        _ => None,
    }
}

fn run(mut st: State) -> Option<Picked> {
    let raw = RawMode::enable().ok()?;
    let backend = CrosstermBackend::new(std::io::stderr());
    let mut term = Terminal::with_options(
        backend,
        TerminalOptions { viewport: Viewport::Inline(st.height() as u16) },
    )
    .ok()?;
    let _ = term.hide_cursor();

    let result = loop {
        let drawn = term.draw(|f| {
            let area = f.area();
            f.render_widget(Paragraph::new(st.lines(area.width)), area);
        });
        if drawn.is_err() {
            break None;
        }
        let Ok(ev) = event::read() else { break None };
        if let Event::Key(k) = ev {
            if k.kind != KeyEventKind::Press {
                continue;
            }
            if let Some(done) = st.on_key(k.code, k.modifiers) {
                break done;
            }
        }
    };

    // 描いた行を消して、カーソルをその先頭に戻す。結果の1行は呼び出し側が出す
    let _ = term.clear();
    let _ = term.show_cursor();
    drop(raw);
    result
}

/// raw モードの後始末を、途中で抜けても必ず行う。
struct RawMode;

impl RawMode {
    fn enable() -> std::io::Result<RawMode> {
        terminal::enable_raw_mode()?;
        Ok(RawMode)
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

/// 一覧の状態。描画とキー操作を、端末から切り離して扱う(テストできるように)。
struct State<'a> {
    items: &'a [Item],
    with_create: bool,
    page: usize,
    query: String,
    /// 選べる行(絞り込んだ項目 + create new)の中の位置
    cursor: usize,
    /// 項目の表示を始める位置(スクロール)
    offset: usize,
    /// 複数選択か
    multi: bool,
    /// 複数選択で選んだ項目の位置
    checked: std::collections::BTreeSet<usize>,
    /// 複数選択で、何も選ばずに Enter を押したらカーソルの1つを選ぶか(false なら空で確定)
    enter_takes_cursor: bool,
    /// 一覧の上に出す見出し
    title: Option<String>,
}

impl<'a> State<'a> {
    fn new(items: &'a [Item], with_create: bool, page: usize) -> State<'a> {
        State {
            items,
            with_create,
            page,
            query: String::new(),
            cursor: 0,
            offset: 0,
            multi: false,
            checked: Default::default(),
            enter_takes_cursor: true,
            title: None,
        }
    }

    /// 見出し(任意)+ 項目の行 + 状態の行(create new の上の空行を兼ねる)+ create new + 入力欄
    fn height(&self) -> usize {
        usize::from(self.title.is_some()) + self.page + 1 + usize::from(self.with_create) + 1
    }

    fn filtered(&self) -> Vec<usize> {
        let q = self.query.to_lowercase();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, it)| {
                q.is_empty() || it.name.to_lowercase().contains(&q) || it.body.to_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn selectable(&self, n_filtered: usize) -> usize {
        n_filtered + usize::from(self.with_create)
    }

    fn current(&self) -> Option<Picked> {
        let f = self.filtered();
        if self.cursor < f.len() {
            Some(Picked::Item(f[self.cursor]))
        } else if self.with_create && self.cursor == f.len() {
            Some(Picked::Create)
        } else {
            None
        }
    }

    fn move_by(&mut self, delta: isize) {
        let n_filtered = self.filtered().len();
        let n = self.selectable(n_filtered);
        if n == 0 {
            return;
        }
        self.cursor = (self.cursor as isize + delta).clamp(0, n as isize - 1) as usize;
        if self.cursor < n_filtered {
            if self.cursor < self.offset {
                self.offset = self.cursor;
            }
            if self.cursor >= self.offset + self.page {
                self.offset = self.cursor + 1 - self.page;
            }
        }
    }

    fn reset(&mut self) {
        self.cursor = 0;
        self.offset = 0;
    }

    /// 決まったら Some(結果)。結果の None はキャンセル。
    fn on_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Option<Option<Picked>> {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        match code {
            KeyCode::Char('c') | KeyCode::Char('d') if ctrl => return Some(None),
            KeyCode::Char('p') if ctrl => self.move_by(-1),
            KeyCode::Char('n') if ctrl => self.move_by(1),
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down | KeyCode::Tab => self.move_by(1),
            KeyCode::Char(' ') if self.multi => {
                if let Some(Picked::Item(i)) = self.current() {
                    if !self.checked.remove(&i) {
                        self.checked.insert(i);
                    }
                }
            }
            KeyCode::Enter if self.multi => {
                if !self.checked.is_empty() || !self.enter_takes_cursor {
                    return Some(Some(Picked::Many(self.checked.iter().copied().collect())));
                }
                if let Some(Picked::Item(i)) = self.current() {
                    return Some(Some(Picked::Many(vec![i])));
                }
            }
            KeyCode::Enter => {
                if let Some(p) = self.current() {
                    return Some(Some(p));
                }
            }
            KeyCode::Esc => {
                if self.query.is_empty() {
                    return Some(None);
                }
                self.query.clear();
                self.reset();
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.reset();
            }
            KeyCode::Char(c) if !ctrl => {
                self.query.push(c);
                self.reset();
            }
            _ => {}
        }
        None
    }

    fn lines(&self, width: u16) -> Vec<Line<'static>> {
        let f = self.filtered();
        let name_w = self.items.iter().map(|i| i.name.width()).max().unwrap_or(0);
        // 時刻や本文がない一覧(lookupDirs など)では、その列を出さない
        let show_time = self.items.iter().any(|i| !i.time.is_empty());
        let show_body = self.items.iter().any(|i| !i.body.is_empty());
        let mark_w = if self.multi { 2 } else { 0 };
        let width = width as usize;
        // 折り返すと表示が崩れるので、どの列も必ず幅に収める
        let name_max = width.saturating_sub(2 + mark_w + 1);
        let body_w = width.saturating_sub(2 + mark_w + name_w + GAP.len() * 2 + TIME_W + 1);
        let dim = Style::new().fg(DIM);
        let accent = Style::new().fg(ACCENT).add_modifier(Modifier::BOLD);

        let mut out: Vec<Line<'static>> = Vec::new();
        if let Some(title) = &self.title {
            out.push(Line::from(vec![
                Span::styled("◆ ", Style::new().fg(ACCENT)),
                Span::styled(title.clone(), dim),
            ]));
        }
        for (pos, &i) in f.iter().enumerate().skip(self.offset).take(self.page) {
            let it = &self.items[i];
            let sel = pos == self.cursor;
            let mark = match (self.multi, self.checked.contains(&i)) {
                (false, _) => Span::raw(""),
                (true, true) => Span::styled("◉ ", Style::new().fg(ACCENT)),
                (true, false) => Span::styled("◯ ", dim),
            };
            let name = if show_time || show_body {
                pad(&it.name, name_w)
            } else {
                truncate_width(&it.name, name_max)
            };
            let mut spans = vec![
                if sel { Span::styled("❯ ", accent) } else { Span::raw("  ") },
                mark,
                Span::styled(name, if sel { accent } else { Style::new().fg(TEXT) }),
            ];
            if show_time {
                spans.push(Span::raw(GAP));
                spans.push(Span::styled(
                    pad(&it.time, TIME_W),
                    if sel { Style::new().fg(ACCENT) } else { dim },
                ));
            }
            if show_body {
                spans.push(Span::raw(GAP));
                spans.push(Span::styled(
                    truncate_width(it.body.trim(), body_w),
                    if sel { Style::new().fg(ACCENT) } else { Style::new().fg(SUB) },
                ));
            }
            out.push(Line::from(spans));
        }

        // 状態の行。create new の上の空行を兼ねる
        let hidden = f.len().saturating_sub(self.offset + self.page);
        let mut parts: Vec<String> = Vec::new();
        if f.is_empty() && !self.query.is_empty() {
            parts.push("no match".to_string());
        } else if hidden > 0 {
            parts.push(format!("↓ {hidden} more"));
        }
        if self.multi && !self.checked.is_empty() {
            parts.push(format!("{} selected", self.checked.len()));
        }
        let status = if parts.is_empty() { String::new() } else { format!("  {}", parts.join(" · ")) };
        out.push(Line::styled(status, dim));

        if self.with_create {
            let sel = self.cursor == f.len();
            out.push(Line::from(vec![
                if sel { Span::styled("❯ ", accent) } else { Span::raw("  ") },
                Span::styled("+ create new", if sel { accent } else { Style::new().fg(ACCENT) }),
            ]));
        }

        if !self.query.is_empty() {
            out.push(Line::from(vec![
                Span::styled("  / ", dim),
                Span::styled(self.query.clone(), Style::new().fg(ACCENT)),
                Span::styled("▏", dim),
            ]));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_select_toggles_and_returns_sorted() {
        let it = items();
        let mut st = State::new(&it, false, 10);
        st.multi = true;
        key(&mut st, KeyCode::Down);
        key(&mut st, KeyCode::Down);
        key(&mut st, KeyCode::Char(' ')); // gamma
        key(&mut st, KeyCode::Up);
        key(&mut st, KeyCode::Up);
        key(&mut st, KeyCode::Char(' ')); // alpha
        key(&mut st, KeyCode::Down);
        key(&mut st, KeyCode::Char(' ')); // beta
        key(&mut st, KeyCode::Char(' ')); // beta を外す
        assert!(st.query.is_empty(), "Space は絞り込みに入らない");
        assert!(st.lines(80)[3].to_string().contains("2 selected"));
        assert_eq!(key(&mut st, KeyCode::Enter), Some(Some(Picked::Many(vec![0, 2]))));
    }

    #[test]
    fn multi_enter_without_checks_takes_cursor() {
        let it = items();
        let mut st = State::new(&it, false, 10);
        st.multi = true;
        key(&mut st, KeyCode::Down);
        assert_eq!(key(&mut st, KeyCode::Enter), Some(Some(Picked::Many(vec![1]))));
        // 絞り込みで何も当たらなければ、Enter では何も起きない
        let mut st = State::new(&it, false, 10);
        st.multi = true;
        key(&mut st, KeyCode::Char('z'));
        assert_eq!(key(&mut st, KeyCode::Enter), None);
    }

    #[test]
    fn multi_enter_without_checks_can_confirm_empty() {
        let it = items();
        let mut st = State::new(&it, false, 10);
        st.multi = true;
        st.enter_takes_cursor = false;
        key(&mut st, KeyCode::Down);
        assert_eq!(key(&mut st, KeyCode::Enter), Some(Some(Picked::Many(vec![]))));
    }

    #[test]
    fn arrows_left_right_do_nothing_in_multi() {
        let it = items();
        let mut st = State::new(&it, false, 10);
        st.multi = true;
        key(&mut st, KeyCode::Right);
        assert!(st.checked.is_empty());
        key(&mut st, KeyCode::Char(' '));
        key(&mut st, KeyCode::Left);
        assert_eq!(st.checked.len(), 1);
    }

    #[test]
    fn title_and_name_only_layout() {
        let it: Vec<Item> = ["~/repos/a", "~/repos/very-long-directory-name-that-overflows"]
            .iter()
            .map(|n| Item { name: n.to_string(), time: String::new(), body: String::new() })
            .collect();
        let mut st = State::new(&it, false, 10);
        st.multi = true;
        st.title = Some("lookupDirs".into());
        let lines = st.lines(30);
        assert_eq!(lines[0].to_string(), "◆ lookupDirs");
        assert!(lines[1].to_string().ends_with("~/repos/a"), "時刻と本文の列がないので末尾に空白が残らない");
        for l in &lines {
            assert!(l.width() <= 30, "{}", l);
        }
        assert!(lines.len() <= st.height());
    }

    #[test]
    fn multi_lines_fit_width() {
        let it = items();
        let mut st = State::new(&it, false, 10);
        st.multi = true;
        for l in st.lines(50) {
            assert!(l.width() <= 50, "{}", l);
        }
    }

    fn items() -> Vec<Item> {
        ["alpha", "beta", "gamma"]
            .iter()
            .map(|n| Item { name: n.to_string(), time: "1m ago".into(), body: format!("{n} の本文") })
            .collect()
    }

    fn key(st: &mut State, code: KeyCode) -> Option<Option<Picked>> {
        st.on_key(code, KeyModifiers::NONE)
    }

    #[test]
    fn moves_through_items_then_create_skipping_the_gap() {
        let it = items();
        let mut st = State::new(&it, true, 10);
        assert_eq!(st.current(), Some(Picked::Item(0)));
        for _ in 0..3 {
            key(&mut st, KeyCode::Down);
        }
        // 3つの項目の次は、空行を飛ばして create new
        assert_eq!(st.current(), Some(Picked::Create));
        // それ以上は進まない
        key(&mut st, KeyCode::Down);
        assert_eq!(st.current(), Some(Picked::Create));
        key(&mut st, KeyCode::Up);
        assert_eq!(st.current(), Some(Picked::Item(2)));
        assert_eq!(key(&mut st, KeyCode::Enter), Some(Some(Picked::Item(2))));
    }

    #[test]
    fn without_create() {
        let it = items();
        let mut st = State::new(&it, false, 10);
        for _ in 0..5 {
            key(&mut st, KeyCode::Down);
        }
        assert_eq!(st.current(), Some(Picked::Item(2)));
    }

    #[test]
    fn typing_filters_and_esc_clears_then_cancels() {
        let it = items();
        let mut st = State::new(&it, true, 10);
        key(&mut st, KeyCode::Char('m'));
        assert_eq!(st.filtered(), vec![2]); // gamma
        assert_eq!(st.current(), Some(Picked::Item(2)));
        key(&mut st, KeyCode::Char('z'));
        assert!(st.filtered().is_empty());
        assert_eq!(st.current(), Some(Picked::Create)); // 何も当たらなくても create new は選べる
        key(&mut st, KeyCode::Backspace);
        assert_eq!(st.filtered(), vec![2]);
        assert_eq!(key(&mut st, KeyCode::Esc), None); // 1回目は絞り込みを消す
        assert_eq!(st.filtered().len(), 3);
        assert_eq!(key(&mut st, KeyCode::Esc), Some(None)); // 2回目でキャンセル
    }

    #[test]
    fn body_is_searched_too() {
        let it = items();
        let mut st = State::new(&it, true, 10);
        for c in "beta の".chars() {
            key(&mut st, KeyCode::Char(c));
        }
        assert_eq!(st.filtered(), vec![1]);
    }

    #[test]
    fn ctrl_c_cancels_and_ctrl_keys_do_not_filter() {
        let it = items();
        let mut st = State::new(&it, true, 10);
        assert_eq!(st.on_key(KeyCode::Char('n'), KeyModifiers::CONTROL), None);
        assert!(st.query.is_empty());
        assert_eq!(st.current(), Some(Picked::Item(1)));
        assert_eq!(st.on_key(KeyCode::Char('c'), KeyModifiers::CONTROL), Some(None));
    }

    #[test]
    fn scrolls_within_page() {
        let it = items();
        let mut st = State::new(&it, true, 2);
        key(&mut st, KeyCode::Down);
        key(&mut st, KeyCode::Down); // 3つ目
        assert_eq!(st.offset, 1);
        key(&mut st, KeyCode::Up);
        key(&mut st, KeyCode::Up);
        assert_eq!(st.offset, 0);
    }

    #[test]
    fn layout_fits_height_and_width() {
        let it = items();
        let mut st = State::new(&it, true, 2);
        let lines = st.lines(60);
        // 項目2行 + 状態(↓ 1 more)+ create new。入力していないので入力欄はない
        assert_eq!(lines.len(), 4);
        assert!(lines.len() <= st.height());
        assert_eq!(lines[2].to_string().trim(), "↓ 1 more");
        assert!(lines[3].to_string().contains("+ create new"));
        for l in &lines {
            assert!(l.width() <= 60, "{}", l);
        }
        key(&mut st, KeyCode::Char('a'));
        assert_eq!(st.lines(60).len(), st.height());
    }
}
