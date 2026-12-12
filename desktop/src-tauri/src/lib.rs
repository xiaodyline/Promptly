mod capture;
mod clipboard;
mod credentials;
mod generation;
mod model;
#[cfg(all(debug_assertions, feature = "private-desktop-test"))]
mod private_app_test;
mod store;

use generation::GenerationGate;
use serde::Serialize;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use store::{HistoryPage, HistoryPermit, Settings, Store};
#[cfg(all(debug_assertions, feature = "private-desktop-test"))]
use tauri::Listener;
use tauri::{Emitter, Manager, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

// 通用 IPC 命令由真实应用和模拟运行时共用，避免测试遗漏发布版的注册差异。
// 快捷键命令依赖真实的 Wry 运行时，在真实窗口测试中单独验证。
macro_rules! app_command_handler {
    ($($extra:ident),* $(,)?) => {
        tauri::generate_handler![
            get_settings,
            save_settings,
            save_key,
            delete_key,
            begin_operation,
            cancel_operation,
            optimize,
            copy_result,
            auto_copy,
            list_history,
            delete_history,
            take_capture,
            register_editor,
            note_editor_edit
            $(, $extra)*
        ]
    };
}

// 主窗口仅允许应用自身页面；开发构建额外允许配置的 Vite 地址。
fn allowed_navigation(url: &tauri::Url, development: bool) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let app = (url.scheme() == "http"
        && url.host_str() == Some("tauri.localhost")
        && url.port().is_none())
        || (url.scheme() == "tauri" && url.host_str() == Some("localhost") && url.port().is_none());
    let dev = development
        && url.scheme() == "http"
        && url.host_str() == Some("localhost")
        && url.port() == Some(1420);
    app || dev || url.as_str() == "about:blank"
}

/// 若由主程序启动为 UI Automation 隔离探针，则执行探针并退出。
pub fn run_worker() -> bool {
    capture::worker_main() || clipboard::worker_main()
}

struct AppState {
    store: Store,
    credentials: Arc<dyn credentials::CredentialStore>,
    requests: RequestCoordinator,
    shortcut_error: Mutex<Option<String>>,
    shortcut_update: Mutex<()>,
}

