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
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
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
    HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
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
    #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
    if args.get(1).map(String::as_str) == Some("--promptly-isolated-capture-test") {
        // 测试入口只运行于独立非交互窗口站，校验失败时不读取剪贴板或启动窗口。
        let allowed = std::env::var_os("PROMPTLY_TEST_EXPECTED_STATION")
            .is_some_and(|station| clipboard::matches_test_station(&station));
        let result = if allowed && foreground_window() == 0 {
            capture(0, None, true, || false)
        } else {
            Err("测试窗口站或焦点不匹配".into())
        };
        let response = match result {
            Ok(value) => serde_json::json!({"status":"ok","captured":value}),
            Err(error) => serde_json::json!({"status":"error","error":error}),
        };
        println!("{response}");
        return true;
    }
    if args.get(1).map(String::as_str) != Some(WORKER_ARG) {
        return false;
    }
    let hwnd = args
        .get(2)
        .and_then(|value| value.parse::<isize>().ok())
        .unwrap_or(0);
    let mode = args.get(3).map(String::as_str);
    let selection = mode == Some("selection");
    let point = args
        .get(4)
        .and_then(|x| x.parse::<i32>().ok())
        .zip(args.get(5).and_then(|y| y.parse::<i32>().ok()));
    let result = if mode == Some("popup")
        && let Some(point) = point
    {
        // 探针早于 Tauri 初始化退出，需自行使用与主进程相同的物理坐标，避免 125% 等缩放下错判。
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        stable_selection(|| inspect(hwnd, true, Some(point)), thread::sleep)
    } else {
        inspect(hwnd, selection, None)
    }
    .unwrap_or(WorkerResult {
        status: "unavailable".into(),
        identity: vec![],
        text: None,
    });
    if let Ok(json) = serde_json::to_string(&result) {
        println!("{json}");
    }
    true
}

/// 松手后在同一隔离进程内复核。只在选区和控件连续一致时发布，避免读到上次选区。
fn stable_selection(
    mut inspect_once: impl FnMut() -> windows::core::Result<WorkerResult>,
    mut wait: impl FnMut(Duration),
) -> windows::core::Result<WorkerResult> {
    let mut previous = inspect_once()?;
    // Edge 冷启动可能只激活辅助功能树。仅接口未就绪时保留一次较长重试。
    if previous.status == "unsupported" {
        wait(Duration::from_millis(180));
        let next = inspect_once()?;
        if previous.identity != next.identity {
            return Ok(unavailable());
        }
        previous = next;
    }
    for delay in [12, 24] {
        if !matches!(previous.status.as_str(), "selected" | "empty") {
            return Ok(previous);
        }
        wait(Duration::from_millis(delay));
        let next = inspect_once()?;
        if previous.identity.is_empty() || previous.identity != next.identity {
            return Ok(unavailable());
        }
        if previous.status == next.status && previous.text == next.text {
            return Ok(next);
        }
        previous = next;
    }
    Ok(unavailable())
}

fn unavailable() -> WorkerResult {
    WorkerResult {
        status: "unavailable".into(),
        identity: vec![],
        text: None,
    }
}

// 采集流程与系统调用分开，便于在不访问用户剪贴板的情况下验证失败和竞态分支。
trait CapturePlatform {
    fn foreground(&mut self) -> isize;
    fn inspect(&mut self, hwnd: isize, selection: bool) -> Option<WorkerResult>;
    fn clipboard_snapshot(&mut self) -> Option<Marker>;
    fn clipboard_read(&mut self, track_marker: bool) -> Result<(String, Option<Marker>), String>;
}

struct WindowsPlatform;

impl CapturePlatform for WindowsPlatform {
    fn foreground(&mut self) -> isize {
        foreground_window()
    }
    fn inspect(&mut self, hwnd: isize, selection: bool) -> Option<WorkerResult> {
        run_worker(hwnd, selection)
    }
    fn clipboard_snapshot(&mut self) -> Option<Marker> {
        clipboard::snapshot()
    }
    fn clipboard_read(&mut self, track_marker: bool) -> Result<(String, Option<Marker>), String> {
        clipboard::read(track_marker)
    }
}

