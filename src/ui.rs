use crate::project;
use std::time::SystemTime;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const SUMMARY_WIDTH: usize = 20; // 全角10文字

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

fn row(name: &str, name_w: usize, time_w: usize) -> String {
    let time = pad(&relative_time(project::last_used(name)), time_w);
    let summary = project::meta(name).summary.unwrap_or_default();
    let summary = truncate_width(summary.trim(), SUMMARY_WIDTH);
    format!("{}  {}  {}", pad(name, name_w), time, summary)
}

/// プロジェクトを選ばせる。`with_create` なら一番下に create new を出す。
pub fn select(with_create: bool) -> Option<Choice> {
    let projects = project::list();
    if projects.is_empty() && !with_create {
        eprintln!("No projects yet. Create one with: memm new <name>");
        return None;
    }
    let name_w = projects.iter().map(|n| n.width()).max().unwrap_or(0);
    let time_w = 10;
    let mut items: Vec<String> = projects.iter().map(|n| row(n, name_w, time_w)).collect();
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
        .validate_with(|s: &String| project::validate_name(s))
        .interact_text();
    let _ = console::Term::stderr().show_cursor();
    result.ok()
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
