//! 在独立窗口站运行经典记事本副本，验证合成文本的选区和目标应用撤销。

use std::{
    ffi::OsStr,
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    time::{Duration, Instant},
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::StationsAndDesktops::{
    CreateDesktopW, CreateWindowStationW, DESKTOP_CONTROL_FLAGS, EnumDesktopWindows,
    GetProcessWindowStation, GetUserObjectInformationW, SetProcessWindowStation, SetThreadDesktop,
    UOI_NAME,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessW, PROCESS_INFORMATION, ResumeThread,
    STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CWF_CREATE_ONLY, EnumChildWindows, GetClassNameW, GetWindowThreadProcessId, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, WM_COPY, WM_GETTEXT, WM_PASTE, WM_SETTEXT, WM_UNDO,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

/// 仅供独立登录会话使用；任何隔离检查失败时均不启动或操作记事本。
pub fn run() -> Result<(), String> {
    if std::env::var_os("PROMPTLY_ISOLATED_NOTEPAD_TEST").as_deref() != Some(OsStr::new("1")) {
        return Err("请使用隔离测试脚本启动".into());
    }
    unsafe { run_isolated() }.map_err(|error| error.to_string())
}

// 文件路径只包含本次新建的测试副本；不递归删除，也不访问用户文档。
struct Assets {
    directory: PathBuf,
    executable: PathBuf,
    language: PathBuf,
    resource: PathBuf,
    input: PathBuf,
    output: PathBuf,
}
impl Drop for Assets {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.resource);
        let _ = std::fs::remove_file(&self.executable);
        let _ = std::fs::remove_file(&self.input);
        let _ = std::fs::remove_file(&self.output);
        let _ = std::fs::remove_dir(&self.language);
        let _ = std::fs::remove_dir(&self.directory);
    }
}

// 通过作业对象清理本次启动的进程，探针异常退出时也不会遗留记事本。
struct Handles {
    job: HANDLE,
    process: HANDLE,
    thread: HANDLE,
}
impl Drop for Handles {
    fn drop(&mut self) {
        unsafe {
            let _ = TerminateProcess(self.process, 0);
            let _ = WaitForSingleObject(self.process, 2000);
            let _ = CloseHandle(self.thread);
            let _ = CloseHandle(self.process);
            let _ = CloseHandle(self.job);
        }
    }
}

unsafe fn object_name(handle: HANDLE) -> windows::core::Result<String> {
    let mut value = [0u16; 512];
    unsafe {
        GetUserObjectInformationW(
            handle,
            UOI_NAME,
            Some(value.as_mut_ptr().cast()),
            std::mem::size_of_val(&value) as u32,
            None,
        )?;
    }
    let end = value
        .iter()
        .position(|character| *character == 0)
        .unwrap_or(value.len());
    Ok(String::from_utf16_lossy(&value[..end]))
}

unsafe fn run_isolated() -> windows::core::Result<()> {
    unsafe {
        let previous = object_name(HANDLE(GetProcessWindowStation()?.0))?;
        let station = CreateWindowStationW(PCWSTR::null(), CWF_CREATE_ONLY, 0x0000_000f, None)?;
        let name = object_name(HANDLE(station.0))?;
        if name.is_empty()
            || name.eq_ignore_ascii_case("WinSta0")
            || name.eq_ignore_ascii_case(&previous)
        {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x80004005u32 as i32,
            )));
        }
        SetProcessWindowStation(station)?;
        if object_name(HANDLE(GetProcessWindowStation()?.0))? != name {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x80004005u32 as i32,
            )));
        }
        let desktop = CreateDesktopW(
            w!("PromptlyNotepadTest"),
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS(0),
            0x0000_01ff,
            None,
        )?;
        SetThreadDesktop(desktop)?;
        println!("独立窗口站和桌面校验通过");

        let directory =
            std::env::temp_dir().join(format!("PromptlyNotepadProbe-{}", std::process::id()));
        std::fs::create_dir(&directory).map_err(|_| {
            windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32))
        })?;
        let assets = Assets {
            executable: directory.join("PromptlyNotepad.exe"),
            language: directory.join("zh-CN"),
            resource: directory.join("zh-CN").join("PromptlyNotepad.exe.mui"),
            input: directory.join("request.json"),
            output: directory.join("response.json"),
            directory,
        };
        std::fs::copy(r"C:\Windows\System32\notepad.exe", &assets.executable).map_err(|_| {
            windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32))
        })?;
        std::fs::create_dir(&assets.language).map_err(|_| {
            windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32))
        })?;
        std::fs::copy(
            r"C:\Windows\System32\zh-CN\notepad.exe.mui",
            &assets.resource,
        )
        .map_err(|_| {
            windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32))
        })?;

        let job = CreateJobObjectW(None, PCWSTR::null())?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )?;
        let application: Vec<u16> = assets
            .executable
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mut command: Vec<u16> = format!("\"{}\"", assets.executable.display())
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut desktop_name: Vec<u16> = format!("{name}\\PromptlyNotepadTest")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop_name.as_mut_ptr()),
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW | CREATE_SUSPENDED,
            None,
            PCWSTR::null(),
            &startup,
            &mut process,
        )?;
        let handles = Handles {
            job,
            process: process.hProcess,
            thread: process.hThread,
        };
        AssignProcessToJobObject(handles.job, handles.process)?;
        if ResumeThread(handles.thread) == u32::MAX {
            return Err(windows::core::Error::from_thread());
        }
        println!("已在隔离桌面启动经典记事本副本");

        let started = Instant::now();
        let edit = loop {
            let mut search = Search {
                pid: process.dwProcessId,
                edit: HWND::default(),
            };
            let _ = EnumDesktopWindows(
                Some(desktop),
                Some(find_window),
                LPARAM((&mut search as *mut Search) as isize),
            );
            if !search.edit.0.is_null() {
                break search.edit;
            }
            if started.elapsed() > Duration::from_secs(8) {
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                    0x800705b4u32 as i32,
                )));
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut pid = 0;
        GetWindowThreadProcessId(edit, Some(&mut pid));
        if pid != process.dwProcessId {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x80004005u32 as i32,
            )));
        }
        println!("已找到本次进程的 Edit 控件");

        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = verify_edit(edit, &name, handles.job, &assets);
        CoUninitialize();
        drop(handles);
        drop(assets);
        result
    }
}

