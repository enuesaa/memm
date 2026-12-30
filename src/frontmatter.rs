//! README の frontmatter。雛形、読み取り、管理キーの上書き。ファイルには触れず、文字列だけを扱う。

use serde::Deserialize;

/// エージェントを起動するたびに MANAGED で置き換えるキー。forAgents は廃止したので、取り除くだけ。
const MANAGED_KEYS: [&str; 2] = ["files", "forAgents"];
/// 文言は意図して決めたもの。頼まれない限り変えない(README の「開発」)。
const MANAGED: &str = "files:
  README.md: 人間用
  ARTIFACT.md: agent用。成果物はここに書く
  NOTE.md: agent用。メモ。まだ形になっていないもの
  TIMELINE.md: agent用。これまでの簡潔な履歴
";

/// YAML のダブルクォート文字列にする。ディレクトリ名に `:` や `#` があっても壊れない。
fn yaml_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn readme(name: &str, dirs: &[String]) -> String {
    let entries: Vec<DirEntry> = dirs.iter().map(|d| DirEntry::new(d)).collect();
    let lookup = lookup_yaml(&entries);
    format!("---\ngoal: \"\"\n{lookup}{MANAGED}---\n\n# {name}\n")
}

fn lookup_yaml(entries: &[DirEntry]) -> String {
    if entries.is_empty() {
        return "lookup: []\n".to_string();
    }
    let mut out = String::from("lookup:\n");
    for e in entries {
        out.push_str(&format!("  - path: {}\n", yaml_quote(&e.path)));
        if let Some(note) = &e.note {
            out.push_str(&format!("    note: {}\n", yaml_quote(note)));
        }
    }
    out
}

/// lookup を置き換える。残るディレクトリの note は引き継ぐ。
pub fn set_lookup(text: &str, dirs: &[String]) -> Result<String, String> {
    let mut old = parse(text)?.dirs.unwrap_or_default();
    let entries: Vec<DirEntry> = dirs
        .iter()
        .map(|d| match old.iter().position(|e| e.path == *d) {
            Some(i) => old.swap_remove(i),
            None => DirEntry::new(d),
        })
        .collect();
    replace_keys(text, &["lookup", "lookupDirs"], &lookup_yaml(&entries))
}

/// 本文の末尾に段落として足す。空なら何もしない。
pub fn append_body(text: &str, paragraph: &str) -> String {
    let paragraph = paragraph.trim();
    if paragraph.is_empty() {
        return text.to_string();
    }
    let newline = if text.ends_with('\n') { "" } else { "\n" };
    format!("{text}{newline}\n{paragraph}\n")
}

/// memm が読む欄。ほかの欄は無視する。
#[derive(Deserialize, Default, Debug)]
pub struct Meta {
    pub goal: Option<String>,
    /// lookupDirs は以前の名前
    #[serde(rename = "lookup", alias = "lookupDirs")]
    pub dirs: Option<Vec<DirEntry>>,
}

#[derive(Deserialize, Debug)]
pub struct DirEntry {
    pub path: String,
    pub note: Option<String>,
}

impl DirEntry {
    fn new(path: &str) -> DirEntry {
        DirEntry {
            path: path.to_string(),
            note: None,
        }
    }
}

/// 開始の `---` の行と、その後ろに分ける。Windows のエディタが付ける BOM と CRLF も受け付ける。
fn split_opening(text: &str) -> Option<(&str, &str)> {
    let end = text.find('\n')? + 1;
    let first = text[..end].trim_start_matches('\u{feff}');
    (first.trim_end() == "---").then(|| text.split_at(end))
}

/// (frontmatter, 本文) に分ける。frontmatter がないか、閉じていなければ全体が本文。
pub fn split(text: &str) -> (Option<&str>, &str) {
    let Some((_, rest)) = split_opening(text) else {
        return (None, text);
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return (Some(&rest[..offset]), &rest[offset + line.len()..]);
        }
        offset += line.len();
    }
    (None, text)
}

/// frontmatter を読む。ないか空なら既定値。
pub fn parse(text: &str) -> Result<Meta, String> {
    match split(text).0 {
        Some(fm) if !fm.trim().is_empty() => serde_yaml::from_str(fm).map_err(|e| e.to_string()),
        _ => Ok(Meta::default()),
    }
}

