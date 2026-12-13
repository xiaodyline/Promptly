//! 划词浮窗的生命周期和 IPC。预览只保留一份内存选区，显式操作才启动独立请求。
mod placement;
mod watcher;

use crate::{AppState, Delivered, RequestCoordinator, request_generation, show_main_window};
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, MutexGuard};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub(super) const LABEL: &str = "selection";
const CHANGED: &str = "promptly-selection-changed";
const EXPIRED: &str = "选区已关闭或被新选区取代";

/// 主窗口管理设置，选区正文只向浮窗提供，浮窗不可直接传入工作台的历史编号。
pub(super) fn allows(label: &str, command: &str) -> bool {
    let popup_only = matches!(
        command,
        "selection_snapshot"
            | "fit_selection"
            | "selection_action"
            | "optimize_selection"
            | "copy_selection"
    );
    match label {
        LABEL => popup_only,
        "main" => !popup_only,
        _ => false,
    }
}

/// 记录松开鼠标时的物理屏幕坐标和来源窗口，避免异步读取结束后跟随鼠标跑偏。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Anchor {
    hwnd: isize,
    x: i32,
    y: i32,
}

#[derive(Clone, Serialize)]
pub(super) struct Selection {
    id: u64,
    #[serde(skip)]
    text: String,
    pinned: bool,
    revision: u64,
    #[serde(skip)]
    generated: Option<Generated>,
    #[serde(skip)]
    anchor: Anchor,
}

/// 每次生成只能回写本条历史。未开启历史时仍允许显式复制。
#[derive(Clone)]
struct Generated {
    version: u64,
    history_id: Option<i64>,
}

impl Selection {
    /// 前端序号处理 IPC 乱序，尤其是取消已到达而原异步请求尚未开始的情形。
    fn advance(&mut self, revision: u64) -> Result<(), String> {
        if self.revision >= revision {
            return Err("请求已取消或被新请求取代".into());
        }
        self.revision = revision;
        Ok(())
    }
}

#[derive(Default)]
struct Session {
    // 再次开启时旧观察循环即使还没醒来，也不能恢复采集。
    watcher: u64,
    enabled: bool,
    // 探针代次只证明一次新手势仍有效，不能用来判断上一轮模型任务是否有效。
    probe: u64,
    selection: Option<Selection>,
    startup_error: Option<String>,
}

impl Session {
    /// 一次按下就使之前的读取失效，不必等下一次松手或下一次成功采集。
    fn interrupt_probe(&mut self) {
        self.probe = self.probe.wrapping_add(1);
    }

    fn invalidate(&mut self) -> bool {
        self.interrupt_probe();
        self.selection.take().is_some()
    }

    fn publish(&mut self, id: u64, anchor: Anchor, text: String) -> bool {
        if !self.enabled
            || self.probe != id
            || self
                .selection
                .as_ref()
                .is_some_and(|s| s.id == id || s.pinned)
        {
            return false;
        }
        self.selection = Some(Selection {
            id,
            text,
            pinned: false,
            revision: 0,
            generated: None,
            anchor,
        });
        true
    }

    fn current(&mut self, id: u64) -> Result<&mut Selection, String> {
        self.selection
            .as_mut()
            .filter(|selection| selection.id == id)
            .ok_or_else(|| EXPIRED.into())
    }
}

pub(super) struct Popup {
    session: Mutex<Session>,
    requests: RequestCoordinator,
    // WebView 创建需要主线程，异步串行开关操作，避免在等待创建时阻塞桌面事件循环。
    update: tokio::sync::Mutex<()>,
    testing: bool,
}

impl Popup {
    fn lock(&self) -> Result<MutexGuard<'_, Session>, String> {
        self.session.lock().map_err(|_| "划词浮窗暂时不可用".into())
    }

    pub(super) fn startup_error(&self) -> Option<String> {
        self.lock().ok()?.startup_error.clone()
    }

    // 失效和请求创建使用同一把锁。旧窗口的关闭消息不能取消刚刚弹出的新选区。
    fn clear(&self, expected: Option<u64>) -> Result<bool, String> {
        let mut session = self.lock()?;
        if let Some(id) = expected {
            session.current(id)?;
        }
        let visible = session.invalidate();
        if visible {
            self.requests.advance()?;
        }
        Ok(visible)
    }
}