// 系统事件只接受当前持久化的快捷键；解析后比较可兼容等价的大小写和顺序。
fn shortcut_is_active(configured: &str, received: &Shortcut) -> bool {
    configured.parse::<Shortcut>().ok().as_ref() == Some(received)
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
struct EditorRevision {
    session: u64,
    revision: u64,
    result_revision: u64,
}

#[derive(Serialize)]
struct CaptureDelivery {
    #[serde(flatten)]
    captured: capture::Captured,
    ticket: u64,
    editor_baseline: Option<EditorRevision>,
}

#[derive(Default)]
struct PendingCapture {
    delivery: Option<Result<CaptureDelivery, String>>,
    editor: Option<EditorRevision>,
    capture_editor: Option<EditorRevision>,
    editor_session_counter: u64,
    history_permit: Option<HistoryPermit>,
}

/// 在同一锁内管理采集版本和待交付结果，避免被新操作取代的采集重新出现。
#[derive(Default)]
struct RequestCoordinator {
    revision: GenerationGate,
    capture_revision: AtomicU64,
    pending: Mutex<PendingCapture>,
}

impl RequestCoordinator {
    /// 取消操作只递增版本并撤销许可，不依赖存储可用性。
    fn advance(&self) -> Result<(u64, u64), String> {
        self.advance_with(None)
    }

    /// 在快捷键采集或手动快照之前取得许可，等待期间开启历史不会改变该请求。
    fn start(&self, store: &Store) -> Result<(u64, u64), String> {
        self.advance_with(store.history_permit()?)
    }

    /// 票据与保存许可共同更新，防止新旧请求之间串用。
    fn advance_with(&self, permit: Option<HistoryPermit>) -> Result<(u64, u64), String> {
        let mut pending = self.pending.lock().map_err(|_| "捕获结果不可用")?;
        let ticket = self.revision.advance()?;
        let capture_revision = self.capture_revision.fetch_add(1, Ordering::SeqCst) + 1;
        pending.delivery = None;
        pending.history_permit = permit;
        // 同一锁串行化快捷键开始与编辑通知，记录触发时已确认的编辑版本。
        pending.capture_editor = pending.editor.clone();
        Ok((ticket, capture_revision))
    }

    /// 从当前请求取得历史许可，拒绝已失效的票据。
    fn history_permit(&self, ticket: u64) -> Result<Option<HistoryPermit>, String> {
        let pending = self.pending.lock().map_err(|_| "请求状态不可用")?;
        if !self.revision.is_current(ticket)? {
            return Err("请求已取消或被新请求取代".into());
        }
        Ok(pending.history_permit)
    }

    /// 仅当采集版本和请求票据仍有效时交付；锁与新操作串行化。
    fn publish(
        &self,
        capture_revision: u64,
        ticket: u64,
        value: Result<capture::Captured, String>,
    ) -> bool {
        let Ok(mut pending) = self.pending.lock() else {
            return false;
        };
        if self.capture_revision.load(Ordering::SeqCst) != capture_revision
            || !self.revision.is_current(ticket).unwrap_or(false)
        {
            return false;
        }
        let editor_baseline = pending.capture_editor.clone();
        pending.delivery = Some(value.map(|captured| CaptureDelivery {
            captured,
            ticket,
            editor_baseline,
        }));
        true
    }

    fn take(&self) -> Result<Option<CaptureDelivery>, String> {
        match self
            .pending
            .lock()
            .map_err(|_| "捕获结果不可用")?
            .delivery
            .take()
        {
            Some(Ok(value)) => Ok(Some(value)),
            Some(Err(error)) => Err(error),
            None => Ok(None),
        }
    }

    // 新页面使用新会话；旧页面迟到的编辑通知不得覆盖当前版本。
    fn register_editor(&self) -> Result<u64, String> {
        let mut pending = self.pending.lock().map_err(|_| "编辑状态不可用")?;
        pending.editor_session_counter = pending
            .editor_session_counter
            .checked_add(1)
            .ok_or("编辑会话不可用")?;
        let session = pending.editor_session_counter;
        pending.editor = Some(EditorRevision {
            session,
            revision: 0,
            result_revision: 0,
        });
        Ok(session)
    }

    // 按最大版本合并异步通知，防止早发的通知后到而回退版本。
    fn note_editor_edit(
        &self,
        session: u64,
        revision: u64,
        result_revision: u64,
    ) -> Result<(), String> {
        let mut pending = self.pending.lock().map_err(|_| "编辑状态不可用")?;
        let editor = pending
            .editor
            .as_mut()
            .filter(|editor| editor.session == session)
            .ok_or("编辑会话已失效")?;
        editor.revision = editor.revision.max(revision);
        editor.result_revision = editor.result_revision.max(result_revision);
        Ok(())
    }
}

#[cfg(test)]
mod request_tests {
    use super::*;

    fn capture(text: &str) -> capture::Captured {
        capture::Captured {
            text: text.into(),
            source: "剪贴板".into(),
            clipboard_marker: None,
        }
    }

    #[test]
    fn newer_operation_invalidates_unpublished_and_delivered_capture() {
        let requests = RequestCoordinator::default();
        let (old_ticket, old_revision) = requests.advance().unwrap();
        let (ticket, revision) = requests.advance().unwrap();
        assert!(!requests.publish(old_revision, old_ticket, Ok(capture("旧内容"))));
        assert!(requests.publish(revision, ticket, Ok(capture("新内容"))));
        let delivered = requests.take().unwrap().unwrap();
        assert_eq!(delivered.ticket, ticket);
        assert_eq!(delivered.captured.text, "新内容");
        requests.advance().unwrap();
        assert!(!requests.revision.is_current(delivered.ticket).unwrap());
    }

    #[test]
    fn capture_preserves_editor_version_at_trigger_despite_late_or_reordered_edits() {
        let requests = RequestCoordinator::default();
        let session = requests.register_editor().unwrap();
        requests.note_editor_edit(session, 2, 4).unwrap();
        requests.note_editor_edit(session, 1, 3).unwrap();
        let (ticket, revision) = requests.advance().unwrap();
        requests.note_editor_edit(session, 3, 5).unwrap();
        assert!(requests.publish(revision, ticket, Ok(capture("采集文本"))));
        let baseline = requests.take().unwrap().unwrap().editor_baseline.unwrap();
        assert_eq!(
            baseline,
            EditorRevision {
                session,
                revision: 2,
                result_revision: 4,
            }
        );
        let next = requests.register_editor().unwrap();
        assert_ne!(next, session);
        assert!(requests.note_editor_edit(session, 99, 99).is_err());
        let (ticket, revision) = requests.advance().unwrap();
        assert!(requests.publish(revision, ticket, Ok(capture("新采集"))));
        assert_eq!(
            requests.take().unwrap().unwrap().editor_baseline,
            Some(EditorRevision {
                session: next,
                revision: 0,
                result_revision: 0,
            })
        );
    }

    #[test]
    fn concurrent_publish_and_new_request_never_leave_old_capture_pending() {
        use std::sync::{Arc, Barrier};
        let requests = Arc::new(RequestCoordinator::default());
        let (ticket, revision) = requests.advance().unwrap();
        let start = Arc::new(Barrier::new(2));
        let worker_requests = requests.clone();
        let worker_start = start.clone();
        let worker = std::thread::spawn(move || {
            worker_start.wait();
            worker_requests.publish(revision, ticket, Ok(capture("旧内容")));
        });
        start.wait();
        requests.advance().unwrap();
        worker.join().unwrap();
        assert!(requests.take().unwrap().is_none());
        assert!(!requests.revision.is_current(ticket).unwrap());
    }

    #[test]
    fn history_permission_belongs_to_the_request_before_capture_or_snapshot() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let requests = RequestCoordinator::default();
        let (disabled, _) = requests.start(&store).unwrap();
        store.save_user_settings("test", true).unwrap();
        assert!(requests.history_permit(disabled).unwrap().is_none());
        let (active, _) = requests.start(&store).unwrap();
        assert!(requests.history_permit(disabled).is_err());
        let permit = requests.history_permit(active).unwrap();
        assert!(permit.is_some());
        store.save_user_settings("test", false).unwrap();
        store.save_user_settings("test", true).unwrap();
        assert_eq!(requests.history_permit(active).unwrap(), permit);
        assert_eq!(
            store
                .save_generation(permit, "旧原文", "旧结果", "polish", "test", &[])
                .unwrap(),
            None
        );
        let (current, _) = requests.start(&store).unwrap();
        assert_ne!(requests.history_permit(current).unwrap(), permit);
        requests.advance().unwrap();
        assert!(requests.history_permit(current).is_err());
    }

    #[test]
    fn canceled_ticket_cannot_save_history_or_trigger_copy() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "promptly-canceled-request-test-{}-{unique}.sqlite3",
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
        let store = Store::open(&path).unwrap();
        store.save_user_settings("test-model", true).unwrap();
        let requests = RequestCoordinator::default();
        let (old_ticket, _) = requests.advance().unwrap();
        requests.advance().unwrap();
        let copies = AtomicUsize::new(0);
        let outcome = requests
            .revision
            .if_current(old_ticket, || {
                store.save_history("旧原文", "旧结果", "polish", "test-model")?;
                copies.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .unwrap();
        assert!(outcome.is_none());
        assert!(store.list_history().unwrap().is_empty());
        assert_eq!(copies.load(Ordering::SeqCst), 0);
    }

    #[derive(Default)]
    struct FakeShortcuts {
        registered: Mutex<std::collections::HashSet<Shortcut>>,
        fail_register: Mutex<Option<String>>,
        fail_unregister: Mutex<Option<String>>,
    }

    impl ShortcutRegistry for FakeShortcuts {
        fn is_registered(&self, shortcut: &str) -> bool {
            shortcut
                .parse::<Shortcut>()
                .ok()
                .is_some_and(|key| self.registered.lock().unwrap().contains(&key))
        }
        fn register(&self, shortcut: &str) -> Result<(), ()> {
            if self.fail_register.lock().unwrap().as_deref() == Some(shortcut) {
                return Err(());
            }
            let key = shortcut.parse::<Shortcut>().map_err(|_| ())?;
            self.registered
                .lock()
                .unwrap()
                .insert(key)
                .then_some(())
                .ok_or(())
        }
        fn unregister(&self, shortcut: &str) -> Result<(), ()> {
            if self.fail_unregister.lock().unwrap().as_deref() == Some(shortcut) {
                return Err(());
            }
            let key = shortcut.parse::<Shortcut>().map_err(|_| ())?;
            self.registered
                .lock()
                .unwrap()
                .remove(&key)
                .then_some(())
                .ok_or(())
        }
    }

    #[test]
    fn equivalent_shortcut_spellings_do_not_register_a_duplicate() {
        let state = AppState {
            store: Store::open(std::path::Path::new(":memory:")).unwrap(),
            credentials: Arc::new(credentials::WindowsCredentials::default()),
            requests: RequestCoordinator::default(),
            shortcut_error: Mutex::new(Some("旧状态".into())),
            shortcut_update: Mutex::new(()),
        };
        let registry = FakeShortcuts::default();
        let old = state.store.settings().unwrap().shortcut;
        let equivalent = "Alt+Ctrl+Shift+P";
        assert_eq!(
            old.parse::<Shortcut>().unwrap(),
            equivalent.parse::<Shortcut>().unwrap()
        );
        registry.register(&old).unwrap();
        // 若误走注册逻辑，此次更新必须失败。
        *registry.fail_register.lock().unwrap() = Some(equivalent.into());
        assert_eq!(
            update_shortcut(&registry, &state, equivalent)
                .unwrap()
                .shortcut,
            equivalent
        );
        assert_eq!(state.store.settings().unwrap().shortcut, equivalent);
        assert!(registry.is_registered(&old));
        assert!(state.shortcut_error.lock().unwrap().is_none());

        // 启动时注册失败后，同一组合换一种写法仍应尝试恢复注册。
        registry.unregister(equivalent).unwrap();
        *registry.fail_register.lock().unwrap() = None;
        assert_eq!(
            update_shortcut(&registry, &state, &old).unwrap().shortcut,
            old
        );
        assert!(registry.is_registered(equivalent));

        // 保存失败时仍保留原配置及原有注册，不注销或重复注册组合键。
        state.store.0.lock().unwrap().execute_batch("CREATE TRIGGER reject_shortcut BEFORE UPDATE ON settings WHEN NEW.name = 'shortcut' BEGIN SELECT RAISE(FAIL, 'test'); END;").unwrap();
        assert!(update_shortcut(&registry, &state, equivalent).is_err());
        assert_eq!(state.store.settings().unwrap().shortcut, old);
        assert!(registry.is_registered(&old));
    }

    #[test]
    fn shortcut_changes_preserve_configuration_on_failures() {
        let state = AppState {
            store: Store::open(std::path::Path::new(":memory:")).unwrap(),
            credentials: Arc::new(credentials::WindowsCredentials::default()),
            requests: RequestCoordinator::default(),
            shortcut_error: Mutex::new(None),
            shortcut_update: Mutex::new(()),
        };
        let registry = FakeShortcuts::default();
        let old = state.store.settings().unwrap().shortcut;
        registry.register(&old).unwrap();
        let next = "Ctrl+Alt+Shift+Q";
        *registry.fail_register.lock().unwrap() = Some(next.into());
        assert!(update_shortcut(&registry, &state, next).is_err());
        assert!(registry.is_registered(&old));
        assert_eq!(state.store.settings().unwrap().shortcut, old);
        *registry.fail_register.lock().unwrap() = None;
        *registry.fail_unregister.lock().unwrap() = Some(old.clone());
        assert!(update_shortcut(&registry, &state, next).is_err());
        assert!(registry.is_registered(&old));
        assert!(!registry.is_registered(next));
        assert_eq!(state.store.settings().unwrap().shortcut, old);
        *registry.fail_unregister.lock().unwrap() = None;
        update_shortcut(&registry, &state, next).unwrap();
        assert!(!registry.is_registered(&old));
        assert!(registry.is_registered(next));
        assert_eq!(state.store.settings().unwrap().shortcut, next);
        // 注入数据库写失败，验证新快捷键撤销、旧快捷键恢复。
        state.store.0.lock().unwrap().execute_batch("CREATE TRIGGER reject_shortcut BEFORE UPDATE ON settings WHEN NEW.name = 'shortcut' BEGIN SELECT RAISE(FAIL, 'test'); END;").unwrap();
        assert!(update_shortcut(&registry, &state, &old).is_err());
        assert!(!registry.is_registered(&old));
        assert!(registry.is_registered(next));
        assert_eq!(state.store.settings().unwrap().shortcut, next);
        // 回滚时若新键也无法注销，必须提示；事件筛选仍只允许旧配置。
        *registry.fail_unregister.lock().unwrap() = Some(old.clone());
        let error = update_shortcut(&registry, &state, &old).unwrap_err();
        assert!(error.contains("释放失败"));
        assert!(registry.is_registered(&old));
        assert!(registry.is_registered(next));
        assert_eq!(state.store.settings().unwrap().shortcut, next);
        let received = old.parse::<Shortcut>().unwrap();
        assert!(!shortcut_is_active(next, &received));
        assert!(shortcut_is_active(&old, &received));
    }
}

#[cfg(test)]
mod ipc_tests {
    use super::*;
    use serde_json::{Value, json};
    use std::sync::atomic::AtomicBool;
    use tauri::{
        WebviewUrl, WebviewWindow, WebviewWindowBuilder,
        ipc::{CallbackFn, InvokeBody},
        test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder},
        webview::InvokeRequest,
    };

    #[derive(Default)]
    struct FakeCredentials {
        value: Mutex<Option<String>>,
        fail_read: AtomicBool,
        fail_write: AtomicBool,
        fail_delete: AtomicBool,
    }

    impl credentials::CredentialStore for FakeCredentials {
        fn save(&self, key: &str) -> Result<(), String> {
            if key.trim().is_empty() {
                return Err("请输入 API Key".into());
            }
            if self.fail_write.load(Ordering::SeqCst) {
                return Err("无法安全保存 API Key".into());
            }
            *self.value.lock().unwrap() = Some(key.trim().into());
            Ok(())
        }

        fn read(&self) -> Result<Option<String>, String> {
            if self.fail_read.load(Ordering::SeqCst) {
                return Err("无法读取安全存储中的 API Key".into());
            }
            Ok(self.value.lock().unwrap().clone())
        }

        fn delete(&self) -> Result<(), String> {
            if self.fail_delete.load(Ordering::SeqCst) {
                return Err("无法删除 API Key".into());
            }
            *self.value.lock().unwrap() = None;
            Ok(())
        }
    }

    fn invoke(
        window: &WebviewWindow<MockRuntime>,
        command: &str,
        body: Value,
        url: &str,
    ) -> Result<Value, Value> {
        get_ipc_response(
            window,
            InvokeRequest {
                cmd: command.into(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: url.parse().unwrap(),
                body: InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
            },
        )
        .map(|body| body.deserialize::<Value>().unwrap())
    }

    // 只由已验证的新建窗口站调用；通过 IPC 验证自动复制、手动复制和历史更新。
    #[cfg(debug_assertions)]
    pub(crate) fn verify_copy_in_isolated_station(
        station: &str,
        owner: windows::Win32::Foundation::HWND,
    ) {
        use clipboard_win::{Clipboard, Getter, formats, raw};
        assert!(clipboard::matches_test_station(std::ffi::OsStr::new(
            station
        )));
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        store.save_user_settings("synthetic-model", true).unwrap();
        let id = store
            .save_history("合成原文", "原始结果", "polish", "synthetic-model")
            .unwrap()
            .unwrap();
        let app = mock_builder()
            .manage(AppState {
                store,
                credentials: Arc::new(FakeCredentials::default()),
                requests: RequestCoordinator::default(),
                shortcut_error: Mutex::new(None),
                shortcut_update: Mutex::new(()),
            })
            .invoke_handler(app_command_handler![])
            .build(tauri::generate_context!())
            .unwrap();
        let window = WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
            .build()
            .unwrap();
        let url = "http://tauri.localhost/";
        // 真实工作进程只允许在已确认的独立窗口站运行，模拟运行时使用生产命令注册表。
        clipboard::set_isolated_worker(station);
        let (ticket, _) = app.state::<AppState>().requests.advance().unwrap();
        let initial = clipboard::isolated_snapshot()
            .expect("隔离工作进程快照调用失败")
            .expect("隔离剪贴板应提供有效基准");
        {
            let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
            clipboard_win::empty().unwrap();
            raw::set_string_with("用户后复制的合成文本", clipboard_win::options::NoClear).unwrap();
        }
        assert_eq!(
            invoke(
                &window,
                "auto_copy",
                json!({"ticket":ticket, "marker":initial, "text":"不应覆盖"}),
                url
            )
            .unwrap(),
            "skipped"
        );
        {
            let _guard = Clipboard::new_attempts(5).unwrap();
            let mut actual = String::new();
            formats::Unicode.read_clipboard(&mut actual).unwrap();
            assert_eq!(actual, "用户后复制的合成文本");
        }
        let current = clipboard::isolated_snapshot()
            .expect("隔离工作进程快照调用失败")
            .expect("变更后的隔离文本应提供有效基准");
        assert_eq!(
            invoke(
                &window,
                "auto_copy",
                json!({"ticket":ticket, "marker":current, "text":"自动复制的合成结果"}),
                url
            )
            .unwrap(),
            "copied"
        );
        {
            let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
            let mut actual = String::new();
            formats::Unicode.read_clipboard(&mut actual).unwrap();
            assert_eq!(actual, "自动复制的合成结果");
            // 后续手动复制用例从固定基准开始，且只重置隔离剪贴板。
            clipboard_win::empty().unwrap();
            raw::set_string_with("原始测试文本", clipboard_win::options::NoClear).unwrap();
        }
        println!("隔离窗口站中，IPC 自动复制及变化后跳过通过");
        assert!(
            invoke(
                &window,
                "copy_result",
                json!({"text":"", "historyId":id}),
                url
            )
            .is_err()
        );
        assert_eq!(
            invoke(&window, "list_history", json!({}), url).unwrap()["items"][0]["result"],
            "原始结果"
        );
        {
            // 空结果被拒绝后，隔离剪贴板和历史都必须保持原样。
            let _guard = Clipboard::new_attempts(5).unwrap();
            let mut actual = String::new();
            formats::Unicode.read_clipboard(&mut actual).unwrap();
            assert_eq!(actual, "原始测试文本");
        }
        let result = invoke(
            &window,
            "copy_result",
            json!({"text":"编辑后的合成结果", "historyId":id}),
            url,
        )
        .unwrap();
        assert_eq!(result["history_warning"], Value::Null);
        {
            let _guard = Clipboard::new_attempts(5).unwrap();
            let mut actual = String::new();
            formats::Unicode.read_clipboard(&mut actual).unwrap();
            assert_eq!(actual, "编辑后的合成结果");
        }
        assert_eq!(
            invoke(&window, "list_history", json!({}), url).unwrap()["items"][0]["result"],
            "编辑后的合成结果"
        );
        println!("隔离窗口站中，真实 IPC 手动复制和历史更新通过");
    }

    #[test]
    fn navigation_allows_only_app_origin_and_development_server() {
        for url in [
            "http://tauri.localhost/",
            "tauri://localhost/index.html",
            "about:blank",
        ] {
            assert!(allowed_navigation(&url.parse().unwrap(), false), "{url}");
        }
        for url in [
            "https://example.com/",
            "http://tauri.localhost.example.com/",
            "http://localhost:1420/",
            "file:///C:/private.txt",
            "javascript:alert(1)",
        ] {
            assert!(!allowed_navigation(&url.parse().unwrap(), false), "{url}");
        }
        assert!(allowed_navigation(
            &"http://localhost:1420/".parse().unwrap(),
            true
        ));
        assert!(!allowed_navigation(
            &"http://localhost:1421/".parse().unwrap(),
            true
        ));
        assert!(!allowed_navigation(
            &"http://user@tauri.localhost/".parse().unwrap(),
            true
        ));
    }

    #[test]
    fn tauri_ipc_accepts_local_arguments_and_rejects_stale_or_remote_commands() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "promptly-ipc-test-{}-{unique}.sqlite3",
            std::process::id()
        ));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _cleanup = Cleanup(path.clone());
        let credentials = Arc::new(FakeCredentials::default());
        let state = AppState {
            store: Store::open(&path).unwrap(),
            credentials: credentials.clone(),
            requests: RequestCoordinator::default(),
            shortcut_error: Mutex::new(None),
            shortcut_update: Mutex::new(()),
        };
        let app = mock_builder()
            .manage(state)
            .invoke_handler(app_command_handler![])
            .build(tauri::generate_context!())
            .unwrap();
        let window = WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
            .build()
            .unwrap();
        let local = "http://tauri.localhost/";
        let session = invoke(&window, "register_editor", json!({}), local)
            .unwrap()
            .as_u64()
            .unwrap();
        invoke(
            &window,
            "note_editor_edit",
            json!({"session":session,"revision":2,"resultRevision":4}),
            local,
        )
        .unwrap();
        invoke(
            &window,
            "note_editor_edit",
            json!({"session":session,"revision":1,"resultRevision":3}),
            local,
        )
        .unwrap();
        let settings = invoke(
            &window,
            "save_settings",
            json!({"model":"test-model", "historyEnabled":true}),
            local,
        )
        .unwrap();
        assert_eq!(settings["model"], "test-model");
        assert_eq!(settings["history_enabled"], true);
        assert_eq!(
            invoke(&window, "list_history", json!({}), local).unwrap()["items"],
            json!([])
        );
        let history_id = app
            .state::<AppState>()
            .store
            .save_history("原文", "生成的结果", "polish", "test-model")
            .unwrap()
            .unwrap();
        // 模拟复制的成功和失败，不访问交互桌面的剪贴板。
        assert!(
            finish_manual_copy(
                &app.state::<AppState>().store,
                Some(history_id),
                "编辑后",
                Err("复制失败")
            )
            .is_err()
        );
        assert_eq!(
            app.state::<AppState>().store.list_history().unwrap()[0].result,
            "生成的结果"
        );
        assert!(
            finish_manual_copy(
                &app.state::<AppState>().store,
                Some(history_id),
                "编辑后",
                Ok(())
            )
            .unwrap()
            .history_warning
            .is_none()
        );
        assert_eq!(
            invoke(&window, "list_history", json!({}), local).unwrap()["items"][0]["result"],
            "编辑后"
        );
        let page = invoke(
            &window,
            "list_history",
            json!({"query":"编辑", "beforeId":history_id+1}),
            local,
        )
        .unwrap();
        assert_eq!(page["items"][0]["id"], history_id);
        assert_eq!(page["items"][0]["questions"], json!([]));
        assert_eq!(page["next_before"], Value::Null);
        assert_eq!(
            invoke(
                &window,
                "list_history",
                json!({"beforeId":history_id}),
                local
            )
            .unwrap()["items"],
            json!([])
        );
        invoke(&window, "delete_history", json!({"id":history_id}), local).unwrap();
        assert_eq!(
            invoke(&window, "list_history", json!({}), local).unwrap()["items"],
            json!([])
        );
        app.state::<AppState>()
            .store
            .save_history("另一条原文", "另一条结果", "concise", "test-model")
            .unwrap();
        invoke(&window, "delete_history", json!({"id":null}), local).unwrap();
        assert_eq!(
            invoke(&window, "list_history", json!({}), local).unwrap()["items"],
            json!([])
        );
        let (ticket, revision) = app.state::<AppState>().requests.advance().unwrap();
        assert!(app.state::<AppState>().requests.publish(
            revision,
            ticket,
            Ok(capture::Captured {
                text: "合成的预复制原文".into(),
                source: "剪贴板".into(),
                clipboard_marker: None,
            })
        ));
        let delivered = invoke(&window, "take_capture", json!({}), local).unwrap();
        assert_eq!(delivered["text"], "合成的预复制原文");
        assert_eq!(delivered["source"], "剪贴板");
        assert_eq!(delivered["ticket"], ticket);
        assert_eq!(
            delivered["editor_baseline"],
            json!({"session":session,"revision":2,"result_revision":4})
        );
        let start = invoke(
            &window,
            "begin_operation",
            json!({"fromCapture":true,"clipboardMarker":null,"captureTicket":ticket}),
            local,
        )
        .unwrap();
        assert_eq!(start["ticket"], ticket);
        invoke(&window, "cancel_operation", json!({}), local).unwrap();
        assert_eq!(
            invoke(
                &window,
                "auto_copy",
                json!({"ticket":ticket,"marker":null,"text":"合成结果"}),
                local
            )
            .unwrap(),
            "skipped"
        );
        assert!(
            invoke(
                &window,
                "optimize",
                json!({"ticket":ticket,"original":"合成原文","mode":"polish"}),
                local
            )
            .is_err()
        );
        assert!(
            invoke(
                &window,
                "copy_result",
                json!({"text":"","historyId":null}),
                local
            )
            .is_err()
        );
        assert!(invoke(&window, "save_key", json!({"key":""}), local).is_err());
        // 仅使用合成密钥，检查 IPC 返回值和普通数据库不泄露密钥。
        let secret = "synthetic-secret-for-ipc-test";
        invoke(&window, "save_key", json!({"key":secret}), local).unwrap();
        let public = invoke(&window, "get_settings", json!({}), local).unwrap();
        assert_eq!(public["key_configured"], true);
        assert!(!public.to_string().contains(secret));
        assert!(
            !std::fs::read(&path)
                .unwrap()
                .windows(secret.len())
                .any(|w| w == secret.as_bytes())
        );
        invoke(
            &window,
            "save_key",
            json!({"key":"updated-synthetic-key"}),
            local,
        )
        .unwrap();
        assert_eq!(
            credentials.value.lock().unwrap().as_deref(),
            Some("updated-synthetic-key")
        );
        credentials.fail_write.store(true, Ordering::SeqCst);
        let error = invoke(&window, "save_key", json!({"key":secret}), local).unwrap_err();
        assert!(!error.to_string().contains(secret));
        assert_eq!(
            credentials.value.lock().unwrap().as_deref(),
            Some("updated-synthetic-key")
        );
        credentials.fail_write.store(false, Ordering::SeqCst);
        credentials.fail_read.store(true, Ordering::SeqCst);
        assert!(invoke(&window, "get_settings", json!({}), local).is_err());
        credentials.fail_read.store(false, Ordering::SeqCst);
        credentials.fail_delete.store(true, Ordering::SeqCst);
        assert!(invoke(&window, "delete_key", json!({}), local).is_err());
        assert!(credentials.value.lock().unwrap().is_some());
        credentials.fail_delete.store(false, Ordering::SeqCst);
        invoke(&window, "delete_key", json!({}), local).unwrap();
        assert_eq!(
            invoke(&window, "get_settings", json!({}), local).unwrap()["key_configured"],
            false
        );
        // 使用有效票据验证缺少 Key 或模型时在发送网络请求前失败。
        let (valid_ticket, _) = app.state::<AppState>().requests.advance().unwrap();
        let arguments = json!({"ticket":valid_ticket,"original":"合成原文","mode":"polish"});
        let error = invoke(&window, "optimize", arguments.clone(), local).unwrap_err();
        assert!(error.to_string().contains("请先配置 OpenAI API Key"));
        invoke(&window, "save_key", json!({"key":secret}), local).unwrap();
        invoke(
            &window,
            "save_settings",
            json!({"model":"", "historyEnabled":true}),
            local,
        )
        .unwrap();
        let error = invoke(&window, "optimize", arguments, local).unwrap_err();
        assert!(error.to_string().contains("请先在设置中选择模型"));
        // 保持后续远程来源校验使用的既有配置。
        invoke(
            &window,
            "save_settings",
            json!({"model":"test-model", "historyEnabled":true}),
            local,
        )
        .unwrap();
        assert!(
            invoke(
                &window,
                "begin_operation",
                json!({"fromCapture":true,"clipboardMarker":null,"captureTicket":ticket}),
                local
            )
            .is_err()
        );
        assert!(invoke(&window, "read_secret", json!({}), local).is_err());
        assert!(
            invoke(
                &window,
                "save_settings",
                json!({"model":"remote-change", "historyEnabled":false}),
                "https://example.invalid/"
            )
            .is_err()
        );
        assert_eq!(
            app.state::<AppState>().store.settings().unwrap().model,
            "test-model"
        );
    }
}

