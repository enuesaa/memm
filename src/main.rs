mod config;
mod db;
mod launch;
mod project;
mod ui;
mod voice;

use clap::{Parser, Subcommand};
use std::process::exit;

#[derive(Parser)]
#[command(about = "Project workspace manager for coding agents")]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new project and start the agent
    #[command(visible_alias = "n")]
    New {
        name: Option<String>,
        /// First instruction for the agent. Also written to README.md
        prompt: Option<String>,
    },
    /// Resume a project
    #[command(visible_alias = "r")]
    Resume { name: Option<String> },
    /// List all projects
    Ls,
    /// Remove a project
    Rm { name: String },
    /// Manage actions
    Action {
        #[command(subcommand)]
        command: ActionCmd,
    },
    /// Manage the speech recognition model
    Model {
        #[command(subcommand)]
        command: ModelCmd,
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
enum ModelCmd {
    /// Download the model (large-v3-turbo)
    Pull,
    /// Remove the model
    Rm,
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
    let result = match cli.command {
        None => cmd_default(),
        Some(Cmd::New { name, prompt }) => cmd_new(name, prompt),
        Some(Cmd::Resume { name }) => cmd_resume(name),
        Some(Cmd::Ls) => cmd_ls(),
        Some(Cmd::Rm { name }) => cmd_rm(&name),
        Some(Cmd::Action { command }) => cmd_action(command),
        Some(Cmd::Config { command }) => cmd_config(command),
        Some(Cmd::Model { command }) => cmd_model(command),
        Some(Cmd::External(args)) => cmd_external(&args),
    };
    match result {
        Ok(code) => exit(code),
        Err(e) => {
            eprintln!("error: {e}");
            exit(1);
        }
    }
}

type Res = Result<i32, String>;

fn cmd_default() -> Res {
    match ui::select(true) {
        Some(ui::Choice::Project(name)) => resume_project(&name),
        Some(ui::Choice::Create) => cmd_new(None, None),
        None => Ok(0),
    }
}

fn cmd_new(name: Option<String>, prompt: Option<String>) -> Res {
    let name = match name {
        Some(n) => n,
        None => match ui::ask_name() {
            Some(n) => n,
            None => return Ok(0),
        },
    };
    project::validate_name(&name)?;
    if project::exists(&name) {
        return Err(format!("Project '{name}' already exists"));
    }
    let first = match prompt {
        Some(p) => p,
        None => match ui::ask_first_prompt() {
            Some(p) => p,
            None => return Ok(0),
        },
    };
    let first = first.trim();
    let first = (!first.is_empty()).then_some(first);
    let dir = project::create(&name, first)?;
    eprintln!("Project: {}", dir.display());
    let cfg = config::Config::load()?;
    launch::open_editor(&cfg, &dir, &name);
    launch::start(&cfg, &dir, &name, first)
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
        eprintln!("warning: {e}");
    }
    if let Some(dirs) = project::meta(name).dirs {
        for d in dirs {
            eprintln!("  dir: {}", d.path);
        }
    }
    launch::open_editor(&cfg, &dir, name);
    launch::resume(&cfg, &dir, name)
}

fn cmd_ls() -> Res {
    let projects = project::list();
    if projects.is_empty() {
        println!("No projects.");
    }
    for name in &projects {
        println!("{name}");
    }
    Ok(0)
}

fn cmd_rm(name: &str) -> Res {
    project::validate_name(name)?;
    let dir = project::dir(name);
    if !dir.exists() {
        return Err(format!("Project '{name}' does not exist"));
    }
    let confirm = dialoguer::Confirm::new()
        .with_prompt(format!("Remove '{name}' ({})?", dir.display()))
        .default(false)
        .interact();
    let _ = console::Term::stderr().show_cursor();
    let confirm = confirm.unwrap_or(false);
    if confirm {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("Failed to remove: {e}"))?;
        println!("Removed '{name}'");
    }
    Ok(0)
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
            let db = db::Db::open()?;
            db.set_config(&key, value.trim())?;
            if key == "agent" {
                let cfg = config::Config::load()?;
                for field in ["new", "resume"] {
                    if let Err(e) = cfg.agent_cmd(field) {
                        eprintln!("warning: {e}");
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

fn cmd_model(cmd: ModelCmd) -> Res {
    match cmd {
        ModelCmd::Pull => {
            let path = voice::model_path();
            if path.is_file() {
                println!("Already installed: {}", path.display());
                return Ok(0);
            }
            eprintln!("Downloading to {}", path.display());
            let bytes = voice::download(voice::MODEL_URL, &path)?;
            println!("Done ({} MB)", bytes >> 20);
        }
        ModelCmd::Rm => {
            if voice::remove_model()? {
                println!("Removed {}", voice::model_path().display());
            } else {
                println!("No model installed");
            }
        }
    }
    Ok(0)
}
