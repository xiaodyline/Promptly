mod capture;
mod clipboard;
mod credentials;
mod generation;
mod model;
mod popup;
#[cfg(all(debug_assertions, feature = "private-desktop-test"))]
mod private_app_test;
mod shortcuts;
mod store;

use generation::GenerationGate;
use model::{Effort, Provider};
use serde::Serialize;
use shortcuts::{register_configured, shortcut_is_active, update_shortcut};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use store::{HistoryEdit, HistoryPage, HistoryPermit, Settings, Store};
#[cfg(all(debug_assertions, feature = "private-desktop-test"))]
use tauri::Listener;
use tauri::{Emitter, Manager, State};
use tauri_plugin_global_shortcut::ShortcutState;

// 通用 IPC 命令由真实应用和模拟运行时共用，避免测试遗漏发布版的注册差异。
// 快捷键和划词窗口命令依赖 Wry，在真实窗口测试中单独验证。
macro_rules! app_command_handler {
    ($($extra:path),* $(,)?) => {{
        restrict_commands(tauri::generate_handler![
            get_settings,
            save_settings,
            set_history_enabled,
            history_count,
            protect_input,
            test_connection,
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
        ])
    }};
}

/// 自定义命令由应用自行区分窗口，浮窗只可操作自己的选区与显式复制。
fn restrict_commands<R: tauri::Runtime>(
    handler: impl Fn(tauri::ipc::Invoke<R>) -> bool,
) -> impl Fn(tauri::ipc::Invoke<R>) -> bool {
    move |invoke| {
        if !popup::allows(
            invoke.message.webview_ref().label(),
            invoke.message.command(),
        ) {
            invoke.resolver.reject("此窗口无权执行该操作");
            return true;
        }
        handler(invoke)
    }
}

// 所有窗口仅允许应用自身页面，开发构建额外允许配置的 Vite 地址。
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
    deepseek: Arc<dyn credentials::CredentialStore>,
    requests: RequestCoordinator,
    shortcut_error: Mutex<Option<String>>,
    shortcut_update: Mutex<()>,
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
    failed: Option<RetryIdentity>,
    delivery: Option<Result<CaptureDelivery, String>>,
    editor: Option<EditorRevision>,
    capture_editor: Option<EditorRevision>,
    editor_session_counter: u64,
    history_permit: Option<HistoryPermit>,
}

/// 只保留上一轮失败输入的摘要以校验重试，不按内容复用结果。
#[derive(PartialEq)]
struct RetryIdentity {
    ticket: u64,
    provider: Provider,
    mode: String,
    digest: [u8; 32],
}

impl RetryIdentity {
    fn new(ticket: u64, provider: Provider, original: &str, mode: &str) -> Self {
        use sha2::{Digest, Sha256};
        Self {
            ticket,
            provider,
            mode: mode.into(),
            digest: Sha256::digest(original.as_bytes()).into(),
        }
    }
}

/// 在同一锁内管理采集版本和待交付结果，避免被新操作取代的采集重新出现。
#[derive(Default)]
struct RequestCoordinator {
    revision: GenerationGate,
    capture_revision: AtomicU64,
    pending: Mutex<PendingCapture>,
}

