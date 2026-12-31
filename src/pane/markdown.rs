//! Markdown を、端末の幅に合わせた行にする。

use crate::term::plain;
use crate::theme::{self, CODE_BG, DIM, SUB, TEXT};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// 同じ見た目の文字の並び。`link` は `Rendered::links` の番号。
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub text: String,
    pub style: Style,
    pub link: Option<usize>,
}

impl Piece {
    pub fn new(text: impl Into<String>, style: Style) -> Piece {
        Piece {
            text: text.into(),
            style,
            link: None,
        }
    }

    pub fn width(&self) -> usize {
        self.text.width()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub pieces: Vec<Piece>,
    /// 前の行に入りきらなかった続き
    pub wrapped: bool,
}

impl Row {
    pub fn of(piece: Piece) -> Row {
        Row {
            pieces: vec![piece],
            wrapped: false,
        }
    }

    pub fn text(&self) -> String {
        self.pieces.iter().map(|p| p.text.as_str()).collect()
    }
}

#[derive(Default)]
pub struct Rendered {
    pub rows: Vec<Row>,
    /// (見出しの文字, 行の番号)
    pub headings: Vec<(String, usize)>,
    pub links: Vec<String>,
}

fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

/// `##` ごとに分ける。最初の要素は、最初の `##` より前の部分で、見出しを持たない。
pub fn sections(text: &str) -> Vec<(Option<String>, &str)> {
    let mut heads: Vec<(String, std::ops::Range<usize>)> = vec![];
    let (mut depth, mut inside) = (0, false);
    for (ev, range) in Parser::new_ext(text, options()).into_offset_iter() {
        match ev {
            Event::Start(tag) => {
                if depth == 0
                    && let Tag::Heading {
                        level: HeadingLevel::H2,
                        ..
                    } = tag
                {
                    heads.push((String::new(), range));
                    inside = true;
                }
                depth += 1;
            }
            Event::End(_) => {
                depth -= 1;
                inside &= depth > 0;
            }
            Event::Text(s) | Event::Code(s) if inside => {
                heads.last_mut().expect("見出しの中").0.push_str(&s);
            }
            _ => {}
        }
    }
    let ends = heads.iter().skip(1).map(|(_, r)| r.start);
    let ends: Vec<usize> = ends.chain([text.len()]).collect();
    let first = heads.first().map_or(text.len(), |(_, r)| r.start);
    let mut out = vec![(None, &text[..first])];
    for ((title, range), end) in heads.into_iter().zip(ends) {
        out.push((Some(title), &text[range.end..end]));
    }
    out
}

pub fn render(text: &str, width: usize) -> Rendered {
    let mut b = Builder {
        width: width.max(8),
        ..Builder::default()
    };
    for ev in Parser::new_ext(text, options()) {
        b.event(ev);
    }
    b.flush();
    b.out
}

/// 箇条書きや引用の、行の頭に付くもの。
struct Prefix {
    first: Option<String>,
    rest: String,
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<Vec<Piece>>>,
}

#[derive(Default)]
struct Builder {
    out: Rendered,
    width: usize,
    line: Vec<Piece>,
    prefixes: Vec<Prefix>,
    /// 箇条書きの次の番号。番号なしは None
    lists: Vec<Option<u64>>,
    /// 次の行の前に空行を入れる
    gap: bool,
    styles: Vec<Style>,
    link: Option<usize>,
    code: Option<String>,
    table: Option<Table>,
}

impl Builder {
    fn style(&self) -> Style {
        self.styles
            .iter()
            .fold(theme::fg(TEXT), |all, style| all.patch(*style))
    }

    fn push(&mut self, text: &str, style: Style) {
        self.line.push(Piece {
            text: plain(text),
            style,
            link: self.link,
        });
    }

