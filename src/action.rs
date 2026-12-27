//! action。名前を付けたプロンプトの管理と実行。

use crate::{Res, config, db, launch, project, term, ui};
use clap::Subcommand;

/// 最初からある action(名前, 説明, プロンプト)。`action edit` で上書きでき、`action rm` で元に戻る。
pub const BUILTIN: [(&str, &str, &str); 1] = [(
    "modify",
    "調査の結論に沿って修正する",
    "\
今回は調査ではなく、修正を頼みます。lookupDirs を変更してかまいません。
- RESULTS.md と NOTES.md を読み、調査の結論に沿って修正する。
- 結論がない、または方針を決めきれない場合は、変更する前に私に確認する。
- 頼んだ範囲だけを変更し、テストなどで動作を確かめる。コミットと push はしない。
- 変更した内容と確認の結果を RESULTS.md に、経緯を NOTES.md に書く。",
)];

pub fn builtin(name: &str) -> Option<db::Action> {
    let (name, description, prompt) = BUILTIN.into_iter().find(|(n, _, _)| *n == name)?;
    Some(db::Action {
        name: name.to_string(),
        description: description.to_string(),
        prompt: prompt.to_string(),
    })
}

#[derive(Subcommand)]
pub enum ActionCmd {
    /// Add an action
    Add {
        name: Option<String>,
        #[arg(short, long)]
        description: Option<String>,
    },
    /// Edit an action (pick from the list without a name)
    Edit { name: Option<String> },
    /// List actions
    Ls,
    /// Remove an action (a built-in one is reset to its default)
    Rm { name: String },
}

pub fn manage(cmd: ActionCmd) -> Res {
    let db = db::Db::open()?;
    match cmd {
        ActionCmd::Add { name, description } => add(&db, name, description)?,
        ActionCmd::Edit { name } => edit(&db, name)?,
        ActionCmd::Ls => return print_all(&db),
        ActionCmd::Rm { name } => {
            let removed = db.remove_action(&name)?;
            match (removed, builtin(&name).is_some()) {
                (true, true) => println!("Reset '{name}' to default"),
                (true, false) => println!("Removed '{name}'"),
                (false, true) => {
                    return Err(format!("'{name}' is built-in and cannot be removed"));
                }
                (false, false) => return Err(format!("Action '{name}' not found")),
            }
        }
    }
    Ok(0)
}

fn add(db: &db::Db, name: Option<String>, description: Option<String>) -> Result<(), String> {
    if let Some(name) = &name {
        db::validate_action_name(name)?;
        if db.get_action(name)?.is_some() {
            return Err(format!(
                "Action '{name}' already exists. Use: memm action edit {name}"
            ));
        }
    }
    term::require_terminal()?;
    let Some(name) = name.or_else(ui::ask_action_name) else {
        return Ok(());
    };
    let Some(description) = description.or_else(|| ui::ask_description("")) else {
        return Ok(());
    };
    let Some(prompt) = ui::ask_prompt("") else {
        return Ok(());
    };
    db.upsert_action(&name, &description, &prompt)?;
    ui::done(&format!("added {name}"));
    ui::guide(&format!("Run it with: memm :{name}"));
    Ok(())
}

fn edit(db: &db::Db, name: Option<String>) -> Result<(), String> {
    let action = match name {
        Some(name) => db
            .get_action(&name)?
            .ok_or_else(|| format!("Action '{name}' not found"))?,
        None => {
            let mut actions = db.list_actions()?;
            term::require_terminal()?;
            let Some(i) = ui::select_action(&actions) else {
                return Ok(());
            };
            actions.swap_remove(i)
        }
    };
    term::require_terminal()?;
    ui::detail("name", &action.name);
    let Some(description) = ui::ask_description(&action.description) else {
        return Ok(());
    };
    let Some(prompt) = ui::ask_prompt(&action.prompt) else {
        return Ok(());
    };
    db.upsert_action(&action.name, &description, &prompt)?;
    ui::done(&format!("updated {}", action.name));
    Ok(())
}

fn print_all(db: &db::Db) -> Res {
    for a in db.list_actions()? {
        println!("{:<16} {}", a.name, a.description);
    }
    Ok(0)
}

/// `memm :<name>`。`~/.memm/<name>/` の配下ならそのプロジェクトで、それ以外は選ばせて実行する。
pub fn run(args: &[String]) -> Res {
    let first = args.first().map(String::as_str).unwrap_or("");
    let Some(name) = first.strip_prefix(':') else {
        return Err(format!("unknown command '{first}'"));
    };
    let db = db::Db::open()?;
    if name.is_empty() {
        return print_all(&db);
    }
    let action = db
        .get_action(name)?
        .ok_or_else(|| format!("Action '{name}' not found. See: memm :"))?;

    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let project = match project::from_path(&cwd) {
        Some(p) => p,
        None => {
            term::require_terminal()?;
            match ui::select(false) {
                Some(ui::Choice::Project(p)) => p,
                _ => return Ok(0),
            }
        }
    };
    let cfg = config::Config::load()?;
    launch::start(
        &cfg,
        &project::dir(&project),
        &project,
        Some(&action.prompt),
    )
}
