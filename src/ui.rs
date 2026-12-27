use crate::project;
use std::time::SystemTime;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub enum Choice {
    Project(String),
    Create,
}

pub fn relative_time(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return "-".to_string() };
    let secs = SystemTime::now()
        .duration_since(t)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    match secs {
        0..=59 => "たった今".to_string(),
        60..=3599 => format!("{}分前", secs / 60),
        3600..=86399 => format!("{}時間前", secs / 3600),
        86400..=172799 => "昨日".to_string(),
        _ => format!("{}日前", secs / 86400),
    }
}

/// 表示幅 `max` に収める。超えたら末尾を … にする。
pub fn truncate_width(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw > max.saturating_sub(1) {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

fn pad(s: &str, width: usize) -> String {
    let w = s.width();
    format!("{s}{}", " ".repeat(width.saturating_sub(w)))
}

/// 一覧の1行。本文は端末の幅に収めて、あふれたら … にする。
fn row(name: &str, name_w: usize, time_w: usize, body_w: usize) -> String {
    let time = pad(&relative_time(project::last_used(name)), time_w);
    let body = project::body_line(name).unwrap_or_default();
    let body = truncate_width(&body, body_w);
    format!("{}  {}  {}", pad(name, name_w), time, body)
}

/// 本文に使える表示幅。選択マーク(2)と余白を引く。
fn body_width(name_w: usize, time_w: usize) -> usize {
    let (_, cols) = console::Term::stderr().size();
    let used = name_w + time_w + 4 + 2 + 1;
    (cols as usize).saturating_sub(used).max(10)
}

/// プロジェクトを選ばせる。`with_create` なら一番下に create new を出す。
pub fn select(with_create: bool) -> Option<Choice> {
    let projects = project::list();
    if projects.is_empty() && !with_create {
        eprintln!("No projects yet. Create one with: memm new");
        return None;
    }
    let name_w = projects.iter().map(|n| n.width()).max().unwrap_or(0);
    let time_w = 10;
    let body_w = body_width(name_w, time_w);
    let mut items: Vec<String> = projects.iter().map(|n| row(n, name_w, time_w, body_w)).collect();
    if with_create {
        items.push("+ create new".to_string());
    }
    let result = dialoguer::Select::new()
        .with_prompt("Select project")
        .items(&items)
        .default(0)
        .interact_opt();
    // Ctrl-C でキャンセルされると dialoguer がカーソルを隠したままにするので戻す
    let _ = console::Term::stderr().show_cursor();
    let i = result.ok().flatten()?;
    if i < projects.len() {
        Some(Choice::Project(projects[i].clone()))
    } else {
        Some(Choice::Create)
    }
}

pub fn ask_name() -> Option<String> {
    let result = dialoguer::Input::<String>::new()
        .with_prompt("Project name")
        .validate_with(|s: &String| {
            project::validate_name(s)?;
            if project::exists(s) {
                return Err(format!("'{s}' already exists"));
            }
            Ok(())
        })
        .interact_text();
    let _ = console::Term::stderr().show_cursor();
    result.ok()
}

/// lookupDirs を複数選択させる。候補がなければ空で返す。None はキャンセル。
pub fn select_lookup_dirs(roots: &[String]) -> Option<Vec<String>> {
    let candidates = project::lookup_candidates(roots);
    if candidates.is_empty() {
        if roots.is_empty() {
            eprintln!(
                "hint: `memm config set lookup.roots \"~/repos\"` で lookupDirs の候補を出せます"
            );
        }
        return Some(vec![]);
    }
    let result = dialoguer::MultiSelect::new()
        .with_prompt("lookupDirs (Space で選択 / Enter で確定)")
        .items(&candidates)
        .interact_opt();
    let _ = console::Term::stderr().show_cursor();
    let picked = result.ok().flatten()?;
    Some(picked.into_iter().map(|i| candidates[i].clone()).collect())
}

/// 最初の指示を聞く。空でもよい。None はキャンセル。
pub fn ask_first_prompt() -> Option<String> {
    let result = dialoguer::Input::<String>::new()
        .with_prompt("First instruction (empty to skip)")
        .allow_empty(true)
        .interact_text();
    let _ = console::Term::stderr().show_cursor();
    result.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_by_display_width() {
        assert_eq!(truncate_width("abc", 20), "abc");
        // 全角10文字 = 幅20 はそのまま
        assert_eq!(truncate_width("あいうえおかきくけこ", 20), "あいうえおかきくけこ");
        // 11文字は幅19+… に切り詰め
        let t = truncate_width("あいうえおかきくけこさ", 20);
        assert!(t.width() <= 20);
        assert!(t.ends_with('…'));
    }
}
