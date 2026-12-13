//! 隐藏任务只保留在原浮窗会话。托盘动作绑定选区和轮次，轻提示只接收脱敏状态。
use super::{CHANGED, Phase, Popup, Selection, Session, hide_empty, placement};
use serde::Serialize;
use tauri::{
    AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    menu::{Menu, MenuItem},
};

pub(crate) const LABEL: &str = "selection-status";
const CHANGE: &str = "promptly-status-changed";

#[derive(Clone, Copy, PartialEq, Eq)]
struct Token {
    id: u64,
    revision: u64,
}

impl Token {
    fn of(s: &Selection) -> Self {
        Self {
            id: s.id,
            revision: s.revision,
        }
    }
    fn key(self, action: &str) -> String {
        format!("popup-{action}-{}-{}", self.id, self.revision)
    }
}

/// 菜单重建时只读取状态，不取正文。旧菜单发来的消息不能作用于后续选区。
pub(crate) fn menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let task = app.state::<Popup>().lock().ok().and_then(|s| {
        s.selection
            .as_ref()
            .filter(|s| s.hidden)
            .map(|s| (Token::of(s), s.phase == Phase::Running))
    });
    let menu = Menu::new(app)?;
    let add = |id: &str, label: &str| {
        menu.append(&MenuItem::with_id(app, id, label, true, None::<&str>)?)
    };
    add("open", "打开 Promptly")?;
    if let Some((token, can_cancel)) = task {
        add(&token.key("view"), "查看划词任务")?;
        if can_cancel {
            add(&token.key("cancel"), "取消划词任务")?;
        }
    }
    add("quit", "退出")?;
    Ok(menu)
}

#[derive(PartialEq, Debug)]
enum Change {
    Ignore,
    Restore,
    Cancel,
}

fn apply(session: &mut Session, event: &str) -> Change {
    let Some(s) = session.selection.as_mut().filter(|s| s.hidden) else {
        return Change::Ignore;
    };
    let token = Token::of(s);
    if event == token.key("view") {
        s.hidden = false;
        s.notify = false;
        s.restored = s.restored.wrapping_add(1);
        session.interrupt_probe();
        Change::Restore
    } else if event == token.key("cancel") && s.phase == Phase::Running {
        session.invalidate();
        Change::Cancel
    } else {
        Change::Ignore
    }
}

