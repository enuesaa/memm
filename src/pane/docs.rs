//! メニューの下に見せる文書。プロジェクト直下の Markdown を読むだけで、書き込まない。
//!
//! 選んだり開いたりしなくても読めるように、全部のファイルを畳まずに1枚に並べる。

use super::markdown::{self, Piece, Row};
use crate::frontmatter;
use crate::term::plain;
use crate::theme::{self, DIM, SUB, TEXT};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use std::collections::BTreeMap;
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
    offset: usize,
    /// 選んでいる文字の範囲。(行, 桁)の始点と終点
    selected: Option<((usize, usize), (usize, usize))>,
}

impl Sheet {
    fn blank(&mut self, count: usize) {
        self.rows.extend((0..count).map(|_| Row::default()));
    }

    /// 1つの行を折り返したものを足す。
    fn wrapped(&mut self, lines: Vec<Vec<Piece>>) {
        let row = |(i, pieces)| Row {
            pieces,
            wrapped: i > 0,
        };
        self.rows.extend(lines.into_iter().enumerate().map(row));
    }

    /// ファイルの名前と、その右に延ばした線。
    fn title(&mut self, file: &str, width: usize) {
        if !self.rows.is_empty() {
            self.blank(2);
        }
        self.spots.push(Spot {
            file: file.to_string(),
            title: String::new(),
            row: self.rows.len(),
        });
        let name = plain(file.strip_suffix(".md").unwrap_or(file));
        let rest = width.saturating_sub(name.width() + 1);
        self.rows.push(Row {
            pieces: vec![
                Piece::new(format!("{name} "), theme::bold(TEXT)),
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

    fn render(&self, area: Rect, buf: &mut Buffer) {
        let range = self.range();
        let rows = self.rows.iter().enumerate().skip(self.offset);
        for ((n, row), y) in rows.zip(area.y..area.bottom()) {
            let mut x = area.x;
            for piece in &row.pieces {
                let left = area.right().saturating_sub(x) as usize;
                (x, _) = buf.set_stringn(x, y, &piece.text, left, piece.style);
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
    sheet: Sheet,
    size: (usize, usize),
}

impl Docs {
    pub fn new(dir: &Path) -> Docs {
        let mut docs = Docs {
            dir: dir.to_path_buf(),
            files: vec![],
            texts: BTreeMap::new(),
            sheet: Sheet::default(),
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
    fn names(&self) -> impl Iterator<Item = &str> {
        let shown = |name: &&str| {
            let text = self.texts.get(*name);
            text.is_some_and(|t| *name == README || frontmatter::first_body_line(t).is_some())
        };
        self.files.iter().map(|(n, _)| n.as_str()).filter(shown)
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
        let mut sheet = Sheet {
            offset: self.sheet.offset,
            ..Sheet::default()
        };
        for name in self.names() {
            sheet.title(name, width);
            self.file(&mut sheet, name, width);
        }
        sheet.clamp(height);
        self.sheet = sheet;
    }

    fn file(&self, sheet: &mut Sheet, name: &str, width: usize) {
        let text = self.texts.get(name).map_or("", String::as_str);
        let label = name.strip_suffix(".md").unwrap_or(name);
        let body = without_title(frontmatter::split(text).1, label);
        match name {
            TIMELINE => sheet.markdown(name, &newest_first(body), width),
            _ => sheet.markdown(name, body, width),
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
    }

    pub fn scroll(&mut self, rows: isize) {
        self.sheet.scroll(rows, self.size.1);
    }

    /// 1画面に収まらない。
    pub fn overflows(&self) -> bool {
        self.sheet.rows.len() > self.size.1
    }

    pub fn at_end(&self) -> bool {
        self.sheet.offset + self.size.1 >= self.sheet.rows.len()
    }

    /// 1画面分送る。前の画面の最後の行は残す。
    pub fn turn(&mut self, forward: bool) {
        let rows = self.size.1.saturating_sub(2).max(1) as isize;
        self.scroll(if forward { rows } else { -rows });
    }

    fn press(&mut self, link: usize) -> Option<Effect> {
        let (file, href) = self.sheet.links.get(link)?.clone();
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
        let mut spots = self.sheet.spots.iter();
        if let Some(spot) = spots.find(|s| s.file == file && bare(&s.title) == bare(title)) {
            self.sheet.offset = spot.row;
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
        self.press(self.sheet.link_at(from)?)
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer) {
        self.sheet.render(area, buf);
    }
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
    fn everything_is_on_one_page() {
        let dir = project("page");
        let shown = text(&open(&dir, 50));
        assert!(shown.starts_with("ARTIFACT ───"), "{shown}");
        for part in ["要点", "詳しい話", "指示です", "goal:", "日本語"] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        assert!(!shown.contains("人間用") && !shown.contains("himitsu"));
        assert!(shown.find("2日目") < shown.find("1日目"));
        assert!(shown.find("NOTE ─") < shown.find("README ─"));
    }

    #[test]
    fn links_move_within_the_page() {
        let dir = project("links");
        let mut docs = open(&dir, 5);
        let top = |docs: &Docs| docs.sheet.rows[docs.sheet.offset].text();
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
        assert!(docs.sheet.offset > 0 && !top(&docs).starts_with("NOTE ─"));
    }

    #[test]
    fn web_links_are_left_to_the_browser() {
        let dir = project("web");
        let mut docs = open(&dir, 50);
        let url = "https://example.com".to_string();
        assert_eq!(click(&mut docs, "外"), Some(Effect::Browse(url)));
        docs.sheet.links[0] = (NOTE.into(), "file:///etc/passwd".into());
        assert_eq!(docs.press(0), None);
    }

    #[test]
    fn the_view_is_kept_when_files_change() {
        let dir = project("change");
        let mut docs = open(&dir, 4);
        click(&mut docs, "上げる");
        let offset = docs.sheet.offset;
        assert!(offset > 0 && !docs.refresh());
        fs::write(dir.0.join("NOTE.md"), "書き足した").unwrap();
        fs::write(dir.0.join("追加.md"), "x").unwrap();
        assert!(docs.refresh());
        assert!(text(&docs).contains("書き足した"));
        assert_eq!(docs.sheet.offset, offset);
    }

    #[test]
    fn dragging_copies_text_across_wrapped_lines() {
        let dir = project("drag");
        fs::write(dir.0.join(ARTIFACT), "aaaa bbbb cccc\n\nx\n").unwrap();
        let mut docs = Docs::new(&dir.0);
        docs.resize(Rect::new(0, 0, 10, 20));
        // 名前の行と、空の行の下から
        docs.mouse_down((5, 2));
        docs.mouse_drag((0, 5));
        let copied = Effect::Copy("bbbb cccc\n\nx".into());
        assert_eq!(docs.mouse_up(), Some(copied));
    }
}
