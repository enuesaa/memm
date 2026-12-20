use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Deserialize, Clone, Debug)]
pub struct Agent {
    pub new: String,
    pub resume: String,
}

#[derive(Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    pub editor: String,
    pub agent: String,
    pub agents: HashMap<String, Agent>,
}

fn builtin_agents() -> HashMap<String, Agent> {
    let agent = |new: &str, resume: &str| Agent {
        new: new.to_string(),
        resume: resume.to_string(),
    };
    HashMap::from([
        ("claude".to_string(), agent("claude", "claude -c")),
        (
            "kiro".to_string(),
            agent("kiro-cli chat", "kiro-cli chat --resume"),
        ),
        ("codex".to_string(), agent("codex", "codex resume --last")),
    ])
}

impl Default for Config {
    fn default() -> Self {
        Config {
            editor: "code".to_string(),
            agent: "claude".to_string(),
            agents: builtin_agents(),
        }
    }
}

/// `~/.config/memm`。macOS でも XDG 形式に揃える。
pub fn config_dir() -> PathBuf {
    dirs::home_dir()
        .expect("Cannot determine home directory")
        .join(".config")
        .join("memm")
}

pub fn load() -> Result<Config, String> {
    let path = config_dir().join("config.toml");
    let mut cfg = Config::default();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(cfg);
    };
    let user: Config =
        toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    cfg.editor = user.editor;
    cfg.agent = user.agent;
    // ユーザー定義がビルトインを上書きする
    cfg.agents.extend(user.agents);
    Ok(cfg)
}

impl Config {
    pub fn current_agent(&self) -> Result<&Agent, String> {
        self.agents
            .get(&self.agent)
            .ok_or_else(|| format!("Unknown agent '{}' in config", self.agent))
    }
}
