use crate::clipboard::{self, Marker};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::System::{
    Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, SAFEARRAY,
    },
    Ole::{
        SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetLBound,
        SafeArrayGetUBound,
    },
};
use windows::Win32::UI::{
    Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern,
        UIA_TextPatternId,
    },
    WindowsAndMessaging::GetForegroundWindow,
};

const WORKER_ARG: &str = "--promptly-selection-worker";
const WORKER_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TEXT: usize = 1_000_000;

#[derive(Debug, Serialize, Deserialize)]
struct WorkerResult {
    status: String,
    identity: Vec<i32>,
    text: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Captured {
    pub text: String,
    pub source: String,
    pub clipboard_marker: Option<Marker>,
}

/// 在快捷键触发时记录前台窗口；不会主动读取或修改剪贴板内容。
pub fn foreground_window() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

/// 快捷键触发时记录剪贴板变化标识；零值视为不可用。
pub fn clipboard_sequence() -> Option<u32> {
    clipboard_win::seq_num().map(|value| value.get())
}

/// 判断当前进程是否作为隔离探针启动，并在完成后退出而不启动桌面界面。
pub fn worker_main() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) != Some(WORKER_ARG) {
        return false;
    }
    let hwnd = args
        .get(2)
        .and_then(|value| value.parse::<isize>().ok())
        .unwrap_or(0);
    let selection = args.get(3).map(String::as_str) == Some("selection");
    let result = inspect(hwnd, selection).unwrap_or(WorkerResult {
        status: "unavailable".into(),
        identity: vec![],
        text: None,
    });
    if let Ok(json) = serde_json::to_string(&result) {
        println!("{json}");
    }
    true
}

/// 先验证目标和密码属性，再隔离读取选区；仅能确认目标身份时使用剪贴板兜底。
pub fn capture<F: Fn() -> bool>(
    hwnd: isize,
    initial_sequence: Option<u32>,
    track_clipboard: bool,
    canceled: F,
) -> Result<Captured, String> {
    if hwnd == 0 || foreground_window() != hwnd {
        return Err("无法确认当前目标窗口".into());
    }
    let initial = run_worker(hwnd, false).ok_or("无法确认输入控件；请使用手动工作区")?;
    if canceled() {
        return Err("捕获已取消".into());
    }
    if initial.status == "protected" {
        return Err("受保护的输入框不支持读取".into());
    }
    if initial.status != "ready" || initial.identity.is_empty() {
        return Err("无法确认输入控件；请使用手动工作区".into());
    }
    let selection = run_worker(hwnd, true);
    if canceled() {
        return Err("捕获已取消".into());
    }
    if let Some(ref result) = selection {
        if result.status == "protected" {
            return Err("受保护的输入框不支持读取".into());
        }
        if result.status != "unavailable" && result.identity != initial.identity {
            return Err("焦点已变化，请重试".into());
        }
        if result.status == "selected" {
            let text = result.text.clone().ok_or("无法读取选区")?;
            let final_check = run_worker(hwnd, false).ok_or("无法重新确认输入控件")?;
            if canceled() {
                return Err("捕获已取消".into());
            }
            if !same_safe_target(&initial, &final_check) || foreground_window() != hwnd {
                return Err("焦点或输入控件已变化，请重试".into());
            }
            let marker = track_clipboard
                .then(clipboard::snapshot)
                .flatten()
                .filter(|marker| marker.matches_sequence(initial_sequence));
            return Ok(Captured {
                text,
                source: "选区".into(),
                clipboard_marker: marker,
            });
        }
        if result.status == "too_long" {
            return Err("选区过长，请分段处理或使用手动工作区".into());
        }
    }
    // 读取失败可能是子进程崩溃；重新检查同一控件和密码属性后才允许兜底。
    let recheck = run_worker(hwnd, false).ok_or("无法重新确认输入控件；请使用手动工作区")?;
    if canceled() {
        return Err("捕获已取消".into());
    }
    if !same_safe_target(&initial, &recheck) || foreground_window() != hwnd {
        return Err("焦点或输入控件已变化，请重试".into());
    }
    let (text, marker) = clipboard::read(track_clipboard)?;
    if canceled() {
        return Err("捕获已取消".into());
    }
    if text.trim().is_empty() {
        return Err("剪贴板为空，请先复制文字".into());
    }
    if text.len() > MAX_TEXT {
        return Err("剪贴板内容过长，请分段处理".into());
    }
    let final_check = run_worker(hwnd, false).ok_or("无法重新确认输入控件")?;
    if canceled() {
        return Err("捕获已取消".into());
    }
    if !same_safe_target(&initial, &final_check) || foreground_window() != hwnd {
        return Err("焦点或输入控件已变化，请重试".into());
    }
    Ok(Captured {
        text,
        source: "剪贴板".into(),
        clipboard_marker: marker,
    })
}

