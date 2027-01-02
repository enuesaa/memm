//! メニューの下に見せる文書。プロジェクト直下の Markdown を読むだけで、書き込まない。
//!
//! 選んだり開いたりしなくても読めるように、全部のファイルを畳まずに出す。
//! 左に README と ARTIFACT の要点、右に ARTIFACT の続きと残りの枠を置き、README から順に送る。狭ければ、縦に並べる。

use super::markdown::{self, Piece, Row};
use crate::frontmatter;
use crate::term::plain;
use crate::theme::{self, ACCENT, DIM, HEADING, TEXT};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::MouseEvent;
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;
use ratatui::text::Span;
use ratatui::widgets::Widget;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const README: &str = "README.md";
const ARTIFACT: &str = "ARTIFACT.md";
const NOTE: &str = "NOTE.md";
const TIMELINE: &str = "TIMELINE.md";
/// リンク。(書かれているファイル, リンク先)
type Link = (String, String);

/// 文書の側だけでは済まない操作。
#[derive(Debug, PartialEq)]
pub enum Effect {
    Copy(String),
    /// http か https の URL
    Browse(String),
    /// 文書をブラウザで開く
    Open,
}

/// 見出しの位置。リンクで移るのに使う。ファイルの先頭は、見出しを空にする。
struct Spot {
    file: String,
    title: String,
    row: usize,
}

/// 縦に送って見る1枚。
#[derive(Default)]
struct Sheet {
    rows: Vec<Row>,
    links: Vec<Link>,
    spots: Vec<Spot>,
    /// 左に移した要点の行。押すと、文書をブラウザで開く
    summary: Range<usize>,
    offset: usize,
    /// 選んでいる文字の範囲。(行, 桁)の始点と終点
    selected: Option<((usize, usize), (usize, usize))>,
}

impl Sheet {
    fn blank(&mut self, count: usize) {
        self.rows.extend((0..count).map(|_| Row::default()));
    }

    /// 同じ枠に入れるファイルの境目。名前と、その右に延ばした線。最初のファイルの名前は、枠に付ける。
    fn title(&mut self, file: &str, width: usize) {
        let first = self.rows.is_empty();
        if !first {
            self.blank(2);
        }
        self.spots.push(Spot {
            file: file.to_string(),
            title: String::new(),
            row: self.rows.len(),
        });
        if first {
            return;
        }
        let name = label(file) + " ";
        let rest = width.saturating_sub(name.width());
        self.rows.push(Row {
            pieces: vec![
                Piece::new(name, theme::bold(TEXT)),
                Piece::new("─".repeat(rest), theme::fg(DIM)),
            ],
            wrapped: false,
        });
        self.blank(1);
    }

    fn markdown(&mut self, file: &str, text: &str, width: usize) {
        let rendered = markdown::render(text, width);
        let (row, link) = (self.rows.len(), self.links.len());
        let spot = |(title, at)| Spot {
            file: file.to_string(),
            title,
            row: row + at,
        };
        self.spots.extend(rendered.headings.into_iter().map(spot));
        let links = rendered.links.into_iter();
        self.links
            .extend(links.map(|href| (file.to_string(), href)));
        self.rows.extend(rendered.rows.into_iter().map(|mut row| {
            for piece in &mut row.pieces {
                piece.link = piece.link.map(|i| i + link);
            }
            row
        }));
    }

    fn scroll(&mut self, rows: isize, height: usize) {
        self.offset = self.offset.saturating_add_signed(rows);
        self.clamp(height);
    }

    fn clamp(&mut self, height: usize) {
        self.offset = self.offset.min(self.rows.len().saturating_sub(height));
    }

    fn link_at(&self, (row, col): (usize, usize)) -> Option<usize> {
        let mut x = 0;
        for piece in &self.rows.get(row)?.pieces {
            x += piece.width();
            if col < x {
                return piece.link;
            }
        }
        None
    }

    fn range(&self) -> Option<((usize, usize), (usize, usize))> {
        self.selected.map(|(a, b)| (a.min(b), a.max(b)))
    }

