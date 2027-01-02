//! memm の画面。上に1行のメニュー、下にエージェントを置く。文書とほかの action は、選んだ間だけ下に出す。
//!
//! キーは下に送る。memm が受け取るのは、メニューに移る `←` `→` と、終わる `Ctrl-C`、`Ctrl-]` の次のキーだけ。

mod agent;
mod docs;
mod keys;
mod markdown;
mod screen;

use crate::action::{self, APPLY, Action, DISCUSS};
use crate::launch;
use crate::term::{self, Prompt};
use crate::theme::{self, ACCENT, DIM, DONE, SUB, TEXT, WARN};
use crate::ui::Next;
use crate::web;
use agent::Agent;
use docs::{Docs, Effect};
use nix::sys::termios::{FlushArg, tcflush};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::crossterm::{cursor, execute, queue, terminal};
use ratatui::layout::{Margin, Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use std::io::{Stderr, Write, stderr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

/// メニューの行数。下の1行は空ける
const MENU: u16 = 2;
/// 文書の1行の幅の上限。長すぎると読みにくい
const LINE: u16 = 100;
/// 擬似端末の大きさの下限。小さすぎると、全角文字を置けない
const MIN: (u16, u16) = (3, 10);
/// 入力を待つ時間。出力を描くまでの遅れの上限にもなる
const TICK: Duration = Duration::from_millis(8);
/// 描き終わりの合図を待つ時間の上限
const SYNC_LIMIT: Duration = Duration::from_millis(150);

/// 会話の終わり方。
pub enum Ended {
    /// エージェントが自分で終わった(利用者が終了させた)。終了コード
    Exited(i32),
    /// 用が済んだので、memm が終わらせた
    Finished,
    /// 利用者が、画面の操作で止めた。続けてすることを選んでいれば、それも
    Stopped(Option<Next>),
    /// memm ごと終わらせる
    Quit,
}

/// 全画面の表示。途中で抜けても、必ず端末を元に戻す。
struct Fullscreen {
    /// 修飾キーを区別できる端末か
    enhanced: bool,
}

impl Fullscreen {
    fn enter() -> std::io::Result<Fullscreen> {
        terminal::enable_raw_mode()?;
        let enhanced = terminal::supports_keyboard_enhancement().unwrap_or(false);
        let guard = Fullscreen { enhanced };
        term::hold(true);
        execute!(
            stderr(),
            terminal::EnterAlternateScreen,
            event::EnableBracketedPaste,
            event::EnableFocusChange,
            event::EnableMouseCapture
        )?;
        if enhanced {
            let flags = event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;
            execute!(stderr(), event::PushKeyboardEnhancementFlags(flags))?;
        }
        Ok(guard)
    }
}

impl Drop for Fullscreen {
    fn drop(&mut self) {
        if self.enhanced {
            let _ = execute!(stderr(), event::PopKeyboardEnhancementFlags);
        }
        let _ = execute!(
            stderr(),
            event::DisableMouseCapture,
            event::DisableFocusChange,
            event::DisableBracketedPaste,
            terminal::LeaveAlternateScreen,
            cursor::Show
        );
        discard_input();
        let _ = terminal::disable_raw_mode();
        term::hold(false);
    }
}

/// 終わる間に押されたキーを捨てる。残すと、memm 向けの符号がシェルに入力されてしまう。
/// 押しっぱなしでも終われるように、待つ時間には上限を付ける。
fn discard_input() {
    let since = Instant::now();
    while since.elapsed() < Duration::from_millis(500)
        && event::poll(Duration::from_millis(50)).unwrap_or(false)
    {
        let _ = event::read();
    }
    let _ = tcflush(std::io::stdin(), FlushArg::TCIFLUSH);
}

/// メニューの項目。下には、いつも選んでいる項目の中身を出す。
#[derive(Clone, Debug, PartialEq)]
enum Item {
    /// プロジェクトの名前。下に、たまに使うものを並べる
    Home,
    /// 今の会話か、次にすることの一覧
    Talk,
    Action(&'static str),
}

/// キーを受け取る側。
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Menu,
    Body,
}

/// 下に出すもの。
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Talk,
    /// 裏で動かしている action の画面
    Beside,
    Home,
    /// まだ何もない。相談の画面を出すと、前の結果に見えてしまう
    Nothing,
}

/// 相談を止めずに、裏で動かせる action。
pub struct Job {
    pub name: &'static str,
    pub cmd: Command,
    /// 返事が書かれるファイル
    pub answer: PathBuf,
}

/// 裏で動かしている action。終わっても、話を続けられるように閉じない。
struct Beside {
    name: &'static str,
    /// 返事が書かれるファイル
    answer: PathBuf,
    agent: Agent,
    /// 最初の返事が終わった
    done: bool,
    /// 失敗して終わった。最後の画面を残しておく
    dead: bool,
}

impl Beside {
    fn close(mut self) {
        if !self.dead {
            let _ = self.agent.terminate();
        }
        let _ = std::fs::remove_file(&self.answer);
    }
}

/// 会話に渡すもの。memm が受け取った操作は含まない。
enum Input {
    None,
    Key(KeyEvent),
    Paste(String),
    Mouse(MouseEvent, Rect),
    Focus(bool),
    End(Ended),
}

/// 上のメニューと、その下の範囲。
fn split(area: Rect) -> (Rect, Rect) {
    let height = MENU.min(area.height);
    let body = Rect {
        y: area.y + height,
        height: area.height - height,
        ..area
    };
    (Rect { height, ..area }, body)
}

/// プロジェクトの名前を選んだときに並べるもの。
#[derive(Clone, Copy, PartialEq)]
enum Chore {
    /// 文書をブラウザで開く
    Docs,
    /// 前の相談を忘れて、新しく始める
    Renew,
    Exit,
}

/// 一覧の幅
const LIST: u16 = 20;

/// プロジェクトの名前を選んだときの、左の一覧と、右の文書。
fn split_home(body: Rect) -> (Rect, Rect) {
    let area = body.inner(Margin::new(0, 1.min(body.height / 2)));
    let width = LIST.min(area.width);
    let docs = Rect {
        x: body.x + width,
        width: body.width - width,
        ..body
    };
    (Rect { width, ..area }, docs_inner(docs))
}

/// 枠。周りを空けて、真ん中に置く。端末が小さければ、中の広さを優先する。
fn frame(body: Rect) -> Rect {
    let margin = |size: u16, enough: u16| (size / 8).min(size.saturating_sub(enough) / 2);
    body.inner(Margin::new(margin(body.width, 82), margin(body.height, 26)))
}

/// 枠の内側。
fn in_frame(body: Rect) -> Rect {
    let frame = frame(body);
    frame.inner(Margin::new(1.min(frame.width / 2), 1.min(frame.height / 2)))
}

pub struct View {
    agent: Option<Agent>,
    /// 今の会話の action の名前。聞き取りの間と、会話がない間は None
    talk: Option<String>,
    beside: Vec<Beside>,
    /// 裏で動かす action。メニューに並べる順
    jobs: Vec<Job>,
    term: Terminal<CrosstermBackend<Stderr>>,
    docs: Docs,
    project: String,
    item: Item,
    side: Side,
    /// `chores` のうち、選んでいるもの
    chore: Chore,
    /// `Ctrl-]` の次のキーを待っている
    prefix: bool,
    /// `:apply` を空にしたか。次は、続きからではなく新しく始める
    emptied: bool,
    /// マウスのボタンを押し始めた側。離すまで、同じ側に送る
    grabbed: Option<Side>,
    checked: Instant,
    checked_beside: Instant,
    /// 失敗して終わったエージェントの、最後の画面。閉じた後に出す
    failure: String,
    /// 端末を戻すのは最後にする
    guard: Fullscreen,
}

impl Drop for View {
    fn drop(&mut self) {
        while let Some(beside) = self.beside.pop() {
            beside.close();
        }
        if !self.failure.is_empty() {
            term::say(std::mem::take(&mut self.failure), true);
        }
    }
}

fn text(e: std::io::Error) -> String {
    e.to_string()
}

impl View {
    /// `jobs` は、やり取りをしない action を実行できないエージェントでは空。
    pub fn open(dir: &Path, project: &str, jobs: Vec<Job>) -> Result<View, String> {
        term::require_terminal()?;
        let guard = Fullscreen::enter().map_err(text)?;
        Ok(View {
            agent: None,
            talk: None,
            beside: vec![],
            jobs,
            term: Terminal::new(CrosstermBackend::new(stderr())).map_err(text)?,
            docs: Docs::new(dir),
            project: project.to_string(),
            item: Item::Talk,
            side: Side::Body,
            chore: Chore::Exit,
            prefix: false,
            emptied: false,
            grabbed: None,
            checked: Instant::now(),
            checked_beside: Instant::now(),
            failure: String::new(),
            guard,
        })
    }

    /// エージェントを動かし、終わるか、`stop` が true になるまで待つ。
    pub fn run(
        &mut self,
        cmd: &Command,
        talk: Option<&str>,
        stop: impl FnMut() -> bool,
    ) -> Result<Ended, String> {
        let prog = cmd.get_program().to_string_lossy().into_owned();
        let failed = |e: String| format!("Failed to run '{prog}': {e}");
        self.failure.clear();
        self.talk = talk.map(String::from);
        let size = self.size(self.talk_is_framed()).map_err(text)?;
        self.agent = Some(Agent::spawn(cmd, size).map_err(failed)?);
        self.select(self.item.clone());
        let ended = self.watch(stop).map_err(|e| failed(e.to_string()));
        self.talk = None;
        if let Some(agent) = self.agent.take()
            && matches!(ended, Ok(Ended::Exited(code)) if code != 0)
        {
            self.failure = agent.parser.screen().contents().trim_end().to_string();
        }
        ended
    }

    fn areas(&self) -> std::io::Result<(Rect, Rect)> {
        let area = Rect::from((Position::ORIGIN, self.term.size()?));
        Ok(split(area))
    }

    /// エージェントの画面の (行数, 桁数)。枠を消しても変えない。
    fn size(&self, framed: bool) -> std::io::Result<(u16, u16)> {
        let (_, body) = self.areas()?;
        let area = if framed { in_frame(body) } else { body };
        Ok((area.height.max(MIN.0), area.width.max(MIN.1)))
    }

    /// 相談は、いつでもすぐに話せるように、枠で囲まない。
    fn talk_is_framed(&self) -> bool {
        self.talk.as_deref().is_some_and(|talk| talk != DISCUSS)
    }

    fn framed(&self) -> bool {
        match &self.item {
            Item::Talk => self.talk_is_framed(),
            Item::Action(name) => *name != DISCUSS,
            _ => false,
        }
    }

    /// メニューの項目。左から並べる。今の会話も、その action の場所に置く。
    fn items(&self) -> Vec<Item> {
        let talk = self.talk.as_deref().unwrap_or(DISCUSS);
        let place = |name: &'static str| match name == talk {
            true => Item::Talk,
            false => Item::Action(name),
        };
        let mut items = vec![Item::Home, place(DISCUSS)];
        items.extend(self.jobs.iter().map(|j| place(j.name)));
        items.push(place(APPLY));
        items
    }

    /// プロジェクトの名前を選んだときの一覧。
    fn chores(&self) -> Vec<Chore> {
        let docs = web::is_open().then_some(Chore::Docs);
        let talking = self.agent.is_some() && self.talk.is_some();
        let renew = talking.then_some(Chore::Renew);
        docs.into_iter().chain(renew).chain([Chore::Exit]).collect()
    }

    fn shown(&self) -> Shown {
        match &self.item {
            Item::Home => Shown::Home,
            Item::Action(name) if self.beside(name).is_some() => Shown::Beside,
            Item::Talk => Shown::Talk,
            _ => Shown::Nothing,
        }
    }

    /// 項目がなくなっていれば、会話に戻る。
    fn select(&mut self, item: Item) {
        self.item = match self.items().contains(&item) {
            true => item,
            false => Item::Talk,
        };
        // 枠があるものは、枠を選ぶところから。ほかは、すぐに入力できる
        self.side = match self.item {
            Item::Talk if !self.talk_is_framed() => Side::Body,
            _ => Side::Menu,
        };
        // Enter だけで、相談を忘れてしまわないようにする
        self.chore = match web::is_open() {
            true => Chore::Docs,
            false => Chore::Exit,
        };
    }

    fn back_to_talk(&mut self) {
        self.select(Item::Talk);
    }

    fn beside(&self, name: &str) -> Option<&Beside> {
        self.beside.iter().find(|b| b.name == name)
    }

    /// 裏で動かしている action のうち、画面に出しているもの。
    fn beside_shown(&mut self) -> Option<&mut Beside> {
        let Item::Action(name) = &self.item else {
            return None;
        };
        self.beside.iter_mut().find(|b| b.name == *name)
    }

    /// 相談を止めずに始める。
    fn start_beside(&mut self, name: &str) -> std::io::Result<()> {
        self.close_beside(name);
        let size = self.size(true)?;
        let Some(job) = self.jobs.iter().find(|j| j.name == name) else {
            return Ok(());
        };
        match Agent::spawn(&job.cmd, size) {
            Ok(agent) => {
                launch::record_talk(&self.project, name);
                self.beside.push(Beside {
                    name: job.name,
                    answer: job.answer.clone(),
                    agent,
                    done: false,
                    dead: false,
                });
                // 動いている画面を見せる
                self.item = Item::Action(job.name);
                self.side = Side::Menu;
            }
            Err(e) => crate::ui::warn(&e),
        }
        Ok(())
    }

    fn close_beside(&mut self, name: &str) {
        if let Some(at) = self.beside.iter().position(|b| b.name == name) {
            self.beside.remove(at).close();
            // 入力の続きが、相談に入らないようにする
            if matches!(self.item, Item::Action(shown) if shown == name) {
                self.side = Side::Menu;
            }
        }
    }

    /// 裏で動かしているものを進める。描き直すなら true。
    fn watch_beside(&mut self) -> std::io::Result<bool> {
        let due = self.checked_beside.elapsed() >= Duration::from_millis(100);
        if due {
            self.checked_beside = Instant::now();
        }
        let (mut seen, mut ended) = (false, vec![]);
        for beside in self.beside.iter_mut().filter(|b| !b.dead) {
            let (news, closed) = beside.agent.pump()?;
            seen |= news;
            if !due && !closed {
                continue;
            }
            if !beside.done && launch::read_answer(&beside.answer).is_some() {
                beside.done = true;
                seen = true;
            }
            match beside.agent.child.try_wait()? {
                None => {}
                // 利用者が終了させた
                Some(status) if status.success() => ended.push(beside.name),
                Some(_) => {
                    beside.agent.pump()?;
                    beside.dead = true;
                    seen = true;
                }
            }
        }
        for name in &ended {
            self.close_beside(name);
        }
        Ok(seen || !ended.is_empty())
    }

    /// 溜まった操作を受け取る。会話に渡すものは `take` に渡す。`take` が Some を返したら終わる。
    fn listen<T>(
        &mut self,
        mut take: impl FnMut(&mut View, Input) -> std::io::Result<Option<T>>,
    ) -> std::io::Result<(bool, Option<T>)> {
        let ready = event::poll(TICK)?;
        let seen = self.watch_beside()?;
        if web::exiting() {
            return Ok((true, take(self, Input::End(Ended::Quit))?));
        }
        if !ready {
            return Ok((self.refresh() || seen, None));
        }
        // 貼り付けや速い入力を、1つずつ描かずにまとめて送る
        while event::poll(Duration::ZERO)? {
            let ev = event::read()?;
            let input = self.on_event(ev)?;
            if let Some(done) = take(self, input)? {
                return Ok((true, Some(done)));
            }
        }
        Ok((true, None))
    }

    /// ときどき、文書が変わっていないか確かめる。
    fn refresh(&mut self) -> bool {
        if self.checked.elapsed() < Duration::from_secs(1) {
            return false;
        }
        self.checked = Instant::now();
        self.docs.refresh()
    }

    fn watch(&mut self, mut stop: impl FnMut() -> bool) -> std::io::Result<Ended> {
        let (mut dirty, mut drawn, mut checked) = (true, Instant::now(), Instant::now());
        loop {
            let (seen, ended) = self.listen(|view, input| {
                if let Input::End(ended) = input {
                    return Ok(Some(ended));
                }
                if let Some(agent) = &mut view.agent {
                    feed(agent, input);
                }
                Ok(None)
            })?;
            dirty |= seen;
            let agent = self.agent.as_mut().expect("動いている間だけ呼ぶ");
            if let Some(ended) = ended {
                agent.terminate()?;
                return Ok(ended);
            }
            let (seen, closed) = agent.pump()?;
            dirty |= seen;
            if checked.elapsed() >= Duration::from_millis(100) || closed {
                checked = Instant::now();
                if let Some(status) = agent.child.try_wait()? {
                    // 終わり際の出力を読み切る
                    let limit = Instant::now() + Duration::from_millis(200);
                    while !agent.read().1 && Instant::now() < limit {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    return Ok(Ended::Exited(status.exit_code() as i32));
                }
                if stop() {
                    agent.terminate()?;
                    return Ok(Ended::Finished);
                }
            }
            // エージェントが描いている途中の画面は出さない
            let drawing = agent.parser.callbacks().sync && drawn.elapsed() < SYNC_LIMIT;
            if dirty && !drawing {
                self.draw(None::<&NoPrompt>)?;
                (dirty, drawn) = (false, Instant::now());
            }
        }
    }

    /// memm が受け取る操作を済ませ、残りを会話のために返す。
    fn on_event(&mut self, ev: Event) -> std::io::Result<Input> {
        Ok(match ev {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.on_key(key)?,
            Event::Mouse(mouse) => self.on_mouse(mouse)?,
            Event::Paste(text) if self.side == Side::Body => self.pass(Input::Paste(text)),
            Event::FocusGained => Input::Focus(true),
            Event::FocusLost => Input::Focus(false),
            _ => Input::None,
        })
    }

    /// 裏のものを見ていれば、それに渡す。会話を見ていれば、そのまま返す。
    fn pass(&mut self, input: Input) -> Input {
        match self.shown() {
            Shown::Talk => return input,
            Shown::Beside => {
                if let Some(beside) = self.beside_shown().filter(|b| !b.dead) {
                    feed(&mut beside.agent, input);
                }
            }
            Shown::Home | Shown::Nothing => {}
        }
        Input::None
    }

    fn on_key(&mut self, key: KeyEvent) -> std::io::Result<Input> {
        let is_prefix = is_prefix(&key, self.guard.enhanced);
        if !self.prefix && is_prefix {
            self.prefix = true;
            return Ok(Input::None);
        }
        if std::mem::take(&mut self.prefix) {
            return Ok(match key.code {
                KeyCode::Char('x') => self.stop(),
                KeyCode::Char('q') => Input::End(Ended::Quit),
                // 普段は memm が受け取るので、エージェントに送る手段を残す
                _ if is_prefix
                    || matches!(key.code, KeyCode::Left | KeyCode::Right | KeyCode::Esc)
                    || is_ctrl_c(&key) =>
                {
                    match self.side {
                        Side::Body => self.pass(Input::Key(key)),
                        Side::Menu => Input::None,
                    }
                }
                _ => Input::None,
            });
        }
        // どこにいても、memm ごと終わる
        if is_ctrl_c(&key) {
            return Ok(Input::End(Ended::Quit));
        }
        if key.modifiers.is_empty() && matches!(key.code, KeyCode::Left | KeyCode::Right) {
            let items = self.items();
            let at = items.iter().position(|i| *i == self.item).unwrap_or(0);
            let next = match key.code {
                KeyCode::Left => at.saturating_sub(1),
                _ => (at + 1).min(items.len() - 1),
            };
            if next != at {
                self.select(items[next].clone());
            }
            return Ok(Input::None);
        }
        if self.side == Side::Menu {
            return self.on_menu_key(key.code);
        }
        if self.framed() && key.code == KeyCode::Esc && key.modifiers.is_empty() {
            self.side = Side::Menu;
            return Ok(Input::None);
        }
        Ok(self.pass(Input::Key(key)))
    }

    fn on_menu_key(&mut self, code: KeyCode) -> std::io::Result<Input> {
        if self.item == Item::Home && self.on_home_key(code) {
            return Ok(Input::None);
        }
        match code {
            // 始めていなければ、会話に戻る
            KeyCode::Esc if !matches!(self.shown(), Shown::Talk | Shown::Beside) => {
                self.back_to_talk();
            }
            KeyCode::Enter => return self.activate(),
            // 日本語入力のままだと、全角の空白が届く
            KeyCode::Char(' ' | '\u{3000}') => return Ok(self.empty()),
            KeyCode::Char('x') => return Ok(self.stop()),
            _ => {}
        }
        Ok(Input::None)
    }

    /// 上下で一覧を選び、Space で文書を送る。
    fn on_home_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Up | KeyCode::Down => {
                let chores = self.chores();
                let at = chores.iter().position(|c| *c == self.chore).unwrap_or(0);
                let next = match code {
                    KeyCode::Up => at.saturating_sub(1),
                    _ => (at + 1).min(chores.len() - 1),
                };
                self.chore = chores[next];
            }
            KeyCode::PageUp => self.docs.turn(false),
            KeyCode::PageDown => self.docs.turn(true),
            // 戻るキーを知らなくても読み直せるように、最後まで来たら先頭に戻る
            KeyCode::Char(' ' | '\u{3000}') if self.docs.at_end() => self.docs.scroll(isize::MIN),
            KeyCode::Char(' ' | '\u{3000}') => self.docs.turn(true),
            KeyCode::Home => self.docs.scroll(isize::MIN),
            KeyCode::End => self.docs.scroll(isize::MAX),
            _ => return false,
        }
        true
    }

    /// 見ているものを止める。会話なら、次にすることを選ばせる。
    fn stop(&mut self) -> Input {
        match (self.shown(), &self.item) {
            (Shown::Beside, Item::Action(name)) => self.close_beside(name),
            (Shown::Talk, _) if self.agent.is_some() && self.item == Item::Talk => {
                return Input::End(Ended::Stopped(None));
            }
            _ => {}
        }
        Input::None
    }

    /// 選んでいる項目を押す。会話があれば中に入り、まだなければ始める。
    fn activate(&mut self) -> std::io::Result<Input> {
        match self.item {
            Item::Home => match self.chore {
                Chore::Docs => web::browse(),
                Chore::Renew => {
                    let discuss = action::find(DISCUSS).expect("ACTIONS にある");
                    self.back_to_talk();
                    return Ok(Input::End(Ended::Stopped(Some(Next::Recreate(discuss)))));
                }
                Chore::Exit => return Ok(Input::End(Ended::Quit)),
            },
            Item::Action(name) if self.beside(name).is_none() => return self.start(name),
            _ => self.side = Side::Body,
        }
        Ok(Input::None)
    }

    /// 選んでいる項目を、始める前の空に戻せるか。
    fn can_empty(&self) -> bool {
        match self.item {
            _ if self.side == Side::Body => false,
            Item::Action(name) => self.beside(name).is_some_and(|b| b.done || b.dead),
            Item::Talk => self.agent.is_some() && self.talk_is_framed(),
            _ => false,
        }
    }

    fn empty(&mut self) -> Input {
        match self.item {
            _ if !self.can_empty() => {}
            Item::Action(name) => self.close_beside(name),
            // 相談に戻し、空になった枠を見せておく
            _ => {
                if let Some(discuss) = self.runnable(DISCUSS) {
                    self.emptied = true;
                    self.item = Item::Action(APPLY);
                    return Input::End(Ended::Stopped(Some(Next::Action(discuss))));
                }
            }
        }
        Input::None
    }

    /// action を実行する。やり取りをしないものは、相談を止めずに裏で動かす。
    fn start(&mut self, name: &str) -> std::io::Result<Input> {
        match self.runnable(name) {
            Some(_) if !action::is_command(name) => self.start_beside(name)?,
            Some(action) => {
                self.back_to_talk();
                let next = match name == APPLY && std::mem::take(&mut self.emptied) {
                    true => Next::Recreate(action),
                    false => Next::Action(action),
                };
                return Ok(Input::End(Ended::Stopped(Some(next))));
            }
            None => {}
        }
        Ok(Input::None)
    }

    /// 実行できるのは、相談の間だけ。ほかの会話からは、相談に戻れる。
    /// 同時に動かす action は1つまで。書き換えている途中のファイルを、ほかの action に読ませない。
    fn runnable(&self, name: &str) -> Option<Action> {
        self.agent.as_ref()?;
        let ready = match self.talk.as_deref()? {
            DISCUSS => name != DISCUSS && self.beside.iter().all(|b| b.dead || b.done),
            _ => name == DISCUSS,
        };
        ready.then(|| action::find(name)).flatten()
    }

    fn on_mouse(&mut self, mouse: MouseEvent) -> std::io::Result<Input> {
        let (menu, body) = self.areas()?;
        let at = Position::new(mouse.column, mouse.row);
        let down = matches!(mouse.kind, MouseEventKind::Down(_));
        if down {
            self.grabbed = None;
        }
        let over = match menu.contains(at) {
            true => Side::Menu,
            false => Side::Body,
        };
        let side = self.grabbed.unwrap_or(over);
        match mouse.kind {
            MouseEventKind::Down(_) => self.grabbed = Some(side),
            MouseEventKind::Up(_) => self.grabbed = None,
            _ => {}
        }
        if side == Side::Menu {
            if !down {
                return Ok(Input::None);
            }
            let places = self.places(menu.width);
            let hit = places.into_iter().find(|(_, _, x, width)| {
                mouse.row == menu.y && (*x..x + width).contains(&mouse.column)
            });
            return match hit.map(|(item, ..)| item) {
                // もう一度押すと、Enter と同じ
                Some(item) if item == self.item && self.side == Side::Menu => self.activate(),
                Some(item) => {
                    self.select(item);
                    Ok(Input::None)
                }
                None => Ok(Input::None),
            };
        }
        let (list, page) = split_home(body);
        if self.shown() == Shown::Home && down && mouse.column < list.right() {
            let row = mouse.row.checked_sub(list.y).map(usize::from);
            if let Some(chore) = row.and_then(|row| self.chores().into_iter().nth(row)) {
                self.chore = chore;
                return self.activate();
            }
            return Ok(Input::None);
        }
        if self.shown() == Shown::Nothing {
            return Ok(Input::None);
        }
        // 枠の外の余白
        if down && self.framed() && !frame(body).contains(at) {
            return Ok(Input::None);
        }
        if self.shown() != Shown::Home {
            if down {
                self.side = Side::Body;
            }
            let area = if self.framed() { in_frame(body) } else { body };
            return Ok(self.pass(Input::Mouse(mouse, area)));
        }
        let at = inside(&mouse, page);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => self.docs.mouse_down(at),
            MouseEventKind::Drag(MouseButton::Left) => self.docs.mouse_drag(at),
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(effect) = self.docs.mouse_up() {
                    hand_over(effect);
                }
            }
            _ => self.docs.scroll(wheel(&mouse)),
        }
        Ok(Input::None)
    }

    /// 見せる項目の (名前, 位置, 幅)。
    /// 印が出ても、並びが動かないようにする。入りきらなければ、選んでいる項目まで送る。
    fn places(&self, width: u16) -> Vec<(Item, String, u16, u16)> {
        let mut sized: Vec<(Item, String, u16)> = (self.items().into_iter())
            .map(|item| {
                let label = self.label(&item).0;
                let mark = match &item {
                    Item::Action(name) if self.jobs.iter().any(|j| j.name == *name) => 2,
                    _ => 0,
                };
                let size = label.width() + mark;
                (item, label, size as u16 + 3)
            })
            .collect();
        // 入りきらなければ、まずプロジェクトの名前を縮める
        let others: u16 = sized[1..].iter().map(|(.., w)| w).sum();
        let room = width.saturating_sub(others + 3).max(8);
        sized[0].1 = term::truncate_width(&sized[0].1, room as usize);
        sized[0].2 = sized[0].1.width() as u16 + 3;
        let at = sized.iter().position(|(item, ..)| *item == self.item);
        let at = at.unwrap_or(0);
        let fits = |from: &usize| sized[*from..=at].iter().map(|(.., w)| w).sum::<u16>() <= width;
        let from = (0..=at).find(fits).unwrap_or(at);
        let mut x = 0;
        let places = sized.into_iter().skip(from).map(|(item, label, w)| {
            x += w;
            (item, label, x - w, w)
        });
        places.collect()
    }

    fn menu(&self, width: u16) -> Line<'static> {
        let mut spans = vec![];
        for (item, label, _, width) in self.places(width) {
            let here = item == self.item;
            let mark = self.label(&item).1;
            let idle = match &item {
                Item::Action(name) => self.runnable(name).is_none() && mark.content.is_empty(),
                _ => false,
            };
            let style = match &item {
                _ if here => theme::bold(ACCENT),
                Item::Home => theme::bold(if self.prefix { ACCENT } else { TEXT }),
                _ => theme::fg(if idle { DIM } else { SUB }),
            };
            let head = match here {
                true => Span::styled(" ❯ ", theme::bold(ACCENT)),
                false => Span::raw("   "),
            };
            let used = head.width() + label.width() + mark.width();
            let rest = " ".repeat((width as usize).saturating_sub(used));
            spans.extend([head, Span::styled(label, style), mark, Span::raw(rest)]);
        }
        Line::from(spans)
    }

    /// 枠か文書の右上に出す、今押せるキー。
    fn hint(&self) -> &'static str {
        match self.item {
            Item::Home if self.docs.overflows() => "Space: scroll",
            _ if !self.framed() => "",
            _ if self.side == Side::Body => "Esc: menu",
            _ if self.can_empty() => "Space: empty",
            Item::Action(name) if self.beside(name).is_none() && self.runnable(name).is_some() => {
                "Enter: run"
            }
            _ => "",
        }
    }

    /// プロジェクトの名前を選んだときの、下の一覧。
    fn home(&self) -> Vec<Line<'static>> {
        let row = |chore| {
            let name = match chore {
                Chore::Docs => "open web UI".to_string(),
                Chore::Renew => format!("{DISCUSS} (renew)"),
                Chore::Exit => "exit".to_string(),
            };
            match chore == self.chore {
                true => Line::styled(format!(" ❯ {name}"), theme::bold(ACCENT)),
                false => Line::styled(format!("   {name}"), theme::fg(SUB)),
            }
        };
        self.chores().into_iter().map(row).collect()
    }

    /// 項目の名前と、後ろに付ける印。
    fn label(&self, item: &Item) -> (String, Span<'static>) {
        let none = Span::raw("");
        match item {
            Item::Home => (term::plain(&self.project), none),
            Item::Talk => {
                let talk = self.talk.as_deref().unwrap_or(DISCUSS);
                (action::label(talk), none)
            }
            Item::Action(name) => {
                let mark = match self.beside(name) {
                    Some(beside) if beside.dead => Span::styled(" !", theme::bold(WARN)),
                    Some(beside) if beside.done => Span::styled(" ✓", theme::fg(DONE)),
                    Some(_) => Span::styled(" …", theme::bold(TEXT)),
                    None => none,
                };
                (action::label(name), mark)
            }
        }
    }

    fn draw<P: Prompt>(&mut self, prompt: Option<&P>) -> std::io::Result<()> {
        self.term.autoresize()?;
        let (menu, body) = self.areas()?;
        let (rows, cols) = self.size(self.talk_is_framed())?;
        if let Some(agent) = &mut self.agent {
            agent.resize(rows, cols);
        }
        let (rows, cols) = self.size(true)?;
        for beside in self.beside.iter_mut().filter(|b| !b.dead) {
            beside.agent.resize(rows, cols);
        }
        let (list, page) = split_home(body);
        self.docs.resize(page);
        let line = self.menu(menu.width);
        let on_menu = self.side == Side::Menu;
        let framed = self.framed();
        let hint = Line::styled(self.hint(), theme::fg(ACCENT)).right_aligned();
        let area = if framed { in_frame(body) } else { body };
        let home = (self.item == Item::Home).then(|| self.home());
        let shown = self.shown();
        let agent = match shown {
            Shown::Talk => self.agent.as_ref(),
            Shown::Beside => {
                let shown = |b: &&Beside| self.item == Item::Action(b.name);
                self.beside.iter().find(shown).map(|b| &b.agent)
            }
            Shown::Home | Shown::Nothing => None,
        };
        let screen = agent.map(|a| a.parser.screen());
        let prompt = prompt.filter(|_| shown == Shown::Talk);
        let asking = body.inner(Margin::new(2.min(body.width / 2), 1.min(body.height / 2)));
        let (caret, visible) = match (screen, prompt) {
            _ if on_menu => (None, false),
            (Some(screen), _) => (screen::caret(screen, area), !screen.hide_cursor()),
            (None, Some(prompt)) => {
                let at = prompt.cursor(asking.width);
                let at = at.map(|(x, y)| Position::new(asking.x + x, asking.y + y));
                (at.filter(|at| asking.contains(*at)), true)
            }
            _ => (None, false),
        };
        let docs = &self.docs;

        queue!(stderr(), terminal::BeginSynchronizedUpdate)?;
        self.term.draw(|f| {
            if let Some(screen) = screen {
                screen::render(screen, area, f.buffer_mut());
            } else if let Some(prompt) = prompt {
                let height = asking.height.min(prompt.height() as u16);
                let area = Rect { height, ..asking };
                let lines = prompt.lines(area.width, area.height);
                f.render_widget(Paragraph::new(lines), area);
            } else if let Some(home) = home {
                f.render_widget(Paragraph::new(home), list);
                docs.render(page, f.buffer_mut());
                let above = Rect {
                    y: body.y,
                    height: 1,
                    ..page
                };
                f.render_widget(&hint, above.intersection(body));
            }
            f.render_widget(Paragraph::new(line), menu);
            if framed {
                let color = if on_menu { ACCENT } else { DIM };
                let block = Block::bordered().border_style(theme::fg(color));
                let frame = frame(body);
                f.render_widget(block, frame);
                let above = Rect {
                    y: frame.y.saturating_sub(1),
                    height: 1,
                    ..frame
                };
                f.render_widget(hint, above.intersection(f.area()));
            }
            screen::fill_wide(f.buffer_mut());
            if let Some(at) = caret.filter(|_| visible) {
                f.set_cursor_position(at);
            }
        })?;
        // 隠していても位置は合わせる。IME の変換中の文字がここに出る
        if let Some(at) = caret {
            queue!(stderr(), cursor::MoveTo(at.x, at.y))?;
        }
        execute!(stderr(), terminal::EndSynchronizedUpdate)
    }

    fn ask_inside<P: Prompt>(&mut self, prompt: &mut P) -> std::io::Result<Option<P::Output>> {
        self.back_to_talk();
        let mut dirty = true;
        loop {
            if dirty {
                self.draw(Some(prompt))?;
            }
            let (seen, done) = self.listen(|_, input| {
                Ok(match input {
                    Input::Key(key) => prompt.on_key(key.code, key.modifiers),
                    Input::Paste(text) => {
                        prompt.on_paste(&text);
                        None
                    }
                    Input::End(_) => Some(None),
                    _ => None,
                })
            })?;
            if let Some(done) = done {
                return Ok(done);
            }
            dirty = seen;
        }
    }
}

