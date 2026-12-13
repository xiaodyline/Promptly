use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Mutex};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub model: String,
    pub effort: crate::model::Effort,
}

use crate::model::{Effort, Provider};
#[derive(Debug, Clone, Serialize)]
pub struct Settings {
    pub provider: Provider,
    pub profiles: std::collections::BTreeMap<Provider, Profile>,
    pub opacity: u8,
    pub model: String,
    pub history_enabled: bool,
    pub shortcut: String,
    pub popup_enabled: bool,
    pub popup_auto_copy: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoryItem {
    pub id: i64,
    pub original: String,
    pub result: String,
    pub mode: String,
    pub model: String,
    pub created_at: String,
    pub questions: Vec<String>,
}

/// 以最后一条已交付记录的编号续查，末页不提供游标。
#[derive(Debug, Serialize)]
pub struct HistoryPage {
    pub items: Vec<HistoryItem>,
    pub next_before: Option<i64>,
    pub total: i64,
    pub matched: i64,
}

const HISTORY_PAGE_SIZE: usize = 30;

/// 仅在历史开启时签发。每次关闭都会使此前签发的所有许可失效。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HistoryPermit(i64);

/// 把复制开始时仍允许修改的记录与许可绑定，防止切换开关后回写旧正文。
pub struct HistoryEdit {
    id: i64,
    permit: HistoryPermit,
}

// 单个连接由互斥锁串行访问，保证设置和历史写入顺序一致。
pub struct Store(pub Mutex<Connection>);

impl Store {
    /// 打开本地数据库并兼容旧表结构，历史默认关闭。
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
        // 多个实例可能同时启动。先取得写锁再检查表结构，避免重复迁移。
        let tx = connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| "无法升级历史表")?;
        let schema: String = tx
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='history'",
                [],
                |row| row.get(0),
            )
            .map_err(|_| "无法读取历史表结构".to_string())?;
        if !schema.to_ascii_uppercase().contains("AUTOINCREMENT") {
            // 旧表可能复用已删除的编号；迁移后旧界面无法误更新新记录。
            tx.execute_batch("CREATE TABLE history_migrated (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, original TEXT NOT NULL, result TEXT NOT NULL,
                    mode TEXT NOT NULL, model TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT (datetime('now'))
                );
                INSERT INTO history_migrated(id,original,result,mode,model,created_at)
                    SELECT id,original,result,mode,model,created_at FROM history;
                DROP TABLE history;
                ALTER TABLE history_migrated RENAME TO history;")
                .map_err(|_| "无法升级历史表".to_string())?;
        }
        // 旧记录没有待确认项，默认空列表也允许旧版本继续写入原有字段。
        let has_questions: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('history') WHERE name='questions')",
                [],
                |row| row.get(0),
            )
            .map_err(|_| "无法检查待确认项字段")?;
        if !has_questions {
            tx.execute_batch("ALTER TABLE history ADD COLUMN questions TEXT NOT NULL DEFAULT '[]'")
                .map_err(|_| "无法升级历史表")?;
        }
        tx.commit().map_err(|_| "无法升级历史表")?;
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
        let provider = match get("provider")?.as_deref() {
            None | Some("OpenAI") => Provider::OpenAI,
            Some("DeepSeek") => Provider::DeepSeek,
            _ => return Err("提供商配置无效".into()),
        };
        let mut profiles = std::collections::BTreeMap::new();
        for p in [Provider::OpenAI, Provider::DeepSeek] {
            // 旧版本仅有 OpenAI 自由输入项，保留未知型号供界面提示重选。
            let profile = match get(p.name())? {
                Some(raw) => serde_json::from_str(&raw).map_err(|_| "模型配置损坏")?,
                None => Profile {
                    model: if p == Provider::OpenAI {
                        get("model")?.filter(|m| !m.trim().is_empty())
                    } else {
                        None
                    }
                    .unwrap_or_else(|| p.models()[0].into()),
                    effort: Effort::Medium,
                },
            };
            profiles.insert(p, profile);
        }
        Ok(Settings {
            opacity: get("opacity")?
                .and_then(|s| s.parse().ok())
                .filter(|v| (80..=100).contains(v))
                .unwrap_or(100),
            provider,
            model: profiles[&provider].model.clone(),
            profiles,
            history_enabled: get("history_enabled")?.as_deref() == Some("true"),
            shortcut: get("shortcut")?.unwrap_or_else(|| "Ctrl+Alt+Shift+P".into()),
            // 新安装、旧版升级及未知配置都需用户主动开启，才会观察划词手势。
            popup_auto_copy: get("popup_auto_copy")?.is_none_or(|v| v == "true"),
            popup_enabled: get("popup_enabled")?.as_deref() == Some("true"),
        })
    }

    /// 只更新用户设置字段，避免和并发修改快捷键时互相覆盖。
    #[cfg(test)]
    pub fn save_user_settings(&self, model: &str, history_enabled: bool) -> Result<(), String> {
        self.save_profile(Provider::OpenAI, model, Effort::Medium)?;
        self.save_history_enabled(history_enabled)
    }

    /// 仅提交当前模型配置，不能写回过期的历史开关。
    pub fn save_profile(
        &self,
        provider: Provider,
        model: &str,
        effort: Effort,
    ) -> Result<(), String> {
        let profile = serde_json::to_string(&Profile {
            model: model.into(),
            effort,
        })
        .map_err(|_| "无法编码配置")?;
        let mut conn = self.0.lock().map_err(|_| "设置暂时不可用".to_string())?;
        let tx = conn.transaction().map_err(|_| "无法保存设置".to_string())?;
        for (name, value) in [
            ("provider", provider.name()),
            (provider.name(), profile.as_str()),
        ] {
            tx.execute("INSERT INTO settings(name,value) VALUES(?1,?2) ON CONFLICT(name) DO UPDATE SET value=excluded.value", params![name, value])
                .map_err(|_| "无法保存设置".to_string())?;
        }
        tx.commit().map_err(|_| "无法保存设置".to_string())
    }

    /// 历史保存单独生效，许可版本与开关必须在同一事务提交。
    pub fn save_history_enabled(&self, history_enabled: bool) -> Result<(), String> {
        let mut conn = self.0.lock().map_err(|_| "设置暂时不可用")?;
        let tx = conn.transaction().map_err(|_| "无法保存设置")?;
        tx.execute(
            "INSERT OR REPLACE INTO settings(name,value) VALUES('history_enabled',?1)",
            [if history_enabled { "true" } else { "false" }],
        )
        .map_err(|_| "无法保存历史设置")?;
        // 关闭与失效操作必须原子提交，即便之后马上重新开启也不能追溯保存。
        if !history_enabled {
            tx.execute(
                "INSERT INTO settings(name,value) VALUES('history_revision','1')
                 ON CONFLICT(name) DO UPDATE SET value=CAST(value AS INTEGER)+1",
                [],
            )
            .map_err(|_| "无法更新历史保存状态")?;
        }
        tx.commit().map_err(|_| "无法保存设置".to_string())
    }

    /// 拖动结束独立落盘，避免连带提交模型草稿。
    pub fn save_opacity(&self, value: u8) -> Result<(), String> {
        if !(80..=100).contains(&value) {
            return Err("不透明度超出范围".into());
        }
        self.0
            .lock()
            .map_err(|_| "设置暂时不可用")?
            .execute(
                "INSERT OR REPLACE INTO settings(name,value) VALUES('opacity',?1)",
                [value.to_string()],
            )
            .map_err(|_| "无法保存不透明度")?;
        Ok(())
    }

    /// 独立写入浮窗复制偏好，不能连带提交工作台或模型配置。
    pub fn save_popup_auto_copy(&self, enabled: bool) -> Result<(), String> {
        self.0
            .lock()
            .map_err(|_| "设置暂时不可用")?
            .execute(
                "INSERT OR REPLACE INTO settings(name,value) VALUES('popup_auto_copy',?1)",
                [if enabled { "true" } else { "false" }],
            )
            .map_err(|_| "无法保存浮窗复制设置")?;
        Ok(())
    }

    /// 划词开关立即生效，独立写入以免顺带提交尚未确认的模型或历史草稿。
    pub fn save_popup_enabled(&self, enabled: bool) -> Result<(), String> {
        let conn = self.0.lock().map_err(|_| "设置暂时不可用")?;
        conn.execute(
            "INSERT INTO settings(name,value) VALUES('popup_enabled',?1)
             ON CONFLICT(name) DO UPDATE SET value=excluded.value",
            [if enabled { "true" } else { "false" }],
        )
        .map_err(|_| "无法保存划词浮窗设置")?;
        Ok(())
    }

    /// 单独持久化已成功注册的快捷键。
    pub fn save_shortcut(&self, shortcut: &str) -> Result<(), String> {
        let conn = self.0.lock().map_err(|_| "设置暂时不可用".to_string())?;
        conn.execute("INSERT INTO settings(name,value) VALUES('shortcut',?1) ON CONFLICT(name) DO UPDATE SET value=excluded.value", [shortcut])
            .map_err(|_| "无法保存快捷键".to_string())?;
        Ok(())
    }

    /// 请求启动时只记录许可版本，不将授权交给可修改的前端。
    pub fn history_permit(&self) -> Result<Option<HistoryPermit>, String> {
        let conn = self.0.lock().map_err(|_| "历史记录暂时不可用")?;
        conn.query_row(
            "SELECT COALESCE((SELECT CAST(value AS INTEGER) FROM settings WHERE name='history_revision'),0)
             WHERE EXISTS(SELECT 1 FROM settings WHERE name='history_enabled' AND value='true')",
            [], |row| row.get(0).map(HistoryPermit),
        ).optional().map_err(|_| "无法读取历史设置".into())
    }

    /// 在同一条 SQL 内复核开关与许可，覆盖多个实例同时操作同一数据库的场景。
    pub fn save_generation(
        &self,
        permit: Option<HistoryPermit>,
        original: &str,
        result: &str,
        mode: &str,
        model: &str,
        questions: &[String],
    ) -> Result<Option<i64>, String> {
        let Some(HistoryPermit(revision)) = permit else {
            return Ok(None);
        };
        let questions = serde_json::to_string(questions).map_err(|_| "无法保存待确认项")?;
        let conn = self.0.lock().map_err(|_| "历史记录暂时不可用")?;
        let inserted = conn.execute(
            "INSERT INTO history(original,result,mode,model,questions)
             SELECT ?1,?2,?3,?4,?5
             WHERE EXISTS(SELECT 1 FROM settings WHERE name='history_enabled' AND value='true')
               AND COALESCE((SELECT CAST(value AS INTEGER) FROM settings WHERE name='history_revision'),0)=?6",
            params![original, result, mode, model, questions, revision],
        ).map_err(|_| "无法保存历史记录")?;
        Ok((inserted == 1).then(|| conn.last_insert_rowid()))
    }

    /// 测试夹具直接插入一条无待确认项的记录，正式请求必须传入启动时的许可。
    #[cfg(test)]
    pub fn save_history(
        &self,
        original: &str,
        result: &str,
        mode: &str,
        model: &str,
    ) -> Result<Option<i64>, String> {
        self.save_generation(self.history_permit()?, original, result, mode, model, &[])
    }

    /// 供小型测试夹具读取第一页，正式界面使用游标遍历。
    #[cfg(test)]
    pub fn list_history(&self) -> Result<Vec<HistoryItem>, String> {
        Ok(self.history_page("", None)?.items)
    }

    /// 在本地按原文或正文检索。instr 将百分号和下划线当作普通字符。
    #[cfg(test)]
    pub fn history_page(&self, query: &str, before_id: Option<i64>) -> Result<HistoryPage, String> {
        self.filtered_history(query, before_id, None)
    }

    /// 计数不受游标影响。两次查询共用同一过滤条件及连接锁，旧润色仅参与增强筛选。
    pub fn filtered_history(
        &self,
        query: &str,
        before_id: Option<i64>,
        mode: Option<&str>,
    ) -> Result<HistoryPage, String> {
        let mode = mode.unwrap_or("");
        if !matches!(mode, "" | "concise" | "enhance") {
            return Err("无效历史模式".into());
        }
        let filter =
            "(?1='' OR instr(lower(original),lower(?1))>0 OR instr(lower(result),lower(?1))>0)
                    AND (?2='' OR mode=?2 OR (?2='enhance' AND mode='polish'))";
        let conn = self
            .0
            .lock()
            .map_err(|_| "历史记录暂时不可用".to_string())?;
        // 按主键范围继续，翻页时新增、删除或清空记录不会使偏移量漂移。
        let upper = before_id.map_or(i64::MAX, |id| id.saturating_sub(1));
        let (total, matched) = conn
            .query_row(
                &format!("SELECT count(*),count(*) FILTER (WHERE {filter}) FROM history"),
                params![query.trim(), mode],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|_| "无法统计历史记录")?;
        let mut statement = conn
            .prepare(&format!(
                "SELECT id,original,result,mode,model,created_at,questions FROM history
             WHERE {filter} AND id<=?3 ORDER BY id DESC LIMIT ?4"
            ))
            .map_err(|_| "无法读取历史记录".to_string())?;
        let mut items = statement
            .query_map(
                params![query.trim(), mode, upper, HISTORY_PAGE_SIZE + 1],
                |row| {
                    Ok(HistoryItem {
                        id: row.get(0)?,
                        original: row.get(1)?,
                        result: row.get(2)?,
                        mode: row.get(3)?,
                        model: row.get(4)?,
                        created_at: row.get(5)?,
                        // 个别旧数据损坏时仍允许用户取回原文和正文。
                        questions: serde_json::from_str(&row.get::<_, String>(6)?)
                            .unwrap_or_default(),
                    })
                },
            )
            .map_err(|_| "无法读取历史记录".to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "无法读取历史记录".to_string())?;
        // 只多读一条来确认后续页，计数与分页独立。
        let next_before =
            (items.len() > HISTORY_PAGE_SIZE).then(|| items[HISTORY_PAGE_SIZE - 1].id);
        items.truncate(HISTORY_PAGE_SIZE);
        Ok(HistoryPage {
            items,
            next_before,
            total,
            matched,
        })
    }

    /// 仅在手动复制关联的记录时读取许可，无历史记录的正文可直接复制。
    pub fn begin_edit(&self, id: Option<i64>) -> Result<Option<HistoryEdit>, String> {
        let Some(id) = id else {
            return Ok(None);
        };
        Ok(self
            .history_permit()?
            .map(|permit| HistoryEdit { id, permit }))
    }

    /// 复制成功后，在写入语句内复核历史是否被关闭过。被删除的记录不会重建。
    pub fn update_history(&self, edit: Option<HistoryEdit>, result: &str) -> Result<(), String> {
        let Some(HistoryEdit {
            id,
            permit: HistoryPermit(revision),
        }) = edit
        else {
            return Ok(());
        };
        let conn = self
            .0
            .lock()
            .map_err(|_| "历史记录暂时不可用".to_string())?;
        conn.execute(
            "UPDATE history SET result=?1 WHERE id=?2
             AND EXISTS(SELECT 1 FROM settings WHERE name='history_enabled' AND value='true')
             AND COALESCE((SELECT CAST(value AS INTEGER) FROM settings WHERE name='history_revision'),0)=?3",
            params![result, id, revision],
        )
        .map_err(|_| "无法更新历史记录")?;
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
    fn history_pages_reach_old_matches_without_duplicates_during_inserts() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        store.save_user_settings("model", true).unwrap();
        for index in 1..=240 {
            let original = if index == 1 {
                "最早的记录"
            } else {
                "普通记录"
            };
            let result = if index == 2 { "50%_A" } else { "500XA" };
            store
                .save_history(original, result, "enhance", "model")
                .unwrap();
        }
        let mut before = None;
        let mut ids = Vec::new();
        loop {
            let page = store.history_page("记录", before).unwrap();
            assert_eq!(page.items.len(), HISTORY_PAGE_SIZE);
            if before.is_none() {
                store
                    .save_history("新记录", "正文", "concise", "model")
                    .unwrap();
            }
            ids.extend(page.items.iter().map(|item| item.id));
            before = page.next_before;
            if before.is_none() {
                break;
            }
        }
        assert_eq!(ids, (1..=240).rev().collect::<Vec<_>>());
        assert_eq!(store.history_page("最早", None).unwrap().items[0].id, 1);
        let special = store.history_page(" %_a ", None).unwrap();
        assert_eq!(special.items.len(), 1);
        assert_eq!(special.items[0].id, 2);
        assert!(special.next_before.is_none());
        assert_eq!((special.total, special.matched), (241, 1));
        store
            .save_history("旧记录", "内容", "polish", "model")
            .unwrap();
        let filtered = store
            .filtered_history("记录", None, Some("enhance"))
            .unwrap();
        assert_eq!((filtered.total, filtered.matched), (242, 241));
        assert_eq!(filtered.items[0].mode, "polish");
        assert_eq!(
            store
                .filtered_history("", None, Some("concise"))
                .unwrap()
                .matched,
            1
        );
        assert!(store.filtered_history("", None, Some("invalid")).is_err());
        assert!(store.history_page("未匹配", None).unwrap().items.is_empty());
    }

    #[test]
    fn generation_requires_uninterrupted_permission_and_preserves_questions() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let disabled = store.history_permit().unwrap();
        store.save_user_settings("a", true).unwrap();
        let old = store.history_permit().unwrap();
        store.save_user_settings("a", false).unwrap();
        store.save_user_settings("a", true).unwrap();
        let current = store.history_permit().unwrap();
        store.save_user_settings("b", true).unwrap();
        let questions = vec!["目标是谁？".into(), "保留“换行”\n吗？".into()];
        for permit in [disabled, old] {
            assert_eq!(
                store
                    .save_generation(permit, "原文", "正文", "enhance", "a", &questions)
                    .unwrap(),
                None
            );
        }
        let id = store
            .save_generation(current, "原文", "正文", "enhance", "a", &questions)
            .unwrap()
            .unwrap();
        store
            .update_history(store.begin_edit(Some(id)).unwrap(), "编辑")
            .unwrap();
        let records = store.list_history().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].result, "编辑");
        assert_eq!(records[0].questions, questions);
    }

    #[test]
    fn previous_release_rows_and_legacy_inserts_survive_question_migration() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE history (id INTEGER PRIMARY KEY AUTOINCREMENT, original TEXT NOT NULL, result TEXT NOT NULL, mode TEXT NOT NULL, model TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT (datetime('now')));
            INSERT INTO history(id,original,result,mode,model,created_at) VALUES(42,'旧原文','旧结果','polish','model','2026-01-01 00:00:00');").unwrap();
        let store = Store::from_connection(conn).unwrap();
        store.0.lock().unwrap().execute_batch(
            "INSERT INTO history(original,result,mode,model) VALUES('兼容写入','结果','concise','model');"
        ).unwrap();
        let reopened = Store::from_connection(store.0.into_inner().unwrap()).unwrap();
        let rows = reopened.list_history().unwrap();
        assert_eq!(rows[1].id, 42);
        assert_eq!(rows[1].created_at, "2026-01-01 00:00:00");
        assert_eq!(rows[0].id, 43);
        assert!(rows.iter().all(|row| row.questions.is_empty()));
    }

    #[test]
    fn explicit_mini_survives_luna_default_and_restart() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        store
            .save_profile(Provider::OpenAI, "gpt-5.4-mini", Effort::Low)
            .unwrap();
        let settings = Store::from_connection(store.0.into_inner().unwrap())
            .unwrap()
            .settings()
            .unwrap();
        assert_eq!(settings.model, "gpt-5.4-mini");
        assert_eq!(settings.profiles[&Provider::OpenAI].effort, Effort::Low);
        assert_eq!(
            settings.profiles[&Provider::DeepSeek].model,
            "deepseek-flash"
        );
    }

    #[test]
    fn profiles_survive_restart_and_legacy_model_is_not_reassigned() {
        let s = Store::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        assert_eq!(s.settings().unwrap().model, "gpt-6-luna");
        assert_eq!(s.settings().unwrap().opacity, 100);
        for old in ["gpt-5.4-mini", "gpt-6-luna", "other"] {
            s.0.lock()
                .unwrap()
                .execute("INSERT OR REPLACE INTO settings VALUES('model',?1)", [old])
                .unwrap();
            assert_eq!(s.settings().unwrap().model, old);
        }
        s.save_history_enabled(true).unwrap();
        s.save_profile(Provider::DeepSeek, "deepseek-flash", Effort::High)
            .unwrap();
        assert!(s.save_opacity(79).is_err());
        assert!(s.save_opacity(101).is_err());
        s.save_opacity(80).unwrap();
        s.save_opacity(100).unwrap();
        let cfg = Store::from_connection(s.0.into_inner().unwrap())
            .unwrap()
            .settings()
            .unwrap();
        assert_eq!(cfg.opacity, 100);
        assert_eq!(cfg.provider, Provider::DeepSeek);
        assert_eq!(cfg.profiles[&Provider::OpenAI].model, "other");
        assert_eq!(cfg.profiles[&cfg.provider].effort, Effort::High);
    }

    #[test]
    fn popup_is_opt_in_and_independent_of_other_settings_after_restart() {
        let store = Store::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        store.save_user_settings("已保存模型", true).unwrap();
        assert!(store.settings().unwrap().popup_auto_copy);
        store.save_popup_auto_copy(false).unwrap();
        assert!(!store.settings().unwrap().popup_enabled);
        store.save_popup_enabled(true).unwrap();
        let reopened = Store::from_connection(store.0.into_inner().unwrap()).unwrap();
        let settings = reopened.settings().unwrap();
        assert!(settings.popup_enabled && settings.history_enabled);
        assert_eq!(settings.model, "已保存模型");
        reopened.save_user_settings("新模型", false).unwrap();
        reopened.save_shortcut("Ctrl+F24").unwrap();
        assert!(reopened.settings().unwrap().popup_enabled);
        assert!(!reopened.settings().unwrap().popup_auto_copy);
        reopened.save_popup_auto_copy(true).unwrap();
        assert!(reopened.settings().unwrap().popup_auto_copy);
        reopened.save_popup_enabled(false).unwrap();
        assert!(!reopened.settings().unwrap().popup_enabled);
    }

    #[test]
    fn history_defaults_off_and_disable_blocks_late_write() {
        let store = Store::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        let mut settings = store.settings().unwrap();
        assert!(!settings.history_enabled);
        assert_eq!(
            store
                .save_history("原文", "结果", "enhance", "model")
                .unwrap(),
            None
        );
        settings.history_enabled = true;
        store
            .save_user_settings(&settings.model, settings.history_enabled)
            .unwrap();
        let id = store
            .save_history("原文", "结果", "enhance", "model")
            .unwrap()
            .unwrap();
        settings.history_enabled = false;
        store
            .save_user_settings(&settings.model, settings.history_enabled)
            .unwrap();
        assert_eq!(
            store
                .save_history("迟到", "结果", "enhance", "model")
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
        store
            .update_history(store.begin_edit(Some(id)).unwrap(), "用户编辑")
            .unwrap();
        assert_eq!(store.list_history().unwrap()[0].result, "用户编辑");
        settings.history_enabled = false;
        store
            .save_user_settings(&settings.model, settings.history_enabled)
            .unwrap();
        store
            .update_history(store.begin_edit(Some(id)).unwrap(), "不应保存")
            .unwrap();
        assert_eq!(store.list_history().unwrap()[0].result, "用户编辑");
        store.delete_history(None).unwrap();
        assert!(store.list_history().unwrap().is_empty());
    }

    #[test]
    fn each_generation_has_its_own_record_and_deletion_is_selective() {
        let store = Store::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        store.save_user_settings("test-model", true).unwrap();
        let first = store
            .save_history("原文", "第一版", "enhance", "test-model")
            .unwrap()
            .unwrap();
        let second = store
            .save_history("原文", "第二版", "concise", "test-model")
            .unwrap()
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(store.list_history().unwrap().len(), 2);
        store
            .update_history(store.begin_edit(Some(second)).unwrap(), "编辑后复制")
            .unwrap();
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
    fn regeneration_preserves_legacy_mode_and_original_result() {
        let store = Store::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        store.save_user_settings("model", true).unwrap();
        for (mode, text) in [("polish", "旧结果"), ("enhance", "新结果")] {
            store.save_history("同一原文", text, mode, "model").unwrap();
        }
        let rows = store.list_history().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].mode, "enhance");
        assert_eq!(rows[1].mode, "polish");
        assert_eq!(rows[1].result, "旧结果");
    }

    #[test]
    fn deleted_id_is_never_reused_even_after_legacy_migration() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE history (id INTEGER PRIMARY KEY, original TEXT NOT NULL, result TEXT NOT NULL, mode TEXT NOT NULL, model TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT (datetime('now')));
            INSERT INTO history(original,result,mode,model) VALUES('旧原文','旧结果','polish','model');").unwrap();
        let store = Store::from_connection(conn).unwrap();
        store.save_user_settings("model", true).unwrap();
        let legacy = store.list_history().unwrap();
        assert!(legacy[0].questions.is_empty());
        let old = legacy[0].id;
        store.delete_history(Some(old)).unwrap();
        let new = store
            .save_history("新原文", "新结果", "enhance", "model")
            .unwrap()
            .unwrap();
        assert_ne!(old, new);
        store
            .update_history(store.begin_edit(Some(old)).unwrap(), "不应写入")
            .unwrap();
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
                .save_generation(
                    store.history_permit().unwrap(),
                    "已保存原文",
                    "结果",
                    "enhance",
                    "test-model",
                    &["保留问题？".into()],
                )
                .unwrap();
            store.save_user_settings("test-model", false).unwrap();
            assert!(
                store
                    .save_history("不应保存", "结果", "enhance", "test-model")
                    .unwrap()
                    .is_none()
            );
        }
        let reopened = Store::open(&path).unwrap();
        assert!(!reopened.settings().unwrap().history_enabled);
        let history = reopened.list_history().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].original, "已保存原文");
        assert_eq!(history[0].questions, ["保留问题？"]);
        // 使用独立磁盘数据库验证删除持久化，不触碰真实用户历史。
        reopened.delete_history(Some(history[0].id)).unwrap();
        drop(reopened);
        let reopened_after_delete = Store::open(&path).unwrap();
        assert!(reopened_after_delete.list_history().unwrap().is_empty());
    }
}