    /// 選んだ文字。折り返しただけの行は、つなげる。
    fn selected_text(&self) -> String {
        let Some((from, to)) = self.range() else {
            return String::new();
        };
        let mut out = String::new();
        for (y, row) in self.rows.iter().enumerate().take(to.0 + 1).skip(from.0) {
            let (mut x, mut line) = (0, String::new());
            for c in row.text().chars() {
                let after = y > from.0 || x + c.width().unwrap_or(0) > from.1;
                if after && (y < to.0 || x <= to.1) {
                    line.push(c);
                }
                x += c.width().unwrap_or(0);
            }
            if y > from.0 && row.wrapped {
                out.push_str(line.trim_start());
            } else {
                if y > from.0 {
                    out.truncate(out.trim_end_matches(' ').len());
                    out.push('\n');
                }
                out.push_str(&line);
            }
        }
        out.trim_end().to_string()
    }

    /// `chosen` なら、要点を操作しているところの色にする。
    fn render(&self, chosen: bool, area: Rect, buf: &mut Buffer) {
        let range = self.range();
        let rows = self.rows.iter().enumerate().skip(self.offset);
        for ((n, row), y) in rows.zip(area.y..area.bottom()) {
            let mut x = area.x;
            for piece in &row.pieces {
                let left = area.right().saturating_sub(x) as usize;
                let style = match chosen && self.summary.contains(&n) {
                    true => piece.style.fg(ACCENT),
                    false => piece.style,
                };
                (x, _) = buf.set_stringn(x, y, &piece.text, left, style);
            }
            if let Some((from, to)) = range
                && (from.0..=to.0).contains(&n)
            {
                let start = if n == from.0 { from.1 as u16 } else { 0 };
                let end = if n == to.0 { to.1 as u16 + 1 } else { u16::MAX };
                for x in start..end.min(x.saturating_sub(area.x)) {
                    let cell = &mut buf[(area.x + x, y)];
                    cell.set_style(cell.style().add_modifier(Modifier::REVERSED));
                }
            }
        }
    }
}

/// 枠1つ。
#[derive(Default)]
struct Pane {
    /// 枠の名前。最初のファイルのもの
    name: String,
    sheet: Sheet,
    /// 枠の位置と大きさ
    frame: Rect,
    /// 枠の線を引かない
    plain: bool,
}

/// 枠の中で、文書を出すところ。線を引かないときは、左の端から出す。
fn inner(frame: Rect, plain: bool) -> Rect {
    let area = super::docs_inner(frame);
    let indent = if plain { area.x - frame.x } else { 0 };
    Rect {
        x: area.x - indent,
        width: area.width + indent,
        ..area
    }
}

impl Pane {
    fn area(&self) -> Rect {
        inner(self.frame, self.plain)
    }

    fn height(&self) -> usize {
        self.area().height as usize
    }

    fn scroll(&mut self, rows: isize) {
        self.sheet.scroll(rows, self.height());
    }

    fn at_end(&self) -> bool {
        self.sheet.offset + self.height() >= self.sheet.rows.len()
    }

    /// 今見ているところを表す棒の (上の端, 長さ)。端に着くのは、本当に端まで送ったときだけ。
    fn thumb(&self) -> Option<(usize, usize)> {
        let (rows, height) = (self.sheet.rows.len(), self.height());
        let hidden = rows.checked_sub(height).filter(|hidden| *hidden > 0)?;
        let len = (height * height / rows).max(1);
        let room = height.saturating_sub(len);
        let top = (self.sheet.offset * room).div_ceil(hidden);
        // 先頭では切り上げても 0。最後の手前では、下の端に着けない
        let last = match self.at_end() {
            true => room,
            false => room.saturating_sub(1),
        };
        Some((top.min(last), len))
    }

    fn render(&self, chosen: bool, buf: &mut Buffer) {
        let mut border = super::border(DIM);
        // いつもの3つは、置き場所と中身で分かるので名前を出さない
        if ![README, ARTIFACT, NOTE].map(label).contains(&self.name) {
            border = border.title(Span::styled(format!(" {} ", self.name), theme::fg(DIM)));
        }
        if !self.plain {
            border.render(self.frame, buf);
        }
        let area = self.area();
        self.sheet.render(chosen, area, buf);
        let bar = Rect {
            x: self.frame.right().saturating_sub(2),
            width: 1,
            ..area
        };
        if let Some((top, len)) = self.thumb() {
            for at in bar.intersection(buf.area).positions().skip(top).take(len) {
                buf[at].set_symbol("▐").set_style(theme::fg(DIM));
            }
        }
    }
}

/// 枠を分けるのに要る高さ。足りなければ、1つの枠にまとめる
const SPLIT: u16 = 18;

