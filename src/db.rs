use crate::{action, project};
use rusqlite::{Connection, OptionalExtension, Params, Row, params};

pub struct Action {
    pub name: String,
    pub description: String,
    pub prompt: String,
}

/// 続きから話せる会話。プロジェクトと action ごとに1つだけ覚える。
#[derive(Debug, PartialEq)]
pub struct Session {
    pub agent: String,
    pub id: String,
    /// 会話の外でファイルが変わったので、続けるときに読み直させる
    pub stale: bool,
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
        let path = project::ensure_base_dir()?.join("memm.db");
        let conn = Connection::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Db::init(conn)
    }

    fn init(conn: Connection) -> Result<Db, String> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS actions (
                name        TEXT PRIMARY KEY,
                description TEXT NOT NULL DEFAULT '',
                prompt      TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS config (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS last_talks (
                project TEXT PRIMARY KEY,
                action  TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sessions (
                project TEXT NOT NULL,
                action  TEXT NOT NULL,
                agent   TEXT NOT NULL,
                id      TEXT NOT NULL,
                stale   INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (project, action)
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

    /// 組み込みの action を含む。
    pub fn list_actions(&self) -> Result<Vec<Action>, String> {
        let mut actions = self.query("SELECT name, description, prompt FROM actions", to_action)?;
        for (name, _, _) in action::BUILTIN {
            if !actions.iter().any(|a| a.name == name) {
                actions.extend(action::builtin(name));
            }
        }
        // 最初からあるものを使う順に、続けて自分で足したものを名前順に
        let rank = |a: &Action| action::BUILTIN.iter().position(|(n, _, _)| *n == a.name);
        actions.sort_by_key(|a| (rank(a).unwrap_or(usize::MAX), a.name.clone()));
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

    /// プロジェクトの最後の会話の action。
    pub fn last_talk(&self, project: &str) -> Result<Option<String>, String> {
        let sql = "SELECT action FROM last_talks WHERE project = ?1";
        self.conn
            .query_row(sql, params![project], |r| r.get(0))
            .optional()
            .map_err(msg)
    }

    pub fn set_last_talk(&self, project: &str, action: &str) -> Result<(), String> {
        self.execute(
            "INSERT INTO last_talks (project, action) VALUES (?1, ?2)
             ON CONFLICT(project) DO UPDATE SET action = ?2",
            params![project, action],
        )?;
        Ok(())
    }

    pub fn session(&self, project: &str, action: &str) -> Result<Option<Session>, String> {
        let sql = "SELECT agent, id, stale FROM sessions WHERE project = ?1 AND action = ?2";
        self.conn
            .query_row(sql, params![project, action], |r| {
                Ok(Session {
                    agent: r.get(0)?,
                    id: r.get(1)?,
                    stale: r.get(2)?,
                })
            })
            .optional()
            .map_err(msg)
    }

    /// 会話を覚える。前の会話は忘れる。
    pub fn set_session(
        &self,
        project: &str,
        action: &str,
        agent: &str,
        id: &str,
    ) -> Result<(), String> {
        self.execute(
            "INSERT OR REPLACE INTO sessions (project, action, agent, id) VALUES (?1, ?2, ?3, ?4)",
            params![project, action, agent, id],
        )?;
        Ok(())
    }

    pub fn set_stale(&self, project: &str, action: &str, stale: bool) -> Result<(), String> {
        self.execute(
            "UPDATE sessions SET stale = ?3 WHERE project = ?1 AND action = ?2",
            params![project, action, stale],
        )?;
        Ok(())
    }

    /// 削除したプロジェクトの記録を消す。同じ名前で作り直したときに残さない。
    pub fn forget_project(&self, project: &str) -> Result<(), String> {
        for table in ["last_talks", "sessions"] {
            self.execute(
                &format!("DELETE FROM {table} WHERE project = ?1"),
                params![project],
            )?;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Db {
        Db::init(Connection::open_in_memory().unwrap()).unwrap()
    }

    #[test]
    fn built_in_actions_can_be_overridden_and_reset() {
        let db = db();
        db.upsert_action("aaa", "", "x").unwrap();
        db.upsert_action("apply", "自分用", "y").unwrap();
        let names = |db: &Db| -> Vec<String> {
            let actions = db.list_actions().unwrap();
            actions.into_iter().map(|a| a.name).collect()
        };
        assert_eq!(names(&db), ["discuss", "apply", "aaa"]);
        assert_eq!(db.get_action("apply").unwrap().unwrap().prompt, "y");
        assert!(db.remove_action("apply").unwrap());
        assert_ne!(db.get_action("apply").unwrap().unwrap().prompt, "y");
        assert!(!db.remove_action("apply").unwrap());
        assert!(db.get_action("none").unwrap().is_none());
    }

    #[test]
    fn one_session_is_kept_per_action() {
        let db = db();
        db.set_session("a", "discuss", "claude", "1").unwrap();
        db.set_session("a", "apply", "claude", "2").unwrap();
        db.set_stale("a", "discuss", true).unwrap();
        let get = |action| db.session("a", action).unwrap().map(|s| (s.id, s.stale));
        assert_eq!(get("discuss"), Some(("1".into(), true)));
        assert_eq!(get("apply"), Some(("2".into(), false)));
        db.set_session("a", "discuss", "claude", "3").unwrap();
        assert_eq!(get("discuss"), Some(("3".into(), false)));
        assert_eq!(db.session("b", "discuss").unwrap(), None);
        db.forget_project("a").unwrap();
        assert_eq!((get("discuss"), get("apply")), (None, None));
    }

    #[test]
    fn last_talk_is_kept_per_project() {
        let db = db();
        db.set_last_talk("a", "discuss").unwrap();
        db.set_last_talk("a", "apply").unwrap();
        assert_eq!(db.last_talk("a").unwrap().as_deref(), Some("apply"));
        assert_eq!(db.last_talk("b").unwrap(), None);
        db.forget_project("a").unwrap();
        assert_eq!(db.last_talk("a").unwrap(), None);
    }
}