/// 仅在已开启时创建隐藏窗口，避免默认启动就占用第二个 WebView。
pub(super) fn setup(app: &AppHandle, enabled: bool, testing: bool) {
    app.manage(Popup {
        session: Mutex::default(),
        requests: RequestCoordinator::default(),
        update: tokio::sync::Mutex::new(()),
        testing,
    });
    if enabled {
        let popup = app.state::<Popup>();
        if let Err(error) = ensure_window(app).and_then(|_| apply_enabled(app, &popup, true))
            && let Ok(mut session) = popup.lock()
        {
            // 浮窗初始化失败时仍可进入工作台，在设置里重试或关闭。
            session.startup_error = Some(error);
        }
    }
}

fn ensure_window(app: &AppHandle) -> Result<(), String> {
    if app.get_webview_window(LABEL).is_some() {
        return Ok(());
    }
    WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title("Promptly 划词浮窗")
        .inner_size(placement::WIDTH, 188.0)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .minimizable(false)
        .maximizable(false)
        .disable_drag_drop_handler()
        .focused(false)
        .visible(false)
        .build()
        .map_err(|_| "无法创建划词浮窗，请重试")?;
    Ok(())
}

/// 切换后终止旧观察循环和未完成的选区请求。隔离测试桌面永远不观察真实输入。
fn apply_enabled(app: &AppHandle, popup: &Popup, enabled: bool) -> Result<(), String> {
    let watcher = {
        let mut session = popup.lock()?;
        session.watcher = session.watcher.wrapping_add(1);
        session.enabled = enabled;
        session.startup_error = None;
        session.invalidate();
        popup.requests.advance()?;
        session.watcher
    };
    if enabled && !popup.testing {
        tauri::async_runtime::spawn(watcher::observe(app.clone(), watcher));
    } else if !enabled {
        hide_empty(app);
    }
    Ok(())
}

/// 开启前确保窗口可用，只有数据库提交成功后才改变运行状态。
#[tauri::command]
pub(super) async fn set_popup_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    popup: State<'_, Popup>,
    enabled: bool,
) -> Result<bool, String> {
    let _guard = popup.update.lock().await;
    if enabled {
        ensure_window(&app)?;
    }
    state.store.save_popup_enabled(enabled)?;
    apply_enabled(&app, &popup, enabled)?;
    Ok(enabled)
}

// 通知只携带变化信号。窗口就绪前即使错过事件，也可主动读取当前这一个快照。
fn publish(app: &AppHandle, id: u64, anchor: Anchor, text: String) {
    let popup = app.state::<Popup>();
    // 只有确认有效的新选区才取代旧任务。持会话锁时先使旧票据失效，再让新命令进入。
    let accepted = popup.lock().is_ok_and(|mut session| {
        let replaces = session.selection.is_some();
        if !session.publish(id, anchor, text) {
            return false;
        }
        !replaces || popup.requests.advance().is_ok()
    });
    if accepted {
        let _ = app.emit_to(LABEL, CHANGED, ());
    }
}

/// 隔离桌面无法取得系统前台焦点。只注入固定原文，其余显隐、IPC 和模型流程使用产品代码。
#[cfg(all(debug_assertions, feature = "private-desktop-test"))]
pub(super) fn test_selection(app: &AppHandle) {
    let popup = app.state::<Popup>();
    if !popup.testing {
        return;
    }
    let Ok(id) = popup.lock().map(|session| session.probe) else {
        return;
    };
    publish(
        app,
        id,
        Anchor {
            hwnd: 0,
            x: 320,
            y: 230,
        },
        "浮窗专用的合成选区。".into(),
    );
}

// 在 UI 线程串行执行显隐，旧的隐藏任务到达时若已有新选区，不得盖掉新窗口。
fn hide_empty(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let popup = handle.state::<Popup>();
        if popup
            .lock()
            .is_ok_and(|session| session.selection.is_none())
            && let Some(window) = handle.get_webview_window(LABEL)
        {
            placement::hide(&window);
            let _ = handle.emit_to(LABEL, CHANGED, ());
        }
    });
}

/// 快捷键或系统关闭可打断在途探针，即使没有可见窗口也要使探针版本失效。
pub(super) fn dismiss(app: &AppHandle) {
    if let Some(popup) = app.try_state::<Popup>()
        && popup.clear(None).unwrap_or(false)
    {
        hide_empty(app);
    }
}

