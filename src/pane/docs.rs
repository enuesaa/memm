//! 右に開く文書。プロジェクト直下の Markdown を読むだけで、書き込まない。
//!
//! 1つのファイルか、action の返事を1枚で見せる。ARTIFACT は `##` ごとに畳む。

use super::markdown::{self, Piece, Row};
use crate::frontmatter;
use crate::term::plain;
use crate::theme::{self, ACCENT, SUB, TEXT};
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
}

/// 文書の側だけでは済まない操作。
#[derive(Debug, PartialEq)]
pub enum Effect {
    Copy(String),
    /// http か https の URL
    Browse(String),
}

/// 見出しの位置。リンクで移るのに使う。
struct Spot {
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

    /// 1つの行を折り返したものを足す。
    fn wrapped(&mut self, lines: Vec<Vec<Piece>>) {
        let row = |(i, pieces)| Row {
            pieces,
            wrapped: i > 0,
        };
        self.rows.extend(lines.into_iter().enumerate().map(row));
    }

    /// Markdown を足す。`fold` が畳まれていれば(`shown` が false)、見出しの位置だけを覚える。
    fn markdown(&mut self, file: &str, text: &str, width: usize, fold: Option<&str>, shown: bool) {
        let rendered = markdown::render(text, width);
        let (row, link) = (self.rows.len(), self.targets.len());
        self.spots
            .extend(rendered.headings.into_iter().map(|(title, at)| Spot {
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
    fn step(&mut self, forward: bool, height: usize) {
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

pub struct Docs {
    dir: PathBuf,
    /// (名前, 更新時刻)
    files: Vec<(String, u128)>,
    texts: BTreeMap<String, String>,
    /// 開いた見出しの鍵。文書が変わっても開いておく
    opened: BTreeSet<String>,
    /// 開いているファイル
    page: String,
    sheet: Sheet,
    /// 前に見ていた位置
    offsets: BTreeMap<String, usize>,
    size: (usize, usize),
}

impl Docs {
    pub fn new(dir: &Path) -> Docs {
        let mut docs = Docs {
            dir: dir.to_path_buf(),
            files: vec![],
            texts: BTreeMap::new(),
            opened: BTreeSet::new(),
            page: README.to_string(),
            sheet: Sheet::default(),
            offsets: BTreeMap::new(),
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

    /// 見せるファイル。見出しだけのものは、まだ何もないので出さない。
    pub fn names(&self) -> impl Iterator<Item = &str> {
        let shown = |name: &&str| {
            let text = self.texts.get(*name);
            text.is_some_and(|t| *name == README || frontmatter::first_body_line(t).is_some())
        };
        self.files.iter().map(|(n, _)| n.as_str()).filter(shown)
    }

    pub fn page(&self) -> &str {
        &self.page
    }

    pub fn show(&mut self, page: &str) {
        if self.page == page {
            return;
        }
        let left = std::mem::replace(&mut self.page, page.to_string());
        self.offsets.insert(left, self.sheet.offset);
        self.sheet = Sheet {
            offset: self.offsets.get(page).copied().unwrap_or(0),
            ..Sheet::default()
        };
        self.lay_out();
    }

    pub fn resize(&mut self, area: Rect) {
        let size = (area.width as usize, area.height as usize);
        if self.size != size {
            self.size = size;
            self.lay_out();
        }
    }

    fn lay_out(&mut self) {
        let (width, height) = self.size;
        if width == 0 {
            return;
        }
        let sheet = self.file_sheet(&self.page, width);
        replace(&mut self.sheet, sheet, height);
    }

    fn file_sheet(&self, name: &str, width: usize) -> Sheet {
        let mut sheet = Sheet::default();
        let text = self.texts.get(name).map_or("", String::as_str);
        // ファイル名と同じ見出しは、メニューにあるので繰り返さない
        let label = name.strip_suffix(".md").unwrap_or(name);
        let body = without_title(frontmatter::split(text).1, label);
        match name {
            ARTIFACT => self.artifact(&mut sheet, body, width),
            TIMELINE => sheet.markdown(name, &newest_first(body), width, None, true),
            _ => sheet.markdown(name, body, width, None, true),
        }
        if name == README {
            let meta = readme_meta(text);
            if !meta.is_empty() {
                sheet.blank(1);
            }
            for line in meta {
                let piece = Piece::new(plain(line), theme::fg(SUB));
                sheet.wrapped(markdown::wrap(&[piece], width));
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
            let key = format!("{ARTIFACT}#{title}");
            let summary = title.trim() == SUMMARY;
            let shown = summary || self.opened.contains(&key);
            sheet.spots.push(Spot {
                title: title.clone(),
                row: sheet.rows.len(),
                fold: (!summary).then(|| key.clone()),
            });
            let bold = theme::bold(TEXT);
            let head = match (summary, shown) {
                (true, _) => Piece::new(plain(&title), bold),
                (_, true) => sheet.button(
                    &format!("▾ {}", plain(&title)),
                    bold,
                    Target::Fold(key.clone()),
                ),
                _ => sheet.button(
                    &format!("▸ {}", plain(&title)),
                    bold,
                    Target::Fold(key.clone()),
                ),
            };
            sheet.wrapped(markdown::wrap(&[head], width));
            if shown {
                sheet.blank(1);
            }
            let fold = (!summary).then_some(key.as_str());
            sheet.markdown(ARTIFACT, text, width, fold, shown);
            if shown {
                sheet.blank(1);
            }
        }
    }

    pub fn scroll(&mut self, rows: isize) {
        self.sheet.scroll(rows, self.size.1);
    }

    /// 1画面分送る。前の画面の最後の行は残す。
    pub fn turn(&mut self, forward: bool) {
        let rows = self.size.1.saturating_sub(2).max(1) as isize;
        self.scroll(if forward { rows } else { -rows });
    }

    pub fn step(&mut self, forward: bool) {
        self.sheet.step(forward, self.size.1);
    }

    /// 選んでいるところを押す。
    pub fn enter(&mut self) -> Option<Effect> {
        self.press(self.sheet.cursor?)
    }

    fn press(&mut self, target: usize) -> Option<Effect> {
        match self.sheet.targets.get(target)?.clone() {
            Target::Fold(key) => {
                if !self.opened.remove(&key) {
                    self.opened.insert(key);
                }
                self.lay_out();
                None
            }
            Target::Link(file, href) => {
                if href.starts_with("https://") || href.starts_with("http://") {
                    return Some(Effect::Browse(href));
                }
                self.follow(&file, &href);
                None
            }
        }
    }

    /// 文書の中の見出しや、ほかの文書へ移る。畳まれていれば開く。
    fn follow(&mut self, from: &str, href: &str) {
        let href = percent_decode(href);
        let href = href.strip_prefix("./").unwrap_or(&href);
        let (file, title) = href.split_once('#').unwrap_or((href, ""));
        let file = if file.is_empty() { from } else { file };
        if !self.names().any(|name| name == file) {
            return;
        }
        self.show(file);
        let find = |spots: &[Spot]| {
            let spot = spots.iter().find(|s| bare(&s.title) == bare(title))?;
            Some((spot.row, spot.fold.clone()))
        };
        if title.is_empty() {
            self.sheet.offset = 0;
            return;
        }
        if let Some((_, Some(key))) = find(&self.sheet.spots)
            && self.opened.insert(key)
        {
            self.lay_out();
        }
        if let Some((row, _)) = find(&self.sheet.spots) {
            self.sheet.offset = row;
            self.sheet.clamp(self.size.1);
        }
    }

    /// マウスで押した。`at` は表示の中での (列, 行)。
    pub fn mouse_down(&mut self, at: (u16, u16)) {
        let at = (self.sheet.offset + at.1 as usize, at.0 as usize);
        self.sheet.selected = Some((at, at));
    }

    pub fn mouse_drag(&mut self, at: (u16, u16)) {
        let height = self.size.1;
        let sheet = &mut self.sheet;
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
        let (from, to) = self.sheet.selected?;
        if from != to {
            let text = self.sheet.selected_text();
            return (!text.is_empty()).then_some(Effect::Copy(text));
        }
        self.sheet.selected = None;
        let target = self.sheet.target_at(from)?;
        self.sheet.cursor = Some(target);
        self.press(target)
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, focused: bool) {
        self.sheet.render(area, buf, focused);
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
/// ARTIFACT, NOTE, README, TIMELINE を先に、残りは名前順。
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
        let order = [ARTIFACT, NOTE, README, TIMELINE];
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

    fn text(docs: &Docs) -> String {
        docs.sheet.rows.iter().map(|r| r.text() + "\n").collect()
    }

    fn file(docs: &mut Docs, name: &str) -> String {
        docs.show(name);
        text(docs)
    }

    fn click(docs: &mut Docs, label: &str) -> Option<Effect> {
        let rows = &docs.sheet.rows;
        let row = rows.iter().position(|r| r.text().contains(label)).unwrap();
        let before = rows[row].text();
        let before = &before[..before.find(label).unwrap()];
        let col = unicode_width::UnicodeWidthStr::width(before) as u16;
        docs.mouse_down((col, (row - docs.sheet.offset) as u16));
        docs.mouse_up()
    }

    #[test]
    fn files_with_content_are_listed_in_order() {
        let dir = project("order");
        std::os::unix::fs::symlink(dir.0.join("secret.txt"), dir.0.join("link.md")).unwrap();
        let docs = open(&dir, 50);
        let names: Vec<_> = docs.names().collect();
        assert_eq!(names, [ARTIFACT, NOTE, README, TIMELINE, "メモ.md"]);
    }

    #[test]
    fn details_are_folded() {
        let dir = project("folded");
        let mut docs = open(&dir, 50);
        let shown = file(&mut docs, ARTIFACT);
        assert!(shown.starts_with("要点\n"), "{shown}");
        assert!(shown.contains("▸ 決定 事項") && !shown.contains("詳しい話"));
        let readme = file(&mut docs, README);
        assert!(readme.contains("指示です") && readme.contains("goal:"));
        assert!(!readme.contains("人間用"));
        let timeline = file(&mut docs, TIMELINE);
        assert!(timeline.find("2日目") < timeline.find("1日目"));
    }

    #[test]
    fn links_open_the_details() {
        let dir = project("links");
        let mut docs = open(&dir, 5);
        file(&mut docs, ARTIFACT);
        assert_eq!(click(&mut docs, "上げる"), None);
        assert!(text(&docs).contains("詳しい話"));
        let top = |docs: &Docs| docs.sheet.rows[docs.sheet.offset].text();
        assert_eq!(top(&docs), "▾ 決定 事項");
        docs.follow(ARTIFACT, "#小見出し");
        assert!(
            docs.sheet.rows[docs.sheet.offset..]
                .iter()
                .any(|r| r.text() == "小見出し")
        );
        docs.follow(NOTE, "%E3%83%A1%E3%83%A2.md");
        assert!(text(&docs).contains("日本語"));
        // 見せていないファイルは開かない
        docs.follow(NOTE, "../secret.txt");
        docs.follow(NOTE, "secret.txt");
        assert_eq!(docs.page(), "メモ.md");
    }

    #[test]
    fn web_links_are_left_to_the_browser() {
        let dir = project("web");
        let mut docs = open(&dir, 50);
        file(&mut docs, ARTIFACT);
        let url = "https://example.com".to_string();
        assert_eq!(click(&mut docs, "外"), Some(Effect::Browse(url)));
        docs.sheet.targets[0] = Target::Link(NOTE.into(), "file:///etc/passwd".into());
        assert_eq!(docs.press(0), None);
    }

    #[test]
    fn the_view_is_kept_when_files_change() {
        let dir = project("change");
        let mut docs = open(&dir, 4);
        file(&mut docs, ARTIFACT);
        click(&mut docs, "上げる");
        let offset = docs.sheet.offset;
        assert!(offset > 0 && !docs.refresh());
        fs::write(dir.0.join("NOTE.md"), "書き足した").unwrap();
        fs::write(dir.0.join("追加.md"), "x").unwrap();
        assert!(docs.refresh());
        assert!(file(&mut docs, NOTE).contains("書き足した"));
        assert!(file(&mut docs, ARTIFACT).contains("詳しい話"));
        assert_eq!(docs.sheet.offset, offset);
    }

    #[test]
    fn keys_reach_every_button_without_skipping_text() {
        let dir = project("keys");
        let mut docs = open(&dir, 5);
        file(&mut docs, ARTIFACT);
        let mut seen = BTreeSet::new();
        for _ in 0..40 {
            docs.step(true);
            seen.extend(docs.sheet.cursor);
        }
        assert_eq!(seen.len(), docs.sheet.targets.len());
        for _ in 0..40 {
            docs.step(false);
        }
        assert_eq!(docs.sheet.offset, 0);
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
}