/// 先尝试读取原目标选区；不确定时使用预先复制的文本，已识别的受保护控件除外。
pub fn capture<F: Fn() -> bool>(
    hwnd: isize,
    initial_sequence: Option<u32>,
    track_clipboard: bool,
    canceled: F,
) -> Result<Captured, String> {
    capture_with(
        &mut WindowsPlatform,
        hwnd,
        initial_sequence,
        track_clipboard,
        canceled,
    )
}

// 在每次可能阻塞的系统调用后检查取消；不把未知焦点或超时误认成选区。
fn capture_with<P: CapturePlatform, F: Fn() -> bool>(
    platform: &mut P,
    hwnd: isize,
    initial_sequence: Option<u32>,
    track_clipboard: bool,
    canceled: F,
) -> Result<Captured, String> {
    let initial = if hwnd != 0 && platform.foreground() == hwnd {
        platform.inspect(hwnd, false)
    } else {
        None
    };
    ensure_not_canceled(&canceled)?;
    reject_protected(initial.as_ref())?;

    if let Some(initial) =
        initial.filter(|item| item.status == "ready" && !item.identity.is_empty())
    {
        // 在开始读取选区前建立基准，减少将之后的新复制当作原始状态的风险。
        let selection_marker = track_clipboard
            .then(|| platform.clipboard_snapshot())
            .flatten()
            .filter(|marker| marker.matches_sequence(initial_sequence));
        ensure_not_canceled(&canceled)?;
        let selection = platform.inspect(hwnd, true);
        ensure_not_canceled(&canceled)?;
        reject_protected(selection.as_ref())?;
        if let Some(result) = selection.filter(|item| item.identity == initial.identity) {
            if result.status == "too_long" {
                return Err("选区过长，请分段处理或使用手动工作区".into());
            }
            if result.status == "selected" {
                let final_check = platform.inspect(hwnd, false);
                ensure_not_canceled(&canceled)?;
                reject_protected(final_check.as_ref())?;
                if final_check
                    .as_ref()
                    .is_some_and(|item| same_safe_target(&initial, item))
                    && platform.foreground() == hwnd
                    && let Some(text) = result.text.filter(|value| !value.trim().is_empty())
                {
                    return Ok(Captured {
                        text,
                        source: "选区".into(),
                        clipboard_marker: selection_marker,
                    });
                }
            }
        }
    }

    // 未知目标也按已批准的兜底流程使用剪贴板；只能阻止明确识别出的受保护控件。
    check_current_protection(platform, &canceled)?;
    let (text, marker) = platform.clipboard_read(track_clipboard)?;
    ensure_not_canceled(&canceled)?;
    if text.trim().is_empty() {
        return Err("剪贴板为空，请先复制文字".into());
    }
    if text.len() > MAX_TEXT {
        return Err("剪贴板内容过长，请分段处理".into());
    }
    check_current_protection(platform, &canceled)?;
    Ok(Captured {
        text,
        source: "剪贴板".into(),
        clipboard_marker: marker,
    })
}

fn ensure_not_canceled(canceled: &impl Fn() -> bool) -> Result<(), String> {
    if canceled() {
        Err("捕获已取消".into())
    } else {
        Ok(())
    }
}

fn reject_protected(result: Option<&WorkerResult>) -> Result<(), String> {
    if result.is_some_and(|item| item.status == "protected") {
        Err("受保护的输入框不支持读取".into())
    } else {
        Ok(())
    }
}

// 在读取前后检查当时可识别的受保护控件；未知状态不冒充安全判断。
fn check_current_protection<P: CapturePlatform>(
    platform: &mut P,
    canceled: &impl Fn() -> bool,
) -> Result<(), String> {
    let current = platform.foreground();
    let result = if current != 0 {
        platform.inspect(current, false)
    } else {
        None
    };
    ensure_not_canceled(canceled)?;
    reject_protected(result.as_ref())
}

// 两次检查均明确非受保护且运行时标识一致，才允许继续处理。
fn same_safe_target(initial: &WorkerResult, current: &WorkerResult) -> bool {
    initial.status == "ready"
        && current.status == "ready"
        && !initial.identity.is_empty()
        && initial.identity == current.identity
}