#[derive(Serialize)]
struct PublicSettings {
    settings: Settings,
    key_configured: bool,
    shortcut_error: Option<String>,
}

#[derive(Serialize)]
struct Delivered {
    optimized_text: String,
    questions: Vec<String>,
    history_id: Option<i64>,
    history_warning: Option<String>,
}

#[derive(Serialize)]
struct CopyFeedback {
    history_warning: Option<String>,
}

#[derive(Serialize)]
struct OperationStart {
    ticket: u64,
    clipboard_marker: Option<clipboard::Marker>,
}

/// 返回普通设置和凭据状态；绝不将已保存的 Key 交给前端。
#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Result<PublicSettings, String> {
    Ok(PublicSettings {
        settings: state.store.settings()?,
        key_configured: state.credentials.read()?.is_some(),
        shortcut_error: state
            .shortcut_error
            .lock()
            .map_err(|_| "快捷键状态不可用")?
            .clone(),
    })
}

/// 读取一次快捷键捕获结果；成功后从内存槽清除，避免重复处理。
#[tauri::command]
fn take_capture(state: State<'_, AppState>) -> Result<Option<CaptureDelivery>, String> {
    state.requests.take()
}

/// 注册当前编辑页，只同步会话标识，不传递用户文本。
#[tauri::command]
fn register_editor(state: State<'_, AppState>) -> Result<u64, String> {
    state.requests.register_editor()
}

