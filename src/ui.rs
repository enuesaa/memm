//! 利用者とのやりとり。何を聞き、何を見せるか。色は theme、描画は term / picker / input が持つ。

use crate::action;
use crate::config::{self, Config};
use crate::db;
use crate::editor::Editor;
use crate::frontmatter;
use crate::input::{Input, parse_yes_no};
use crate::picker;
use crate::project;
use crate::term::{self, emit, label_cell, truncate_width};
use crate::theme::{self, DIM, DONE, ERROR, SUB, TEXT, WARN};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use std::time::SystemTime;

pub enum Choice {
    Project(String),
    Create,
}

fn span(text: &str, style: Style) -> Span<'static> {
    Span::styled(text.to_string(), style)
}

fn heading(mark: Color, msg: &str) {
    emit(Line::from(vec![
        span("◆ ", theme::fg(mark)),
        span(msg, theme::bold(TEXT)),
    ]));
}

/// 空行。
pub fn gap() {
    emit(Line::default());
}

/// 済んだことの見出し。
pub fn done(msg: &str) {
    heading(DONE, msg);
}

/// 補足。
pub fn info(msg: &str) {
    emit(Line::from(vec![Span::raw("  "), span(msg, theme::fg(SUB))]));
}

/// 読んでほしい案内や、選んだ結果。補足より明るい。
pub fn guide(msg: &str) {
    emit(Line::from(vec![
        Span::raw("  "),
        span(msg, theme::fg(TEXT)),
    ]));
}

pub fn warn(msg: &str) {
    emit(Line::from(vec![
        span("  ! ", theme::bold(WARN)),
        span(msg, theme::fg(WARN)),
    ]));
}

pub fn error(msg: &str) {
    emit(Line::from(vec![
        span("error ", theme::bold(ERROR)),
        span(msg, theme::fg(TEXT)),
    ]));
}

fn labeled(label: &str, value: &str, color: Color) {
    emit(Line::from(vec![
        Span::raw("  "),
        span(&label_cell(label), theme::fg(DIM)),
        span(value, theme::fg(color)),
    ]));
}

pub fn detail(label: &str, value: &str) {
    labeled(label, value, SUB);
}

/// 済んだ質問を1行で残す。`none` は、答えがないときに代わりに出す文字。
fn answered(label: &str, value: Option<&str>, none: &str) {
    match value {
        Some(v) => labeled(label, v, TEXT),
        None => labeled(label, none, DIM),
    }
}

