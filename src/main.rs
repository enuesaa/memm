mod project;

use std::env;
use std::process::Command;

fn main() {
    let args: Vec<String> = env::args().collect();

    match args.get(1).map(|s| s.as_str()) {
        None => select_project(),
        Some(name) => create_and_enter(name),
    }
}

fn select_project() {
    let projects = project::list();

    if projects.is_empty() {
        eprintln!("No projects yet. Create one with: memm <name>");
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

fn enter_subshell(name: &str) {
    let dir = project::dir(name);

    let shell = env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());

    let status = Command::new(&shell)
        .current_dir(&dir)
        .env("MEMM_PROJECT", name)
        .status();

    match status {
        Ok(s) => std::process::exit(s.code().unwrap_or(0)),
        Err(e) => {
            eprintln!("Failed to launch shell: {e}");
            std::process::exit(1);
        }
    }
}