/// エージェントに渡す。
fn feed(agent: &mut Agent, input: Input) {
    let screen = agent.parser.screen();
    match input {
        Input::Key(key) => {
            let kitty = agent.parser.callbacks().kitty();
            let bytes = keys::key(&key, kitty, screen.application_cursor());
            // 過去の出力を見ていたら、今の画面に戻す
            agent.parser.screen_mut().set_scrollback(0);
            agent.send(bytes);
            if key.code == KeyCode::Char('z') && key.modifiers == KeyModifiers::CONTROL {
                // 中断すると、戻す手段がない
                agent.wake = Some(Instant::now() + Duration::from_millis(500));
            }
        }
        Input::Paste(text) => {
            let bytes = keys::paste(&text, screen.bracketed_paste());
            agent.parser.screen_mut().set_scrollback(0);
            agent.send(bytes);
        }
        Input::Focus(on) if agent.parser.callbacks().focus => {
            agent.send(if on { b"\x1b[I" } else { b"\x1b[O" }.to_vec());
        }
        Input::Mouse(mouse, area) => {
            let at = inside(&mouse, area);
            let mode = screen.mouse_protocol_mode();
            let wheel = wheel(&mouse);
            if mode != vt100::MouseProtocolMode::None {
                let encoding = screen.mouse_protocol_encoding();
                agent.send(keys::mouse(&mouse, at, mode, encoding));
            } else if wheel != 0 && screen.alternate_screen() {
                let code = if wheel < 0 {
                    KeyCode::Up
                } else {
                    KeyCode::Down
                };
                let key = KeyEvent::new(code, KeyModifiers::NONE);
                let bytes = keys::key(&key, false, screen.application_cursor());
                agent.send(bytes.repeat(3));
            } else if wheel != 0 {
                let rows = screen.scrollback().saturating_add_signed(-wheel);
                agent.parser.screen_mut().set_scrollback(rows);
            }
        }
        _ => {}
    }
}