/// 同步手动编辑版本；异步乱序和旧页面通知不会回退当前版本。
#[tauri::command]
fn note_editor_edit(
    state: State<'_, AppState>,
    session: u64,
    revision: u64,
    result_revision: u64,
) -> Result<(), String> {
    state
        .requests
        .note_editor_edit(session, revision, result_revision)
}

/// 替换全局快捷键；若新快捷键冲突，保持旧快捷键和配置不变。
#[tauri::command]
fn save_shortcut(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    shortcut: String,
) -> Result<Settings, String> {
    update_shortcut(&app, &state, &shortcut)
}

// 包装系统注册操作，便于在不注册用户全局快捷键的情况下测试回滚。
trait ShortcutRegistry {
    fn is_registered(&self, shortcut: &str) -> bool;
    fn register(&self, shortcut: &str) -> Result<(), ()>;
    fn unregister(&self, shortcut: &str) -> Result<(), ()>;
}

impl ShortcutRegistry for tauri::AppHandle {
    fn is_registered(&self, shortcut: &str) -> bool {
        self.global_shortcut().is_registered(shortcut)
    }
    fn register(&self, shortcut: &str) -> Result<(), ()> {
        self.global_shortcut().register(shortcut).map_err(|_| ())
    }
    fn unregister(&self, shortcut: &str) -> Result<(), ()> {
        self.global_shortcut().unregister(shortcut).map_err(|_| ())
    }
}