/// ゴールと指示の両方が書かれているか。
pub fn is_heard(text: &str) -> bool {
    let goal = parse(text).ok().and_then(|m| m.goal);
    goal.is_some_and(|p| !p.trim().is_empty()) && first_body_line(text).is_some()
}

/// `#123` のように空白が続かないものは、見出しではない。
fn is_heading(line: &str) -> bool {
    let rest = line.trim_start_matches('#');
    let level = line.len() - rest.len();
    (1..=6).contains(&level) && (rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// 本文の最初の、空でも見出しでもない行。
pub fn first_body_line(text: &str) -> Option<String> {
    split(text)
        .1
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !is_heading(l))
        .map(str::to_string)
}

/// 管理キーを MANAGED で置き換え、lookupDirs を lookup に改名する。それ以外の行はそのまま残す。
pub fn apply_managed(text: &str) -> Result<String, String> {
    replace_keys(&rename_lookup_dirs(text), &MANAGED_KEYS, MANAGED)
}

fn is_key(line: &str, key: &str) -> bool {
    line.strip_prefix(key).is_some_and(|r| r.starts_with(':'))
}

/// 以前の名前を改める。lookup がすでにあれば、キーが重なるので触らない。
fn rename_lookup_dirs(text: &str) -> String {
    let (Some(fm), body) = split(text) else {
        return text.to_string();
    };
    if fm.lines().any(|l| is_key(l, "lookup")) {
        return text.to_string();
    }
    let rename = |l| match is_key(l, "lookupDirs") {
        true => l.replacen("lookupDirs", "lookup", 1),
        false => l.to_string(),
    };
    let new: String = fm.split_inclusive('\n').map(rename).collect();
    // fm は text の一部なので、前後をそのまま残せる
    let start = fm.as_ptr() as usize - text.as_ptr() as usize;
    let close = &text[start + fm.len()..text.len() - body.len()];
    format!("{}{new}{close}{body}", &text[..start])
}

/// `keys` を取り除き、最初にあった場所(なければ末尾)に `new` を入れる。
/// 閉じていないか、読めていた frontmatter が読めなくなるなら、書かせないようにエラーにする。
fn replace_keys(text: &str, keys: &[&str], new: &str) -> Result<String, String> {
    let Some((opening, rest)) = split_opening(text) else {
        return Ok(format!("---\n{new}---\n\n{text}"));
    };
    let lines: Vec<&str> = rest.split_inclusive('\n').collect();
    let close = lines
        .iter()
        .position(|l| l.trim_end() == "---")
        .ok_or("frontmatter is not closed")?;
    let (mut before, mut after) = (String::from(opening), String::new());
    let (mut found, mut dropping) = (false, false);
    // 取り除いているキーの後の、空行と行頭のコメント。続きの行があれば一緒に取り除く
    let mut held = String::new();
    for line in &lines[..close] {
        if dropping && (line.trim().is_empty() || line.starts_with('#')) {
            held.push_str(line);
            continue;
        }
        // 字下げした行と、字下げのない `- ` は、直前のキーの続き
        let continues = dropping && line.starts_with([' ', '\t', '-']);
        if continues {
            held.clear();
            continue;
        }
        after.push_str(&std::mem::take(&mut held));
        dropping = keys.iter().any(|k| is_key(line, k));
        found |= dropping;
        if !dropping {
            if found { &mut after } else { &mut before }.push_str(line);
        }
    }
    after.push_str(&held);
    let new = if opening.ends_with("\r\n") {
        new.replace('\n', "\r\n")
    } else {
        new.to_string()
    };
    let updated = before + &new + &after + &lines[close..].concat();
    match (parse(text), parse(&updated)) {
        (Ok(_), Err(e)) => Err(format!("cannot update frontmatter safely: {e}")),
        _ => Ok(updated),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn readme_with(name: &str, first: Option<&str>) -> String {
        append_body(&readme(name, &[]), first.unwrap_or(""))
    }

    /// 管理キーが YAML として読めるか。
    fn assert_managed(text: &str) {
        let fm: serde_yaml::Value = serde_yaml::from_str(split(text).0.unwrap()).unwrap();
        assert!(fm["files"]["NOTE.md"].is_string());
        assert!(fm.get("forAgents").is_none());
    }

    #[test]
    fn heard_needs_goal_and_body() {
        let blank = readme("x", &[]);
        let goal = blank.replace("goal: \"\"", "goal: \"知りたいだけ\"");
        assert!(!is_heard(&blank));
        assert!(!is_heard(&goal));
        assert!(!is_heard(&append_body(&blank, "本文")));
        let done = append_body(&goal, "本文");
        assert!(is_heard(&done));
        assert_eq!(apply_managed(&done).unwrap(), done);
    }

    #[test]
    fn crlf_and_bom_are_accepted() {
        let crlf = "---\r\nlookupDirs:\r\n  - path: ~/a\r\nfiles:\r\n  OLD.md: x\r\n---\r\n\r\n# t\r\n\r\n本文\r\n";
        for text in [crlf.to_string(), format!("\u{feff}{crlf}")] {
            let new = apply_managed(&text).unwrap();
            assert_eq!(parse(&new).unwrap().dirs.unwrap()[0].path, "~/a");
            assert_eq!(first_body_line(&new).as_deref(), Some("本文"));
            assert!(!new.contains("OLD.md"));
            assert_eq!(new.matches('\n').count(), new.matches("\r\n").count());
            assert_eq!(apply_managed(&new).unwrap(), new);
        }
    }

    #[test]
    fn issue_number_is_not_a_heading() {
        assert_eq!(
            first_body_line("# t\n\n#123 を直す\n").as_deref(),
            Some("#123 を直す")
        );
        assert_eq!(first_body_line("#\n###### a\n"), None);
    }

    #[test]
    fn empty_frontmatter_is_default() {
        assert!(parse("---\n---\n# x\n").unwrap().dirs.is_none());
        assert!(parse("# x\n").unwrap().dirs.is_none());
        assert!(parse("---\nlookupDirs: 1\n---\n").is_err());
    }

    #[test]
    fn lookup_is_replaced_in_place() {
        let old = "---\ngoal: p\nlookup:\n- path: ~/a\n  note: \"n: 1\"\n- path: ~/b\nother: 1\n---\n\n# t\n\n本文\n";
        let dirs = ["~/c d".to_string(), "~/a".to_string()];
        let new = set_lookup(old, &dirs).unwrap();
        assert_eq!(
            new,
            "---\ngoal: p\nlookup:\n  - path: \"~/c d\"\n  - path: \"~/a\"\n    note: \"n: 1\"\nother: 1\n---\n\n# t\n\n本文\n"
        );
        let none = set_lookup(&new, &[]).unwrap();
        assert!(none.contains("goal: p\nlookup: []\nother: 1\n"));
        assert!(set_lookup("---\nlookup: 1\n---\n", &dirs).is_err());
        assert!(set_lookup("---\nfoo\n", &dirs).is_err());
    }

    #[test]
    fn old_names_are_converted() {
        let old =
            "---\nlookupDirs:\n  - path: ~/a\n    note: n\nforAgents: x\n---\n\nlookupDirs: 本文\n";
        assert_eq!(parse(old).unwrap().dirs.unwrap()[0].path, "~/a");
        let new = apply_managed(old).unwrap();
        assert!(new.starts_with("---\nlookup:\n  - path: ~/a\n    note: n\nfiles:\n"));
        assert!(new.ends_with("---\n\nlookupDirs: 本文\n") && !new.contains("forAgents"));
    }

    #[test]
    fn readme_with_lookup_dirs() {
        let dirs = vec!["~/repos/memm".to_string(), "~/a: b #c \"q\"".to_string()];
        let t = readme("x", &dirs);
        let m: Meta = parse(&t).unwrap();
        let paths: Vec<String> = m.dirs.unwrap().into_iter().map(|d| d.path).collect();
        assert_eq!(paths, dirs);
        // 管理キーの上書きで lookup が消えない
        assert_eq!(apply_managed(&t).unwrap(), t);
        assert_eq!(first_body_line(&t), None);
    }

    #[test]
    fn comments_inside_a_value_are_removed_with_it() {
        let old = "---\nlookup:\n  - path: ~/a\n# 一時\n\n  - path: ~/b\n# 次の説明\nother: 1\nfiles:\n  A.md: x\n# c\n  OLD.md: y\n---\n";
        let new = set_lookup(old, &["~/a".to_string()]).unwrap();
        assert!(new.starts_with("---\nlookup:\n  - path: \"~/a\"\n# 次の説明\nother: 1\n"));
        assert!(!apply_managed(&new).unwrap().contains("OLD.md"));
    }

    #[test]
    fn unsafe_updates_are_refused() {
        let flow = "---\nfiles: {A.md: a,\n  B.md: b\n}\n---\n";
        assert!(parse(flow).is_ok() && apply_managed(flow).is_err());
        assert!(apply_managed("---\nfoo: 1\n").is_err());
        // 両方の名前があるときは、キーを重ねない
        let both = apply_managed("---\nlookup: []\nlookupDirs: []\n---\n").unwrap();
        assert!(both.contains("lookupDirs: []"));
        // 開始の行の末尾に空白があっても、もう1つ足さない
        let spaced = apply_managed("--- \nlookupDirs: []\n---\n\n本文\n").unwrap();
        assert!(spaced.starts_with("--- \nlookup: []\nfiles:"));
    }

    #[test]
    fn template_frontmatter_is_valid() {
        let text = readme_with("x", None);
        let m: Meta = parse(&text).unwrap();
        assert!(m.dirs.unwrap().is_empty());
        assert_managed(&text);
    }

    #[test]
    fn refresh_overwrites_managed_keys_only() {
        let old = "---\nsummary: 設計\nlookupDirs:\n  - path: ~/a # c\nfiles:\n  OLD.md: x\nforAgents: |\n  古い指示\n  続き\n---\n\n# t\n\n本文\n";
        let new = apply_managed(old).unwrap();
        assert!(new.contains("summary: 設計\n"));
        assert!(new.contains("  - path: ~/a # c\n"));
        assert!(new.contains("README.md: 人間用"));
        assert!(!new.contains("OLD.md"));
        assert!(!new.contains("古い指示"));
        assert!(new.ends_with("---\n\n# t\n\n本文\n"));
        assert_eq!(apply_managed(&new).unwrap(), new);
    }

    #[test]
    fn refresh_template_is_stable() {
        let t = readme_with("x", Some("認証基盤の移行を設計する"));
        assert_eq!(apply_managed(&t).unwrap(), t);
    }

    #[test]
    fn first_instruction_goes_to_body() {
        let t = readme_with("x", Some("  認証基盤の移行を設計する \n"));
        assert!(t.ends_with("# x\n\n認証基盤の移行を設計する\n"));
        assert!(readme_with("x", Some("  ")).ends_with("# x\n"));
        assert!(readme_with("x", None).ends_with("# x\n"));
        assert!(!split(&t).0.unwrap().contains("認証基盤"));
    }

    #[test]
    fn refresh_adds_frontmatter_when_missing() {
        let new = apply_managed("# hello\n").unwrap();
        assert!(new.starts_with("---\nfiles:\n"));
        assert!(new.ends_with("---\n\n# hello\n"));
        assert_managed(&new);
    }

    #[test]
    fn refresh_skips_unclosed_frontmatter() {
        assert!(apply_managed("---\nsummary: x\n# no close\n").is_err());
    }

    #[test]
    fn body_line_skips_frontmatter_and_headings() {
        let t = readme_with("x", Some("認証基盤の移行を設計する\n2行目"));
        assert_eq!(
            first_body_line(&t).as_deref(),
            Some("認証基盤の移行を設計する")
        );
        // 指示なしなら None(frontmatter の中身は拾わない)
        assert_eq!(first_body_line(&readme_with("x", None)), None);
        assert_eq!(first_body_line("# t\n\n本文\n").as_deref(), Some("本文"));
        assert_eq!(
            first_body_line("# a\n## b\n\n本文\n").as_deref(),
            Some("本文")
        );
        // 閉じていない frontmatter は全体を本文として扱う
        assert!(first_body_line("---\nfoo: bar\n").is_some());
    }
}
