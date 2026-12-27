use rusqlite::{Connection, OptionalExtension, params};

pub struct Action {
    pub name: String,
    pub description: String,
    pub prompt: String,
}

pub struct Db {
    conn: Connection,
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
        .map_err(|e| e.to_string())?;
        Ok(Db { conn })
    }

    pub fn get_action(&self, name: &str) -> Result<Option<Action>, String> {
        self.conn
            .query_row(
                "SELECT name, description, prompt FROM actions WHERE name = ?1",
                params![name],
                |r| {
                    Ok(Action {
                        name: r.get(0)?,
                        description: r.get(1)?,
                        prompt: r.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn list_actions(&self) -> Result<Vec<Action>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, description, prompt FROM actions ORDER BY name")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Action {
                    name: r.get(0)?,
                    description: r.get(1)?,
                    prompt: r.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn upsert_action(&self, name: &str, description: &str, prompt: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO actions (name, description, prompt) VALUES (?1, ?2, ?3)
                 ON CONFLICT(name) DO UPDATE SET description = ?2, prompt = ?3",
                params![name, description, prompt],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn list_config(&self) -> Result<Vec<(String, String)>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, value FROM config ORDER BY key")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn set_config(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO config (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = ?2",
                params![key, value],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn unset_config(&self, key: &str) -> Result<bool, String> {
        self.conn
            .execute("DELETE FROM config WHERE key = ?1", params![key])
            .map(|n| n > 0)
            .map_err(|e| e.to_string())
    }

    pub fn remove_action(&self, name: &str) -> Result<bool, String> {
        self.conn
            .execute("DELETE FROM actions WHERE name = ?1", params![name])
            .map(|n| n > 0)
            .map_err(|e| e.to_string())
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