/// 左右に分けるのに要る幅。足りなければ、縦に並べる
const COLUMNS: u16 = 90;
/// 広い端末でも、これより広げない。1行が長いと、目で追いにくい
pub const MAX_WIDTH: u16 = 116;
/// 左右の枠の間
const GAP: u16 = 2;

/// README を置く左と、残りを置く右に分ける。
fn columns(area: Rect) -> (Rect, Rect) {
    let width = area.width * 3 / 10;
    let left = Rect { width, ..area };
    let right = Rect {
        x: left.right() + GAP,
        width: area.width.saturating_sub(width + GAP),
        ..area
    };
    (left, right)
}

/// 枠の高さを決める。`rows` は中身の行数。主に読む `main` を広く取り、残りは中身に合わせる。
fn heights(rows: &[usize], main: usize, total: u16) -> Vec<u16> {
    let border = 2;
    let cap = (total / 5).max(3);
    let want = |rows: usize| {
        u16::try_from(rows)
            .unwrap_or(u16::MAX)
            .saturating_add(border)
    };
    let mut heights: Vec<u16> = rows.iter().map(|r| want(*r).min(cap)).collect();
    let others = |heights: &[u16]| heights.iter().sum::<u16>() - heights[main];
    // 主な枠が余るなら、ほかの枠に回す
    let mut spare = total.saturating_sub(others(&heights) + want(rows[main]).min(total));
    for i in (0..rows.len()).filter(|i| *i != main) {
        let more = (want(rows[i]) - heights[i]).min(spare);
        heights[i] += more;
        spare -= more;
    }
    heights[main] = total.saturating_sub(others(&heights));
    heights
}

pub struct Docs {
    dir: PathBuf,
    /// (名前, 更新時刻)
    files: Vec<(String, u128)>,
    texts: BTreeMap<String, String>,
    panes: Vec<Pane>,
    /// 今送っている枠
    active: usize,
    /// 枠を並べる場所
    area: Rect,
}

impl Docs {
    pub fn new(dir: &Path) -> Docs {
        let mut docs = Docs {
            dir: dir.to_path_buf(),
            files: vec![],
            texts: BTreeMap::new(),
            panes: vec![],
            active: 0,
            area: Rect::default(),
        };
        docs.refresh();
        docs
    }

    /// ファイルが変わっていれば読み直す。
    pub fn refresh(&mut self) -> bool {
        let files = md_files(&self.dir);
        if files == self.files {
            return false;
        }
        let read = |name: &String| {
            let bytes = std::fs::read(self.dir.join(name)).ok()?;
            Some((name.clone(), String::from_utf8_lossy(&bytes).into_owned()))
        };
        self.texts = files.iter().filter_map(|(name, _)| read(name)).collect();
        self.files = files;
        self.lay_out();
        true
    }

    /// 見せるファイル。見出しだけのものは、まだ何もないので出さない。履歴は、ブラウザの画面だけに出す。
    fn names(&self) -> impl Iterator<Item = &str> {
        let shown = |name: &&str| {
            if *name == TIMELINE {
                return false;
            }
            let text = self.texts.get(*name);
            text.is_some_and(|t| frontmatter::first_body_line(t).is_some())
        };
        self.files.iter().map(|(n, _)| n.as_str()).filter(shown)
    }

    pub fn resize(&mut self, area: Rect) {
        if self.area != area {
            self.area = area;
            self.lay_out();
        }
    }

    fn lay_out(&mut self) {
        if super::docs_inner(self.area).width == 0 {
            return;
        }
        let names: Vec<&str> = self.names().collect();
        let (readme, rest): (Vec<&str>, Vec<&str>) = names.iter().partition(|n| **n == README);
        let mut panes = if self.wide() {
            let (left, right) = columns(self.area);
            // 左は線を引かず、中身の分だけの高さにする
            let mut panes = self.stack(&readme, left, true);
            if let Some((summary, _)) = self.summary() {
                let width = inner(left, true).width as usize;
                let sheet = &mut panes[0].sheet;
                sheet.blank(1);
                let start = sheet.rows.len();
                sheet.markdown(ARTIFACT, summary, width.saturating_sub(2));
                // 要点だと分かるように、頭に印を付ける。続きの行は字下げする
                for (i, row) in sheet.rows[start..].iter_mut().enumerate() {
                    let mark = if i == 0 { "✓ " } else { "  " };
                    let mark = Piece::new(mark.to_string(), theme::bold(HEADING));
                    row.pieces.insert(0, mark);
                }
                sheet.summary = start..sheet.rows.len();
            }
            let rows = u16::try_from(panes[0].sheet.rows.len()).unwrap_or(u16::MAX);
            panes[0].frame.height = rows.saturating_add(2).min(left.height);
            panes.extend(self.stack(&rest, right, false));
            panes
        } else {
            self.stack(&names, self.area, false)
        };
        for pane in &mut panes {
            // 見ていた位置を残す
            let old = self.panes.iter().find(|old| old.name == pane.name);
            pane.sheet.offset = old.map_or(0, |old| old.sheet.offset);
            pane.scroll(0);
        }
        self.active = self.active.min(panes.len() - 1);
        self.panes = panes;
    }

