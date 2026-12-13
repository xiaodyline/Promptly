//! 划词浮窗的生命周期和 IPC。预览只保留一份内存选区，显式操作才启动独立请求。
pub(super) mod background;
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
        "arm_selection"
            | "selection_snapshot"
            | "fit_selection"
            | "selection_action"
            | "optimize_selection"
            | "note_selection_edit"
            | "copy_selection"
    );
    match label {
        background::LABEL => matches!(command, "background_notice" | "show_notice"),
        LABEL => popup_only,
        "main" => !popup_only && !matches!(command, "background_notice" | "show_notice"),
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
    hidden: bool,
    #[serde(skip)]
    notify: bool,
    restored: u64,
    phase: Phase,
    mode: Option<String>,
    preview: String,
    error: Option<String>,
    generated: Option<Generated>,
    #[serde(skip)]
    anchor: Anchor,
    #[serde(skip)]
    activation: Option<Activation>,
}

/// 提交边界之前允许取消，之后只允许抑制尚未派发的过期交付。
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Idle,
    Running,
    Committing,
}

/// 每次生成只能回写本条历史。未开启历史时仍允许显式复制。
#[derive(Clone, Serialize)]
struct Generated {
    version: u64,
    edit: u64,
    mode: String,
    #[serde(flatten)]
    delivery: PopupResult,
}

/// 只存一次按下到释放之间的基准，不保存键值、剪贴板内容或窗口外的操作。
#[derive(Clone)]
struct Activation {
    nonce: u64,
    revision: u64,
    sequence: Option<u32>,
    permit: Option<u64>,
    at: std::time::Instant,
}

impl Selection {
    /// 任何一次提交都消费旧基准。缺失、乱序或悬停过久只影响自动复制。
    fn consume(&mut self, nonce: Option<u64>, revision: u64) -> Option<Activation> {
        self.activation.take().filter(|a| {
            Some(a.nonce) == nonce
                && a.revision == revision
                && a.at.elapsed() < std::time::Duration::from_secs(10)
        })
    }

    /// 同一会话内保存当前提交稿，浮窗重载后也能恢复，绝不把原始选区放进快照。
    fn begin(
        &mut self,
        revision: u64,
        mode: &str,
        version: Option<u64>,
        draft: Option<String>,
    ) -> Result<String, String> {
        if self.phase != Phase::Idle || !matches!(mode, "concise" | "enhance") {
            return Err(EXPIRED.into());
        }
        let input = self.input(version, draft)?;
        self.advance(revision)?;
        if let Some(prior) = &mut self.generated {
            prior.delivery.result.optimized_text.clone_from(&input);
            prior.delivery.copied = false;
            prior.delivery.copy_warning = None;
        }
        self.mode = Some(mode.into());
        self.phase = Phase::Running;
        self.error = None;
        self.preview.clear();
        Ok(input)
    }

    /// 只保留一次已校验的交付。旧请求即使晚到也不能恢复被关闭的窗口。
    fn settle(
        &mut self,
        revision: u64,
        outcome: &Result<PopupResult, String>,
    ) -> Result<(), String> {
        if self.revision != revision || self.phase == Phase::Idle {
            return Err(EXPIRED.into());
        }
        self.preview.clear();
        self.phase = Phase::Idle;
        self.notify = self.hidden;
        match outcome {
            Ok(delivery) => {
                self.generated = Some(Generated {
                    version: revision,
                    edit: 0,
                    mode: self.mode.clone().ok_or(EXPIRED)?,
                    delivery: delivery.clone(),
                })
            }
            Err(error) => self.error = Some(error.clone()),
        }
        Ok(())
    }

    fn check_round(&self, revision: u64, phase: Phase) -> Result<(), String> {
        if self.revision == revision && self.phase == phase {
            Ok(())
        } else {
            Err(EXPIRED.into())
        }
    }