/// 下の側で聞く。
impl term::Stage for View {
    fn ask<P: Prompt>(&mut self, mut prompt: P) -> Option<P::Output> {
        self.ask_inside(&mut prompt).ok()?
    }
}

/// エージェントを出している間の、`draw` の引数。
struct NoPrompt;

impl Prompt for NoPrompt {
    type Output = ();
    fn height(&self) -> usize {
        0
    }
    fn lines(&self, _: u16, _: u16) -> Vec<Line<'static>> {
        vec![]
    }
    fn on_key(&mut self, _: KeyCode, _: KeyModifiers) -> Option<Option<()>> {
        None
    }
    fn on_paste(&mut self, _: &str) {}
}

/// 文書の文字を置く範囲。
fn docs_inner(area: Rect) -> Rect {
    let margin = 2.min(area.width);
    Rect {
        x: area.x + margin,
        y: area.y + 1.min(area.height),
        width: (area.width - margin).saturating_sub(2).min(LINE),
        height: area.height.saturating_sub(1),
    }
}

/// `area` の中での (列, 行)。外に出ていれば、端に寄せる。
fn inside(mouse: &MouseEvent, area: Rect) -> (u16, u16) {
    let clamp = |at: u16, from: u16, size: u16| at.saturating_sub(from).min(size.saturating_sub(1));
    (
        clamp(mouse.column, area.x, area.width),
        clamp(mouse.row, area.y, area.height),
    )
}

