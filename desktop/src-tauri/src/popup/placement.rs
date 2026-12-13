//! 浮窗的测量值是 CSS 像素，鼠标和显示器工作区使用 Windows 物理像素。
use super::Anchor;
use tauri::WebviewWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
};

pub(super) const WIDTH: f64 = 400.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

/// 用最大展开高度决定方向，防止结果增长到一半时整窗翻到鼠标另一侧。
fn bounds(anchor: Anchor, work: Rect, scale: f64, css_width: f64, css_height: f64) -> Rect {
    let px = |value: f64| (value * scale).ceil() as i32;
    let width = px(css_width.clamp(240.0, WIDTH)).min(work.width);
    let limit = (work.height as f64 * 0.45).floor() as i32;
    let height = px(css_height.max(48.0)).min(limit);
    let right = work.x + work.width - width;
    let bottom = work.y + work.height - height;
    let gap = px(5.0);
    let below = anchor.y + gap;
    let above = anchor.y - gap - height;
    let y = if below + limit <= work.y + work.height || anchor.y - gap - limit < work.y {
        below
    } else {
        above
    };
    Rect {
        x: (anchor.x - px(35.0)).clamp(work.x, right),
        y: y.clamp(work.y, bottom),
        width,
        height,
    }
}

/// 原生工作区包含任务栏避让，向下取整为 CSS 像素，避免页面比可见窗口多出一行。
pub(super) fn max_height(window: &WebviewWindow, anchor: Anchor) -> Option<f64> {
    let monitor = window
        .monitor_from_point(anchor.x.into(), anchor.y.into())
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())?;
    Some((monitor.work_area().size.height as f64 * 0.45 / monitor.scale_factor()).floor())
}

/// 直接使用不激活的窗口定位，避免 Windows 把键盘焦点和选区移到新弹出的 WebView。
pub(super) fn show(
    window: &WebviewWindow,
    anchor: Anchor,
    width: f64,
    height: f64,
) -> Result<(), String> {
    if !width.is_finite() || !height.is_finite() || height <= 0.0 {
        return Err("浮窗高度无效".into());
    }
    let monitor = window
        .monitor_from_point(anchor.x.into(), anchor.y.into())
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())
        .ok_or("无法确定划词所在的显示器")?;
    let area = monitor.work_area();
    let work = Rect {
        x: area.position.x,
        y: area.position.y,
        width: area.size.width as i32,
        height: area.size.height as i32,
    };
    let rect = bounds(anchor, work, monitor.scale_factor(), width, height);
    let hwnd = window.hwnd().map_err(|_| "浮窗不可用")?;
    unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
        .map_err(|_| "无法显示划词浮窗".to_string())
    }
}

/// 在原选区所在屏幕的右下角显示短时状态，不移动前台焦点。
pub(super) fn show_notice(window: &WebviewWindow, anchor: Anchor) -> Result<(), String> {
    let monitor = window
        .monitor_from_point(anchor.x.into(), anchor.y.into())
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())
        .ok_or("无法确定显示器")?;
    let area = monitor.work_area();
    let px = |value: f64| (value * monitor.scale_factor()).ceil() as i32;
    let w = px(312.).min(area.size.width as i32);
    let h = px(88.).min(area.size.height as i32);
    let x = area.position.x + (area.size.width as i32 - w - px(18.)).max(0);
    let y = area.position.y + (area.size.height as i32 - h - px(12.)).max(0);
    let hwnd = window.hwnd().map_err(|_| "提示窗口不可用")?;
    unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
        .map_err(|_| "无法显示提示".into())
    }
}

/// 显示和隐藏都交给原生窗口，避免框架缓存的初始隐藏状态使后续隐藏被忽略。
pub(super) fn hide(window: &WebviewWindow) {
    if let Ok(hwnd) = window.hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_negative_monitor_origins_taskbar_scaling_and_screen_edges() {
        let work = Rect {
            x: -1920,
            y: -100,
            width: 1920,
            height: 1040,
        };
        let point = |x, y| Anchor { hwnd: 7, x, y };
        let small = bounds(point(-1, 939), work, 1.0, 288.0, 68.0);
        assert_eq!((small.width, small.height, small.x), (288, 68, -288));
        let top = bounds(point(-1919, -100), work, 1.5, WIDTH, 180.0);
        assert_eq!(
            top,
            Rect {
                x: -1920,
                y: -92,
                width: 600,
                height: 270
            }
        );
        let bottom = bounds(point(-2, 937), work, 1.5, WIDTH, 360.0);
        assert_eq!(bottom.x + bottom.width, 0);
        assert!(bottom.y + bottom.height < 937);
        for (x, y) in [(-1900, -110), (-200, 1000), (-950, 430)] {
            let rect = bounds(point(x, y), work, 2.0, WIDTH, 800.0);
            assert_eq!(rect.height, 468);
            assert!(rect.x >= work.x && rect.x + rect.width <= 0);
            assert!(rect.y >= work.y && rect.y + rect.height <= 940);
        }
        for scale in [1.0, 1.5, 2.0] {
            let anchor = point(-520, 600);
            let initial = bounds(anchor, work, scale, WIDTH, 70.0);
            let expanded = bounds(anchor, work, scale, WIDTH, 900.0);
            assert_eq!(initial.y + initial.height, expanded.y + expanded.height);
            assert_eq!(initial.width, expanded.width);
            assert_eq!(expanded.height, 468);
            assert!(initial.y < anchor.y);
        }
    }
}
