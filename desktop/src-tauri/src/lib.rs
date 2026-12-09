mod capture;
mod clipboard;
mod credentials;
mod generation;
mod model;
mod store;

use generation::GenerationGate;
use serde::Serialize;
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};
use store::{HistoryItem, Settings, Store};
use tauri::{Emitter, Manager, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

/// 若由主程序启动为 UI Automation 隔离探针，则执行探针并退出。
pub fn run_worker() -> bool {
    capture::worker_main() || clipboard::worker_main()
}

struct AppState {
    store: Store,
    // 请求编号同时保护取消和历史写入，避免旧响应产生可见副作用。
    revision: GenerationGate,
    capture_revision: AtomicU64,
    pending_capture: Mutex<Option<Result<capture::Captured, String>>>,
    shortcut_error: Mutex<Option<String>>,
    shortcut_update: Mutex<()>,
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

// 隔离窗口站写入测试尚被系统拒绝；通过真实隔离验收前不能自动修改用户剪贴板。
const AUTO_COPY_VALIDATED: bool = false;

/// 返回普通设置和凭据状态；绝不将已保存的 Key 交给前端。
#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Result<PublicSettings, String> {
    Ok(PublicSettings {
        settings: state.store.settings()?,
        key_configured: credentials::read()?.is_some(),
        shortcut_error: state
            .shortcut_error
            .lock()
            .map_err(|_| "快捷键状态不可用")?
            .clone(),
    })
}

/// 读取一次快捷键捕获结果；成功后从内存槽清除，避免重复处理。
#[tauri::command]
fn take_capture(state: State<'_, AppState>) -> Result<Option<capture::Captured>, String> {
    match state
        .pending_capture
        .lock()
        .map_err(|_| "捕获结果不可用")?
        .take()
    {
        Some(Ok(value)) => Ok(Some(value)),
        Some(Err(error)) => Err(error),
        None => Ok(None),
    }
}

/// 替换全局快捷键；若新快捷键冲突，保持旧快捷键和配置不变。
#[tauri::command]
fn save_shortcut(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    shortcut: String,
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
    if next == settings.shortcut {
        if !app.global_shortcut().is_registered(next) {
            app.global_shortcut()
                .register(next)
                .map_err(|_| "快捷键无效或已被其他应用占用")?;
            if let Ok(mut status) = state.shortcut_error.lock() {
                *status = None;
            }
        }
        return Ok(settings);
    }
    app.global_shortcut()
        .register(next)
        .map_err(|_| "快捷键无效或已被其他应用占用")?;
    let had_old = app
        .global_shortcut()
        .is_registered(settings.shortcut.as_str());
    if had_old
        && app
            .global_shortcut()
            .unregister(settings.shortcut.as_str())
            .is_err()
    {
        let _ = app.global_shortcut().unregister(next);
        return Err("无法替换原快捷键，已保留原设置".into());
    }
    let old = settings.shortcut.clone();
    settings.shortcut = next.to_string();
    if let Err(error) = state.store.save_shortcut(&settings.shortcut) {
        let _ = app.global_shortcut().unregister(next);
        if had_old && app.global_shortcut().register(old.as_str()).is_err() {
            if let Ok(mut status) = state.shortcut_error.lock() {
                *status = Some("快捷键恢复失败，请重新设置".into());
            }
            return Err("设置保存失败，原快捷键恢复失败，请重新设置".into());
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
fn save_key(key: String) -> Result<(), String> {
    credentials::save(&key)
}

/// 删除本应用保存的密钥。
#[tauri::command]
fn delete_key() -> Result<(), String> {
    credentials::delete()
}

/// 为新请求分配版本号；原有请求随后返回时不得保存结果。
#[tauri::command]
async fn begin_operation(
    state: State<'_, AppState>,
    from_capture: bool,
    clipboard_marker: Option<clipboard::Marker>,
) -> Result<OperationStart, String> {
    let ticket = state.revision.advance()?;
    // 手动请求建立新基准；快捷键请求沿用捕获时的基准，不得悄悄重置。
    let marker = if !AUTO_COPY_VALIDATED {
        None
    } else if from_capture {
        clipboard_marker
    } else {
        tauri::async_runtime::spawn_blocking(clipboard::snapshot)
            .await
            .ok()
            .flatten()
    };
    if !state.revision.is_current(ticket)? {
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
    state.revision.advance()?;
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
    if !state.revision.is_current(ticket)? {
        return Err("请求已取消或被新请求取代".into());
    }
    let settings = state.store.settings()?;
    let key = credentials::read()?.ok_or("请先配置 OpenAI API Key")?;
    if !state.revision.is_current(ticket)? {
        return Err("请求已取消或被新请求取代".into());
    }
    let result = model::optimize(&key, &settings.model, &original, &mode).await?;
    let (history_id, history_warning) = state
        .revision
        .if_current(ticket, || {
            Ok(
                match state.store.save_history(
                    &original,
                    &result.optimized_text,
                    &mode,
                    &settings.model,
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
    if text.trim().is_empty() {
        return Err("没有可复制的结果".into());
    }
    let copied_text = text.clone();
    // 系统剪贴板可能被其他进程占用，放到后台执行，避免阻塞桌面事件循环。
    tauri::async_runtime::spawn_blocking(move || {
        let mut clipboard = arboard::Clipboard::new().map_err(|_| "剪贴板不可用")?;
        clipboard
            .set_text(&copied_text)
            .map_err(|_| "复制失败，请重试")
    })
    .await
    .map_err(|_| "复制失败，请重试")??;
    let history_warning = history_id.and_then(|id| state.store.update_history(id, &text).err());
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
    if !AUTO_COPY_VALIDATED {
        return Ok("unverified".into());
    }
    let Some(marker) = marker else {
        return Ok("skipped".into());
    };
    // 锁住请求版本直到提交或跳过，避免旧请求在新请求之后覆盖剪贴板。
    let copied = state
        .revision
        .if_current(ticket, || clipboard::copy_if_unchanged(marker, text))?
        .unwrap_or(false);
    Ok(if copied { "copied" } else { "skipped" }.into())
}

/// 查询已启用时保存的本地历史。
#[tauri::command]
fn list_history(state: State<'_, AppState>) -> Result<Vec<HistoryItem>, String> {
    state.store.list_history()
}

/// 删除指定记录或清空本地历史。
#[tauri::command]
fn delete_history(state: State<'_, AppState>, id: Option<i64>) -> Result<(), String> {
    state.store.delete_history(id)
}

/// 启动本地窗口和受限 IPC，数据目录由系统提供。
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    // 在显示本应用之前记录目标，避免浮窗抢占焦点后读错控件。
                    let hwnd = capture::foreground_window();
                    let sequence = capture::clipboard_sequence();
                    let handle = app.clone();
                    let state = app.state::<AppState>();
                    let _ = state.revision.advance();
                    let revision = state.capture_revision.fetch_add(1, Ordering::SeqCst) + 1;
                    std::thread::spawn(move || {
                        let value = capture::capture(hwnd, sequence, AUTO_COPY_VALIDATED, || {
                            handle
                                .state::<AppState>()
                                .capture_revision
                                .load(Ordering::SeqCst)
                                != revision
                        });
                        let state = handle.state::<AppState>();
                        if state.capture_revision.load(Ordering::SeqCst) != revision {
                            return;
                        }
                        if let Ok(mut pending) = state.pending_capture.lock() {
                            *pending = Some(value);
                        }
                        if let Some(window) = handle.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.set_focus();
                        }
                        let _ = handle.emit("promptly-capture", ());
                    });
                })
                .build(),
        )
        .setup(|app| {
            let directory = app.path().app_data_dir()?;
            std::fs::create_dir_all(&directory)?;
            let store =
                Store::open(&directory.join("promptly.sqlite3")).map_err(std::io::Error::other)?;
            let shortcut = store.settings().map_err(std::io::Error::other)?.shortcut;
            app.manage(AppState {
                store,
                revision: GenerationGate::default(),
                capture_revision: AtomicU64::new(0),
                pending_capture: Mutex::new(None),
                shortcut_error: Mutex::new(None),
                shortcut_update: Mutex::new(()),
            });
            if app.global_shortcut().register(shortcut.as_str()).is_err() {
                if let Ok(mut status) = app.state::<AppState>().shortcut_error.lock() {
                    *status = Some("快捷键注册失败，请在设置中修改".into());
                }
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
                let _ = state.revision.advance();
                state.capture_revision.fetch_add(1, Ordering::SeqCst);
                if let Ok(mut pending) = state.pending_capture.lock() {
                    *pending = None;
                }
                let _ = window.emit("promptly-cancel", ());
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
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
            save_shortcut
        ])
        .run(tauri::generate_context!())
        .expect("启动 Promptly 失败");
}
