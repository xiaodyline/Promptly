use clipboard_win::{Clipboard, Getter, formats, raw};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::{
    DataExchange::SetClipboardData,
    Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
};
use windows::core::w;

const WORKER_ARG: &str = "--promptly-clipboard-worker";
const WRITE_UNKNOWN: &str = "复制结果未知，剪贴板可能已改变，请检查后手动复制";
const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TEXT: usize = 1_000_000;

// 测试程序本身没有工作进程入口；仅允许已确认的隔离窗口站启用专用启动器。
#[cfg(all(test, debug_assertions))]
static ISOLATED_WORKER: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[cfg(all(test, debug_assertions))]
pub(crate) fn set_isolated_worker(station: &str) {
    assert!(matches_test_station(std::ffi::OsStr::new(station)));
    ISOLATED_WORKER.set(station.into()).unwrap();
}

#[cfg(all(test, debug_assertions))]
pub(crate) fn isolated_snapshot() -> Result<Option<Marker>, String> {
    Ok(execute(Request::Snapshot)?.marker)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    sequence: u32,
    owner: String,
    formats: Vec<u32>,
    digest: String,
}

impl Marker {
    /// 比较快捷键触发时的系统序列号，检测采集期间的剪贴板变化。
    pub fn matches_sequence(&self, sequence: Option<u32>) -> bool {
        self.sequence != 0 && sequence == Some(self.sequence)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Request {
    Snapshot,
    PopupWrite {
        sequence: u32,
        text: String,
    },
    #[cfg(debug_assertions)]
    IsolatedTimeout {
        after_clear: bool,
    },
    Read {
        track_marker: bool,
    },
    Write {
        marker: Marker,
        text: String,
    },
}

#[derive(Serialize, Deserialize)]
struct Response {
    text: Option<String>,
    marker: Option<Marker>,
    status: String,
    error: Option<String>,
}

/// 只使用纯文本格式的完整快照作为自动复制基准；其他格式均视为不确定。
pub fn snapshot() -> Option<Marker> {
    execute(Request::Snapshot).ok()?.marker
}

/// 同一剪贴板锁内取得原文与基准；无法判断是否可安全自动复制时仍可返回原文。
pub fn read(track_marker: bool) -> Result<(String, Option<Marker>), String> {
    let result = execute(Request::Read { track_marker })?;
    let text = result.text.ok_or("剪贴板没有可用文本，请先复制")?;
    if text.trim().is_empty() {
        return Err("剪贴板为空，请先复制文字".into());
    }
    if text.len() > MAX_TEXT {
        return Err("剪贴板内容过长，请分段处理".into());
    }
    Ok((text, result.marker))
}

/// 仅在基准和锁内复核结果一致时写入；无法确认时返回跳过而非覆盖。
pub fn copy_if_unchanged<G>(
    marker: Marker,
    text: String,
    authorize: impl FnOnce() -> Result<G, String>,
) -> Result<bool, String> {
    let result = execute_guarded(Request::Write { marker, text }, authorize)?;
    match result.status.as_str() {
        "copied" => Ok(true),
        "changed" => Ok(false),
        _ => Err("自动复制失败，请手动复制".into()),
    }
}

/// 根据用户主动操作写入结果；调用方负责在后台线程执行并处理历史更新。
pub fn copy_explicitly(text: &str) -> Result<(), &'static str> {
    #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
    assert!(!crate::private_clipboard(), "隔离桌面禁止写入真实剪贴板");
    unsafe {
        // 隔离测试中 NULL 句柄未能可靠检测同进程其他线程占用；改用专属窗口打开。
        let window = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .map_err(|_| "剪贴板不可用")?;
        let result = (|| {
            let _guard =
                Clipboard::new_attempts_for(window.0.cast(), 5).map_err(|_| "剪贴板不可用")?;
            raw::set_string(text).map_err(|_| "复制失败；剪贴板原内容可能已被清空")
        })();
        let _ = DestroyWindow(window);
        result
    }
}

/// 校验可复制的正文；Windows 文本格式以空字符结尾，内部空字符会造成截断。
pub fn validate_output(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("没有可复制的结果".into());
    }
    if text.contains('\0') {
        return Err("结果包含无法复制的空字符，请编辑后重试".into());
    }
    if text.len() > MAX_TEXT {
        return Err("结果过长，请分段复制".into());
    }
    Ok(())
}

/// 以隔离进程执行可能阻塞的 Windows 剪贴板提供程序调用。
pub fn worker_main() -> bool {
    if std::env::args().nth(1).as_deref() != Some(WORKER_ARG) {
        return false;
    }
    // 开发测试可要求子进程证明所属窗口站，防止隔离测试误触交互剪贴板。
    #[cfg(debug_assertions)]
    if let Some(expected) = std::env::var_os("PROMPTLY_TEST_EXPECTED_STATION")
        && !matches_test_station(&expected)
    {
        println!(
            "{{\"status\":\"error\",\"text\":null,\"marker\":null,\"error\":\"测试窗口站不匹配\"}}"
        );
        return true;
    }
    let mut input = Vec::new();
    let result = std::io::stdin()
        .take((MAX_TEXT * 6 + 65536) as u64)
        .read_to_end(&mut input)
        .map_err(|_| "invalid")
        .and_then(|_| serde_json::from_slice::<Request>(&input).map_err(|_| "invalid"));
    let response = match result {
        Ok(request) => handle(request).unwrap_or_else(|error| Response {
            text: None,
            marker: None,
            status: "error".into(),
            error: Some(error),
        }),
        Err(_) => Response {
            text: None,
            marker: None,
            status: "error".into(),
            error: Some("剪贴板请求无效".into()),
        },
    };
    if let Ok(json) = serde_json::to_string(&response) {
        println!("{json}");
    }
    true
}