fn relative_time(t: Option<SystemTime>) -> String {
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

fn to_items(projects: &[String]) -> Vec<picker::Item> {
    projects
        .iter()
        .map(|n| {
            picker::Item::new(
                n,
                &relative_time(project::last_used(n)),
                &project::body_line(n).unwrap_or_default(),
            )
        })
        .collect()
}

/// プロジェクトを選ばせる。None はキャンセル。
pub fn select(with_create: bool) -> Option<Choice> {
    let projects = project::list();
    if projects.is_empty() && !with_create {
        warn("No projects yet. Create one with `memm new`");
        return None;
    }
    if with_create {
        eprintln!();
    }
    match picker::pick(&to_items(&projects), with_create)? {
        picker::Picked::Item(i) => {
            guide(&projects[i]);
            Some(Choice::Project(projects[i].clone()))
        }
        picker::Picked::Create => Some(Choice::Create),
        picker::Picked::Many(_) => None,
    }
}

/// プロジェクトを複数選ばせる。None はキャンセル。
pub fn select_many() -> Option<Vec<String>> {
    let projects = project::list();
    if projects.is_empty() {
        warn("No projects");
        return None;
    }
    let picked = picker::pick_many(&to_items(&projects), None, &[], true)?;
    let names: Vec<String> = picked.into_iter().map(|i| projects[i].clone()).collect();
    guide(&names.join(", "));
    Some(names)
}

/// lookup を複数選択させる。今の値はチェックした状態で出し、候補になくても残せる。
/// 選べるものがなければ空で返す。None はキャンセル。
pub fn select_lookup(roots: &[String], current: &[String]) -> Option<Vec<String>> {
    let mut choices = current.to_vec();
    let candidates = project::lookup_candidates(roots);
    choices.extend(candidates.into_iter().filter(|c| !current.contains(c)));
    if choices.is_empty() {
        return Some(vec![]);
    }
    let items: Vec<picker::Item> = choices
        .iter()
        .map(|c| picker::Item::new(c, "", ""))
        .collect();
    let checked: Vec<usize> = (0..current.len()).collect();
    let picked = picker::pick_many(&items, Some("lookup"), &checked, false)?;
    let dirs: Vec<String> = picked.into_iter().map(|i| choices[i].clone()).collect();
    answered(
        "lookup",
        (!dirs.is_empty()).then(|| dirs.join(", ")).as_deref(),
        "none",
    );
    Some(dirs)
}

fn ask(label: &str, input: Input) -> Option<String> {
    let answer = term::run(input);
    answered(label, answer.as_deref(), "canceled");
    answer
}

pub fn ask_action_name() -> Option<String> {
    let input = Input::new("name", "review", |s| {
        db::validate_action_name(s)?;
        match db::Db::open()?.get_action(s)? {
            Some(_) => Err(format!("'{s}' already exists")),
            None => Ok(()),
        }
    });
    ask("name", input)
}

pub fn ask_description(current: &str) -> Option<String> {
    let input = Input::new("description", "empty to skip", |_| Ok(())).with_value(current);
    ask("description", input)
}

/// 複数行のプロンプトを書かせる。
pub fn ask_prompt(current: &str) -> Option<String> {
    let answer = term::run(Editor::new("prompt", "what the agent should do", current));
    let shown = answer.as_deref().map(|p| {
        let more = match p.lines().count() {
            1 => String::new(),
            n => format!(" ({n} lines)"),
        };
        let (width, _) = term::size();
        let room = width.saturating_sub(term::label_indent("prompt") + more.len());
        let first = p.lines().next().unwrap_or_default();
        format!("{}{more}", truncate_width(first, room))
    });
    answered("prompt", shown.as_deref(), "canceled");
    answer
}

pub fn select_action(actions: &[db::Action]) -> Option<usize> {
    let items: Vec<picker::Item> = actions
        .iter()
        .map(|a| picker::Item::new(&a.name, "", &a.description))
        .collect();
    picker::pick_one(&items, 0, &[])
}

pub enum Next {
    Action(db::Action),
    /// 前の相談を忘れて、新しい相談を始める
    Recreate,
    Renew,
}

/// プロジェクトを開いたときと、ビューアーから会話を止めた後に、次にすることを選ばせる。None は終了。
/// 相談、見直し、action、終了の順に並べる。
pub fn select_next(actions: Vec<db::Action>) -> Option<Next> {
    let row = |a: db::Action| {
        let item = picker::Item::new(&action::label(&a.name), "", &a.description);
        (item, Some(Next::Action(a)))
    };
    let (discuss, others): (Vec<_>, Vec<_>) =
        actions.into_iter().partition(|a| a.name == action::DISCUSS);
    let fixed = |name, about, next| (picker::Item::new(name, "", about), next);

    let mut rows: Vec<_> = discuss.into_iter().map(row).collect();
    rows.push(fixed(
        "discuss --recreate",
        "新しく相談する",
        Some(Next::Recreate),
    ));
    let renew = rows.len();
    rows.push(fixed("renew", "対象と指示を見直す", Some(Next::Renew)));
    rows.extend(others.into_iter().map(row));
    rows.push(fixed("exit", "", None));

    let (items, mut nexts): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    nexts.swap_remove(picker::pick_one(&items, 0, &[renew])?)
}

/// 設定の一覧から、変えるものを選ばせる。
pub fn select_setting(cfg: &Config, cursor: usize) -> Option<usize> {
    let items: Vec<picker::Item> = cfg
        .entries()
        .map(|(key, value, is_default)| {
            let value = if value.is_empty() { "-" } else { value };
            picker::Item::new(key, if is_default { "default" } else { "" }, value)
        })
        .collect();
    picker::pick_one(&items, cursor, &[])
}

pub fn select_agent(names: &[String], current: &str) -> Option<String> {
    let items: Vec<picker::Item> = names.iter().map(|n| picker::Item::new(n, "", "")).collect();
    let cursor = names.iter().position(|n| n == current).unwrap_or(0);
    picker::pick_one(&items, cursor, &[]).map(|i| names[i].clone())
}

/// 設定の値を直させる。空は、既定値に戻すこと。
pub fn ask_setting(key: &str, current: &str) -> Option<String> {
    let checked = key.to_string();
    let input = Input::new(key, "empty to reset to default", move |v| match v.trim() {
        "" => Ok(()),
        v => config::validate_value(&checked, v),
    });
    term::run(input.with_value(current)).map(|v| v.trim().to_string())
}

pub fn ask_name() -> Option<String> {
    let input = Input::new("name", "my-project", |s| {
        project::validate_name(s)?;
        if project::exists(s) {
            return Err(format!("'{s}' already exists"));
        }
        Ok(())
    });
    ask("name", input)
}

/// 最初の指示を聞く。見出しだけのものは、指示がないとみなす。None はキャンセル。
pub fn ask_first_prompt() -> Option<String> {
    let input = Input::new("instruction", "what to discuss", |s| {
        let found = frontmatter::first_body_line(s);
        found
            .map(|_| ())
            .ok_or_else(|| "Write an instruction".to_string())
    });
    ask("instruction", input)
}

/// 確認する。空の Enter とキャンセルは No。
pub fn confirm(msg: &str) -> bool {
    // 名前が長くても (y/N) は必ず見せる
    let (width, _) = term::size();
    let shown = truncate_width(msg, width.saturating_sub(20));
    let input = Input::new(&format!("{shown} (y/N)"), "", |s| {
        parse_yes_no(s)
            .map(|_| ())
            .ok_or_else(|| "Answer y or n".to_string())
    });
    let answer = term::run(input).and_then(|s| parse_yes_no(&s));
    answered(
        msg,
        answer.map(|yes| if yes { "Yes" } else { "No" }),
        "canceled",
    );
    answer.unwrap_or(false)
}
