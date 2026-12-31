//! 一覧から選ばせる。1つ選ぶ、複数選ぶ、の両方をここで扱う。

use crate::term::{self, Prompt, Stage, pad, plain, truncate_width};
use crate::theme::{self, ACCENT, DIM, SUB, TEXT, WARN};
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use std::collections::BTreeSet;
use unicode_width::UnicodeWidthStr;

const GAP: &str = "   ";
/// カーソルの印とチェックの印の、それぞれの幅
const MARK_W: usize = 2;
/// 一度に見せる項目の上限。端末が低ければ、それに合わせて減らす
const MAX_PAGE: usize = 20;

pub struct Item {
    pub name: String,
    pub time: String,
    pub body: String,
    /// 目立たせずに、灰色で出す
    pub dim: bool,
}

impl Item {
    pub fn new(name: &str, time: &str, body: &str) -> Item {
        Item {
            name: plain(name),
            time: plain(time),
            body: plain(body),
            dim: false,
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Picked {
    Item(usize),
    Create,
    /// 項目の位置(昇順)
    Many(Vec<usize>),
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    One {
        with_create: bool,
    },
    /// `enter_takes_cursor` なら、何も選ばずに Enter を押したときにカーソルの1つを選ぶ。
    /// false なら、もう一度 Enter を押したときに空で確定する
    Many {
        enter_takes_cursor: bool,
    },
}

/// 1つ選ばせる。キャンセルか、端末でない場合は None。
pub fn pick(items: &[Item], with_create: bool) -> Option<Picked> {
    term::run(State::new(
        items,
        Mode::One { with_create },
        page_for(items),
    ))
}

/// 1つ選ばせる。カーソルは `cursor` 番目から始める。
/// `gaps` は、上に空行を入れる項目の番号。
pub fn pick_one(
    stage: &mut impl Stage,
    items: &[Item],
    cursor: usize,
    gaps: &[usize],
) -> Option<usize> {
    let mode = Mode::One { with_create: false };
    let mut st = State::new(items, mode, page_for(items));
    st.cursor = cursor;
    st.gaps = gaps.to_vec();
    match stage.ask(st)? {
        Picked::Item(i) => Some(i),
        _ => None,
    }
}

/// 複数選ばせる。`label` があれば左に出し、一覧は値の桁から始める。
pub fn pick_many(
    items: &[Item],
    label: Option<&str>,
    enter_takes_cursor: bool,
) -> Option<Vec<usize>> {
    let mut st = State::new(items, Mode::Many { enter_takes_cursor }, page_for(items));
    st.label = label.map(String::from);
    match term::run(st)? {
        Picked::Many(v) => Some(v),
        _ => None,
    }
}

fn page_for(items: &[Item]) -> usize {
    let (_, rows) = term::size();
    items.len().min(MAX_PAGE).min(rows.saturating_sub(5)).max(1)
}

struct State<'a> {
    items: &'a [Item],
    mode: Mode,
    label: Option<String>,
    page: usize,
    query: String,
    /// 選べる行の中の位置。create new は一番上に見せるが、項目の後ろの番号にする。
    /// 初めは最初の項目にいて、端で反対に回るので、↑ で create new に移れる
    cursor: usize,
    /// 項目の表示を始める位置
    offset: usize,
    checked: BTreeSet<usize>,
    /// 何も選ばずに Enter を押した。選んだつもりの押し間違いかもしれないので、もう一度押すまで進まない
    asked: bool,
    /// 上に空行を入れる項目の番号
    gaps: Vec<usize>,
}

/// 列の幅。0 の列は出さない。
struct Columns {
    name: usize,
    body: usize,
    time: usize,
}

fn cursor_mark(selected: bool) -> Span<'static> {
    if selected {
        Span::styled("❯ ", theme::bold(ACCENT))
    } else {
        Span::raw("  ")
    }
}

impl<'a> State<'a> {
    fn new(items: &'a [Item], mode: Mode, page: usize) -> State<'a> {
        State {
            items,
            mode,
            label: None,
            page,
            query: String::new(),
            cursor: 0,
            offset: 0,
            checked: BTreeSet::new(),
            asked: false,
            gaps: vec![],
        }
    }

    fn with_create(&self) -> bool {
        self.mode == Mode::One { with_create: true }
    }

    fn is_multi(&self) -> bool {
        matches!(self.mode, Mode::Many { .. })
    }

    fn filtered(&self) -> Vec<usize> {
        let q = self.query.to_lowercase();
        let hit = |s: &str| s.to_lowercase().contains(&q);
        (0..self.items.len())
            .filter(|&i| hit(&self.items[i].name) || hit(&self.items[i].body))
            .collect()
    }

    fn current(&self) -> Option<Picked> {
        let f = self.filtered();
        match f.get(self.cursor) {
            Some(&i) => Some(Picked::Item(i)),
            None if self.with_create() => Some(Picked::Create),
            None => None,
        }
    }

    /// Enter を押したときの結果。選べるものがなければ None。
    fn decide(&self) -> Option<Picked> {
        let Mode::Many { enter_takes_cursor } = self.mode else {
            return self.current();
        };
        if !self.checked.is_empty() || !enter_takes_cursor {
            return Some(Picked::Many(self.checked.iter().copied().collect()));
        }
        match self.current()? {
            Picked::Item(i) => Some(Picked::Many(vec![i])),
            _ => None,
        }
    }

    /// 端まで来たら反対の端に回る。
    fn move_by(&mut self, delta: isize) {
        let n_filtered = self.filtered().len();
        let n = n_filtered + usize::from(self.with_create());
        if n == 0 {
            return;
        }
        self.cursor = (self.cursor as isize + delta).rem_euclid(n as isize) as usize;
        self.offset = self.offset_for(self.page, n_filtered);
    }

    /// `page` 行の中にカーソルが入るように、表示を始める位置を決める。
    fn offset_for(&self, page: usize, n_filtered: usize) -> usize {
        // create new は一番上にあるので、そこにいるときは最初の項目から見せる
        let visible = if self.cursor < n_filtered {
            self.cursor
        } else {
            0
        };
        self.offset
            .clamp((visible + 1).saturating_sub(page), visible)
    }

    fn filter(&mut self, text: &str) {
        self.query.push_str(&plain(text));
        self.reset();
    }

    fn reset(&mut self) {
        self.cursor = 0;
        self.offset = 0;
    }

    /// 幅は全項目から決める。絞り込みやスクロールで列を動かさないため。
    /// 折り返すと表示が崩れるので、合計が必ず `width` に収まるようにする。
    fn columns(&self, width: usize) -> Columns {
        let widest =
            |f: fn(&Item) -> &str| self.items.iter().map(|i| f(i).width()).max().unwrap_or(0);
        let marks = if self.is_multi() { MARK_W * 2 } else { MARK_W };
        let width = width.saturating_sub(marks + 1);
        let time = widest(|i| &i.time);
        let time_col = if time > 0 { GAP.len() + time } else { 0 };
        let name = widest(|i| &i.name).min(width.saturating_sub(time_col));
        let body = widest(|i| i.body.trim()).min(width.saturating_sub(name + time + GAP.len() * 2));
        Columns { name, body, time }
    }

    fn row(&self, index: usize, selected: bool, cols: &Columns) -> Line<'static> {
        let item = &self.items[index];
        let checked = self.checked.contains(&index);
        // カーソルの行と選んだ行は、行の途中で色や太さを変えない
        let style = |normal: Style| match (selected, checked) {
            (true, _) => theme::bold(ACCENT),
            (false, true) => theme::fg(ACCENT),
            (false, false) if item.dim => theme::fg(DIM),
            (false, false) => normal,
        };

        let mut spans = vec![cursor_mark(selected)];
        if self.is_multi() {
            spans.push(match checked {
                true => Span::styled("◉ ", theme::fg(ACCENT)),
                false => Span::styled("◯ ", theme::fg(DIM)),
            });
        }
        let name = truncate_width(&item.name, cols.name);
        if cols.body == 0 && cols.time == 0 {
            // パスは親の部分を暗くして、末尾の名前を目立たせる
            let (parent, leaf) = name.split_at(name.rfind('/').map_or(0, |p| p + 1));
            spans.push(Span::styled(parent.to_string(), style(theme::fg(DIM))));
            spans.push(Span::styled(leaf.to_string(), style(theme::fg(TEXT))));
            return Line::from(spans);
        }
        spans.push(Span::styled(pad(&name, cols.name), style(theme::fg(TEXT))));
        if cols.body > 0 {
            let body = truncate_width(item.body.trim(), cols.body);
            let body_w = if cols.time > 0 { cols.body } else { 0 };
            spans.push(Span::raw(GAP));
            spans.push(Span::styled(pad(&body, body_w), style(theme::fg(SUB))));
        }
        if cols.time > 0 {
            let left = " ".repeat(cols.time.saturating_sub(item.time.width()));
            spans.push(Span::raw(format!("{GAP}{left}")));
            spans.push(Span::styled(item.time.clone(), style(theme::fg(DIM))));
        }
        Line::from(spans)
    }

