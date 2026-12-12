//! 在 WinSta0 的非激活桌面测试调试版应用，不触碰用户窗口和剪贴板。
use std::{
    ffi::OsStr,
    io::{Read, Write},
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, HWND, LPARAM, LRESULT, SetHandleInformation,
            WAIT_OBJECT_0, WPARAM,
        },
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
            StationsAndDesktops::{EnumDesktopWindows, HDESK},
            Threading::{
                CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
                GetExitCodeProcess, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
                STARTUPINFOW, TerminateProcess, WaitForSingleObject,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                MOD_ALT, MOD_CONTROL, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_F22, VK_F23,
                VK_F24,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, FindWindowW, GetWindowTextW,
                GetWindowThreadProcessId, IsWindowVisible, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
                WINDOW_EX_STYLE, WM_CLOSE, WS_POPUP,
            },
        },
    },
    core::{BOOL, PCWSTR, PWSTR, w},
};

fn error(message: &str) -> windows::core::Error {
    windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), message)
}

/// 仅从专用脚本启动，测试目录必须是此前建立的独立合成数据目录。
pub fn run() -> Result<(), String> {
    if std::env::var_os("PROMPTLY_PRIVATE_APP_TEST").as_deref() != Some(OsStr::new("1")) {
        return Err("请通过测试脚本启动".into());
    }
    unsafe {
        (|| -> windows::core::Result<()> {
            super::private_desktop_hotkey::with_private_desktop(|desktop, name| {
                run_on_desktop(desktop, name, false, false)
            })?;
            // 重新启动应用时复用同一合成数据库，但始终创建新的非激活桌面。
            super::private_desktop_hotkey::with_private_desktop(|desktop, name| {
                run_on_desktop(desktop, name, true, false)
            })?;
            // 另一次重启前先占用保存的快捷键，验证冲突时的手动入口。
            super::private_desktop_hotkey::with_private_desktop(|desktop, name| {
                run_on_desktop(desktop, name, true, true)
            })
        })()
    }
    .map_err(|error| error.to_string())
}

// 父探针退出或失败时结束本次启动的应用与 WebView 子进程。
struct Child {
    job: HANDLE,
    process: HANDLE,
    thread: HANDLE,
}
impl Drop for Child {
    fn drop(&mut self) {
        unsafe {
            let _ = TerminateProcess(self.process, 0);
            let _ = WaitForSingleObject(self.process, 5000);
            let _ = CloseHandle(self.thread);
            let _ = CloseHandle(self.process);
            let _ = CloseHandle(self.job);
        }
    }
}
struct TestWindow(HWND);
impl Drop for TestWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}
// UIA 独立子进程可能卡住；析构只终止本次探针，不终止用户进程。
struct Worker {
    process: HANDLE,
    thread: HANDLE,
}
impl Drop for Worker {
    fn drop(&mut self) {
        unsafe {
            let _ = TerminateProcess(self.process, 0);
            let _ = WaitForSingleObject(self.process, 2000);
            let _ = CloseHandle(self.thread);
            let _ = CloseHandle(self.process);
        }
    }
}
// 只注销本测试窗口成功注册的快捷键。
struct Registration(HWND, i32);
impl Drop for Registration {
    fn drop(&mut self) {
        unsafe {
            let _ = UnregisterHotKey(Some(self.0), self.1);
        }
    }
}

struct Search {
    pid: u32,
    window: HWND,
}
unsafe extern "system" fn find_window(hwnd: HWND, data: LPARAM) -> BOOL {
    unsafe {
        let search = &mut *(data.0 as *mut Search);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == search.pid {
            let mut title = [0u16; 256];
            let len = GetWindowTextW(hwnd, &mut title).max(0) as usize;
            if String::from_utf16_lossy(&title[..len]) == "Promptly" {
                search.window = hwnd;
                return BOOL(0);
            }
        }
        BOOL(1)
    }
}