/// 主窗专用。预览不落盘，失败时广播旧值以恢复已固定的浮窗。
#[tauri::command]
pub(super) fn popup_opacity(
    app: AppHandle,
    state: State<'_, AppState>,
    value: u8,
    commit: bool,
) -> Result<(), String> {
    if !(80..=100).contains(&value) {
        return Err("不透明度超出范围".into());
    }
    if commit && let Err(error) = state.store.save_opacity(value) {
        let _ = app.emit_to(LABEL, "promptly-opacity", state.store.settings()?.opacity);
        return Err(error);
    }
    let _ = app.emit_to(LABEL, "promptly-opacity", value);
    Ok(())
}

/// 仅返回界面元数据，原文留在 Rust 会话中。
#[tauri::command]
pub(super) fn selection_snapshot(
    window: WebviewWindow,
    popup: State<'_, Popup>,
    state: State<'_, AppState>,
) -> Result<Option<serde_json::Value>, String> {
    let opacity = state.store.settings()?.opacity;
    let snapshot = popup
        .lock()?
        .selection
        .as_ref()
        .map(|s| (s.id, s.pinned, s.revision, s.anchor));
    Ok(snapshot.map(|(id, pinned, revision, anchor)| {
        serde_json::json!({
            "id":id, "pinned":pinned, "revision":revision, "opacity":opacity,
            "maxHeight":placement::max_height(&window,anchor)
        })
    }))
}

/// 前端测量操作栏后才显示，后续根据内容高度重新避让屏幕边缘。
#[tauri::command]
pub(super) fn fit_selection(
    window: WebviewWindow,
    popup: State<'_, Popup>,
    id: u64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    let anchor = popup.lock()?.current(id)?.anchor;
    placement::show(&window, anchor, width, height)
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    Dismiss,
    Cancel,
    Settings,
    Pin,
    Unpin,
}

/// 只有固定时允许用户切到其他应用而仍保留本次结果，关闭按钮始终可用。
#[tauri::command]
pub(super) fn selection_action(
    app: AppHandle,
    popup: State<'_, Popup>,
    id: u64,
    action: Action,
    revision: Option<u64>,
) -> Result<(), String> {
    match action {
        Action::Dismiss | Action::Settings => {
            popup.clear(Some(id))?;
            hide_empty(&app);
            if matches!(action, Action::Settings) {
                show_main_window(&app);
                app.emit_to("main", "promptly-popup-action", "settings")
                    .map_err(|_| "无法打开设置")?;
            }
        }
        Action::Cancel => {
            let mut session = popup.lock()?;
            session
                .current(id)?
                .advance(revision.ok_or("缺少取消序号")?)?;
            popup.requests.advance()?;
        }
        Action::Pin | Action::Unpin => {
            popup.lock()?.current(id)?.pinned = matches!(action, Action::Pin);
        }
    }
    Ok(())
}

/// 绑定生成版本，拒绝同一选区内来自旧正文的重试或复制。
impl Selection {
    fn generated_at(&self, version: u64) -> Result<&Generated, String> {
        self.generated
            .as_ref()
            .filter(|g| g.version == version)
            .ok_or_else(|| EXPIRED.into())
    }
    fn input(&self, version: Option<u64>, draft: Option<String>) -> Result<String, String> {
        match (version, draft) {
            (None, None) if self.generated.is_none() => Ok(self.text.clone()),
            (Some(v), Some(text)) if !text.trim().is_empty() => {
                self.generated_at(v)?;
                Ok(text)
            }
            _ => Err("请使用当前非空正文重新生成".into()),
        }
    }
}

#[derive(Serialize)]
pub(super) struct PopupResult {
    #[serde(flatten)]
    result: Delivered,
    copied: bool,
    copy_warning: Option<String>,
}

/// 隔离桌面只操作进程内合成内容，基准和写入始终走同一路径。
#[cfg(any(test, all(debug_assertions, feature = "private-desktop-test")))]
static TEST_CLIPBOARD: Mutex<String> = Mutex::new(String::new());
#[cfg(all(debug_assertions, feature = "private-desktop-test"))]
pub(super) fn test_copy(text: &str) -> Result<(), &'static str> {
    *TEST_CLIPBOARD.lock().map_err(|_| "测试复制失败")? = text.into();
    Ok(())
}
enum Baseline {
    System(Option<crate::clipboard::Marker>),
    #[cfg(any(test, all(debug_assertions, feature = "private-desktop-test")))]
    Memory(String),
}

