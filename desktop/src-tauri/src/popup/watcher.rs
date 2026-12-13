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

/// 只在浮窗收到按下事件时查询对应按键，不安装全局键盘监听。
pub(super) fn activation_held(hwnd: isize, kind: &str) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_RETURN, VK_SPACE};
    match kind {
        "pointer" => {
            cursor_target().is_some_and(|p| p.hwnd == hwnd)
                && pressed(if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
                    VK_RBUTTON
                } else {
                    VK_LBUTTON
                })
        }
        "Enter" | " " => {
            capture::foreground_window() == hwnd
                && pressed(if kind == "Enter" { VK_RETURN } else { VK_SPACE })
        }
        _ => false,
    }
}

fn pressed(button: VIRTUAL_KEY) -> bool {
    // 高位是当前状态；低位的历史点击可能已被其他进程读取。
    unsafe { GetAsyncKeyState(button.0.into()) < 0 }
}

/// 松手立即启动独立探针，由探针复核选区稳定性。观察循环仍能撤销过期读取。
fn schedule(app: AppHandle, id: u64, anchor: Anchor) {
    tauri::async_runtime::spawn_blocking(move || {
        let popup = app.state::<Popup>();
        let canceled = || {
            app.state::<crate::InputProtection>().active()
                || !popup
                    .lock()
                    .is_ok_and(|session| session.enabled && session.probe == id)
        };
        if let Some(text) = capture::popup_selection(anchor.hwnd, (anchor.x, anchor.y), canceled) {
            publish(&app, id, anchor, text);
        }
    });
}

/// 托盘菜单关闭时前台会经过短暂切换。宽限期内更新基准，之后再切到其他应用即视为离开。
fn left_window(base: &mut isize, foreground: isize, own: isize, restoring: bool) -> bool {
    if foreground == own || (restoring && foreground != 0 && *base != own) {
        *base = foreground;
    }
    foreground != 0 && foreground != *base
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
    let mut focus_base = 0;
    let mut deferred_leave = false;
    let mut previous = None;
    let mut inner_press = false;
    let mut grace = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_millis(16)).await;
        let (probe, current) = {
            let Ok(session) = popup.lock() else {
                return;
            };
            if !session.enabled || session.watcher != watcher {
                return;
            }
            (
                session.probe,
                session
                    .selection
                    .as_ref()
                    .filter(|s| !s.hidden)
                    .map(|s| (s.id, s.anchor.hwnd, s.pinned, s.restored, s.phase)),
            )
        };
        let down = pressed(primary);
        let other_down = pressed(other) || pressed(VK_MBUTTON);
        // 敏感操作期间丢弃手势边界，退出后不能补发此前的按下。
        if app.state::<crate::InputProtection>().active() {
            was_down = down;
            was_other = other_down;
            gesture = Gesture::default();
            continue;
        }
        let started = down && !was_down;
        let released = !down && was_down;
        let outside_button = other_down && !was_other;
        was_down = down;
        was_other = other_down;
        let point = (started || released || outside_button)
            .then(cursor_target)
            .flatten();
        let own_point = point.is_some_and(|p| p.hwnd == own);
        let outside = (started || outside_button) && !own_point;
        if let Some((id, origin, pinned, restored, phase)) = current {
            // 托盘找回后重新观察前台，不能把触发找回的鼠标操作当作外部新手势。
            if previous != Some((id, restored)) {
                previous = Some((id, restored));
                focus_base = origin;
                deferred_leave = false;
                inner_press = false;
                grace = Instant::now() + Duration::from_millis(if restored > 0 { 180 } else { 0 });
                gesture = Gesture::default();
            }
            let foreground = capture::foreground_window();
            if started && own_point {
                inner_press = true;
            }
            if released && inner_press {
                // 保护按钮松手后、生成命令尚在 IPC 队列中的短暂间隔。
                grace = Instant::now() + Duration::from_millis(100);
                inner_press = false;
            }
            if pinned {
                gesture = Gesture::default();
                continue;
            }
            let waiting = Instant::now() < grace;
            let left = left_window(&mut focus_base, foreground, own, restored > 0 && waiting);
            deferred_leave |= outside;
            if (deferred_leave || left) && (phase != super::Phase::Idle || !waiting) {
                popup.blur(&app, id);
            } else if !waiting
                && restored == 0
                && foreground == origin
                && focus_base == origin
                && phase == super::Phase::Idle
                && pressed(VK_ESCAPE)
            {
                if popup.clear(Some(id)).unwrap_or(false) {
                    hide_empty(&app);
                }
                gesture = Gesture::default();
                continue;
            }
        } else {
            previous = None;
        }
        if started || outside_button {
            if own_point {
                gesture = Gesture::default();
                continue;
            }
            if let Ok(mut session) = popup.lock() {
                session.interrupt_probe();
            }
            gesture.down = point.filter(|target| {
                started
                    && app
                        .state::<crate::InputProtection>()
                        .accepts(|| external(target))
            });
            if gesture.down.is_none() {
                gesture.click = None;
            }
        }
        if released {
            if let Some(end) = point
                && gesture.release(end, Instant::now(), threshold, double_click)
                && end.hwnd == capture::foreground_window()
            {
                schedule(app.clone(), probe, end);
            }
            gesture.down = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_follows_the_new_foreground_without_needing_a_popup_click() {
        let mut base = 1;
        assert!(!left_window(&mut base, 2, 4, true));
        assert!(!left_window(&mut base, 3, 4, true));
        assert!(!left_window(&mut base, 3, 4, false));
        assert!(left_window(&mut base, 2, 4, false));
        assert!(!left_window(&mut base, 4, 4, false));
        assert!(left_window(&mut base, 3, 4, false));
    }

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
