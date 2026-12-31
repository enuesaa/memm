//! 擬似端末の中で動くエージェント。

use super::screen::Host;
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel, sync_channel};
use std::time::{Duration, Instant};

const SCROLLBACK: usize = 5000;

pub struct Agent {
    pub child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    pub parser: vt100::Parser<Host>,
    output: Receiver<Vec<u8>>,
    /// 書き込みは別スレッドで行う。エージェントが読まなくても、画面を止めない
    input: Sender<Vec<u8>>,
    /// Ctrl-Z で止まったエージェントを動かし直す時刻
    pub wake: Option<Instant>,
}

impl Agent {
    pub fn spawn(cmd: &Command, (rows, cols): (u16, u16)) -> Result<Agent, String> {
        let text = |e: &dyn std::fmt::Display| e.to_string();
        let pair = native_pty_system()
            .openpty(pty_size(rows, cols))
            .map_err(|e| text(&e))?;
        let mut builder = CommandBuilder::new(cmd.get_program());
        builder.args(cmd.get_args());
        if let Some(dir) = cmd.get_current_dir() {
            builder.cwd(dir);
        }
        // 外側の端末ではなく、memm が解釈できるものを伝える
        builder.env("TERM", "xterm-256color");
        for (key, value) in cmd.get_envs() {
            match value {
                Some(value) => builder.env(key, value),
                None => builder.env_remove(key),
            }
        }
        let child = pair.slave.spawn_command(builder).map_err(|e| text(&e))?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| text(&e))?;
        let mut writer = pair.master.take_writer().map_err(|e| text(&e))?;
        // 溜められる量を限り、描くより速い出力では、エージェントを待たせる
        let (tx, output) = sync_channel(64);
        std::thread::spawn(move || {
            let mut buf = [0; 8192];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let (input, rx) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for bytes in rx {
                if writer
                    .write_all(&bytes)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        Ok(Agent {
            child,
            master: pair.master,
            parser: vt100::Parser::new_with_callbacks(rows, cols, SCROLLBACK, Host::default()),
            output,
            input,
            wake: None,
        })
    }

    pub fn send(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            let _ = self.input.send(bytes);
        }
    }

    /// 溜まった出力を読む。(読んだか, 出力が終わったか)
    pub fn read(&mut self) -> (bool, bool) {
        let mut seen = false;
        // 出力が続いても、入力と描画に戻る
        for _ in 0..32 {
            match self.output.try_recv() {
                Ok(bytes) => {
                    self.parser.process(&bytes);
                    seen = true;
                }
                Err(e) => return (seen, matches!(e, TryRecvError::Disconnected)),
            }
            let reply = std::mem::take(&mut self.parser.callbacks_mut().reply);
            self.send(reply);
        }
        (seen, false)
    }

    /// 出力を読み、外側の端末に任せるもの(通知やコピーなど)を渡す。(読んだか, 出力が終わったか)
    pub fn pump(&mut self) -> std::io::Result<(bool, bool)> {
        let read = self.read();
        if self.wake.is_some_and(|at| at <= Instant::now()) {
            self.wake = None;
            self.signal(Signal::SIGCONT);
        }
        let bytes = std::mem::take(&mut self.parser.callbacks_mut().forward);
        if !bytes.is_empty() {
            std::io::stderr().write_all(&bytes)?;
            std::io::stderr().flush()?;
        }
        Ok(read)
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        if self.parser.screen().size() != (rows, cols) {
            let _ = self.master.resize(pty_size(rows, cols));
            self.parser.screen_mut().set_size(rows, cols);
        }
    }

    fn signal(&self, signal: Signal) {
        if let Some(pid) = self.child.process_id() {
            let _ = kill(Pid::from_raw(pid as i32), signal);
        }
    }

    /// 終了を頼み、応じなければ強制的に終わらせる。
    pub fn terminate(&mut self) -> std::io::Result<()> {
        self.signal(Signal::SIGTERM);
        let asked = Instant::now();
        while asked.elapsed() < Duration::from_secs(5) {
            // 読み続けないと、終わり際の出力で止まる
            self.read();
            if self.child.try_wait()?.is_some() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.signal(Signal::SIGKILL);
        self.child.wait().map(|_| ())
    }
}

/// 途中で抜けても、エージェントを残さない。
impl Drop for Agent {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            self.signal(Signal::SIGKILL);
            let _ = self.child.wait();
        }
    }
}

fn pty_size(rows: u16, cols: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Agent {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]).env("MEMM_TEST", "値");
        Agent::spawn(&cmd, (5, 40)).unwrap()
    }

    fn wait(agent: &mut Agent, text: &str) {
        let limit = Instant::now() + Duration::from_secs(10);
        while !agent.parser.screen().contents().contains(text) {
            assert!(Instant::now() < limit, "{text:?} が出ない");
            agent.read();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_agent_gets_a_terminal_and_input() {
        let mut agent = sh("test -t 0 && read a && echo \"[$a $MEMM_TEST $TERM]\"; sleep 30");
        agent.send("日本\r".as_bytes().to_vec());
        wait(&mut agent, "[日本 値 xterm-256color]");
    }

    #[test]
    fn the_agent_sees_a_new_size() {
        let mut agent = sh("trap 'stty size' WINCH; echo ok; while :; do sleep 0.05; done");
        wait(&mut agent, "ok");
        agent.resize(7, 33);
        wait(&mut agent, "7 33");
    }

    #[test]
    fn queries_are_answered() {
        let mut agent = sh(
            "stty raw -echo; printf '\\033[c'; dd bs=1 count=8 2>/dev/null | od -An -c; sleep 30",
        );
        wait(&mut agent, "033   [   ?   6   2");
    }

    #[test]
    fn terminate_ends_the_agent() {
        let mut agent = sh("echo ok; exec sleep 30");
        wait(&mut agent, "ok");
        let asked = Instant::now();
        agent.terminate().unwrap();
        assert!(asked.elapsed() < Duration::from_secs(4));
    }
}
