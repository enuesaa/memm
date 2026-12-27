use crate::action;
use rusqlite::{Connection, OptionalExtension, Params, Row, params};

pub struct Action {
    pub name: String,
    pub description: String,
    pub prompt: String,
}

pub struct Db {
    conn: Connection,
}

fn msg(e: rusqlite::Error) -> String {
    e.to_string()
}

fn to_action(r: &Row) -> rusqlite::Result<Action> {
    Ok(Action {
        name: r.get(0)?,
        description: r.get(1)?,
        prompt: r.get(2)?,
    })
}

impl Db {
    pub fn open() -> Result<Db, String> {
        let dir = crate::config::config_dir();
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = dir.join("memm.db");
        let conn = Connection::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS actions (
                name        TEXT PRIMARY KEY,
                description TEXT NOT NULL DEFAULT '',
                prompt      TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS config (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );",
        )
        .map_err(msg)?;
        Ok(Db { conn })
    }

    /// 書き換えた行数を返す。
    fn execute(&self, sql: &str, args: impl Params) -> Result<usize, String> {
        self.conn.execute(sql, args).map_err(msg)
    }

    fn query<T>(&self, sql: &str, f: fn(&Row) -> rusqlite::Result<T>) -> Result<Vec<T>, String> {
        let mut stmt = self.conn.prepare(sql).map_err(msg)?;
        let rows = stmt.query_map([], f).map_err(msg)?;
        rows.collect::<Result<_, _>>().map_err(msg)
    }

    /// 保存されたものがなければ、組み込みの action を返す。
    pub fn get_action(&self, name: &str) -> Result<Option<Action>, String> {
        let sql = "SELECT name, description, prompt FROM actions WHERE name = ?1";
        let saved = self
            .conn
            .query_row(sql, params![name], to_action)
            .optional()
            .map_err(msg)?;
        Ok(saved.or_else(|| action::builtin(name)))
    }

    /// 組み込みの action を含む。名前順。
    pub fn list_actions(&self) -> Result<Vec<Action>, String> {
        let mut actions = self.query("SELECT name, description, prompt FROM actions", to_action)?;
        for (name, _, _) in action::BUILTIN {
            if !actions.iter().any(|a| a.name == name) {
                actions.extend(action::builtin(name));
            }
        }
        actions.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(actions)
    }

    pub fn upsert_action(&self, name: &str, description: &str, prompt: &str) -> Result<(), String> {
        self.execute(
            "INSERT INTO actions (name, description, prompt) VALUES (?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET description = ?2, prompt = ?3",
            params![name, description, prompt],
        )?;
        Ok(())
    }

    pub fn list_config(&self) -> Result<Vec<(String, String)>, String> {
        self.query("SELECT key, value FROM config ORDER BY key", |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
    }

    pub fn set_config(&self, key: &str, value: &str) -> Result<(), String> {
        self.execute(
            "INSERT INTO config (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = ?2",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn unset_config(&self, key: &str) -> Result<bool, String> {
        Ok(self.execute("DELETE FROM config WHERE key = ?1", params![key])? > 0)
    }

    pub fn remove_action(&self, name: &str) -> Result<bool, String> {
        Ok(self.execute("DELETE FROM actions WHERE name = ?1", params![name])? > 0)
    }
}

pub fn validate_action_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(())
    } else {
        Err("Action name must be alphanumeric with - or _ (no ':')".to_string())
    }
}