fn update_shortcut(
    registry: &impl ShortcutRegistry,
    state: &AppState,
    shortcut: &str,
) -> Result<Settings, String> {
    let _guard = state
        .shortcut_update
        .lock()
        .map_err(|_| "快捷键设置暂时不可用")?;
    let mut settings = state.store.settings()?;
    let next = shortcut.trim();
    if next.is_empty() {
        return Err("请输入快捷键".into());
    }
    // 不同书写顺序可能对应同一个系统组合键，不能重复注册后再注销原键。
    let same_shortcut = next == settings.shortcut
        || matches!(
            (next.parse::<Shortcut>(), settings.shortcut.parse::<Shortcut>()),
            (Ok(left), Ok(right)) if left == right
        );
    if same_shortcut {
        if !registry.is_registered(&settings.shortcut) {
            registry
                .register(next)
                .map_err(|_| "快捷键无效或已被其他应用占用")?;
        }
        if next != settings.shortcut {
            state.store.save_shortcut(next)?;
            settings.shortcut = next.into();
        }
        if let Ok(mut status) = state.shortcut_error.lock() {
            *status = None;
        }
        return Ok(settings);
    }
    registry
        .register(next)
        .map_err(|_| "快捷键无效或已被其他应用占用")?;
    let had_old = registry.is_registered(settings.shortcut.as_str());
    if had_old && registry.unregister(settings.shortcut.as_str()).is_err() {
        if registry.unregister(next).is_err() {
            if let Ok(mut status) = state.shortcut_error.lock() {
                *status = Some("快捷键释放失败，请退出并重启应用".into());
            }
            return Err("原快捷键仍可用，但新快捷键释放失败，请退出并重启应用".into());
        }
        return Err("无法替换原快捷键，已保留原设置".into());
    }
    let old = settings.shortcut.clone();
    settings.shortcut = next.to_string();
    if let Err(error) = state.store.save_shortcut(&settings.shortcut) {
        let new_released = registry.unregister(next).is_ok();
        let old_restored = !had_old || registry.register(old.as_str()).is_ok();
        if !old_restored && !new_released {
            if let Ok(mut status) = state.shortcut_error.lock() {
                *status = Some("快捷键恢复和释放失败，请退出并重启应用".into());
            }
            return Err("设置保存失败，原快捷键恢复及新快捷键释放均失败，请退出并重启应用".into());
        }
        if !old_restored {
            if let Ok(mut status) = state.shortcut_error.lock() {
                *status = Some("快捷键恢复失败，请重新设置".into());
            }
            return Err("设置保存失败，原快捷键恢复失败，请重新设置".into());
        }
        if !new_released {
            if let Ok(mut status) = state.shortcut_error.lock() {
                *status = Some("快捷键释放失败，请退出并重启应用".into());
            }
            return Err("设置保存失败，新快捷键释放失败，请退出并重启应用".into());
        }
        return Err(error);
    }
    if let Ok(mut status) = state.shortcut_error.lock() {
        *status = None;
    }
    Ok(settings)
}

