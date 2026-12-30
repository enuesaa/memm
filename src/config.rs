use crate::db::Db;
use crate::{Res, term, ui};
use clap::Subcommand;
use std::collections::BTreeMap;

/// ビューアーの既定のポート。開発サーバーがよく使う番号(3000, 8080 など)と、
/// OS が自動で割り当てる範囲(Linux は 32768 から、macOS は 49152 から)を避けている。
const DEFAULT_WEB_PORT: u16 = 28417;

/// 設定値。DB に値がなければ組み込みの既定値を使う。
pub struct Config {
    /// key -> (value, 既定値かどうか)
    map: BTreeMap<String, (String, bool)>,
}

/// 起動コマンドの中の、会話の番号(UUID)に置き換えるところ。new と resume の両方にあれば、番号で会話を選んで戻れる。
pub const SESSION: &str = "{session}";

const BUILTIN_AGENTS: [(&str, &str, &str); 3] = [
    (
        "claude",
        "claude --session-id {session}",
        "claude --resume {session}",
    ),
    ("kiro", "kiro-cli chat", "kiro-cli chat --resume"),
    ("codex", "codex", "codex resume --last"),
];

fn valid_agent_name(n: &str) -> bool {
    !n.is_empty()
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn validate_key(key: &str) -> Result<(), String> {
    let ok = match key {
        "editor" | "agent" | "lookup.roots" | "web.port" => true,
        _ => key
            .strip_prefix("agents.")
            .and_then(|r| r.rsplit_once('.'))
            .is_some_and(|(name, field)| {
                valid_agent_name(name) && ["new", "resume", "run"].contains(&field)
            }),
    };
    if ok {
        Ok(())
    } else {
        Err(format!(
            "Unknown key '{key}'. Keys: editor, agent, agents.<name>.new, agents.<name>.resume, agents.<name>.run, lookup.roots, web.port"
        ))
    }
}

pub fn validate_value(key: &str, value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err("Value is empty. Use `memm config unset` to reset".to_string());
    }
    if key == "web.port" && parse_port(value).is_none() {
        return Err("web.port must be a number between 1 and 65535".to_string());
    }
    Ok(())
}

fn parse_port(value: &str) -> Option<u16> {
    value.parse().ok().filter(|p| *p > 0)
}

impl Config {
    pub fn from_overrides(overrides: &[(String, String)]) -> Config {
        let mut map = BTreeMap::new();
        let mut put = |k: String, v: &str| {
            map.insert(k, (v.to_string(), true));
        };
        put("editor".into(), "web");
        put("agent".into(), "claude");
        put("lookup.roots".into(), "");
        put("web.port".into(), &DEFAULT_WEB_PORT.to_string());
        for (name, new, resume) in BUILTIN_AGENTS {
            put(format!("agents.{name}.new"), new);
            put(format!("agents.{name}.resume"), resume);
        }
        // やり取りをせずに終わる起動。lookup のディレクトリは、読むことだけを許可する。
        // 値をいくつも取るオプションなので、依頼文の直前には置かない。
        // ほかのエージェントは確かめていないので、既定値を持たない
        put(
            "agents.claude.run".into(),
            "claude --allowedTools Read,Grep,Glob --permission-mode acceptEdits -p",
        );
        for (k, v) in overrides {
            if validate_key(k).is_ok() {
                map.insert(k.clone(), (v.clone(), false));
            }
        }
        Config { map }
    }

    pub fn load() -> Result<Config, String> {
        Ok(Config::from_overrides(&Db::open()?.list_config()?))
    }

    /// (値, 既定値かどうか)
    pub fn get(&self, key: &str) -> Option<(&str, bool)> {
        self.map.get(key).map(|(v, d)| (v.as_str(), *d))
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &str, bool)> {
        self.map
            .iter()
            .map(|(k, (v, d))| (k.as_str(), v.as_str(), *d))
    }

    /// 既定値のあるキーの値。
    fn value(&self, key: &str) -> &str {
        self.get(key).map_or("", |(v, _)| v)
    }

    pub fn editor(&self) -> &str {
        self.value("editor")
    }

    pub fn web_port(&self) -> u16 {
        parse_port(self.value("web.port")).unwrap_or(DEFAULT_WEB_PORT)
    }

    pub fn lookup_roots(&self) -> Vec<String> {
        let roots = self.value("lookup.roots").split(',').map(str::trim);
        roots.filter(|s| !s.is_empty()).map(String::from).collect()
    }

    pub fn agent_name(&self) -> &str {
        self.value("agent")
    }

    /// 新規起動のコマンドがあるエージェントの名前。
    fn agent_names(&self) -> Vec<String> {
        let names = self
            .map
            .keys()
            .filter_map(|k| k.strip_prefix("agents.")?.strip_suffix(".new"));
        names.map(String::from).collect()
    }

    /// 起動コマンド。`field` は "new" か "resume" か "run"。使う方だけを要求する。
    pub fn agent_cmd(&self, field: &str) -> Result<String, String> {
        let name = self.agent_name();
        self.get(&format!("agents.{name}.{field}"))
            .map(|(v, _)| v.to_string())
            .ok_or_else(|| {
                format!("agents.{name}.{field} is not set. Run: memm config set agents.{name}.{field} \"<command>\"")
            })
    }
}

