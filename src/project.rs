use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// memm が管理する frontmatter のキー。`memm resume` のたびにこの内容で上書きする。
const MANAGED_KEYS: [&str; 2] = ["files", "forAgents"];
const MANAGED: &str = "files:
  README.md: 人間用
  RESULTS.md: agent用。結論と成果物
  NOTES.md: agent用。経緯と調査
forAgents: lookupDirs を見に行く。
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

fn readme(name: &str, first: Option<&str>, dirs: &[String]) -> String {
    let lookup = if dirs.is_empty() {
        "lookupDirs: []\n".to_string()
    } else {
        let mut s = String::from("lookupDirs:\n");
        for d in dirs {
            s.push_str(&format!("  - path: {}\n", yaml_quote(d)));
        }
        s
    };
    let mut s = format!("---\n{lookup}{MANAGED}---\n\n# {name}\n");
    if let Some(f) = first.map(str::trim).filter(|f| !f.is_empty()) {
        s.push_str(&format!("\n{f}\n"));
    }
    s
}

#[cfg(test)]
fn readme_template(name: &str, first: Option<&str>) -> String {
    readme(name, first, &[])
}

/// `~` と `~/...` をホームに展開する。
pub fn expand_tilde(p: &str) -> PathBuf {
    let home = dirs::home_dir();
    match (p, home) {
        ("~", Some(h)) => h,
        (p, Some(h)) if p.starts_with("~/") => h.join(&p[2..]),
        (p, _) => PathBuf::from(p),
    }
}

/// ホーム配下なら `~/...` の形にする。
pub fn to_tilde(p: &Path) -> String {
    if let Some(h) = dirs::home_dir() {
        if let Ok(rel) = p.strip_prefix(&h) {
            return format!("~/{}", rel.display());
        }
    }
    p.display().to_string()
}

/// lookupDirs の候補。各 root の直下のディレクトリ(隠しディレクトリを除く)を `~/...` の形で返す。
pub fn lookup_candidates(roots: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for root in roots {
        let base = expand_tilde(root);
        let Ok(rd) = fs::read_dir(&base) else {
            crate::ui::warn(&format!("cannot read {root}"));
            continue;
        };
        let mut dirs: Vec<String> = rd
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .filter(|e| e.path().is_dir()) // シンボリックリンク先のディレクトリも含める
            .map(|e| to_tilde(&e.path()))
            .collect();
        dirs.sort();
        for d in dirs {
            if !out.contains(&d) {
                out.push(d);
            }
        }
    }
    out
}

pub fn base_dir() -> PathBuf {
    dirs::home_dir()
        .expect("Cannot determine home directory")
        .join(".memm")
}

pub fn dir(name: &str) -> PathBuf {
    base_dir().join(name)
}

pub fn exists(name: &str) -> bool {
    dir(name).is_dir()
}

pub fn validate_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(())
    } else {
        Err("Name must be lowercase alphanumeric with hyphens (not leading)".to_string())
    }
}

pub fn create(name: &str, dirs: &[String]) -> Result<PathBuf, String> {
    validate_name(name)?;
    let d = dir(name);
    if d.exists() {
        return Err(format!("Project '{name}' already exists"));
    }
    fs::create_dir_all(&d).map_err(|e| format!("Failed to create {}: {e}", d.display()))?;
    let write = |file: &str, body: String| {
        fs::write(d.join(file), body).map_err(|e| format!("Failed to write {file}: {e}"))
    };
    write("README.md", readme(name, None, dirs))?;
    write("RESULTS.md", "# RESULTS\n".to_string())?;
    write("NOTES.md", "# NOTES\n".to_string())?;
    Ok(d)
}

/// 最終利用時刻。プロジェクト直下のファイルの最新の更新時刻。
pub fn last_used(name: &str) -> Option<SystemTime> {
    let d = dir(name);
    let mut latest = fs::metadata(&d).and_then(|m| m.modified()).ok();
    if let Ok(rd) = fs::read_dir(&d) {
        for e in rd.flatten() {
            if let Ok(t) = e.metadata().and_then(|m| m.modified()) {
                if latest.map_or(true, |l| t > l) {
                    latest = Some(t);
                }
            }
        }
    }
    latest
}

