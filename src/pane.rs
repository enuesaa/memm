//! memm の画面。左に文書、右にエージェントか、次にすることの一覧を置く。上端に操作を並べる。
//! `:review` は、右の下に並べて動かす。
//!
//! 普段のキーは右に送る。memm が受け取るのは、文書に移る `←` と、`Ctrl-]` の次のキーだけ。

mod agent;
mod docs;
mod keys;
mod markdown;
mod screen;

use crate::action::{self, Action};
use crate::launch;
use crate::term::{self, Prompt};
use crate::theme::{self, ACCENT, DIM, DONE, SUB, TEXT, WARN};
use agent::Agent;
use docs::{Docs, Effect, Over};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::crossterm::{cursor, execute, queue, terminal};
use ratatui::layout::{Margin, Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use std::collections::BTreeMap;
use std::io::{Stderr, Write, stderr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// これより狭い端末では、文書とエージェントを並べない
const WIDE: u16 = 120;
/// これより低ければ、右を上下に分けず、片方だけを出す
const TALL: u16 = 24;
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
    /// 利用者が、画面の操作で止めた。続けて実行する action があれば、それも
    Stopped(Option<Action>),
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
        let _ = terminal::disable_raw_mode();
        term::hold(false);
    }
}

/// 画面の分け方。並べられないときは、片方だけを広く出す。
#[derive(Debug, PartialEq)]
struct Areas {
    bar: Rect,
    docs: Option<Rect>,
    right: Option<Rect>,
}

fn split(area: Rect, docs: bool) -> Areas {
    let bar = Rect {
        height: area.height.min(1),
        ..area
    };
    let body = Rect {
        y: area.y + bar.height,
        height: area.height - bar.height,
        ..area
    };
    let (docs, right) = match (docs, area.width >= WIDE) {
        (false, _) => (None, Some(body)),
        (true, false) => (Some(body), None),
        (true, true) => {
            let width = body.width / 2;
            let left = Rect { width, ..body };
            let right = Rect {
                x: body.x + width,
                width: body.width - width,
                ..body
            };
            (Some(left), Some(right))
        }
    };
    Areas { bar, docs, right }
}

/// 右の側の分け方。(上, 境の線, 下)。`below` は、分けられないときに下を出すか。
fn stack(right: Rect, two: bool, below: bool) -> (Option<Rect>, Option<Rect>, Option<Rect>) {
    match (two, right.height >= TALL) {
        (false, _) => (Some(right), None, None),
        (true, false) if below => (None, None, Some(right)),
        (true, false) => (Some(right), None, None),
        (true, true) => {
            let height = right.height / 2;
            let part = |y, height| Some(Rect { y, height, ..right });
            (
                part(right.y, height),
                part(right.y + height, 1),
                part(right.y + height + 1, right.height - height - 1),
            )
        }
    }
}

/// 相談を止めずに、並べて動かすエージェント。返事の後も、閉じるまで聞き返せる。
struct Beside {
    agent: Agent,
    /// 最初の返事を受け取ったか
    answered: bool,
    /// 失敗して終わった。最後の画面を残しておく
    dead: bool,
}

/// 上端で押せるもの。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Button {
    Exit,
    Stop,
    /// 並べて動かしているものを閉じる
    Close,
    Run(&'static str),
    Answer(&'static str),
    Timeline,
}

/// 画面の中の場所。
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Docs,
    Right,
    Below,
}

/// 右の上に渡すもの。memm が受け取った操作と、下に渡したものは含まない。
enum Input {
    None,
    Key(KeyEvent),
    Paste(String),
    Mouse(MouseEvent, Rect),
    Focus(bool),
    End(Ended),
}

pub struct View {
    agent: Option<Agent>,
    beside: Option<Beside>,
    /// 並べて動かすときのコマンドと、返事が書かれるファイル
    beside_cmd: Option<(Command, PathBuf)>,
    /// 右の下にキーを送っている
    below: bool,
    /// 今の会話の action の名前。聞き取りの間と、会話がない間は None
    talk: Option<String>,
    term: Terminal<CrosstermBackend<Stderr>>,
    docs: Docs,
    project: String,
    /// 上端から実行できる action
    jobs: Vec<&'static str>,
    /// 実行した action の返事
    answers: BTreeMap<String, String>,
    /// 文書を出すか。利用者が切り替えるまでは、端末の幅で決める
    show_docs: Option<bool>,
    /// 文書をキーで操作している
    reading: bool,
    /// 上端をキーで操作しているとき、選んでいるボタン
    picked: Option<Button>,
    /// `Ctrl-]` の次のキーを待っている
    prefix: bool,
    /// 一度押したボタン。もう一度押すと実行する
    asked: Option<Button>,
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
        self.close_beside();
        if !self.failure.is_empty() {
            term::say(std::mem::take(&mut self.failure), true);
        }
    }
}