    /// 取消尚未开始的 IPC 也要递增版本，防止稍后的网络请求复活。
    fn cancel(&mut self, revision: u64) -> Result<(), String> {
        if self.phase == Phase::Committing
            || self
                .generated
                .as_ref()
                .is_some_and(|g| g.version.wrapping_add(1) == revision)
        {
            return Err("已完成生成，请查看本轮结果".into());
        }
        self.advance(revision)?;
        self.phase = Phase::Idle;
        self.preview.clear();
        self.error = None;
        Ok(())
    }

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
    // 只在成功关闭时更新代次，防止重新开启后补写旧任务。
    copy_disabled: bool,
    copy_epoch: u64,
    // 再次开启时旧观察循环即使还没醒来，也不能恢复采集。
    watcher: u64,
    enabled: bool,
    // 探针代次只证明一次新手势仍有效，不能用来判断上一轮模型任务是否有效。
    probe: u64,
    selection: Option<Selection>,
    startup_error: Option<String>,
}

impl Session {
    /// 关闭、重开与派发共用会话锁，存储失败时保持旧状态。
    fn set_auto_copy(&mut self, store: &crate::store::Store, enabled: bool) -> Result<(), String> {
        store.save_popup_auto_copy(enabled)?;
        self.copy_disabled = !enabled;
        if !enabled {
            self.copy_epoch = self.copy_epoch.wrapping_add(1);
        }
        Ok(())
    }

    fn copy_permit(&self) -> Option<u64> {
        (!self.copy_disabled).then_some(self.copy_epoch)
    }