/// 最終利用が新しい順。
pub fn list() -> Vec<String> {
    let base = base_dir();
    let Ok(rd) = fs::read_dir(&base) else {
        return vec![];
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort_by(|a, b| last_used(b).cmp(&last_used(a)).then(a.cmp(b)));
    names
}

#[derive(Deserialize, Default, Debug)]
pub struct Meta {
    #[serde(rename = "lookupDirs")]
    pub dirs: Option<Vec<DirEntry>>,
    #[allow(dead_code)] // ファイルごとの用途(人間用 / agent用)。memm は読み取らない
    pub files: Option<std::collections::BTreeMap<String, String>>,
    #[serde(rename = "forAgents")]
    #[allow(dead_code)] // エージェントが読むための欄。memm は読み取らない
    pub for_agents: Option<String>,
}

#[derive(Deserialize, Debug)]
pub struct DirEntry {
    pub path: String,
    #[allow(dead_code)] // スキーマ上は存在する。表示は今後
    pub note: Option<String>,
}

fn frontmatter(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("---\n")?;
    let end = rest.find("\n---")?;
    Some(&rest[..end])
}

/// frontmatter を除いた本文を返す。frontmatter がなければ全体。
fn body(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---\n") else {
        return text;
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        offset += line.len();
        if line.trim_end() == "---" {
            return &rest[offset..];
        }
    }
    text
}

/// 本文の最初の、空でも見出しでもない行。
fn first_body_line(text: &str) -> Option<String> {
    body(text)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
}

/// 一覧に出す、README 本文の最初の1行。
pub fn body_line(name: &str) -> Option<String> {
    let text = fs::read_to_string(dir(name).join("README.md")).ok()?;
    first_body_line(&text)
}

/// README の本文に、見出し以外の内容(指示)があるか。
pub fn has_instruction(name: &str) -> bool {
    body_line(name).is_some()
}

/// README の末尾に段落として足す。空なら何もしない。
pub fn append_body(name: &str, text: &str) -> Result<(), String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    let path = dir(name).join("README.md");
    let mut s = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s.push_str(&format!("\n{text}\n"));
    fs::write(&path, s).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn meta(name: &str) -> Meta {
    let Ok(text) = fs::read_to_string(dir(name).join("README.md")) else {
        return Meta::default();
    };
    let Some(fm) = frontmatter(&text) else {
        return Meta::default();
    };
    match serde_yaml::from_str(fm) {
        Ok(m) => m,
        Err(e) => {
            crate::ui::warn(&format!("cannot parse frontmatter of {name}/README.md: {e}"));
            Meta::default()
        }
    }
}

fn is_managed_key_line(line: &str) -> bool {
    MANAGED_KEYS
        .iter()
        .any(|k| line.strip_prefix(k).is_some_and(|r| r.starts_with(':')))
}