struct Search {
    pid: u32,
    edit: HWND,
}

// 只返回本次创建的记事本进程中的 Edit 控件，不枚举交互桌面窗口。
unsafe extern "system" fn find_window(hwnd: HWND, data: LPARAM) -> BOOL {
    unsafe {
        let search = &mut *(data.0 as *mut Search);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == search.pid {
            let _ = EnumChildWindows(Some(hwnd), Some(find_edit), data);
        }
        BOOL(1)
    }
}

unsafe extern "system" fn find_edit(hwnd: HWND, data: LPARAM) -> BOOL {
    unsafe {
        let search = &mut *(data.0 as *mut Search);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut class = [0u16; 128];
        let length = GetClassNameW(hwnd, &mut class).max(0) as usize;
        if pid == search.pid
            && String::from_utf16_lossy(&class[..length]).eq_ignore_ascii_case("Edit")
        {
            search.edit = hwnd;
        }
        BOOL(1)
    }
}

// 发送消息只针对刚创建并校验过进程归属的隔离控件，超时后停止。
unsafe fn send(
    hwnd: HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> windows::core::Result<usize> {
    let mut result = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            message,
            WPARAM(wparam),
            LPARAM(lparam),
            SMTO_ABORTIFHUNG,
            3000,
            Some(&mut result),
        )
    };
    if sent == LRESULT(0) {
        Err(windows::core::Error::new(
            windows::core::HRESULT(0x80004005u32 as i32),
            format!("窗口消息 {message:#x} 失败或超时"),
        ))
    } else {
        Ok(result)
    }
}