    /// 隠れている件数と選んだ件数。
    fn status(&self, n_filtered: usize, hidden: usize, width: usize) -> Line<'static> {
        if self.asked {
            let state = truncate_width("  none selected · space to select · ", width);
            // 幅が残っていなければ、省略の印も出さない
            let ask = match width.saturating_sub(state.width()) {
                0 => String::new(),
                room => truncate_width("enter again to skip", room),
            };
            return Line::from(vec![
                Span::styled(state, theme::fg(DIM)),
                Span::styled(ask, theme::fg(WARN)),
            ]);
        }
        let mut parts = Vec::new();
        if n_filtered == 0 && !self.query.is_empty() {
            parts.push("no match".to_string());
        } else if hidden > 0 {
            parts.push(format!("↓ {hidden} more"));
        }
        if !self.checked.is_empty() {
            parts.push(format!("{} selected", self.checked.len()));
        }
        Line::styled(format!("  {}", parts.join(" · ")), theme::fg(DIM))
    }
}

impl Prompt for State<'_> {
    type Output = Picked;

    fn height(&self) -> usize {
        let (status, query) = (1, 1);
        let create = if self.with_create() { 2 } else { 0 }; // 下の空行を含む
        self.page + self.gaps.len() + status + create + query
    }

    fn on_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Option<Option<Picked>> {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let asked = std::mem::take(&mut self.asked);
        match code {
            KeyCode::Char('c') | KeyCode::Char('d') if ctrl => return Some(None),
            KeyCode::Char('p') if ctrl => self.move_by(-1),
            KeyCode::Char('n') if ctrl => self.move_by(1),
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down | KeyCode::Tab => self.move_by(1),
            KeyCode::Char(' ') if self.is_multi() => {
                if let Some(Picked::Item(i)) = self.current()
                    && !self.checked.remove(&i)
                {
                    self.checked.insert(i);
                }
            }
            KeyCode::Enter => {
                let picked = self.decide();
                if picked == Some(Picked::Many(vec![])) && !asked {
                    self.asked = true;
                    return None;
                }
                return picked.map(Some);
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
            KeyCode::Char(c) if !ctrl => self.filter(c.encode_utf8(&mut [0; 4])),
            _ => {}
        }
        None
    }

    fn on_paste(&mut self, text: &str) {
        self.asked = false;
        self.filter(text.trim_end());
    }

    fn lines(&self, width: u16, height: u16) -> Vec<Line<'static>> {
        let indent = self.label.as_deref().map_or(0, term::label_indent);
        let width = (width as usize).saturating_sub(indent);
        let cols = self.columns(width);
        let filtered = self.filtered();
        // 一覧を開いたまま端末を低くされても、カーソルの行を見せる
        let others = 1
            + self.gaps.len()
            + usize::from(self.with_create())
            + usize::from(!self.query.is_empty());
        // create new の下の空行は、低い端末では省いて項目を見せる
        let spaced = self.with_create() && (height as usize) > others + 1;
        let others = others + usize::from(spaced);
        let page = self
            .page
            .min((height as usize).saturating_sub(others))
            .max(1);
        let offset = self.offset_for(page, filtered.len());

        let mut out: Vec<Line> = filtered
            .iter()
            .enumerate()
            .skip(offset)
            .take(page)
            .map(|(pos, &i)| self.row(i, pos == self.cursor, &cols))
            .collect();
        // 下から入れて、まだ入れていない位置をずらさない。見えている組の間だけに入れる
        for pos in (1..out.len()).rev() {
            let (above, below) = (filtered[offset + pos - 1], filtered[offset + pos]);
            if self.gaps.iter().any(|&g| above < g && g <= below) {
                out.insert(pos, Line::default());
            }
        }
        let hidden = filtered.len().saturating_sub(offset + page);
        out.push(self.status(filtered.len(), hidden, width));
        if self.with_create() {
            if spaced {
                out.insert(0, Line::default());
            }
            // 一番上にあっても目立たないように、選んでいなければ暗くする
            let selected = self.cursor == filtered.len();
            let style = match selected {
                true => theme::bold(ACCENT),
                false => theme::fg(DIM),
            };
            let create = vec![cursor_mark(selected), Span::styled("+ create new", style)];
            out.insert(0, Line::from(create));
        }
        if !self.query.is_empty() {
            out.push(Line::from(vec![
                Span::styled("  / ", theme::fg(DIM)),
                Span::styled(self.query.clone(), theme::fg(ACCENT)),
                Span::styled("▏", theme::fg(DIM)),
            ]));
        }

        if let Some(label) = &self.label {
            term::with_label(label, &mut out);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Mode = Mode::One { with_create: false };
    const CREATE: Mode = Mode::One { with_create: true };
    const MANY: Mode = Mode::Many {
        enter_takes_cursor: true,
    };

    #[test]
    fn multi_select_toggles_and_returns_sorted() {
        let it = items();
        let mut st = State::new(&it, MANY, 10);
        key(&mut st, KeyCode::Down);
        key(&mut st, KeyCode::Down);
        key(&mut st, KeyCode::Char(' '));
        key(&mut st, KeyCode::Up);
        key(&mut st, KeyCode::Up);
        key(&mut st, KeyCode::Char(' '));
        key(&mut st, KeyCode::Down);
        key(&mut st, KeyCode::Char(' ')); // beta
        key(&mut st, KeyCode::Char(' ')); // beta を外す
        assert!(st.query.is_empty(), "Space は絞り込みに入らない");
        assert!(draw(&st, 80)[3].to_string().contains("2 selected"));
        assert_eq!(
            key(&mut st, KeyCode::Enter),
            Some(Some(Picked::Many(vec![0, 2])))
        );
    }

    #[test]
    fn multi_enter_without_checks_takes_cursor() {
        let it = items();
        let mut st = State::new(&it, MANY, 10);
        key(&mut st, KeyCode::Down);
        assert_eq!(
            key(&mut st, KeyCode::Enter),
            Some(Some(Picked::Many(vec![1])))
        );
        let mut st = State::new(&it, MANY, 10);
        key(&mut st, KeyCode::Char('z'));
        assert_eq!(key(&mut st, KeyCode::Enter), None);
    }

    #[test]
    fn multi_enter_without_checks_needs_a_second_enter() {
        let it = items();
        let mut st = State::new(
            &it,
            Mode::Many {
                enter_takes_cursor: false,
            },
            10,
        );
        let asks = |st: &State| draw(st, 80)[3].to_string().contains("enter again");
        assert_eq!(key(&mut st, KeyCode::Enter), None);
        assert!(asks(&st));
        for width in [30, 36, 37, 45] {
            assert!(draw(&st, width).iter().all(|l| l.width() <= width as usize));
        }
        let warned: Vec<String> = draw(&st, 80)[3]
            .spans
            .iter()
            .filter(|s| s.style == theme::fg(WARN))
            .map(|s| s.content.to_string())
            .collect();
        assert_eq!(warned, ["enter again to skip"]);
        // ほかのキーを押したら、初めからやり直す
        key(&mut st, KeyCode::Down);
        assert!(!asks(&st));
        assert_eq!(key(&mut st, KeyCode::Enter), None);
        assert_eq!(
            key(&mut st, KeyCode::Enter),
            Some(Some(Picked::Many(vec![])))
        );
        // 選んであれば、1回で進む
        key(&mut st, KeyCode::Char(' '));
        assert_eq!(
            key(&mut st, KeyCode::Enter),
            Some(Some(Picked::Many(vec![1])))
        );
    }

    #[test]
    fn arrows_left_right_do_nothing_in_multi() {
        let it = items();
        let mut st = State::new(&it, MANY, 10);
        key(&mut st, KeyCode::Right);
        assert!(st.checked.is_empty());
        key(&mut st, KeyCode::Char(' '));
        key(&mut st, KeyCode::Left);
        assert_eq!(st.checked.len(), 1);
    }

    #[test]
    fn title_and_name_only_layout() {
        let it: Vec<Item> = [
            "~/repos/a",
            "~/repos/very-long-directory-name-that-overflows",
        ]
        .iter()
        .map(|n| Item {
            name: n.to_string(),
            time: String::new(),
            body: String::new(),
            dim: false,
        })
        .collect();
        let mut st = State::new(&it, MANY, 10);
        st.label = Some("lookup".into());
        let lines = draw(&st, 60);
        assert_eq!(lines[0].to_string(), "  lookup       ❯ ◯ ~/repos/a");
        assert!(
            lines[1]
                .to_string()
                .starts_with(&format!("{}  ◯ ~/repos/very", " ".repeat(15)))
        );
        let lines = draw(&st, 30);
        for l in &lines {
            assert!(l.width() <= 30, "{}", l);
        }
        assert!(lines.len() <= st.height());
    }

    #[test]
    fn time_is_right_aligned_after_the_body() {
        let it: Vec<Item> = [
            ("a", "2h ago", "短い"),
            ("bbb", "yesterday", "もう少し長い本文"),
            ("cc", "12d ago", ""),
        ]
        .iter()
        .map(|(n, t, b)| Item {
            name: n.to_string(),
            time: t.to_string(),
            body: b.to_string(),
            dim: false,
        })
        .collect();
        let st = State::new(&it, ONE, 10);
        for width in [80, 30] {
            let lines = draw(&st, width);
            let w = lines[0].width();
            assert!(w <= width as usize);
            for (l, i) in lines.iter().zip(&it) {
                assert!(l.to_string().ends_with(&i.time), "{l}");
                assert_eq!(l.width(), w, "右端が揃う");
            }
        }
        // 選択中の行の中で、太さが混ざらない
        let lines = draw(&st, 80);
        let texts = lines[0]
            .spans
            .iter()
            .filter(|s| !s.content.trim().is_empty());
        assert!(texts.clone().count() >= 4);
        assert!(texts.clone().all(|s| s.style == theme::bold(ACCENT)));
    }

    #[test]
    fn multi_lines_fit_width() {
        let it = items();
        let st = State::new(&it, MANY, 10);
        for l in draw(&st, 50) {
            assert!(l.width() <= 50, "{}", l);
        }
    }

    fn draw(st: &State, width: u16) -> Vec<Line<'static>> {
        st.lines(width, st.height() as u16)
    }

    #[test]
    fn cursor_row_stays_visible_when_the_terminal_shrinks() {
        let it = items();
        let mut st = State::new(&it, CREATE, 3);
        for want in ["alpha", "beta", "gamma", "+ create new"] {
            let lines = st.lines(60, 3);
            assert!(lines.len() <= 3);
            assert!(
                lines
                    .iter()
                    .any(|l| l.to_string().starts_with(&format!("❯ {want}")))
            );
            key(&mut st, KeyCode::Down);
        }
    }

    #[test]
    fn long_names_do_not_push_out_the_time() {
        let it = [Item::new(&"n".repeat(60), "yesterday", "本文")];
        for width in [30, 50, 80] {
            let line = draw(&State::new(&it, ONE, 1), width)[0].to_string();
            assert!(
                line.width() <= width as usize && line.ends_with("yesterday"),
                "{line}"
            );
        }
    }

    fn items() -> Vec<Item> {
        ["alpha", "beta", "gamma"]
            .iter()
            .map(|n| Item {
                name: n.to_string(),
                time: "1m ago".into(),
                body: format!("{n} の本文"),
                dim: false,
            })
            .collect()
    }

    fn key(st: &mut State, code: KeyCode) -> Option<Option<Picked>> {
        st.on_key(code, KeyModifiers::NONE)
    }

    #[test]
    fn moves_through_items_then_create_skipping_the_gap() {
        let it = items();
        let mut st = State::new(&it, CREATE, 10);
        assert_eq!(st.current(), Some(Picked::Item(0)));
        for _ in 0..3 {
            key(&mut st, KeyCode::Down);
        }
        // 3つの項目の次は、空行を飛ばして create new
        assert_eq!(st.current(), Some(Picked::Create));
        key(&mut st, KeyCode::Down);
        assert_eq!(st.current(), Some(Picked::Item(0)));
        key(&mut st, KeyCode::Up);
        assert_eq!(st.current(), Some(Picked::Create));
        key(&mut st, KeyCode::Up);
        assert_eq!(st.current(), Some(Picked::Item(2)));
        assert_eq!(key(&mut st, KeyCode::Enter), Some(Some(Picked::Item(2))));
    }

    #[test]
    fn blank_line_separates_the_groups() {
        let it = items();
        let mut st = State::new(&it, ONE, 3);
        st.gaps = vec![1];
        let blank = |st: &State| {
            let lines = draw(st, 60);
            assert!(lines.len() <= st.height());
            (0..lines.len() - 1).find(|&i| lines[i].to_string().is_empty())
        };
        assert_eq!(blank(&st), Some(1));
        key(&mut st, KeyCode::Down);
        assert!(draw(&st, 60)[2].to_string().starts_with("❯ beta"));
        st.gaps = vec![1, 2];
        let lines = draw(&st, 60);
        assert!(lines[1].width() == 0 && lines[3].width() == 0 && lines.len() <= st.height());
        // 片方だけになったら、空行は入れない
        key(&mut st, KeyCode::Char('m'));
        assert_eq!(blank(&st), None);
    }

    #[test]
    fn without_create() {
        let it = items();
        let mut st = State::new(&it, ONE, 10);
        for want in [1, 2, 0] {
            key(&mut st, KeyCode::Down);
            assert_eq!(st.current(), Some(Picked::Item(want)));
        }
    }

    #[test]
    fn wrapping_scrolls_to_the_other_end() {
        let it = items();
        for (mode, ups) in [(CREATE, 2), (ONE, 1)] {
            let mut st = State::new(&it, mode, 2);
            for _ in 0..ups {
                key(&mut st, KeyCode::Up);
            }
            assert_eq!((st.current(), st.offset), (Some(Picked::Item(2)), 1));
            if mode == CREATE {
                // 一番上にあるので、項目も最初から見せる
                key(&mut st, KeyCode::Down);
                assert_eq!((st.current(), st.offset), (Some(Picked::Create), 0));
            }
            key(&mut st, KeyCode::Down);
            assert_eq!((st.cursor, st.offset), (0, 0));
        }
        // 何も当たらず、選べる行がなくても落ちない
        let mut st = State::new(&it, ONE, 2);
        key(&mut st, KeyCode::Char('z'));
        key(&mut st, KeyCode::Down);
        assert_eq!(st.current(), None);
    }

    #[test]
    fn typing_filters_and_esc_clears_then_cancels() {
        let it = items();
        let mut st = State::new(&it, CREATE, 10);
        key(&mut st, KeyCode::Char('m'));
        assert_eq!(st.filtered(), vec![2]);
        assert_eq!(st.current(), Some(Picked::Item(2)));
        key(&mut st, KeyCode::Char('z'));
        assert!(st.filtered().is_empty());
        assert_eq!(st.current(), Some(Picked::Create)); // 何も当たらなくても create new は選べる
        key(&mut st, KeyCode::Backspace);
        assert_eq!(st.filtered(), vec![2]);
        assert_eq!(key(&mut st, KeyCode::Esc), None);
        assert_eq!(st.filtered().len(), 3);
        assert_eq!(key(&mut st, KeyCode::Esc), Some(None));
    }

    #[test]
    fn starts_at_the_first_item_even_after_filtering() {
        let it = items();
        let mut st = State::new(&it, CREATE, 10);
        assert_eq!(st.current(), Some(Picked::Item(0)));
        key(&mut st, KeyCode::Char('m'));
        assert_eq!(st.current(), Some(Picked::Item(2)));
        key(&mut st, KeyCode::Backspace);
        assert_eq!(st.current(), Some(Picked::Item(0)));
        // プロジェクトがなければ create new
        assert_eq!(State::new(&[], CREATE, 1).current(), Some(Picked::Create));
    }

    #[test]
    fn body_is_searched_too() {
        let it = items();
        let mut st = State::new(&it, CREATE, 10);
        for c in "beta の".chars() {
            key(&mut st, KeyCode::Char(c));
        }
        assert_eq!(st.filtered(), vec![1]);
    }

    #[test]
    fn ctrl_c_cancels_and_ctrl_keys_do_not_filter() {
        let it = items();
        let mut st = State::new(&it, CREATE, 10);
        assert_eq!(st.on_key(KeyCode::Char('n'), KeyModifiers::CONTROL), None);
        assert!(st.query.is_empty());
        assert_eq!(st.current(), Some(Picked::Item(1)));
        assert_eq!(
            st.on_key(KeyCode::Char('c'), KeyModifiers::CONTROL),
            Some(None)
        );
    }

    #[test]
    fn scrolls_within_page() {
        let it = items();
        let mut st = State::new(&it, CREATE, 2);
        key(&mut st, KeyCode::Down);
        key(&mut st, KeyCode::Down);
        assert_eq!(st.offset, 1);
        key(&mut st, KeyCode::Up);
        key(&mut st, KeyCode::Up);
        assert_eq!(st.offset, 0);
    }

    #[test]
    fn layout_fits_height_and_width() {
        let it = items();
        let mut st = State::new(&it, CREATE, 2);
        let lines = draw(&st, 60);
        // create new + 空行 + 項目2行 + 状態(↓ 1 more)。入力していないので入力欄はない
        assert_eq!(lines.len(), 5);
        assert!(lines.len() <= st.height());
        assert_eq!(lines[4].to_string().trim(), "↓ 1 more");
        assert!(lines[0].to_string().contains("+ create new"));
        assert_eq!(lines[0].spans[1].style, theme::fg(DIM));
        assert_eq!(lines[1].width(), 0);
        assert!(lines[2].to_string().starts_with("❯ alpha"));
        for l in &lines {
            assert!(l.width() <= 60, "{}", l);
        }
        key(&mut st, KeyCode::Up);
        assert_eq!(draw(&st, 60)[0].spans[1].style, theme::bold(ACCENT));
        key(&mut st, KeyCode::Char('a'));
        assert_eq!(draw(&st, 60).len(), st.height());
    }

    #[test]
    fn dim_items_are_gray_until_selected() {
        let mut it = vec![Item::new("a", "", "x"), Item::new("exit", "", "y")];
        it[1].dim = true;
        let mut st = State::new(&it, Mode::One { with_create: false }, 2);
        let styles = |st: &State| {
            draw(st, 60)[1].spans[1..]
                .iter()
                .map(|s| s.style)
                .collect::<Vec<_>>()
        };
        assert_eq!(styles(&st)[0], theme::fg(DIM));
        assert_eq!(*styles(&st).last().unwrap(), theme::fg(DIM));
        key(&mut st, KeyCode::Down);
        assert_eq!(styles(&st)[0], theme::bold(ACCENT));
    }
}