// 拒绝未带隔离测试入口的二进制，防止误用正式构建读取真实应用数据。
fn contains_guard(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let needle = b"PROMPTLY_PRIVATE_APP_DESKTOP";
    let mut buffer = [0u8; 32768];
    let mut tail = Vec::new();
    loop {
        let Ok(length) = file.read(&mut buffer) else {
            return false;
        };
        if length == 0 {
            return false;
        }
        tail.extend_from_slice(&buffer[..length]);
        if tail.windows(needle.len()).any(|window| window == needle) {
            return true;
        }
        let keep = tail.len().min(needle.len() - 1);
        tail.drain(..tail.len() - keep);
    }
}

// UIA 提供程序可能卡死或崩溃；子进程仅访问本次测试窗口，超时后结束。
unsafe fn check_workspace(
    root: &Path,
    desktop_name: &str,
    hwnd: HWND,
    pid: u32,
    job: HANDLE,
    startup_conflict: bool,
) -> Result<(), String> {
    unsafe {
        let executable = std::env::current_exe().map_err(|_| "无法找到 UIA 探针")?;
        let log_path = root.join(format!("{desktop_name}.uia.log"));
        let log = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&log_path)
            .map_err(|_| "无法创建 UIA 测试日志")?;
        let output_handle = HANDLE(log.as_raw_handle());
        SetHandleInformation(output_handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)
            .map_err(|_| "无法准备 UIA 日志")?;
        // UIA 子进程不继承真实 API Key 或外部 WebView 调试设置。
        let mut env: Vec<_> = std::env::vars_os()
            .filter(|(key, _)| {
                let name = key.to_string_lossy().to_ascii_uppercase();
                !name.starts_with("PROMPTLY_")
                    && !name.starts_with("WEBVIEW2_")
                    && name != "OPENAI_API_KEY"
            })
            .collect();
        env.push(("PROMPTLY_PRIVATE_UIA_TEST".into(), "1".into()));
        env.push(("PROMPTLY_PRIVATE_UIA_DESKTOP".into(), desktop_name.into()));
        if startup_conflict {
            env.push(("PROMPTLY_PRIVATE_UIA_STARTUP_CONFLICT".into(), "1".into()));
        }
        env.sort_by_key(|(key, _)| key.to_string_lossy().to_ascii_lowercase());
        let mut environment = Vec::<u16>::new();
        for (key, value) in env {
            environment.extend(key.encode_wide());
            environment.push('=' as u16);
            environment.extend(value.encode_wide());
            environment.push(0);
        }
        environment.push(0);
        let application: Vec<u16> = executable
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mut command: Vec<u16> = format!(
            "\"{}\" --private-workspace-uia {} {pid}",
            executable.display(),
            hwnd.0 as isize
        )
        .encode_utf16()
        .chain(Some(0))
        .collect();
        let mut desktop: Vec<u16> = format!("WinSta0\\{desktop_name}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut_ptr()),
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: HANDLE::default(),
            hStdOutput: output_handle,
            hStdError: output_handle,
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_NO_WINDOW | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            Some(environment.as_ptr().cast()),
            PCWSTR::null(),
            &startup,
            &mut process,
        )
        .map_err(|_| "无法启动 UIA 探针")?;
        let worker = Worker {
            process: process.hProcess,
            thread: process.hThread,
        };
        AssignProcessToJobObject(job, worker.process).map_err(|_| "无法隔离 UIA 探针")?;
        if ResumeThread(worker.thread) == u32::MAX {
            return Err("无法继续 UIA 探针".into());
        }
        // 常规路径增加了第二个 WebView 的创建、两轮显隐及编辑，仍对每个阶段单独限时。
        let deadline = if startup_conflict { 30000 } else { 90000 };
        if WaitForSingleObject(worker.process, deadline) != WAIT_OBJECT_0 {
            let partial = std::fs::read_to_string(&log_path).unwrap_or_default();
            return Err(format!("UIA 探针超时：{}", partial.trim()));
        }
        let mut code = 0;
        GetExitCodeProcess(worker.process, &mut code).map_err(|_| "无法读取 UIA 探针状态")?;
        let output = std::fs::read_to_string(&log_path).unwrap_or_default();
        if code != 0 {
            return Err(format!("UIA 探针退出 {code}：{}", output.trim()));
        }
        print!("{output}");
        Ok(())
    }
}