    fn event(&mut self, ev: Event) {
        match ev {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(s) if self.code.is_some() => {
                self.code.as_mut().expect("確かめた").push_str(&s);
            }
            // 生の HTML は、文字のまま見せる
            Event::Text(s) | Event::Html(s) | Event::InlineHtml(s) => {
                self.push(s.trim_end_matches('\n'), self.style());
            }
            Event::Code(s) => self.push(&s, self.style().fg(SUB).bg(CODE_BG)),
            Event::SoftBreak => {
                // 日本語の途中の改行は、空白にしない
                let last = self.line.last().and_then(|p| p.text.chars().last());
                if last.is_some_and(|c| c.width() == Some(1)) {
                    self.push(" ", self.style());
                }
            }
            Event::HardBreak => self.line.push(Piece::new("\n", Style::new())),
            Event::Rule => {
                self.push(&"─".repeat(self.room().min(24)), theme::fg(DIM));
                self.flush();
                self.gap = true;
            }
            Event::TaskListMarker(done) => {
                let (mark, color) = if done { ("☑ ", DIM) } else { ("☐ ", TEXT) };
                self.push(mark, theme::fg(color));
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Heading { level, .. } => {
                self.flush();
                self.gap = !self.out.rows.is_empty();
                self.styles.push(theme::bold(match level {
                    HeadingLevel::H1 | HeadingLevel::H2 => TEXT,
                    _ => SUB,
                }));
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.prefixes.push(Prefix {
                    first: None,
                    rest: "│ ".into(),
                });
            }
            Tag::CodeBlock(_) => {
                self.flush();
                self.code = Some(String::new());
            }
            Tag::HtmlBlock | Tag::Paragraph => self.flush(),
            Tag::List(number) => {
                self.flush();
                self.lists.push(number);
            }
            Tag::Item => {
                self.flush();
                let mark = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{}. ", *n - 1)
                    }
                    _ => "• ".to_string(),
                };
                self.prefixes.push(Prefix {
                    rest: " ".repeat(mark.width()),
                    first: Some(mark),
                });
            }
            Tag::Strong => self.styles.push(Style::new().add_modifier(Modifier::BOLD)),
            Tag::Emphasis => self
                .styles
                .push(Style::new().add_modifier(Modifier::ITALIC)),
            Tag::Strikethrough => {
                let style = Style::new().add_modifier(Modifier::CROSSED_OUT);
                self.styles.push(style);
            }
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.link = Some(self.out.links.len());
                self.out.links.push(dest_url.to_string());
                self.styles
                    .push(Style::new().add_modifier(Modifier::UNDERLINED));
            }
            Tag::Table(_) => {
                self.flush();
                self.table = Some(Table::default());
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.rows.push(vec![]);
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Heading(level) => {
                let title: String = self.line.iter().map(|p| p.text.as_str()).collect();
                // 空行を入れた後の位置を覚える
                let row = self.out.rows.len() + usize::from(self.gap);
                self.out.headings.push((title, row));
                self.flush();
                self.styles.pop();
                self.gap = level <= HeadingLevel::H2;
            }
            TagEnd::Paragraph | TagEnd::HtmlBlock => {
                self.flush();
                self.gap = true;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.prefixes.pop();
                self.gap = true;
            }
            TagEnd::CodeBlock => {
                let code = self.code.take().unwrap_or_default();
                let style = theme::fg(SUB).bg(CODE_BG);
                for line in code.trim_end_matches('\n').split('\n') {
                    let line = plain(&line.replace('\t', "    "));
                    self.emit(split_columns(&line, self.room(), style));
                }
                self.gap = true;
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
                self.gap = self.lists.is_empty();
            }
            TagEnd::Item => {
                self.flush();
                self.prefixes.pop();
            }
            TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            TagEnd::Link | TagEnd::Image => {
                self.styles.pop();
                self.link = None;
            }
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.line);
                if let Some(row) = self.table.as_mut().and_then(|t| t.rows.last_mut()) {
                    row.push(cell);
                }
            }
            TagEnd::Table => {
                let table = self.table.take().unwrap_or_default();
                for row in table_rows(table, self.room()) {
                    self.emit(vec![row]);
                }
                self.gap = true;
            }
            _ => {}
        }
    }

    /// 行の頭に付くものを除いた幅。
    fn room(&self) -> usize {
        let used: usize = self.prefixes.iter().map(|p| p.rest.width()).sum();
        self.width.saturating_sub(used).max(4)
    }

    fn flush(&mut self) {
        if !self.line.is_empty() {
            let line = std::mem::take(&mut self.line);
            self.emit(wrap(&line, self.room()));
        }
    }

    /// 1つの行を折り返したものを足す。
    fn emit(&mut self, lines: Vec<Vec<Piece>>) {
        if std::mem::take(&mut self.gap) && !self.out.rows.is_empty() {
            self.out.rows.push(Row::default());
        }
        for (i, line) in lines.into_iter().enumerate() {
            let heads = self.prefixes.iter_mut().map(|p| {
                let head = p.first.take().unwrap_or_else(|| p.rest.clone());
                Piece::new(head, theme::fg(DIM))
            });
            let mut pieces: Vec<Piece> = heads.collect();
            pieces.extend(line);
            self.out.rows.push(Row {
                pieces,
                wrapped: i > 0,
            });
        }
    }
}