#[derive(Subcommand)]
pub enum ConfigCmd {
    /// List all settings
    Ls,
    /// Show a setting
    Get { key: String },
    /// Change a setting
    Set { key: String, value: String },
    /// Reset a setting to its default
    Unset { key: String },
}

fn set(key: &str, value: &str) -> Result<(), String> {
    validate_value(key, value)?;
    Db::open()?.set_config(key, value)?;
    if key == "agent" {
        let cfg = Config::load()?;
        for field in ["new", "resume"] {
            if let Err(e) = cfg.agent_cmd(field) {
                ui::warn(&e);
            }
        }
    }
    Ok(())
}

/// 設定画面。一覧から選んで直すことを、Esc まで繰り返す。
fn edit() -> Res {
    term::require_terminal()?;
    let mut cursor = 0;
    loop {
        let cfg = Config::load()?;
        let Some(i) = ui::select_setting(&cfg, cursor) else {
            return Ok(0);
        };
        cursor = i;
        let Some((key, current, _)) = cfg.entries().nth(i) else {
            return Ok(0);
        };
        let answer = match key {
            "agent" => ui::select_agent(&cfg.agent_names(), current),
            _ => ui::ask_setting(key, current),
        };
        match answer.as_deref() {
            None => {}
            Some(v) if v == current => {}
            Some("") => {
                Db::open()?.unset_config(key)?;
            }
            Some(v) => set(key, v)?,
        }
    }
}

/// サブコマンドがなければ設定画面を開く。
pub fn manage(cmd: Option<ConfigCmd>) -> Res {
    let Some(cmd) = cmd else {
        return edit();
    };
    match cmd {
        ConfigCmd::Ls => {
            let cfg = Config::load()?;
            for (k, v, is_default) in cfg.entries() {
                let tag = if is_default { "  (default)" } else { "" };
                println!("{k} = {}{tag}", term::plain(v));
            }
        }
        ConfigCmd::Get { key } => {
            validate_key(&key)?;
            let cfg = Config::load()?;
            match cfg.get(&key) {
                Some((v, _)) => println!("{}", term::plain(v)),
                None => return Err(format!("'{key}' is not set")),
            }
        }
        ConfigCmd::Set { key, value } => {
            validate_key(&key)?;
            let value = value.trim();
            set(&key, value)?;
            println!("{key} = {}", term::plain(value));
        }
        ConfigCmd::Unset { key } => {
            validate_key(&key)?;
            if Db::open()?.unset_config(&key)? {
                println!("Reset '{key}' to default");
            } else {
                println!("'{key}' is already default");
            }
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ov(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn defaults() {
        let c = Config::from_overrides(&[]);
        assert_eq!(c.editor(), "web");
        assert_eq!(c.web_port(), DEFAULT_WEB_PORT);
        assert_eq!(c.agent_name(), "claude");
        assert_eq!(c.agent_cmd("new").unwrap(), "claude --session-id {session}");
        assert_eq!(c.agent_cmd("resume").unwrap(), "claude --resume {session}");
        assert_eq!(c.get("editor"), Some(("web", true)));
        assert_eq!(
            Config::from_overrides(&ov(&[("web.port", "8080")])).web_port(),
            8080
        );
        assert_eq!(
            Config::from_overrides(&ov(&[("web.port", "abc")])).web_port(),
            DEFAULT_WEB_PORT
        );
    }

    #[test]
    fn overrides_win_and_are_marked() {
        let c = Config::from_overrides(&ov(&[
            ("agent", "kiro"),
            ("agents.kiro.new", "kiro-cli chat --trust-all-tools"),
        ]));
        assert_eq!(c.get("agent"), Some(("kiro", false)));
        assert_eq!(
            c.agent_cmd("new").unwrap(),
            "kiro-cli chat --trust-all-tools"
        );
        assert_eq!(c.agent_cmd("resume").unwrap(), "kiro-cli chat --resume");
    }

    #[test]
    fn custom_agent_requires_only_the_command_in_use() {
        let c = Config::from_overrides(&ov(&[("agent", "foo"), ("agents.foo.new", "foo")]));
        assert_eq!(c.agent_cmd("new").unwrap(), "foo");
        assert!(
            c.agent_cmd("resume")
                .unwrap_err()
                .contains("agents.foo.resume")
        );
    }

    #[test]
    fn agent_names_include_custom_ones() {
        let c = Config::from_overrides(&ov(&[("agents.foo.new", "foo")]));
        assert_eq!(c.agent_names(), ["claude", "codex", "foo", "kiro"]);
    }

    #[test]
    fn lookup_roots_split_by_comma() {
        assert!(Config::from_overrides(&[]).lookup_roots().is_empty());
        let c = Config::from_overrides(&ov(&[("lookup.roots", " ~/repos , ~/work ,, ")]));
        assert_eq!(c.lookup_roots(), vec!["~/repos", "~/work"]);
    }

    #[test]
    fn key_validation() {
        for ok in [
            "editor",
            "agent",
            "agents.kiro.new",
            "agents.my-agent.resume",
            "lookup.roots",
        ] {
            assert!(validate_key(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "foo",
            "agents",
            "agents.new",
            "agents..new",
            "agents.a.b.new",
            "agents.kiro.stop",
        ] {
            assert!(validate_key(bad).is_err(), "{bad}");
        }
    }
}
