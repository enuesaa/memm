use crate::project;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::PathBuf;

/// 続きから話せる会話。プロジェクトと action ごとに1つだけ覚える。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub agent: String,
    pub id: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Project {
    /// 最後の会話の action
    last: Option<String>,
    /// action -> 会話
    sessions: BTreeMap<String, Session>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    config: BTreeMap<String, String>,
    projects: BTreeMap<String, Project>,
}

/// 設定と会話の番号。1つの YAML ファイルに入れる。
pub struct Db {
    dir: PathBuf,
}

impl Db {
    pub fn open() -> Result<Db, String> {
        let dir = project::ensure_base_dir()?;
        Ok(Db { dir })
    }

    fn path(&self) -> PathBuf {
        self.dir.join("memm.yaml")
    }

    /// 読めないファイルは、空とみなさずにエラーにする。上書きして設定を失わないため。
    fn load(&self) -> Result<Data, String> {
        let path = self.path();
        let failed = |e: String| format!("{}: {e}", path.display());
        match fs::read_to_string(&path) {
            Ok(text) if text.trim().is_empty() => Ok(Data::default()),
            Ok(text) => serde_yaml::from_str(&text).map_err(|e| failed(e.to_string())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Data::default()),
            Err(e) => Err(failed(e.to_string())),
        }
    }

    /// 書き換える。同時に動いている memm の変更を消さないように、読むところから順番を待つ。
    fn update<T>(&self, change: impl FnOnce(&mut Data) -> T) -> Result<T, String> {
        let failed = |e: std::io::Error| format!("{}: {e}", self.path().display());
        let dir = File::open(&self.dir).map_err(failed)?;
        dir.lock().map_err(failed)?;
        let mut data = self.load()?;
        let result = change(&mut data);
        let text = serde_yaml::to_string(&data).map_err(|e| e.to_string())?;
        // 途中で止まっても壊れないように、書き終えてから置き換える
        let new = self.dir.join(".memm.yaml.new");
        fs::write(&new, text).map_err(failed)?;
        fs::rename(&new, self.path()).map_err(failed)?;
        Ok(result)
    }

    /// プロジェクトの最後の会話の action。
    pub fn last_talk(&self, project: &str) -> Result<Option<String>, String> {
        Ok(self.load()?.projects.remove(project).and_then(|p| p.last))
    }

    pub fn set_last_talk(&self, project: &str, action: &str) -> Result<(), String> {
        self.update(|data| {
            data.projects.entry(project.into()).or_default().last = Some(action.into());
        })
    }

    pub fn session(&self, project: &str, action: &str) -> Result<Option<Session>, String> {
        let project = self.load()?.projects.remove(project);
        Ok(project.and_then(|mut p| p.sessions.remove(action)))
    }

    /// 会話を覚える。前の会話は忘れる。
    pub fn set_session(
        &self,
        project: &str,
        action: &str,
        agent: &str,
        id: &str,
    ) -> Result<(), String> {
        let session = Session {
            agent: agent.into(),
            id: id.into(),
        };
        self.update(|data| {
            let project = data.projects.entry(project.into()).or_default();
            project.sessions.insert(action.into(), session);
        })
    }

    /// 会話を忘れる。次は新しく始まる。
    pub fn forget_session(&self, project: &str, action: &str) -> Result<(), String> {
        self.update(|data| {
            if let Some(project) = data.projects.get_mut(project) {
                project.sessions.remove(action);
            }
        })
    }

    /// 削除したプロジェクトの記録を消す。同じ名前で作り直したときに残さない。
    pub fn forget_project(&self, project: &str) -> Result<(), String> {
        self.update(|data| {
            data.projects.remove(project);
        })
    }

    pub fn list_config(&self) -> Result<Vec<(String, String)>, String> {
        Ok(self.load()?.config.into_iter().collect())
    }

    pub fn set_config(&self, key: &str, value: &str) -> Result<(), String> {
        self.update(|data| {
            data.config.insert(key.into(), value.into());
        })
    }

    pub fn unset_config(&self, key: &str) -> Result<bool, String> {
        self.update(|data| data.config.remove(key).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// テストが終わると消える置き場。
    struct Temp(Db);

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.dir);
        }
    }

    fn temp(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("memm-db-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Temp(Db { dir })
    }

    #[test]
    fn one_session_is_kept_per_action() {
        let temp = temp("sessions");
        let db = &temp.0;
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
        let temp = temp("last");
        let db = &temp.0;
        db.set_last_talk("a", "discuss").unwrap();
        db.set_last_talk("a", "apply").unwrap();
        assert_eq!(db.last_talk("a").unwrap().as_deref(), Some("apply"));
        assert_eq!(db.last_talk("b").unwrap(), None);
        db.forget_project("a").unwrap();
        assert_eq!(db.last_talk("a").unwrap(), None);
    }

    #[test]
    fn config_is_kept_and_a_broken_file_is_not_overwritten() {
        let temp = temp("config");
        let db = &temp.0;
        assert!(db.list_config().unwrap().is_empty());
        db.set_config("agent", "kiro").unwrap();
        db.set_last_talk("a", "discuss").unwrap();
        let kept = vec![("agent".to_string(), "kiro".to_string())];
        assert_eq!(db.list_config().unwrap(), kept);
        assert!(db.unset_config("agent").unwrap());
        assert!(!db.unset_config("agent").unwrap());
        fs::write(db.path(), "config: [").unwrap();
        assert!(db.set_config("agent", "kiro").is_err());
        assert_eq!(fs::read_to_string(db.path()).unwrap(), "config: [");
    }

    #[test]
    fn changes_made_at_the_same_time_are_all_kept() {
        let temp = temp("lock");
        let db = &temp.0;
        std::thread::scope(|s| {
            for i in 0..20 {
                s.spawn(move || db.set_config(&format!("k{i}"), "v").unwrap());
            }
        });
        assert_eq!(db.list_config().unwrap().len(), 20);
    }
}