    /// 左右に分けるか。片方に出すものがなければ、分けない。
    fn wide(&self) -> bool {
        let has = |readme: bool| self.names().any(|n| (n == README) == readme);
        self.area.width >= COLUMNS && has(true) && has(false)
    }

    /// 枠に分けて、`area` に縦に並べる。
    fn stack(&self, names: &[&str], area: Rect, plain: bool) -> Vec<Pane> {
        let width = inner(area, plain).width as usize;
        let split = area.height >= SPLIT;
        let group = |name: &str| match name {
            _ if !split => 0,
            README => 0,
            ARTIFACT => 1,
            _ => 2,
        };
        let mut panes: Vec<Pane> = vec![];
        for files in names.chunk_by(|a, b| group(a) == group(b)) {
            let mut sheet = Sheet::default();
            for name in files {
                sheet.title(name, width);
                self.file(&mut sheet, name, width);
            }
            panes.push(Pane {
                name: label(files[0]),
                sheet,
                frame: area,
                plain,
            });
        }
        if panes.is_empty() {
            panes.push(Pane {
                name: label(README),
                frame: area,
                ..Pane::default()
            });
        }
        let rows: Vec<usize> = panes.iter().map(|p| p.sheet.rows.len()).collect();
        let main = panes.iter().position(|p| p.name == label(ARTIFACT));
        let heights = heights(&rows, main.unwrap_or(panes.len() - 1), area.height);
        let mut y = area.y;
        for (pane, height) in panes.iter_mut().zip(heights) {
            pane.frame = Rect { y, height, ..area };
            y += height;
        }
        panes
    }

    fn file(&self, sheet: &mut Sheet, name: &str, width: usize) {
        if name == ARTIFACT
            && self.wide()
            && let Some((_, rest)) = self.summary()
        {
            return sheet.markdown(name, rest, width);
        }
        sheet.markdown(name, self.body(name), width);
    }

    /// ARTIFACT の最初の見出しより前にある要点と、その続き。どちらかがなければ分けない。
    fn summary(&self) -> Option<(&str, &str)> {
        let body = self.body(ARTIFACT).trim_start();
        if body.starts_with("## ") || body.starts_with("# ") {
            return None;
        }
        let next = ["\n## ", "\n# "]
            .iter()
            .filter_map(|h| body.find(h))
            .min()?;
        let (summary, rest) = body.split_at(next + 1);
        frontmatter::first_body_line(rest).map(|_| (summary, rest))
    }

    /// 見せる本文。frontmatter と、分かりきった見出しは除く。
    fn body(&self, name: &str) -> &str {
        let text = self.texts.get(name).map_or("", String::as_str);
        // 見出しが、メニューにあるプロジェクトの名前や、ファイルの名前と同じなら繰り返さない
        let project = self.dir.file_name().unwrap_or_default().to_string_lossy();
        let label = match name {
            README => &project,
            _ => name.strip_suffix(".md").unwrap_or(name),
        };
        without_title(frontmatter::split(text).1, label)
    }

    /// 今の枠から送る。端まで来ていれば、隣の枠に移って送る。収まっている枠は飛ばす。
    fn next(&self, forward: bool) -> Option<usize> {
        let mut all = 0..self.panes.len();
        match forward {
            true => all.find(|i| *i >= self.active && !self.panes[*i].at_end()),
            false => all.rfind(|i| *i <= self.active && self.panes[*i].sheet.offset > 0),
        }
    }

