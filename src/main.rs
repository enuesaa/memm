mod action;
mod config;
mod db;
mod editor;
mod frontmatter;
mod input;
mod launch;
mod picker;
mod project;
mod term;
mod text;
mod theme;
mod ui;
mod web;

use clap::{Parser, Subcommand};
use std::process::exit;

#[derive(Parser)]
#[command(
    about = "Project workspace manager for coding agents",
    disable_help_subcommand = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new project and start the agent
    #[command(visible_alias = "n")]
    New,
    /// Open a project and choose what to do next
    #[command(visible_alias = "r")]
    Resume { name: Option<String> },
    /// Remove projects (pick from the list)
    #[command(visible_alias = "p")]
    Prune,
    /// Manage actions
    Action {
        #[command(subcommand)]
        command: action::ActionCmd,
    },
    /// Open the settings screen, or use a subcommand
    Config {
        #[command(subcommand)]
        command: Option<config::ConfigCmd>,
    },
    /// `discuss`, `apply` or `:<action>`, with an optional note, runs an action. `:` lists actions.
    /// `discuss` and `apply` continue their last conversation unless `--recreate` is given
    #[command(external_subcommand)]
    External(Vec<String>),
}

fn main() {
    let cli = Cli::parse();
    // エージェントの実行中に Ctrl-C を押しても、memm だけが先に死なないようにする。
    // Ctrl-C はエージェントにも届くので、止めるかどうかはエージェントが決める。
    let _ = ctrlc::set_handler(|| {});
    let result = match cli.command {
        None => cmd_default(),
        Some(Cmd::New) => cmd_new(),
        Some(Cmd::Resume { name }) => cmd_resume(name),
        Some(Cmd::Prune) => cmd_prune(),
        Some(Cmd::Action { command }) => action::manage(command),
        Some(Cmd::Config { command }) => config::manage(command),
        Some(Cmd::External(args)) => action::run(&args),
    };
    // エージェントがカーソルを隠したまま終わることがある
    term::show_cursor();
    match result {
        Ok(code) => exit(code),
        Err(e) => {
            ui::error(&e);
            exit(1);
        }
    }
}

type Res = Result<i32, String>;

fn cmd_default() -> Res {
    term::require_terminal()?;
    match ui::select(true) {
        Some(ui::Choice::Project(name)) => {
            // 選ばせずに、前の議論の続きを始める。ほかのことは `memm resume` か、会話を止めた後に選べる
            let cfg = config::Config::load()?;
            let dir = project::dir(&name);
            launch::prepare(&cfg, &dir, &name);
            ui::gap();
            launch::converse(&cfg, &dir, &name, launch::discussion(false)?)
        }
        Some(ui::Choice::Create) => cmd_new(),
        None => Ok(0),
    }
}

fn cmd_new() -> Res {
    term::require_terminal()?;
    let cfg = config::Config::load()?;
    launch::check(&cfg)?;
    let Some(name) = ui::ask_name() else {
        return Ok(0);
    };
    let Some(dirs) = ui::select_lookup(&cfg.lookup_roots(), &[]) else {
        return Ok(0);
    };
    let dir = project::create(&name, &dirs)?;
    ui::done(&format!("created {}", project::to_tilde(&dir)));
    launch::hear(&cfg, &dir, &name)?;
    if project::body_line(&name).is_none() {
        let Some(first) = ui::ask_first_prompt() else {
            return Ok(0);
        };
        project::append_body(&name, &first)?;
    }
    launch::open_editor(&cfg, &dir, &name);
    ui::gap();
    launch::converse(&cfg, &dir, &name, launch::discussion(true)?)
}

fn cmd_resume(name: Option<String>) -> Res {
    if let Some(name) = name {
        return resume_project(&name);
    }
    term::require_terminal()?;
    match ui::select(false) {
        Some(ui::Choice::Project(name)) => resume_project(&name),
        _ => Ok(0),
    }
}

fn resume_project(name: &str) -> Res {
    project::validate_name(name)?;
    if !project::exists(name) {
        return Err(format!("Project '{name}' does not exist"));
    }
    term::require_terminal()?;
    let dir = project::dir(name);
    let cfg = config::Config::load()?;
    ui::gap();
    // ブラウザを開くと入力先が移るので、選び終えてから開く
    let Some(talk) = launch::choose(&cfg, &dir, name)? else {
        return Ok(0);
    };
    launch::prepare(&cfg, &dir, name);
    launch::converse(&cfg, &dir, name, talk)
}

fn cmd_prune() -> Res {
    term::require_terminal()?;
    let Some(names) = ui::select_many() else {
        return Ok(0);
    };
    let msg = match names.as_slice() {
        [one] => format!("Remove {one}? This cannot be undone"),
        many => format!("Remove {} projects? This cannot be undone", many.len()),
    };
    if !ui::confirm(&msg) {
        return Ok(0);
    }
    let mut code = 0;
    for name in &names {
        let forget = || db::Db::open()?.forget_project(name);
        match project::remove(name).and_then(|()| forget()) {
            Ok(()) => ui::info(&format!("removed {name}")),
            Err(e) => {
                ui::warn(&e);
                code = 1;
            }
        }
    }
    Ok(code)
}