#[cfg(debug_assertions)]
pub(crate) fn matches_test_station(expected: &std::ffi::OsStr) -> bool {
    use windows::Win32::System::StationsAndDesktops::{
        GetProcessWindowStation, GetUserObjectInformationW, UOI_NAME,
    };
    let expected = expected.to_string_lossy();
    if expected.is_empty() || expected.eq_ignore_ascii_case("WinSta0") {
        return false;
    }
    unsafe {
        let Ok(station) = GetProcessWindowStation() else {
            return false;
        };
        let mut name = [0u16; 512];
        if GetUserObjectInformationW(
            HANDLE(station.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            std::mem::size_of_val(&name) as u32,
            None,
        )
        .is_err()
        {
            return false;
        }
        let Some(end) = name.iter().position(|value| *value == 0) else {
            return false;
        };
        String::from_utf16(&name[..end]).is_ok_and(|name| name.eq_ignore_ascii_case(&expected))
    }
}

fn execute(request: Request) -> Result<Response, String> {
    execute_guarded(request, || Ok(()))
}

/// 先准备请求，最后才取得调用方的版本锁。派发给写入线程后立即释放，避免等进程退出时卡住取消。
fn execute_guarded<G>(
    request: Request,
    authorize: impl FnOnce() -> Result<G, String>,
) -> Result<Response, String> {
    // 隔离 WebView 共享用户窗口站，一旦测试路径意外穿透替身，立即失败且绝不启动工作进程。
    #[cfg(all(debug_assertions, feature = "private-desktop-test"))]
    assert!(!crate::private_clipboard(), "隔离桌面禁止读取真实剪贴板");
    #[cfg(all(test, debug_assertions))]
    if let Some(station) = ISOLATED_WORKER.get() {
        // 测试进程换窗口站后，普通子进程可能继承原桌面；明确指定隔离桌面并校验身份。
        if !matches_test_station(std::ffi::OsStr::new(station)) {
            return Err("测试窗口站不匹配".into());
        }
        let _guard = authorize()?;
        let response = tests::isolated_worker(station, station, request);
        return if response.status == "error" {
            Err(response.error.unwrap_or_else(|| "剪贴板操作失败".into()))
        } else {
            Ok(response)
        };
    }
    let writing = matches!(&request, Request::Write { .. } | Request::PopupWrite { .. });
    let input = serde_json::to_vec(&request).map_err(|_| "剪贴板请求无效")?;
    let guard = authorize()?;
    let mut child = Command::new(std::env::current_exe().map_err(|_| "剪贴板组件不可用")?)
        .arg(WORKER_ARG)
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "剪贴板组件不可用")?;
    let mut stdin = child.stdin.take().ok_or("剪贴板组件不可用")?;
    let mut stdout = child.stdout.take().ok_or("剪贴板组件不可用")?;
    let writer = thread::spawn(move || stdin.write_all(&input));
    drop(guard);
    let reader = thread::spawn(move || {
        let mut output = Vec::new();
        let _ = stdout
            .by_ref()
            .take((MAX_TEXT * 6 + 65536) as u64)
            .read_to_end(&mut output);
        output
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let _ = writer.join();
                let bytes = reader.join().map_err(|_| "剪贴板组件不可用")?;
                if !status.success() {
                    return Err("剪贴板组件异常退出".into());
                }
                let response: Response =
                    serde_json::from_slice(&bytes).map_err(|_| "剪贴板组件响应无效")?;
                if response.status == "error" {
                    return Err(response.error.unwrap_or_else(|| "剪贴板操作失败".into()));
                }
                return Ok(response);
            }
            Ok(None) if start.elapsed() < TIMEOUT => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = writer.join();
                let _ = reader.join();
                return Err(if writing {
                    WRITE_UNKNOWN
                } else {
                    "剪贴板读取超时，请手动输入"
                }
                .into());
            }
        }
    }
}

/// 浮窗只传本轮序列号和新正文，工作台仍要求完整快照。
pub fn copy_popup<G>(
    sequence: u32,
    text: String,
    authorize: impl FnOnce() -> Result<G, String>,
) -> Result<bool, String> {
    let result = execute_guarded(Request::PopupWrite { sequence, text }, authorize)?;
    match result.status.as_str() {
        "copied" => Ok(true),
        "changed" => Ok(false),
        _ => Err("自动复制失败，请手动复制".into()),
    }
}

/// 无有效序列号时不允许把未知状态当成相等。
pub(crate) fn same_sequence(expected: u32, current: Option<u32>) -> Result<bool, String> {
    match current {
        Some(value) if value != 0 && expected != 0 => Ok(value == expected),
        _ => Err("无法确认剪贴板状态，请手动复制".into()),
    }
}

fn handle(request: Request) -> Result<Response, String> {
    match request {
        // 仅经独立窗口站身份确认的调试子进程允许在清空边界模拟卡死。
        #[cfg(debug_assertions)]
        Request::IsolatedTimeout { after_clear } => {
            let station = std::env::var_os("PROMPTLY_TEST_EXPECTED_STATION").ok_or("未隔离")?;
            if !matches_test_station(&station) {
                return Err("未隔离".into());
            }
            let stall = || {
                thread::sleep(TIMEOUT * 3);
                Err("测试未终止".to_string())
            };
            if after_clear {
                write_checked("不得写入", || Ok(true), || Ok(()), stall)?;
            } else {
                stall()?;
            }
            Err("超时测试未停止".into())
        }
        Request::Snapshot => {
            let _guard = Clipboard::new_attempts(5).map_err(|_| "剪贴板不可用")?;
            Ok(Response {
                text: None,
                marker: marker_locked(),
                status: "ok".into(),
                error: None,
            })
        }
        Request::Read { track_marker } => {
            let _guard = Clipboard::new_attempts(5).map_err(|_| "剪贴板不可用")?;
            let mut text = String::new();
            formats::Unicode
                .read_clipboard(&mut text)
                .map_err(|_| "剪贴板没有文本")?;
            // 延迟格式渲染可能改变已有文本；两次基准与原文一致才允许自动复制。
            let marker = if track_marker {
                let before = marker_locked();
                let mut rechecked = String::new();
                let read_ok = formats::Unicode.read_clipboard(&mut rechecked).is_ok();
                let after = marker_locked();
                consistent_read_marker(&text, read_ok.then_some(rechecked.as_str()), before, after)
            } else {
                None
            };
            Ok(Response {
                text: Some(text),
                marker,
                status: "ok".into(),
                error: None,
            })
        }
        Request::PopupWrite { ref text, .. } | Request::Write { ref text, .. } => {
            validate_output(text)?;
            let copied = match &request {
                Request::Write { marker, .. } => write_locked(marker, text)?,
                Request::PopupWrite { sequence, .. } => write_checked(
                    text,
                    || same_sequence(*sequence, crate::capture::clipboard_sequence()),
                    || Ok(()),
                    || Ok(()),
                )?,
                _ => unreachable!(),
            };
            Ok(Response {
                text: None,
                marker: None,
                status: if copied { "copied" } else { "changed" }.into(),
                error: None,
            })
        }
    }
}

// 只有同一锁内的原文和两次完整基准都一致，才能把这份原文与基准配对。
fn consistent_read_marker(
    original: &str,
    rechecked: Option<&str>,
    before: Option<Marker>,
    after: Option<Marker>,
) -> Option<Marker> {
    if rechecked == Some(original) && marker_matches(before.as_ref(), after.as_ref()) {
        before
    } else {
        None
    }
}

// 持有剪贴板锁时强制渲染所有已知纯文本格式；格式、所有者或序列号不稳定时拒绝自动复制。
fn marker_locked() -> Option<Marker> {
    snapshot_locked()
}