    pub fn scroll(&mut self, rows: isize) {
        if let Some(next) = self.next(rows > 0) {
            self.active = next;
            self.panes[next].scroll(rows);
        }
    }

    /// 1画面分送る。前の画面の最後の行は残す。
    pub fn turn(&mut self, forward: bool) {
        if let Some(next) = self.next(forward) {
            let rows = self.panes[next].height().saturating_sub(2).max(1) as isize;
            self.scroll(if forward { rows } else { -rows });
        }
    }

    /// 全部の枠を、先頭か最後まで送る。
    pub fn jump(&mut self, end: bool) {
        for pane in &mut self.panes {
            pane.scroll(if end { isize::MAX } else { isize::MIN });
        }
        self.active = if end {
            self.panes.len().saturating_sub(1)
        } else {
            0
        };
    }

    fn press(&mut self, link: usize) -> Option<Effect> {
        let (file, href) = self.panes[self.active].sheet.links.get(link)?.clone();
        if href.starts_with("https://") || href.starts_with("http://") {
            return Some(Effect::Browse(href));
        }
        self.follow(&file, &href);
        None
    }

    /// 文書の中の見出しや、ほかの文書へ移る。
    fn follow(&mut self, from: &str, href: &str) {
        let href = percent_decode(href);
        let href = href.strip_prefix("./").unwrap_or(&href);
        let (file, title) = href.split_once('#').unwrap_or((href, ""));
        let file = if file.is_empty() { from } else { file };
        for (i, pane) in self.panes.iter_mut().enumerate() {
            let mut spots = pane.sheet.spots.iter();
            if let Some(spot) = spots.find(|s| s.file == file && bare(&s.title) == bare(title)) {
                pane.sheet.offset = spot.row;
                pane.scroll(0);
                self.active = i;
                return;
            }
        }
    }

    fn pane_at(&self, mouse: &MouseEvent) -> Option<usize> {
        let at = Position::new(mouse.column, mouse.row);
        self.panes.iter().position(|p| p.frame.contains(at))
    }

    /// 指している枠を送る。
    pub fn wheel(&mut self, mouse: &MouseEvent, rows: isize) {
        if let Some(i) = self.pane_at(mouse) {
            self.active = i;
            self.panes[i].scroll(rows);
        }
    }

    pub fn mouse_down(&mut self, mouse: &MouseEvent) {
        for pane in &mut self.panes {
            pane.sheet.selected = None;
        }
        if let Some(i) = self.pane_at(mouse) {
            self.active = i;
            let pane = &mut self.panes[i];
            let at = super::inside(mouse, pane.area());
            let at = (pane.sheet.offset + at.1 as usize, at.0 as usize);
            pane.sheet.selected = Some((at, at));
        }
    }

    pub fn mouse_drag(&mut self, mouse: &MouseEvent) {
        let Some(pane) = self.panes.get_mut(self.active) else {
            return;
        };
        if pane.sheet.selected.is_none() {
            return;
        }
        let at = super::inside(mouse, pane.area());
        // 端まで来たら送りながら選ぶ
        if at.1 == 0 {
            pane.scroll(-1);
        } else if at.1 as usize + 1 >= pane.height() {
            pane.scroll(1);
        }
        let at = (pane.sheet.offset + at.1 as usize, at.0 as usize);
        if let Some((_, end)) = &mut pane.sheet.selected {
            *end = at;
        }
    }

    /// 動かさずに離したら押したことに、動かしていたら選んだ文字のコピーにする。
    pub fn mouse_up(&mut self) -> Option<Effect> {
        let sheet = &mut self.panes.get_mut(self.active)?.sheet;
        let (from, to) = sheet.selected?;
        if from != to {
            let text = sheet.selected_text();
            return (!text.is_empty()).then_some(Effect::Copy(text));
        }
        sheet.selected = None;
        match sheet.link_at(from) {
            Some(link) => self.press(link),
            None => sheet.summary.contains(&from.0).then_some(Effect::Open),
        }
    }

    /// `chosen` は、Enter で文書をブラウザに開けるとき。
    pub fn render(&self, chosen: bool, buf: &mut Buffer) {
        for pane in &self.panes {
            pane.render(chosen, buf);
        }
    }
}

fn label(file: &str) -> String {
    plain(file.strip_suffix(".md").unwrap_or(file))
}

