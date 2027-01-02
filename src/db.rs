use crate::project;
use rusqlite::{Connection, OptionalExtension, Params, Row, params};

/// 続きから話せる会話。プロジェクトと action ごとに1つだけ覚える。
#[derive(Debug, PartialEq)]
pub struct Session {
    pub agent: String,
    pub id: String,
}

pub struct Db {
    conn: Connection,
}

fn msg(e: rusqlite::Error) -> String {
    e.to_string()
}

impl Db {
    pub fn open() -> Result<Db, String> {
        let path = project::ensure_base_dir()?.join("memm.db");
        let conn = Connection::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Db::init(conn)
    }

    fn init(conn: Connection) -> Result<Db, String> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS config (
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
        let sql = "SELECT agent, id FROM sessions WHERE project = ?1 AND action = ?2";
        self.conn
            .query_row(sql, params![project, action], |r| {
                Ok(Session {
                    agent: r.get(0)?,
                    id: r.get(1)?,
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

    /// 会話を忘れる。次は新しく始まる。
    pub fn forget_session(&self, project: &str, action: &str) -> Result<(), String> {
        self.execute(
            "DELETE FROM sessions WHERE project = ?1 AND action = ?2",
            params![project, action],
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Db {
        Db::init(Connection::open_in_memory().unwrap()).unwrap()
    }

    #[test]
    fn one_session_is_kept_per_action() {
        let db = db();
        db.set_session("a", "discuss", "claude", "1").unwrap();
        db.set_session("a", "apply", "claude", "2").unwrap();
        let get = |action| db.session("a", action).unwrap().map(|s| s.id);
        assert_eq!(get("discuss"), Some("1".into()));
        assert_eq!(get("apply"), Some("2".into()));
        db.set_session("a", "discuss", "claude", "3").unwrap();
        assert_eq!(get("discuss"), Some("3".into()));
        assert_eq!(db.session("b", "discuss").unwrap(), None);
        db.forget_session("a", "apply").unwrap();
        assert_eq!((get("discuss"), get("apply")), (Some("3".into()), None));
        db.forget_project("a").unwrap();
        assert_eq!(get("discuss"), None);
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
