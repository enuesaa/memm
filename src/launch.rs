use crate::action::{self, APPLY, DISCUSS};
use crate::config::{Config, SESSION};
use crate::db::{Db, Session};
use crate::pane::{Ended, Job, View};
use crate::{project, term, ui, web};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde_json::Value;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};

/// エージェントに渡す環境変数。値はプロジェクト名。
const PROJECT_ENV: &str = "MEMM_PROJECT";

const HEARING_PROMPT: &str = "\
あなたは聞き取り係です。私が話す内容(音声入力)を、このディレクトリの README.md に書き取ってください。
- 書くのは、見出しの下(話した内容を整えた文章)、frontmatter の goal(何のためか。1行の \"...\")、頼まれたときの lookup だけ。
- goal は、話の流れから分かればそれを書く。「知りたいだけ」のようなものでもよい。音声入力の誤認識は、文脈から直す。
- なるべく聞き返さない。聞くのは、goal がまったく分からないときと、意味が通らず文脈からも直せないときだけ。1回にまとめる。
- 「このリポジトリ」のような言葉は、下の lookup を指す。そこから分かることは聞かない。
- 見る場所を足すように頼まれたら、lookup に `- path: \"~/...\"` の形で足す。名前だけなら、今の lookup の隣か、`memm config get lookup.roots` で出るディレクトリの直下から探す。中身は読まない。見つからないか、候補が複数あるときは聞く。
- 解釈、提案、調査、作業はしない。README.md 以外のファイルは読み書きしない。
- 聞くことがなければ、すぐに書く。書くのは最後の1回だけ。書くと、この会話は自動で閉じる。";

const HEARING_FIRST: &str =
    "最初の返事は「どうぞ話してください。何のためかも教えてください」だけにする。";

/// 新規起動のコマンドが見つかるか。プロジェクトを作る前に確かめる。
pub fn check(cfg: &Config) -> Result<(), String> {
    let cmdline = cfg.agent_cmd("new")?;
    let prog = cmdline
        .split_whitespace()
        .next()
        .ok_or("Empty command in config")?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = if prog.contains('/') {
        Path::new(prog).is_file()
    } else {
        std::env::split_paths(&path).any(|d| d.join(prog).is_file())
    };
    if found {
        Ok(())
    } else {
        Err(format!("'{prog}' is not found"))
    }
}

/// 聞き取り用のエージェントを新規セッションで起動する。README に書き終えたら終了させる。
/// memm ごと終わらせるように頼まれたら false。
pub fn hear(cfg: &Config, dir: &Path, project: &str) -> Result<bool, String> {
    let cmdline = cfg.agent_cmd("new")?;
    let prompt = format!(
        "{HEARING_PROMPT}\n{HEARING_FIRST}\n\n今の README.md の frontmatter:\n{}",
        project::frontmatter(project)?.trim_end()
    );
    // 続けて書き直すことがあるので、内容が落ち着くまで待つ
    let settle = Duration::from_secs(3);
    let mut seen = None;
    let mut since = Instant::now();
    let written = || {
        let now = project::heard(project);
        if now != seen {
            (seen, since) = (now, Instant::now());
        }
        seen.is_some() && since.elapsed() >= settle
    };
    // 番号で戻れないエージェントが、聞き取りの会話を続きとみなさないようにする
    record_talk(project, "");
    let cmdline = cmdline.replace(SESSION, &new_session_id()?);
    let cmd = command(&cmdline, Some(&prompt), dir, project)?;
    let ended = converse_once(&mut open_view(cfg, dir, project)?, cmd, None, written)?;
    Ok(!matches!(ended, Ended::Quit))
}

/// memm の画面を開く。ほかのエディターで見るときと、端末でないときは、エージェントに端末をそのまま渡す。
fn open_view(cfg: &Config, dir: &Path, project: &str) -> Result<Option<View>, String> {
    if cfg.editor().is_some() || term::require_terminal().is_err() {
        return Ok(None);
    }
    let mut jobs = vec![];
    for name in [action::REFINE, action::REVIEW] {
        let action = action::find(name).expect("ACTIONS にある");
        if let Some(cmd) = chosen(action).quiet(cfg, dir, project) {
            let (mut cmd, answer) = (cmd?, answer_path(name)?);
            cmd.env(ANSWER_ENV, &answer);
            jobs.push(Job { name, cmd, answer });
        }
    }
    View::open(dir, project, jobs).map(Some)
}

/// エージェントを動かし、終わるか、`stop` が true になるまで待つ。`talk` は action の名前。
fn converse_once(
    view: &mut Option<View>,
    mut cmd: Command,
    talk: Option<&str>,
    mut stop: impl FnMut() -> bool,
) -> Result<Ended, String> {
    if let Some(view) = view {
        return view.run(&cmd, talk, stop);
    }
    let prog = cmd.get_program().to_string_lossy().into_owned();
    let failed = |e: std::io::Error| format!("Failed to run '{prog}': {e}");
    let screen = term::Screen::save();
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            screen.restore(false);
            return Err(failed(e));
        }
    };
    let ended = loop {
        if let Some(status) = child.try_wait().map_err(failed)? {
            break Ended::Exited(status.code().unwrap_or(1));
        }
        if stop() {
            if terminate(&mut child).map_err(failed)? {
                term::Screen::reset_modes();
            }
            break Ended::Finished;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    screen.restore(matches!(ended, Ended::Finished));
    Ok(ended)
}

/// 終了を頼み、応じなければ強制的に終わらせる。強制したら true。
fn terminate(child: &mut Child) -> std::io::Result<bool> {
    let _ = kill(Pid::from_raw(child.id() as i32), Signal::SIGTERM);
    let asked = Instant::now();
    while asked.elapsed() < Duration::from_secs(5) {
        if child.try_wait()?.is_some() {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.kill()?;
    child.wait().map(|_| true)
}

fn command(
    cmdline: &str,
    extra: Option<&str>,
    dir: &Path,
    project: &str,
) -> Result<Command, String> {
    let mut parts = cmdline.split_whitespace();
    let prog = parts.next().ok_or("Empty command in config")?;
    let mut cmd = Command::new(prog);
    cmd.args(parts).args(extra);
    cmd.current_dir(dir).env(PROJECT_ENV, project);
    Ok(cmd)
}

fn run(
    cmdline: &str,
    extra: Option<&str>,
    dir: &Path,
    project: &str,
) -> Result<ExitStatus, String> {
    command(cmdline, extra, dir, project)?
        .status()
        .map_err(|e| format!("Failed to run '{cmdline}': {e}"))
}

/// 既存のプロジェクトで起動する前の準備。README の案内を最新にして、開く。
pub fn prepare(cfg: &Config, dir: &Path, project: &str) {
    if let Err(e) = project::refresh_frontmatter(project) {
        ui::warn(&e);
    }
    open_editor(cfg, dir, project);
}

/// 文書を開く。`editor` が `web` ならブラウザ、コマンドならそれで開く。失敗しても続ける。
pub fn open_editor(cfg: &Config, dir: &Path, project: &str) {
    let opened = match cfg.editor() {
        Some(editor) => run(&format!("{editor} ."), None, dir, project).map(|_| ()),
        None if cfg.is_web() => web::serve(dir, project),
        None => Ok(()),
    };
    if let Err(e) = opened {
        ui::warn(&e);
    }
}

/// action の依頼文。どの action でも、頼んでいない変更はさせない。
pub fn action_request(prompt: &str) -> String {
    format!(
        "{prompt}\n\nこの依頼が変更を求めていなければ、README.md の lookup にあるディレクトリの中身は変更しない。"
    )
}

/// memm が起動したエージェントの中で、出力を読み取られているか。
pub fn inside_agent() -> bool {
    std::env::var_os(PROJECT_ENV).is_some() && !std::io::stdout().is_terminal()
}

/// 始める会話。`discuss` と `apply` は、前の会話があれば続きから話す。ほかはいつも新しく始める。
pub struct Talk {
    pub name: String,
    pub prompt: String,
    /// 利用者がその場で足した依頼
    pub note: Option<String>,
    /// 前の会話を忘れて、新しく始める
    pub recreate: bool,
    /// やり取りをしない action が終わったら、`discuss` に戻る
    pub back: bool,
}

impl Talk {
    /// 新しく始めるときの依頼。
    fn request(&self) -> String {
        action_request(&with_note(&self.prompt, self.note.as_deref()))
    }

    /// 任せて、終わったら閉じる起動。会話をする action や、その起動がないエージェントでは None。
    fn quiet(&self, cfg: &Config, dir: &Path, project: &str) -> Option<Result<Command, String>> {
        if action::is_command(&self.name) {
            return None;
        }
        let cmdline = cfg.agent_cmd("run").ok()?;
        let prompt = format!(
            "README.md を読んでください。\n\n{}\n\nやり取りはできないので、質問せずに最後まで進めてください。",
            self.request()
        );
        Some(command(&cmdline, None, dir, project).map(|mut cmd| {
            if cfg.agent_name() == "claude" {
                cmd.args(["--settings", RUN_SETTINGS]);
            }
            cmd.arg(prompt);
            cmd
        }))
    }

    /// 前の会話を続けるときに伝えること。`discuss` は、補足がなければ黙って戻る。
    fn message(&self) -> Option<String> {
        match self.name == APPLY {
            true => Some(format!(
                "README.md と ARTIFACT.md を読み直してください。\n\n{}",
                self.request()
            )),
            false => self.note.clone(),
        }
    }
}

pub fn with_note(prompt: &str, note: Option<&str>) -> String {
    match note {
        Some(note) => format!("{prompt}\n\n補足: {note}"),
        None => prompt.to_string(),
    }
}

/// 議論。`memm discuss` と同じもの。
pub fn discussion(recreate: bool) -> Talk {
    let action = action::find(DISCUSS).expect("ACTIONS にある");
    Talk {
        name: action.name.to_string(),
        prompt: action.prompt.to_string(),
        note: None,
        recreate,
        back: false,
    }
}

/// 会話に付ける番号(UUID v4)。
fn new_session_id() -> Result<String, String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| format!("/dev/urandom: {e}"))?;
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
    let parts = [0..8, 8..12, 12..16, 16..20, 20..32].map(|r| &hex[r]);
    Ok(parts.join("-"))
}

/// 前の会話を続けるコマンドと、伝えること。続けられなければ None。
/// 番号で戻れないエージェントは、最後の会話にしか戻れず、戻るときに依頼を渡せるとも限らない。
/// そのため、最後の会話がその action のもので、伝えることがないときだけ続ける。
fn continuation(
    (new, resume): (&str, &str),
    agent: &str,
    session: &Session,
    last: Option<&str>,
    talk: &Talk,
) -> Option<(String, Option<String>)> {
    if session.agent != agent {
        return None;
    }
    let message = talk.message();
    if new.contains(SESSION) && resume.contains(SESSION) {
        return Some((resume.replace(SESSION, &session.id), message));
    }
    let same = last == Some(talk.name.as_str());
    (same && message.is_none() && !resume.contains(SESSION)).then(|| (resume.to_string(), None))
}

pub fn record_talk(project: &str, action: &str) {
    if let Err(e) = Db::open().and_then(|db| db.set_last_talk(project, action)) {
        ui::warn(&e);
    }
}

pub fn forget_talk(project: &str, action: &str) {
    if let Err(e) = Db::open().and_then(|db| db.forget_session(project, action)) {
        ui::warn(&e);
    }
}

/// 途中の表示を減らし、返事が終わったら ANSWER_ENV のファイルに書かせる、Claude Code の設定。利用者の設定には足されるだけ。
const RUN_SETTINGS: &str = r#"{"viewMode":"focus","hooks":{"Stop":[{"hooks":[{"type":"command","command":"cat > \"$MEMM_ANSWER\""}]}]}}"#;
/// 途中の表示を減らす、Claude Code の設定。コマンドに足すので、空白を入れない
const FOCUS: &str = r#"{"viewMode":"focus"}"#;
const ANSWER_ENV: &str = "MEMM_ANSWER";

/// 返事を書かせるファイル。同時に動かすものは、`tag` で分ける。
fn answer_path(tag: &str) -> Result<PathBuf, String> {
    let name = format!(".answer-{}-{tag}", std::process::id());
    Ok(project::ensure_base_dir()?.join(name))
}

/// 任せて、返事が終わったら閉じる。返事は、相談に戻るなら画面で見せ、そうでなければ端末に出す。
/// 利用者が途中で終了させたら、返事はないままにする。
fn run_quiet(view: &mut Option<View>, mut cmd: Command, talk: &Talk) -> Result<Ended, String> {
    let path = answer_path("run")?;
    let _ = std::fs::remove_file(&path);
    cmd.env(ANSWER_ENV, &path);
    let mut answer = None;
    // memm の画面では、終わっても閉じずに、話を続けられるようにする
    let keep = view.is_some();
    let ended = converse_once(view, cmd, Some(&talk.name), || {
        if !keep {
            answer = read_answer(&path);
        }
        answer.is_some()
    });
    let _ = std::fs::remove_file(&path);
    if let Some(answer) = answer {
        term::say(answer, false);
    }
    ended
}

/// 返事が終わっていれば、その内容。
pub fn read_answer(path: &Path) -> Option<String> {
    parse_answer(&std::fs::read_to_string(path).ok()?)
}

/// フックが書いた返事。書いている途中か、裏の作業が残っていて返事が続くなら None。
fn parse_answer(text: &str) -> Option<String> {
    let event: Value = serde_json::from_str(text).ok()?;
    let waiting = event["background_tasks"]
        .as_array()
        .is_some_and(|tasks| !tasks.is_empty());
    let answer = event["last_assistant_message"].as_str()?;
    (!waiting).then(|| answer.trim().to_string())
}

/// 会話を始める。利用者が終了させたら、その終了コードを返す。
/// 画面の操作で会話だけを止められたときは、次の会話を選ばせて続ける。
/// やり取りをしない action は、終わっても止められても、`discuss` に戻る。
/// 一覧の前の空行は、二重にならないように、呼び出す前に入れておく。
pub fn converse(cfg: &Config, dir: &Path, project: &str, first: Talk) -> Result<i32, String> {
    let mut view = open_view(cfg, dir, project)?;
    let mut talk = first;
    loop {
        let mut ended = run_talk(&mut view, cfg, dir, project, &talk)?;
        while let (Ended::Renewed, Some(view)) = (&ended, &mut view) {
            ended = view.wait()?;
        }
        talk = match ended {
            Ended::Quit | Ended::Renewed => return Ok(0),
            Ended::Stopped(Some(next)) => chosen(next),
            _ if talk.back => discussion(false),
            // 返事が終わったので閉じた
            Ended::Finished | Ended::Stopped(None) if !action::is_command(&talk.name) => {
                return Ok(0);
            }
            Ended::Exited(code) => return Ok(code),
            Ended::Finished | Ended::Stopped(None) => {
                let next = match &mut view {
                    Some(view) => choose(view),
                    None => choose(&mut term::Inline),
                };
                match next {
                    Some(next) => next,
                    None => return Ok(0),
                }
            }
        };
        if let Err(e) = project::refresh_frontmatter(project) {
            ui::warn(&e);
        }
    }
}

/// 次の会話を選ばせる。None は終了。
pub fn choose(stage: &mut impl term::Stage) -> Option<Talk> {
    ui::select_next(stage).map(chosen)
}

/// 一覧やメニューで選んだ action。
fn chosen(action: action::Action) -> Talk {
    Talk {
        back: !action::is_command(action.name),
        name: action.name.to_string(),
        prompt: action.prompt.to_string(),
        note: None,
        recreate: false,
    }
}

fn run_talk(
    view: &mut Option<View>,
    cfg: &Config,
    dir: &Path,
    project: &str,
    talk: &Talk,
) -> Result<Ended, String> {
    if let Some(cmd) = talk.quiet(cfg, dir, project) {
        record_talk(project, &talk.name);
        return run_quiet(view, cmd?, talk);
    }
    let mut run = |cmd: Command| converse_once(view, cmd, Some(&talk.name), || false);
    let agent = cfg.agent_name();
    // 相談は、前のやり取りも読み返すので減らさない
    let quieter = |cmdline: String| match agent == "claude" && talk.name != DISCUSS {
        true => format!("{cmdline} --settings {FOCUS}"),
        false => cmdline,
    };
    let new = cfg.agent_cmd("new")?;
    let db = Db::open()?;
    let kept = talk.name == DISCUSS || talk.name == APPLY;
    let session = match kept && !talk.recreate {
        true => db.session(project, &talk.name)?,
        false => None,
    };
    let last = db.last_talk(project)?;
    record_talk(project, &talk.name);
    if let Some(session) = session
        && let Ok(resume) = cfg.agent_cmd("resume")
        && let Some((cmdline, message)) =
            continuation((&new, &resume), agent, &session, last.as_deref(), talk)
    {
        let started = Instant::now();
        let ended = run(command(
            &quieter(cmdline),
            message.as_deref(),
            dir,
            project,
        )?)?;
        // すぐに失敗したら、続けられる会話がないとみなす
        let failed = matches!(&ended, Ended::Exited(code) if *code != 0);
        if !failed || started.elapsed() >= Duration::from_secs(3) {
            return Ok(ended);
        }
        if cfg.editor().is_some() {
            ui::info("new conversation");
        }
    }
    let id = new_session_id()?;
    if kept {
        db.set_session(project, &talk.name, agent, &id)?;
    }
    let prompt = format!("README.md を読んでください。\n\n{}", talk.request());
    let cmdline = quieter(new.replace(SESSION, &id));
    run(command(&cmdline, Some(&prompt), dir, project)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(name: &str, note: Option<&str>) -> Talk {
        Talk {
            name: name.to_string(),
            prompt: "依頼".to_string(),
            note: note.map(String::from),
            recreate: false,
            back: false,
        }
    }

    fn session() -> Session {
        Session {
            agent: "x".to_string(),
            id: "7".to_string(),
        }
    }

    #[test]
    fn sessions_with_an_id_continue_after_other_talks() {
        let cmds = ("x --id {session}", "x -r {session}");
        let go = |t: &Talk| continuation(cmds, "x", &session(), Some("other"), t).unwrap();
        assert_eq!(go(&talk(DISCUSS, None)), ("x -r 7".to_string(), None));
        assert_eq!(go(&talk(DISCUSS, Some("追伸"))).1.unwrap(), "追伸");
        assert!(go(&talk(APPLY, None)).1.unwrap().contains("依頼"));
        assert!(continuation(cmds, "y", &session(), None, &talk(DISCUSS, None)).is_none());
    }

    #[test]
    fn sessions_without_an_id_continue_only_the_last_talk() {
        let go =
            |last, t: &Talk| continuation(("x", "x -c"), "x", &session(), Some(last), t).is_some();
        assert!(go(DISCUSS, &talk(DISCUSS, None)));
        assert!(!go(APPLY, &talk(DISCUSS, None)));
        assert!(!go(DISCUSS, &talk(DISCUSS, Some("追伸"))));
        assert!(!go(APPLY, &talk(APPLY, None)));
    }

    #[test]
    fn the_answer_waits_for_background_tasks() {
        let read = |tasks: &str| {
            let text = r#"{"last_assistant_message":" a\n","background_tasks":TASKS}"#;
            parse_answer(&text.replace("TASKS", tasks))
        };
        assert_eq!(read("[]").as_deref(), Some("a"));
        assert_eq!(read("[{}]"), None);
        assert_eq!(parse_answer(r#"{"last_assis"#), None);
        assert!(serde_json::from_str::<Value>(RUN_SETTINGS).is_ok());
        assert!(RUN_SETTINGS.contains(ANSWER_ENV));
    }

    #[test]
    fn session_ids_are_uuid_v4() {
        let id = new_session_id().unwrap();
        let lens: Vec<usize> = id.split('-').map(str::len).collect();
        assert_eq!(lens, [8, 4, 4, 4, 12]);
        assert_eq!(&id[14..15], "4");
        assert!("89ab".contains(&id[19..20]));
        assert_ne!(id, new_session_id().unwrap());
    }
}
