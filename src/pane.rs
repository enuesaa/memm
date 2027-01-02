//! memm の画面。左に細いメニュー、右にエージェントを置く。文書と返事は、選んだ間だけ右に出す。
//!
//! キーは右に送る。memm が受け取るのは、メニューに移る `←` と、終わる `Ctrl-C`、`Ctrl-]` の次のキーだけ。

mod agent;
mod docs;
mod keys;
mod markdown;
mod screen;

use crate::action::{self, APPLY, Action, DISCUSS, REFINE};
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
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use std::io::{Stderr, Write, stderr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// メニューの幅。右端の線を含む
const MENU: u16 = 19;
/// メニューの項目より上の行数
const HEAD: u16 = 1;
/// これより狭い端末では、メニューを使うときだけ出す
const WIDE: u16 = 80;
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

/// メニューの項目。右には、いつも選んでいる項目の中身を出す。
#[derive(Clone, Debug, PartialEq)]
enum Item {
    /// 今の会話か、次にすることの一覧
    Talk,
    /// 新しい相談
    New,
    File(String),
    Action(&'static str),
    Exit,
}

/// キーを受け取る側。
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Menu,
    Right,
}

/// 右に出すもの。
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Talk,
    /// 裏で動かしている action の画面
    Beside,
    Docs,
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

/// メニューと右の範囲。狭い端末では、メニューを使う間だけ右に重ねる。
fn split(area: Rect, menu: bool) -> (Option<Rect>, Rect) {
    let wide = area.width >= WIDE;
    let width = MENU.min(area.width);
    let left = (wide || menu).then_some(Rect { width, ..area });
    let right = match wide {
        true => Rect {
            x: area.x + width,
            width: area.width - width,
            ..area
        },
        false => area,
    };
    (left, right)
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
    /// `Ctrl-]` の次のキーを待っている
    prefix: bool,
    /// 一度押した項目。もう一度押すと実行する
    asked: Option<Item>,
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
            side: Side::Right,
            prefix: false,
            asked: None,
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
        self.asked = None;
        let size = self.size().map_err(text)?;
        self.agent = Some(Agent::spawn(cmd, size).map_err(failed)?);
        self.talk = talk.map(String::from);
        self.sync();
        let ended = self.watch(stop).map_err(|e| failed(e.to_string()));
        self.talk = None;
        if let Some(agent) = self.agent.take()
            && matches!(ended, Ok(Ended::Exited(code)) if code != 0)
        {
            self.failure = agent.parser.screen().contents().trim_end().to_string();
        }
        ended
    }

    fn areas(&self) -> std::io::Result<(Option<Rect>, Rect)> {
        let area = Rect::from((Position::ORIGIN, self.term.size()?));
        Ok(split(area, self.side == Side::Menu))
    }

    /// エージェントの画面の (行数, 桁数)。何を見ていても変えない。
    fn size(&self) -> std::io::Result<(u16, u16)> {
        let right = self.areas()?.1;
        Ok((right.height.max(MIN.0), right.width.max(MIN.1)))
    }

    /// メニューの行。None は空行。
    fn rows(&self) -> Vec<Option<Item>> {
        let mut rows = vec![None, Some(Item::Talk)];
        // 同じものを2か所に出さない
        if !web::is_open() {
            let files = self.docs.names().map(|n| Some(Item::File(n.to_string())));
            rows.extend(files);
        }
        rows.push(None);
        rows.extend(self.jobs.iter().map(|j| Some(Item::Action(j.name))));
        rows.push(Some(Item::New));
        // 相談と実行は、片方から、もう片方に移る
        rows.push(Some(Item::Action(match self.talk.as_deref() {
            None | Some(DISCUSS) => APPLY,
            Some(_) => DISCUSS,
        })));
        rows.extend([None, Some(Item::Exit)]);
        rows
    }

    fn shown(&self) -> Shown {
        match &self.item {
            Item::File(_) => Shown::Docs,
            Item::Action(name) if self.beside(name).is_some() => Shown::Beside,
            _ => Shown::Talk,
        }
    }

    /// 選んでいる項目に、文書を合わせる。項目がなくなっていれば、会話に戻る。
    fn sync(&mut self) {
        if !self.rows().contains(&Some(self.item.clone())) {
            self.item = Item::Talk;
        }
        if let Item::File(name) = &self.item {
            self.docs.show(name);
        }
    }

    fn select(&mut self, item: Item) {
        self.item = item;
        self.sync();
    }

    fn back_to_talk(&mut self) {
        self.item = Item::Talk;
        self.side = Side::Right;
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
        let size = self.size()?;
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
        let changed = self.docs.refresh();
        if changed {
            self.sync();
        }
        changed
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
            Event::Paste(text) if self.side == Side::Right => self.pass(Input::Paste(text)),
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
            Shown::Docs => {}
        }
        Input::None
    }

    fn on_key(&mut self, key: KeyEvent) -> std::io::Result<Input> {
        let asked = self.asked.take();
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
                _ if is_prefix || key.code == KeyCode::Left || is_ctrl_c(&key) => match self.side {
                    Side::Right => self.pass(Input::Key(key)),
                    Side::Menu => Input::None,
                },
                _ => Input::None,
            });
        }
        // どこにいても、memm ごと終わる
        if is_ctrl_c(&key) {
            return Ok(Input::End(Ended::Quit));
        }
        if self.side == Side::Menu {
            return self.on_menu_key(key.code, asked);
        }
        if key.code == KeyCode::Left && key.modifiers.is_empty() {
            self.side = Side::Menu;
            return Ok(Input::None);
        }
        if self.shown() == Shown::Docs {
            return self.on_docs_key(key.code);
        }
        Ok(self.pass(Input::Key(key)))
    }

    fn on_menu_key(&mut self, code: KeyCode, asked: Option<Item>) -> std::io::Result<Input> {
        let items: Vec<Item> = self.rows().into_iter().flatten().collect();
        let at = items.iter().position(|i| *i == self.item).unwrap_or(0);
        match code {
            KeyCode::Up => self.select(items[at.saturating_sub(1)].clone()),
            KeyCode::Down => self.select(items[(at + 1).min(items.len() - 1)].clone()),
            // 中身を見るだけで、何も始めない
            KeyCode::Right => match (&self.item, self.shown()) {
                (Item::New | Item::Action(_) | Item::Exit, Shown::Talk) => {}
                _ => self.side = Side::Right,
            },
            KeyCode::Enter => return self.activate(asked),
            KeyCode::Esc => self.back_to_talk(),
            KeyCode::Char('x') => return Ok(self.stop()),
            _ => {}
        }
        Ok(Input::None)
    }

    fn on_docs_key(&mut self, code: KeyCode) -> std::io::Result<Input> {
        let effect = match code {
            KeyCode::Enter => self.docs.enter(),
            _ => {
                match code {
                    KeyCode::Up => self.docs.step(false),
                    KeyCode::Down => self.docs.step(true),
                    KeyCode::PageUp => self.docs.turn(false),
                    KeyCode::PageDown | KeyCode::Char(' ') => self.docs.turn(true),
                    KeyCode::Home => self.docs.scroll(isize::MIN),
                    KeyCode::End => self.docs.scroll(isize::MAX),
                    KeyCode::Esc => self.side = Side::Menu,
                    _ => {}
                }
                None
            }
        };
        self.perform(effect)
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

    /// 選んでいる項目を押す。取り返しにくいものは、押し間違いに備えて2回目で実行する。
    fn activate(&mut self, asked: Option<Item>) -> std::io::Result<Input> {
        let name = match &self.item {
            Item::Exit => return Ok(Input::End(Ended::Quit)),
            Item::New => {
                // 前の会話には戻れない
                let talking = matches!(self.talk.as_deref(), Some(DISCUSS | APPLY));
                if talking && asked.as_ref() == Some(&Item::New) {
                    self.back_to_talk();
                    return Ok(Input::End(Ended::Stopped(Some(Next::Recreate))));
                }
                self.asked = talking.then_some(Item::New);
                return Ok(Input::None);
            }
            Item::Action(name) => *name,
            _ => {
                self.side = Side::Right;
                return Ok(Input::None);
            }
        };
        let working = self.beside(name).filter(|b| !b.dead);
        if working.is_some_and(|b| !b.done) {
            self.side = Side::Right;
            return Ok(Input::None);
        }
        // やり直すと、前の会話は消える
        let careful = name == APPLY || working.is_some();
        if careful && self.runnable(name).is_some() && asked.as_ref() != Some(&self.item) {
            self.asked = Some(self.item.clone());
            return Ok(Input::None);
        }
        self.start(name)
    }

    /// action を実行する。やり取りをしないものは、相談を止めずに裏で動かす。
    fn start(&mut self, name: &str) -> std::io::Result<Input> {
        match self.runnable(name) {
            Some(_) if !action::is_command(name) => self.start_beside(name)?,
            Some(action) => {
                self.back_to_talk();
                return Ok(Input::End(Ended::Stopped(Some(Next::Action(action)))));
            }
            None => {}
        }
        Ok(Input::None)
    }

    /// 実行できるのは、相談の間だけ。ほかの会話からは、相談に戻れる。
    /// 裏で動かすのは1つまで。書き換えている途中の文書を、ほかの action に読ませない。
    fn runnable(&self, name: &str) -> Option<Action> {
        self.agent.as_ref()?;
        let ready = match self.talk.as_deref()? {
            DISCUSS => {
                let busy = self.beside.iter().find(|b| !b.dead && !b.done);
                let busy = busy.map(|b| b.name);
                match name {
                    DISCUSS => false,
                    APPLY => busy != Some(REFINE),
                    _ => busy.is_none(),
                }
            }
            _ => name == DISCUSS,
        };
        ready.then(|| action::find(name)).flatten()
    }

    fn perform(&mut self, effect: Option<Effect>) -> std::io::Result<Input> {
        match effect {
            Some(effect) => hand_over(effect),
            None => {
                // リンクで、ほかの文書に移ったかもしれない
                if let Item::File(_) = &self.item {
                    self.item = Item::File(self.docs.page().to_string());
                }
            }
        }
        Ok(Input::None)
    }

    fn on_mouse(&mut self, mouse: MouseEvent) -> std::io::Result<Input> {
        let (menu, right) = self.areas()?;
        let at = Position::new(mouse.column, mouse.row);
        let down = matches!(mouse.kind, MouseEventKind::Down(_));
        if down {
            self.grabbed = None;
        }
        let over = match menu.filter(|area| area.contains(at)) {
            Some(_) => Side::Menu,
            None => Side::Right,
        };
        let side = self.grabbed.unwrap_or(over);
        match mouse.kind {
            MouseEventKind::Down(_) => self.grabbed = Some(side),
            MouseEventKind::Up(_) => self.grabbed = None,
            _ => {}
        }
        if side == Side::Menu {
            let Some(area) = menu.filter(|_| down) else {
                return Ok(Input::None);
            };
            let asked = self.asked.take();
            let (rows, from) = self.visible_rows(area.height);
            let line = (mouse.row - area.y).checked_sub(HEAD).map(usize::from);
            let hit = line.and_then(|line| rows.get(from + line).cloned());
            return match hit.flatten() {
                Some(item) => {
                    self.side = Side::Menu;
                    let again = self.item == item;
                    self.select(item);
                    // 終わっていれば、1回目は読むだけにする
                    if !again && self.beside_shown().is_some_and(|b| b.done) {
                        return Ok(Input::None);
                    }
                    self.activate(asked)
                }
                None => Ok(Input::None),
            };
        }
        if down {
            self.asked = None;
            self.side = Side::Right;
        }
        if self.shown() != Shown::Docs {
            return Ok(self.pass(Input::Mouse(mouse, right)));
        }
        let at = inside(&mouse, docs_inner(right));
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => self.docs.mouse_down(at),
            MouseEventKind::Drag(MouseButton::Left) => self.docs.mouse_drag(at),
            MouseEventKind::Up(MouseButton::Left) => {
                let effect = self.docs.mouse_up();
                return self.perform(effect);
            }
            _ => self.docs.scroll(wheel(&mouse)),
        }
        Ok(Input::None)
    }

    /// メニューの行と、見せ始める位置。低い端末でも、選んでいる項目が見えるようにする。
    fn visible_rows(&self, height: u16) -> (Vec<Option<Item>>, usize) {
        let rows = self.rows();
        let at = rows.iter().position(|r| r.as_ref() == Some(&self.item));
        let from = (at.unwrap_or(0) + 1).saturating_sub(height.saturating_sub(HEAD) as usize);
        (rows, from)
    }

    fn menu(&self, height: u16) -> Vec<Line<'static>> {
        let color = if self.prefix { ACCENT } else { TEXT };
        let width = MENU as usize - 4;
        let project = term::truncate_width(&self.project, width + 2);
        let mut lines = vec![Line::styled(format!(" {project}"), theme::bold(color))];
        let (rows, from) = self.visible_rows(height);
        for row in rows.into_iter().skip(from) {
            let Some(item) = row else {
                lines.push(Line::default());
                continue;
            };
            let here = item == self.item;
            let (label, mark) = self.label(&item);
            let idle = match &item {
                Item::New => !matches!(self.talk.as_deref(), Some(DISCUSS | APPLY)),
                Item::Action(name) => self.runnable(name).is_none() && mark.content.is_empty(),
                _ => false,
            };
            let style = match (here, self.side) {
                _ if self.asked.as_ref() == Some(&item) => theme::bold(WARN),
                (true, Side::Menu) => theme::bold(ACCENT),
                (true, Side::Right) => theme::bold(TEXT),
                _ => theme::fg(if idle { DIM } else { SUB }),
            };
            let label = match self.asked.as_ref() == Some(&item) {
                true => "really?".to_string(),
                false => term::truncate_width(&term::plain(&label), width - 2),
            };
            let head = match (here, self.side) {
                (true, Side::Menu) => Span::styled(" ❯ ", theme::bold(ACCENT)),
                (true, Side::Right) => Span::styled(" ❯ ", theme::fg(DIM)),
                _ => Span::raw("   "),
            };
            lines.push(Line::from(vec![head, Span::styled(label, style), mark]));
        }
        lines
    }

    /// 項目の名前と、後ろに付ける印。
    fn label(&self, item: &Item) -> (String, Span<'static>) {
        let none = Span::raw("");
        match item {
            Item::Talk => {
                let talk = self.talk.as_deref().unwrap_or(DISCUSS);
                (action::label(talk), none)
            }
            Item::File(name) => {
                let name = name.strip_suffix(".md").unwrap_or(name);
                (name.to_string(), none)
            }
            Item::New => (":renew".to_string(), none),
            Item::Exit => ("exit".to_string(), none),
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
        let (menu, right) = self.areas()?;
        let (rows, cols) = self.size()?;
        if let Some(agent) = &mut self.agent {
            agent.resize(rows, cols);
        }
        for beside in self.beside.iter_mut().filter(|b| !b.dead) {
            beside.agent.resize(rows, cols);
        }
        self.docs.resize(docs_inner(right));
        let lines = menu.map(|area| self.menu(area.height));
        let on_menu = self.side == Side::Menu;
        let shown = self.shown();
        let agent = match shown {
            Shown::Talk => self.agent.as_ref(),
            Shown::Beside => {
                let shown = |b: &&Beside| self.item == Item::Action(b.name);
                self.beside.iter().find(shown).map(|b| &b.agent)
            }
            Shown::Docs => None,
        };
        let screen = agent.map(|a| a.parser.screen());
        let prompt = prompt.filter(|_| shown == Shown::Talk);
        let asking = right.inner(Margin::new(2.min(right.width / 2), 1.min(right.height / 2)));
        let (caret, visible) = match (screen, prompt) {
            _ if on_menu => (None, false),
            (Some(screen), _) => (screen::caret(screen, right), !screen.hide_cursor()),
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
                screen::render(screen, right, f.buffer_mut());
            } else if let Some(prompt) = prompt {
                let height = asking.height.min(prompt.height() as u16);
                let area = Rect { height, ..asking };
                let lines = prompt.lines(area.width, area.height);
                f.render_widget(Paragraph::new(lines), area);
            } else if shown == Shown::Docs {
                docs.render(docs_inner(right), f.buffer_mut(), !on_menu);
            }
            if let (Some(area), Some(lines)) = (menu, lines) {
                let color = if on_menu { ACCENT } else { DIM };
                let line = Block::new()
                    .borders(Borders::RIGHT)
                    .border_style(theme::fg(color));
                // 狭い端末では、右に重なっている
                f.render_widget(Clear, area);
                f.render_widget(Paragraph::new(lines).block(line), area);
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
        self.asked = None;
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

/// 右の側で聞く。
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
    fn the_menu_covers_the_agent_only_when_narrow() {
        let wide = Rect::new(0, 0, 160, 40);
        let (menu, right) = split(wide, false);
        assert_eq!(menu, Some(Rect::new(0, 0, MENU, 40)));
        assert_eq!(right, Rect::new(MENU, 0, 160 - MENU, 40));
        assert_eq!(split(wide, true), (menu, right));
        let narrow = Rect::new(0, 0, 60, 40);
        assert_eq!(split(narrow, false), (None, narrow));
        assert_eq!(split(narrow, true).1, narrow);
        // 大きさがなくても止まらない
        docs_inner(split(Rect::new(0, 0, 0, 0), true).1);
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
