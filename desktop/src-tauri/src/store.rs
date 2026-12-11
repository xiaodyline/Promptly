use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Mutex};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub model: String,
    pub history_enabled: bool,
    pub shortcut: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoryItem {
    pub id: i64,
    pub original: String,
    pub result: String,
    pub mode: String,
    pub model: String,
    pub created_at: String,
}

// 单个连接由互斥锁串行访问，保证设置和历史写入顺序一致。
pub struct Store(pub Mutex<Connection>);

impl Store {
    /// 打开本地数据库并建立首版表结构；历史默认关闭。
    pub fn open(path: &Path) -> Result<Self, String> {
        let connection = Connection::open(path).map_err(|_| "无法打开本地数据库".to_string())?;
        Self::from_connection(connection)
    }

    fn from_connection(mut connection: Connection) -> Result<Self, String> {
        connection.execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS settings (name TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS history (
                id INTEGER PRIMARY KEY AUTOINCREMENT, original TEXT NOT NULL, result TEXT NOT NULL,
                mode TEXT NOT NULL, model TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );").map_err(|_| "无法初始化本地数据库".to_string())?;
        let schema: String = connection
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='history'",
                [],
                |row| row.get(0),
            )
            .map_err(|_| "无法读取历史表结构".to_string())?;
        if !schema.to_ascii_uppercase().contains("AUTOINCREMENT") {
            // 旧表可能复用已删除的编号；迁移后旧界面无法误更新新记录。
            let tx = connection
                .transaction()
                .map_err(|_| "无法升级历史表".to_string())?;
            tx.execute_batch("CREATE TABLE history_migrated (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, original TEXT NOT NULL, result TEXT NOT NULL,
                    mode TEXT NOT NULL, model TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT (datetime('now'))
                );
                INSERT INTO history_migrated(id,original,result,mode,model,created_at)
                    SELECT id,original,result,mode,model,created_at FROM history;
                DROP TABLE history;
                ALTER TABLE history_migrated RENAME TO history;")
                .map_err(|_| "无法升级历史表".to_string())?;
            tx.commit().map_err(|_| "无法升级历史表".to_string())?;
        }
        Ok(Self(Mutex::new(connection)))
    }

    /// 读取非敏感设置，未保存时使用明确的首版默认值。
    pub fn settings(&self) -> Result<Settings, String> {
        let conn = self.0.lock().map_err(|_| "设置暂时不可用".to_string())?;
        let get = |name: &str| -> Result<Option<String>, String> {
            conn.query_row("SELECT value FROM settings WHERE name=?1", [name], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|_| "无法读取设置".to_string())
        };
        Ok(Settings {
            model: get("model")?.unwrap_or_default(),
            history_enabled: get("history_enabled")?.as_deref() == Some("true"),
            shortcut: get("shortcut")?.unwrap_or_else(|| "Ctrl+Alt+Shift+P".into()),
        })
    }

    /// 只更新用户设置字段，避免和并发修改快捷键时互相覆盖。
    pub fn save_user_settings(&self, model: &str, history_enabled: bool) -> Result<(), String> {
        let mut conn = self.0.lock().map_err(|_| "设置暂时不可用".to_string())?;
        let tx = conn.transaction().map_err(|_| "无法保存设置".to_string())?;
        for (name, value) in [
            ("model", model),
            (
                "history_enabled",
                if history_enabled { "true" } else { "false" },
            ),
        ] {
            tx.execute("INSERT INTO settings(name,value) VALUES(?1,?2) ON CONFLICT(name) DO UPDATE SET value=excluded.value", params![name, value])
                .map_err(|_| "无法保存设置".to_string())?;
        }
        tx.commit().map_err(|_| "无法保存设置".to_string())
    }

    /// 单独持久化已成功注册的快捷键。
    pub fn save_shortcut(&self, shortcut: &str) -> Result<(), String> {
        let conn = self.0.lock().map_err(|_| "设置暂时不可用".to_string())?;
        conn.execute("INSERT INTO settings(name,value) VALUES('shortcut',?1) ON CONFLICT(name) DO UPDATE SET value=excluded.value", [shortcut])
            .map_err(|_| "无法保存快捷键".to_string())?;
        Ok(())
    }