// 两次检查均明确非受保护且运行时标识一致，才允许继续处理。
fn same_safe_target(initial: &WorkerResult, current: &WorkerResult) -> bool {
    initial.status == "ready"
        && current.status == "ready"
        && !initial.identity.is_empty()
        && initial.identity == current.identity
}

// 单次探针独立运行，避免不稳定的 UI Automation 提供程序卡死主进程。
fn run_worker(hwnd: isize, selection: bool) -> Option<WorkerResult> {
    let exe = std::env::current_exe().ok()?;
    let mut child = Command::new(exe)
        .args([
            WORKER_ARG,
            &hwnd.to_string(),
            if selection { "selection" } else { "preflight" },
        ])
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut result = Vec::new();
        let _ = stdout
            .by_ref()
            .take((MAX_TEXT * 6 + 65536) as u64)
            .read_to_end(&mut result);
        result
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().ok()?;
                if !status.success() {
                    return None;
                }
                return serde_json::from_slice(&bytes).ok();
            }
            Ok(None) if started.elapsed() < WORKER_TIMEOUT => {
                thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}

// UIA 运行时标识用于防止同一窗口内的焦点切换导致误读其他控件。
unsafe fn runtime_id(element: &IUIAutomationElement) -> windows::core::Result<Vec<i32>> {
    struct ArrayGuard(*mut SAFEARRAY);
    impl Drop for ArrayGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = SafeArrayDestroy(self.0);
            }
        }
    }
    unsafe {
        let array = ArrayGuard(element.GetRuntimeId()?);
        if array.0.is_null() || SafeArrayGetDim(array.0) != 1 {
            return Ok(vec![]);
        }
        let lower = SafeArrayGetLBound(array.0, 1)?;
        let upper = SafeArrayGetUBound(array.0, 1)?;
        if upper < lower || upper - lower > 64 {
            return Ok(vec![]);
        }
        let mut ids = Vec::new();
        for index in lower..=upper {
            let mut value = 0i32;
            SafeArrayGetElement(array.0, &index, (&mut value as *mut i32).cast())?;
            ids.push(value);
        }
        Ok(ids)
    }
}

// 子进程中运行 UIA；返回值仅经匿名管道传递，不写入日志或磁盘。
fn inspect(hwnd: isize, selection: bool) -> windows::core::Result<WorkerResult> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let empty = |status: &str| WorkerResult {
                status: status.into(),
                identity: vec![],
                text: None,
            };
            if hwnd == 0 || foreground_window() != hwnd {
                return Ok(empty("unavailable"));
            }
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let focused = automation.GetFocusedElement()?;
            if focused.CurrentIsPassword()?.as_bool() {
                return Ok(empty("protected"));
            }
            let walker = automation.RawViewWalker()?;
            let mut current = Some(focused.clone());
            let mut belongs = false;
            while let Some(element) = current {
                if element.CurrentNativeWindowHandle()?.0 as isize == hwnd {
                    belongs = true;
                    break;
                }
                current = walker.GetParentElement(&element).ok();
            }
            if !belongs || foreground_window() != hwnd {
                return Ok(empty("unavailable"));
            }
            let identity = runtime_id(&focused)?;
            if identity.is_empty() {
                return Ok(empty("unavailable"));
            }
            if !selection {
                return Ok(WorkerResult {
                    status: "ready".into(),
                    identity,
                    text: None,
                });
            }
            let pattern: IUIAutomationTextPattern =
                match focused.GetCurrentPatternAs(UIA_TextPatternId) {
                    Ok(value) => value,
                    Err(_) => {
                        return Ok(WorkerResult {
                            status: "unsupported".into(),
                            identity,
                            text: None,
                        });
                    }
                };
            let ranges = pattern.GetSelection()?;
            if ranges.Length()? != 1 {
                return Ok(WorkerResult {
                    status: "unsupported".into(),
                    identity,
                    text: None,
                });
            }
            let text = ranges
                .GetElement(0)?
                .GetText((MAX_TEXT + 1) as i32)?
                .to_string();
            let status = if text.len() > MAX_TEXT {
                "too_long"
            } else if text.trim().is_empty() {
                "empty"
            } else {
                "selected"
            };
            Ok(WorkerResult {
                status: status.into(),
                identity,
                text: if status == "selected" {
                    Some(text)
                } else {
                    None
                },
            })
        })();
        CoUninitialize();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(status: &str, identity: &[i32]) -> WorkerResult {
        WorkerResult {
            status: status.into(),
            identity: identity.to_vec(),
            text: None,
        }
    }

    #[test]
    fn protected_unknown_or_changed_focus_never_passes_recheck() {
        let original = target("ready", &[1, 2]);
        assert!(same_safe_target(&original, &target("ready", &[1, 2])));
        assert!(!same_safe_target(&original, &target("protected", &[1, 2])));
        assert!(!same_safe_target(&original, &target("unavailable", &[])));
        assert!(!same_safe_target(&original, &target("ready", &[1, 3])));
        assert!(!same_safe_target(
            &target("ready", &[]),
            &target("ready", &[])
        ));
    }
}
