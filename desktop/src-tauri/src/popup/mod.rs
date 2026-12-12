//! 划词浮窗的生命周期和 IPC。预览只保留一份内存选区，显式操作才启动独立请求。
mod placement;
mod watcher;

use crate::{AppState, Delivered, RequestCoordinator, generate, show_main_window};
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
    version: u64,
    selection: Option<Selection>,
    startup_error: Option<String>,
}

impl Session {
    /// 一次按下就使之前的读取失效，不必等下一次松手或下一次成功采集。
    fn invalidate(&mut self) -> bool {
        self.version = self.version.wrapping_add(1);
        self.selection.take().is_some()
    }

    fn publish(&mut self, id: u64, anchor: Anchor, text: String) -> bool {
        if !self.enabled || self.version != id || self.selection.is_some() {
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
    let accepted = popup
        .lock()
        .is_ok_and(|mut session| session.publish(id, anchor, text));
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
    let Ok(id) = popup.lock().map(|session| session.version) else {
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

/// 只向本机浮窗返回活跃选区，读取快照不会开始优化或保存历史。
#[tauri::command]
pub(super) fn selection_snapshot(popup: State<'_, Popup>) -> Result<Option<Selection>, String> {
    Ok(popup.lock()?.selection.clone())
}

/// 前端渲染完原文后才显示，后续根据内容高度重新避让屏幕边缘。
#[tauri::command]
pub(super) fn fit_selection(
    window: WebviewWindow,
    popup: State<'_, Popup>,
    id: u64,
    height: f64,
) -> Result<(), String> {
    let anchor = popup.lock()?.current(id)?.anchor;
    placement::show(&window, anchor, height)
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

/// 只使用当前选区的内存原文，不接收来自浮窗的任意原文，也不会建立自动复制基准。
#[tauri::command]
pub(super) async fn optimize_selection(
    app: AppHandle,
    state: State<'_, AppState>,
    popup: State<'_, Popup>,
    id: u64,
    mode: String,
    revision: u64,
) -> Result<Delivered, String> {
    let (ticket, original) = {
        let mut session = popup.lock()?;
        let selection = session.current(id)?;
        selection.advance(revision)?;
        (
            popup.requests.start(&state.store)?.0,
            selection.text.clone(),
        )
    };
    let result = generate(&state, &popup.requests, ticket, original, mode).await?;
    {
        // 生成完成和界面接收之间也可能发生关闭或取消，禁止迟到的结果接管正文复制。
        let mut session = popup.lock()?;
        let selection = session.current(id)?;
        if revision != selection.revision {
            return Err(EXPIRED.into());
        }
        selection.generated = Some(Generated {
            history_id: result.history_id,
        });
    }
    if result.history_id.is_some() {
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
) -> Result<crate::CopyFeedback, String> {
    let history_id = popup
        .lock()?
        .current(id)?
        .generated
        .as_ref()
        .ok_or("请先生成结果")?
        .history_id;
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
    fn late_probe_and_previous_window_cannot_modify_new_selection() {
        let mut session = Session::default();
        assert!(!session.publish(0, POINT, "关闭中".into()));
        session.enabled = true;
        session.invalidate();
        let old = session.version;
        session.invalidate();
        assert!(!session.publish(old, POINT, "迟到".into()));
        assert!(session.publish(session.version, POINT, "新选区".into()));
        assert!(session.current(old).is_err());
        assert!(!session.publish(session.version, POINT, "重复".into()));
        assert_eq!(session.selection.unwrap().text, "新选区");
    }

    #[test]
    fn popup_has_no_access_to_credentials_history_or_main_requests() {
        for cmd in [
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
