//! 左に出す文書。プロジェクト直下の Markdown を読むだけで、書き込まない。
//!
//! README を上に、ARTIFACT を `##` ごとに畳んで、NOTE を開いて続け、残りのファイルを畳む。
//! 履歴(TIMELINE)と action の返事は、文書の代わりに開く。

use super::markdown::{self, Piece, Row};
use crate::frontmatter;
use crate::term::plain;
use crate::theme::{self, ACCENT, DIM, SUB, TEXT};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use unicode_width::UnicodeWidthChar;

const README: &str = "README.md";
const ARTIFACT: &str = "ARTIFACT.md";
const NOTE: &str = "NOTE.md";
const TIMELINE: &str = "TIMELINE.md";
/// 畳まずに見せる見出し
const SUMMARY: &str = "要点";

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Fold(String),
    /// (書かれているファイル, リンク先)
    Link(String, String),
    Copy,
    Insert,
    Close,
}

/// 文書の側だけでは済まない操作。
#[derive(Debug, PartialEq)]
pub enum Effect {
    Copy(String),
    /// 相談相手の入力欄に入れる
    Insert(String),
    /// http か https の URL
    Browse(String),
}

/// 見出しか、ファイルの始まりの位置。リンクで移るのに使う。
struct Spot {
    file: String,
    title: String,
    row: usize,
    /// 畳まれていれば、その鍵
    fold: Option<String>,
}

/// 縦に送って見る1枚。
#[derive(Default)]
struct Sheet {
    rows: Vec<Row>,
    targets: Vec<Target>,
    spots: Vec<Spot>,
    offset: usize,
    /// 今選んでいる `targets` の番号
    cursor: Option<usize>,
    /// 選んでいる文字の範囲。(行, 桁)の始点と終点
    selected: Option<((usize, usize), (usize, usize))>,
}

impl Sheet {
    fn blank(&mut self, count: usize) {
        self.rows.extend((0..count).map(|_| Row::default()));
    }

    fn button(&mut self, text: &str, style: ratatui::style::Style, target: Target) -> Piece {
        self.targets.push(target);
        Piece {
            text: text.to_string(),
            style,
            link: Some(self.targets.len() - 1),
        }
    }