fn wheel(mouse: &MouseEvent) -> isize {
    match mouse.kind {
        MouseEventKind::ScrollUp => -3,
        MouseEventKind::ScrollDown => 3,
        _ => 0,
    }
}

fn is_ctrl_c(key: &KeyEvent) -> bool {
    key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c')
}

/// `Ctrl-]`。修飾キーを区別できない端末では、同じ符号が Ctrl-5 として届く。
fn is_prefix(key: &KeyEvent, enhanced: bool) -> bool {
    key.modifiers == KeyModifiers::CONTROL
        && (key.code == KeyCode::Char(']') || !enhanced && key.code == KeyCode::Char('5'))
}

fn hand_over(effect: Effect) {
    match effect {
        Effect::Copy(text) => copy(text),
        Effect::Browse(url) => {
            let prog = if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            };
            let mut cmd = quiet(prog);
            cmd.arg(url).stdin(Stdio::null());
            // 終わるまで戻らない環境でも、画面を止めない
            std::thread::spawn(move || cmd.status());
        }
    }
}

fn quiet(prog: &str) -> Command {
    let mut cmd = Command::new(prog);
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    cmd
}

/// クリップボードに入れる。macOS のほかは、端末に頼む。
fn copy(text: String) {
    if cfg!(target_os = "macos") {
        std::thread::spawn(move || {
            let child = quiet("pbcopy")
                .env("LC_CTYPE", "UTF-8")
                .stdin(Stdio::piped())
                .spawn();
            if let Ok(mut child) = child {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                let _ = child.wait();
            }
        });
        return;
    }
    let _ = write!(stderr(), "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = stderr().flush();
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let chunk = |chunk: &[u8]| {
        let at = |i: usize| chunk.get(i).copied().unwrap_or(0) as u32;
        let n = at(0) << 16 | at(1) << 8 | at(2);
        let letter = move |i: usize| match i <= chunk.len() {
            true => TABLE[(n >> (18 - 6 * i) & 63) as usize] as char,
            false => '=',
        };
        [letter(0), letter(1), letter(2), letter(3)]
    };
    bytes.chunks(3).flat_map(chunk).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_sits_above_the_agent() {
        let (menu, body) = split(Rect::new(0, 0, 100, 40));
        assert_eq!(menu, Rect::new(0, 0, 100, 2));
        assert_eq!(body, Rect::new(0, 2, 100, 38));
        // 大きさがなくても止まらない
        split_home(split(Rect::new(0, 0, 0, 0)).1);
        in_frame(Rect::new(0, 0, 0, 0));
        // 広ければ周りを空け、狭ければ空けない
        assert_eq!(
            in_frame(Rect::new(0, 2, 200, 48)),
            Rect::new(26, 9, 148, 34)
        );
        assert_eq!(in_frame(Rect::new(0, 2, 80, 22)), Rect::new(1, 3, 78, 20));
        assert_eq!(split(Rect::new(0, 0, 9, 1)).1.height, 0);
    }

    #[test]
    fn the_prefix_is_not_confused_with_ctrl_5() {
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        assert!(is_prefix(&key(']'), true) && is_prefix(&key('5'), false));
        assert!(!is_prefix(&key('5'), true));
        assert!(!is_prefix(&KeyEvent::from(KeyCode::Char(']')), true));
    }

    #[test]
    fn base64_pads_the_end() {
        for (text, code) in [("", ""), ("a", "YQ=="), ("ab", "YWI="), ("日", "5pel")] {
            assert_eq!(base64(text.as_bytes()), code);
        }
    }
}
