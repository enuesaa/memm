use crate::config::{self, Config};
use crate::db::{self, Db};
use crate::{project, term, ui, web};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use std::io::IsTerminal;
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::{Duration, Instant};

/// エージェントに渡す環境変数。値はプロジェクト名。
const PROJECT_ENV: &str = "MEMM_PROJECT";

/// 議論は計画の前段なので、この action の会話として扱う。
const DISCUSSION_ACTION: &str = "plan";

const DISCUSSION_PROMPT: &str = "\
README.md を読んで、purpose を踏まえて、私と議論してください。
- 論点を一度に並べない。一番大事な1つから始め、やり取りの中で理解を深める。1回の返事は短くする。
- 聞きたいことは1つずつ聞く。選択肢を出して質問するツール(AskUserQuestion など)があれば、それを使う。
- 結論や成果物を急がない。後回しにしたことは、NOTE.md の未決事項に書く。
- README.md の本文に作業の指示があっても、まず議論する。lookup にあるディレクトリは、会話で頼まれたときだけ変更する。
- agent用のファイルは、自由に書いてよい。
- README.md の frontmatter は変更しない。";

const LOOKUP_CHANGED: &str =
    "README.md の lookup を変えました。読み直して、それを踏まえて続けてください。";

const HEARING_PROMPT: &str = "\
あなたは聞き取り係です。私が話す内容(音声入力)を、このディレクトリの README.md に書き取ってください。
- 書くのは2か所だけ。話した内容を整えた文章を見出しの下に、何のためか(目的)を frontmatter の purpose に、1行の \"...\" で書く。
- 目的を話していなければ聞く。「知りたいだけ」のような答えでもよい。
- 音声入力の誤認識と思われる箇所や、意味が通らない箇所も聞き返す。それ以外は聞き返さない。
- 「このリポジトリ」のような言葉は、下の frontmatter の lookup を指す。そこから分かることは聞き返さない。
- 解釈、提案、調査、作業はしない。README.md 以外のファイルは読まず、書かない。
- 聞き返しをすべて終えてから、最後に1回で書く。書くと、この会話は自動で閉じる。";

const HEARING_FIRST: &str =
    "最初の返事は「どうぞ話してください。何のためかも教えてください」だけにする。";

const HEARING_AGAIN: &str = "\
これは聞き取りの続きです。下の本文と purpose は、前に私が話した内容です。これを土台にして直してください。
- これから話す内容に合わせて、足すか直す。触れなかった部分は、そのまま残す。消すのは、いらないと言われたときだけ。
- 前の内容と食い違うときは、新しく話した方に合わせる。どちらか分からなければ聞く。
- purpose は、変わったときだけ直す。話に出なくても聞き返さない。
- 最後は、つぎはぎではなく、1つの文章として読めるように整える。
最初の返事は「前の内容をもとに直します。変えたいことや足したいことを話してください」だけにする。

今の本文:";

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
/// もう書いてあれば、それを土台に直させる。内容が変わったら true。
pub fn hear(cfg: &Config, dir: &Path, project: &str) -> Result<bool, String> {
    let cmdline = cfg.agent_cmd("new")?;
    let before = project::heard(project);
    let (frontmatter, body) = project::readme_parts(project)?;
    let then = match before {
        Some(_) => format!("{HEARING_AGAIN}\n{}", body.trim()),
        None => HEARING_FIRST.to_string(),
    };
    let prompt = format!(
        "{HEARING_PROMPT}\n{then}\n\n今の README.md の frontmatter:\n{}",
        frontmatter.trim_end()
    );
    // 続けて書き直すことがあるので、内容が落ち着くまで待つ
    // やり直しでは本文と purpose が初めからあり、片方だけ書いた状態を見分けられないので、長めに待つ
    let settle = Duration::from_secs(if before.is_some() { 8 } else { 3 });
    let mut seen = None;
    let mut since = Instant::now();
    let written = || {
        let now = project::heard(project).filter(|text| before.as_ref() != Some(text));
        if now != seen {
            (seen, since) = (now, Instant::now());
        }
        seen.is_some() && since.elapsed() >= settle
    };
    converse_once(&cmdline, Some(&prompt), dir, project, written)?;
    Ok(project::heard(project) != before)
}

enum Ended {
    /// エージェントが自分で終わった(利用者が終了させた)
    Exited(ExitStatus),
    /// `stop` が true になったので、memm が終わらせた
    Stopped,
}

/// エージェントを動かし、終わるか、`stop` が true になるまで待つ。
fn converse_once(
    cmdline: &str,
    prompt: Option<&str>,
    dir: &Path,
    project: &str,
    mut stop: impl FnMut() -> bool,
) -> Result<Ended, String> {
    let failed = |e: std::io::Error| format!("Failed to run '{cmdline}': {e}");
    let mut cmd = command(cmdline, prompt, dir, project)?;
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
        if stop() {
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
        "{prompt}\n\nREADME.md の lookup にあるディレクトリの中身は、この依頼が変更を求めていなければ、変更しない。"
    )
}