// 验证根目录和调试入口后才启动子进程；测试只操作该进程及其新建窗口。
unsafe fn run_on_desktop(
    desktop: HDESK,
    desktop_name: &str,
    restart: bool,
    startup_conflict: bool,
) -> windows::core::Result<()> {
    unsafe {
        let root = PathBuf::from(
            std::env::var_os("PROMPTLY_PRIVATE_APP_ROOT").ok_or_else(|| error("缺少测试目录"))?,
        )
        .canonicalize()
        .map_err(|_| error("测试目录不可用"))?;
        let temp = std::env::temp_dir()
            .canonicalize()
            .map_err(|_| error("临时目录不可用"))?;
        if root.parent() != Some(temp.as_path())
            || !root
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("PromptlyAppSmoke-"))
        {
            return Err(error("测试目录位置不匹配"));
        }
        let marker = root.join("promptly-private-test.marker");
        let marker_meta =
            std::fs::symlink_metadata(&marker).map_err(|_| error("缺少测试目录标记"))?;
        if !marker_meta.is_file()
            || marker_meta.file_type().is_symlink()
            || marker_meta.len() > 128
            || std::fs::read_to_string(marker)
                .map_err(|_| error("无法读取测试目录标记"))?
                .trim()
                != "Promptly synthetic private desktop test v1"
        {
            return Err(error("测试目录标记无效"));
        }
        for relative in ["app", "webview"] {
            if std::fs::symlink_metadata(root.join(relative))
                .map_err(|_| error("测试子目录不可用"))?
                .file_type()
                .is_symlink()
            {
                return Err(error("测试子目录不能是链接"));
            }
            let path = root
                .join(relative)
                .canonicalize()
                .map_err(|_| error("测试子目录不可用"))?;
            if path.parent() != Some(root.as_path()) {
                return Err(error("测试子目录不属于测试目录"));
            }
        }
        let db = root.join("app").join("promptly.sqlite3");
        if db.exists() {
            if !db.is_file()
                || std::fs::symlink_metadata(&db)
                    .map_err(|_| error("测试数据库不可用"))?
                    .file_type()
                    .is_symlink()
            {
                return Err(error("测试数据库无效"));
            }
        } else if std::fs::read_dir(root.join("app"))
            .map_err(|_| error("测试应用目录不可用"))?
            .next()
            .is_some()
        {
            return Err(error("新测试应用目录必须为空"));
        }
        let executable = PathBuf::from(
            std::env::var_os("PROMPTLY_PRIVATE_APP_PATH").ok_or_else(|| error("缺少调试程序"))?,
        )
        .canonicalize()
        .map_err(|_| error("调试程序不可用"))?;
        if !contains_guard(&executable) {
            return Err(error("程序缺少测试保护，拒绝启动"));
        }
        let probe = TestWindow(CreateWindowExW(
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
        )?);
        let modifiers = MOD_CONTROL | MOD_ALT | MOD_SHIFT;
        let startup_occupied = if startup_conflict {
            // 仅占用本测试此前保存的 F23，不注销其他程序的快捷键。
            RegisterHotKey(Some(probe.0), 0x5a14, modifiers, u32::from(VK_F23.0))?;
            Some(Registration(probe.0, 0x5a14))
        } else {
            None
        };
        let log_path = root.join(format!("{desktop_name}.log"));
        let mut log = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&log_path)
            .map_err(|_| error("无法新建测试日志"))?;
        log.flush().map_err(|_| error("无法准备测试日志"))?;
        let log_handle = HANDLE(log.as_raw_handle());
        SetHandleInformation(log_handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)?;
        // 测试应用不继承真实 API Key，应用与 WebView 数据指向合成目录。
        let mut env: Vec<_> = std::env::vars_os()
            .filter(|(key, _)| {
                let name = key.to_string_lossy().to_ascii_uppercase();
                !name.starts_with("PROMPTLY_")
                    && !name.starts_with("WEBVIEW2_")
                    && name != "OPENAI_API_KEY"
            })
            .collect();
        env.push(("PROMPTLY_PRIVATE_APP_DESKTOP".into(), desktop_name.into()));
        if restart {
            env.push(("PROMPTLY_PRIVATE_APP_RESTART".into(), "1".into()));
        }
        env.push(("PROMPTLY_PRIVATE_APP_ROOT".into(), root.as_os_str().into()));
        env.push((
            "PROMPTLY_TEST_EXPECTED_STATION".into(),
            "deny-interactive-station".into(),
        ));
        // 重启只复用 SQLite。上一次桌面的 WebView2 进程可能仍在释放配置目录。
        let profile = root.join("webview").join(desktop_name);
        std::fs::create_dir(&profile).map_err(|_| error("无法新建隔离 WebView 目录"))?;
        env.push(("WEBVIEW2_USER_DATA_FOLDER".into(), profile.into_os_string()));
        env.sort_by_key(|(key, _)| key.to_string_lossy().to_ascii_lowercase());
        let mut environment = Vec::<u16>::new();
        for (key, value) in env {
            environment.extend(key.encode_wide());
            environment.push('=' as u16);
            environment.extend(value.encode_wide());
            environment.push(0);
        }
        environment.push(0);
        let job = CreateJobObjectW(None, PCWSTR::null())?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )?;
        let application: Vec<u16> = executable
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mut command: Vec<u16> = format!("\"{}\"", executable.display())
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut desktop_path: Vec<u16> = format!("WinSta0\\{desktop_name}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop_path.as_mut_ptr()),
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: HANDLE::default(),
            hStdOutput: log_handle,
            hStdError: log_handle,
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_NO_WINDOW | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            Some(environment.as_ptr().cast()),
            PCWSTR::null(),
            &startup,
            &mut process,
        )?;
        let child = Child {
            job,
            process: process.hProcess,
            thread: process.hThread,
        };
        AssignProcessToJobObject(child.job, child.process)?;
        if ResumeThread(child.thread) == u32::MAX {
            return Err(error("测试应用启动失败"));
        }
        let stages = root.join(format!("{desktop_name}.stages"));
        let started = Instant::now();
        let window = loop {
            if WaitForSingleObject(child.process, 0) == WAIT_OBJECT_0 {
                return Err(error(&format!(
                    "测试应用提前退出：{}",
                    std::fs::read_to_string(&log_path).unwrap_or_default()
                )));
            }
            let mut search = Search {
                pid: process.dwProcessId,
                window: HWND::default(),
            };
            let _ = EnumDesktopWindows(
                Some(desktop),
                Some(find_window),
                LPARAM((&mut search as *mut Search) as isize),
            );
            let stage = std::fs::read_to_string(&stages).unwrap_or_default();
            if stage.contains("shortcut-failed") && !startup_conflict {
                return Err(error("真实 Tauri 快捷键注册失败"));
            }
            if stage.contains(if startup_conflict {
                "shortcut-failed"
            } else {
                "shortcut-ok"
            }) && !search.window.0.is_null()
                && IsWindowVisible(search.window).as_bool()
            {
                break search.window;
            }
            if started.elapsed() > Duration::from_secs(30) {
                return Err(error(&format!("未观察到可见窗口与快捷键注册：{stage}")));
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        if startup_conflict {
            check_workspace(
                &root,
                desktop_name,
                window,
                process.dwProcessId,
                child.job,
                true,
            )
            .map_err(|reason| error(&format!("启动冲突工作台检查未通过：{reason}")))?;
            drop(child);
            drop(startup_occupied);
            RegisterHotKey(Some(probe.0), 0x5a11, modifiers, u32::from(VK_F23.0))?;
            drop(Registration(probe.0, 0x5a11));
            println!("启动冲突提示与手动工作台通过，测试快捷键已释放");
            return Ok(());
        }
        println!("真实 Tauri 窗口可见，快捷键注册成功（测试时禁用托盘和采集）");
        if restart {
            // 开关保存为开启时，下一次启动应准备好第二个窗口，未划词前保持隐藏。
            let popup = FindWindowW(None, w!("Promptly 划词浮窗"))
                .map_err(|_| error("重启后没有恢复已开启的划词浮窗"))?;
            let mut popup_pid = 0;
            GetWindowThreadProcessId(popup, Some(&mut popup_pid));
            if popup_pid != process.dwProcessId || IsWindowVisible(popup).as_bool() {
                return Err(error("重启后的划词窗口归属错误或在无选区时可见"));
            }
            println!("重启已恢复划词开关，浮窗在无选区时保持隐藏");
            // 应用重启后必须重新持有上次通过界面保存的 F23。
            match RegisterHotKey(Some(probe.0), 0x5a10, modifiers, u32::from(VK_F23.0)) {
                Err(error) if error.code().0 as u32 & 0xffff == 1409 => (),
                Ok(()) => {
                    let _registration = Registration(probe.0, 0x5a10);
                    return Err(error("重启后未注册保存的快捷键"));
                }
                Err(error) => return Err(error),
            }
            drop(child);
            RegisterHotKey(Some(probe.0), 0x5a11, modifiers, u32::from(VK_F23.0))?;
            drop(Registration(probe.0, 0x5a11));
            println!("重新启动后加载已保存的快捷键，测试进程退出后释放");
            return Ok(());
        }
        // 只在测试期间占用一组罕用快捷键，模拟其他程序造成的冲突。
        RegisterHotKey(Some(probe.0), 0x5a12, modifiers, u32::from(VK_F22.0))?;
        let occupied = Registration(probe.0, 0x5a12);
        match RegisterHotKey(Some(probe.0), 0x5a10, modifiers, u32::from(VK_F24.0)) {
            Err(error) if error.code().0 as u32 & 0xffff == 1409 => {
                println!("应用运行时，重复注册被系统拒绝")
            }
            Ok(()) => {
                let _registration = Registration(probe.0, 0x5a10);
                return Err(error("应用运行时未检测到快捷键冲突"));
            }
            Err(error) => return Err(error),
        }
        check_workspace(
            &root,
            desktop_name,
            window,
            process.dwProcessId,
            child.job,
            false,
        )
        .map_err(|reason| error(&format!("工作台检查未通过：{reason}")))?;
        drop(occupied);
        // 界面改为 F23 后，旧组合应释放，新组合仍由应用持有。
        RegisterHotKey(Some(probe.0), 0x5a10, modifiers, u32::from(VK_F24.0))?;
        drop(Registration(probe.0, 0x5a10));
        match RegisterHotKey(Some(probe.0), 0x5a10, modifiers, u32::from(VK_F23.0)) {
            Err(error) if error.code().0 as u32 & 0xffff == 1409 => {
                println!("界面更换后旧快捷键已释放，新快捷键由应用持有")
            }
            Ok(()) => {
                let _registration = Registration(probe.0, 0x5a10);
                return Err(error("应用未持有新快捷键"));
            }
            Err(error) => return Err(error),
        }
        let mut ignored = 0usize;
        if SendMessageTimeoutW(
            window,
            WM_CLOSE,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            3000,
            Some(&mut ignored),
        ) == LRESULT(0)
        {
            return Err(error("窗口关闭消息失败"));
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while IsWindowVisible(window).as_bool() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        if IsWindowVisible(window).as_bool()
            || WaitForSingleObject(child.process, 0) == WAIT_OBJECT_0
        {
            return Err(error("关闭后窗口未隐藏或应用已退出"));
        }
        println!("关闭窗口后隐藏，应用进程继续运行");
        drop(child);
        RegisterHotKey(Some(probe.0), 0x5a11, modifiers, u32::from(VK_F23.0))?;
        drop(Registration(probe.0, 0x5a11));
        println!("测试进程退出后，快捷键可重新注册并释放");
        drop(probe);
        drop(log);
        Ok(())
    }
}