fn format_count() -> Option<usize> {
    unsafe { windows::Win32::Foundation::SetLastError(windows::Win32::Foundation::ERROR_SUCCESS) };
    raw::count_formats()
}
fn snapshot_locked() -> Option<Marker> {
    let sequence_before = clipboard_win::seq_num()?.get();
    let owner_before = format!("{:x}", raw::get_owner()?.as_ptr() as usize);
    let formats: Vec<u32> = raw::EnumFormats::new().collect();
    if formats.is_empty()
        || format_count()? != formats.len()
        || !formats
            .iter()
            .all(|format| matches!(format, 1 | 7 | 13 | 16))
    {
        return None;
    }
    let mut hasher = Sha256::new();
    for format in &formats {
        let handle = raw::get_clipboard_data(*format).ok()?;
        let memory = HGLOBAL(handle.as_ptr());
        let size = unsafe { GlobalSize(memory) };
        if size == 0 || size > MAX_TEXT * 6 + 65536 {
            return None;
        }
        let pointer = unsafe { GlobalLock(memory) };
        if pointer.is_null() {
            return None;
        }
        // 只比较字符串的有效部分及区域设置，不读取分配块中可能存在的尾部填充。
        let bytes = unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size) };
        let length = match *format {
            1 | 7 => bytes.iter().position(|value| *value == 0),
            13 => bytes
                .as_chunks::<2>()
                .0
                .iter()
                .position(|pair| *pair == [0, 0])
                .map(|index| index * 2),
            16 if size >= 4 => Some(4),
            _ => None,
        };
        if let Some(length) = length {
            hasher.update(format.to_le_bytes());
            hasher.update((length as u64).to_le_bytes());
            hasher.update(&bytes[..length]);
        }
        let _ = unsafe { GlobalUnlock(memory) };
        length?;
    }
    if raw::EnumFormats::new().collect::<Vec<_>>() != formats || format_count()? != formats.len() {
        return None;
    }
    let owner_after = format!("{:x}", raw::get_owner()?.as_ptr() as usize);
    let sequence_after = clipboard_win::seq_num()?.get();
    if owner_before != owner_after || sequence_before != sequence_after {
        return None;
    }
    Some(Marker {
        sequence: sequence_after,
        owner: owner_after,
        formats,
        digest: format!("{:x}", hasher.finalize()),
    })
}

// 写入前预先分配内存；只有基准一致且清空成功后才提交新内容。
fn write_locked(expected: &Marker, text: &str) -> Result<bool, String> {
    write_locked_with(expected, text, || Ok(()), || Ok(()))
}

// 测试钩子分别位于清空前后，确保失败时释放内存并如实报告原剪贴板状态。
fn write_locked_with<F, G>(
    expected: &Marker,
    text: &str,
    before_clear: F,
    after_clear: G,
) -> Result<bool, String>
where
    F: FnOnce() -> Result<(), String>,
    G: FnOnce() -> Result<(), String>,
{
    write_checked(
        text,
        || Ok(marker_matches(Some(expected), marker_locked().as_ref())),
        before_clear,
        after_clear,
    )
}

/// 锁内预分配后再复核。失败时释放尚未交给系统的内存，绝不清空旧内容。
fn write_checked(
    text: &str,
    verify: impl FnOnce() -> Result<bool, String>,
    before_clear: impl FnOnce() -> Result<(), String>,
    after_clear: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    unsafe {
        let window = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .map_err(|_| "无法打开剪贴板")?;

        let result = (|| {
            let _guard =
                Clipboard::new_attempts_for(window.0.cast(), 5).map_err(|_| "剪贴板不可用")?;
            let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let memory = GlobalAlloc(GMEM_MOVEABLE, utf16.len() * std::mem::size_of::<u16>())
                .map_err(|_| "无法分配剪贴板内存")?;
            let pointer = GlobalLock(memory);
            if pointer.is_null() {
                let _ = GlobalFree(Some(memory));
                return Err("无法分配剪贴板内存".into());
            }
            std::ptr::copy_nonoverlapping(utf16.as_ptr(), pointer.cast::<u16>(), utf16.len());
            let _ = GlobalUnlock(memory);
            match verify() {
                Ok(true) => (),
                other => {
                    let _ = GlobalFree(Some(memory));
                    return other;
                }
            }
            if let Err(error) = before_clear() {
                let _ = GlobalFree(Some(memory));
                return Err(error);
            }
            if clipboard_win::empty().is_err() {
                let _ = GlobalFree(Some(memory));
                return Err("无法清空剪贴板".into());
            }
            if after_clear().is_err() {
                let _ = GlobalFree(Some(memory));
                return Err("写入剪贴板失败；原内容可能已被清空".into());
            }
            if SetClipboardData(13, Some(HANDLE(memory.0))).is_err() {
                let _ = GlobalFree(Some(memory));
                return Err("写入剪贴板失败；原内容可能已被清空".into());
            }
            Ok(true)
        })();
        let _ = DestroyWindow(window);
        result
    }
}

// 基准或当前状态任何一方不可用时都不能写入。
fn marker_matches(expected: Option<&Marker>, observed: Option<&Marker>) -> bool {
    matches!((expected, observed), (Some(left), Some(right)) if left.sequence != 0 && !left.owner.is_empty() && !left.digest.is_empty() && left == right)
}