/// 保存模型和历史选项，快捷键的运行时注册由专用接口处理。
#[tauri::command]
fn save_settings(
    state: State<'_, AppState>,
    model: String,
    history_enabled: bool,
) -> Result<Settings, String> {
    state
        .store
        .save_user_settings(model.trim(), history_enabled)?;
    state.store.settings()
}

/// 将用户刚输入的密钥送入系统凭据存储。
#[tauri::command]
fn save_key(state: State<'_, AppState>, key: String) -> Result<(), String> {
    state.credentials.save(&key)
}

/// 删除本应用保存的密钥。
#[tauri::command]
fn delete_key(state: State<'_, AppState>) -> Result<(), String> {
    state.credentials.delete()
}

/// 为新请求分配版本号；原有请求随后返回时不得保存结果。
#[tauri::command]
async fn begin_operation(
    state: State<'_, AppState>,
    from_capture: bool,
    clipboard_marker: Option<clipboard::Marker>,
    capture_ticket: Option<u64>,
) -> Result<OperationStart, String> {
    // 快捷键在启动采集时已经分配票据；旧采集不能通过重新分配票据复活。
    let ticket = if from_capture {
        let ticket = capture_ticket.ok_or("捕获请求已失效")?;
        if !state.requests.revision.is_current(ticket)? {
            return Err("请求已取消或被新请求取代".into());
        }
        ticket
    } else {
        state.requests.start(&state.store)?.0
    };
    // 手动请求建立新基准；快捷键请求沿用捕获时的基准，不得悄悄重置。
    let marker = if from_capture {
        clipboard_marker
    } else {
        tauri::async_runtime::spawn_blocking(clipboard::snapshot)
            .await
            .ok()
            .flatten()
    };
    if !state.requests.revision.is_current(ticket)? {
        return Err("请求已取消或被新请求取代".into());
    }
    Ok(OperationStart {
        ticket,
        clipboard_marker: marker,
    })
}