fn text(e: std::io::Error) -> String {
    e.to_string()
}

impl View {
    /// `beside` は、`:review` を並べて動かすコマンドと、返事が書かれるファイル。
    /// やり取りをしない action を実行できないエージェントでは None。
    pub fn open(
        dir: &Path,
        project: &str,
        beside: Option<(Command, PathBuf)>,
    ) -> Result<View, String> {
        term::require_terminal()?;
        let guard = Fullscreen::enter().map_err(text)?;
        let names = action::ACTIONS.into_iter().map(|a| a.name);
        Ok(View {
            agent: None,
            beside: None,
            below: false,
            talk: None,
            term: Terminal::new(CrosstermBackend::new(stderr())).map_err(text)?,
            docs: Docs::new(dir),
            project: project.to_string(),
            jobs: names
                .filter(|name| beside.is_some() && !action::is_command(name))
                .collect(),
            beside_cmd: beside,
            answers: BTreeMap::new(),
            show_docs: None,
            reading: false,
            picked: None,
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
        self.picked = None;
        let size = self.sizes().map_err(text)?.0;
        self.agent = Some(Agent::spawn(cmd, size).map_err(failed)?);
        self.talk = talk.map(String::from);
        let ended = self.watch(stop).map_err(|e| failed(e.to_string()));
        self.talk = None;
        if let Some(agent) = self.agent.take()
            && matches!(ended, Ok(Ended::Exited(code)) if code != 0)
        {
            self.failure = agent.parser.screen().contents().trim_end().to_string();
        }
        ended
    }

    /// 任せた action の返事を控えて、開いて見せる。
    pub fn answer(&mut self, name: &str, text: String) {
        self.docs.open(Over::Answer(name.to_string(), text.clone()));
        self.answers.insert(name.to_string(), text);
        self.show_docs = Some(true);
    }

    fn areas(&self) -> std::io::Result<Areas> {
        let size = self.term.size()?;
        let docs = self.show_docs.unwrap_or(size.width >= WIDE);
        Ok(split(Rect::from((Position::ORIGIN, size)), docs))
    }

    /// キーを文書の側で受け取るか。右の側が隠れているときは、いつも受け取る。
    fn reads(&self) -> std::io::Result<bool> {
        Ok(self.reading || self.areas()?.right.is_none())
    }

    /// 右の上と下の、画面の (行数, 桁数)。隠れている間は、出したときの大きさ。
    fn sizes(&self) -> std::io::Result<((u16, u16), (u16, u16))> {
        let right = match self.areas()?.right {
            Some(area) => area,
            None => {
                let whole = Rect::from((Position::ORIGIN, self.term.size()?));
                split(whole, false).right.unwrap_or(whole)
            }
        };
        let (above, _, below) = stack(right, self.beside.is_some(), self.below);
        let size = |area: Option<Rect>| {
            let area = area.unwrap_or(right);
            (area.height.max(MIN.0), area.width.max(MIN.1))
        };
        Ok((size(above), size(below)))
    }

    /// 相談を止めずに始める。もう動いていれば、そちらに移る。
    fn start_beside(&mut self) -> std::io::Result<()> {
        if self.beside.is_some() {
            self.below = true;
            return Ok(());
        }
        let size = self.sizes()?.1;
        let Some((cmd, path)) = &self.beside_cmd else {
            return Ok(());
        };
        let _ = std::fs::remove_file(path);
        match Agent::spawn(cmd, size) {
            Ok(agent) => {
                launch::record_talk(&self.project, action::REVIEW);
                self.answers.remove(action::REVIEW);
                self.beside = Some(Beside {
                    agent,
                    answered: false,
                    dead: false,
                });
            }
            Err(e) => crate::ui::warn(&e),
        }
        Ok(())
    }

    fn close_beside(&mut self) {
        self.below = false;
        if let Some(mut beside) = self.beside.take()
            && !beside.dead
        {
            let _ = beside.agent.terminate();
        }
        if let Some((_, path)) = &self.beside_cmd {
            let _ = std::fs::remove_file(path);
        }
    }

    /// 並べて動かしているものを進める。描き直すなら true。
    fn watch_beside(&mut self) -> std::io::Result<bool> {
        let Some(beside) = self.beside.as_mut().filter(|b| !b.dead) else {
            return Ok(false);
        };
        let (mut seen, closed) = beside.agent.pump()?;
        if self.checked_beside.elapsed() < Duration::from_millis(100) && !closed {
            return Ok(seen);
        }
        self.checked_beside = Instant::now();
        let status = beside.agent.child.try_wait()?;
        if !beside.answered
            && let Some((_, path)) = &self.beside_cmd
            && let Some(text) = launch::read_answer(path)
        {
            beside.answered = true;
            seen = true;
            self.answers
                .insert(action::REVIEW.to_string(), text.clone());
            // 相談を隠したり、読んでいるものを替えたりはしない
            let whole = Rect::from((Position::ORIGIN, self.term.size()?));
            if split(whole, true).right.is_some() && self.docs.over().is_none() {
                self.docs
                    .open(Over::Answer(action::REVIEW.to_string(), text));
                self.show_docs = Some(true);
            }
        }
        match status {
            Some(status) if status.success() => self.close_beside(),
            Some(_) => {
                if let Some(beside) = &mut self.beside {
                    beside.agent.pump()?;
                    beside.dead = true;
                }
            }
            None => return Ok(seen),
        }
        Ok(true)
    }

    /// 溜まった操作を受け取る。右の側に渡すものは `take` に渡す。`take` が Some を返したら終わる。
    fn listen<T>(
        &mut self,
        mut take: impl FnMut(&mut View, Input) -> std::io::Result<Option<T>>,
    ) -> std::io::Result<(bool, Option<T>)> {
        let ready = event::poll(TICK)?;
        let seen = self.watch_beside()?;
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
            let (seen, ended) = self.listen(View::pass)?;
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
            let beside = self.beside.as_ref().filter(|b| !b.dead);
            let sync = agent.parser.callbacks().sync
                || beside.is_some_and(|b| b.agent.parser.callbacks().sync);
            let drawing = sync && drawn.elapsed() < SYNC_LIMIT;
            if dirty && !drawing {
                self.draw(None::<&NoPrompt>)?;
                (dirty, drawn) = (false, Instant::now());
            }
        }
    }

    /// エージェントに渡す。
    fn pass(&mut self, input: Input) -> std::io::Result<Option<Ended>> {
        if let Input::End(ended) = input {
            return Ok(Some(ended));
        }
        if let Some(agent) = self.agent.as_mut() {
            feed(agent, input);
        }
        Ok(None)
    }

    /// 右の下に送っていれば渡し、そうでなければ上のために返す。
    fn send_below(&mut self, input: Input) -> Input {
        match self.beside.as_mut().filter(|_| self.below) {
            Some(beside) => {
                if !beside.dead {
                    feed(&mut beside.agent, input);
                }
                Input::None
            }
            None => input,
        }
    }

    /// memm が受け取る操作を済ませ、残りを右の側のために返す。
    fn on_event(&mut self, ev: Event) -> std::io::Result<Input> {
        Ok(match ev {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.on_key(key)?,
            Event::Mouse(mouse) => self.on_mouse(mouse)?,
            Event::Paste(text) if self.areas()?.right.is_some() => {
                self.reading = false;
                self.picked = None;
                self.send_below(Input::Paste(text))
            }
            Event::FocusGained => Input::Focus(true),
            Event::FocusLost => Input::Focus(false),
            _ => Input::None,
        })
    }

    fn on_key(&mut self, key: KeyEvent) -> std::io::Result<Input> {
        let asked = self.asked.take();
        let is_prefix = is_prefix(&key, self.guard.enhanced);
        if !self.prefix && is_prefix {
            self.prefix = true;
            return Ok(Input::None);
        }
        if std::mem::take(&mut self.prefix) && !is_prefix {
            self.picked = None;
            return self.on_command(key.code);
        }
        if let Some(button) = self.picked {
            return self.on_bar_key(key.code, button, asked);
        }
        if self.reads()? {
            self.on_reading_key(key)?;
            return Ok(Input::None);
        }
        if key.code == KeyCode::Left && key.modifiers.is_empty() {
            self.reading = true;
            self.show_docs = Some(true);
            return Ok(Input::None);
        }
        Ok(self.send_below(Input::Key(key)))
    }

    /// 上端に移る。押し間違えても何も始まらないように、2回押すものから始める。
    fn enter_bar(&mut self) {
        let buttons = self.buttons();
        let first = buttons.iter().find(|b| **b == Button::Stop);
        self.picked = first.or(buttons.first()).copied();
    }

    fn buttons(&self) -> Vec<Button> {
        self.bar().into_iter().filter_map(|(_, b)| b).collect()
    }

    fn on_bar_key(
        &mut self,
        code: KeyCode,
        button: Button,
        asked: Option<Button>,
    ) -> std::io::Result<Input> {
        let buttons = self.buttons();
        let at = buttons.iter().position(|b| *b == button).unwrap_or(0);
        match code {
            KeyCode::Left => self.picked = buttons.get(at.saturating_sub(1)).copied(),
            KeyCode::Right => self.picked = buttons.get(at + 1).or(buttons.last()).copied(),
            KeyCode::Down | KeyCode::Esc => self.picked = None,
            KeyCode::Enter => {
                let input = self.activate(button, asked)?;
                if self.asked.is_none() {
                    self.picked = None;
                    self.reading = matches!(button, Button::Timeline | Button::Answer(_))
                        && self.docs.over().is_some();
                }
                return Ok(input);
            }
            _ => {}
        }
        Ok(Input::None)
    }

    /// `Ctrl-]` の次のキー。
    fn on_command(&mut self, code: KeyCode) -> std::io::Result<Input> {
        match code {
            // 出す、キーで操作する、隠すの順に切り替える
            KeyCode::Char('d') => {
                let hide = self.reads()?;
                self.reading = !hide;
                self.show_docs = Some(!hide);
            }
            KeyCode::Char('t') => {
                self.press(Button::Timeline);
                self.reading = self.docs.over().is_some();
            }
            KeyCode::Char('a') => {
                let shown = self.docs.over().cloned();
                let next = self.next_answer(shown.as_ref());
                match next {
                    Some(name) => self.press(Button::Answer(name)),
                    None => {
                        self.docs.close();
                    }
                }
                self.reading = self.docs.over().is_some();
            }
            KeyCode::Char('x') if self.below => self.close_beside(),
            KeyCode::Down if self.beside.is_some() => {
                self.leave_docs()?;
                self.below = true;
            }
            KeyCode::Up => {
                self.leave_docs()?;
                self.below = false;
            }
            KeyCode::Char('x') if self.agent.is_some() => {
                return Ok(Input::End(Ended::Stopped(None)));
            }
            KeyCode::Char('q') => return Ok(Input::End(Ended::Quit)),
            // 普段は memm が受け取るので、エージェントに送る手段を残す
            KeyCode::Left if !self.reads()? => {
                return Ok(self.send_below(Input::Key(KeyEvent::from(KeyCode::Left))));
            }
            KeyCode::Char(c @ '1'..='9') => {
                if let Some(name) = self.jobs.get(c as usize - '1' as usize) {
                    return self.start(name);
                }
            }
            _ => {}
        }
        Ok(Input::None)
    }

    /// action を実行する。ファイルを変更しないものは、相談を止めずに並べる。
    fn start(&mut self, name: &str) -> std::io::Result<Input> {
        match self.runnable(name) {
            Some(_) if name == action::REVIEW => self.start_beside()?,
            Some(action) => return Ok(Input::End(Ended::Stopped(Some(action)))),
            None => {}
        }
        Ok(Input::None)
    }

    /// 開いている返事の次のもの。最後まで来たら None。
    fn next_answer(&self, shown: Option<&Over>) -> Option<&'static str> {
        let mut names = self
            .jobs
            .iter()
            .copied()
            .filter(|name| self.answers.contains_key(*name));
        match shown {
            Some(Over::Answer(name, _)) => names.skip_while(|n| n != name).nth(1),
            _ => names.next(),
        }
    }

