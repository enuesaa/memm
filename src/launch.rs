use crate::config::Config;
use crate::{ui, web};
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::time::{Duration, Instant};

const BASE_PROMPT: &str = "README.md を読んで従ってください。";

const HEARING_PROMPT: &str = "\
あなたは聞き取り係です。これから私が話す内容(音声入力)を、このディレクトリの README.md の本文に書き取ってください。
- 内容の解釈、提案、調査、作業はしない。
- 音声入力の誤認識と思われる箇所や、意味が通らない箇所だけを聞き返す。それ以外は聞き返さない。
- README.md の frontmatter(--- で囲まれた部分)と見出しは変えない。見出しの下に、整えた文章を書く。
- README.md 以外のファイルは読まず、書かない。
- 書き終えたら「書きました。終了してください」とだけ伝える。
最初の返事は「どうぞ話してください」だけにする。";

/// 新規起動のコマンドが見つかるか。プロジェクトを作る前に確かめる。
pub fn check(cfg: &Config) -> Result<(), String> {
    let cmdline = cfg.agent_cmd("new")?;
    let prog = cmdline
        .split_whitespace()
        .next()
        .ok_or("Empty command in config")?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = prog.contains('/') || std::env::split_paths(&path).any(|d| d.join(prog).is_file());
    if found {
        Ok(())
    } else {
        Err(format!("'{prog}' is not found in PATH"))
    }
}

/// 聞き取り用のエージェントを新規セッションで起動し、終了まで待つ。
pub fn hear(cfg: &Config, dir: &Path, project: &str) -> Result<(), String> {
    run(&cfg.agent_cmd("new")?, Some(HEARING_PROMPT), dir, project).map(|_| ())
}

fn run(
    cmdline: &str,
    extra: Option<&str>,
    dir: &Path,
    project: &str,
) -> Result<ExitStatus, String> {
    let mut parts = cmdline.split_whitespace();
    let prog = parts.next().ok_or("Empty command in config")?;
    let mut cmd = Command::new(prog);
    cmd.args(parts)
        .current_dir(dir)
        .env("MEMM_PROJECT", project);
    if let Some(p) = extra {
        cmd.arg(p);
    }
    cmd.status()
        .map_err(|e| format!("Failed to run '{prog}': {e}"))
}

/// `editor` が `web` なら内蔵のビューアー、それ以外はそのコマンドで開く。失敗しても続ける。
pub fn open_editor(cfg: &Config, dir: &Path, project: &str) {
    let opened = match cfg.editor() {
        "web" => web::serve(dir, project, cfg.web_port()),
        editor => run(&format!("{editor} ."), None, dir, project).map(|_| ()),
    };
    if let Err(e) = opened {
        ui::warn(&e);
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

/// 再開で起動する。すぐに失敗したら、再開できる会話がないとみなして新規で起動する。
pub fn resume(cfg: &Config, dir: &Path, project: &str) -> Result<i32, String> {
    let cmdline = cfg.agent_cmd("resume")?;
    let started = Instant::now();
    let status = run(&cmdline, None, dir, project)?;
    if !status.success() && started.elapsed() < Duration::from_secs(3) {
        ui::info("No conversation to resume. Starting a new one");
        return start(cfg, dir, project, None);
    }
    Ok(status.code().unwrap_or(1))
}
