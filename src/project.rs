use crate::frontmatter;
use nix::libc::{O_NOFOLLOW, O_NONBLOCK};
use std::cmp::Reverse;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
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

/// lookup の候補。各 root の直下のディレクトリ(隠しディレクトリを除く)を `~/...` の形で返す。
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

/// `~/.memm`。プロジェクトと DB の置き場。
fn base_dir() -> PathBuf {
    dirs::home_dir()
        .expect("Cannot determine home directory")
        .join(".memm")
}

/// `~/.memm` を用意する。ほかの利用者からは読めないようにする。
pub fn ensure_base_dir() -> Result<PathBuf, String> {
    let dir = base_dir();
    let failed = |e: std::io::Error| format!("{}: {e}", dir.display());
    fs::create_dir_all(&dir).map_err(failed)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).map_err(failed)?;
    Ok(dir)
}

pub fn dir(name: &str) -> PathBuf {
    base_dir().join(name)
}

/// リンクはプロジェクトとして扱わない。
pub fn exists(name: &str) -> bool {
    fs::symlink_metadata(dir(name)).is_ok_and(|m| m.is_dir())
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
    write("NOTE.md", "# NOTE\n".to_string())?;
    write("ARTIFACT.md", "# ARTIFACT\n".to_string())?;
    write("TIMELINE.md", "# TIMELINE\n".to_string())?;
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

/// 通常のファイルだけを開く。エージェントが README をリンクに替えても、外のファイルは読まない。
fn open_regular(path: &Path) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(path)?;
    match file.metadata()?.is_file() {
        true => Ok(file),
        false => Err(std::io::Error::other("not a regular file")),
    }
}

/// 隣に書いてから置き換える。書く直前にリンクに替えられても、外のファイルは書き換えない。
fn replace_file(path: &Path, text: &str) -> std::io::Result<()> {
    let mode = open_regular(path)?.metadata()?.permissions();
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.set_permissions(mode))
        .and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

fn read_readme(name: &str) -> Result<String, String> {
    let path = readme_path(name);
    let mut text = String::new();
    open_regular(&path)
        .and_then(|mut f| f.read_to_string(&mut text))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(text)
}

/// 内容が変わったときだけ書く。最終利用をファイルの更新時刻から求めているため。
fn update_readme(name: &str, current: &str, updated: &str) -> Result<(), String> {
    if updated == current {
        return Ok(());
    }
    let path = readme_path(name);
    replace_file(&path, updated).map_err(|e| format!("{}: {e}", path.display()))
}

/// README の本文のうち、見出しを除いた最初の行。指示がなければ None。
pub fn body_line(name: &str) -> Option<String> {
    frontmatter::first_body_line(&read_readme(name).ok()?)
}

/// README の (frontmatter, 本文)。`---` の行は含まない。
pub fn readme_parts(name: &str) -> Result<(String, String), String> {
    let text = read_readme(name)?;
    let (frontmatter, body) = frontmatter::split(&text);
    Ok((
        frontmatter.unwrap_or_default().to_string(),
        body.to_string(),
    ))
}

/// 聞き取りが済んでいれば、README の内容を返す。
pub fn heard(name: &str) -> Option<String> {
    read_readme(name).ok().filter(|t| frontmatter::is_heard(t))
}

/// README の末尾に段落として足す。
pub fn append_body(name: &str, text: &str) -> Result<(), String> {
    let current = read_readme(name)?;
    update_readme(name, &current, &frontmatter::append_body(&current, text))
}

/// 見に行くディレクトリ。
pub fn lookup(name: &str) -> Result<Vec<String>, String> {
    let meta = frontmatter::parse(&read_readme(name)?)
        .map_err(|e| format!("cannot parse frontmatter of {name}/README.md: {e}"))?;
    let dirs = meta.dirs.unwrap_or_default();
    Ok(dirs.into_iter().map(|d| d.path).collect())
}

/// lookup を置き換える。
pub fn set_lookup(name: &str, dirs: &[String]) -> Result<(), String> {
    let current = read_readme(name)?;
    update_readme(name, &current, &frontmatter::set_lookup(&current, dirs)?)
}

/// frontmatter の管理キーを最新にする。
pub fn refresh_frontmatter(name: &str) -> Result<(), String> {
    let current = read_readme(name)?;
    let updated = frontmatter::apply_managed(&current)
        .map_err(|e| format!("{}: {e}. Not updated", readme_path(name).display()))?;
    update_readme(name, &current, &updated)
}

/// プロジェクトを削除する。`~/.memm/` の直下以外は消さない。
pub fn remove(name: &str) -> Result<(), String> {
    if !is_removable(name) {
        return Err(format!("cannot remove '{name}': invalid name"));
    }
    fs::remove_dir_all(dir(name)).map_err(|e| format!("cannot remove {name}: {e}"))
}

/// `~/.memm` そのものや、その外を指さない名前か。
fn is_removable(name: &str) -> bool {
    !name.is_empty() && !name.contains('/') && !name.starts_with('.')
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
    fn links_are_neither_read_nor_followed() {
        let root = std::env::temp_dir().join(format!("memm-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let (outside, readme) = (root.join("outside"), root.join("README.md"));
        fs::write(&outside, "x").unwrap();
        std::os::unix::fs::symlink(&outside, &readme).unwrap();
        assert!(open_regular(&readme).is_err() && replace_file(&readme, "y").is_err());
        assert!(open_regular(&root).is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "x");

        fs::remove_file(&readme).unwrap();
        fs::write(&readme, "old").unwrap();
        fs::set_permissions(&readme, fs::Permissions::from_mode(0o600)).unwrap();
        replace_file(&readme, "new").unwrap();
        assert_eq!(fs::read_to_string(&readme).unwrap(), "new");
        let mode = fs::metadata(&readme).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2); // 一時ファイルを残さない
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn only_direct_children_are_removable() {
        for name in ["", ".", "..", ".x", "/", "a/b", "../a"] {
            assert!(!is_removable(name), "{name}");
        }
        assert!(is_removable("Old_Name"));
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