/// 自动划词只接受当前控件明确返回的非空选区。不建立剪贴板快照，也不走快捷键兜底。
pub fn popup_selection(
    hwnd: isize,
    point: (i32, i32),
    canceled: impl Fn() -> bool,
) -> Option<String> {
    if hwnd == 0 || foreground_window() != hwnd || canceled() {
        return None;
    }
    // 鼠标再次按下后旧选区立即失效，慢控件不能在用户开始下一项工作后弹窗。
    let result = run_worker_until(
        hwnd,
        "popup",
        Some(point),
        Duration::from_millis(1200),
        &|| canceled() || foreground_window() != hwnd,
    )?;
    if canceled() || foreground_window() != hwnd {
        return None;
    }
    verified_text(result)
}

fn verified_text(result: WorkerResult) -> Option<String> {
    if result.status != "selected" || result.identity.is_empty() {
        return None;
    }
    result
        .text
        .filter(|text| !text.trim().is_empty() && text.len() <= MAX_TEXT && !text.contains('\0'))
}

// 单次探针独立运行，避免不稳定的 UI Automation 提供程序卡死主进程。
fn run_worker(hwnd: isize, selection: bool) -> Option<WorkerResult> {
    let mode = if selection { "selection" } else { "preflight" };
    run_worker_until(hwnd, mode, None, WORKER_TIMEOUT, &|| false)
}

// 超时或目标发生变化都回收本次子进程及读管道的线程，不留下继续读取的探针。
fn run_worker_until(
    hwnd: isize,
    mode: &str,
    point: Option<(i32, i32)>,
    timeout: Duration,
    canceled: &impl Fn() -> bool,
) -> Option<WorkerResult> {
    if canceled() {
        return None;
    }
    let started = Instant::now();
    let exe = std::env::current_exe().ok()?;
    let mut worker = Command::new(exe);
    worker.args([WORKER_ARG, &hwnd.to_string(), mode]);
    if let Some((x, y)) = point {
        worker.args([x.to_string(), y.to_string()]);
    }
    let mut child = worker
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
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().ok()?;
                if !status.success() || started.elapsed() >= timeout || canceled() {
                    return None;
                }
                return serde_json::from_slice(&bytes).ok();
            }
            Ok(None) if started.elapsed() < timeout && !canceled() => {
                thread::sleep(Duration::from_millis(if mode == "popup" { 4 } else { 20 }))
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
fn inspect(
    hwnd: isize,
    selection: bool,
    point: Option<(i32, i32)>,
) -> windows::core::Result<WorkerResult> {
    unsafe {
        // 独立工作进程没有消息循环；UIA 客户端使用 MTA，避免 STA 消息调度导致卡住。
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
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
            // 拖动标题栏或其他控件不应弹出焦点输入框里仍然保留的旧选区。
            if let Some((x, y)) = point {
                let rect = focused.CurrentBoundingRectangle()?;
                if x < rect.left || x >= rect.right || y < rect.top || y >= rect.bottom {
                    return Ok(empty("off_target"));
                }
            }
            let result = read_selection(&focused, identity)?;
            // 自动浮窗只启动一次探针，在同一 MTA 内复核焦点和保护状态，避免多次冷启动。
            if result.status == "selected" {
                let current = automation.GetFocusedElement()?;
                if current.CurrentIsPassword()?.as_bool() {
                    return Ok(empty("protected"));
                }
                if runtime_id(&current)? != result.identity || foreground_window() != hwnd {
                    return Ok(empty("unavailable"));
                }
            }
            Ok(result)
        })();
        CoUninitialize();
        result
    }
}

