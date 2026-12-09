use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

// 只验证本机合成的测试文字，不输出或持久化其他应用的真实内容。
fn main() {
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
