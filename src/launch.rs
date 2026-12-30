use crate::action::{self, APPLY, DISCUSS};
use crate::config::{Config, SESSION};
use crate::db::{Db, Session};
use crate::{project, term, ui, web};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use std::collections::BTreeMap;
use std::io::{IsTerminal, Read};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard, PoisonError};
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
pub fn hear(cfg: &Config, dir: &Path, project: &str) -> Result<(), String> {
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
    converse_once(command(&cmdline, Some(&prompt), dir, project)?, written)?;
    Ok(())
}

enum Ended {
    /// エージェントが自分で終わった(利用者が終了させた)
    Exited(ExitStatus),
    /// `stop` が true になったので、memm が終わらせた
    Stopped,
}

/// エージェントを動かし、終わるか、`stop` が true になるまで待つ。
fn converse_once(mut cmd: Command, mut stop: impl FnMut() -> bool) -> Result<Ended, String> {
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
            break Ended::Exited(status);
        }
        if stop() || term::exiting() {
            if terminate(&mut child).map_err(failed)? {
                term::Screen::reset_modes();
            }
            break Ended::Stopped;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    screen.restore(matches!(ended, Ended::Stopped));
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

    /// やり取りをせずに終わらせる起動。会話をする action や、その起動がないエージェントでは None。
    fn quiet(&self, cfg: &Config, dir: &Path, project: &str) -> Option<Result<Command, String>> {
        if action::is_command(&self.name) {
            return None;
        }
        let cmdline = cfg.agent_cmd("run").ok()?;
        let prompt = format!(
            "README.md を読んでください。\n\n{}\n\nやり取りはできないので、質問せずに最後まで進めてください。",
            self.request()
        );
        let cmd = command(&cmdline, Some(&prompt), dir, project);
        Some(cmd.map(|mut cmd| {
            cmd.stdin(Stdio::null());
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

/// 議論。`memm discuss` と同じもので、`action edit` で直した内容も使う。
pub fn discussion(recreate: bool) -> Result<Talk, String> {
    let action = Db::open()?.get_action(DISCUSS)?;
    let action = action.ok_or("Action 'discuss' not found")?;
    Ok(Talk {
        name: action.name,
        prompt: action.prompt,
        note: None,
        recreate,
        back: false,
    })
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

/// 動いている会話の番号。動いていなければ 0
static RUNNING: AtomicU32 = AtomicU32::new(0);
/// ビューアーから、終わらせるように頼まれた会話の番号
static STOP: AtomicU32 = AtomicU32::new(0);

/// 進行中の会話。ビューアーに出す。
pub struct Current {
    pub id: u32,
    pub action: String,
    /// 終わるのを待っている
    pub stopping: bool,
}

/// `id` の会話を終わらせる。もう動いていなければ false。
pub fn request_stop(id: u32) -> bool {
    let running = id != 0 && RUNNING.load(SeqCst) == id;
    if running {
        STOP.store(id, SeqCst);
    }
    running
}

/// 進行中の会話。動いていなければ None。
pub fn current_talk(project: &str) -> Option<Current> {
    let id = RUNNING.load(SeqCst);
    if id == 0 {
        return None;
    }
    let last = Db::open().and_then(|db| db.last_talk(project));
    let action = last.ok().flatten().filter(|name| !name.is_empty());
    Some(Current {
        id,
        action: action.unwrap_or_else(|| DISCUSS.to_string()),
        stopping: STOP.load(SeqCst) == id,
    })
}

/// エージェントの中で action を頼んだとき、その会話を action のものとして記録する。
pub fn note_talk_inside(action: &str) {
    if let Ok(project) = std::env::var(PROJECT_ENV) {
        record_talk(&project, action);
    }
}

fn record_talk(project: &str, action: &str) {
    if let Err(e) = Db::open().and_then(|db| db.set_last_talk(project, action)) {
        ui::warn(&e);
    }
}

/// ビューアーから、`discuss` と並べて実行する action。
pub struct Job {
    pub name: String,
    pub running: bool,
    /// 前の実行が失敗したときの、最後の出力
    pub error: Option<String>,
}

/// ビューアーから実行したもの。動いている間は None、失敗したら最後の出力。うまくいけば消す。
static JOBS: Mutex<BTreeMap<String, Option<String>>> = Mutex::new(BTreeMap::new());

fn jobs() -> MutexGuard<'static, BTreeMap<String, Option<String>>> {
    JOBS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// ビューアーから実行できる action。会話をするものは出さない。
pub fn list_jobs() -> Vec<Job> {
    if !Config::load().is_ok_and(|cfg| cfg.agent_cmd("run").is_ok()) {
        return vec![];
    }
    let actions = Db::open().and_then(|db| db.list_actions());
    let started = jobs();
    let names = actions.unwrap_or_default().into_iter().map(|a| a.name);
    names
        .filter(|name| !action::is_command(name))
        .map(|name| Job {
            running: started.get(&name).is_some_and(Option::is_none),
            error: started.get(&name).cloned().flatten(),
            name,
        })
        .collect()
}

/// action を裏で実行する。進行中の会話には触らない。実行できないか、もう動いていれば false。
pub fn start_job(dir: &Path, project: &str, name: &str) -> bool {
    let action = Db::open().and_then(|db| db.get_action(name));
    let (Ok(cfg), Ok(Some(action))) = (Config::load(), action) else {
        return false;
    };
    let Some(Ok(mut cmd)) = chosen(action).quiet(&cfg, dir, project) else {
        return false;
    };
    let mut started = jobs();
    if started.get(name).is_some_and(Option::is_none) {
        return false;
    }
    started.insert(name.to_string(), None);
    let name = name.to_string();
    std::thread::spawn(move || {
        let error = match cmd.output() {
            Ok(out) if out.status.success() => None,
            Ok(out) => {
                let text = [out.stdout, out.stderr].concat();
                let text = String::from_utf8_lossy(&text);
                let last = text.lines().rfind(|l| !l.trim().is_empty());
                Some(last.unwrap_or("failed").to_string())
            }
            Err(e) => Some(e.to_string()),
        };
        match error {
            Some(e) => jobs().insert(name, Some(e)),
            None => jobs().remove(&name),
        };
    });
    true
}

/// 会話を始める。利用者が終了させたら、その終了コードを返す。
/// ビューアーから会話だけを止められたときは、次の会話を選ばせて続ける。
/// 一覧の前の空行は、二重にならないように、呼び出す前に入れておく。
pub fn converse(cfg: &Config, dir: &Path, project: &str, first: Talk) -> Result<i32, String> {
    let mut talk = first;
    loop {
        let ended = run_talk(cfg, dir, project, &talk)?;
        if term::exiting() {
            return Ok(0);
        }
        talk = match ended {
            Ended::Exited(_) if talk.back => discussion(false)?,
            Ended::Exited(status) => return Ok(status.code().unwrap_or(1)),
            Ended::Stopped => match choose()? {
                Some(next) if !term::exiting() => next,
                _ => return Ok(0),
            },
        };
        if let Err(e) = project::refresh_frontmatter(project) {
            ui::warn(&e);
        }
    }
}

/// 次の会話を選ばせる。None は終了。
pub fn choose() -> Result<Option<Talk>, String> {
    Ok(match ui::select_next(Db::open()?.list_actions()?) {
        None => None,
        Some(ui::Next::Recreate) => Some(discussion(true)?),
        Some(ui::Next::Action(action)) => Some(chosen(action)),
    })
}

/// 一覧やビューアーで選んだ action。
fn chosen(action: crate::db::Action) -> Talk {
    Talk {
        back: !action::is_command(&action.name),
        name: action.name,
        prompt: action.prompt,
        note: None,
        recreate: false,
    }
}

fn run_talk(cfg: &Config, dir: &Path, project: &str, talk: &Talk) -> Result<Ended, String> {
    static LAST: AtomicU32 = AtomicU32::new(0);
    let run = |cmd: Command| {
        let id = LAST.fetch_add(1, SeqCst) + 1;
        RUNNING.store(id, SeqCst);
        let ended = converse_once(cmd, || STOP.load(SeqCst) == id);
        RUNNING.store(0, SeqCst);
        ended
    };
    if let Some(cmd) = talk.quiet(cfg, dir, project) {
        record_talk(project, &talk.name);
        return run(cmd?);
    }
    let new = cfg.agent_cmd("new")?;
    let agent = cfg.agent_name();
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
        let ended = run(command(&cmdline, message.as_deref(), dir, project)?)?;
        // すぐに失敗したら、続けられる会話がないとみなす
        let failed = matches!(&ended, Ended::Exited(status) if !status.success());
        if !failed || started.elapsed() >= Duration::from_secs(3) {
            return Ok(ended);
        }
        ui::info("new conversation");
    }
    let id = new_session_id()?;
    if kept {
        db.set_session(project, &talk.name, agent, &id)?;
    }
    let prompt = format!("README.md を読んでください。\n\n{}", talk.request());
    let cmdline = new.replace(SESSION, &id);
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
    fn session_ids_are_uuid_v4() {
        let id = new_session_id().unwrap();
        let lens: Vec<usize> = id.split('-').map(str::len).collect();
        assert_eq!(lens, [8, 4, 4, 4, 12]);
        assert_eq!(&id[14..15], "4");
        assert!("89ab".contains(&id[19..20]));
        assert_ne!(id, new_session_id().unwrap());
    }
}