    /// 実行できるのは、相談の間だけ。
    fn runnable(&self, name: &str) -> Option<Action> {
        let ready = self.agent.is_some() && self.talk.as_deref() == Some(action::DISCUSS);
        ready.then(|| action::find(name)).flatten()
    }

    fn on_reading_key(&mut self, key: KeyEvent) -> std::io::Result<()> {
        let effect = match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if !self.docs.step(false) && key.kind == KeyEventKind::Press {
                    self.enter_bar();
                }
                None
            }
            KeyCode::Left => {
                if !self.docs.close() {
                    self.enter_bar();
                }
                None
            }
            KeyCode::Right => {
                self.leave_docs()?;
                None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.docs.step(true);
                None
            }
            KeyCode::PageUp | KeyCode::Char('b') => {
                self.docs.page(false);
                None
            }
            KeyCode::PageDown | KeyCode::Char(' ') => {
                self.docs.page(true);
                None
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.docs.scroll(isize::MIN);
                None
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.docs.scroll(isize::MAX);
                None
            }
            KeyCode::Enter => self.docs.enter(),
            KeyCode::Char('c') => self.docs.answer().map(Effect::Copy),
            KeyCode::Char('i') => self.docs.answer().map(Effect::Insert),
            KeyCode::Esc | KeyCode::Char('q') => {
                if !self.docs.close() {
                    self.leave_docs()?;
                }
                None
            }
            _ => None,
        };
        self.perform(effect)
    }

    fn perform(&mut self, effect: Option<Effect>) -> std::io::Result<()> {
        match effect {
            Some(Effect::Insert(text)) => {
                let talking = self.talk.as_deref() == Some(action::DISCUSS);
                // 起動の途中で送ると、途中の改行で送信されてしまう
                if let Some(agent) = self.agent.as_mut().filter(|_| talking)
                    && agent.parser.screen().bracketed_paste()
                {
                    feed(agent, Input::Paste(text));
                    self.below = false;
                    self.leave_docs()?;
                }
            }
            Some(effect) => hand_over(effect),
            None => {}
        }
        Ok(())
    }

    /// 右の側の操作に戻る。並べられなければ、文書を隠す。
    fn leave_docs(&mut self) -> std::io::Result<()> {
        self.reading = false;
        if self.areas()?.right.is_none() {
            self.show_docs = None;
        }
        Ok(())
    }

    fn on_mouse(&mut self, mouse: MouseEvent) -> std::io::Result<Input> {
        let areas = self.areas()?;
        let at = Position::new(mouse.column, mouse.row);
        let over = |area: Option<Rect>| area.is_some_and(|area| area.contains(at));
        let down = matches!(mouse.kind, MouseEventKind::Down(_));
        let (above, _, below) = match areas.right {
            Some(right) => stack(right, self.beside.is_some(), self.below),
            None => (None, None, None),
        };
        if down {
            self.grabbed = None;
            self.picked = None;
            if areas.bar.contains(at) {
                return self.click(mouse.column);
            }
            self.asked = None;
        }
        let side = match self.grabbed {
            Some(side) => side,
            None if over(areas.docs) => Side::Docs,
            None if over(above) => Side::Right,
            None if over(below) => Side::Below,
            None => return Ok(Input::None),
        };
        match mouse.kind {
            MouseEventKind::Down(_) => self.grabbed = Some(side),
            MouseEventKind::Up(_) => self.grabbed = None,
            _ => {}
        }
        if side != Side::Docs {
            if down {
                self.reading = false;
                self.below = side == Side::Below;
            }
            if side == Side::Right {
                return Ok(above.map_or(Input::None, |area| Input::Mouse(mouse, area)));
            }
            if let (Some(area), Some(beside)) = (below, &mut self.beside)
                && !beside.dead
            {
                feed(&mut beside.agent, Input::Mouse(mouse, area));
            }
            return Ok(Input::None);
        }
        let Some(area) = areas.docs.map(docs_inner) else {
            return Ok(Input::None);
        };
        let at = inside(&mouse, area);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => self.docs.mouse_down(at),
            MouseEventKind::Drag(MouseButton::Left) => self.docs.mouse_drag(at),
            MouseEventKind::Up(MouseButton::Left) => {
                let effect = self.docs.mouse_up();
                self.perform(effect)?;
            }
            _ => self.docs.scroll(wheel(&mouse)),
        }
        Ok(Input::None)
    }

    /// 上端を押した。終わらせるものは、押し間違いに備えて2回目で実行する。
    fn click(&mut self, x: u16) -> std::io::Result<Input> {
        let mut left = 0;
        let hit = self.bar().into_iter().find_map(|(span, button)| {
            left += span.width() as u16;
            (x < left).then_some(button)
        });
        let asked = self.asked.take();
        match hit.flatten() {
            Some(button) => self.activate(button, asked),
            None => Ok(Input::None),
        }
    }

    /// ボタンを押す。`asked` は、直前に一度押したもの。
    fn activate(&mut self, button: Button, asked: Option<Button>) -> std::io::Result<Input> {
        match button {
            Button::Exit | Button::Stop | Button::Close if asked != Some(button) => {
                self.asked = Some(button);
            }
            Button::Exit => return Ok(Input::End(Ended::Quit)),
            Button::Stop => return Ok(Input::End(Ended::Stopped(None))),
            Button::Close => self.close_beside(),
            Button::Run(name) => return self.start(name),
            _ => self.press(button),
        }
        Ok(Input::None)
    }

    /// 文書の側に開く。もう開いていれば閉じる。
    fn press(&mut self, button: Button) {
        let over = match button {
            Button::Timeline if self.docs.has_timeline() => Over::Timeline,
            Button::Answer(name) => match self.answers.get(name) {
                Some(text) => Over::Answer(name.to_string(), text.clone()),
                None => return,
            },
            _ => return,
        };
        if self.docs.over() == Some(&over) {
            self.docs.close();
            return;
        }
        self.docs.open(over);
        self.show_docs = Some(true);
    }

    /// 上端に並べるもの。いつも同じ順に並べ、動いているものだけ目立たせる。
    fn bar(&self) -> Vec<(Span<'static>, Option<Button>)> {
        let gap = |n: usize| (Span::raw(" ".repeat(n)), None);
        let color = if self.prefix { ACCENT } else { TEXT };
        let item = |label: String, style: Style, button: Option<Button>| {
            let (label, style) = match button.is_some() && button == self.asked {
                true => ("really?".to_string(), theme::bold(WARN)),
                false if button.is_some() && button == self.picked => (label, theme::bold(ACCENT)),
                false => (label, style),
            };
            (Span::styled(label, style), button)
        };
        let mut out = vec![
            gap(1),
            item("exit".into(), theme::fg(SUB), Some(Button::Exit)),
            gap(2),
            item(self.project.clone(), theme::bold(color), None),
            gap(3),
        ];
        let talk = self.talk.as_deref();
        let live = |name: &str| item(action::label(name), theme::bold(TEXT), Some(Button::Stop));
        let beside = |name: &str| self.beside.is_some() && name == action::REVIEW;
        // ふだん並べないもの(apply など)は、左に足す
        if let Some(name) = talk.filter(|n| *n != action::DISCUSS && !self.jobs.contains(n)) {
            out.extend([live(name), gap(2)]);
        }
        out.push(match talk == Some(action::DISCUSS) {
            true => live(action::DISCUSS),
            false => item(action::DISCUSS.into(), theme::fg(DIM), None),
        });
        for name in &self.jobs {
            out.push(gap(2));
            out.push(match (talk == Some(*name), self.runnable(name)) {
                (true, _) => live(name),
                _ if beside(name) => {
                    item(action::label(name), theme::bold(TEXT), Some(Button::Close))
                }
                (_, Some(_)) => item(action::label(name), theme::fg(SUB), Some(Button::Run(name))),
                _ => item(action::label(name), theme::fg(DIM), None),
            });
            if self.answers.contains_key(*name) {
                out.push(item(
                    " ✓".into(),
                    theme::fg(DONE),
                    Some(Button::Answer(name)),
                ));
            }
        }
        if self.docs.has_timeline() {
            out.push(gap(3));
            out.push(item(
                "timeline".into(),
                theme::fg(SUB),
                Some(Button::Timeline),
            ));
        }
        out
    }

    fn draw<P: Prompt>(&mut self, prompt: Option<&P>) -> std::io::Result<()> {
        self.term.autoresize()?;
        let areas = self.areas()?;
        let (above, below) = self.sizes()?;
        if let Some(agent) = &mut self.agent {
            agent.resize(above.0, above.1);
        }
        if let Some(beside) = self.beside.as_mut().filter(|b| !b.dead) {
            beside.agent.resize(below.0, below.1);
        }
        if let Some(area) = areas.docs {
            self.docs.resize(docs_inner(area));
        }
        let bar: Line = self.bar().into_iter().map(|(span, _)| span).collect();
        let screen = self.agent.as_ref().map(|a| a.parser.screen());
        let side = self.beside.as_ref().map(|b| b.agent.parser.screen());
        let (right, line, lower) = match areas.right {
            Some(right) => stack(right, side.is_some(), self.below),
            None => (None, None, None),
        };
        let (shown, right) = (right.is_some(), right.unwrap_or_default());
        let on_side = self.below && side.is_some();
        let asking = right.inner(Margin::new(2.min(right.width / 2), 1.min(right.height / 2)));
        let barred = self.picked.is_some();
        let (caret, visible) = match (screen, prompt) {
            _ if barred || self.reading || areas.right.is_none() => (None, false),
            _ if on_side => match (side, lower) {
                (Some(side), Some(area)) => (screen::caret(side, area), !side.hide_cursor()),
                _ => (None, false),
            },
            (Some(screen), _) => (screen::caret(screen, right), !screen.hide_cursor()),
            (None, Some(prompt)) => {
                let at = prompt.cursor(asking.width);
                let at = at.map(|(x, y)| Position::new(asking.x + x, asking.y + y));
                (at.filter(|at| asking.contains(*at)), true)
            }
            _ => (None, false),
        };
        let reading = self.reads()? && !barred;
        let docs = &self.docs;

        queue!(stderr(), terminal::BeginSynchronizedUpdate)?;
        self.term.draw(|f| {
            f.render_widget(Paragraph::new(bar), areas.bar);
            if let Some(area) = areas.docs {
                docs.render(docs_inner(area), f.buffer_mut(), reading);
                if areas.right.is_some() {
                    let color = if reading { ACCENT } else { DIM };
                    let line = Block::new().borders(Borders::RIGHT);
                    f.render_widget(line.border_style(theme::fg(color)), area);
                }
            }
            if let (Some(side), Some(area)) = (side, lower) {
                screen::render(side, area, f.buffer_mut());
            }
            if let Some(area) = line {
                let color = if on_side && !reading && !barred {
                    ACCENT
                } else {
                    DIM
                };
                let line = "─".repeat(area.width as usize);
                f.render_widget(Paragraph::new(Span::styled(line, theme::fg(color))), area);
            }
            if shown {
                if let Some(screen) = screen {
                    screen::render(screen, right, f.buffer_mut());
                } else if let Some(prompt) = prompt {
                    let height = asking.height.min(prompt.height() as u16);
                    let area = Rect { height, ..asking };
                    let lines = prompt.lines(area.width, area.height);
                    f.render_widget(Paragraph::new(lines), area);
                }
            }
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
        self.picked = None;
        self.leave_docs()?;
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

/// 文字を置く範囲。左右に余白を取り、右端に境の線を引く。
fn docs_inner(area: Rect) -> Rect {
    Rect {
        x: area.x + 1.min(area.width),
        width: area.width.saturating_sub(3),
        ..area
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
        Effect::Insert(_) => {}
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
    fn panes_are_side_by_side_only_when_wide() {
        let wide = split(Rect::new(0, 0, 160, 40), true);
        assert_eq!(wide.docs, Some(Rect::new(0, 1, 80, 39)));
        assert_eq!(wide.right, Some(Rect::new(80, 1, 80, 39)));
        let narrow = split(Rect::new(0, 0, 100, 40), true);
        assert_eq!((narrow.docs.is_some(), narrow.right), (true, None));
        assert_eq!(split(Rect::new(0, 0, 160, 40), false).docs, None);
        // 高さがなくても止まらない
        split(Rect::new(0, 0, 0, 0), true);
    }

    #[test]
    fn the_right_side_is_stacked_only_when_tall() {
        let tall = Rect::new(80, 1, 80, 39);
        assert_eq!(stack(tall, false, false), (Some(tall), None, None));
        let (above, line, below) = stack(tall, true, false);
        assert_eq!(above, Some(Rect::new(80, 1, 80, 19)));
        assert_eq!(line, Some(Rect::new(80, 20, 80, 1)));
        assert_eq!(below, Some(Rect::new(80, 21, 80, 19)));
        let low = Rect::new(0, 1, 80, 20);
        assert_eq!(stack(low, true, false), (Some(low), None, None));
        assert_eq!(stack(low, true, true), (None, None, Some(low)));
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
