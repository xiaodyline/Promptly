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
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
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
                CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement,
                IUIAutomationElementArray, IUIAutomationInvokePattern, IUIAutomationTogglePattern,
                IUIAutomationValuePattern, TreeScope_Descendants, UIA_InvokePatternId,
                UIA_NamePropertyId, UIA_TogglePatternId, UIA_ValuePatternId,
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

// 每次查询只批量跨进程读取一次标签，避免窗口增多后逐元素往返挤占探针的等待时间。
unsafe fn descendants(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
) -> windows::core::Result<IUIAutomationElementArray> {
    unsafe {
        let cache = automation.CreateCacheRequest()?;
        cache.AddProperty(UIA_NamePropertyId)?;
        // WebView 正在切换可访问性树时会短暂返回 UIA_E_ELEMENTNOTAVAILABLE。
        // 只重试读取，不重复提交点击、写入等有副作用的操作。
        let condition = automation.CreateTrueCondition()?;
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match root.FindAllBuildCache(TreeScope_Descendants, &condition, &cache) {
                Err(e) if e.code().0 as u32 == 0x80040201 && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(100))
                }
                result => return result,
            }
        }
    }
}

unsafe fn find(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
    expected: &str,
) -> windows::core::Result<Option<IUIAutomationElement>> {
    unsafe {
        let items = descendants(automation, root)?;
        for index in 0..items.Length()?.min(3000) {
            let element = items.GetElement(index)?;
            if element
                .CachedName()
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
        let items = descendants(automation, root)?;
        for index in 0..items.Length()?.min(3000) {
            let element = items.GetElement(index)?;
            if element.CachedName().is_ok_and(|name| {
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
        let items = descendants(automation, root)?;
        for index in 0..items.Length()?.min(3000) {
            let element = items.GetElement(index)?;
            if element
                .CachedName()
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

/// 仅等待测试窗口中的异步状态，失败时报告所处阶段。
fn wait_for<T>(
    reason: &str,
    mut probe: impl FnMut() -> windows::core::Result<Option<T>>,
) -> windows::core::Result<T> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(value) = probe()? {
            return Ok(value);
        }
        if Instant::now() >= deadline {
            return Err(error(reason));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// WebView2 将带 aria-pressed 的按钮和 switch 暴露为 TogglePattern，不能按普通按钮查找。
unsafe fn toggle(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
    label: &str,
) -> windows::core::Result<()> {
    unsafe {
        let control = wait_for(&format!("未找到开关 {label}"), || {
            find(automation, root, label)
        })?;
        if let Ok(pattern) =
            control.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
        {
            pattern.Toggle()
        } else {
            // 某些版本将带状态的按钮作为普通 InvokePattern 提供。
            control
                .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?
                .Invoke()
        }
    }
}

/// 当前桌面已经校验为专属非激活桌面。额外核对窗口进程后，才允许 UIA 访问第二个 WebView。
unsafe fn verify_popup(
    automation: &IUIAutomation,
    main: &IUIAutomationElement,
    pid: u32,
) -> windows::core::Result<()> {
    use windows::{
        Win32::{
            Foundation::RECT,
            UI::WindowsAndMessaging::{FindWindowW, GetWindowRect},
        },
        core::w,
    };
    unsafe {
        let trigger = find_button(automation, main, "触发隔离划词")?
            .ok_or_else(|| error("未找到合成划词入口"))?;
        toggle(automation, main, "划词后自动显示浮窗")?;
        wait_for("未保存划词开关", || {
            find(automation, main, "划词浮窗已开启")
        })?;
        trigger.Invoke()?;
        let hwnd = wait_for("划词浮窗未显示", || {
            let Ok(window) = FindWindowW(None, w!("Promptly 划词浮窗")) else {
                return Ok(None);
            };
            let mut actual_pid = 0;
            GetWindowThreadProcessId(window, Some(&mut actual_pid));
            if actual_pid != pid {
                return Err(error("划词浮窗不属于本次测试进程"));
            }
            Ok(IsWindowVisible(window).as_bool().then_some(window))
        })?;
        let popup = automation.ElementFromHandle(hwnd)?;
        wait_for("未看到浮窗操作栏", || {
            find_button(automation, &popup, "润色")
        })?;
        if find(automation, &popup, "浮窗专用的合成选区。")?.is_some()
            || find_editor(automation, &popup, "优化结果")?.is_some()
        {
            return Err(error("操作栏泄露原文或提前生成"));
        }
        let mut initial = RECT::default();
        GetWindowRect(hwnd, &mut initial)?;
        find_button(automation, &popup, "润色")?
            .ok_or_else(|| error("浮窗缺少润色按钮"))?
            .Invoke()?;
        let editor = wait_for("浮窗未收到模拟结果", || {
            find_editor(automation, &popup, "优化结果")
        })?;
        if editor.CurrentValue()? != "模拟整理后的需求"
            || find(automation, &popup, "测试待确认项")?.is_none()
        {
            return Err(error("浮窗结果或待确认项不符"));
        }
        wait_for("浮窗生成后未随内容展开", || {
            let mut expanded = RECT::default();
            GetWindowRect(hwnd, &mut expanded)?;
            Ok((expanded.bottom - expanded.top > initial.bottom - initial.top).then_some(()))
        })?;
        wait_for("未收到自动复制反馈", || {
            find(automation, &popup, "润色完成，已复制到剪贴板")
        })?;
        editor.SetValue(&BSTR::from("仅在浮窗中修改的正文"))?;
        find_button(automation, &popup, "复制")?
            .ok_or_else(|| error("浮窗缺少复制按钮"))?
            .Invoke()?;
        wait_for("未看到浮窗的手动复制反馈", || {
            find(automation, &popup, "已复制到剪贴板")
        })?;
        if editor.CurrentValue()? != "仅在浮窗中修改的正文" {
            return Err(error("复制后浮窗编辑丢失"));
        }
        find_button(automation, &popup, "关闭浮窗")?
            .ok_or_else(|| error("浮窗缺少关闭按钮"))?
            .Invoke()?;
        wait_for("关闭后浮窗仍可见", || {
            Ok((!IsWindowVisible(hwnd).as_bool()).then_some(()))
        })?;
        trigger.Invoke()?;
        wait_for("再次划词后未恢复", || {
            Ok(IsWindowVisible(hwnd).as_bool().then_some(()))
        })?;
        if find_editor(automation, &popup, "优化结果")?.is_some() {
            return Err(error("再次划词残留旧结果"));
        }
        wait_for("未找到简洁按钮", || {
            find_button(automation, &popup, "简洁")
        })?
        .Invoke()?;
        wait_for("未找到简洁结果", || {
            find_editor(automation, &popup, "优化结果")
        })?;
        toggle(automation, &popup, "固定浮窗")?;
        wait_for("未进入固定状态", || {
            find(automation, &popup, "取消固定")
        })?;
        // 关闭开关必须连同已固定的浮窗一起收起。再次开启后应能复用该窗口，且固定状态已清除。
        toggle(automation, main, "划词后自动显示浮窗")?;
        wait_for("关闭划词开关未保存", || {
            find(automation, main, "划词浮窗已关闭")
        })?;
        wait_for("关闭开关后固定窗口仍可见", || {
            Ok((!IsWindowVisible(hwnd).as_bool()).then_some(()))
        })?;
        toggle(automation, main, "划词后自动显示浮窗")?;
        wait_for("未重新开启划词浮窗", || {
            find(automation, main, "划词浮窗已开启")
        })?;
        trigger.Invoke()?;
        wait_for("再次开启后未出现操作栏", || {
            if !IsWindowVisible(hwnd).as_bool() {
                return Ok(None);
            }
            find(automation, &popup, "润色")
        })?;
        find_button(automation, &popup, "关闭浮窗")?
            .ok_or_else(|| error("浮窗未恢复关闭按钮"))?
            .Invoke()?;
        wait_for("再次关闭失败", || {
            Ok((!IsWindowVisible(hwnd).as_bool()).then_some(()))
        })?;
        println!("真实浮窗合成选区、手动生成、展开、编辑、内存复制、固定、关停与重新开启通过");
        Ok(())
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
        // UIA 子进程没有窗口消息循环，使用 MTA 并限制远程控件无响应时的等待。
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = (|| {
            let automation: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            automation.SetConnectionTimeout(3000)?;
            automation.SetTransactionTimeout(4000)?;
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
            // 新装已选推荐型号，只通过下拉配置保存，禁止注入自由文本。
            let save = wait_for("未找到设置保存按钮", || {
                find_button(&automation, &root, "保存设置")
            })?;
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
            // 普通反馈自动消失，第二次保存前等待旧提示到期。
            if find_button(&automation, &root, "关闭提示")?.is_some() {
                return Err(error("提示仍要求手动关闭"));
            }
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
            verify_popup(&automation, &root, pid)?;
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
                if find(&automation, &root, "已复制优化正文")?.is_some() {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(error("未收到内存复制反馈"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if result.CurrentValue()? != "模拟整理后的需求" {
                return Err(error("复制后结果未保留"));
            }
            println!("真实 WebView 合成生成、待确认项、撤销和内存复制通过；未调用网络");
            Ok(())
        })();
        CoUninitialize();
        result
    }
}
