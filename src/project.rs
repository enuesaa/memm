use crate::frontmatter::{self, Meta};
use std::cmp::Reverse;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

fn expand_tilde(p: &str) -> PathBuf {
    let home = dirs::home_dir();
    match (p, home) {
        ("~", Some(h)) => h,
        (p, Some(h)) if p.starts_with("~/") => h.join(&p[2..]),
        (p, _) => PathBuf::from(p),
    }
}

/// ホーム配下なら `~/...` の形にする。
pub fn to_tilde(p: &Path) -> String {
    match dirs::home_dir()
        .as_deref()
        .and_then(|h| p.strip_prefix(h).ok())
    {
        Some(rel) => format!("~/{}", rel.display()),
        None => p.display().to_string(),
    }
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
        dirs.retain(|d| !out.contains(d));
        out.extend(dirs);
    }
    out
}

fn base_dir() -> PathBuf {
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
    write("README.md", frontmatter::readme(name, dirs))?;
    write("RESULTS.md", "# RESULTS\n".to_string())?;
    write("NOTES.md", "# NOTES\n".to_string())?;
    Ok(d)
}

/// 最終利用時刻。プロジェクト直下のファイルの最新の更新時刻。
pub fn last_used(name: &str) -> Option<SystemTime> {
    let d = dir(name);
    let children = fs::read_dir(&d)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.metadata());
    std::iter::once(fs::metadata(&d))
        .chain(children)
        .filter_map(|m| m.and_then(|m| m.modified()).ok())
        .max()
}

/// 最終利用が新しい順。
pub fn list() -> Vec<String> {
    let Ok(rd) = fs::read_dir(base_dir()) else {
        return vec![];
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort_by_cached_key(|n| (Reverse(last_used(n)), n.clone()));
    names
}

fn readme_path(name: &str) -> PathBuf {
    dir(name).join("README.md")
}

fn read_readme(name: &str) -> Result<String, String> {
    let path = readme_path(name);
    fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
}

/// 内容が変わったときだけ書く。最終利用をファイルの更新時刻から求めているため。
fn update_readme(name: &str, current: &str, updated: &str) -> Result<(), String> {
    if updated == current {
        return Ok(());
    }
    let path = readme_path(name);
    fs::write(&path, updated).map_err(|e| format!("{}: {e}", path.display()))
}

/// README の本文のうち、見出しを除いた最初の行。指示がなければ None。
pub fn body_line(name: &str) -> Option<String> {
    frontmatter::first_body_line(&read_readme(name).ok()?)
}

/// README の末尾に段落として足す。
pub fn append_body(name: &str, text: &str) -> Result<(), String> {
    let current = read_readme(name)?;
    update_readme(name, &current, &frontmatter::append_body(&current, text))
}

pub fn meta(name: &str) -> Meta {
    let Ok(text) = read_readme(name) else {
        return Meta::default();
    };
    frontmatter::parse(&text).unwrap_or_else(|e| {
        crate::ui::warn(&format!(
            "cannot parse frontmatter of {name}/README.md: {e}"
        ));
        Meta::default()
    })
}

/// frontmatter の管理キーを最新にする。
pub fn refresh_frontmatter(name: &str) -> Result<(), String> {
    let current = read_readme(name)?;
    let updated = frontmatter::apply_managed(&current).ok_or_else(|| {
        let path = readme_path(name);
        format!("{}: frontmatter is not closed. Not updated", path.display())
    })?;
    update_readme(name, &current, &updated)
}

/// プロジェクトを削除する。`~/.memm/` の直下以外は消さない。
pub fn remove(name: &str) -> Result<(), String> {
    if name.is_empty() || name.contains('/') || name.starts_with('.') {
        return Err(format!("cannot remove '{name}': invalid name"));
    }
    fs::remove_dir_all(dir(name)).map_err(|e| format!("cannot remove {name}: {e}"))
}

/// `~/.memm/<name>/` 配下のパスから <name> を求める。
pub fn from_path(path: &Path) -> Option<String> {
    // macOS の /var → /private/var のようなリンクを解決して照合する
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
        let got = lookup_candidates(&[r.clone(), r.clone()]);
        assert_eq!(got, vec![format!("{r}/a"), format!("{r}/b")]);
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
}