/// プロジェクト直下の .md(通常のファイルだけ。シンボリックリンクは除く)。
/// README, ARTIFACT, NOTE を先に、残りは名前順。
fn md_files(dir: &Path) -> Vec<(String, u128)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut files: Vec<(String, u128)> = rd
        .flatten()
        .filter_map(|e| {
            let meta = std::fs::symlink_metadata(e.path()).ok()?;
            let name = e.file_name().into_string().ok()?;
            let is_md = name.to_ascii_lowercase().ends_with(".md") && !name.starts_with('.');
            if !meta.is_file() || !is_md {
                return None;
            }
            let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some((name, modified.as_nanos()))
        })
        .collect();
    let rank = |n: &str| {
        let order = [README, ARTIFACT, NOTE];
        order.iter().position(|o| *o == n).unwrap_or(order.len())
    };
    files.sort_by(|(a, _), (b, _)| rank(a).cmp(&rank(b)).then(a.cmp(b)));
    files
}

fn without_title<'a>(body: &'a str, label: &str) -> &'a str {
    let body = body.trim_start();
    let (first, rest) = body.split_once('\n').unwrap_or((body, ""));
    let same = first.strip_prefix("# ").is_some_and(|t| t.trim() == label);
    if same { rest } else { body }
}

/// 見出しを比べるために、空白や記号の違いをなくす。
fn bare(title: &str) -> String {
    let kept = title.chars().filter(|c| c.is_alphanumeric());
    kept.flat_map(char::to_lowercase).collect()
}

