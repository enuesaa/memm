mod project;

use clap::{Parser, Subcommand};
use std::env;
use std::process::Command;

#[derive(Parser)]
#[command(about = "Project workspace manager")]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new project and enter it
    New { name: String },
    /// List all projects
    Ls,
    /// Remove a project
    Rm { name: String },
}

fn main() {
    let cli = Cli::parse();

    match cli.command {
        None => select_project(),
        Some(Cmd::New { name }) => create_and_enter(&name),
        Some(Cmd::Ls) => list_projects(),
        Some(Cmd::Rm { name }) => remove_project(&name),
    }
}

fn select_project() {
    let projects = project::list();

    if projects.is_empty() {
        eprintln!("No projects yet. Create one with: memm new <name>");
        std::process::exit(1);
    }

    let selection = dialoguer::Select::new()
        .with_prompt("Select project")
        .items(&projects)
        .default(0)
        .interact();

    match selection {
        Ok(i) => enter_subshell(&projects[i]),
        Err(_) => {}
    }
}

fn create_and_enter(name: &str) {
    if !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        eprintln!("Name must be lowercase alphanumeric with hyphens only");
        std::process::exit(1);
    }

    let dir = project::ensure(name);
    eprintln!("Project: {}", dir.display());
    enter_subshell(name);
}

fn list_projects() {
    let projects = project::list();

    if projects.is_empty() {
        println!("No projects.");
        return;
    }

    for name in &projects {
        println!("{name}");
    }
}

fn remove_project(name: &str) {
    let dir = project::dir(name);

    if !dir.exists() {
        eprintln!("Project '{name}' does not exist");
        std::process::exit(1);
    }

    let confirm = dialoguer::Confirm::new()
        .with_prompt(format!("Remove '{name}' ({})?", dir.display()))
        .default(false)
        .interact()
        .unwrap_or(false);

    if confirm {
        std::fs::remove_dir_all(&dir).expect("Failed to remove project directory");
        println!("Removed '{name}'");
    }
}

fn enter_subshell(name: &str) {
    let dir = project::dir(name);
    let shell = env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());

    // OSC 11: set terminal background color
    eprint!("\x1b]11;#2b2b1a\x07");

    let status = Command::new(&shell)
        .current_dir(&dir)
        .env("MEMM_PROJECT", name)
        .status();

    // OSC 111: reset terminal background color to default
    eprint!("\x1b]111\x07");

    match status {
        Ok(s) => std::process::exit(s.code().unwrap_or(0)),
        Err(e) => {
            eprintln!("Failed to launch shell: {e}");
            std::process::exit(1);
        }
    }
}