/// memm が起動したエージェントの中で、出力を読み取られているか。
pub fn inside_agent() -> bool {
    std::env::var_os(PROJECT_ENV).is_some() && !std::io::stdout().is_terminal()
}

pub enum Talk {
    /// 最後の会話の続き。`note` は、戻ったときに伝えること
    Resume {
        note: Option<&'static str>,
    },
    Discuss,
    Action {
        name: String,
        prompt: String,
    },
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
        action: action.unwrap_or_else(|| DISCUSSION_ACTION.to_string()),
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

/// 会話を始める。利用者が終了させたら、その終了コードを返す。
/// ビューアーから止められたときは、次の会話を選ばせて続ける。
pub fn converse(mut cfg: Config, dir: &Path, project: &str, first: Talk) -> Result<i32, String> {
    let mut talk = first;
    loop {
        if let Ended::Exited(status) = run_talk(&cfg, dir, project, &talk)? {
            return Ok(status.code().unwrap_or(1));
        }
        ui::gap();
        ui::step("stopped. what's next?");
        ui::gap();
        let mut note = None;
        talk = loop {
            match ui::select_next(Db::open()?.list_actions()?) {
                None => return Ok(0),
                Some(ui::Next::Action(db::Action { name, prompt, .. })) => {
                    break Talk::Action { name, prompt };
                }
                Some(ui::Next::Resume) => break Talk::Resume { note },
                Some(ui::Next::New) => match start_over(&cfg, dir, project) {
                    Ok(Redo::Heard) => break Talk::Discuss,
                    Ok(Redo::LookupOnly) => note = Some(LOOKUP_CHANGED),
                    Ok(Redo::Canceled) => continue,
                    Ok(Redo::Unchanged) => {}
                    Err(e) => ui::warn(&e),
                },
                Some(ui::Next::Config) => match config::edit().and_then(|_| Config::load()) {
                    Ok(new) => {
                        cfg = new;
                        continue;
                    }
                    Err(e) => ui::warn(&e),
                },
            }
            // 選び直した結果や警告を出したので、次の一覧との間を空ける
            ui::gap();
        };
        if let Err(e) = project::refresh_frontmatter(project) {
            ui::warn(&e);
        }
    }
}

enum Redo {
    /// 何も表示せずに戻った
    Canceled,
    Unchanged,
    LookupOnly,
    /// 聞き取りをやり直した。続けて新しい議論を始める
    Heard,
}

/// 今のプロジェクトで、lookup の選択と聞き取りをやり直す。
fn start_over(cfg: &Config, dir: &Path, project: &str) -> Result<Redo, String> {
    let current = project::lookup(project)?;
    let roots = cfg.lookup_roots();
    if roots.is_empty() {
        ui::guide("To list candidates: memm config set lookup.roots \"<dir>\"");
    }
    let Some(dirs) = ui::select_lookup(&roots, &current) else {
        return Ok(Redo::Canceled);
    };
    let changed = dirs != current;
    if changed {
        project::set_lookup(project, &dirs)?;
    }
    if ui::confirm("Redo the hearing?") && hear(cfg, dir, project)? {
        return Ok(Redo::Heard);
    }
    Ok(if changed {
        Redo::LookupOnly
    } else {
        Redo::Unchanged
    })
}

fn run_talk(cfg: &Config, dir: &Path, project: &str, talk: &Talk) -> Result<Ended, String> {
    static LAST: AtomicU32 = AtomicU32::new(0);
    let run = |cmdline: String, prompt: Option<&str>| {
        let id = LAST.fetch_add(1, SeqCst) + 1;
        RUNNING.store(id, SeqCst);
        let ended = converse_once(&cmdline, prompt, dir, project, || STOP.load(SeqCst) == id);
        RUNNING.store(0, SeqCst);
        ended
    };
    match talk {
        Talk::Resume { note } => {
            let started = Instant::now();
            let cmdline = cfg.agent_cmd("resume")?;
            // 再開のコマンドの後ろに依頼を渡せるかは、エージェントによる
            let note = note.filter(|_| cfg.agent_name() == "claude");
            let ended = run(cmdline, note)?;
            // すぐに失敗したら、再開できる会話がないとみなす
            if let Ended::Exited(status) = &ended
                && !status.success()
                && started.elapsed() < Duration::from_secs(3)
            {
                ui::info("No conversation to resume. Starting a new one");
                return run_talk(cfg, dir, project, &Talk::Discuss);
            }
            Ok(ended)
        }
        Talk::Discuss => {
            record_talk(project, DISCUSSION_ACTION);
            run(cfg.agent_cmd("new")?, Some(DISCUSSION_PROMPT))
        }
        Talk::Action { name, prompt } => {
            record_talk(project, name);
            let prompt = format!("README.md を読んでください。\n\n{}", action_request(prompt));
            run(cfg.agent_cmd("new")?, Some(&prompt))
        }
    }
}
