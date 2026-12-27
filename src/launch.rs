use crate::config::Config;
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::time::{Duration, Instant};

pub const BASE_PROMPT: &str = "README.md を読んで従ってください。";

fn run(cmdline: &str, extra: Option<&str>, dir: &Path, project: &str) -> Result<ExitStatus, String> {
    let mut parts = cmdline.split_whitespace();
    let prog = parts.next().ok_or("Empty command in config")?;
    let mut cmd = Command::new(prog);
    cmd.args(parts).current_dir(dir).env("MEMM_PROJECT", project);
    if let Some(p) = extra {
        cmd.arg(p);
    }
    cmd.status().map_err(|e| format!("Failed to run '{prog}': {e}"))
}

pub fn open_editor(cfg: &Config, dir: &Path, project: &str) {
    let cmdline = format!("{} .", cfg.editor());
    if let Err(e) = run(&cmdline, None, dir, project) {
        eprintln!("warning: {e}");
    }
}

/// 新規セッションで起動する。`prompt` は BASE_PROMPT の後ろに続ける。
pub fn start(cfg: &Config, dir: &Path, project: &str, prompt: Option<&str>) -> Result<i32, String> {
    let cmdline = cfg.agent_cmd("new")?;
    let full = match prompt {
        Some(p) => format!("{BASE_PROMPT}\n\n{p}"),
        None => BASE_PROMPT.to_string(),
    };
    let status = run(&cmdline, Some(&full), dir, project)?;
    Ok(status.code().unwrap_or(1))
}

/// 再開で起動する。会話がなくてすぐ失敗した場合は新規で起動する。
pub fn resume(cfg: &Config, dir: &Path, project: &str) -> Result<i32, String> {
    let cmdline = cfg.agent_cmd("resume")?;
    let started = Instant::now();
    let status = run(&cmdline, None, dir, project)?;
    if !status.success() && started.elapsed() < Duration::from_secs(3) {
        eprintln!("再開できる会話がないため、新規で起動します");
        return start(cfg, dir, project, None);
    }
    Ok(status.code().unwrap_or(1))
}
