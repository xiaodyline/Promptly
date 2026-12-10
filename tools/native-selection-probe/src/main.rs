use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

mod isolated_notepad;
mod isolated_worker;
mod private_app_window;
mod private_desktop_hotkey;
mod private_workspace_uia;

// 只验证本机合成的测试文字，不输出或持久化其他应用的真实内容。
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--private-workspace-uia") {
        if let Err(error) = private_workspace_uia::run() {
            eprintln!("工作台 UIA 检查失败：{error}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--private-app-window") {
        if let Err(error) = private_app_window::run() {
            eprintln!("非激活桌面应用测试失败：{error}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--private-desktop-hotkey") {
        if let Err(error) = private_desktop_hotkey::run() {
            eprintln!("非激活桌面快捷键测试失败：{error}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--isolated-notepad") {
        if let Err(error) = isolated_notepad::run() {
            eprintln!("隔离记事本测试失败：{error}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--hidden-provider") {
        if let Err(error) = hidden_provider(&std::env::args().nth(2).unwrap_or_default()) {
            eprintln!("测试控件启动失败: {error}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--self-test") {
        for case in ["single", "multi", "empty", "password"] {
            match synthetic_probe(case) {
                Ok(true) => println!("合成控件 {case} 测试通过"),
                Ok(false) => {
                    eprintln!("合成控件 {case} 测试结果不匹配");
                    std::process::exit(1);
                }
                Err(error) => {
                    eprintln!("合成控件 {case} 测试失败: {error}");
                    std::process::exit(1);
                }
            }
        }
        for case in ["single", "multi", "empty", "password"] {
            match cross_process_probe(case) {
                Ok(true) => println!("跨进程合成控件 {case} 测试通过"),
                Ok(false) => {
                    eprintln!("跨进程合成控件 {case} 测试结果不匹配");
                    std::process::exit(1);
                }
                Err(error) => {
                    eprintln!("跨进程合成控件 {case} 测试失败: {error}");
                    std::process::exit(1);
                }
            }
        }
        return;
    }
    let expected = "Promptly 测试 ABC 123";
    let expected_window = std::env::args()
        .nth(1)
        .and_then(|value| value.parse::<isize>().ok());
    if expected_window.is_none() {
        eprintln!("必须提供记事本测试窗口句柄");
        std::process::exit(2);
    }
    match probe(expected, expected_window.unwrap()) {
        Ok(()) => {}
        Err(error) => {
            eprintln!("读取失败: {error}");
            std::process::exit(1);
        }
    }
}

// 在子进程中创建不可见控件并运行消息循环，供 UIA 跨进程调用。
fn hidden_provider(case: &str) -> windows::core::Result<()> {
    use std::io::Write;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::LoadLibraryW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, GetMessageW, MSG, SendMessageW, TranslateMessage,
        WINDOW_EX_STYLE, WINDOW_STYLE, WS_POPUP,
    };
    use windows::core::w;
    unsafe {
        let _module = LoadLibraryW(w!("msftedit.dll"))?;
        let text = if case == "multi" {
            w!("Promptly 第一行\r\n第二行 ABC 123")
        } else {
            w!("Promptly 测试 ABC 123")
        };
        let style = WINDOW_STYLE(WS_POPUP.0 | if case == "password" { 0x20 } else { 0x04 });
        let window = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("RICHEDIT50W"),
            text,
            style,
            0,
            0,
            300,
            100,
            None,
            None,
            None,
            None,
        )?;
        SendMessageW(
            window,
            0x00B1,
            Some(WPARAM(0)),
            Some(LPARAM(if case == "empty" { 0 } else { -1 })),
        );
        println!("{}", window.0 as isize);
        let _ = std::io::stdout().flush();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Ok(())
    }
}

// 只连接子进程创建的句柄；超时终止子进程，不切换用户焦点或访问剪贴板。
fn cross_process_probe(case: &str) -> Result<bool, String> {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use windows::Win32::Foundation::HWND;
    let mut child = Command::new(std::env::current_exe().map_err(|_| "测试组件不可用")?)
        .args(["--hidden-provider", case])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法启动测试控件")?;
    let stdout = child.stdout.take().ok_or("无法读取测试句柄")?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = sender.send(line);
    });
    let result = (|| {
        let line = receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "测试控件启动超时")?;
        let hwnd = line.trim().parse::<isize>().map_err(|_| "测试句柄无效")?;
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                .ok()
                .map_err(|_| "COM 初始化失败")?;
            let checked = (|| -> windows::core::Result<bool> {
                let automation: IUIAutomation =
                    CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
                let element = automation.ElementFromHandle(HWND(hwnd as *mut _))?;
                if case == "password" {
                    return Ok(element.CurrentIsPassword()?.as_bool());
                }
                let pattern: IUIAutomationTextPattern =
                    element.GetCurrentPatternAs(UIA_TextPatternId)?;
                let ranges = pattern.GetSelection()?;
                if ranges.Length()? != 1 {
                    return Ok(false);
                }
                let text = ranges
                    .GetElement(0)?
                    .GetText(4096)?
                    .to_string()
                    .replace("\r\n", "\n")
                    .replace('\r', "\n");
                let expected = match case {
                    "multi" => "Promptly 第一行\n第二行 ABC 123",
                    "empty" => "",
                    _ => "Promptly 测试 ABC 123",
                };
                Ok(text == expected)
            })();
            CoUninitialize();
            checked.map_err(|error| format!("UIA 读取失败: {error}"))
        }
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

// 创建隐藏测试控件，避免修改用户的窗口、焦点或剪贴板。
fn synthetic_probe(case: &str) -> windows::core::Result<bool> {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::LoadLibraryW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WS_POPUP,
    };
    use windows::core::w;
    unsafe {
        let _module = LoadLibraryW(w!("msftedit.dll"))?;
        let text = if case == "multi" {
            w!("Promptly 第一行\r\n第二行 ABC 123")
        } else {
            w!("Promptly 测试 ABC 123")
        };
        let style = WINDOW_STYLE(WS_POPUP.0 | if case == "password" { 0x20 } else { 0x04 });
        let window = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("RICHEDIT50W"),
            text,
            style,
            0,
            0,
            300,
            100,
            None,
            None,
            None,
            None,
        )?;
        // EM_SETSEL 是标准编辑控件消息；只作用于本进程创建的隐藏窗口。
        SendMessageW(
            window,
            0x00B1,
            Some(WPARAM(0)),
            Some(LPARAM(if case == "empty" { 0 } else { -1 })),
        );
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let focused = automation.ElementFromHandle(window)?;
            if case == "password" {
                return Ok(focused.CurrentIsPassword()?.as_bool());
            }
            let pattern: IUIAutomationTextPattern =
                focused.GetCurrentPatternAs(UIA_TextPatternId)?;
            let ranges = pattern.GetSelection()?;
            if ranges.Length()? != 1 {
                return Ok(false);
            }
            let text = ranges
                .GetElement(0)?
                .GetText(4096)?
                .to_string()
                .replace("\r\n", "\n")
                .replace('\r', "\n");
            let expected = match case {
                "multi" => "Promptly 第一行\n第二行 ABC 123",
                "empty" => "",
                _ => "Promptly 测试 ABC 123",
            };
            Ok(text == expected)
        })();
        CoUninitialize();
        let _ = DestroyWindow(window);
        result
    }
}

// 调用前台控件的 UI Automation；仅在受保护属性和窗口归属明确时读取。
fn probe(expected: &str, expected_window: isize) -> windows::core::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let foreground = GetForegroundWindow();
            if foreground.0.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            // 避免读取其他应用的意外选区；只有指定测试窗口在前台时才继续。
            if foreground.0 as isize != expected_window {
                println!("测试窗口不是当前前台，未读取任何内容。");
                return Ok(());
            }
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let focused = automation.GetFocusedElement()?;
            let protected = focused.CurrentIsPassword()?.as_bool();
            println!("受保护字段: {protected}");
            if protected {
                return Ok(());
            }
            let walker = automation.RawViewWalker()?;
            let mut element = Some(focused.clone());
            let mut belongs = false;
            while let Some(current) = element {
                if current.CurrentNativeWindowHandle()? == foreground {
                    belongs = true;
                    break;
                }
                element = walker.GetParentElement(&current).ok();
            }
            println!("焦点属于前台窗口: {belongs}");
            if !belongs || GetForegroundWindow() != foreground {
                return Ok(());
            }
            let pattern: IUIAutomationTextPattern =
                match focused.GetCurrentPatternAs(UIA_TextPatternId) {
                    Ok(pattern) => pattern,
                    Err(_) => {
                        println!("支持 TextPattern: false");
                        return Ok(());
                    }
                };
            println!("支持 TextPattern: true");
            let ranges = pattern.GetSelection()?;
            let count = ranges.Length()?;
            println!("选区数量: {count}");
            if count == 1 {
                let text = ranges.GetElement(0)?.GetText(4096)?.to_string();
                println!("选区与测试文字匹配: {}", text == expected);
                println!("选区字符数: {}", text.chars().count());
            }
            Ok(())
        })();
        CoUninitialize();
        result
    }
}
