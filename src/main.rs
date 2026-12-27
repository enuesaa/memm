mod config;
mod db;
mod launch;
mod picker;
mod project;
mod ui;
mod web;

use clap::{Parser, Subcommand};
use std::process::exit;

#[derive(Parser)]
#[command(about = "Project workspace manager for coding agents", disable_help_subcommand = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new project and start the agent
    #[command(visible_alias = "n")]
    New,
    /// Resume a project
    #[command(visible_alias = "r")]
    Resume { name: Option<String> },
    /// Remove projects (pick from the list)
    Prune,
    /// Manage actions
    Action {
        #[command(subcommand)]
        command: ActionCmd,
    },
    /// Show or change settings
    Config {
        #[command(subcommand)]
        command: ConfigCmd,
    },
    /// `:<action>` runs an action. `:` lists actions
    #[command(external_subcommand)]
    External(Vec<String>),
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// List all settings
    Ls,
    /// Show a setting
    Get { key: String },
    /// Change a setting
    Set { key: String, value: String },
    /// Reset a setting to its default
    Unset { key: String },
}

#[derive(Subcommand)]
enum ActionCmd {
    /// Add an action (prompt is written in $EDITOR)
    Add {
        name: String,
        #[arg(short, long, default_value = "")]
        description: String,
    },
    /// Edit an action
    Edit { name: String },
    /// List actions
    Ls,
    /// Remove an action
    Rm { name: String },
}

fn main() {
    let cli = Cli::parse();
    ui::init();
    // エージェントの実行中に Ctrl-C を押しても、memm だけが先に死なないようにする。
    // Ctrl-C はエージェントにも届くので、止めるかどうかはエージェントが決める。
    let _ = ctrlc::set_handler(|| {});
    let result = match cli.command {
        None => cmd_default(),
        Some(Cmd::New) => cmd_new(),
        Some(Cmd::Resume { name }) => cmd_resume(name),
        Some(Cmd::Prune) => cmd_prune(),
        Some(Cmd::Action { command }) => cmd_action(command),
        Some(Cmd::Config { command }) => cmd_config(command),
        Some(Cmd::External(args)) => cmd_external(&args),
    };
    ui::restore_terminal();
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
    match ui::select(true) {
        Some(ui::Choice::Project(name)) => resume_project(&name),
        Some(ui::Choice::Create) => cmd_new(),
        None => Ok(0),
    }
}

fn cmd_new() -> Res {
    let Some(name) = ui::ask_name() else {
        return Ok(0);
    };
    project::validate_name(&name)?;
    if project::exists(&name) {
        return Err(format!("Project '{name}' already exists"));
    }
    let cfg = config::Config::load()?;
    let Some(dirs) = ui::select_lookup_dirs(&cfg.lookup_roots()) else {
        return Ok(0);
    };
    let dir = project::create(&name, &dirs)?;
    ui::step(&format!("created {name}"));
    ui::info(&dir.display().to_string());
    for d in &dirs {
        ui::info(&format!("lookupDir  {d}"));
    }
    launch::open_editor(&cfg, &dir, &name);

    // 聞き取り: 指示を README の本文に書かせる。終わったら本番を新規セッションで起動する
    ui::step("hearing");
    ui::info("Speak to the agent. Exit it once the instruction is written to README.md");
    launch::hear(&cfg, &dir, &name)?;
    if !project::has_instruction(&name) {
        ui::warn("No instruction in README.md");
        let Some(first) = ui::ask_first_prompt() else {
            return Ok(0);
        };
        project::append_body(&name, &first)?;
        if !project::has_instruction(&name) {
            ui::warn("No instruction. The agent is not started");
            return Ok(0);
        }
    }
    ui::step("starting agent");
    launch::start(&cfg, &dir, &name, None)
}

fn cmd_resume(name: Option<String>) -> Res {
    let name = match name {
        Some(n) => n,
        None => match ui::select(false) {
            Some(ui::Choice::Project(n)) => n,
            _ => return Ok(0),
        },
    };
    resume_project(&name)
}

fn resume_project(name: &str) -> Res {
    project::validate_name(name)?;
    if !project::exists(name) {
        return Err(format!("Project '{name}' does not exist"));
    }
    let dir = project::dir(name);
    let cfg = config::Config::load()?;
    if let Err(e) = project::refresh_frontmatter(name) {
        ui::warn(&e);
    }
    ui::step(&format!("resuming {name}"));
    if let Some(dirs) = project::meta(name).dirs {
        for d in dirs {
            ui::info(&format!("lookupDir  {}", d.path));
        }
    }
    launch::open_editor(&cfg, &dir, name);
    launch::resume(&cfg, &dir, name)
}

fn cmd_prune() -> Res {
    let Some(names) = ui::select_many() else {
        return Ok(0);
    };
    if names.is_empty() {
        return Ok(0);
    }
    let msg = match names.as_slice() {
        [one] => format!("Remove {one}? This cannot be undone"),
        many => format!("Remove {} projects? This cannot be undone", many.len()),
    };
    if !ui::confirm(&msg) {
        return Ok(0);
    }
    let mut failed = 0;
    for name in &names {
        // 一覧から選んだ名前だけ。`~/.memm/` の直下以外は消さない
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            continue;
        }
        match std::fs::remove_dir_all(project::dir(name)) {
            Ok(()) => ui::info(&format!("removed {name}")),
            Err(e) => {
                ui::warn(&format!("cannot remove {name}: {e}"));
                failed += 1;
            }
        }
    }
    Ok(if failed > 0 { 1 } else { 0 })
}