unsafe fn verify_edit(
    edit: HWND,
    station: &str,
    job: HANDLE,
    assets: &Assets,
) -> windows::core::Result<()> {
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        println!("UI Automation 对象创建成功");
        let element = automation.ElementFromHandle(edit)?;
        println!("已获取记事本控件的 UI Automation 元素");
        if element.CurrentIsPassword()?.as_bool() {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x80004005u32 as i32,
            )));
        }
        println!("记事本控件未标记为密码字段");
        let pattern: Option<IUIAutomationTextPattern> =
            element.GetCurrentPatternAs(UIA_TextPatternId).ok();
        if pattern.is_some() {
            println!("记事本 Edit 支持 TextPattern");
        } else {
            println!("隔离桌面内未能取得记事本 Edit 的 TextPattern，需走剪贴板兜底");
        }
        for (label, text, select, expected) in [
            (
                "中文单行",
                "Promptly 测试 ABC 123",
                true,
                "Promptly 测试 ABC 123",
            ),
            (
                "中文多行",
                "Promptly 第一行\r\n第二行 ABC 123",
                true,
                "Promptly 第一行\n第二行 ABC 123",
            ),
            ("空选区", "Promptly 测试 ABC 123", false, ""),
        ] {
            let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
            send(edit, WM_SETTEXT, 0, wide.as_ptr() as isize)?;
            send(edit, 0x00b1, 0, if select { -1 } else { 0 })?;
            if let Some(pattern) = &pattern {
                let ranges = pattern.GetSelection()?;
                if ranges.Length()? != 1 {
                    return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                        0x80004005u32 as i32,
                    )));
                }
                let actual = ranges
                    .GetElement(0)?
                    .GetText(4096)?
                    .to_string()
                    .replace("\r\n", "\n")
                    .replace('\r', "\n");
                if actual != expected {
                    return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                        0x80004005u32 as i32,
                    )));
                }
                println!("隔离经典记事本 {label} UIA 选区通过");
            } else {
                // 这里只验证合成控件的选区范围；不读取未选中的用户内容。
                let selected = send(edit, 0x00b0, 0, 0)?;
                let actual_end = (selected >> 16) & 0xffff;
                let expected_end = if select {
                    text.encode_utf16().count()
                } else {
                    0
                };
                if selected & 0xffff != 0 || actual_end != expected_end {
                    return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                        0x80004005u32 as i32,
                    )));
                }
                println!("隔离经典记事本 {label} 选区范围通过");
            }
        }
        {
            use clipboard_win::{Clipboard, Getter, formats};
            for (label, expected) in [
                ("单行", "Promptly 测试 ABC 123"),
                ("多行", "Promptly 第一行\r\n第二行 ABC 123"),
            ] {
                let text: Vec<u16> = expected.encode_utf16().chain(Some(0)).collect();
                send(edit, WM_SETTEXT, 0, text.as_ptr() as isize)?;
                send(edit, 0x00b1, 0, -1)?;
                // 只向隔离记事本的 Edit 发送复制消息，交互桌面剪贴板不参与。
                send(edit, WM_COPY, 0, 0)?;
                let _guard =
                    Clipboard::new_attempts(5).map_err(|_| windows::core::Error::from_thread())?;
                let mut text = String::new();
                formats::Unicode
                    .read_clipboard(&mut text)
                    .map_err(|_| windows::core::Error::from_thread())?;
                if text != expected {
                    return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                        0x80004005u32 as i32,
                    )));
                }
                println!("隔离经典记事本 {label} 复制和预复制文本读取通过");
                drop(_guard);
                let marker = crate::isolated_worker::read(
                    station,
                    job,
                    &assets.input,
                    &assets.output,
                    expected,
                )
                .map_err(|message| {
                    windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), message)
                })?;
                println!(
                    "Promptly 子进程 {label} 原文一致；可用自动复制基准：{}",
                    !marker.is_null()
                );
                let marker = crate::isolated_worker::capture(
                    station,
                    job,
                    &assets.input,
                    &assets.output,
                    expected,
                )
                .map_err(|message| {
                    windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), message)
                })?;
                println!("Promptly 实际剪贴板兜底 {label} 原文与来源一致");
                crate::isolated_worker::write(
                    station,
                    job,
                    &assets.input,
                    &assets.output,
                    marker,
                    "模拟优化后的合成文本",
                )
                .map_err(|message| {
                    windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), message)
                })?;
                // 手动粘贴由测试驱动模拟，不由 Promptly 触发或替换目标应用。
                send(edit, WM_PASTE, 0, 0)?;
                if read_edit_text(edit)? != "模拟优化后的合成文本" {
                    return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                        0x80004005u32 as i32,
                    )));
                }
                if send(edit, WM_UNDO, 0, 0)? == 0 || read_edit_text(edit)? != expected {
                    return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                        0x80004005u32 as i32,
                    )));
                }
                println!("隔离经典记事本 {label} 模拟优化、受控复制、手动粘贴和撤销通过");
            }
        }
        let original: Vec<u16> = "撤销前的合成文本".encode_utf16().chain(Some(0)).collect();
        let replacement: Vec<u16> = "替换后的合成文本".encode_utf16().chain(Some(0)).collect();
        send(edit, WM_SETTEXT, 0, original.as_ptr() as isize)?;
        send(edit, 0x00b1, 0, -1)?;
        send(edit, 0x00c2, 1, replacement.as_ptr() as isize)?;
        if send(edit, WM_UNDO, 0, 0)? == 0 {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x80004005u32 as i32,
            )));
        }
        if read_edit_text(edit)? != "撤销前的合成文本" {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x80004005u32 as i32,
            )));
        }
        println!("隔离经典记事本目标应用撤销通过");
        Ok(())
    }
}

// 只读取本测试进程创建的记事本中的合成文本，用来检查粘贴与撤销结果。
unsafe fn read_edit_text(edit: HWND) -> windows::core::Result<String> {
    let mut restored = [0u16; 256];
    unsafe {
        send(
            edit,
            WM_GETTEXT,
            restored.len(),
            restored.as_mut_ptr() as isize,
        )?;
    }
    let end = restored
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(restored.len());
    Ok(String::from_utf16_lossy(&restored[..end]))
}
