use std::collections::BTreeMap;
use std::path::PathBuf;

/// 設定値。DB に値がなければ組み込みの既定値を使う。
/// キー: `editor`, `agent`, `agents.<name>.new`, `agents.<name>.resume`
pub struct Config {
    /// key -> (value, 既定値かどうか)
    map: BTreeMap<String, (String, bool)>,
}

const BUILTIN_AGENTS: [(&str, &str, &str); 3] = [
    ("claude", "claude", "claude -c"),
    ("kiro", "kiro-cli chat", "kiro-cli chat --resume"),
    ("codex", "codex", "codex resume --last"),
];

/// `~/.config/memm`。macOS でも XDG 形式に揃える。
pub fn config_dir() -> PathBuf {
    dirs::home_dir()
        .expect("Cannot determine home directory")
        .join(".config")
        .join("memm")
}

fn valid_agent_name(n: &str) -> bool {
    !n.is_empty()
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// 設定できるキーか。
pub fn validate_key(key: &str) -> Result<(), String> {
    let ok = match key {
        "editor" | "agent" | "lookup.roots" | "web.port" => true,
        _ => key
            .strip_prefix("agents.")
            .and_then(|r| r.rsplit_once('.'))
            .is_some_and(|(name, field)| {
                valid_agent_name(name) && (field == "new" || field == "resume")
            }),
    };
    if ok {
        Ok(())
    } else {
        Err(format!(
            "Unknown key '{key}'. Keys: editor, agent, agents.<name>.new, agents.<name>.resume, lookup.roots, web.port"
        ))
    }
}

impl Config {
    /// 既定値に、DB の値(overrides)を重ねる。
    pub fn from_overrides(overrides: &[(String, String)]) -> Config {
        let mut map = BTreeMap::new();
        let mut put = |k: String, v: &str| {
            map.insert(k, (v.to_string(), true));
        };
        put("editor".into(), "web");
        put("agent".into(), "claude");
        put("lookup.roots".into(), "");
        put("web.port".into(), "3000");
        for (name, new, resume) in BUILTIN_AGENTS {
            put(format!("agents.{name}.new"), new);
            put(format!("agents.{name}.resume"), resume);
        }
        for (k, v) in overrides {
            if validate_key(k).is_ok() {
                map.insert(k.clone(), (v.clone(), false));
            }
        }
        Config { map }
    }

    pub fn load() -> Result<Config, String> {
        let legacy = config_dir().join("config.toml");
        if legacy.exists() {
            crate::ui::warn(&format!(
                "{} is no longer used. Use `memm config set` instead",
                legacy.display()
            ));
        }
        let db = crate::db::Db::open()?;
        Ok(Config::from_overrides(&db.list_config()?))
    }

    /// (値, 既定値かどうか)
    pub fn get(&self, key: &str) -> Option<(&str, bool)> {
        self.map.get(key).map(|(v, d)| (v.as_str(), *d))
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &str, bool)> {
        self.map.iter().map(|(k, (v, d))| (k.as_str(), v.as_str(), *d))
    }

    pub fn editor(&self) -> &str {
        self.get("editor").map(|(v, _)| v).unwrap_or("web")
    }

    /// ビューアーのポート。数字でなければ 3000。
    pub fn web_port(&self) -> u16 {
        self.get("web.port")
            .and_then(|(v, _)| v.parse().ok())
            .filter(|p| *p > 0)
            .unwrap_or(3000)
    }

    /// lookupDirs の候補を探す場所。`lookup.roots` をカンマで区切ったもの。
    pub fn lookup_roots(&self) -> Vec<String> {
        self.get("lookup.roots")
            .map(|(v, _)| {
                v.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn agent_name(&self) -> &str {
        self.get("agent").map(|(v, _)| v).unwrap_or("claude")
    }

    /// 現在のエージェントの起動コマンド。`field` は "new" か "resume"。
    /// 使う方だけを要求する(new で起動するのに resume の設定は要らない)。
    pub fn agent_cmd(&self, field: &str) -> Result<String, String> {
        let name = self.agent_name();
        self.get(&format!("agents.{name}.{field}"))
            .map(|(v, _)| v.to_string())
            .ok_or_else(|| {
                format!("agents.{name}.{field} is not set. Run: memm config set agents.{name}.{field} \"<command>\"")
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ov(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn defaults() {
        let c = Config::from_overrides(&[]);
        assert_eq!(c.editor(), "web");
        assert_eq!(c.web_port(), 3000);
        assert_eq!(c.agent_name(), "claude");
        assert_eq!(c.agent_cmd("new").unwrap(), "claude");
        assert_eq!(c.agent_cmd("resume").unwrap(), "claude -c");
        assert_eq!(c.get("editor"), Some(("web", true)));
        assert_eq!(Config::from_overrides(&ov(&[("web.port", "8080")])).web_port(), 8080);
        assert_eq!(Config::from_overrides(&ov(&[("web.port", "abc")])).web_port(), 3000);
    }

    #[test]
    fn overrides_win_and_are_marked() {
        let c = Config::from_overrides(&ov(&[
            ("agent", "kiro"),
            ("agents.kiro.new", "kiro-cli chat --trust-all-tools"),
        ]));
        assert_eq!(c.get("agent"), Some(("kiro", false)));
        assert_eq!(c.agent_cmd("new").unwrap(), "kiro-cli chat --trust-all-tools");
        assert_eq!(c.agent_cmd("resume").unwrap(), "kiro-cli chat --resume"); // 既定値のまま
    }

    #[test]
    fn custom_agent_requires_only_the_command_in_use() {
        let c = Config::from_overrides(&ov(&[("agent", "foo"), ("agents.foo.new", "foo")]));
        assert_eq!(c.agent_cmd("new").unwrap(), "foo"); // new だけで起動できる
        assert!(c.agent_cmd("resume").unwrap_err().contains("agents.foo.resume"));
    }

    #[test]
    fn lookup_roots_split_by_comma() {
        assert!(Config::from_overrides(&[]).lookup_roots().is_empty());
        let c = Config::from_overrides(&ov(&[("lookup.roots", " ~/repos , ~/work ,, ")]));
        assert_eq!(c.lookup_roots(), vec!["~/repos", "~/work"]);
    }

    #[test]
    fn key_validation() {
        for ok in ["editor", "agent", "agents.kiro.new", "agents.my-agent.resume", "lookup.roots"] {
            assert!(validate_key(ok).is_ok(), "{ok}");
        }
        for bad in ["", "foo", "agents", "agents.new", "agents..new", "agents.a.b.new", "agents.kiro.run"] {
            assert!(validate_key(bad).is_err(), "{bad}");
        }
    }
}