// 将安全判断和实际副作用分开，便于用隔离模拟验证失败分支。
#[cfg(test)]
fn guarded_write<F>(expected: &Marker, observed: Option<&Marker>, write: F) -> Result<bool, String>
where
    F: FnOnce() -> Result<(), String>,
{
    if !marker_matches(Some(expected), observed) {
        return Ok(false);
    }
    write()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};

    static DELAYED_RENDER_COUNT: AtomicUsize = AtomicUsize::new(0);
    static MUTATE_ON_TEXT_RENDER: AtomicIsize = AtomicIsize::new(0);

    // 延迟提供程序只写入隔离窗口站中合成的固定文本，不读取真实用户数据。
    unsafe extern "system" fn delayed_clipboard_owner(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        use windows::Win32::UI::WindowsAndMessaging::{DefWindowProcW, WM_RENDERFORMAT};
        if message == WM_RENDERFORMAT && wparam.0 == 1 {
            let original = MUTATE_ON_TEXT_RENDER.load(Ordering::SeqCst);
            if original != 0 {
                let memory = HGLOBAL(original as *mut _);
                let pointer = unsafe { GlobalLock(memory) }.cast::<u16>();
                if !pointer.is_null() {
                    unsafe {
                        *pointer = '乙' as u16;
                        let _ = GlobalUnlock(memory);
                    }
                    if let Ok(ansi) = unsafe { GlobalAlloc(GMEM_MOVEABLE, 2) } {
                        let value = unsafe { GlobalLock(ansi) }.cast::<u8>();
                        if !value.is_null() {
                            unsafe {
                                *value = b'B';
                                *value.add(1) = 0;
                                let _ = GlobalUnlock(ansi);
                                if SetClipboardData(1, Some(HANDLE(ansi.0))).is_ok() {
                                    return LRESULT(0);
                                }
                            }
                        }
                        let _ = unsafe { GlobalFree(Some(ansi)) };
                    }
                }
            }
            return LRESULT(0);
        }
        if message == WM_RENDERFORMAT && wparam.0 == 13 {
            let text: Vec<u16> = "延迟渲染测试".encode_utf16().chain(Some(0)).collect();
            if let Ok(memory) =
                unsafe { GlobalAlloc(GMEM_MOVEABLE, text.len() * std::mem::size_of::<u16>()) }
            {
                let pointer = unsafe { GlobalLock(memory) };
                if !pointer.is_null() {
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            text.as_ptr(),
                            pointer.cast::<u16>(),
                            text.len(),
                        );
                        let _ = GlobalUnlock(memory);
                        if SetClipboardData(13, Some(HANDLE(memory.0))).is_ok() {
                            DELAYED_RENDER_COUNT.fetch_add(1, Ordering::SeqCst);
                            return LRESULT(0);
                        }
                    }
                }
                let _ = unsafe { GlobalFree(Some(memory)) };
            }
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    // 每个真实工作进程都先验证窗口站身份；不匹配时不得执行剪贴板请求。
    pub(super) fn isolated_worker(
        station: &str,
        expected_station: &str,
        request: Request,
    ) -> Response {
        use std::os::windows::{ffi::OsStrExt, io::FromRawHandle};
        use windows::Win32::Foundation::{
            CloseHandle, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation, WAIT_OBJECT_0,
        };
        use windows::Win32::Security::SECURITY_ATTRIBUTES;
        use windows::Win32::System::Pipes::CreatePipe;
        use windows::Win32::System::Threading::{
            CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, GetExitCodeProcess,
            PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW, TerminateProcess,
            WaitForSingleObject,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
            TranslateMessage,
        };
        use windows::core::{PCWSTR, PWSTR};

        let executable =
            std::env::var_os("PROMPTLY_ISOLATED_APP_PATH").expect("缺少隔离测试程序路径");
        let application: Vec<u16> = executable.encode_wide().chain(Some(0)).collect();
        let mut command: Vec<u16> = format!("\"{}\" {WORKER_ARG}", executable.to_string_lossy())
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut desktop: Vec<u16> = format!("{station}\\PromptlyTestDesktop")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut environment: Vec<_> = std::env::vars_os()
            .filter(|(key, _)| {
                !key.to_string_lossy()
                    .eq_ignore_ascii_case("PROMPTLY_TEST_EXPECTED_STATION")
            })
            .collect();
        environment.push((
            "PROMPTLY_TEST_EXPECTED_STATION".into(),
            expected_station.into(),
        ));
        environment.sort_by_key(|(key, _)| key.to_string_lossy().to_ascii_lowercase());
        let mut environment_block = Vec::<u16>::new();
        for (key, value) in environment {
            environment_block.extend(key.encode_wide());
            environment_block.push('=' as u16);
            environment_block.extend(value.encode_wide());
            environment_block.push(0);
        }
        environment_block.push(0);

        unsafe {
            let security = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                bInheritHandle: true.into(),
                ..Default::default()
            };
            let (mut child_input, mut parent_input, mut parent_output, mut child_output) = (
                HANDLE::default(),
                HANDLE::default(),
                HANDLE::default(),
                HANDLE::default(),
            );
            CreatePipe(&mut child_input, &mut parent_input, Some(&security), 0).unwrap();
            CreatePipe(&mut parent_output, &mut child_output, Some(&security), 0).unwrap();
            SetHandleInformation(parent_input, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)).unwrap();
            SetHandleInformation(parent_output, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)).unwrap();
            let startup = STARTUPINFOW {
                cb: std::mem::size_of::<STARTUPINFOW>() as u32,
                lpDesktop: PWSTR(desktop.as_mut_ptr()),
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: child_input,
                hStdOutput: child_output,
                hStdError: child_output,
                ..Default::default()
            };
            let mut process = PROCESS_INFORMATION::default();
            CreateProcessW(
                PCWSTR(application.as_ptr()),
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                true,
                CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                Some(environment_block.as_ptr().cast()),
                PCWSTR::null(),
                &startup,
                &mut process,
            )
            .expect("无法在隔离桌面启动工作进程");
            let _ = CloseHandle(child_input);
            let _ = CloseHandle(child_output);
            let mut input = std::fs::File::from_raw_handle(parent_input.0);
            input
                .write_all(&serde_json::to_vec(&request).unwrap())
                .unwrap();
            drop(input);
            // 子进程操作剪贴板会同步通知本线程的所有者窗口，等待期间需分派窗口消息。
            #[cfg(not(debug_assertions))]
            let simulate_timeout = false;
            #[cfg(debug_assertions)]
            let simulate_timeout = matches!(request, Request::IsolatedTimeout { .. });
            let started = Instant::now();
            let wait = loop {
                let status =
                    MsgWaitForMultipleObjects(Some(&[process.hProcess]), false, 50, QS_ALLINPUT);
                if status == WAIT_OBJECT_0
                    || started.elapsed()
                        >= if simulate_timeout {
                            TIMEOUT
                        } else {
                            Duration::from_secs(5)
                        }
                {
                    break status;
                }
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    let _ = DispatchMessageW(&message);
                }
            };
            if wait != WAIT_OBJECT_0 {
                let _ = TerminateProcess(process.hProcess, 1);
                let _ = WaitForSingleObject(process.hProcess, 1000);
            }
            let mut exit = 1u32;
            let _ = GetExitCodeProcess(process.hProcess, &mut exit);
            let _ = CloseHandle(process.hProcess);
            let _ = CloseHandle(process.hThread);
            if simulate_timeout {
                assert_ne!(wait, WAIT_OBJECT_0);
                assert_eq!(exit, 1);
                drop(std::fs::File::from_raw_handle(parent_output.0));
                return Response {
                    text: None,
                    marker: None,
                    status: "error".into(),
                    error: Some(WRITE_UNKNOWN.into()),
                };
            }
            assert_eq!(wait, WAIT_OBJECT_0, "隔离剪贴板子进程超时");
            assert_eq!(exit, 0, "隔离剪贴板子进程异常退出");
            let mut output = String::new();
            std::fs::File::from_raw_handle(parent_output.0)
                .read_to_string(&mut output)
                .unwrap();
            serde_json::from_str(&output).unwrap()
        }
    }

    #[test]
    fn popup_sequence_requires_equal_nonzero_values() {
        assert_eq!(same_sequence(8, Some(8)), Ok(true));
        assert_eq!(same_sequence(8, Some(9)), Ok(false));
        assert!(same_sequence(0, Some(0)).is_err());
        assert!(same_sequence(8, None).is_err());
    }

    #[test]
    fn markers_detect_sequence_owner_and_format_changes() {
        let initial = Marker {
            sequence: 1,
            owner: "7".into(),
            formats: vec![1, 13],
            digest: "text-hash".into(),
        };
        assert_eq!(initial, initial.clone());
        assert_ne!(
            initial,
            Marker {
                sequence: 2,
                ..initial.clone()
            }
        );
        assert_ne!(
            initial,
            Marker {
                owner: "8".into(),
                ..initial.clone()
            }
        );
        assert_ne!(
            initial,
            Marker {
                formats: vec![13],
                ..initial.clone()
            }
        );
        assert_ne!(
            initial,
            Marker {
                digest: "changed-hash".into(),
                ..initial.clone()
            }
        );
        assert!(marker_matches(Some(&initial), Some(&initial)));
        assert!(!marker_matches(None, Some(&initial)));
        assert!(!marker_matches(Some(&initial), None));
        let zero_sequence = Marker {
            sequence: 0,
            ..initial.clone()
        };
        assert!(!zero_sequence.matches_sequence(Some(0)));
        assert!(!initial.matches_sequence(None));
        assert!(!initial.matches_sequence(Some(initial.sequence + 1)));
        assert!(initial.matches_sequence(Some(initial.sequence)));
        assert!(!marker_matches(Some(&zero_sequence), Some(&zero_sequence)));
        let unknown_owner = Marker {
            owner: String::new(),
            ..initial.clone()
        };
        assert!(!marker_matches(Some(&unknown_owner), Some(&unknown_owner)));
        assert!(!marker_matches(
            Some(&initial),
            Some(&Marker {
                sequence: 2,
                ..initial.clone()
            })
        ));
    }

    #[test]
    fn changed_or_unknown_clipboard_never_calls_write() {
        let expected = Marker {
            sequence: 7,
            owner: "owner".into(),
            formats: vec![13],
            digest: "text-hash".into(),
        };
        let changed = Marker {
            sequence: 8,
            ..expected.clone()
        };
        let mut writes = 0;
        assert!(
            !guarded_write(&expected, None, || {
                writes += 1;
                Ok(())
            })
            .unwrap()
        );
        assert!(
            !guarded_write(&expected, Some(&changed), || {
                writes += 1;
                Ok(())
            })
            .unwrap()
        );
        assert_eq!(writes, 0);
        assert!(
            guarded_write(&expected, Some(&expected), || {
                writes += 1;
                Ok(())
            })
            .unwrap()
        );
        assert_eq!(writes, 1);
        assert!(guarded_write(&expected, Some(&expected), || Err("写入失败".into())).is_err());
    }

    #[test]
    fn fallback_text_and_marker_must_come_from_the_same_stable_snapshot() {
        let initial = Marker {
            sequence: 7,
            owner: "owner".into(),
            formats: vec![13],
            digest: "first".into(),
        };
        let changed = Marker {
            digest: "second".into(),
            ..initial.clone()
        };
        assert_eq!(
            consistent_read_marker(
                "原文 A",
                Some("原文 A"),
                Some(initial.clone()),
                Some(initial.clone())
            ),
            Some(initial.clone())
        );
        assert!(
            consistent_read_marker(
                "原文 A",
                Some("新内容 B"),
                Some(initial.clone()),
                Some(initial.clone())
            )
            .is_none()
        );
        assert!(
            consistent_read_marker(
                "原文 A",
                Some("原文 A"),
                Some(initial.clone()),
                Some(changed)
            )
            .is_none()
        );
        assert!(
            consistent_read_marker("原文 A", None, Some(initial.clone()), Some(initial)).is_none()
        );
    }

    #[test]
    fn clipboard_output_rejects_empty_nul_and_excessive_text() {
        assert!(validate_output("正常的多行\n文本").is_ok());
        assert!(validate_output(" \n").is_err());
        assert!(validate_output("前半段\0后半段").is_err());
        assert!(validate_output(&"a".repeat(MAX_TEXT + 1)).is_err());
    }

    #[test]
    #[ignore = "自动命名窗口站已存在，无法确认独占；不得使用已有窗口站或用户剪贴板测试"]
    fn isolated_clipboard_roundtrip_and_changed_guard() {
        const FLAG: &str = "PROMPTLY_ISOLATED_CLIPBOARD_TEST";
        if std::env::var_os(FLAG).is_none() {
            // 在独立进程和窗口站运行，绝不接触交互桌面的真实剪贴板。
            let status = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "clipboard::tests::isolated_clipboard_roundtrip_and_changed_guard",
                    "--ignored",
                    "--nocapture",
                ])
                .env(FLAG, "1")
                .status()
                .unwrap();
            assert!(status.success(), "隔离剪贴板测试进程失败");
            return;
        }
        use windows::Win32::Foundation::HINSTANCE;
        use windows::Win32::System::DataExchange::{
            IsClipboardFormatAvailable, RegisterClipboardFormatW,
        };
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::System::StationsAndDesktops::{
            CloseDesktop, CloseWindowStation, CreateDesktopW, CreateWindowStationW,
            DESKTOP_CONTROL_FLAGS, GetProcessWindowStation, GetThreadDesktop,
            GetUserObjectInformationW, SetProcessWindowStation, SetThreadDesktop, UOI_NAME,
        };
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::{
            CWF_CREATE_ONLY, DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE,
            PeekMessageW, QS_ALLINPUT, RegisterClassW, TranslateMessage, WNDCLASSW,
        };
        use windows::core::PCWSTR;
        // 只读对象名称；无法确认窗口站身份时测试立即失败，绝不打开剪贴板。
        unsafe fn object_name(handle: HANDLE) -> String {
            let mut buffer = [0u16; 512];
            unsafe {
                GetUserObjectInformationW(
                    handle,
                    UOI_NAME,
                    Some(buffer.as_mut_ptr().cast()),
                    std::mem::size_of_val(&buffer) as u32,
                    None,
                )
                .unwrap();
            }
            let length = buffer.iter().position(|value| *value == 0).unwrap();
            String::from_utf16(&buffer[..length]).unwrap()
        }
        unsafe {
            let previous_station = GetProcessWindowStation().unwrap();
            let previous_desktop = GetThreadDesktop(GetCurrentThreadId()).unwrap();
            let previous_name = object_name(HANDLE(previous_station.0));
            // 普通用户不能指定名称；仅创建新窗口站，若同名对象已存在则失败。
            let station =
                CreateWindowStationW(PCWSTR::null(), CWF_CREATE_ONLY, 0x0000_000F, None).unwrap();
            let station_name = object_name(HANDLE(station.0));
            assert!(!station_name.is_empty());
            assert!(!station_name.eq_ignore_ascii_case("WinSta0"));
            assert!(!station_name.eq_ignore_ascii_case(&previous_name));
            SetProcessWindowStation(station).unwrap();
            assert_eq!(
                object_name(HANDLE(GetProcessWindowStation().unwrap().0)),
                station_name
            );
            let desktop = CreateDesktopW(
                w!("PromptlyTestDesktop"),
                PCWSTR::null(),
                None,
                DESKTOP_CONTROL_FLAGS(0),
                0x0000_01FF,
                None,
            )
            .unwrap();
            SetThreadDesktop(desktop).unwrap();
            assert_eq!(
                object_name(HANDLE(GetProcessWindowStation().unwrap().0)),
                station_name
            );
            assert_eq!(
                object_name(HANDLE(GetThreadDesktop(GetCurrentThreadId()).unwrap().0)),
                "PromptlyTestDesktop"
            );
            let owner = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            {
                let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                clipboard_win::empty().unwrap();
                raw::set_string_with("原始测试文本", clipboard_win::options::NoClear).unwrap();
            }
            #[cfg(debug_assertions)]
            {
                crate::ipc_tests::verify_copy_in_isolated_station(&station_name, owner);
                // 后续用例依赖固定基准；只重置已确认隔离的测试剪贴板。
                let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                clipboard_win::empty().unwrap();
                raw::set_string_with("原始测试文本", clipboard_win::options::NoClear).unwrap();
            }
            let initial = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked().expect("纯文本应产生有效基准")
            };
            let before_error = write_locked_with(
                &initial,
                "待复制结果",
                || Err("模拟清空前失败".into()),
                || Ok(()),
            )
            .unwrap_err();
            assert_eq!(before_error, "模拟清空前失败");
            {
                let _guard = Clipboard::new_attempts(5).unwrap();
                let mut actual = String::new();
                formats::Unicode.read_clipboard(&mut actual).unwrap();
                assert_eq!(actual, "原始测试文本");
            }
            let after_error = write_locked_with(
                &initial,
                "待复制结果",
                || Ok(()),
                || Err("模拟清空后失败".into()),
            )
            .unwrap_err();
            assert!(after_error.contains("原内容可能已被清空"));
            {
                let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                assert_eq!(raw::count_formats(), Some(0));
                clipboard_win::empty().unwrap();
                raw::set_string_with("原始测试文本", clipboard_win::options::NoClear).unwrap();
            }
            let initial = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked().expect("恢复的纯文本应产生有效基准")
            };
            println!("校验子进程拒绝交互窗口站标识");
            let denied = isolated_worker(
                &station_name,
                "WinSta0",
                Request::Read { track_marker: true },
            );
            assert_eq!(denied.status, "error");
            assert!(denied.text.is_none());
            println!("校验子进程读取隔离剪贴板");
            let captured = isolated_worker(
                &station_name,
                &station_name,
                Request::Read { track_marker: true },
            );
            assert_eq!(captured.status, "ok", "子进程错误：{:?}", captured.error);
            assert_eq!(captured.text.as_deref(), Some("原始测试文本"));
            let captured_marker = captured.marker.expect("子进程应提供同一快照的基准");
            assert_eq!(captured_marker, initial);
            {
                let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                clipboard_win::empty().unwrap();
                raw::set_string_with("子进程期间新复制的文本", clipboard_win::options::NoClear)
                    .unwrap();
            }
            println!("校验子进程拒绝覆盖更改后的文本");
            let changed = isolated_worker(
                &station_name,
                &station_name,
                Request::Write {
                    marker: captured_marker,
                    text: "不可覆盖".into(),
                },
            );
            assert_eq!(changed.status, "changed");
            {
                let _guard = Clipboard::new_attempts(5).unwrap();
                let mut actual = String::new();
                formats::Unicode.read_clipboard(&mut actual).unwrap();
                assert_eq!(actual, "子进程期间新复制的文本");
            }
            println!("校验子进程在基准稳定时写入");
            let captured = isolated_worker(
                &station_name,
                &station_name,
                Request::Read { track_marker: true },
            );
            let copied = isolated_worker(
                &station_name,
                &station_name,
                Request::Write {
                    marker: captured.marker.unwrap(),
                    text: "子进程优化结果".into(),
                },
            );
            assert_eq!(copied.status, "copied");
            {
                let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                let mut actual = String::new();
                formats::Unicode.read_clipboard(&mut actual).unwrap();
                assert_eq!(actual, "子进程优化结果");
                clipboard_win::empty().unwrap();
                raw::set_string_with("原始测试文本", clipboard_win::options::NoClear).unwrap();
            }
            let initial = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked().expect("恢复的纯文本应产生有效基准")
            };
            assert!(write_locked(&initial, "优化结果").unwrap());
            {
                let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                let mut actual = String::new();
                formats::Unicode.read_clipboard(&mut actual).unwrap();
                assert_eq!(actual, "优化结果");
                clipboard_win::empty().unwrap();
                raw::set_string_with("用户新内容", clipboard_win::options::NoClear).unwrap();
            }
            assert!(!write_locked(&initial, "不得覆盖").unwrap());
            {
                let _guard = Clipboard::new_attempts(5).unwrap();
                let mut actual = String::new();
                formats::Unicode.read_clipboard(&mut actual).unwrap();
                assert_eq!(actual, "用户新内容");
            }

            // 另一线程占用隔离剪贴板时，自动写入不得清空或声称成功。
            let current = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked().unwrap()
            };
            let (ready_tx, ready_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let desktop_value = desktop.0 as isize;
            let holder = std::thread::spawn(move || {
                use windows::Win32::System::StationsAndDesktops::HDESK;
                SetThreadDesktop(HDESK(desktop_value as *mut _)).unwrap();
                let _guard = Clipboard::new_attempts(5).unwrap();
                ready_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
            ready_rx.recv().unwrap();
            assert!(copy_explicitly("占用时的手动复制").is_err());
            assert!(write_locked(&current, "占用时不能写入").is_err());
            release_tx.send(()).unwrap();
            holder.join().unwrap();
            {
                let _guard = Clipboard::new_attempts(5).unwrap();
                let mut actual = String::new();
                formats::Unicode.read_clipboard(&mut actual).unwrap();
                assert_eq!(actual, "用户新内容");
            }
            copy_explicitly("恢复后的手动复制").unwrap();
            {
                let _guard = Clipboard::new_attempts(5).unwrap();
                let mut actual = String::new();
                formats::Unicode.read_clipboard(&mut actual).unwrap();
                assert_eq!(actual, "恢复后的手动复制");
            }
            // 手动复制窗口已销毁，重新建立有存活所有者的基准供并发测试使用。
            {
                let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                clipboard_win::empty().unwrap();
                raw::set_string_with("并发测试原文", clipboard_win::options::NoClear).unwrap();
            }
            let current = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked().unwrap()
            };
            // 另一个真实线程在请求基准后复制 B，旧基准的子进程不能覆盖 B。
            let (copied_tx, copied_rx) = std::sync::mpsc::channel();
            let (finish_tx, finish_rx) = std::sync::mpsc::channel();
            let desktop_value = desktop.0 as isize;
            let copying = std::thread::spawn(move || {
                use windows::Win32::System::StationsAndDesktops::HDESK;
                SetThreadDesktop(HDESK(desktop_value as *mut _)).unwrap();
                let window = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!(""),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                {
                    let _guard = Clipboard::new_attempts_for(window.0.cast(), 5).unwrap();
                    clipboard_win::empty().unwrap();
                    raw::set_string_with("并发线程的新内容", clipboard_win::options::NoClear)
                        .unwrap();
                }
                copied_tx.send(()).unwrap();
                // 剪贴板所有者需分派消息，避免其他进程请求格式时陷入等待。
                loop {
                    match finish_rx.try_recv() {
                        Ok(()) | Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
                        Err(std::sync::mpsc::TryRecvError::Empty) => {}
                    }
                    let _ = MsgWaitForMultipleObjects(None, false, 20, QS_ALLINPUT);
                    let mut message = MSG::default();
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&message);
                        let _ = DispatchMessageW(&message);
                    }
                }
                DestroyWindow(window).unwrap();
            });
            copied_rx.recv().unwrap();
            let changed = isolated_worker(
                &station_name,
                &station_name,
                Request::Write {
                    marker: current.clone(),
                    text: "不可覆盖并发内容".into(),
                },
            );
            assert_eq!(changed.status, "changed");
            {
                let _guard = Clipboard::new_attempts(5).unwrap();
                let mut actual = String::new();
                formats::Unicode.read_clipboard(&mut actual).unwrap();
                assert_eq!(actual, "并发线程的新内容");
            }
            finish_tx.send(()).unwrap();
            copying.join().unwrap();
            {
                let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                clipboard_win::empty().unwrap();
                raw::set_string_with("用户新内容", clipboard_win::options::NoClear).unwrap();
            }
            let current = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked().unwrap()
            };
            let invalid = Marker {
                sequence: 0,
                ..current.clone()
            };
            assert!(!write_locked(&invalid, "零序列号不能写入").unwrap());

            // 模拟提供程序原位改变文本且未更新系统序列号，确认辅助摘要阻止覆盖。
            {
                let _guard = Clipboard::new_attempts(5).unwrap();
                let handle = raw::get_clipboard_data(13).unwrap();
                let memory = HGLOBAL(handle.as_ptr());
                let pointer = GlobalLock(memory).cast::<u16>();
                assert!(!pointer.is_null());
                *pointer = '变' as u16;
                let _ = GlobalUnlock(memory);
            }
            let in_place = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked().unwrap()
            };
            assert_eq!(in_place.sequence, current.sequence);
            assert_eq!(in_place.owner, current.owner);
            assert_eq!(in_place.formats, current.formats);
            assert_ne!(in_place.digest, current.digest);
            assert!(!write_locked(&current, "不可覆盖原位变更").unwrap());
            {
                let _guard = Clipboard::new_attempts(5).unwrap();
                let mut actual = String::new();
                formats::Unicode.read_clipboard(&mut actual).unwrap();
                assert_eq!(actual, "变户新内容");
            }

            // 含不受支持的自定义格式时不建立基准，避免覆盖富文本等其他格式。
            {
                let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                let custom = RegisterClipboardFormatW(w!("Promptly.Isolated.NonText"));
                assert_ne!(custom, 0);
                let memory = GlobalAlloc(GMEM_MOVEABLE, 4).unwrap();
                assert!(SetClipboardData(custom, Some(HANDLE(memory.0))).is_ok());
                assert!(marker_locked().is_none());
            }

            // 真实的 WM_RENDERFORMAT 提供程序用于验证延迟渲染后的基准变化。
            let instance = HINSTANCE(GetModuleHandleW(PCWSTR::null()).unwrap().0);
            let class = WNDCLASSW {
                lpfnWndProc: Some(delayed_clipboard_owner),
                hInstance: instance,
                lpszClassName: w!("PromptlyIsolatedDelayedClipboard"),
                ..Default::default()
            };
            assert_ne!(RegisterClassW(&class), 0);
            let delayed_owner = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("PromptlyIsolatedDelayedClipboard"),
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )
            .unwrap();
            DELAYED_RENDER_COUNT.store(0, Ordering::SeqCst);
            {
                let _guard = Clipboard::new_attempts_for(delayed_owner.0.cast(), 5).unwrap();
                clipboard_win::empty().unwrap();
                // NULL 表示由所有者稍后响应 WM_RENDERFORMAT；返回 NULL 本身不是失败证明。
                let _ = SetClipboardData(13, None);
                IsClipboardFormatAvailable(13).unwrap();
            }
            let before_render = clipboard_win::seq_num().unwrap().get();
            let rendered = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked()
            };
            let after_render = clipboard_win::seq_num().unwrap().get();
            assert_eq!(DELAYED_RENDER_COUNT.load(Ordering::SeqCst), 1);
            println!("延迟渲染前后序列号变化：{}", before_render != after_render);
            if let Some(marker) = rendered {
                assert!(marker.matches_sequence(Some(after_render)));
            }

            // 同一所有者以延迟格式替换内容，验证旧基准是否仍会被误认为有效。
            {
                let _guard = Clipboard::new_attempts_for(delayed_owner.0.cast(), 5).unwrap();
                clipboard_win::empty().unwrap();
                raw::set_string_with("先前内容", clipboard_win::options::NoClear).unwrap();
            }
            let before_delayed_replace = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked().unwrap()
            };
            {
                let _guard = Clipboard::new_attempts_for(delayed_owner.0.cast(), 5).unwrap();
                clipboard_win::empty().unwrap();
                let _ = SetClipboardData(13, None);
                IsClipboardFormatAvailable(13).unwrap();
            }
            let after_delayed_replace = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked()
            };
            if let Some(marker) = &after_delayed_replace {
                println!(
                    "延迟更新的序列号变化：{}",
                    marker.sequence != before_delayed_replace.sequence
                );
                println!(
                    "延迟更新的所有者变化：{}",
                    marker.owner != before_delayed_replace.owner
                );
                println!(
                    "延迟更新的格式变化：{}",
                    marker.formats != before_delayed_replace.formats
                );
            } else {
                println!("延迟更新后未取得可靠基准");
            }
            let replaced = write_locked(&before_delayed_replace, "不可覆盖新内容").unwrap();
            println!("同一所有者延迟更新后允许写入：{replaced}");
            assert!(!replaced, "延迟更新导致自动复制覆盖新内容");

            let before_in_place = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked().expect("渲染后的文本应可读取")
            };
            {
                let _guard = Clipboard::new_attempts_for(delayed_owner.0.cast(), 5).unwrap();
                // 一些提供程序可能直接替换已有格式，不先清空剪贴板。
                let _ = SetClipboardData(13, None);
                IsClipboardFormatAvailable(13).unwrap();
            }
            let after_in_place = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked()
            };
            println!(
                "原位延迟更新后基准仍相同：{}",
                after_in_place.as_ref() == Some(&before_in_place)
            );
            assert!(!write_locked(&before_in_place, "不可覆盖原位更新").unwrap());

            // 提供程序在建立基准时改变 Unicode 原文，返回原文但不得返回可自动复制的基准。
            {
                let _guard = Clipboard::new_attempts_for(delayed_owner.0.cast(), 5).unwrap();
                clipboard_win::empty().unwrap();
                let original: Vec<u16> = "甲内容".encode_utf16().chain(Some(0)).collect();
                let memory = GlobalAlloc(GMEM_MOVEABLE, original.len() * 2).unwrap();
                let pointer = GlobalLock(memory).cast::<u16>();
                assert!(!pointer.is_null());
                std::ptr::copy_nonoverlapping(original.as_ptr(), pointer, original.len());
                let _ = GlobalUnlock(memory);
                assert!(SetClipboardData(13, Some(HANDLE(memory.0))).is_ok());
                MUTATE_ON_TEXT_RENDER.store(memory.0 as isize, Ordering::SeqCst);
                let _ = SetClipboardData(1, None);
                IsClipboardFormatAvailable(1).unwrap();
            }
            let captured = handle(Request::Read { track_marker: true }).unwrap();
            MUTATE_ON_TEXT_RENDER.store(0, Ordering::SeqCst);
            assert_eq!(captured.text.as_deref(), Some("甲内容"));
            assert!(captured.marker.is_none());
            {
                let _guard = Clipboard::new_attempts(5).unwrap();
                let mut actual = String::new();
                formats::Unicode.read_clipboard(&mut actual).unwrap();
                assert_eq!(actual, "乙内容");
            }

            // 未能完成延迟渲染时不能将其作为可靠基准或覆盖。
            {
                let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                clipboard_win::empty().unwrap();
                let _ = SetClipboardData(13, None);
                IsClipboardFormatAvailable(13).unwrap();
            }
            {
                let _guard = Clipboard::new_attempts(5).unwrap();
                assert!(marker_locked().is_none());
            }
            assert!(!write_locked(&current, "不可覆盖延迟内容").unwrap());

            // 浮窗允许确认的空状态，工作台保留旧规则。浮窗不读取自定义格式。
            {
                let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                clipboard_win::empty().unwrap();
                assert!(marker_locked().is_none());
            }
            assert!(handle(Request::Read { track_marker: true }).is_err());
            let write_popup = |text: &str| {
                let sequence = crate::capture::clipboard_sequence().unwrap();
                assert_eq!(
                    handle(Request::PopupWrite {
                        sequence,
                        text: text.into()
                    })
                    .unwrap()
                    .status,
                    "copied"
                );
            };
            write_popup("首轮");
            write_popup("再次增强");
            {
                let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                clipboard_win::empty().unwrap();
                let custom = RegisterClipboardFormatW(w!("Promptly.Isolated.OnlyNonText"));
                assert_ne!(custom, 0);
                let memory = GlobalAlloc(GMEM_MOVEABLE, 4).unwrap();
                assert!(SetClipboardData(custom, Some(HANDLE(memory.0))).is_ok());
                assert!(marker_locked().is_none());
            }
            assert!(handle(Request::Read { track_marker: true }).is_err());
            write_popup("替换非文本");
            // 合成单像素 DIB、RTF 和双空字符结尾的 DROPFILES，均不读取用户文件。
            let mut dib = vec![0u8; 44];
            dib[0] = 40;
            dib[4] = 1;
            dib[8] = 1;
            dib[12] = 1;
            dib[14] = 32;
            let mut files = vec![0u8; 20];
            files[0] = 20;
            files[16] = 1;
            files.extend(
                "C:\\PromptlySynthetic.txt\0\0"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            );
            let rtf = RegisterClipboardFormatW(w!("Rich Text Format"));
            assert_ne!(rtf, 0);
            for (format, data) in [(8, dib), (rtf, b"{\\rtf1 sample}\0".to_vec()), (15, files)] {
                {
                    let _guard = Clipboard::new_attempts_for(owner.0.cast(), 5).unwrap();
                    clipboard_win::empty().unwrap();
                    if format == rtf {
                        raw::set_string_with("sample", clipboard_win::options::NoClear).unwrap();
                    }
                    let memory = GlobalAlloc(GMEM_MOVEABLE, data.len()).unwrap();
                    let ptr = GlobalLock(memory);
                    assert!(!ptr.is_null());
                    std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<u8>(), data.len());
                    let _ = GlobalUnlock(memory);
                    SetClipboardData(format, Some(HANDLE(memory.0))).unwrap();
                    assert!(marker_locked().is_none());
                }
                let sequence = crate::capture::clipboard_sequence().unwrap();
                let result = isolated_worker(
                    &station_name,
                    &station_name,
                    Request::PopupWrite {
                        sequence,
                        text: "浮窗正文".into(),
                    },
                );
                assert_eq!(result.status, "copied");
                let before = crate::capture::clipboard_sequence().unwrap();
                copy_explicitly("浮窗正文").unwrap();
                assert_eq!(
                    handle(Request::PopupWrite {
                        sequence: before,
                        text: "不能覆盖".into()
                    })
                    .unwrap()
                    .status,
                    "changed"
                );
            }
            println!("浮窗空、文本、图片、富文本、文件列表、自定义格式和中途复制同文通过");
            #[cfg(debug_assertions)]
            for after_clear in [false, true] {
                let before = crate::capture::clipboard_sequence();
                let outcome = isolated_worker(
                    &station_name,
                    &station_name,
                    Request::IsolatedTimeout { after_clear },
                );
                assert_eq!(outcome.error.as_deref(), Some(WRITE_UNKNOWN));
                assert_eq!(before != crate::capture::clipboard_sequence(), after_clear);
            }
            println!("隔离写入超时前后均终止子进程且不重试");
            // 手动复制走真实产品路径，且只写入已验证的隔离窗口站。
            copy_explicitly("手动复制的中文\n第二行").unwrap();
            {
                let _guard = Clipboard::new_attempts(5).unwrap();
                let mut actual = String::new();
                formats::Unicode.read_clipboard(&mut actual).unwrap();
                assert_eq!(actual, "手动复制的中文\n第二行");
            }
            println!("隔离窗口站的手动复制通过");
            DestroyWindow(delayed_owner).unwrap();
            DestroyWindow(owner).unwrap();
            SetThreadDesktop(previous_desktop).unwrap();
            CloseDesktop(desktop).unwrap();
            SetProcessWindowStation(previous_station).unwrap();
            CloseWindowStation(station).unwrap();
        }
    }
}