/// 行の頭に置かない文字と、行の終わりに置かない文字。
const NOT_FIRST: &str =
    "、。，．,.・:;：；!?！？)]}）］｝」』】〉》〕ー々ぁぃぅぇぉっゃゅょァィゥェォッャュョ";
const NOT_LAST: &str = "([{（［｛「『【〈《〔";

/// `width` に収まるように折り返す。英単語の途中と、禁則の位置では、なるべく切らない。
/// 切ったところの空白は残す(コピーしたときに、単語がつながらないように)。
pub fn wrap(line: &[Piece], width: usize) -> Vec<Vec<Piece>> {
    let chars: Vec<(char, usize)> = line
        .iter()
        .enumerate()
        .flat_map(|(i, p)| p.text.chars().map(move |c| (c, i)))
        .collect();
    let size = |c: char| c.width().unwrap_or(0);
    let can_break = |i: usize| {
        let (a, b) = (chars[i - 1].0, chars[i].0);
        if a == ' ' {
            return b != ' ';
        }
        (size(a) == 2 || size(b) == 2)
            && b != ' '
            && !NOT_FIRST.contains(b)
            && !NOT_LAST.contains(a)
    };
    let mut cuts = vec![];
    let (mut start, mut used, mut last) = (0, 0, None);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i].0;
        if c == '\n' {
            cuts.push((start, i));
            (start, used, last) = (i + 1, 0, None);
            i += 1;
            continue;
        }
        if i > start && can_break(i) {
            last = Some(i);
        }
        if used + size(c) > width && i > start && c != ' ' {
            let cut = last.unwrap_or(i);
            cuts.push((start, cut));
            (start, used, last) = (cut, 0, None);
            i = cut;
            continue;
        }
        used += size(c);
        i += 1;
    }
    cuts.push((start, chars.len()));
    let pieces = |(from, to): (usize, usize)| {
        let mut out: Vec<(usize, Piece)> = vec![];
        for &(c, i) in &chars[from..to] {
            match out.last_mut() {
                Some((at, piece)) if *at == i => piece.text.push(c),
                _ => out.push((
                    i,
                    Piece {
                        text: c.to_string(),
                        ..line[i].clone()
                    },
                )),
            }
        }
        out.into_iter().map(|(_, piece)| piece).collect()
    };
    cuts.into_iter().map(pieces).collect()
}

/// コードの1行。どこで切ってもよく、背景を右端まで塗る。
fn split_columns(line: &str, width: usize, style: Style) -> Vec<Vec<Piece>> {
    let mut rows = vec![String::new()];
    let mut used = 0;
    for c in line.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width {
            rows.push(String::new());
            used = 0;
        }
        rows.last_mut().expect("空ではない").push(c);
        used += w;
    }
    let pad = |s: String| vec![Piece::new(crate::term::pad(&s, width), style)];
    rows.into_iter().map(pad).collect()
}

const COLUMN_GAP: usize = 2;

