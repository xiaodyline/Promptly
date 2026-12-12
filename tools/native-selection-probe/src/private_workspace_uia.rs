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
            Input::KeyboardAndMouse::{
                MOD_ALT, MOD_CONTROL, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_F24,
            },
            WindowsAndMessaging::{
                GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_MINIMIZE,
                ShowWindowAsync,
            },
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
            if element.CurrentName().is_ok_and(|name| {
                name == expected
                    || (expected == "API Key" && name.to_string().starts_with(expected))
            }) && let Ok(pattern) =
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
            let ipc_deadline = Instant::now() + Duration::from_secs(6);
            loop {
                if find(&automation, &root, "隔离 IPC 边界通过")?.is_some() {
                    println!(
                        "真实 WebView：公开设置可读，未授权插件、未注册命令及 CSP 禁止的连接被拒绝"
                    );
                    break;
                }
                if find(&automation, &root, "隔离 IPC 边界失败")?.is_some() {
                    return Err(error("真实 WebView IPC 边界检查失败"));
                }
                if Instant::now() >= ipc_deadline {
                    return Err(error("未观察到真实 WebView IPC 检查结果"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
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
            let startup_conflict = std::env::var_os("PROMPTLY_PRIVATE_UIA_STARTUP_CONFLICT")
                .as_deref()
                == Some(OsStr::new("1"));
            if startup_conflict {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    if find(&automation, &root, "快捷键注册失败，请在设置中修改")?.is_some()
                    {
                        break;
                    }
                    if Instant::now() >= deadline {
                        return Err(error("启动冲突时未显示快捷键注册失败"));
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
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
            if startup_conflict {
                println!("启动冲突时手动工作台可输入并触发优化");
                return Ok(());
            }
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
            // 父进程持有 F22；先验证冲突提示，再验证真实 IPC 更换为 F23。
            let shortcut = find_editor(&automation, &root, "快捷键")?
                .ok_or_else(|| error("未找到快捷键输入框"))?;
            shortcut.SetValue(&BSTR::from("Ctrl+Alt+Shift+F22"))?;
            find_button(&automation, &root, "保存快捷键")?
                .ok_or_else(|| error("未找到快捷键保存按钮"))?
                .Invoke()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if find(&automation, &root, "快捷键无效或已被其他应用占用")?.is_some()
                {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(error("未观察到快捷键冲突提示"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            // 冲突后旧快捷键仍应被应用持有；意外注册成功时立即释放探针自己的注册。
            match RegisterHotKey(
                None,
                0x5a13,
                MOD_CONTROL | MOD_ALT | MOD_SHIFT,
                u32::from(VK_F24.0),
            ) {
                Err(error) if error.code().0 as u32 & 0xffff == 1409 => (),
                Ok(()) => {
                    let _ = UnregisterHotKey(None, 0x5a13);
                    return Err(error("快捷键冲突后旧快捷键未保留"));
                }
                Err(error) => return Err(error),
            }
            shortcut.SetValue(&BSTR::from("Ctrl+Alt+Shift+F23"))?;
            find_button(&automation, &root, "保存快捷键")?
                .ok_or_else(|| error("未找到快捷键保存按钮"))?
                .Invoke()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if find(&automation, &root, "快捷键已更新")?.is_some() {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(error("未观察到快捷键更新提示"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            println!("真实界面快捷键冲突提示与更换成功");
            // 先关闭旧提示，确保下面看到的是本次等价组合保存的实际响应。
            find_button(&automation, &root, "关闭提示")?
                .ok_or_else(|| error("未找到提示关闭按钮"))?
                .Invoke()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            while find(&automation, &root, "快捷键已更新")?.is_some() {
                if Instant::now() >= deadline {
                    return Err(error("旧快捷键提示未关闭"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            shortcut.SetValue(&BSTR::from("Alt+Ctrl+Shift+F23"))?;
            find_button(&automation, &root, "保存快捷键")?
                .ok_or_else(|| error("未找到快捷键保存按钮"))?
                .Invoke()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if find(&automation, &root, "快捷键已更新")?.is_some() {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(error("等价快捷键未能保存"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            println!("真实界面更改等价快捷键的书写顺序成功");
            // 固定合成值只在测试实现的内存中生效，不读取或保存用户真实密钥。
            let key_input = find_editor(&automation, &root, "API Key")?
                .ok_or_else(|| error("未找到测试 Key 输入框"))?;
            key_input.SetValue(&BSTR::from("promptly-synthetic-key"))?;
            let deadline = Instant::now() + Duration::from_secs(5);
            let save_key = loop {
                if let Some(button) = find_button(&automation, &root, "保存 Key")? {
                    break button;
                }
                if Instant::now() >= deadline {
                    return Err(error("测试 Key 保存按钮不可用"));
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            save_key.Invoke()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if find(&automation, &root, "API Key 已安全保存")?.is_some() {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(error("未观察到合成 Key 保存状态"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            println!("合成 Key 已由测试实现接收");
            find_button(&automation, &root, "工作台")?
                .ok_or_else(|| error("未找到工作台入口"))?
                .Invoke()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            let capture = loop {
                if let Some(button) = find_button(&automation, &root, "触发隔离采集")? {
                    break button;
                }
                if Instant::now() >= deadline {
                    return Err(error("未找到隔离采集入口"));
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            // 仅操作已核对进程和桌面的测试窗口。先确认确实最小化，避免恢复测试空跑。
            if !ShowWindowAsync(hwnd, SW_MINIMIZE).as_bool() {
                return Err(error("无法最小化隔离窗口"));
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            while !IsIconic(hwnd).as_bool() {
                if Instant::now() >= deadline {
                    return Err(error("隔离窗口没有进入最小化状态"));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            capture.Invoke()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            while IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
                if Instant::now() >= deadline {
                    return Err(error("合成采集未恢复最小化的窗口"));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            println!("合成采集已恢复最小化的真实窗口");
            let deadline = Instant::now() + Duration::from_secs(5);
            let result = loop {
                if let Some(pattern) = find_editor(&automation, &root, "优化结果")?
                    && pattern
                        .CurrentValue()
                        .is_ok_and(|text| text == "模拟整理后的需求")
                    && pattern
                        .CurrentIsReadOnly()
                        .is_ok_and(|readonly| !readonly.as_bool())
                    && find(&automation, &root, "请手动复制")?.is_some()
                {
                    break pattern;
                }
                if Instant::now() >= deadline {
                    return Err(error("未观察到合成优化结果"));
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            if find(&automation, &root, "测试待确认项")?.is_none() {
                return Err(error("未显示合成待确认项"));
            }
            let captured = find_editor(&automation, &root, "原始需求")?
                .ok_or_else(|| error("未找到采集后的原文"))?;
            let original_matches = captured.CurrentValue()? == "隔离采集：保留用户原意。";
            // WebView 的 UIA 文本节点可能拆分标签；由测试脚本核验 DOM 后暴露固定状态。
            let deadline = Instant::now() + Duration::from_secs(5);
            let source_visible = loop {
                if find(&automation, &root, "隔离采集来源检查通过")?.is_some() {
                    break true;
                }
                if Instant::now() >= deadline {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            println!("隔离采集原文一致：{original_matches}；来源标签 DOM 检查：{source_visible}");
            if !original_matches || !source_visible {
                return Err(error("隔离采集原文或来源不匹配"));
            }
            println!("真实 WebView 接收后端采集事件并自动生成，来源和原文一致");
            println!("合成结果与待确认项已显示");
            result.SetValue(&BSTR::from("用户编辑的合成结果"))?;
            let deadline = Instant::now() + Duration::from_secs(5);
            let undo = loop {
                if let Some(button) = find_button(&automation, &root, "撤销")? {
                    break button;
                }
                if Instant::now() >= deadline {
                    return Err(error("撤销按钮不可用"));
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            undo.Invoke()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if result.CurrentValue()? == "模拟整理后的需求" {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(error("合成结果撤销失败"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            println!("结果编辑撤销成功");
            let copy =
                find_button(&automation, &root, "复制")?.ok_or_else(|| error("未找到复制按钮"))?;
            copy.Invoke()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if find(&automation, &root, "测试环境禁止复制")?.is_some() {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(error("未显示注入的复制失败"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if result.CurrentValue()? != "模拟整理后的需求" {
                return Err(error("复制失败后结果未保留"));
            }
            println!("真实 WebView 合成生成、待确认项、撤销和复制失败保留通过；未调用网络");
            Ok(())
        })();
        CoUninitialize();
        result
    }
}
