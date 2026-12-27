//! 端末の対話と表示。プロジェクトの一覧は ratatui(picker.rs)、それ以外のプロンプトは inquire、色は console を使う。

use crate::picker;
use crate::project;
use console::style;
use inquire::ui::{Attributes, Color, RenderConfig, StyleSheet, Styled};
use inquire::validator::Validation;
use std::time::SystemTime;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub enum Choice {
    Project(String),
    Create,
}

/// プロンプトの見た目を決める。main の最初に1回だけ呼ぶ。
pub fn init() {
    let accent = Color::Rgb { r: 0xE5, g: 0xC0, b: 0x7B }; // 黄色寄りのオレンジ。picker と同じ
    let dim = Color::DarkGrey;
    let cfg = RenderConfig::default()
        .with_prompt_prefix(Styled::new("◆").with_fg(accent))
        .with_answered_prompt_prefix(Styled::new("◇").with_fg(dim))
        .with_highlighted_option_prefix(Styled::new("❯").with_fg(accent))
        .with_scroll_up_prefix(Styled::new("↑").with_fg(dim))
        .with_scroll_down_prefix(Styled::new("↓").with_fg(dim))
        .with_selected_checkbox(Styled::new("◉").with_fg(accent))
        .with_unselected_checkbox(Styled::new("◯").with_fg(dim))
        .with_selected_option(Some(
            StyleSheet::new().with_fg(accent).with_attr(Attributes::BOLD),
        ))
        .with_help_message(StyleSheet::new().with_fg(dim))
        .with_answer(StyleSheet::new().with_fg(accent))
        .with_canceled_prompt_indicator(Styled::new("canceled").with_fg(dim));
    inquire::set_global_render_config(cfg);
}

// ---- メッセージ ----

/// 強調色(#E5C07B)で塗る。picker と inquire と同じ色にする。
fn amber(s: &str) -> String {
    use ratatui::crossterm::style::{Color as C, Stylize};
    s.with(C::Rgb { r: 0xE5, g: 0xC0, b: 0x7B }).to_string()
}

/// 区切りの見出し。前に空行を入れる。
pub fn step(msg: &str) {
    eprintln!("\n{} {}", amber("◆"), style(msg).bold());
}

/// 補足。見出しの下に字下げして薄く出す。
pub fn info(msg: &str) {
    eprintln!("  {}", style(msg).dim());
}

pub fn warn(msg: &str) {
    eprintln!("  {} {}", style("!").yellow().bold(), style(msg).yellow());
}

pub fn error(msg: &str) {
    eprintln!("\n{} {}", style("error").red().bold(), msg);
}

// ---- 一覧の組み立て ----

pub fn relative_time(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return "-".to_string() };
    let secs = SystemTime::now()
        .duration_since(t)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    match secs {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86399 => format!("{}h ago", secs / 3600),
        86400..=172799 => "yesterday".to_string(),
        _ => format!("{}d ago", secs / 86400),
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

pub fn pad(s: &str, width: usize) -> String {
    let w = s.width();
    format!("{s}{}", " ".repeat(width.saturating_sub(w)))
}

// ---- プロンプト ----

/// プロジェクトを選ばせる。`with_create` なら一番下に、空行を空けて create new を出す。
pub fn select(with_create: bool) -> Option<Choice> {
    let projects = project::list();
    if projects.is_empty() && !with_create {
        warn("No projects yet. Create one with `memm new`");
        return None;
    }
    let items: Vec<picker::Item> = projects
        .iter()
        .map(|n| picker::Item {
            name: n.clone(),
            time: relative_time(project::last_used(n)),
            body: project::body_line(n).unwrap_or_default(),
        })
        .collect();
    eprintln!();
    let picked = picker::pick(&items, with_create)?;
    match picked {
        picker::Picked::Item(i) => {
            answered(&projects[i]);
            Some(Choice::Project(projects[i].clone()))
        }
        picker::Picked::Create => {
            answered("create new");
            Some(Choice::Create)
        }
    }
}

/// 選んだ結果を1行で残す(inquire の回答済みの表示と揃える)。
fn answered(s: &str) {
    eprintln!("{} {}", style("◇").dim(), amber(s));
}

pub fn ask_name() -> Option<String> {
    eprintln!();
    inquire::Text::new("name")
        .with_placeholder("my-project")
        .with_validator(|s: &str| {
            let checked = project::validate_name(s).and_then(|_| {
                if project::exists(s) {
                    Err(format!("'{s}' already exists"))
                } else {
                    Ok(())
                }
            });
            Ok::<Validation, inquire::CustomUserError>(match checked {
                Ok(()) => Validation::Valid,
                Err(e) => Validation::Invalid(e.into()),
            })
        })
        .prompt_skippable()
        .ok()
        .flatten()
}

/// lookupDirs を複数選択させる。候補がなければ空で返す。None はキャンセル。
pub fn select_lookup_dirs(roots: &[String]) -> Option<Vec<String>> {
    let candidates = project::lookup_candidates(roots);
    if candidates.is_empty() {
        if roots.is_empty() {
            info("Set candidates with `memm config set lookup.roots \"~/repos\"`");
        }
        return Some(vec![]);
    }
    eprintln!();
    inquire::MultiSelect::new("lookupDirs", candidates)
        .with_page_size(15)
        .prompt_skippable()
        .ok()
        .flatten()
}

/// 最初の指示を聞く。空でもよい。None はキャンセル。
pub fn ask_first_prompt() -> Option<String> {
    eprintln!();
    inquire::Text::new("instruction")
        .with_placeholder("empty to skip")
        .prompt_skippable()
        .ok()
        .flatten()
}

pub fn confirm(msg: &str) -> bool {
    eprintln!();
    inquire::Confirm::new(msg)
        .with_default(false)
        .prompt_skippable()
        .ok()
        .flatten()
        .unwrap_or(false)
}

/// カーソルを表示に戻す。エージェントが隠したまま終了することがあるので、memm の終了時に必ず呼ぶ。
pub fn restore_terminal() {
    let _ = console::Term::stderr().show_cursor();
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