/// 取消当前请求的后续副作用，不承诺撤回服务端已收到的数据。
#[tauri::command]
fn cancel_operation(state: State<'_, AppState>) -> Result<(), String> {
    state.requests.advance()?;
    Ok(())
}

/// 发起单次优化，并仅在请求仍为当前版本时保存历史。
#[tauri::command]
async fn optimize(
    state: State<'_, AppState>,
    ticket: u64,
    original: String,
    mode: String,
) -> Result<Delivered, String> {
    // 请求排队期间若已被取消，就不再读取凭据或向服务端发送文本。
    let permit = state.requests.history_permit(ticket)?;
    let settings = state.store.settings()?;
    let key = state.credentials.read()?.ok_or("请先配置 OpenAI API Key")?;
    let result = state
        .requests
        .revision
        .run(ticket, async {
            #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
            if std::env::var_os("PROMPTLY_PRIVATE_APP_DESKTOP").is_some() {
                return private_app_test::synthetic_result(&settings.model, &original, &mode);
            }
            model::optimize(&key, &settings.model, &original, &mode).await
        })
        .await?;
    // 请求返回和最终提交之间也可能发生取消，必须继续在版本锁内核对。
    let (history_id, history_warning) = state
        .requests
        .revision
        .if_current(ticket, || {
            Ok(
                match state.store.save_generation(
                    permit,
                    &original,
                    &result.optimized_text,
                    &mode,
                    &settings.model,
                    &result.questions,
                ) {
                    Ok(id) => (id, None),
                    Err(error) => (None, Some(error)),
                },
            )
        })?
        .ok_or("请求已取消或被新请求取代")?;
    Ok(Delivered {
        optimized_text: result.optimized_text,
        questions: result.questions,
        history_id,
        history_warning,
    })
}

/// 显式复制用户当前选择的结果；只在操作成功后更新历史。
#[tauri::command]
async fn copy_result(
    state: State<'_, AppState>,
    text: String,
    history_id: Option<i64>,
) -> Result<CopyFeedback, String> {
    #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
    if std::env::var_os("PROMPTLY_PRIVATE_APP_DESKTOP").is_some() {
        return Err("测试环境禁止复制".into());
    }
    clipboard::validate_output(&text)?;
    let copied_text = text.clone();
    // 系统剪贴板可能被其他进程占用，放到后台执行，避免阻塞桌面事件循环。
    let copy_outcome =
        tauri::async_runtime::spawn_blocking(move || clipboard::copy_explicitly(&copied_text))
            .await
            .map_err(|_| "复制失败，请重试")?;
    finish_manual_copy(&state.store, history_id, &text, copy_outcome)
}

// 复制和历史更新必须保持先后顺序；复制失败时不得把未交付的编辑写入历史。
fn finish_manual_copy(
    store: &Store,
    history_id: Option<i64>,
    text: &str,
    copy_outcome: Result<(), &str>,
) -> Result<CopyFeedback, String> {
    copy_outcome.map_err(String::from)?;
    let history_warning = history_id.and_then(|id| store.update_history(id, text).err());
    Ok(CopyFeedback { history_warning })
}

/// 使用隔离进程在剪贴板锁内复核基准；不确定时只返回未复制。
#[tauri::command]
async fn auto_copy(
    state: State<'_, AppState>,
    ticket: u64,
    marker: Option<clipboard::Marker>,
    text: String,
) -> Result<String, String> {
    let Some(marker) = marker else {
        return Ok("skipped".into());
    };
    // 锁住请求版本直到提交或跳过，避免旧请求在新请求之后覆盖剪贴板。
    let copied = state
        .requests
        .revision
        .if_current(ticket, || clipboard::copy_if_unchanged(marker, text))?
        .unwrap_or(false);
    Ok(if copied { "copied" } else { "skipped" }.into())
}