    /// Markdown を足す。`fold` が畳まれていれば(`shown` が false)、見出しの位置だけを覚える。
    fn markdown(&mut self, file: &str, text: &str, width: usize, fold: Option<&str>, shown: bool) {
        let rendered = markdown::render(text, width);
        let (row, link) = (self.rows.len(), self.targets.len());
        self.spots
            .extend(rendered.headings.into_iter().map(|(title, at)| Spot {
                file: file.to_string(),
                title,
                row: if shown { row + at } else { row },
                fold: fold.map(String::from),
            }));
        if !shown {
            return;
        }
        let links = rendered.links.into_iter();
        self.targets
            .extend(links.map(|href| Target::Link(file.to_string(), href)));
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

    fn row_of(&self, target: usize) -> Option<usize> {
        let has = |row: &Row| row.pieces.iter().any(|p| p.link == Some(target));
        self.rows.iter().position(has)
    }

    /// 次か前の、押せるところへ移る。画面の外にあれば、読み飛ばさないように少しずつ送る。
    /// 動けなければ false。
    fn step(&mut self, forward: bool, height: usize) -> bool {
        let before = (self.cursor, self.offset);
        let visible = self.offset..self.offset + height;
        let mut places: Vec<(usize, usize)> = (0..self.targets.len())
            .filter_map(|t| Some((self.row_of(t)?, t)))
            .collect();
        places.sort();
        let now = self
            .cursor
            .and_then(|c| places.iter().position(|(_, t)| *t == c))
            .filter(|i| visible.contains(&places[*i].0));
        let next = match (now, forward) {
            (Some(i), true) => places.get(i + 1),
            (Some(i), false) => i.checked_sub(1).and_then(|i| places.get(i)),
            (None, true) => places.iter().find(|(row, _)| visible.contains(row)),
            (None, false) => places.iter().rev().find(|(row, _)| visible.contains(row)),
        };
        match next {
            Some((row, target)) if visible.contains(row) => self.cursor = Some(*target),
            _ => self.scroll(if forward { 3 } else { -3 }, height),
        }
        (self.cursor, self.offset) != before
    }

    fn target_at(&self, (row, col): (usize, usize)) -> Option<usize> {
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

    fn render(&self, area: Rect, buf: &mut Buffer, focused: bool) {
        let range = self.range();
        let rows = self.rows.iter().enumerate().skip(self.offset);
        for ((n, row), y) in rows.zip(area.y..area.bottom()) {
            let mut x = area.x;
            for piece in &row.pieces {
                let mut style = piece.style;
                if focused && piece.link.is_some() && piece.link == self.cursor {
                    style = style.fg(ACCENT).add_modifier(Modifier::BOLD);
                }
                let left = area.right().saturating_sub(x) as usize;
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

/// 文書の代わりに開くもの。
#[derive(Clone, Debug, PartialEq)]
pub enum Over {
    Timeline,
    /// action の名前と返事
    Answer(String, String),
}

pub struct Docs {
    dir: PathBuf,
    /// (名前, 更新時刻)
    files: Vec<(String, u128)>,
    texts: BTreeMap<String, String>,
    /// 開いた見出しの鍵。文書が変わっても開いておく
    opened: BTreeSet<String>,
    main: Sheet,
    over: Option<(Over, Sheet)>,
    size: (usize, usize),
}

impl Docs {
    pub fn new(dir: &Path) -> Docs {
        let mut docs = Docs {
            dir: dir.to_path_buf(),
            files: vec![],
            texts: BTreeMap::new(),
            opened: BTreeSet::new(),
            main: Sheet::default(),
            over: None,
            size: (0, 0),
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

    pub fn resize(&mut self, area: Rect) {
        let size = (area.width as usize, area.height as usize);
        if self.size != size {
            self.size = size;
            self.lay_out();
        }
    }

    fn sheet(&mut self) -> &mut Sheet {
        match &mut self.over {
            Some((_, sheet)) => sheet,
            None => &mut self.main,
        }
    }

    fn lay_out(&mut self) {
        let (width, height) = self.size;
        if width == 0 {
            return;
        }
        let main = self.main_sheet(width);
        replace(&mut self.main, main, height);
        if let Some((over, _)) = &self.over {
            let sheet = self.over_sheet(&over.clone(), width);
            if let Some((_, old)) = &mut self.over {
                replace(old, sheet, height);
            }
        }
    }

    fn main_sheet(&self, width: usize) -> Sheet {
        let mut sheet = Sheet::default();
        for (name, _) in &self.files {
            let Some(text) = self.texts.get(name) else {
                continue;
            };
            let empty = frontmatter::first_body_line(text).is_none();
            if name == TIMELINE || name != README && empty {
                continue;
            }
            if !sheet.rows.is_empty() {
                // NOTE は、成果物と紛れないように大きく離す
                sheet.blank(if name == NOTE { 3 } else { 1 });
            }
            let label = &name[..name.len() - ".md".len()];
            let row = sheet.rows.len();
            sheet.spots.push(Spot {
                file: name.clone(),
                title: String::new(),
                row,
                fold: None,
            });
            let body = frontmatter::split(text).1;
            // ファイル名と同じ見出しは繰り返さない
            let body = without_title(body, label);
            match name.as_str() {
                README => {
                    sheet.markdown(name, body, width, None, true);
                    let meta = readme_meta(text);
                    if !meta.is_empty() {
                        sheet.blank(1);
                    }
                    for line in meta {
                        let piece = Piece::new(plain(line), theme::fg(SUB));
                        let lines = markdown::wrap(&[piece], width);
                        sheet
                            .rows
                            .extend(lines.into_iter().enumerate().map(|(i, pieces)| Row {
                                pieces,
                                wrapped: i > 0,
                            }));
                    }
                }
                ARTIFACT => self.artifact(&mut sheet, body, width),
                NOTE => {
                    let title = Piece::new(label, theme::bold(TEXT));
                    sheet.rows.push(Row::of(title));
                    sheet.blank(1);
                    sheet.markdown(name, body, width, None, true);
                }
                _ => self.fold(&mut sheet, name, label, name, body, width),
            }
        }
        sheet
    }

    /// 一気に全部を見せないように、`##` ごとに畳む。要点だけは開いておく。
    fn artifact(&self, sheet: &mut Sheet, body: &str, width: usize) {
        for (title, text) in markdown::sections(body) {
            let Some(title) = title else {
                if !text.trim().is_empty() {
                    sheet.markdown(ARTIFACT, text, width, None, true);
                    sheet.blank(1);
                }
                continue;
            };
            if title.trim() != SUMMARY {
                let key = format!("{ARTIFACT}#{title}");
                self.fold(sheet, &key, &title, ARTIFACT, text, width);
                continue;
            }
            sheet.spots.push(Spot {
                file: ARTIFACT.to_string(),
                title: title.clone(),
                row: sheet.rows.len(),
                fold: None,
            });
            sheet
                .rows
                .push(Row::of(Piece::new(plain(&title), theme::bold(TEXT))));
            sheet.blank(1);
            sheet.markdown(ARTIFACT, text, width, None, true);
            sheet.blank(1);
        }
    }

    fn fold(
        &self,
        sheet: &mut Sheet,
        key: &str,
        title: &str,
        file: &str,
        text: &str,
        width: usize,
    ) {
        let shown = self.opened.contains(key);
        sheet.spots.push(Spot {
            file: file.to_string(),
            title: title.to_string(),
            row: sheet.rows.len(),
            fold: Some(key.to_string()),
        });
        let mark = if shown { "▾ " } else { "▸ " };
        let head = format!("{mark}{}", plain(title));
        let head = sheet.button(&head, theme::bold(TEXT), Target::Fold(key.to_string()));
        for (i, pieces) in markdown::wrap(&[head], width).into_iter().enumerate() {
            sheet.rows.push(Row {
                pieces,
                wrapped: i > 0,
            });
        }
        if shown {
            sheet.blank(1);
        }
        sheet.markdown(file, text, width, Some(key), shown);
        if shown {
            sheet.blank(1);
        }
    }

    fn over_sheet(&self, over: &Over, width: usize) -> Sheet {
        let mut sheet = Sheet::default();
        let close = sheet.button("×", theme::fg(SUB), Target::Close);
        let gap = || Piece::new("  ", theme::fg(DIM));
        let (title, text) = match over {
            Over::Timeline => {
                let text = self.texts.get(TIMELINE).map_or("", String::as_str);
                let body = without_title(frontmatter::split(text).1, "TIMELINE");
                ("TIMELINE".to_string(), newest_first(body))
            }
            Over::Answer(name, text) => (crate::action::label(name), text.clone()),
        };
        let mut head = vec![close, gap(), Piece::new(title, theme::bold(TEXT))];
        if matches!(over, Over::Answer(..)) {
            head.push(gap());
            head.push(sheet.button("copy", theme::fg(SUB), Target::Copy));
            head.push(gap());
            head.push(sheet.button("to discuss", theme::fg(SUB), Target::Insert));
        }
        sheet.rows.push(Row {
            pieces: head,
            wrapped: false,
        });
        sheet.blank(1);
        sheet.markdown("", &text, width, None, true);
        sheet
    }

    pub fn has_timeline(&self) -> bool {
        let text = self.texts.get(TIMELINE);
        text.is_some_and(|t| frontmatter::first_body_line(t).is_some())
    }

    pub fn over(&self) -> Option<&Over> {
        self.over.as_ref().map(|(over, _)| over)
    }

    pub fn open(&mut self, over: Over) {
        let sheet = self.over_sheet(&over, self.size.0.max(1));
        self.over = Some((over, sheet));
    }

    /// 開いていたら閉じる。
    pub fn close(&mut self) -> bool {
        self.over.take().is_some()
    }

    pub fn scroll(&mut self, rows: isize) {
        let height = self.size.1;
        self.sheet().scroll(rows, height);
    }

    /// 1画面分送る。前の画面の最後の行は残す。
    pub fn page(&mut self, forward: bool) {
        let rows = self.size.1.saturating_sub(2).max(1) as isize;
        self.scroll(if forward { rows } else { -rows });
    }

    /// 動けなければ false。
    pub fn step(&mut self, forward: bool) -> bool {
        let height = self.size.1;
        self.sheet().step(forward, height)
    }

    /// 選んでいるところを押す。
    pub fn enter(&mut self) -> Option<Effect> {
        let target = self.sheet().cursor?;
        self.press(target)
    }

    /// 開いている返事の全体。
    pub fn answer(&self) -> Option<String> {
        match self.over() {
            Some(Over::Answer(_, text)) => Some(text.clone()),
            _ => None,
        }
    }

    fn press(&mut self, target: usize) -> Option<Effect> {
        match self.sheet().targets.get(target)?.clone() {
            Target::Fold(key) => {
                if !self.opened.remove(&key) {
                    self.opened.insert(key);
                }
                self.lay_out();
            }
            Target::Link(file, href) => {
                if href.starts_with("https://") || href.starts_with("http://") {
                    return Some(Effect::Browse(href));
                }
                self.follow(&file, &href);
            }
            Target::Copy => return self.answer().map(Effect::Copy),
            Target::Insert => return self.answer().map(Effect::Insert),
            Target::Close => {
                self.close();
            }
        }
        None
    }

    /// 文書の中の見出しや、ほかの文書へ移る。畳まれていれば開く。
    fn follow(&mut self, from: &str, href: &str) {
        let href = percent_decode(href);
        let href = href.strip_prefix("./").unwrap_or(&href);
        let (file, title) = href.split_once('#').unwrap_or((href, ""));
        let file = if file.is_empty() { from } else { file };
        if file == TIMELINE && self.has_timeline() {
            self.open(Over::Timeline);
            return;
        }
        let find = |spots: &[Spot]| {
            let hit = |s: &&Spot| s.file == file && bare(&s.title) == bare(title);
            spots
                .iter()
                .find(hit)
                .map(|spot| (spot.row, spot.fold.clone()))
        };
        let Some((_, fold)) = find(&self.main.spots) else {
            return;
        };
        self.over = None;
        // ファイルだけを指すリンクでも、畳まれていれば開く
        let whole = self.main.targets.contains(&Target::Fold(file.to_string()));
        let fold = fold.or_else(|| whole.then(|| file.to_string()));
        if let Some(key) = fold
            && self.opened.insert(key)
        {
            self.lay_out();
        }
        if let Some((row, _)) = find(&self.main.spots) {
            self.main.offset = row;
            self.main.clamp(self.size.1);
        }
    }

    /// マウスで押した。`at` は表示の中での (列, 行)。
    pub fn mouse_down(&mut self, at: (u16, u16)) {
        let sheet = self.sheet();
        let at = (sheet.offset + at.1 as usize, at.0 as usize);
        sheet.selected = Some((at, at));
    }

    pub fn mouse_drag(&mut self, at: (u16, u16)) {
        let height = self.size.1;
        let sheet = self.sheet();
        // 端まで来たら送りながら選ぶ
        if at.1 == 0 {
            sheet.scroll(-1, height);
        } else if at.1 as usize + 1 >= height {
            sheet.scroll(1, height);
        }
        let at = (sheet.offset + at.1 as usize, at.0 as usize);
        if let Some((_, end)) = &mut sheet.selected {
            *end = at;
        }
    }

    /// 動かさずに離したら押したことに、動かしていたら選んだ文字のコピーにする。
    pub fn mouse_up(&mut self) -> Option<Effect> {
        let sheet = self.sheet();
        let (from, to) = sheet.selected?;
        if from != to {
            let text = sheet.selected_text();
            return (!text.is_empty()).then_some(Effect::Copy(text));
        }
        sheet.selected = None;
        let target = sheet.target_at(from)?;
        sheet.cursor = Some(target);
        self.press(target)
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, focused: bool) {
        let sheet = self.over.as_ref().map_or(&self.main, |(_, sheet)| sheet);
        sheet.render(area, buf, focused);
    }
}

/// 中身を新しくする。見ていた位置と、選んでいたところは残す。
fn replace(old: &mut Sheet, mut new: Sheet, height: usize) {
    let target = old.cursor.and_then(|c| old.targets.get(c));
    new.cursor = target.and_then(|t| new.targets.iter().position(|n| n == t));
    new.offset = old.offset;
    new.clamp(height);
    *old = new;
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
            Some((name, modified.as_millis()))
        })
        .collect();
    let rank = |n: &str| {
        let order = [README, ARTIFACT, NOTE];
        order.iter().position(|o| *o == n).unwrap_or(order.len())
    };
    files.sort_by(|(a, _), (b, _)| rank(a).cmp(&rank(b)).then(a.cmp(b)));
    files
}

/// README の frontmatter のうち、人が読むもの。`files` はエージェント向けで、どのプロジェクトでも同じ。
fn readme_meta(text: &str) -> Vec<&str> {
    let mut skip = false;
    let lines = frontmatter::split(text).0.unwrap_or_default().lines();
    lines
        .filter(|line| {
            if !line.starts_with([' ', '\t']) {
                skip = line.starts_with("files:");
            }
            !skip
        })
        .collect()
}

fn without_title<'a>(body: &'a str, label: &str) -> &'a str {
    let body = body.trim_start();
    let (first, rest) = body.split_once('\n').unwrap_or((body, ""));
    let same = first.strip_prefix("# ").is_some_and(|t| t.trim() == label);
    if same { rest } else { body }
}

/// 末尾に足していく履歴を、新しいものから並べる。
fn newest_first(body: &str) -> String {
    let mut items: Vec<String> = vec![];
    let mut head = String::new();
    for line in body.lines() {
        if line.starts_with("- ") {
            items.push(String::new());
        }
        let to = items.last_mut().unwrap_or(&mut head);
        to.push_str(line);
        to.push('\n');
    }
    items.push(head);
    items.reverse();
    items.concat()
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
            "# ARTIFACT\n\n## 要点\n\n- [上げる](#決定-事項)\n- [外](https://example.com)\n\n## 決定 事項\n\n詳しい話\n\n### 小見出し\n\n中身\n",
        );
        write("NOTE.md", "# NOTE\n\n[続き](メモ.md)\n");
        write("TIMELINE.md", "# TIMELINE\n\n- 1日目\n- 2日目\n");
        write("メモ.md", "日本語\n");
        write("空.md", "# 空\n");
        write("secret.txt", "himitsu");
        Dir(d)
    }

    fn open(dir: &Dir, height: u16) -> Docs {
        let mut docs = Docs::new(&dir.0);
        docs.resize(Rect::new(0, 0, 40, height));
        docs
    }

    fn text(docs: &mut Docs) -> String {
        let rows = &docs.sheet().rows;
        rows.iter().map(|r| r.text() + "\n").collect()
    }

    fn click(docs: &mut Docs, label: &str) -> Option<Effect> {
        let rows = &docs.sheet().rows;
        let row = rows.iter().position(|r| r.text().contains(label)).unwrap();
        let before = rows[row].text();
        let before = &before[..before.find(label).unwrap()];
        let col = unicode_width::UnicodeWidthStr::width(before) as u16;
        let y = row - docs.sheet().offset;
        docs.mouse_down((col, y as u16));
        docs.mouse_up()
    }

    #[test]
    fn details_are_folded_and_the_rest_is_in_order() {
        let dir = project("order");
        let mut docs = open(&dir, 50);
        let shown = text(&mut docs);
        let at = |s: &str| {
            shown
                .find(s)
                .unwrap_or_else(|| panic!("{s} not in {shown}"))
        };
        let order = [
            "指示です",
            "goal:",
            "要点",
            "上げる",
            "▸ 決定 事項",
            "NOTE",
            "▸ メモ",
        ];
        assert!(order.windows(2).all(|w| at(w[0]) < at(w[1])), "{shown}");
        for hidden in [
            "詳しい話",
            "人間用",
            "himitsu",
            "2日目",
            "日本語",
            "# ",
            "空",
        ] {
            assert!(!shown.contains(hidden), "{hidden}");
        }
    }

    #[test]
    fn links_open_the_details() {
        let dir = project("links");
        let mut docs = open(&dir, 5);
        docs.scroll(5);
        assert_eq!(click(&mut docs, "上げる"), None);
        assert!(text(&mut docs).contains("詳しい話"));
        let top = docs.main.offset;
        assert_eq!(docs.main.rows[top].text(), "▾ 決定 事項");
        docs.follow(ARTIFACT, "#小見出し");
        assert_eq!(docs.main.rows[docs.main.offset].text(), "小見出し");
        docs.follow(NOTE, "%E3%83%A1%E3%83%A2.md");
        assert!(text(&mut docs).contains("日本語"));
        docs.follow(NOTE, "TIMELINE.md");
        assert_eq!(docs.over(), Some(&Over::Timeline));
        // 外のファイルは開かない
        docs.follow(NOTE, "../secret.txt");
    }

    #[test]
    fn web_links_are_left_to_the_browser() {
        let dir = project("web");
        let mut docs = open(&dir, 50);
        let url = "https://example.com".to_string();
        assert_eq!(click(&mut docs, "外"), Some(Effect::Browse(url)));
        docs.main.targets[0] = Target::Link(NOTE.into(), "file:///etc/passwd".into());
        assert_eq!(docs.press(0), None);
    }

    #[test]
    fn folds_stay_open_when_files_change() {
        let dir = project("change");
        let mut docs = open(&dir, 50);
        click(&mut docs, "決定 事項");
        assert!(!docs.refresh());
        fs::write(dir.0.join("NOTE.md"), "書き足した").unwrap();
        fs::write(dir.0.join("追加.md"), "x").unwrap();
        assert!(docs.refresh());
        let shown = text(&mut docs);
        assert!(shown.contains("書き足した") && shown.contains("詳しい話"));
        click(&mut docs, "決定 事項");
        assert!(!text(&mut docs).contains("詳しい話"));
    }

    #[test]
    fn the_timeline_and_answers_replace_the_documents() {
        let dir = project("over");
        let mut docs = open(&dir, 50);
        assert!(docs.has_timeline());
        docs.open(Over::Timeline);
        let shown = text(&mut docs);
        assert!(shown.find("2日目") < shown.find("1日目"), "{shown}");
        docs.open(Over::Answer("review".into(), "## 妥当\n\n理由".into()));
        assert!(text(&mut docs).contains("妥当"));
        let whole = Effect::Copy("## 妥当\n\n理由".into());
        assert_eq!(click(&mut docs, "copy"), Some(whole));
        let whole = Effect::Insert("## 妥当\n\n理由".into());
        assert_eq!(click(&mut docs, "to discuss"), Some(whole));
        click(&mut docs, "×");
        assert!(text(&mut docs).contains("指示です"));
    }

    #[test]
    fn keys_reach_every_button_without_skipping_text() {
        let dir = project("keys");
        let mut docs = open(&dir, 5);
        let mut seen = BTreeSet::new();
        for _ in 0..40 {
            docs.step(true);
            seen.extend(docs.main.cursor);
        }
        assert_eq!(seen.len(), docs.main.targets.len());
        for _ in 0..40 {
            docs.step(false);
        }
        assert_eq!(docs.main.offset, 0);
    }

    #[test]
    fn dragging_copies_text_across_wrapped_lines() {
        let dir = project("drag");
        fs::write(dir.0.join("README.md"), "aaaa bbbb cccc\n\nx\n").unwrap();
        let mut docs = Docs::new(&dir.0);
        docs.resize(Rect::new(0, 0, 10, 20));
        docs.mouse_down((5, 0));
        docs.mouse_drag((0, 3));
        let copied = Effect::Copy("bbbb cccc\n\nx".into());
        assert_eq!(docs.mouse_up(), Some(copied));
    }

    #[test]
    fn symlinks_are_not_read() {
        let dir = project("symlink");
        std::os::unix::fs::symlink(dir.0.join("secret.txt"), dir.0.join("link.md")).unwrap();
        let mut docs = open(&dir, 50);
        assert!(!text(&mut docs).contains("link"));
    }
}