impl RequestCoordinator {
    /// 重试只能消费紧邻的失败轮次。切换提供商或编辑后必须重新明确提交。
    fn check_retry(&self, current: &RetryIdentity, retry: bool) -> Result<(), String> {
        let mut pending = self.pending.lock().map_err(|_| "请求状态不可用")?;
        if !self.revision.is_current(current.ticket)? {
            return Err("请求已取消或被新请求取代".into());
        }
        let previous = pending.failed.take();
        if retry
            && !previous.is_some_and(|mut failed| {
                failed.ticket = failed.ticket.wrapping_add(1);
                failed == *current
            })
        {
            return Err("输入或服务已更改，请重新生成".into());
        }
        Ok(())
    }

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
    fn explicit_retry_cannot_change_provider_mode_input_or_generation() {
        for (provider, text, mode, skip, valid) in [
            (Provider::OpenAI, "甲", "concise", false, true),
            (Provider::DeepSeek, "甲", "concise", false, false),
            (Provider::OpenAI, "乙", "concise", false, false),
            (Provider::OpenAI, "甲", "enhance", false, false),
            (Provider::OpenAI, "甲", "concise", true, false),
        ] {
            let requests = RequestCoordinator::default();
            let (first, _) = requests.advance().unwrap();
            requests.pending.lock().unwrap().failed =
                Some(RetryIdentity::new(first, Provider::OpenAI, "甲", "concise"));
            if skip {
                requests.advance().unwrap();
            }
            let (next, _) = requests.advance().unwrap();
            let input = RetryIdentity::new(next, provider, text, mode);
            assert_eq!(requests.check_retry(&input, true).is_ok(), valid);
            assert!(requests.check_retry(&input, true).is_err());
        }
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
        store.save_user_settings("gpt-6-luna", true).unwrap();
        let requests = RequestCoordinator::default();
        let (old_ticket, _) = requests.advance().unwrap();
        requests.advance().unwrap();
        let copies = AtomicUsize::new(0);
        let outcome = requests
            .revision
            .if_current(old_ticket, || {
                store.save_history("旧原文", "旧结果", "polish", "gpt-6-luna")?;
                copies.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .unwrap();
        assert!(outcome.is_none());
        assert!(store.list_history().unwrap().is_empty());
        assert_eq!(copies.load(Ordering::SeqCst), 0);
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
            .save_history("合成原文", "原始结果", "enhance", "synthetic-model")
            .unwrap()
            .unwrap();
        let app = mock_builder()
            .manage(AppState {
                store,
                credentials: Arc::new(FakeCredentials::default()),
                deepseek: Arc::new(FakeCredentials::default()),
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
        // 模拟 IPC 使用阻塞接收。让调用线程等待响应，所有者线程持续处理跨进程剪贴板消息。
        // 仅用于已通过窗口站校验的测试，避免工作进程清空剪贴板时双方互相等待。
        let invoke_with_messages = |command: &str, body: Value| {
            use windows::Win32::UI::WindowsAndMessaging::{
                DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW,
                QS_ALLINPUT, TranslateMessage,
            };
            std::thread::scope(|threads| {
                let work = threads.spawn(|| invoke(&window, command, body, url));
                while !work.is_finished() {
                    // 只分派当前隔离桌面、本线程创建的测试窗口消息。
                    unsafe {
                        let _ = MsgWaitForMultipleObjects(None, false, 10, QS_ALLINPUT);
                        let mut message = MSG::default();
                        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                            let _ = TranslateMessage(&message);
                            let _ = DispatchMessageW(&message);
                        }
                    }
                }
                work.join().unwrap()
            })
        };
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
            invoke_with_messages(
                "auto_copy",
                json!({"ticket":ticket, "marker":initial, "text":"不应覆盖"})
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
            invoke_with_messages(
                "auto_copy",
                json!({"ticket":ticket, "marker":current, "text":"自动复制的合成结果"})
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
        assert!(invoke_with_messages("copy_result", json!({"text":"", "historyId":id})).is_err());
        assert_eq!(
            invoke_with_messages("list_history", json!({})).unwrap()["items"][0]["result"],
            "原始结果"
        );
        {
            // 空结果被拒绝后，隔离剪贴板和历史都必须保持原样。
            let _guard = Clipboard::new_attempts(5).unwrap();
            let mut actual = String::new();
            formats::Unicode.read_clipboard(&mut actual).unwrap();
            assert_eq!(actual, "原始测试文本");
        }
        let result = invoke_with_messages(
            "copy_result",
            json!({"text":"编辑后的合成结果", "historyId":id}),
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
            invoke_with_messages("list_history", json!({})).unwrap()["items"][0]["result"],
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
    fn manual_copy_cannot_write_back_after_history_permission_changes() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        store.save_user_settings("test", true).unwrap();
        let id = store
            .save_history("原文", "正文", "enhance", "test")
            .unwrap()
            .unwrap();
        for starts_enabled in [false, true] {
            store.save_user_settings("test", starts_enabled).unwrap();
            // 用固定的复制结果模拟剪贴板被占用期间用户切换历史开关。
            let edit = store.begin_edit(Some(id));
            if starts_enabled {
                store.save_user_settings("test", false).unwrap();
            }
            store.save_user_settings("test", true).unwrap();
            let copied = finish_manual_copy(&store, edit, "未授权的修改", Ok(())).unwrap();
            assert!(copied.history_warning.is_none());
            assert_eq!(store.list_history().unwrap()[0].result, "正文");
        }
        // 数据库不可用时仍按剪贴板的实际结果反馈，不能诱导用户重复复制。
        let warning = finish_manual_copy(&store, Err("无法读取历史设置".into()), "正文", Ok(()))
            .unwrap()
            .history_warning;
        assert_eq!(warning.as_deref(), Some("无法读取历史设置"));
        assert!(store.begin_edit(None).unwrap().is_none());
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
            deepseek: Arc::new(FakeCredentials::default()),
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
        invoke(
            &window,
            "set_history_enabled",
            json!({"enabled":true}),
            local,
        )
        .unwrap();
        let settings = invoke(
            &window,
            "save_settings",
            json!({"model":"gpt-6-luna", "historyEnabled":true}),
            local,
        )
        .unwrap();
        assert_eq!(settings["model"], "gpt-6-luna");
        assert_eq!(settings["history_enabled"], true);
        assert_eq!(
            invoke(&window, "list_history", json!({}), local).unwrap()["items"],
            json!([])
        );
        let history_id = app
            .state::<AppState>()
            .store
            .save_history("原文", "生成的结果", "enhance", "gpt-6-luna")
            .unwrap()
            .unwrap();
        // 模拟复制的成功和失败，不访问交互桌面的剪贴板。
        assert!(
            finish_manual_copy(
                &app.state::<AppState>().store,
                app.state::<AppState>().store.begin_edit(Some(history_id)),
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
                app.state::<AppState>().store.begin_edit(Some(history_id)),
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
        // 缺失参数、空编号或相互矛盾的操作范围均不得影响已有记录。
        for invalid in [
            json!({}),
            json!({"id":null}),
            json!({"clearAll":false}),
            json!({"id":history_id,"clearAll":true}),
            json!({"id":0,"clearAll":false}),
        ] {
            assert!(
                invoke(&window, "delete_history", invalid.clone(), local).is_err(),
                "{invalid}"
            );
            assert_eq!(
                app.state::<AppState>().store.list_history().unwrap().len(),
                1
            );
        }
        invoke(
            &window,
            "delete_history",
            json!({"id":history_id, "clearAll":false}),
            local,
        )
        .unwrap();
        assert_eq!(
            invoke(&window, "list_history", json!({}), local).unwrap()["items"],
            json!([])
        );
        app.state::<AppState>()
            .store
            .save_history("另一条原文", "另一条结果", "concise", "gpt-6-luna")
            .unwrap();
        invoke(
            &window,
            "delete_history",
            json!({"id":null,"clearAll":true}),
            local,
        )
        .unwrap();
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
                json!({"ticket":ticket,"original":"合成原文","mode":"enhance","onProgress":"__CHANNEL__:7"}),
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
        let arguments = json!({"ticket":valid_ticket,"original":"合成原文","mode":"enhance","onProgress":"__CHANNEL__:8"});
        let error = invoke(&window, "optimize", arguments.clone(), local).unwrap_err();
        assert!(error.to_string().contains("请先配置 OpenAI API Key"));
        invoke(&window, "save_key", json!({"key":secret}), local).unwrap();
        assert!(
            invoke(
                &window,
                "save_settings",
                json!({"model":"","historyEnabled":true}),
                local
            )
            .is_err()
        );
        let old = app.state::<AppState>().store.settings().unwrap();
        invoke(
            &window,
            "save_key",
            json!({"provider":"DeepSeek","key":"fixture-d"}),
            local,
        )
        .unwrap();
        invoke(
            &window,
            "save_settings",
            json!({"provider":"DeepSeek","model":"deepseek-flash","historyEnabled":true}),
            local,
        )
        .unwrap();
        assert_eq!(
            app.state::<AppState>()
                .credential(old.provider)
                .read()
                .unwrap()
                .as_deref(),
            Some(secret)
        );
        invoke(&window, "delete_key", json!({"provider":"DeepSeek"}), local).unwrap();
        assert!(
            invoke(&window, "optimize", arguments, local)
                .unwrap_err()
                .to_string()
                .contains("DeepSeek")
        );
        assert!(
            app.state::<AppState>()
                .credential(Provider::OpenAI)
                .read()
                .unwrap()
                .is_some()
        );
        // 保持后续远程来源校验使用的既有配置。
        invoke(
            &window,
            "save_settings",
            json!({"model":"gpt-6-luna", "historyEnabled":true}),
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
            "gpt-6-luna"
        );
    }
}

impl AppState {
    /// 只用请求快照的提供商选择对应凭据，不跨槽回退。
    fn credential(&self, p: Provider) -> &dyn credentials::CredentialStore {
        match p {
            Provider::OpenAI => self.credentials.as_ref(),
            Provider::DeepSeek => self.deepseek.as_ref(),
        }
    }
}

#[derive(Serialize)]
struct PublicSettings {
    settings: Settings,
    key_configured: bool,
    keys: std::collections::BTreeMap<Provider, bool>,
    catalog: std::collections::BTreeMap<Provider, &'static [&'static str]>,
    shortcut_error: Option<String>,
    popup_error: Option<String>,
}

#[derive(Clone, Serialize)]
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
fn get_settings<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: State<'_, AppState>,
) -> Result<PublicSettings, String> {
    let settings = state.store.settings()?;
    let mut keys = std::collections::BTreeMap::new();
    let mut catalog = std::collections::BTreeMap::new();
    for p in [Provider::OpenAI, Provider::DeepSeek] {
        keys.insert(p, state.credential(p).read()?.is_some());
        catalog.insert(p, p.models());
    }
    Ok(PublicSettings {
        key_configured: keys[&settings.provider],
        settings,
        keys,
        catalog,
        popup_error: app
            .try_state::<popup::Popup>()
            .and_then(|popup| popup.startup_error()),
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

/// 敏感控件先取得独占令牌才可输入。旧页面卸载不能解除新页面的保护。
#[derive(Default)]
struct InputProtection(AtomicU64);

impl InputProtection {
    fn switch(&self, release: Option<u64>) -> u64 {
        static SERIAL: AtomicU64 = AtomicU64::new(1);
        if let Some(token) = release {
            let _ = self
                .0
                .compare_exchange(token, 0, Ordering::SeqCst, Ordering::SeqCst);
            return 0;
        }
        let token = SERIAL.fetch_add(1, Ordering::SeqCst);
        self.0.store(token, Ordering::SeqCst);
        token
    }
    fn active(&self) -> bool {
        self.0.load(Ordering::SeqCst) != 0
    }

    /// 保护生效时不执行输入检查闭包，避免读取选区或走剪贴板兜底。
    fn accepts(&self, ready: impl FnOnce() -> bool) -> bool {
        !self.active() && ready() && !self.active()
    }
}

#[cfg(test)]
#[test]
fn sensitive_input_is_not_released_by_an_old_view() {
    let guard = InputProtection::default();
    let first = guard.switch(None);
    let next = guard.switch(None);
    guard.switch(Some(first));
    assert!(guard.active());
    let mut events = Vec::new();
    for event in ["已注册快捷键", "外部划选", "密钥明文选区"] {
        assert!(!guard.accepts(|| {
            events.push(event);
            true
        }));
    }
    assert!(events.is_empty());
    guard.switch(Some(next));
    assert!(guard.accepts(|| {
        events.push("恢复后新手势");
        true
    }));
    assert_eq!(events, ["恢复后新手势"]);
    assert!(!guard.active());
}

/// 主窗口控制敏感输入保护，阻止新采集但不取消已在生成的请求。
#[tauri::command]
fn protect_input(guard: State<'_, InputProtection>, release: Option<u64>) -> u64 {
    guard.switch(release)
}

/// 仅更新历史保存许可，不改变模型或正在运行的优化任务。
#[tauri::command]
fn set_history_enabled(state: State<'_, AppState>, enabled: bool) -> Result<bool, String> {
    state.store.save_history_enabled(enabled)?;
    Ok(enabled)
}

/// 隐私页面只请求总数，避免在设置页加载历史正文。
#[tauri::command]
fn history_count(state: State<'_, AppState>) -> Result<i64, String> {
    state
        .store
        .0
        .lock()
        .map_err(|_| "历史记录暂时不可用")?
        .query_row("SELECT count(*) FROM history", [], |r| r.get(0))
        .map_err(|_| "无法统计历史".into())
}

/// 只用已保存配置和固定合成输入，不参与工作台、复制、历史或重试流程。
#[tauri::command]
async fn test_connection(
    state: State<'_, AppState>,
    provider: Provider,
    model: String,
) -> Result<(), String> {
    let settings = state.store.settings()?;
    if settings.provider != provider || settings.model != model {
        return Err("配置已变化，请重新测试".into());
    }
    provider.validate(&model)?;
    let key = state
        .credential(provider)
        .read()?
        .ok_or("请先保存 API Key")?;
    #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
    if private_clipboard() {
        return Err("隔离测试禁止联网".into());
    }
    model::probe(&key, &settings).await
}

/// 保存模型选项，快捷键与历史许可各自独立保存。
#[tauri::command]
fn save_settings(
    state: State<'_, AppState>,
    model: String,
    provider: Option<Provider>,
    effort: Option<Effort>,
) -> Result<Settings, String> {
    let provider = provider.unwrap_or_default();
    provider.validate(&model)?;
    state
        .store
        .save_profile(provider, &model, effort.unwrap_or_default())?;
    state.store.settings()
}

/// 将用户刚输入的密钥送入系统凭据存储。
#[tauri::command]
fn save_key(
    state: State<'_, AppState>,
    key: String,
    provider: Option<Provider>,
) -> Result<(), String> {
    state.credential(provider.unwrap_or_default()).save(&key)
}

/// 删除本应用保存的密钥。
#[tauri::command]
fn delete_key(state: State<'_, AppState>, provider: Option<Provider>) -> Result<(), String> {
    state.credential(provider.unwrap_or_default()).delete()
}

/// 测试构建只有在隔离模式才禁用系统剪贴板读写。
fn private_clipboard() -> bool {
    cfg!(all(debug_assertions, feature = "private-desktop-test"))
        && std::env::var_os("PROMPTLY_PRIVATE_APP_DESKTOP").is_some()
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
    // 隔离桌面仍与用户共享系统剪贴板，工作台测试不采集基准。
    let marker = if private_clipboard() {
        None
    } else if from_capture {
        clipboard_marker
    } else {
        let sequence = capture::clipboard_sequence();
        tauri::async_runtime::spawn_blocking(clipboard::snapshot)
            .await
            .ok()
            .flatten()
            .filter(|marker| marker.matches_sequence(sequence))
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
    on_progress: tauri::ipc::Channel<generation::Delta>,
    retry: Option<bool>,
) -> Result<Delivered, String> {
    let pending = request_generation(
        &state,
        &state.requests,
        GenerationInput {
            ticket,
            original,
            mode,
            settings: state.store.settings()?,
            retry: retry.unwrap_or(false),
        },
        generation::sender(&state.requests.revision, ticket, on_progress),
    )
    .await?;
    state
        .requests
        .revision
        .if_current(ticket, || Ok(pending.commit(&state.store)))?
        .ok_or_else(|| "请求已取消或被新请求取代".into())
}

/// 网络响应在提交前没有历史和剪贴板副作用。两个窗口分别决定当前票据能否提交。
struct PendingGeneration {
    permit: Option<HistoryPermit>,
    original: String,
    mode: String,
    model: String,
    result: model::Optimized,
}
impl PendingGeneration {
    fn commit(self, store: &Store) -> Delivered {
        let Self {
            permit,
            original,
            mode,
            model,
            result,
        } = self;
        let (history_id, history_warning) = match store.save_generation(
            permit,
            &original,
            &result.optimized_text,
            &mode,
            &model,
            &result.questions,
        ) {
            Ok(id) => (id, None),
            Err(error) => (None, Some(error)),
        };
        Delivered {
            optimized_text: result.optimized_text,
            questions: result.questions,
            history_id,
            history_warning,
        }
    }
}

/// 请求材料和生效配置随票据一起传递，禁止在收到片段后重新从设置读取。
struct GenerationInput {
    ticket: u64,
    original: String,
    mode: String,
    settings: Settings,
    retry: bool,
}

/// 两个窗口共享模型和历史规则，各自持有独立票据，浮窗关闭不会取消工作台的任务。
async fn request_generation(
    state: &AppState,
    requests: &RequestCoordinator,
    input: GenerationInput,
    progress: impl FnMut(&str),
) -> Result<PendingGeneration, String> {
    let GenerationInput {
        ticket,
        original,
        mode,
        settings,
        retry,
    } = input;
    // 请求排队期间若已被取消，就不再读取凭据或向服务端发送文本。
    let permit = requests.history_permit(ticket)?;
    let provider = settings.provider;
    let identity = RetryIdentity::new(ticket, provider, &original, &mode);
    requests.check_retry(&identity, retry)?;
    let key = state
        .credential(provider)
        .read()?
        .ok_or_else(|| format!("请先配置 {} API Key", provider.name()))?;
    provider.validate(&settings.model)?;
    let result = requests
        .revision
        .run(ticket, async {
            #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
            if std::env::var_os("PROMPTLY_PRIVATE_APP_DESKTOP").is_some() {
                return private_app_test::synthetic_result(&settings.model, &original, &mode);
            }
            model::configured_stream(&key, &settings, &original, &mode, progress).await
        })
        .await
        .inspect_err(|_| {
            if let Ok(mut pending) = requests.pending.lock()
                && requests.revision.is_current(ticket).unwrap_or(false)
            {
                pending.failed = Some(identity);
            }
        })?;
    Ok(PendingGeneration {
        permit,
        original,
        mode,
        model: settings.model,
        result,
    })
}

/// 显式复制用户当前选择的结果；只在操作成功后更新历史。
#[tauri::command]
async fn copy_result(
    state: State<'_, AppState>,
    text: String,
    history_id: Option<i64>,
) -> Result<CopyFeedback, String> {
    copy_body(&state, text, history_id).await
}

/// 工作台和划词浮窗共用正文复制和历史回写，历史关联由各自的命令确定。
async fn copy_body(
    state: &AppState,
    text: String,
    history_id: Option<i64>,
) -> Result<CopyFeedback, String> {
    #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
    if std::env::var_os("PROMPTLY_PRIVATE_APP_DESKTOP").is_some() {
        clipboard::validate_output(&text)?;
        return finish_manual_copy(
            &state.store,
            state.store.begin_edit(history_id),
            &text,
            popup::test_copy(&text),
        );
    }
    clipboard::validate_output(&text)?;
    // 先快照保存许可。读取许可失败只影响历史记录，仍要完成用户明确要求的复制。
    let edit = state.store.begin_edit(history_id);
    let copied_text = text.clone();
    // 系统剪贴板可能被其他进程占用，放到后台执行，避免阻塞桌面事件循环。
    let copy_outcome =
        tauri::async_runtime::spawn_blocking(move || clipboard::copy_explicitly(&copied_text))
            .await
            .map_err(|_| "复制失败，请重试")?;
    finish_manual_copy(&state.store, edit, &text, copy_outcome)
}

// 先确认复制成功再回写，复制失败时不得把未交付的编辑写入历史。
fn finish_manual_copy(
    store: &Store,
    edit: Result<Option<HistoryEdit>, String>,
    text: &str,
    copy_outcome: Result<(), &str>,
) -> Result<CopyFeedback, String> {
    copy_outcome.map_err(String::from)?;
    let history_warning = edit.and_then(|edit| store.update_history(edit, text)).err();
    Ok(CopyFeedback { history_warning })
}

/// 使用隔离进程在剪贴板锁内复核基准；不确定时只返回未复制。
#[tauri::command]
async fn auto_copy<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    ticket: u64,
    marker: Option<clipboard::Marker>,
    text: String,
) -> Result<String, String> {
    if private_clipboard() {
        return Ok("skipped".into());
    }
    let Some(marker) = marker else {
        return Ok("skipped".into());
    };
    // 只在派发子进程时核验并锁住票据，取消或快捷键无需等待系统剪贴板响应。
    let copied = tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        clipboard::copy_if_unchanged(marker, text, || {
            state.requests.revision.dispatch_guard(ticket)
        })
    })
    .await
    .map_err(|_| "复制失败，请手动复制")??;
    Ok(if copied { "copied" } else { "skipped" }.into())
}

/// 将可能扫描较多历史的检索放到后台，避免占用窗口消息循环。
#[tauri::command]
async fn list_history<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    query: Option<String>,
    before_id: Option<i64>,
    mode: Option<String>,
) -> Result<HistoryPage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<AppState>().store.filtered_history(
            query.as_deref().unwrap_or_default(),
            before_id,
            mode.as_deref(),
        )
    })
    .await
    .map_err(|_| "无法读取历史记录")?
}

/// 删除指定记录或清空本地历史。
#[tauri::command]
fn delete_history(
    state: State<'_, AppState>,
    id: Option<i64>,
    clear_all: bool,
) -> Result<(), String> {
    // IPC 省略可选编号时也会得到 None。只有明确选择全部且未给编号才允许清空。
    match (id, clear_all) {
        (Some(id), false) if id > 0 => state.store.delete_history(Some(id)),
        (None, true) => state.store.delete_history(None),
        _ => Err("请明确选择要删除的历史记录或确认清空全部".into()),
    }
}

/// 显示隐藏窗口并恢复最小化的窗口，托盘和快捷键共用相同的唤起行为。
fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        if window.is_minimized().unwrap_or(false) {
            let _ = window.unminimize();
        }
        let _ = window.set_focus();
    }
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
    let builder = tauri::Builder::default().manage(InputProtection::default());
    #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
    let builder = if testing {
        // 测试桌面校验通过后，才在本地页面加载完成时检查真实 IPC 权限。
        builder.on_page_load(|webview, payload| {
            if webview.label() == "main"
                && payload.event() == tauri::webview::PageLoadEvent::Finished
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
                    if event.state() != ShortcutState::Pressed
                        || app.state::<InputProtection>().active()
                    {
                        return;
                    }
                    // 即使系统注销失败，未持久化的快捷键也不得触发文本采集。
                    let active = app.state::<InputProtection>().accepts(|| {
                        app.state::<AppState>()
                            .store
                            .settings()
                            .ok()
                            .is_some_and(|settings| {
                                shortcut_is_active(&settings.shortcut, shortcut)
                            })
                    });
                    if !active {
                        return;
                    }
                    // 在显示本应用之前记录目标，避免浮窗抢占焦点后读错控件。
                    let hwnd = capture::foreground_window();
                    let sequence = capture::clipboard_sequence();
                    popup::dismiss(app);
                    let handle = app.clone();
                    let state = app.state::<AppState>();
                    let Ok((ticket, revision)) = state.requests.start(&state.store) else {
                        return;
                    };
                    // 先通知界面记录原文编辑版本，采集期间的新输入不能被迟到结果覆盖。
                    let _ = app.emit("promptly-capture-start", ticket);
                    std::thread::spawn(move || {
                        let value = capture::capture(hwnd, sequence, true, || {
                            handle.state::<InputProtection>().active()
                                || handle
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
                        show_main_window(&handle);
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
                // 复用隔离目录时从关闭状态验证首次开启。重启检查仍需读取上次通过界面保存的值。
                store
                    .save_popup_enabled(false)
                    .map_err(std::io::Error::other)?;
                store
                    .save_shortcut("Ctrl+Alt+Shift+F24")
                    .map_err(std::io::Error::other)?;
            }
            let settings = store.settings().map_err(std::io::Error::other)?;
            #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
            let credentials: Arc<dyn credentials::CredentialStore> = if testing {
                Arc::new(private_app_test::TestCredentials::default())
            } else {
                Arc::new(credentials::WindowsCredentials::default())
            };
            #[cfg(not(all(debug_assertions, feature = "private-desktop-test")))]
            let credentials: Arc<dyn credentials::CredentialStore> =
                Arc::new(credentials::WindowsCredentials::default());
            #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
            let deepseek: Arc<dyn credentials::CredentialStore> = if testing {
                Arc::new(private_app_test::TestCredentials::default())
            } else {
                Arc::new(credentials::WindowsCredentials::deepseek())
            };
            #[cfg(not(all(debug_assertions, feature = "private-desktop-test")))]
            let deepseek = Arc::new(credentials::WindowsCredentials::deepseek());
            app.manage(AppState {
                deepseek,
                store,
                credentials,
                requests: RequestCoordinator::default(),
                shortcut_error: Mutex::new(None),
                shortcut_update: Mutex::new(()),
            });
            popup::setup(
                app.handle(),
                settings.popup_enabled,
                settings.popup_auto_copy,
                testing,
            );
            #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
            if testing {
                // 只在已校验的隔离窗口使用固定原文；不读取系统剪贴板或前台窗口。
                let selection_app = app.handle().clone();
                app.listen("promptly-private-selection", move |_| {
                    popup::test_selection(&selection_app);
                });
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
                        // 使用生产唤起逻辑，让隔离窗口覆盖最小化后的恢复流程。
                        show_main_window(&handle);
                        let _ = handle.emit("promptly-capture", ticket);
                    }
                });
            }
            let registration = register_configured(app.handle(), &settings.shortcut);
            #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
            private_app_test::checkpoint(
                &test_root,
                if registration.is_ok() {
                    "shortcut-ok"
                } else {
                    "shortcut-failed"
                },
            );
            if let Err(error) = registration
                && let Ok(mut status) = app.state::<AppState>().shortcut_error.lock()
            {
                *status = Some(error);
            }
            // 不在用户托盘插入测试图标；真实托盘仍需单独验收。
            if testing {
                return Ok(());
            }
            let menu = popup::background::menu(app.handle())?;
            let mut tray = tauri::tray::TrayIconBuilder::with_id("promptly")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_main_window(app),
                    "quit" => {
                        popup::dismiss(app);
                        app.exit(0);
                    }
                    event => popup::background::action(app, event),
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == popup::background::LABEL {
                    api.prevent_close();
                    let _ = window.hide();
                    return;
                }
                if window.label() == popup::LABEL {
                    api.prevent_close();
                    popup::dismiss(window.app_handle());
                    return;
                }
                window
                    .state::<InputProtection>()
                    .0
                    .store(0, Ordering::SeqCst);
                // 关闭仅隐藏窗口；同步取消请求以阻止迟到结果写入历史。
                api.prevent_close();
                let state = window.state::<AppState>();
                let _ = state.requests.advance();
                let _ = window.emit("promptly-cancel", ());
                let _ = window.hide();
            }
        })
        .invoke_handler(app_command_handler![
            save_shortcut,
            popup::set_popup_enabled,
            popup::set_popup_auto_copy,
            popup::popup_opacity,
            popup::arm_selection,
            popup::selection_snapshot,
            popup::fit_selection,
            popup::selection_action,
            popup::optimize_selection,
            popup::note_selection_edit,
            popup::copy_selection,
            popup::background::background_notice,
            popup::background::show_notice,
        ])
        .run(tauri::generate_context!())
        .expect("启动 Promptly 失败");
}
