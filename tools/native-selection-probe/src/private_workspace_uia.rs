//! 在测试桌面中对本次新建的 Promptly 窗口检查界面和缺 Key 提示。
use std::{
    ffi::OsStr,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            StationsAndDesktops::{
                CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetProcessWindowStation,
                GetThreadDesktop, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
            },
            Threading::GetCurrentThreadId,
        },
        UI::{
            Accessibility::{
                CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
                IUIAutomationValuePattern, TreeScope_Descendants, UIA_InvokePatternId,
                UIA_ValuePatternId,
            },
            WindowsAndMessaging::{GetWindowTextW, GetWindowThreadProcessId},
        },
    },
    core::BSTR,
};

fn error(message: &str) -> windows::core::Error {
    windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), message)
}

unsafe fn object_name(handle: HANDLE) -> windows::core::Result<String> {
    let mut text = [0u16; 512];
    unsafe {
        GetUserObjectInformationW(
            handle,
            UOI_NAME,
            Some(text.as_mut_ptr().cast()),
            std::mem::size_of_val(&text) as u32,
            None,
        )?;
    }
    let end = text
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(text.len());
    Ok(String::from_utf16_lossy(&text[..end]))
}

/// 只访问父探针刚启动的窗口；固定合成文本不会读取用户现有窗口。
pub fn run() -> Result<(), String> {
    if std::env::var_os("PROMPTLY_PRIVATE_UIA_TEST").as_deref() != Some(OsStr::new("1")) {
        return Err("请从隔离窗口探针启动".into());
    }
    let hwnd = std::env::args()
        .nth(2)
        .and_then(|value| value.parse::<isize>().ok())
        .ok_or("缺少测试窗口")?;
    let pid = std::env::args()
        .nth(3)
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or("缺少测试进程")?;
    let desktop = std::env::var("PROMPTLY_PRIVATE_UIA_DESKTOP").map_err(|_| "缺少测试桌面")?;
    unsafe { verify(HWND(hwnd as *mut _), pid, &desktop) }.map_err(|error| error.to_string())
}

unsafe fn find(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
    expected: &str,
) -> windows::core::Result<Option<IUIAutomationElement>> {
    unsafe {
        let items = root.FindAll(TreeScope_Descendants, &automation.CreateTrueCondition()?)?;
        for index in 0..items.Length()?.min(3000) {
            let element = items.GetElement(index)?;
            if element
                .CurrentName()
                .is_ok_and(|name| name.to_string().contains(expected))
            {
                return Ok(Some(element));
            }
        }
        Ok(None)
    }
}

// 同名标题和输入框可能同时存在；只有真正支持 ValuePattern 的控件可用于输入。
unsafe fn find_editor(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
    expected: &str,
) -> windows::core::Result<Option<IUIAutomationValuePattern>> {
    unsafe {
        let items = root.FindAll(TreeScope_Descendants, &automation.CreateTrueCondition()?)?;
        for index in 0..items.Length()?.min(3000) {
            let element = items.GetElement(index)?;
            if element.CurrentName().is_ok_and(|name| name == expected)
                && let Ok(pattern) =
                    element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            {
                return Ok(Some(pattern));
            }
        }
        Ok(None)
    }
}

unsafe fn find_button(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
    expected: &str,
) -> windows::core::Result<Option<IUIAutomationInvokePattern>> {
    unsafe {
        let items = root.FindAll(TreeScope_Descendants, &automation.CreateTrueCondition()?)?;
        for index in 0..items.Length()?.min(3000) {
            let element = items.GetElement(index)?;
            if element
                .CurrentName()
                .is_ok_and(|name| name.to_string().contains(expected))
                && element.CurrentIsEnabled()?.as_bool()
                && let Ok(pattern) =
                    element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            {
                return Ok(Some(pattern));
            }
        }
        Ok(None)
    }
}

unsafe fn verify(hwnd: HWND, pid: u32, desktop: &str) -> windows::core::Result<()> {
    unsafe {
        if !desktop.starts_with("PromptlyPrivateAppTest-")
            || object_name(HANDLE(GetProcessWindowStation()?.0))? != "WinSta0"
            || object_name(HANDLE(GetThreadDesktop(GetCurrentThreadId())?.0))? != desktop
        {
            return Err(error("测试桌面不匹配"));
        }
        // 只读取输入桌面名称；若测试桌面已被切换为输入桌面则不操作窗口。
        let input = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)?;
        let input_name = object_name(HANDLE(input.0));
        CloseDesktop(input)?;
        if input_name?.eq_ignore_ascii_case(desktop) {
            return Err(error("测试桌面意外成为输入桌面"));
        }
        let mut actual_pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut actual_pid));
        let mut title = [0u16; 256];
        let length = GetWindowTextW(hwnd, &mut title).max(0) as usize;
        if actual_pid != pid || String::from_utf16_lossy(&title[..length]) != "Promptly" {
            return Err(error("测试窗口不属于指定进程"));
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            println!("UIA 对象已创建");
            let root = automation.ElementFromHandle(hwnd)?;
            println!("已取得测试窗口 UIA 元素");
            let deadline = Instant::now() + Duration::from_secs(6);
            let value = loop {
                if let Some(pattern) = find_editor(&automation, &root, "原始需求")? {
                    break pattern;
                }
                if Instant::now() >= deadline {
                    return Err(error("未找到工作台原文输入框"));
                }
                std::thread::sleep(Duration::from_millis(150));
            };
            println!("已找到支持 ValuePattern 的原文输入框");
            let original = "隔离测试：保留否定，不修改文件。";
            value.SetValue(&BSTR::from(original))?;
            println!("已写入固定测试文字");
            let invoke = loop {
                if let Some(pattern) = find_button(&automation, &root, "开始优化")? {
                    break pattern;
                }
                if Instant::now() >= deadline {
                    return Err(error("未找到可用的优化按钮"));
                }
                std::thread::sleep(Duration::from_millis(150));
            };
            println!("已找到可用优化按钮");
            invoke.Invoke()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if find(&automation, &root, "请先配置 OpenAI API Key")?.is_some() {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(error("未观察到缺少 Key 的提示"));
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            if value.CurrentValue()? != original {
                return Err(error("缺 Key 后原文未保留"));
            }
            println!("真实 WebView 工作台输入、IPC 缺 Key 提示和原文保留通过");
            let settings =
                find_button(&automation, &root, "设置")?.ok_or_else(|| error("未找到设置入口"))?;
            settings.Invoke()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            let model = loop {
                if let Some(pattern) = find_editor(&automation, &root, "模型")? {
                    break pattern;
                }
                if Instant::now() >= deadline {
                    return Err(error("未找到模型设置输入框"));
                }
                std::thread::sleep(Duration::from_millis(150));
            };
            model.SetValue(&BSTR::from("promptly-synthetic-test-model"))?;
            let save = find_button(&automation, &root, "保存设置")?
                .ok_or_else(|| error("未找到设置保存按钮"))?;
            save.Invoke()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if find(&automation, &root, "设置已保存")?.is_some() {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(error("未观察到设置保存成功"));
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            println!("真实 WebView 模型设置与 IPC 保存通过");
            Ok(())
        })();
        CoUninitialize();
        result
    }
}