    /// 普通失焦仅关闭空闲的可见卡片。在途请求和已经隐藏的结果保留到主动替换。
    fn blur(&mut self, id: u64) -> Result<bool, String> {
        let selection = self.current(id)?;
        if selection.pinned || selection.hidden {
            return Ok(false);
        }
        if selection.phase == Phase::Idle {
            self.invalidate();
        } else {
            selection.hidden = true;
        }
        Ok(true)
    }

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
            hidden: false,
            notify: false,
            restored: 0,
            phase: Phase::Idle,
            mode: None,
            preview: String::new(),
            error: None,
            generated: None,
            anchor,
            activation: None,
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
    /// 会话锁与重选、禁用共用，在派发线程接管写入前不释放，不能先检查再无锁写入。
    fn dispatch_guard(
        &self,
        id: u64,
        revision: u64,
        ticket: u64,
        permit: Option<u64>,
    ) -> Result<MutexGuard<'_, Session>, String> {
        let mut session = self.lock()?;
        session
            .current(id)?
            .check_round(revision, Phase::Committing)?;
        if !self.requests.revision.is_current(ticket)? {
            return Err(EXPIRED.into());
        }
        if permit.is_none() || session.copy_permit() != permit {
            return Err("自动复制已关闭，请手动复制".into());
        }
        Ok(session)
    }

    fn blur(&self, app: &AppHandle, id: u64) {
        let changed = (|| -> Result<bool, String> {
            let mut session = self.lock()?;
            let changed = session.blur(id)?;
            if changed && session.selection.is_none() {
                self.requests.advance()?;
            }
            Ok(changed)
        })();
        if changed == Ok(true) {
            hide_empty(app);
        }
    }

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
pub(super) fn setup(app: &AppHandle, enabled: bool, auto_copy: bool, testing: bool) {
    app.manage(Popup {
        session: Mutex::new(Session {
            copy_disabled: !auto_copy,
            ..Default::default()
        }),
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

/// 只允许主窗口修改偏好，操作完成后才向设置页报告生效值。
#[tauri::command]
pub(super) fn set_popup_auto_copy(
    state: State<'_, AppState>,
    popup: State<'_, Popup>,
    enabled: bool,
) -> Result<bool, String> {
    popup.lock()?.set_auto_copy(&state.store, enabled)?;
    Ok(enabled)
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
        background::sync(app);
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
    background::sync(app);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let popup = handle.state::<Popup>();
        if popup
            .lock()
            .is_ok_and(|session| session.selection.as_ref().is_none_or(|s| s.hidden))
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

/// 仅浮窗可读当前轮次的内存状态。未生成时没有正文，原始选区不参与序列化。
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
        .map(|s| (serde_json::json!(s), s.anchor));
    Ok(snapshot.map(|(mut value, anchor)| {
        value["opacity"] = opacity.into();
        value["maxHeight"] = serde_json::json!(placement::max_height(&window, anchor));
        value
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
    let mut session = popup.lock()?;
    let selection = session.current(id)?;
    if selection.hidden {
        return Ok(());
    }
    placement::show(&window, selection.anchor, width, height)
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

/// 显式关闭会取消请求，单纯失焦由观察循环处理。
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
                .cancel(revision.ok_or("缺少取消序号")?)?;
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

#[derive(Clone, Serialize)]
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
    System(Option<u32>),
    #[cfg(any(test, all(debug_assertions, feature = "private-desktop-test")))]
    Memory(String),
}

impl Baseline {
    fn capture(testing: bool, sequence: Option<u32>) -> Self {
        if testing {
            #[cfg(any(test, all(debug_assertions, feature = "private-desktop-test")))]
            return Self::Memory(TEST_CLIPBOARD.lock().unwrap().clone());
            #[cfg(not(any(test, all(debug_assertions, feature = "private-desktop-test"))))]
            return Self::System(None);
        }
        Self::System(sequence.filter(|n| *n != 0))
    }
    fn deliver<G>(
        self,
        text: &str,
        authorize: impl FnOnce() -> Result<G, String>,
    ) -> Result<bool, String> {
        crate::clipboard::validate_output(text)?;
        match self {
            Self::System(None) => Err("无法确认剪贴板状态，请手动复制".into()),
            Self::System(Some(marker)) => {
                crate::clipboard::copy_popup(marker, text.to_owned(), authorize)
            }
            #[cfg(any(test, all(debug_assertions, feature = "private-desktop-test")))]
            Self::Memory(before) => {
                let _guard = authorize()?;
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

/// 浮窗提交的选区编号和编辑版本不可分割，服务配置和凭据完全由后端选择。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SelectionInput {
    activation: Option<u64>,
    id: u64,
    mode: String,
    revision: u64,
    version: Option<u64>,
    draft: Option<String>,
    #[serde(default)]
    retry: bool,
}

/// 浮窗原生输入层只响应本窗按钮按下。读取后再次确认尚未松开，迟到时不补取。
#[tauri::command]
pub(super) fn arm_selection(
    window: WebviewWindow,
    popup: State<'_, Popup>,
    id: u64,
    revision: u64,
    kind: String,
) -> Option<u64> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if popup.testing || window.label() != LABEL {
        return None;
    }
    let hwnd = window.hwnd().ok()?.0 as isize;
    let mut session = popup.lock().ok()?;
    let permit = session.copy_permit();
    let s = session.current(id).ok()?;
    if s.hidden
        || s.phase != Phase::Idle
        || revision <= s.revision
        || !watcher::activation_held(hwnd, &kind)
    {
        return None;
    }
    let sequence = permit.and_then(|_| crate::capture::clipboard_sequence());
    if !watcher::activation_held(hwnd, &kind) {
        return None;
    }
    let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
    s.activation = Some(Activation {
        nonce,
        revision,
        sequence,
        permit,
        at: std::time::Instant::now(),
    });
    Some(nonce)
}

/// 首次仅取本地选区，后续仅取明确提交的编辑稿。生成 IPC 不重新读取剪贴板。
#[tauri::command]
pub(super) async fn optimize_selection(
    app: AppHandle,
    state: State<'_, AppState>,
    popup: State<'_, Popup>,
    input: SelectionInput,
    on_progress: tauri::ipc::Channel<crate::generation::Delta>,
) -> Result<PopupResult, String> {
    let SelectionInput {
        activation,
        id,
        mode,
        revision,
        version,
        draft,
        retry,
    } = input;
    let testing = popup.testing;
    let (ticket, original, permit, sequence) = {
        let mut session = popup.lock()?;
        let selection = session.current(id)?;
        let armed = selection.consume(activation, revision);
        let input = selection.begin(revision, &mode, version, draft)?;
        let ticket = match popup.requests.start(&state.store) {
            Ok((ticket, _)) => ticket,
            Err(error) => {
                selection.phase = Phase::Idle;
                return Err(error);
            }
        };
        let permit = if testing {
            session.copy_permit()
        } else {
            armed.as_ref().and_then(|a| a.permit)
        };
        (ticket, input, permit, armed.and_then(|a| a.sequence))
    };
    let outcome = async {
        let settings = state.store.settings()?;
        let baseline = Baseline::capture(testing, sequence);
        let mut emit = crate::generation::sender(&popup.requests.revision, ticket, on_progress);
        // 浮窗不再启动读取旧剪贴板内容的子进程。
        let pending = request_generation(
            &state,
            &popup.requests,
            crate::GenerationInput {
                ticket,
                original,
                mode,
                settings,
                retry,
            },
            |text| {
                if let Ok(mut session) = popup.lock()
                    && let Ok(s) = session.current(id)
                    && s.check_round(revision, Phase::Running).is_ok()
                {
                    s.preview.push_str(text);
                }
                emit(text);
            },
        )
        .await?;
        let handle = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let popup = handle.state::<Popup>();
            let state = handle.state::<AppState>();
            // 短临界区只裁决本轮能否提交，数据库和剪贴板子进程均不占用观察循环的锁。
            {
                let mut session = popup.lock()?;
                let selection = session.current(id)?;
                selection.check_round(revision, Phase::Running)?;
                popup
                    .requests
                    .revision
                    .if_current(ticket, || {
                        selection.phase = Phase::Committing;
                        Ok(())
                    })?
                    .ok_or(EXPIRED)?;
            }
            let result = pending.commit(&state.store);
            if result.history_id.is_some() {
                let _ = handle.emit_to("main", "promptly-popup-action", "history");
            }
            // 新选区可在写库期间取代旧轮次。派发前再次核对，真正写入仍需系统锁内匹配。
            let (copied, copy_warning) = if popup.lock()?.copy_disabled {
                (false, Some("自动复制已关闭，请手动复制".into()))
            } else {
                match baseline.deliver(&result.optimized_text, || {
                    popup.dispatch_guard(id, revision, ticket, permit)
                }) {
                    Ok(true) => (true, None),
                    Ok(false) => (false, Some("剪贴板已变化，请手动复制".into())),
                    Err(error) => (false, Some(error)),
                }
            };
            Ok(PopupResult {
                result,
                copied,
                copy_warning,
            })
        })
        .await
        .map_err(|_| "无法交付结果")?
    }
    .await;
    let hidden = {
        let mut session = popup.lock()?;
        let selection = session.current(id)?;
        selection.settle(revision, &outcome)?;
        selection.hidden
    };
    // 重载过的 WebView 可能已失去原命令的 Promise，终态可由本窗口重新读取。
    let _ = app.emit_to(LABEL, CHANGED, ());
    if hidden {
        background::sync(&app);
    }
    outcome
}

impl Selection {
    /// 只在当前稿内接受更晚的编辑。旧的异步同步与手动复制回调不能改变新稿。
    fn remember_edit(
        &mut self,
        version: u64,
        edit: u64,
        text: String,
        copied: bool,
    ) -> Result<(), String> {
        if self.phase != Phase::Idle {
            return Err(EXPIRED.into());
        }
        let saved = self
            .generated
            .as_mut()
            .filter(|g| g.version == version)
            .ok_or(EXPIRED)?;
        if edit < saved.edit || (edit == saved.edit && !copied) {
            return Err(EXPIRED.into());
        }
        saved.edit = edit;
        saved.delivery.result.optimized_text = text;
        saved.delivery.copied = copied;
        saved.delivery.copy_warning = None;
        self.error = None;
        Ok(())
    }
}

/// 仅维护本轮可恢复的内存草稿，允许空稿，不写历史、不访问剪贴板。
#[tauri::command]
pub(super) fn note_selection_edit(
    popup: State<'_, Popup>,
    id: u64,
    version: u64,
    edit: u64,
    text: String,
) -> Result<(), String> {
    popup
        .lock()?
        .current(id)?
        .remember_edit(version, edit, text, false)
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
    edit: u64,
) -> Result<crate::CopyFeedback, String> {
    let history_id = {
        let mut session = popup.lock()?;
        let selection = session.current(id)?;
        let saved = selection.generated_at(version)?;
        if selection.phase != Phase::Idle || edit < saved.edit {
            return Err(EXPIRED.into());
        }
        saved.delivery.result.history_id
    };
    let feedback = crate::copy_body(&state, text.clone(), history_id).await?;
    if let Ok(mut session) = popup.lock()
        && let Ok(selection) = session.current(id)
    {
        let _ = selection.remember_edit(version, edit, text, true);
    }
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

    fn example_delivery() -> PopupResult {
        PopupResult {
            result: Delivered {
                optimized_text: "完成稿".into(),
                questions: vec!["待确认".into()],
                history_id: None,
                history_warning: None,
            },
            copied: false,
            copy_warning: Some("剪贴板已变化".into()),
        }
    }

    #[test]
    fn delayed_activation_is_single_use_and_never_resampled() {
        let mut session = Session {
            enabled: true,
            ..Default::default()
        };
        assert!(session.publish(0, POINT, "选区".into()));
        let s = session.current(0).unwrap();
        for revision in 1..=6 {
            let a = Activation {
                nonce: revision,
                revision,
                sequence: Some(41),
                permit: Some(0),
                at: std::time::Instant::now(),
            };
            s.activation = Some(a.clone());
            // 模拟按键释放后生成命令滞留，剪贴板已从 41 更新为 42。
            let current = Some(42);
            let captured = s.clone().consume(Some(revision), revision).unwrap();
            assert_eq!(
                crate::clipboard::same_sequence(captured.sequence.unwrap(), current),
                Ok(false)
            );
            assert_eq!(
                s.consume(Some(revision), revision).unwrap().sequence,
                Some(41)
            );
            assert!(s.consume(Some(revision), revision).is_none());
            s.activation = Some(a.clone());
            assert!(s.consume(Some(999), revision).is_none());
            s.activation = Some(Activation {
                at: a.at - std::time::Duration::from_secs(11),
                ..a
            });
            assert!(s.consume(Some(revision), revision).is_none());
        }
    }

    #[test]
    fn copy_permit_survives_failed_save_but_not_off_on() {
        let mut s = Session::default();
        let store =
            crate::store::Store(Mutex::new(rusqlite::Connection::open_in_memory().unwrap()));
        let old = s.copy_permit();
        assert!(s.set_auto_copy(&store, false).is_err());
        assert_eq!(old, s.copy_permit());
        store
            .0
            .lock()
            .unwrap()
            .execute_batch("CREATE TABLE settings(name TEXT PRIMARY KEY,value TEXT)")
            .unwrap();
        s.set_auto_copy(&store, false).unwrap();
        assert_eq!(s.copy_permit(), None);
        s.set_auto_copy(&store, true).unwrap();
        assert_ne!(old, s.copy_permit());
    }

    #[test]
    fn replacing_committed_round_before_dispatch_skips_the_old_write() {
        use std::sync::Barrier;
        let popup = Popup {
            session: Mutex::new(Session {
                enabled: true,
                ..Default::default()
            }),
            requests: RequestCoordinator::default(),
            update: tokio::sync::Mutex::new(()),
            testing: true,
        };
        let (ticket, _) = popup.requests.advance().unwrap();
        {
            let mut s = popup.lock().unwrap();
            s.publish(0, POINT, "甲".into());
            let selected = s.current(0).unwrap();
            selected.begin(1, "enhance", None, None).unwrap();
            selected.phase = Phase::Committing;
        }
        // 强制让重选落在写库完成和派发复制之间，不依赖调度器或真实剪贴板。
        let committed = Barrier::new(2);
        let replaced = Barrier::new(2);
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                committed.wait();
                replaced.wait();
                assert!(popup.dispatch_guard(0, 1, ticket, Some(0)).is_err());
            });
            committed.wait();
            {
                let mut s = popup.lock().unwrap();
                s.interrupt_probe();
                assert!(s.publish(1, POINT, "乙".into()));
                popup.requests.advance().unwrap();
            }
            replaced.wait();
            worker.join().unwrap();
        });
    }

    #[test]
    fn hidden_round_survives_focus_and_drops_after_valid_reselection() {
        let mut s = Session {
            enabled: true,
            ..Default::default()
        };
        s.publish(0, POINT, "私有原文".into());
        s.current(0)
            .unwrap()
            .begin(1, "enhance", None, None)
            .unwrap();
        assert!(s.blur(0).unwrap());
        s.interrupt_probe();
        assert!(!s.blur(0).unwrap());
        let old = s.current(0).unwrap();
        assert!(old.hidden);
        old.check_round(1, Phase::Running).unwrap();
        old.phase = Phase::Committing;
        assert!(old.cancel(2).is_err());
        assert!(s.publish(s.probe, POINT, "下一轮".into()));
        assert!(s.current(0).is_err());
        assert!(s.blur(1).unwrap());
        assert!(s.selection.is_none());
    }

    #[test]
    fn hidden_result_is_recoverable_without_history_and_never_serializes_original() {
        let mut s = Session {
            enabled: true,
            ..Default::default()
        };
        s.publish(0, POINT, "私有原文".into());
        let item = s.current(0).unwrap();
        item.begin(1, "concise", None, None).unwrap();
        item.preview = "未完成片段".into();
        item.settle(1, &Ok(example_delivery())).unwrap();
        assert!(item.settle(1, &Ok(example_delivery())).is_err());
        item.begin(2, "enhance", Some(1), Some("用户修改稿".into()))
            .unwrap();
        item.settle(2, &Err("请求超时，请重试".into())).unwrap();
        let snapshot = serde_json::to_string(item).unwrap();
        assert!(
            snapshot.contains("用户修改稿")
                && snapshot.contains("待确认")
                && snapshot.contains("请求超时")
        );
        assert!(!snapshot.contains("私有原文") && !snapshot.contains("未完成片段"));
        item.begin(3, "enhance", Some(1), Some("用户修改稿".into()))
            .unwrap();
        item.cancel(4).unwrap();
        assert!(item.settle(3, &Ok(example_delivery())).is_err());
        item.pinned = true;
        assert!(!s.blur(0).unwrap());
    }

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
            edit: 0,
            mode: "enhance".into(),
            delivery: example_delivery(),
        });
        assert!(s.generated_at(1).is_err());
        s.remember_edit(2, 1, "编辑稿".into(), false).unwrap();
        s.remember_edit(2, 1, "编辑稿".into(), true).unwrap();
        assert!(s.remember_edit(2, 1, "迟到编辑".into(), false).is_err());
        assert!(s.generated_at(2).unwrap().delivery.copied);
        s.remember_edit(2, 2, "新编辑".into(), false).unwrap();
        assert!(s.remember_edit(2, 1, "旧复制".into(), true).is_err());
        assert!(!s.generated_at(2).unwrap().delivery.copied);
        assert_eq!(
            s.generated_at(2).unwrap().delivery.result.optimized_text,
            "新编辑"
        );
        assert!(s.input(None, None).is_err());
        assert!(s.input(Some(2), Some(" ".into())).is_err());
        assert_eq!(s.input(Some(2), Some("丙".into())).unwrap(), "丙");
        let baseline = Baseline::capture(true, None);
        assert!(matches!(baseline, Baseline::Memory(_)));
        assert!(baseline.deliver("正文", || Ok(())).unwrap());
        let changed = Baseline::capture(true, None);
        *TEST_CLIPBOARD.lock().unwrap() = "新内容".into();
        assert!(!changed.deliver("不可覆盖", || Ok(())).unwrap());
        assert!(
            Baseline::System(None)
                .deliver("无基准", || Ok(()))
                .unwrap_err()
                .contains("无法确认")
        );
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
            "set_popup_auto_copy",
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