/// 找回只切换可见性。取消与网络提交使用同一锁序，不能重复触发副作用。
pub(crate) fn action(app: &AppHandle, event: &str) {
    let popup = app.state::<Popup>();
    let change = {
        let Ok(mut s) = popup.lock() else {
            return;
        };
        let change = apply(&mut s, event);
        if change == Change::Cancel {
            let _ = popup.requests.advance();
        }
        change
    };
    match change {
        Change::Restore => {
            sync(app);
            let _ = app.emit_to(super::LABEL, CHANGED, ());
        }
        Change::Cancel => hide_empty(app),
        Change::Ignore => {}
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct Notice {
    id: u64,
    revision: u64,
    concise: bool,
    copied: bool,
    reason: Option<&'static str>,
    failed: bool,
    history_warning: bool,
}

fn notice(s: &Selection) -> Option<Notice> {
    if !s.hidden || !s.notify || s.phase != Phase::Idle {
        return None;
    }
    let delivery = s
        .generated
        .as_ref()
        .filter(|g| g.version == s.revision)
        .map(|g| &g.delivery);
    Some(Notice {
        id: s.id,
        revision: s.revision,
        concise: s.mode.as_deref() == Some("concise"),
        copied: delivery.is_some_and(|r| r.copied),
        // 通知仅传固定分类，不透传底层错误或剪贴板内容。
        reason: delivery
            .and_then(|r| r.copy_warning.as_deref())
            .map(|w| match w {
                "自动复制已关闭，请手动复制" => "disabled",
                "剪贴板已变化，请手动复制" => "changed",
                "无法确认剪贴板状态，请手动复制" => "unverified",
                _ if w.starts_with("复制结果未知") => "unknown",
                _ => "failed",
            }),
        failed: s.error.is_some(),
        history_warning: delivery.is_some_and(|r| r.result.history_warning.is_some()),
    })
}

/// 提示页首次载入可能错过事件，订阅后再取一次当前状态。此处不传递任何原始错误。
#[tauri::command]
pub(crate) fn background_notice(popup: State<'_, Popup>) -> Option<Notice> {
    popup.lock().ok()?.selection.as_ref().and_then(notice)
}

/// 正文窗口始终保持隐藏。独立提示窗口不可点击，不进入任务栏或键盘焦点。
fn ensure_notice(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window(LABEL) {
        return Ok(window);
    }
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title("Promptly 提示")
        .inner_size(312., 88.)
        .visible(false)
        .focused(false)
        .decorations(false)
        .shadow(false)
        .resizable(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .disable_drag_drop_handler()
        .build()?;
    window.set_ignore_cursor_events(true)?;
    Ok(window)
}

/// 所有窗口调用都在取出状态后完成，避免从后台线程持锁等待 UI。
pub(super) fn sync(app: &AppHandle) {
    let app = app.clone();
    let _ = app.clone().run_on_main_thread(move || {
        let popup = app.state::<Popup>();
        if popup.testing {
            return;
        }
        if let Some(tray) = app.tray_by_id("promptly")
            && let Ok(updated) = menu(&app)
        {
            let _ = tray.set_menu(Some(updated));
        }
        let show = popup
            .lock()
            .is_ok_and(|s| s.selection.as_ref().and_then(notice).is_some());
        if show {
            if let Ok(window) = ensure_notice(&app) {
                let _ = window.emit(CHANGE, ());
            }
        } else if let Some(window) = app.get_webview_window(LABEL) {
            placement::hide(&window);
        }
    });
}

/// 页面完成布局才显示。过期的加载回调或定时器不得打开或隐藏其他任务的提示。
#[tauri::command]
pub(crate) fn show_notice(
    app: AppHandle,
    window: WebviewWindow,
    popup: State<'_, Popup>,
    id: u64,
    revision: u64,
) -> Result<(), String> {
    let token = Token { id, revision };
    let (anchor, status) = {
        let mut session = popup.lock()?;
        let s = session.current(id)?;
        let Some(status) = notice(s).filter(|_| Token::of(s) == token) else {
            return Ok(());
        };
        (s.anchor, status)
    };
    placement::show_notice(&window, anchor)?;
    let seconds = if status.copied && !status.history_warning {
        2
    } else {
        4
    };
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
        let popup = app.state::<Popup>();
        let expired = popup.lock().is_ok_and(|mut session| {
            if let Some(s) = session
                .selection
                .as_mut()
                .filter(|s| Token::of(s) == token && s.notify)
            {
                s.notify = false;
                return true;
            }
            false
        });
        if expired {
            sync(&app);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::popup::{Anchor, allows};
    const POINT: Anchor = Anchor {
        hwnd: 1,
        x: 5,
        y: 6,
    };

    #[test]
    fn no_business_commands_or_raw_content_in_notification() {
        for cmd in [
            "get_settings",
            "copy_selection",
            "selection_snapshot",
            "optimize",
            "save_key",
            "list_history",
        ] {
            assert!(!allows(LABEL, cmd));
        }
        assert!(allows(LABEL, "background_notice"));
        assert!(!allows("main", "show_notice"));
        let mut session = Session {
            enabled: true,
            ..Default::default()
        };
        session.publish(0, POINT, "原文".into());
        let s = session.current(0).unwrap();
        s.begin(1, "enhance", None, None).unwrap();
        s.hidden = true;
        s.settle(1, &Err("含有敏感文字的服务错误".into())).unwrap();
        let status = notice(s).unwrap();
        let payload = serde_json::to_string(&status).unwrap();
        assert!(status.failed && !status.copied);
        assert!(!payload.contains("敏感") && !payload.contains("原文"));
        assert_eq!(apply(&mut session, "popup-cancel-0-1"), Change::Ignore);
        assert_eq!(apply(&mut session, "popup-view-0-1"), Change::Restore);
        assert!(notice(session.current(0).unwrap()).is_none());
    }

    /// 真实会话状态、历史写入和托盘动作共用一份交付，找回不能再次提交。
    #[test]
    fn hidden_generation_restore_then_preview_under_changed_settings() {
        let store = crate::Store::open(std::path::Path::new(":memory:")).unwrap();
        store.save_history_enabled(true).unwrap();
        let mut session = Session {
            enabled: true,
            ..Default::default()
        };
        assert!(session.publish(0, POINT, "原文".into()));
        let original = session
            .current(0)
            .unwrap()
            .begin(1, "enhance", None, None)
            .unwrap();
        let permit = store.history_permit().unwrap();
        session.blur(0).unwrap();
        let result = crate::PendingGeneration {
            permit,
            original,
            mode: "enhance".into(),
            model: "demo".into(),
            result: crate::model::Optimized {
                optimized_text: "保留……".into(),
                questions: vec!["问题".into()],
            },
        }
        .commit(&store);
        let s = session.current(0).unwrap();
        s.settle(
            1,
            &Ok(crate::popup::PopupResult {
                result,
                copied: false,
                copy_warning: Some("剪贴板已变化，请手动复制".into()),
            }),
        )
        .unwrap();
        assert_eq!(notice(s).unwrap().reason, Some("changed"));
        assert_eq!(apply(&mut session, "popup-view-0-1"), Change::Restore);
        assert_eq!(apply(&mut session, "popup-view-0-1"), Change::Ignore);
        store.save_history_enabled(false).unwrap();
        let records = store
            .filtered_history("保留", None, Some("enhance"))
            .unwrap();
        assert_eq!(records.total, 1);
        assert_eq!(records.items[0].questions, ["问题"]);
        assert_eq!(
            records.items[0].result,
            session
                .current(0)
                .unwrap()
                .generated_at(1)
                .unwrap()
                .delivery
                .result
                .optimized_text
        );
    }

    #[test]
    fn tray_restores_current_task_once_and_rejects_stale_actions() {
        let mut session = Session {
            enabled: true,
            ..Default::default()
        };
        session.publish(0, POINT, "甲".into());
        session
            .current(0)
            .unwrap()
            .begin(1, "concise", None, None)
            .unwrap();
        session.blur(0).unwrap();
        assert_eq!(apply(&mut session, "popup-view-0-1"), Change::Restore);
        assert_eq!(apply(&mut session, "popup-view-0-1"), Change::Ignore);
        assert!(session.current(0).unwrap().phase == Phase::Running);
        session.blur(0).unwrap();
        session.interrupt_probe();
        let next = session.probe;
        session.publish(next, POINT, "乙".into());
        session
            .current(next)
            .unwrap()
            .begin(1, "enhance", None, None)
            .unwrap();
        session.blur(next).unwrap();
        assert_eq!(apply(&mut session, "popup-cancel-0-1"), Change::Ignore);
        assert_eq!(
            apply(&mut session, &format!("popup-cancel-{next}-1")),
            Change::Cancel
        );
        assert!(session.selection.is_none());
    }
}