fn percent_decode(s: &str) -> String {
    let mut out = vec![];
    let mut rest = s.as_bytes();
    while let [first, tail @ ..] = rest {
        let hex = tail.get(..2).and_then(|h| std::str::from_utf8(h).ok());
        let byte = hex.and_then(|h| u8::from_str_radix(h, 16).ok());
        match (first, byte) {
            (b'%', Some(byte)) => {
                out.push(byte);
                rest = &tail[2..];
            }
            _ => {
                out.push(*first);
                rest = tail;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn project(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("memm-docs-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let write = |name: &str, text: &str| fs::write(d.join(name), text).unwrap();
        write(
            "README.md",
            "---\ngoal: \"決める\"\nfiles:\n  README.md: 人間用\n---\n\n# p\n\n指示です\n",
        );
        write(
            "ARTIFACT.md",
            "# ARTIFACT\n\n- [上げる](#決定-事項)\n- [外](https://example.com)\n\n## 決定 事項\n\n詳しい話\n\n### 小見出し\n\n中身\n",
        );
        write("NOTE.md", "# NOTE\n\n[続き](メモ.md)\n");
        write("TIMELINE.md", "# TIMELINE\n\n- 1日目\n- 2日目\n");
        write("メモ.md", "日本語\n");
        write("空.md", "# 空\n");
        write("secret.txt", "himitsu");
        Dir(d)
    }

    /// 中身が40桁になる幅で開く。
    fn open(dir: &Dir, height: u16) -> Docs {
        let mut docs = Docs::new(&dir.0);
        docs.resize(Rect::new(0, 0, 46, height));
        docs
    }

    fn text(docs: &Docs) -> String {
        let rows = docs.panes.iter().flat_map(|p| &p.sheet.rows);
        rows.map(|r| r.text() + "\n").collect()
    }

    fn top(docs: &Docs) -> String {
        let sheet = &docs.panes[docs.active].sheet;
        sheet.rows[sheet.offset].text()
    }

    fn mouse(column: u16, row: u16) -> MouseEvent {
        use ratatui::crossterm::event::{KeyModifiers, MouseEventKind};
        MouseEvent {
            kind: MouseEventKind::Moved,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn click(docs: &mut Docs, label: &str) -> Option<Effect> {
        let has = |p: &Pane| p.sheet.rows.iter().position(|r| r.text().contains(label));
        let found = docs
            .panes
            .iter_mut()
            .find_map(|p| has(p).map(|row| (p, row)));
        let (pane, row) = found.unwrap();
        // 見えるところまで送る
        pane.sheet.offset = row;
        pane.scroll(0);
        let before = pane.sheet.rows[row].text();
        let col = before[..before.find(label).unwrap()].width() as u16;
        let area = pane.area();
        let at = mouse(area.x + col, area.y + (row - pane.sheet.offset) as u16);
        docs.mouse_down(&at);
        docs.mouse_up()
    }

    #[test]
    fn files_with_content_are_listed_in_order() {
        let dir = project("order");
        std::os::unix::fs::symlink(dir.0.join("secret.txt"), dir.0.join("link.md")).unwrap();
        let docs = open(&dir, 50);
        let names: Vec<_> = docs.names().collect();
        assert_eq!(names, [README, ARTIFACT, NOTE, "メモ.md"]);
    }

    #[test]
    fn files_are_shown_in_three_frames() {
        let dir = project("page");
        let docs = open(&dir, 50);
        let names: Vec<_> = docs.panes.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["README", "ARTIFACT", "NOTE"]);
        let shown = text(&docs);
        assert!(shown.starts_with("p\n指示です\n• 上げる\n"), "{shown}");
        for part in ["詳しい話", "日本語", "メモ ─"] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        assert!(!shown.contains("goal") && !shown.contains("himitsu") && !shown.contains("日目"));
        // 隙間なく並べる。低ければ1つにまとめる
        let total: u16 = docs.panes.iter().map(|p| p.frame.height).sum();
        assert_eq!(total, 50);
        assert_eq!(open(&dir, SPLIT - 1).panes.len(), 1);
        fs::remove_file(dir.0.join(README)).unwrap();
        assert_eq!(open(&dir, 50).panes.len(), 2);
    }

    #[test]
    fn readme_is_on_the_left_when_wide() {
        let dir = project("columns");
        let mut docs = Docs::new(&dir.0);
        docs.resize(Rect::new(10, 2, 100, 40));
        let frames: Vec<_> = docs.panes.iter().map(|p| p.frame).collect();
        // README の2行、空き1行、要点の2行に、上下の空きを入れて7行
        assert_eq!(frames[0], Rect::new(10, 2, 30, 7));
        let rows = |i: usize| -> Vec<String> {
            let rows = docs.panes[i].sheet.rows.iter();
            rows.map(Row::text).collect()
        };
        assert!(rows(0)[3].starts_with("✓ • 上げる") && rows(0)[4].starts_with("  • 外"));
        assert_eq!(rows(1)[0], "決定 事項");
        // 線がないので、左の端から出す。1行目の高さは右と揃える
        assert_eq!(docs.panes[0].area(), Rect::new(10, 3, 27, 5));
        assert_eq!(docs.panes[1].area().y, 3);
        assert_eq!((frames[1].x, frames[1].y, frames[1].width), (42, 2, 68));
        assert_eq!((frames[2].x, frames[2].bottom()), (42, 42));
        // 要点を押すと、文書を開く。中のリンクは、そのまま使える
        assert_eq!(click(&mut docs, "✓"), Some(Effect::Open));
        assert_eq!(click(&mut docs, "指示です"), None);
        let url = "https://example.com".to_string();
        assert_eq!(click(&mut docs, "外"), Some(Effect::Browse(url)));
        // 低くても、README は左のまま
        docs.resize(Rect::new(10, 2, 100, SPLIT - 1));
        assert_eq!(docs.panes.len(), 2);
        // 要点しかなければ、右に残す
        fs::write(dir.0.join(ARTIFACT), "# ARTIFACT\n\nまだない\n").unwrap();
        docs.refresh();
        assert_eq!(docs.panes[1].sheet.rows[0].text(), "まだない");
        // 見出しから始まっていれば、要点はない
        fs::write(dir.0.join(ARTIFACT), "## 一\n\nあ\n\n## 二\n\nい\n").unwrap();
        docs.refresh();
        assert!(docs.panes[0].sheet.summary.is_empty());
        assert_eq!(docs.panes[1].sheet.rows[0].text(), "一");
        // 片方しかなければ分けない
        fs::remove_file(dir.0.join(README)).unwrap();
        docs.refresh();
        assert_eq!(docs.panes[0].frame.width, 100);
    }

    #[test]
    fn the_main_frame_gets_the_most_room() {
        assert_eq!(heights(&[1, 90, 30], 1, 40), [3, 29, 8]);
        // 余っていれば、ほかの枠に回す
        assert_eq!(heights(&[1, 10, 30], 1, 40), [3, 12, 25]);
        assert_eq!(heights(&[1, 2, 3], 1, 40), [3, 32, 5]);
        assert_eq!(heights(&[0], 0, 1), [1]);
    }

    #[test]
    fn scrolling_goes_from_frame_to_frame() {
        let dir = project("chain");
        let lines = |n: usize| "あ\n\n".repeat(n);
        fs::write(dir.0.join(README), lines(10)).unwrap();
        fs::write(dir.0.join(ARTIFACT), lines(30)).unwrap();
        fs::write(dir.0.join(NOTE), "1行\n").unwrap();
        for name in [TIMELINE, "メモ.md"] {
            fs::remove_file(dir.0.join(name)).unwrap();
        }
        let mut docs = open(&dir, 30);
        let mut seen = vec![];
        while docs.next(true).is_some() {
            docs.scroll(3);
            seen.push(docs.active);
        }
        // 収まっている NOTE には移らない
        assert!(seen.is_sorted() && seen[0] == 0 && seen.last() == Some(&1));
        assert!(docs.panes.iter().all(Pane::at_end));
        docs.scroll(-3);
        assert!(docs.active == 1 && !docs.panes[1].at_end() && docs.panes[0].at_end());
        docs.jump(false);
        assert!(docs.active == 0 && docs.panes.iter().all(|p| p.sheet.offset == 0));
    }

    #[test]
    fn the_bar_touches_an_end_only_at_the_end() {
        let dir = project("bar");
        let mut docs = open(&dir, 10);
        let end = |docs: &Docs| docs.panes[0].thumb().map(|(top, len)| top + len);
        assert_eq!(docs.panes[0].thumb().unwrap().0, 0);
        docs.scroll(1);
        assert!(docs.panes[0].thumb().unwrap().0 > 0);
        docs.jump(true);
        assert_eq!(end(&docs), Some(8));
        docs.scroll(-1);
        assert!(end(&docs) < Some(8));
        // 収まっていれば出さない
        assert_eq!(open(&dir, 200).panes[0].thumb(), None);
    }

    #[test]
    fn links_move_to_the_heading_or_file() {
        let dir = project("links");
        let mut docs = open(&dir, 7);
        assert_eq!(click(&mut docs, "上げる"), None);
        assert_eq!(top(&docs), "決定 事項");
        docs.follow(ARTIFACT, "#小見出し");
        assert_eq!(top(&docs), "小見出し");
        docs.follow(ARTIFACT, "NOTE.md");
        assert!(top(&docs).starts_with("NOTE ─"));
        // 見せていないファイルには移らない
        docs.follow(NOTE, "../secret.txt");
        docs.follow(NOTE, "secret.txt");
        assert!(top(&docs).starts_with("NOTE ─"));
        docs.follow(NOTE, "%E3%83%A1%E3%83%A2.md");
        assert!(!top(&docs).starts_with("NOTE ─"));
        // ほかの枠にも移る
        let mut docs = open(&dir, 50);
        docs.follow(ARTIFACT, "NOTE.md");
        assert_eq!(docs.active, 2);
    }

    #[test]
    fn web_links_are_left_to_the_browser() {
        let dir = project("web");
        let mut docs = open(&dir, 50);
        let url = "https://example.com".to_string();
        assert_eq!(click(&mut docs, "外"), Some(Effect::Browse(url)));
        docs.panes[1].sheet.links[0] = (NOTE.into(), "file:///etc/passwd".into());
        assert_eq!(docs.press(0), None);
    }

    #[test]
    fn the_view_is_kept_when_files_change() {
        let dir = project("change");
        let mut docs = open(&dir, 6);
        click(&mut docs, "上げる");
        let offset = docs.panes[0].sheet.offset;
        assert!(offset > 0 && !docs.refresh());
        fs::write(dir.0.join("NOTE.md"), "書き足した").unwrap();
        fs::write(dir.0.join("追加.md"), "x").unwrap();
        assert!(docs.refresh());
        assert!(text(&docs).contains("書き足した"));
        assert_eq!(docs.panes[0].sheet.offset, offset);
    }

    #[test]
    fn dragging_copies_text_across_wrapped_lines() {
        let dir = project("drag");
        fs::write(dir.0.join(README), "aaaa bbbb cccc\n\nx\n").unwrap();
        let mut docs = Docs::new(&dir.0);
        docs.resize(Rect::new(0, 0, 16, 17));
        docs.mouse_down(&mouse(3 + 5, 1));
        docs.mouse_drag(&mouse(3, 1 + 3));
        let copied = Effect::Copy("bbbb cccc\n\nx".into());
        assert_eq!(docs.mouse_up(), Some(copied));
    }
}