    /// 写入前在同一锁内重新检查历史开关，防止关闭后迟到请求落盘。
    pub fn save_history(
        &self,
        original: &str,
        result: &str,
        mode: &str,
        model: &str,
    ) -> Result<Option<i64>, String> {
        let conn = self
            .0
            .lock()
            .map_err(|_| "历史记录暂时不可用".to_string())?;
        let enabled: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE name='history_enabled'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| "无法读取历史设置".to_string())?;
        if enabled.as_deref() != Some("true") {
            return Ok(None);
        }
        conn.execute(
            "INSERT INTO history(original,result,mode,model) VALUES(?1,?2,?3,?4)",
            params![original, result, mode, model],
        )
        .map_err(|_| "无法保存历史记录".to_string())?;
        Ok(Some(conn.last_insert_rowid()))
    }

    /// 查询最近的本地记录，不包含任何凭据。
    pub fn list_history(&self) -> Result<Vec<HistoryItem>, String> {
        let conn = self
            .0
            .lock()
            .map_err(|_| "历史记录暂时不可用".to_string())?;
        let mut statement = conn.prepare("SELECT id,original,result,mode,model,created_at FROM history ORDER BY id DESC LIMIT 200")
            .map_err(|_| "无法读取历史记录".to_string())?;
        let items = statement
            .query_map([], |row| {
                Ok(HistoryItem {
                    id: row.get(0)?,
                    original: row.get(1)?,
                    result: row.get(2)?,
                    mode: row.get(3)?,
                    model: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })
            .map_err(|_| "无法读取历史记录".to_string())?;
        items
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "无法读取历史记录".to_string())
    }

    /// 用户成功复制编辑结果后，更新该次生成记录。
    pub fn update_history(&self, id: i64, result: &str) -> Result<(), String> {
        let conn = self
            .0
            .lock()
            .map_err(|_| "历史记录暂时不可用".to_string())?;
        let enabled: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE name='history_enabled'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| "无法读取历史设置".to_string())?;
        if enabled.as_deref() == Some("true") {
            conn.execute(
                "UPDATE history SET result=?1 WHERE id=?2",
                params![result, id],
            )
            .map_err(|_| "无法更新历史记录".to_string())?;
        }
        Ok(())
    }

    /// 删除单条或清空历史；数据库底层残留不承诺安全擦除。
    pub fn delete_history(&self, id: Option<i64>) -> Result<(), String> {
        let conn = self
            .0
            .lock()
            .map_err(|_| "历史记录暂时不可用".to_string())?;
        if let Some(id) = id {
            conn.execute("DELETE FROM history WHERE id=?1", [id])
        } else {
            conn.execute("DELETE FROM history", [])
        }
        .map_err(|_| "无法删除历史记录".to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_defaults_off_and_disable_blocks_late_write() {
        let store = Store::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        let mut settings = store.settings().unwrap();
        assert!(!settings.history_enabled);
        assert_eq!(
            store
                .save_history("原文", "结果", "polish", "model")
                .unwrap(),
            None
        );
        settings.history_enabled = true;
        store
            .save_user_settings(&settings.model, settings.history_enabled)
            .unwrap();
        let id = store
            .save_history("原文", "结果", "polish", "model")
            .unwrap()
            .unwrap();
        settings.history_enabled = false;
        store
            .save_user_settings(&settings.model, settings.history_enabled)
            .unwrap();
        assert_eq!(
            store
                .save_history("迟到", "结果", "polish", "model")
                .unwrap(),
            None
        );
        assert_eq!(store.list_history().unwrap().len(), 1);
        store.delete_history(Some(id)).unwrap();
        assert!(store.list_history().unwrap().is_empty());
    }

    #[test]
    fn history_updates_and_clear_respect_the_save_setting() {
        let store = Store::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        let mut settings = store.settings().unwrap();
        settings.history_enabled = true;
        store
            .save_user_settings(&settings.model, settings.history_enabled)
            .unwrap();
        let id = store
            .save_history("第一行\n第二行", "初稿", "concise", "test")
            .unwrap()
            .unwrap();
        store.update_history(id, "用户编辑").unwrap();
        assert_eq!(store.list_history().unwrap()[0].result, "用户编辑");
        settings.history_enabled = false;
        store
            .save_user_settings(&settings.model, settings.history_enabled)
            .unwrap();
        store.update_history(id, "不应保存").unwrap();
        assert_eq!(store.list_history().unwrap()[0].result, "用户编辑");
        store.delete_history(None).unwrap();
        assert!(store.list_history().unwrap().is_empty());
    }

    #[test]
    fn each_generation_has_its_own_record_and_deletion_is_selective() {
        let store = Store::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        store.save_user_settings("test-model", true).unwrap();
        let first = store
            .save_history("原文", "第一版", "polish", "test-model")
            .unwrap()
            .unwrap();
        let second = store
            .save_history("原文", "第二版", "concise", "test-model")
            .unwrap()
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(store.list_history().unwrap().len(), 2);
        store.update_history(second, "编辑后复制").unwrap();
        let records = store.list_history().unwrap();
        assert_eq!(
            records.iter().find(|item| item.id == first).unwrap().result,
            "第一版"
        );
        assert_eq!(
            records
                .iter()
                .find(|item| item.id == second)
                .unwrap()
                .result,
            "编辑后复制"
        );
        store.delete_history(Some(first)).unwrap();
        assert_eq!(
            store
                .list_history()
                .unwrap()
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            vec![second]
        );
        store.delete_history(None).unwrap();
        assert!(store.list_history().unwrap().is_empty());
    }

    #[test]
    fn independent_settings_updates_do_not_overwrite_shortcut() {
        let store = Store::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        store.save_shortcut("Ctrl+Alt+Q").unwrap();
        store.save_user_settings("model-x", true).unwrap();
        let settings = store.settings().unwrap();
        assert_eq!(settings.shortcut, "Ctrl+Alt+Q");
        assert_eq!(settings.model, "model-x");
        assert!(settings.history_enabled);
    }

    #[test]
    fn deleted_id_is_never_reused_even_after_legacy_migration() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE history (id INTEGER PRIMARY KEY, original TEXT NOT NULL, result TEXT NOT NULL, mode TEXT NOT NULL, model TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT (datetime('now')));
            INSERT INTO history(original,result,mode,model) VALUES('旧原文','旧结果','polish','model');").unwrap();
        let store = Store::from_connection(conn).unwrap();
        store.save_user_settings("model", true).unwrap();
        let old = store.list_history().unwrap()[0].id;
        store.delete_history(Some(old)).unwrap();
        let new = store
            .save_history("新原文", "新结果", "polish", "model")
            .unwrap()
            .unwrap();
        assert_ne!(old, new);
        store.update_history(old, "不应写入").unwrap();
        assert_eq!(store.list_history().unwrap()[0].result, "新结果");
    }

    #[test]
    fn disabled_history_remains_disabled_after_reopening_database() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "promptly-history-test-{}-{unique}.sqlite3",
            std::process::id()
        ));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        struct RemoveFile(std::path::PathBuf);
        impl Drop for RemoveFile {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _cleanup = RemoveFile(path.clone());
        {
            let store = Store::open(&path).unwrap();
            assert!(!store.settings().unwrap().history_enabled);
            store.save_user_settings("test-model", true).unwrap();
            store
                .save_history("已保存原文", "结果", "polish", "test-model")
                .unwrap();
            store.save_user_settings("test-model", false).unwrap();
            assert!(
                store
                    .save_history("不应保存", "结果", "polish", "test-model")
                    .unwrap()
                    .is_none()
            );
        }
        let reopened = Store::open(&path).unwrap();
        assert!(!reopened.settings().unwrap().history_enabled);
        let history = reopened.list_history().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].original, "已保存原文");
        // 使用独立磁盘数据库验证删除持久化，不触碰真实用户历史。
        reopened.delete_history(Some(history[0].id)).unwrap();
        drop(reopened);
        let reopened_after_delete = Store::open(&path).unwrap();
        assert!(reopened_after_delete.list_history().unwrap().is_empty());
    }
}