fn print_actions(db: &db::Db) -> Res {
    let actions = db.list_actions()?;
    if actions.is_empty() {
        println!("No actions. Add one with: memm action add <name>");
    }
    for a in actions {
        println!("{:<16} {}", a.name, a.description);
    }
    Ok(0)
}

fn cmd_external(args: &[String]) -> Res {
    let first = args.first().map(String::as_str).unwrap_or("");
    let Some(name) = first.strip_prefix(':') else {
        return Err(format!("unknown command '{first}'"));
    };
    let db = db::Db::open()?;
    if name.is_empty() {
        return print_actions(&db);
    }
    let action = db
        .get_action(name)?
        .ok_or_else(|| format!("Action '{name}' not found. See: memm :"))?;

    // ~/.memm/<name>/ 配下ならそのプロジェクト。それ以外は選ばせる。
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let project = match project::from_path(&cwd) {
        Some(p) => p,
        None => match ui::select(false) {
            Some(ui::Choice::Project(p)) => p,
            _ => return Ok(0),
        },
    };
    let cfg = config::Config::load()?;
    launch::start(&cfg, &project::dir(&project), &project, Some(&action.prompt))
}

fn edit_in_editor(name: &str, initial: &str) -> Result<String, String> {
    let path = std::env::temp_dir().join(format!("memm-action-{name}.md"));
    std::fs::write(&path, initial).map_err(|e| e.to_string())?;
    let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".to_string());
    let mut parts = editor.split_whitespace();
    let prog = parts.next().ok_or("EDITOR is empty")?;
    let status = std::process::Command::new(prog)
        .args(parts)
        .arg(&path)
        .status()
        .map_err(|e| format!("Failed to run '{prog}': {e}"))?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&path);
    if !status.success() {
        return Err("Editor exited with an error".to_string());
    }
    text
}

fn cmd_action(cmd: ActionCmd) -> Res {
    let db = db::Db::open()?;
    match cmd {
        ActionCmd::Add { name, description } => {
            db::validate_action_name(&name)?;
            if db.get_action(&name)?.is_some() {
                return Err(format!("Action '{name}' already exists. Use: memm action edit {name}"));
            }
            let prompt = edit_in_editor(&name, "")?;
            if prompt.trim().is_empty() {
                return Err("Empty prompt. Not saved".to_string());
            }
            db.upsert_action(&name, &description, prompt.trim_end())?;
            println!("Added '{name}'");
        }
        ActionCmd::Edit { name } => {
            let a = db
                .get_action(&name)?
                .ok_or_else(|| format!("Action '{name}' not found"))?;
            let prompt = edit_in_editor(&name, &a.prompt)?;
            if prompt.trim().is_empty() {
                return Err("Empty prompt. Not saved".to_string());
            }
            db.upsert_action(&name, &a.description, prompt.trim_end())?;
            println!("Updated '{name}'");
        }
        ActionCmd::Ls => return print_actions(&db),
        ActionCmd::Rm { name } => {
            if db.remove_action(&name)? {
                println!("Removed '{name}'");
            } else {
                return Err(format!("Action '{name}' not found"));
            }
        }
    }
    Ok(0)
}

fn cmd_config(cmd: ConfigCmd) -> Res {
    match cmd {
        ConfigCmd::Ls => {
            let cfg = config::Config::load()?;
            for (k, v, is_default) in cfg.entries() {
                let tag = if is_default { "  (default)" } else { "" };
                println!("{k} = {v}{tag}");
            }
        }
        ConfigCmd::Get { key } => {
            config::validate_key(&key)?;
            let cfg = config::Config::load()?;
            match cfg.get(&key) {
                Some((v, _)) => println!("{v}"),
                None => return Err(format!("'{key}' is not set")),
            }
        }
        ConfigCmd::Set { key, value } => {
            config::validate_key(&key)?;
            if value.trim().is_empty() {
                return Err("Value is empty. Use `memm config unset` to reset".to_string());
            }
            if key == "web.port" && !value.trim().parse::<u16>().is_ok_and(|p| p > 0) {
                return Err("web.port must be a number between 1 and 65535".to_string());
            }
            let db = db::Db::open()?;
            db.set_config(&key, value.trim())?;
            if key == "agent" {
                let cfg = config::Config::load()?;
                for field in ["new", "resume"] {
                    if let Err(e) = cfg.agent_cmd(field) {
                        ui::warn(&e);
                    }
                }
            }
            println!("{key} = {}", value.trim());
        }
        ConfigCmd::Unset { key } => {
            config::validate_key(&key)?;
            let db = db::Db::open()?;
            if db.unset_config(&key)? {
                println!("Reset '{key}' to default");
            } else {
                println!("'{key}' is already default");
            }
        }
    }
    Ok(0)
}