impl Baseline {
    fn capture(testing: bool) -> Self {
        if testing {
            #[cfg(any(test, all(debug_assertions, feature = "private-desktop-test")))]
            return Self::Memory(TEST_CLIPBOARD.lock().unwrap().clone());
            #[cfg(not(any(test, all(debug_assertions, feature = "private-desktop-test"))))]
            return Self::System(None);
        }
        Self::System(crate::clipboard::popup_snapshot())
    }
    fn deliver(self, text: &str) -> Result<bool, String> {
        crate::clipboard::validate_output(text)?;
        match self {
            Self::System(None) => Ok(false),
            Self::System(Some(marker)) => {
                crate::clipboard::copy_if_unchanged(marker, text.to_owned())
            }
            #[cfg(any(test, all(debug_assertions, feature = "private-desktop-test")))]
            Self::Memory(before) => {
                let mut current = TEST_CLIPBOARD.lock().unwrap();
                if *current != before {
                    return Ok(false);
                }
                *current = text.into();
                Ok(true)
            }
        }
    }
}

/// 首次仅取本地选区，后续仅取明确提交的编辑稿。基准采集和条件写入均离开 UI 线程。
#[tauri::command]
pub(super) async fn optimize_selection(
    app: AppHandle,
    state: State<'_, AppState>,
    popup: State<'_, Popup>,
    id: u64,
    mode: String,
    revision: u64,
    version: Option<u64>,
    draft: Option<String>,
    on_progress: tauri::ipc::Channel<crate::generation::Delta>,
    retry: Option<bool>,
) -> Result<PopupResult, String> {
    let (ticket, original) = {
        let mut session = popup.lock()?;
        let selection = session.current(id)?;
        let input = selection.input(version, draft)?;
        selection.advance(revision)?;
        (popup.requests.start(&state.store)?.0, input)
    };
    // 在读取剪贴板之前固定提供商和档位，避免并发保存把原文发往另一服务。
    let settings = state.store.settings()?;
    let testing = popup.testing;
    let baseline = tauri::async_runtime::spawn_blocking(move || Baseline::capture(testing))
        .await
        .map_err(|_| "无法检查剪贴板")?;
    let pending = request_generation(
        &state,
        &popup.requests,
        ticket,
        original,
        mode,
        settings,
        retry.unwrap_or(false),
        crate::generation::sender(&popup.requests.revision, ticket, on_progress),
    )
    .await?;
    let handle = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let popup = handle.state::<Popup>();
        let state = handle.state::<AppState>();
        // 一律先锁会话再核对票据，与取消和更换选区的锁顺序一致。
        let mut session = popup.lock()?;
        let selection = session.current(id)?;
        if selection.revision != revision {
            return Err(EXPIRED.to_string());
        }
        popup
            .requests
            .revision
            .if_current(ticket, || {
                let result = pending.commit(&state.store);
                selection.generated = Some(Generated {
                    version: revision,
                    history_id: result.history_id,
                });
                let (copied, copy_warning) = match baseline.deliver(&result.optimized_text) {
                    Ok(true) => (true, None),
                    Ok(false) => (false, Some("剪贴板已变化或无法确认，请手动复制".into())),
                    Err(e) => (false, Some(e)),
                };
                Ok(PopupResult {
                    result,
                    copied,
                    copy_warning,
                })
            })?
            .ok_or_else(|| EXPIRED.into())
    })
    .await
    .map_err(|_| "无法交付结果")??;
    if result.result.history_id.is_some() {
        let _ = app.emit_to("main", "promptly-popup-action", "history");
    }
    Ok(result)
}

/// 复制仅使用后端已确认的本次历史关联，复用工作台的剪贴板写入与历史许可复核。
#[tauri::command]
pub(super) async fn copy_selection(
    app: AppHandle,
    state: State<'_, AppState>,
    popup: State<'_, Popup>,
    id: u64,
    text: String,
    version: u64,
) -> Result<crate::CopyFeedback, String> {
    let history_id = popup.lock()?.current(id)?.generated_at(version)?.history_id;
    let feedback = crate::copy_body(&state, text, history_id).await?;
    if history_id.is_some() && feedback.history_warning.is_none() {
        let _ = app.emit_to("main", "promptly-popup-action", "history");
    }
    Ok(feedback)
}

