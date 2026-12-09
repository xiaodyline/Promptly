use clipboard_win::{Clipboard, Getter, formats, raw};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::Foundation::{GlobalFree, HANDLE};
use windows::Win32::System::{
    DataExchange::SetClipboardData,
    Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
};
use windows::core::w;

const WORKER_ARG: &str = "--promptly-clipboard-worker";
const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TEXT: usize = 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    sequence: u32,
    owner: String,
    formats: Vec<u32>,
}

impl Marker {
    /// 比较快捷键触发时的系统序列号，检测采集期间的剪贴板变化。
    pub fn matches_sequence(&self, sequence: Option<u32>) -> bool {
        sequence == Some(self.sequence)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Request {
    Snapshot,
    Read { track_marker: bool },
    Write { marker: Marker, text: String },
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
pub fn copy_if_unchanged(marker: Marker, text: String) -> Result<bool, String> {
    let result = execute(Request::Write { marker, text })?;
    match result.status.as_str() {
        "copied" => Ok(true),
        "changed" => Ok(false),
        _ => Err("自动复制失败，请手动复制".into()),
    }
}

/// 以隔离进程执行可能阻塞的 Windows 剪贴板提供程序调用。
pub fn worker_main() -> bool {
    if std::env::args().nth(1).as_deref() != Some(WORKER_ARG) {
        return false;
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

fn execute(request: Request) -> Result<Response, String> {
    let writing = matches!(&request, Request::Write { .. });
    let input = serde_json::to_vec(&request).map_err(|_| "剪贴板请求无效")?;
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
                    "自动复制超时，剪贴板原内容可能已改变；请手动复制"
                } else {
                    "剪贴板读取超时，请手动输入"
                }
                .into());
            }
        }
    }
}

fn handle(request: Request) -> Result<Response, String> {
    match request {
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
            // 自动复制未启用时不读取额外格式或唤醒其他延迟渲染提供程序。
            let marker = track_marker.then(marker_locked).flatten();
            Ok(Response {
                text: Some(text),
                marker,
                status: "ok".into(),
                error: None,
            })
        }
        Request::Write { marker, text } => {
            if text.trim().is_empty() || text.len() > MAX_TEXT {
                return Err("结果为空或过长".into());
            }
            let copied = write_locked(&marker, &text)?;
            Ok(Response {
                text: None,
                marker: None,
                status: if copied { "copied" } else { "changed" }.into(),
                error: None,
            })
        }
    }
}

// 持有剪贴板锁时强制渲染所有已知纯文本格式；格式、所有者或序列号不稳定时拒绝自动复制。
fn marker_locked() -> Option<Marker> {
    let formats: Vec<u32> = raw::EnumFormats::new().collect();
    if formats.is_empty()
        || raw::count_formats()? != formats.len()
        || !formats
            .iter()
            .all(|format| matches!(format, 1 | 7 | 13 | 16))
    {
        return None;
    }
    for format in &formats {
        raw::get_clipboard_data(*format).ok()?;
    }
    if raw::EnumFormats::new().collect::<Vec<_>>() != formats
        || raw::count_formats()? != formats.len()
    {
        return None;
    }
    let owner = raw::get_owner()
        .map(|value| format!("{:x}", value.as_ptr() as usize))
        .unwrap_or_default();
    Some(Marker {
        sequence: clipboard_win::seq_num()?.get(),
        owner,
        formats,
    })
}

// 写入前预先分配内存；只有基准一致且清空成功后才提交新内容。
fn write_locked(expected: &Marker, text: &str) -> Result<bool, String> {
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
            guarded_write(expected, marker_locked().as_ref(), || {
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
                if clipboard_win::empty().is_err() {
                    let _ = GlobalFree(Some(memory));
                    return Err("无法清空剪贴板".into());
                }
                if SetClipboardData(13, Some(HANDLE(memory.0))).is_err() {
                    let _ = GlobalFree(Some(memory));
                    return Err("写入剪贴板失败；原内容可能已被清空".into());
                }
                Ok(())
            })
        })();
        let _ = DestroyWindow(window);
        result
    }
}

// 基准或当前状态任何一方不可用时都不能写入。
fn marker_matches(expected: Option<&Marker>, observed: Option<&Marker>) -> bool {
    matches!((expected, observed), (Some(left), Some(right)) if left == right)
}

// 将安全判断和实际副作用分开，便于用隔离模拟验证失败分支。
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

    #[test]
    fn markers_detect_sequence_owner_and_format_changes() {
        let initial = Marker {
            sequence: 1,
            owner: "7".into(),
            formats: vec![1, 13],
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
        assert!(marker_matches(Some(&initial), Some(&initial)));
        assert!(!marker_matches(None, Some(&initial)));
        assert!(!marker_matches(Some(&initial), None));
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
    #[ignore = "当前开发环境拒绝创建隔离窗口站；不得改用用户剪贴板运行此测试"]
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
        use windows::Win32::System::StationsAndDesktops::{
            CloseDesktop, CloseWindowStation, CreateDesktopW, CreateWindowStationW,
            DESKTOP_CONTROL_FLAGS, GetProcessWindowStation, GetThreadDesktop,
            SetProcessWindowStation, SetThreadDesktop,
        };
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::core::PCWSTR;
        unsafe {
            let previous_station = GetProcessWindowStation().unwrap();
            let previous_desktop = GetThreadDesktop(GetCurrentThreadId()).unwrap();
            let station_name: Vec<u16> = format!("PromptlyTestStation{}", std::process::id())
                .encode_utf16()
                .chain(Some(0))
                .collect();
            // 非交互窗口站只申请枚举、剪贴板和创建桌面权限，不申请写入属性权限。
            let station =
                CreateWindowStationW(PCWSTR(station_name.as_ptr()), 0, 0x0000_000D, None).unwrap();
            SetProcessWindowStation(station).unwrap();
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
            let initial = {
                let _guard = Clipboard::new_attempts(5).unwrap();
                marker_locked().expect("纯文本应产生有效基准")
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
            DestroyWindow(owner).unwrap();
            SetThreadDesktop(previous_desktop).unwrap();
            CloseDesktop(desktop).unwrap();
            SetProcessWindowStation(previous_station).unwrap();
            CloseWindowStation(station).unwrap();
        }
    }
}