// 仅在调用方确认目标归属和非密码状态后读取；多选区及过长文本不交给模型。
fn read_selection(
    focused: &IUIAutomationElement,
    identity: Vec<i32>,
) -> windows::core::Result<WorkerResult> {
    unsafe {
        let pattern: IUIAutomationTextPattern = match focused.GetCurrentPatternAs(UIA_TextPatternId)
        {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, collections::VecDeque, rc::Rc};

    #[test]
    fn reads_chinese_multiline_and_empty_selection_from_hidden_control() {
        use windows::Win32::{
            Foundation::{HWND, LPARAM, WPARAM},
            System::{Com::COINIT_APARTMENTTHREADED, LibraryLoader::LoadLibraryW},
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE,
                WS_POPUP,
            },
        };
        use windows::core::w;

        // 只建立隐藏的合成控件，不切换焦点、触发输入或访问剪贴板。
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) {
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }
        struct Com;
        impl Drop for Com {
            fn drop(&mut self) {
                unsafe {
                    CoUninitialize();
                }
            }
        }
        unsafe {
            let _module = LoadLibraryW(w!("msftedit.dll")).unwrap();
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let _com = Com;
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).unwrap();
            for (text, empty, expected) in [
                (w!("Promptly 测试 ABC 123"), false, "Promptly 测试 ABC 123"),
                (
                    w!("Promptly 第一行\r\n第二行 ABC 123"),
                    false,
                    // RichEdit 将输入的 CRLF 转为自身的 CR；断言不再规范化 UIA 的输出。
                    "Promptly 第一行\r第二行 ABC 123",
                ),
                (w!("Promptly 测试 ABC 123"), true, ""),
            ] {
                let window = Window(
                    CreateWindowExW(
                        WINDOW_EX_STYLE::default(),
                        w!("RICHEDIT50W"),
                        text,
                        WINDOW_STYLE(WS_POPUP.0 | 0x04),
                        0,
                        0,
                        300,
                        100,
                        None,
                        None,
                        None,
                        None,
                    )
                    .unwrap(),
                );
                SendMessageW(
                    window.0,
                    0x00B1,
                    Some(WPARAM(0)),
                    Some(LPARAM(if empty { 0 } else { -1 })),
                );
                let element = automation.ElementFromHandle(window.0).unwrap();
                let result = read_selection(&element, vec![7]).unwrap();
                assert_eq!(result.identity, vec![7]);
                if empty {
                    assert_eq!(result.status, "empty");
                    assert!(result.text.is_none());
                } else {
                    assert_eq!(result.status, "selected");
                    assert_eq!(result.text.as_deref(), Some(expected));
                }
            }
        }
    }

    fn target(status: &str, identity: &[i32]) -> WorkerResult {
        WorkerResult {
            status: status.into(),
            identity: identity.to_vec(),
            text: None,
        }
    }

    #[test]
    fn popup_only_returns_two_stable_samples_of_the_same_control() {
        let probe = |samples: &[(&str, i32, &str)]| {
            let mut iter = samples.iter();
            let mut delays = vec![];
            let result = stable_selection(
                || {
                    let &(status, id, text) = iter.next().expect("不应继续读取");
                    let mut value = target(status, &[id]);
                    value.text = (!text.is_empty()).then(|| text.to_string());
                    Ok(value)
                },
                |duration| delays.push(duration.as_millis()),
            )
            .unwrap();
            (verified_text(result), delays)
        };
        let a = ("selected", 1, "甲");
        let b = ("selected", 1, "乙");
        assert_eq!(probe(&[a, a]), (Some("甲".into()), vec![12]));
        assert_eq!(probe(&[a, b, b]).0.as_deref(), Some("乙"));
        assert_eq!(probe(&[("empty", 1, ""), b, b]).0.as_deref(), Some("乙"));
        assert_eq!(probe(&[("unsupported", 1, ""), a, a]).1, [180, 12]);
        assert_eq!(probe(&[("protected", 1, "")]), (None, vec![]));
        assert!(probe(&[a, b, a]).0.is_none());
        assert!(probe(&[a, ("selected", 2, "甲")]).0.is_none());
        assert!(probe(&[a, ("protected", 1, "")]).0.is_none());
        assert!(run_worker_until(0, "popup", None, Duration::ZERO, &|| true).is_none());
    }

    #[test]
    fn popup_drops_unsupported_protected_or_ambiguous_selections() {
        for status in [
            "protected",
            "unsupported",
            "empty",
            "unavailable",
            "too_long",
        ] {
            let mut probe = target(status, &[1]);
            probe.text = Some("不能交付".into());
            assert!(verified_text(probe).is_none());
        }
        for (ids, text) in [
            (vec![], "缺少标识"),
            (vec![1], "  \n"),
            (vec![2], "无效\0文本"),
        ] {
            let mut probe = target("selected", &ids);
            probe.text = Some(text.into());
            assert!(verified_text(probe).is_none());
        }
        let mut probe = target("selected", &[1]);
        probe.text = Some("保留\n换行".into());
        assert_eq!(verified_text(probe).as_deref(), Some("保留\n换行"));
        assert!(popup_selection(0, (1, 2), || false).is_none());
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

    struct FakePlatform {
        foregrounds: VecDeque<isize>,
        inspections: VecDeque<(isize, bool, Option<WorkerResult>)>,
        clipboard: Result<String, String>,
        reads: usize,
        cancel_on_read: Option<Rc<Cell<bool>>>,
        snapshot: Option<Marker>,
        read_marker: Option<Marker>,
        events: Vec<&'static str>,
    }

    impl FakePlatform {
        fn new(
            foregrounds: &[isize],
            inspections: Vec<(isize, bool, Option<WorkerResult>)>,
        ) -> Self {
            Self {
                foregrounds: foregrounds.iter().copied().collect(),
                inspections: inspections.into(),
                clipboard: Ok("预先复制的原文\n第二行".into()),
                reads: 0,
                cancel_on_read: None,
                snapshot: None,
                read_marker: None,
                events: Vec::new(),
            }
        }
    }

    impl CapturePlatform for FakePlatform {
        fn foreground(&mut self) -> isize {
            self.foregrounds.pop_front().expect("未模拟的前台窗口读取")
        }
        fn inspect(&mut self, hwnd: isize, selection: bool) -> Option<WorkerResult> {
            self.events
                .push(if selection { "selection" } else { "preflight" });
            let (expected_hwnd, expected_selection, result) =
                self.inspections.pop_front().expect("未模拟的控件检查");
            assert_eq!((hwnd, selection), (expected_hwnd, expected_selection));
            result
        }
        fn clipboard_snapshot(&mut self) -> Option<Marker> {
            self.events.push("snapshot");
            self.snapshot.clone()
        }
        fn clipboard_read(
            &mut self,
            track_marker: bool,
        ) -> Result<(String, Option<Marker>), String> {
            self.reads += 1;
            if let Some(cancel) = &self.cancel_on_read {
                cancel.set(true);
            }
            self.clipboard.clone().map(|text| {
                (
                    text,
                    if track_marker {
                        self.read_marker.clone()
                    } else {
                        None
                    },
                )
            })
        }
    }

    fn ready(hwnd: isize) -> (isize, bool, Option<WorkerResult>) {
        (hwnd, false, Some(target("ready", &[1, 2])))
    }

    #[test]
    fn valid_selection_is_used_without_reading_clipboard() {
        let mut selected = target("selected", &[1, 2]);
        selected.text = Some("中文选区\n第二行".into());
        let mut platform =
            FakePlatform::new(&[7, 7], vec![ready(7), (7, true, Some(selected)), ready(7)]);
        let captured = capture_with(&mut platform, 7, None, false, || false).unwrap();
        assert_eq!(captured.source, "选区");
        assert_eq!(captured.text, "中文选区\n第二行");
        assert_eq!(platform.reads, 0);
    }

    #[test]
    fn direct_selection_snapshots_clipboard_before_reading_selection() {
        let mut selected = target("selected", &[1, 2]);
        selected.text = Some("选区原文".into());
        let mut platform =
            FakePlatform::new(&[7, 7], vec![ready(7), (7, true, Some(selected)), ready(7)]);
        platform.snapshot = Some(
            serde_json::from_value(serde_json::json!({
                "sequence": 7, "owner": "owner", "formats": [13], "digest": "hash"
            }))
            .unwrap(),
        );
        let captured = capture_with(&mut platform, 7, Some(7), true, || false).unwrap();
        assert_eq!(
            platform.events,
            ["preflight", "snapshot", "selection", "preflight"]
        );
        assert_eq!(captured.source, "选区");
        assert!(captured.clipboard_marker.is_some());
        assert_eq!(platform.reads, 0);
    }

    #[test]
    fn unknown_target_or_timed_out_selection_uses_clipboard() {
        let mut unknown = FakePlatform::new(&[0, 0, 0], vec![]);
        let captured = capture_with(&mut unknown, 7, None, false, || false).unwrap();
        assert_eq!(captured.source, "剪贴板");
        assert_eq!(captured.text, "预先复制的原文\n第二行");
        assert_eq!(unknown.reads, 1);

        let mut timed_out = FakePlatform::new(
            &[7, 7, 7],
            vec![ready(7), (7, true, None), ready(7), ready(7)],
        );
        let captured = capture_with(&mut timed_out, 7, None, false, || false).unwrap();
        assert_eq!(captured.source, "剪贴板");
        assert_eq!(timed_out.reads, 1);

        for status in ["empty", "unsupported"] {
            let mut platform = FakePlatform::new(
                &[7, 7, 7],
                vec![
                    ready(7),
                    (7, true, Some(target(status, &[1, 2]))),
                    ready(7),
                    ready(7),
                ],
            );
            let captured = capture_with(&mut platform, 7, None, false, || false).unwrap();
            assert_eq!(captured.source, "剪贴板");
            assert_eq!(platform.reads, 1);
        }
    }

    #[test]
    fn fallback_uses_marker_from_clipboard_read_not_earlier_selection_snapshot() {
        let mut platform = FakePlatform::new(
            &[7, 7, 7],
            vec![ready(7), (7, true, None), ready(7), ready(7)],
        );
        platform.snapshot = Some(
            serde_json::from_value(serde_json::json!({
                "sequence": 7, "owner": "owner", "formats": [13], "digest": "first"
            }))
            .unwrap(),
        );
        platform.read_marker = Some(
            serde_json::from_value(serde_json::json!({
                "sequence": 8, "owner": "owner", "formats": [13], "digest": "second"
            }))
            .unwrap(),
        );
        let captured = capture_with(&mut platform, 7, Some(7), true, || false).unwrap();
        assert_eq!(captured.text, "预先复制的原文\n第二行");
        assert_eq!(captured.source, "剪贴板");
        assert_eq!(captured.clipboard_marker, platform.read_marker);
    }

    #[test]
    fn changed_focus_never_uses_previous_selection() {
        let mut selected = target("selected", &[1, 2]);
        selected.text = Some("不再可信的选区".into());
        let mut platform = FakePlatform::new(
            &[7, 8, 8],
            vec![
                ready(7),
                (7, true, Some(selected)),
                (7, false, None),
                ready(8),
                ready(8),
            ],
        );
        let captured = capture_with(&mut platform, 7, None, false, || false).unwrap();
        assert_eq!(captured.source, "剪贴板");
        assert_eq!(captured.text, "预先复制的原文\n第二行");
    }

    #[test]
    fn identified_protected_control_never_reads_clipboard() {
        let mut initial = FakePlatform::new(&[7], vec![(7, false, Some(target("protected", &[])))]);
        assert!(capture_with(&mut initial, 7, None, false, || false).is_err());
        assert_eq!(initial.reads, 0);

        let mut changed =
            FakePlatform::new(&[8, 8], vec![(8, false, Some(target("protected", &[])))]);
        assert!(capture_with(&mut changed, 7, None, false, || false).is_err());
        assert_eq!(changed.reads, 0);
    }

    #[test]
    fn protected_control_identified_during_fallback_prevents_delivery() {
        let mut platform = FakePlatform::new(
            &[7, 7, 8],
            vec![
                ready(7),
                (7, true, None),
                ready(7),
                (8, false, Some(target("protected", &[]))),
            ],
        );
        assert!(capture_with(&mut platform, 7, None, false, || false).is_err());
        // 读取时尚未识别到新焦点；识别后不能把文本交给后续请求。
        assert_eq!(platform.reads, 1);
    }

    #[test]
    fn unreadable_empty_or_canceled_clipboard_does_not_return_input() {
        for value in [Ok("  \n".into()), Err("剪贴板没有文本".into())] {
            let mut platform = FakePlatform::new(&[0, 0], vec![]);
            platform.clipboard = value;
            assert!(capture_with(&mut platform, 7, None, false, || false).is_err());
        }
        let canceled = Rc::new(Cell::new(false));
        let mut platform = FakePlatform::new(&[0, 0], vec![]);
        platform.cancel_on_read = Some(canceled.clone());
        assert!(capture_with(&mut platform, 7, None, false, || canceled.get()).is_err());
        assert_eq!(platform.reads, 1);
    }
}