fn table_rows(table: Table, room: usize) -> Vec<Vec<Piece>> {
    let count = table.rows.iter().map(Vec::len).max().unwrap_or(0);
    if count == 0 {
        return vec![];
    }
    let natural = |col: usize| {
        let cells = table.rows.iter().filter_map(|r| r.get(col));
        let widths = cells.map(|c| c.iter().map(Piece::width).sum::<usize>());
        widths.max().unwrap_or(0)
    };
    let mut widths: Vec<usize> = (0..count).map(natural).collect();
    // 入りきらなければ、広い列から縮める
    let room = room.saturating_sub(COLUMN_GAP * (count - 1));
    while widths.iter().sum::<usize>() > room {
        let widest = widths.iter_mut().max().expect("1列以上ある");
        if *widest <= 4 {
            break;
        }
        *widest -= 1;
    }
    let mut out = vec![];
    for (n, row) in table.rows.into_iter().enumerate() {
        let cells: Vec<Vec<Vec<Piece>>> = (0..count)
            .map(|i| wrap(row.get(i).map_or(&[][..], |c| c), widths[i]))
            .collect();
        let height = cells.iter().map(Vec::len).max().unwrap_or(0);
        for y in 0..height {
            let mut line = vec![];
            for (cell, &width) in cells.iter().zip(&widths) {
                let mut used = 0;
                for piece in cell.get(y).into_iter().flatten() {
                    used += piece.width();
                    let mut piece = piece.clone();
                    if n == 0 {
                        piece.style = piece.style.add_modifier(Modifier::BOLD);
                    }
                    line.push(piece);
                }
                let pad = (width + COLUMN_GAP).saturating_sub(used);
                line.push(Piece::new(" ".repeat(pad), Style::new()));
            }
            out.push(line);
        }
        if n == 0 {
            let width = widths.iter().sum::<usize>() + COLUMN_GAP * (count - 1);
            out.push(vec![Piece::new("─".repeat(width), theme::fg(DIM))]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str, width: usize) -> Vec<String> {
        let rows = render(text, width).rows;
        rows.iter()
            .map(|r| r.text().trim_end().to_string())
            .collect()
    }

    #[test]
    fn blocks_are_separated_and_lists_are_tight() {
        let text = "# 題\n\n本文\n\n- a\n  - b\n- [x] c\n\n1. x\n2. y\n\n> 引用\n";
        assert_eq!(
            lines(text, 40),
            [
                "題",
                "",
                "本文",
                "",
                "• a",
                "  • b",
                "• ☑ c",
                "",
                "1. x",
                "2. y",
                "",
                "│ 引用"
            ]
        );
    }

    #[test]
    fn japanese_wraps_by_width_and_keeps_punctuation() {
        assert_eq!(lines("あいうえお。かき", 10), ["あいうえ", "お。かき"]);
        assert_eq!(lines("- あいうえおか", 10), ["• あいうえ", "  おか"]);
        assert_eq!(lines("aa bbbb cc", 8), ["aa bbbb", "cc"]);
        assert_eq!(lines("abcdefghijkl", 8), ["abcdefgh", "ijkl"]);
        assert!(render("aa bbbb cc", 8).rows[1].wrapped);
    }

    #[test]
    fn nothing_is_wider_than_the_pane() {
        let text = "長い見出し\n===\n\n| 列の名前 | とても長い説明の列 |\n|---|---|\n| a | あいうえおかきくけこさしすせそ |\n\n```\nlet 長い変数 = 1234567890;\n```\n- - - あいうえおかきくけこ\n";
        for width in [12, 20, 33] {
            for row in lines(text, width) {
                assert!(row.width() <= width, "{width}: {row:?}");
            }
        }
    }

    #[test]
    fn links_and_headings_can_be_found() {
        let r = render("a [行く](#先) b\n\n### 先\n\n本文", 40);
        assert_eq!(r.links, ["#先"]);
        let linked = r.rows[0].pieces.iter().find(|p| p.link.is_some());
        assert_eq!(linked.unwrap().text, "行く");
        assert_eq!(r.headings, [("先".to_string(), 2)]);
        assert_eq!(r.rows[2].text(), "先");
    }

    #[test]
    fn html_and_control_characters_are_shown_as_text() {
        assert_eq!(lines("<script>x</script>", 40), ["<script>x</script>"]);
        assert!(!lines("a\x1b[2Jb", 40)[0].contains('\x1b'));
    }

    #[test]
    fn sections_ignore_headings_in_code() {
        let text = "前\n\n## 一\n\n```\n## 違う\n```\n\n## 二 `x`\nb\n";
        let got = sections(text);
        let titles: Vec<_> = got.iter().map(|(t, _)| t.as_deref()).collect();
        assert_eq!(titles, [None, Some("一"), Some("二 x")]);
        assert!(got[1].1.contains("## 違う"));
        assert_eq!(got[2].1.trim(), "b");
        assert_eq!(sections("").len(), 1);
    }
}