/// 将可能扫描较多历史的检索放到后台，避免占用窗口消息循环。
#[tauri::command]
async fn list_history<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    query: Option<String>,
    before_id: Option<i64>,
) -> Result<HistoryPage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<AppState>()
            .store
            .history_page(query.as_deref().unwrap_or_default(), before_id)
    })
    .await
    .map_err(|_| "无法读取历史记录")?
}

/// 删除指定记录或清空本地历史。
#[tauri::command]
fn delete_history(state: State<'_, AppState>, id: Option<i64>) -> Result<(), String> {
    state.store.delete_history(id)
}

/// 启动本地窗口和受限 IPC，数据目录由系统提供。
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
    let test_root = match private_app_test::root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    #[cfg(not(all(debug_assertions, feature = "private-desktop-test")))]
    let test_root: Option<std::path::PathBuf> = None;
    let testing = test_root.is_some();
    let builder = tauri::Builder::default();
    #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
    let builder = if testing {
        // 测试桌面校验通过后，才在本地页面加载完成时检查真实 IPC 权限。
        builder.on_page_load(|webview, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished
                && allowed_navigation(payload.url(), true)
            {
                let _ = webview.eval(private_app_test::IPC_PROBE_JS);
            }
        })
    } else {
        builder
    };
    builder
        .plugin(
            tauri::plugin::Builder::<tauri::Wry, ()>::new("navigation-guard")
                .on_navigation(|_, url| allowed_navigation(url, cfg!(debug_assertions)))
                .build(),
        )
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    // 测试桌面只验证注册，不响应按键或触碰共享剪贴板。
                    if testing {
                        return;
                    }
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    // 即使系统注销失败，未持久化的快捷键也不得触发文本采集。
                    let active = app
                        .state::<AppState>()
                        .store
                        .settings()
                        .ok()
                        .is_some_and(|settings| shortcut_is_active(&settings.shortcut, shortcut));
                    if !active {
                        return;
                    }
                    // 在显示本应用之前记录目标，避免浮窗抢占焦点后读错控件。
                    let hwnd = capture::foreground_window();
                    let sequence = capture::clipboard_sequence();
                    let handle = app.clone();
                    let state = app.state::<AppState>();
                    let Ok((ticket, revision)) = state.requests.start(&state.store) else {
                        return;
                    };
                    // 先通知界面记录原文编辑版本，采集期间的新输入不能被迟到结果覆盖。
                    let _ = app.emit("promptly-capture-start", ticket);
                    std::thread::spawn(move || {
                        let value = capture::capture(hwnd, sequence, true, || {
                            handle
                                .state::<AppState>()
                                .requests
                                .capture_revision
                                .load(Ordering::SeqCst)
                                != revision
                        });
                        let state = handle.state::<AppState>();
                        if !state.requests.publish(revision, ticket, value) {
                            return;
                        }
                        if let Some(window) = handle.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.set_focus();
                        }
                        // 结果通知携带票据，以便界面在开始通知丢失时仍可释放旧请求。
                        let _ = handle.emit("promptly-capture", ticket);
                    });
                })
                .build(),
        )
        .setup(move |app| {
            let directory = if let Some(root) = &test_root {
                root.join("app")
            } else {
                app.path().app_data_dir()?
            };
            std::fs::create_dir_all(&directory)?;
            let store =
                Store::open(&directory.join("promptly.sqlite3")).map_err(std::io::Error::other)?;
            #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
            if testing && std::env::var_os("PROMPTLY_PRIVATE_APP_RESTART").is_none() {
                store
                    .save_shortcut("Ctrl+Alt+Shift+F24")
                    .map_err(std::io::Error::other)?;
            }
            let shortcut = store.settings().map_err(std::io::Error::other)?.shortcut;
            #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
            let credentials: Arc<dyn credentials::CredentialStore> = if testing {
                Arc::new(private_app_test::TestCredentials::default())
            } else {
                Arc::new(credentials::WindowsCredentials::default())
            };
            #[cfg(not(all(debug_assertions, feature = "private-desktop-test")))]
            let credentials: Arc<dyn credentials::CredentialStore> =
                Arc::new(credentials::WindowsCredentials::default());
            app.manage(AppState {
                store,
                credentials,
                requests: RequestCoordinator::default(),
                shortcut_error: Mutex::new(None),
                shortcut_update: Mutex::new(()),
            });
            #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
            if testing {
                // 只在已校验的隔离窗口使用固定原文；不读取系统剪贴板或前台窗口。
                let handle = app.handle().clone();
                app.listen("promptly-private-trigger", move |_| {
                    let state = handle.state::<AppState>();
                    let Ok((ticket, revision)) = state.requests.start(&state.store) else {
                        return;
                    };
                    let _ = handle.emit("promptly-capture-start", ticket);
                    let captured = capture::Captured {
                        text: "隔离采集：保留用户原意。".into(),
                        source: "剪贴板".into(),
                        clipboard_marker: None,
                    };
                    if state.requests.publish(revision, ticket, Ok(captured)) {
                        let _ = handle.emit("promptly-capture", ticket);
                    }
                });
            }
            let registration = app.global_shortcut().register(shortcut.as_str());
            #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
            private_app_test::checkpoint(
                &test_root,
                if registration.is_ok() {
                    "shortcut-ok"
                } else {
                    "shortcut-failed"
                },
            );
            if registration.is_err()
                && let Ok(mut status) = app.state::<AppState>().shortcut_error.lock()
            {
                *status = Some("快捷键注册失败，请在设置中修改".into());
            }
            // 不在用户托盘插入测试图标；真实托盘仍需单独验收。
            if testing {
                return Ok(());
            }
            let open =
                tauri::menu::MenuItem::with_id(app, "open", "打开 Promptly", true, None::<&str>)?;
            let quit = tauri::menu::MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let menu = tauri::menu::Menu::with_items(app, &[&open, &quit])?;
            let mut tray = tauri::tray::TrayIconBuilder::new()
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => {
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.set_focus();
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // 关闭仅隐藏窗口；同步取消请求以阻止迟到结果写入历史。
                api.prevent_close();
                let state = window.state::<AppState>();
                let _ = state.requests.advance();
                let _ = window.emit("promptly-cancel", ());
                let _ = window.hide();
            }
        })
        .invoke_handler(app_command_handler![save_shortcut])
        .run(tauri::generate_context!())
        .expect("启动 Promptly 失败");
}