/// frontmatter の管理キー(files, forAgents)を MANAGED で置き換えた文字列を返す。
/// それ以外の行(summary, lookupDirs, コメント, 本文)はそのまま残す。
/// frontmatter が壊れている(閉じていない)場合は None。
fn apply_managed(text: &str) -> Option<String> {
    if !text.starts_with("---\n") {
        return Some(format!("---\n{MANAGED}---\n\n{text}"));
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let close = lines
        .iter()
        .skip(1)
        .position(|l| l.trim_end() == "---")?
        + 1;
    let mut out = String::from("---\n");
    let mut i = 1;
    while i < close {
        let line = lines[i];
        if is_managed_key_line(line) {
            // キー行と、それに続くインデント行(ブロックスカラー、子要素)を読み飛ばす
            i += 1;
            while i < close
                && (lines[i].starts_with([' ', '\t']) || lines[i].trim().is_empty())
            {
                i += 1;
            }
            continue;
        }
        out.push_str(line);
        if !line.ends_with('\n') {
            out.push('\n');
        }
        i += 1;
    }
    out.push_str(MANAGED);
    for l in &lines[close..] {
        out.push_str(l);
    }
    Some(out)
}

/// README の frontmatter の管理キーを最新にする。変更があったときだけ書き込む。
pub fn refresh_frontmatter(name: &str) -> Result<bool, String> {
    let path = dir(name).join("README.md");
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let Some(updated) = apply_managed(&text) else {
        return Err(format!(
            "{}: frontmatter is not closed. Not updated",
            path.display()
        ));
    };
    if updated == text {
        return Ok(false);
    }
    fs::write(&path, updated).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(true)
}

/// `~/.memm/<name>/` 配下のパスから <name> を求める。
pub fn from_path(path: &Path) -> Option<String> {
    // シンボリックリンク(macOS の /var → /private/var など)を解決して照合する
    let base = fs::canonicalize(base_dir()).ok()?;
    let path = fs::canonicalize(path).ok()?;
    let rel = path.strip_prefix(&base).ok()?;
    let name = rel.components().next()?.as_os_str().to_str()?;
    if name.starts_with('.') || !exists(name) {
        return None;
    }
    Some(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readme_with_lookup_dirs() {
        let dirs = vec!["~/repos/memm".to_string(), "~/a: b #c \"q\"".to_string()];
        let t = readme("x", None, &dirs);
        let m: Meta = serde_yaml::from_str(frontmatter(&t).unwrap()).unwrap();
        let paths: Vec<String> = m.dirs.unwrap().into_iter().map(|d| d.path).collect();
        assert_eq!(paths, dirs);
        // 管理キーの上書きで lookupDirs が消えない
        assert_eq!(apply_managed(&t).unwrap(), t);
        // 本文は見出しだけ(指示はまだない)
        assert_eq!(first_body_line(&t), None);
    }

    #[test]
    fn tilde_round_trip() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_tilde("~"), home);
        assert_eq!(expand_tilde("~/a/b"), home.join("a/b"));
        assert_eq!(expand_tilde("/tmp/x"), PathBuf::from("/tmp/x"));
        assert_eq!(to_tilde(&home.join("a/b")), "~/a/b");
        assert_eq!(to_tilde(Path::new("/tmp/x")), "/tmp/x");
    }

    #[test]
    fn candidates_list_child_dirs() {
        let root = std::env::temp_dir().join(format!("memm-cand-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["b", "a", ".hidden"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        fs::write(root.join("file.txt"), "").unwrap();
        let r = root.display().to_string();
        // 同じ root を2回渡しても重複しない
        let got = lookup_candidates(&[r.clone(), r.clone()]);
        assert_eq!(got, vec![format!("{r}/a"), format!("{r}/b")]);
        // 存在しない root は飛ばす
        assert!(lookup_candidates(&[format!("{r}/nope")]).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn name_validation() {
        assert!(validate_name("my-project1").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("-x").is_err());
        assert!(validate_name("Abc").is_err());
        assert!(validate_name(":x").is_err());
        assert!(validate_name("a b").is_err());
    }

    #[test]
    fn frontmatter_parse() {
        let text = "---\nlookupDirs:\n  - path: ~/a\n    note: n\nunknown: 1\n---\n\n# x\n";
        let fm = frontmatter(text).unwrap();
        let m: Meta = serde_yaml::from_str(fm).unwrap();
        assert_eq!(m.dirs.unwrap()[0].path, "~/a");
    }

    #[test]
    fn template_frontmatter_is_valid() {
        let text = readme_template("x", None);
        let m: Meta = serde_yaml::from_str(frontmatter(&text).unwrap()).unwrap();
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
        // 冪等
        assert_eq!(apply_managed(&new).unwrap(), new);
    }

    #[test]
    fn refresh_template_is_stable() {
        let t = readme_template("x", Some("認証基盤の移行を設計する"));
        assert_eq!(apply_managed(&t).unwrap(), t);
    }

    #[test]
    fn first_instruction_goes_to_body() {
        let t = readme_template("x", Some("  認証基盤の移行を設計する \n"));
        assert!(t.ends_with("# x\n\n認証基盤の移行を設計する\n"));
        // 空や空白だけなら本文に何も足さない
        assert!(readme_template("x", Some("  ")).ends_with("# x\n"));
        assert!(readme_template("x", None).ends_with("# x\n"));
        // frontmatter には入らない
        assert!(!frontmatter(&t).unwrap().contains("認証基盤"));
    }

    #[test]
    fn refresh_adds_frontmatter_when_missing() {
        let new = apply_managed("# hello\n").unwrap();
        assert!(new.starts_with("---\nfiles:\n"));
        assert!(new.ends_with("---\n\n# hello\n"));
        let m: Meta = serde_yaml::from_str(frontmatter(&new).unwrap()).unwrap();
        assert!(m.for_agents.is_some());
    }

    #[test]
    fn refresh_skips_unclosed_frontmatter() {
        assert!(apply_managed("---\nsummary: x\n# no close\n").is_none());
    }

    #[test]
    fn body_line_skips_frontmatter_and_headings() {
        let t = readme_template("x", Some("認証基盤の移行を設計する\n2行目"));
        assert_eq!(first_body_line(&t).as_deref(), Some("認証基盤の移行を設計する"));
        // 指示なしなら None(frontmatter の中身は拾わない)
        assert_eq!(first_body_line(&readme_template("x", None)), None);
        // frontmatter がない README
        assert_eq!(first_body_line("# t\n\n本文\n").as_deref(), Some("本文"));
        // 見出しが先に複数あっても飛ばす
        assert_eq!(first_body_line("# a\n## b\n\n本文\n").as_deref(), Some("本文"));
        // 閉じていない frontmatter は全体を本文として扱う
        assert!(first_body_line("---\nfoo: bar\n").is_some());
    }
}
