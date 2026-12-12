//! 只在用户开启后观察鼠标主键的按下和释放。普通单击、窗口内操作不启动 UIA。
use super::{Anchor, LABEL, Popup, hide_empty, publish};
use crate::capture;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use windows::Win32::{
    Foundation::{HWND, POINT},
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetDoubleClickTime, VIRTUAL_KEY, VK_ESCAPE, VK_LBUTTON, VK_MBUTTON,
            VK_RBUTTON,
        },
        WindowsAndMessaging::{
            GA_ROOT, GetAncestor, GetCursorPos, GetSystemMetrics, GetWindowThreadProcessId,
            SM_CXDRAG, SM_CYDRAG, SM_SWAPBUTTON, WindowFromPoint,
        },
    },
};

/// 根据系统拖动阈值和双击间隔过滤单击，手势起止必须在同一外部窗口。
#[derive(Default)]
struct Gesture {
    down: Option<Anchor>,
    click: Option<(Anchor, Instant)>,
}

impl Gesture {
    fn release(
        &mut self,
        end: Anchor,
        now: Instant,
        threshold: (i32, i32),
        double_click: Duration,
    ) -> bool {
        let Some(start) = self.down.take().filter(|start| start.hwnd == end.hwnd) else {
            self.click = None;
            return false;
        };
        let moved =
            |a: Anchor| (a.x - end.x).abs() >= threshold.0 || (a.y - end.y).abs() >= threshold.1;
        let double = self.click.take().is_some_and(|(last, at)| {
            now.duration_since(at) <= double_click && last.hwnd == end.hwnd && !moved(last)
        });
        if moved(start) || double {
            return true;
        }
        self.click = Some((end, now));
        false
    }
}

// 子控件可能来自 WebView 的独立进程，使用顶层句柄识别本应用和实际来源窗口。
fn cursor_target() -> Option<Anchor> {
    unsafe {
        let mut point = POINT::default();
        GetCursorPos(&mut point).ok()?;
        let hwnd = GetAncestor(WindowFromPoint(point), GA_ROOT);
        (!hwnd.is_invalid()).then_some(Anchor {
            hwnd: hwnd.0 as isize,
            x: point.x,
            y: point.y,
        })
    }
}

fn external(target: &Anchor) -> bool {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(HWND(target.hwnd as *mut _), Some(&mut pid));
    }
    pid != 0 && pid != std::process::id()
}

fn pressed(button: VIRTUAL_KEY) -> bool {
    // 高位是当前状态；低位的历史点击可能已被其他进程读取。
    unsafe { GetAsyncKeyState(button.0.into()) < 0 }
}

/// 给目标控件留出完成选区更新的时间。探针在阻塞线程中运行，观察循环仍能取消旧任务。
fn schedule(app: AppHandle, id: u64, anchor: Anchor) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(90)).await;
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let popup = app.state::<Popup>();
            let canceled = || {
                !popup
                    .lock()
                    .is_ok_and(|session| session.enabled && session.version == id)
            };
            if let Some(text) =
                capture::popup_selection(anchor.hwnd, (anchor.x, anchor.y), canceled)
            {
                publish(&app, id, anchor, text);
            }
        })
        .await;
    });
}

/// 开关关闭后下一轮立刻退出，无需注册全局键鼠钩子。只在手势边界取点，不记录移动轨迹。
pub(super) async fn observe(app: AppHandle, watcher: u64) {
    let Some(own) = app
        .get_webview_window(LABEL)
        .and_then(|window| window.hwnd().ok())
        .map(|hwnd| hwnd.0 as isize)
    else {
        return;
    };
    let popup = app.state::<Popup>();
    let (primary, other, threshold, double_click) = unsafe {
        let (primary, other) = if GetSystemMetrics(SM_SWAPBUTTON) == 0 {
            (VK_LBUTTON, VK_RBUTTON)
        } else {
            (VK_RBUTTON, VK_LBUTTON)
        };
        (
            primary,
            other,
            (
                GetSystemMetrics(SM_CXDRAG).max(2),
                GetSystemMetrics(SM_CYDRAG).max(2),
            ),
            Duration::from_millis(GetDoubleClickTime().into()),
        )
    };
    // 开启开关本身的点击不能成为新手势。
    let mut was_down = pressed(primary);
    let mut was_other = false;
    let mut gesture = Gesture::default();
    let mut interacted = false;
    loop {
        tokio::time::sleep(Duration::from_millis(16)).await;
        let (id, current) = {
            let Ok(session) = popup.lock() else {
                return;
            };
            if !session.enabled || session.watcher != watcher {
                return;
            }
            (
                session.version,
                session
                    .selection
                    .as_ref()
                    .map(|s| (s.anchor.hwnd, s.pinned)),
            )
        };
        let down = pressed(primary);
        let other_down = pressed(other) || pressed(VK_MBUTTON);
        let started = down && !was_down;
        let released = !down && was_down;
        let outside_button = other_down && !was_other;
        was_down = down;
        was_other = other_down;
        let point = (started || released || outside_button)
            .then(cursor_target)
            .flatten();
        if let Some((origin, pinned)) = current {
            let foreground = capture::foreground_window();
            interacted |= foreground == own;
            // 浮窗内由前端处理 Esc，避免输入法取消组词时误关闭。固定后保留本次结果。
            let escape = !pinned && foreground == origin && pressed(VK_ESCAPE);
            let left_window = foreground != own && (interacted || foreground != origin);
            if pinned {
                gesture = Gesture::default();
                continue;
            }
            if escape || left_window {
                if popup.clear(Some(id)).unwrap_or(false) {
                    hide_empty(&app);
                }
                gesture = Gesture::default();
                interacted = false;
                if !started {
                    continue;
                }
            }
        } else {
            interacted = false;
        }

        if started || outside_button {
            if point.is_some_and(|point| point.hwnd == own) {
                gesture = Gesture::default();
                continue;
            }
            // 即使新的一次只是单击，也应撤销之前正在等待的探针。
            if popup.clear(None).unwrap_or(false) {
                hide_empty(&app);
            }
            gesture.down = point.filter(|target| started && external(target));
            if gesture.down.is_none() {
                gesture.click = None;
            }
        }
        if released {
            if let Some(end) = point
                && gesture.release(end, Instant::now(), threshold, double_click)
                && end.hwnd == capture::foreground_window()
            {
                schedule(app.clone(), id, end);
            }
            gesture.down = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_or_double_click_only_in_one_window() {
        let start = Anchor {
            hwnd: 5,
            x: 50,
            y: 100,
        };
        let now = Instant::now();
        let mut gesture = Gesture::default();
        let mut select = |millis, end| {
            gesture.down = Some(start);
            gesture.release(
                end,
                now + Duration::from_millis(millis),
                (4, 4),
                Duration::from_millis(400),
            )
        };
        assert!(!select(0, start));
        assert!(!select(500, Anchor { x: 51, ..start }));
        assert!(select(600, start));
        assert!(select(900, Anchor { x: 3, ..start }));
        assert!(select(950, Anchor { y: 105, ..start }));
        assert!(!select(
            1000,
            Anchor {
                hwnd: 7,
                x: 100,
                ..start
            }
        ));
        assert!(!select(1050, start));
    }
}