#[cfg(test)]
mod tests {
    use super::*;
    const POINT: Anchor = Anchor {
        hwnd: 7,
        x: 1,
        y: 2,
    };

    #[test]
    fn current_edit_only_and_private_clipboard() {
        let mut session = Session {
            enabled: true,
            ..Default::default()
        };
        assert!(session.publish(session.probe, POINT, "甲".into()));
        let s = session.selection.as_mut().unwrap();
        assert_eq!(s.input(None, None).unwrap(), "甲");
        assert!(!serde_json::to_string(&s).unwrap().contains("甲"));
        s.generated = Some(Generated {
            version: 2,
            history_id: Some(8),
        });
        assert!(s.generated_at(1).is_err());
        assert!(s.input(None, None).is_err());
        assert!(s.input(Some(2), Some(" ".into())).is_err());
        assert_eq!(s.input(Some(2), Some("丙".into())).unwrap(), "丙");
        let baseline = Baseline::capture(true);
        assert!(matches!(baseline, Baseline::Memory(_)));
        assert!(baseline.deliver("正文").unwrap());
        let changed = Baseline::capture(true);
        *TEST_CLIPBOARD.lock().unwrap() = "新内容".into();
        assert!(!changed.deliver("不可覆盖").unwrap());
        assert!(!Baseline::System(None).deliver("无基准").unwrap());
    }

    #[test]
    fn late_probe_and_previous_window_cannot_modify_new_selection() {
        let mut session = Session::default();
        assert!(!session.publish(0, POINT, "关闭中".into()));
        session.enabled = true;
        session.invalidate();
        let old = session.probe;
        session.invalidate();
        assert!(!session.publish(old, POINT, "迟到".into()));
        assert!(session.publish(session.probe, POINT, "新选区".into()));
        assert!(session.current(old).is_err());
        assert!(!session.publish(session.probe, POINT, "重复".into()));
        assert_eq!(session.selection.unwrap().text, "新选区");
    }

    #[test]
    fn interrupted_probe_does_not_replace_a_running_or_pinned_session() {
        let mut session = Session {
            enabled: true,
            ..Session::default()
        };
        assert!(session.publish(0, POINT, "甲".into()));
        session.current(0).unwrap().advance(1).unwrap();
        session.interrupt_probe();
        session.interrupt_probe();
        assert!(!session.publish(1, POINT, "已过期".into()));
        assert_eq!(session.current(0).unwrap().revision, 1);
        session.current(0).unwrap().pinned = true;
        assert!(!session.publish(2, POINT, "误触".into()));
        session.current(0).unwrap().pinned = false;
        assert!(session.publish(2, POINT, "乙".into()));
        assert!(session.current(0).is_err());
        session.enabled = false;
        session.invalidate();
        assert!(!session.publish(2, POINT, "旧选区".into()));
    }

    #[test]
    fn popup_has_no_access_to_credentials_history_or_main_requests() {
        for cmd in [
            "popup_opacity",
            "get_settings",
            "save_key",
            "delete_key",
            "list_history",
            "delete_history",
            "take_capture",
            "cancel_operation",
            "auto_copy",
            "copy_result",
            "optimize",
            "set_popup_enabled",
        ] {
            assert!(!allows(LABEL, cmd));
            assert!(allows("main", cmd));
        }
        assert!(allows(LABEL, "copy_selection"));
        assert!(allows(LABEL, "optimize_selection"));
        assert!(!allows("main", "selection_snapshot"));
    }

    #[test]
    fn cancellation_before_start_rejects_the_waiting_request_and_allows_a_retry() {
        let mut session = Session {
            enabled: true,
            ..Session::default()
        };
        session.publish(0, POINT, "原文".into());
        let selection = session.current(0).unwrap();
        selection.advance(2).unwrap();
        assert!(selection.advance(1).is_err());
        assert!(selection.advance(2).is_err());
        assert!(selection.generated.is_none());
        assert!(selection.advance(3).is_ok());
    }
}
