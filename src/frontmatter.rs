//! README の frontmatter。雛形、読み取り、管理キーの上書き。ファイルには触れず、文字列だけを扱う。

use serde::Deserialize;

/// `memm resume` のたびに取り除き、MANAGED に置き換えるキー。`tasks` は廃止した。
const MANAGED_KEYS: [&str; 3] = ["files", "forAgents", "tasks"];
const MANAGED: &str = "files:
  README.md: 人間用
  RESULTS.md: agent用。結論と成果物
  NOTES.md: agent用。経緯と調査
forAgents: 調査だけを行う。lookupDirs は読むだけで、変更しない。本文が修正の依頼でも、修正案を示すまでにする。変更は、会話で直接頼まれたときだけ行う。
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
    let lookup = if dirs.is_empty() {
        "lookupDirs: []\n".to_string()
    } else {
        let items: String = dirs
            .iter()
            .map(|d| format!("  - path: {}\n", yaml_quote(d)))
            .collect();
        format!("lookupDirs:\n{items}")
    };
    format!("---\n{lookup}{MANAGED}---\n\n# {name}\n")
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

/// 読まない欄も、型の誤りを警告できるように定義しておく。
#[derive(Deserialize, Default, Debug)]
pub struct Meta {
    #[serde(rename = "lookupDirs")]
    pub dirs: Option<Vec<DirEntry>>,
    #[allow(dead_code)]
    pub files: Option<std::collections::BTreeMap<String, String>>,
    #[serde(rename = "forAgents")]
    #[allow(dead_code)]
    pub for_agents: Option<String>,
}

#[derive(Deserialize, Debug)]
pub struct DirEntry {
    pub path: String,
    #[allow(dead_code)]
    pub note: Option<String>,
}

/// 開始の `---` の行と、その後ろに分ける。Windows のエディタが付ける BOM と CRLF も受け付ける。
fn split_opening(text: &str) -> Option<(&str, &str)> {
    let end = text.find('\n')? + 1;
    let first = text[..end].trim_start_matches('\u{feff}');
    matches!(first, "---\n" | "---\r\n").then(|| text.split_at(end))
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

fn is_managed_key_line(line: &str) -> bool {
    MANAGED_KEYS
        .iter()
        .any(|k| line.strip_prefix(k).is_some_and(|r| r.starts_with(':')))
}

/// 管理キーを MANAGED で置き換える。それ以外の行はそのまま残す。
/// frontmatter が閉じていなければ None。
pub fn apply_managed(text: &str) -> Option<String> {
    let Some((opening, rest)) = split_opening(text) else {
        return Some(format!("---\n{MANAGED}---\n\n{text}"));
    };
    let lines: Vec<&str> = rest.split_inclusive('\n').collect();
    let close = lines.iter().position(|l| l.trim_end() == "---")?;
    let mut out = String::from(opening);
    // 管理キーの行と、それに続く字下げした行(子要素、ブロックスカラー)を落とす
    let mut dropping = false;
    for line in &lines[..close] {
        let continues = line.starts_with([' ', '\t']) || line.trim().is_empty();
        dropping = is_managed_key_line(line) || (dropping && continues);
        if !dropping {
            out.push_str(line);
        }
    }
    if opening.ends_with("\r\n") {
        out.push_str(&MANAGED.replace('\n', "\r\n"));
    } else {
        out.push_str(MANAGED);
    }
    out.extend(lines[close..].iter().copied());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn readme_with(name: &str, first: Option<&str>) -> String {
        append_body(&readme(name, &[]), first.unwrap_or(""))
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
    fn readme_with_lookup_dirs() {
        let dirs = vec!["~/repos/memm".to_string(), "~/a: b #c \"q\"".to_string()];
        let t = readme("x", &dirs);
        let m: Meta = parse(&t).unwrap();
        let paths: Vec<String> = m.dirs.unwrap().into_iter().map(|d| d.path).collect();
        assert_eq!(paths, dirs);
        // 管理キーの上書きで lookupDirs が消えない
        assert_eq!(apply_managed(&t).unwrap(), t);
        assert_eq!(first_body_line(&t), None);
    }

    #[test]
    fn frontmatter_parse() {
        let text = "---\nlookupDirs:\n  - path: ~/a\n    note: n\nunknown: 1\n---\n\n# x\n";
        let m: Meta = parse(text).unwrap();
        assert_eq!(m.dirs.unwrap()[0].path, "~/a");
    }

    #[test]
    fn template_frontmatter_is_valid() {
        let text = readme_with("x", None);
        let m: Meta = parse(&text).unwrap();
        assert!(m.dirs.unwrap().is_empty());
        assert!(m.for_agents.unwrap().contains("lookupDirs"));
        assert_eq!(m.files.unwrap()["RESULTS.md"], "agent用。結論と成果物");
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
    fn refresh_drops_abolished_tasks() {
        let old = "---\nlookupDirs: []\ntasks:\n  - modify\nfiles: {}\n---\n\n# t\n";
        let new = apply_managed(old).unwrap();
        assert!(!new.contains("tasks") && !new.contains("modify"));
        assert!(new.starts_with("---\nlookupDirs: []\nfiles:\n"));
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
        let m: Meta = parse(&new).unwrap();
        assert!(m.for_agents.is_some());
    }

    #[test]
    fn refresh_skips_unclosed_frontmatter() {
        assert!(apply_managed("---\nsummary: x\n# no close\n").is_none());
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
