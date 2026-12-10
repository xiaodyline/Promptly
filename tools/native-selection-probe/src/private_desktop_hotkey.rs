//! 在交互式窗口站的新建桌面短暂测试快捷键注册，不切换桌面或访问剪贴板。

use std::{
    ffi::OsStr,
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND},
        System::{
            StationsAndDesktops::{
                CloseDesktop, CloseWindowStation, CreateDesktopW, DESKTOP_CONTROL_FLAGS,
                DESKTOP_READOBJECTS, GetProcessWindowStation, GetThreadDesktop,
                GetUserObjectInformationW, OpenInputDesktop, OpenWindowStationW,
                SetProcessWindowStation, SetThreadDesktop, UOI_NAME,
            },
            Threading::GetCurrentThreadId,
        },
        UI::{
            Input::KeyboardAndMouse::{
                MOD_ALT, MOD_CONTROL, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_F24,
            },
            WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP},
        },
    },
    core::{PCWSTR, w},
};

/// 仅允许专用测试脚本启动；不接收用户文本或键盘输入。
pub fn run() -> Result<(), String> {
    if std::env::var_os("PROMPTLY_PRIVATE_DESKTOP_HOTKEY").as_deref() != Some(OsStr::new("1")) {
        return Err("请使用专用测试脚本启动".into());
    }
    unsafe { run_test() }.map_err(|error| error.to_string())
}

unsafe fn object_name(handle: HANDLE) -> windows::core::Result<String> {
    let mut buffer = [0u16; 512];
    unsafe {
        GetUserObjectInformationW(
            handle,
            UOI_NAME,
            Some(buffer.as_mut_ptr().cast()),
            std::mem::size_of_val(&buffer) as u32,
            None,
        )?;
    }
    let end = buffer
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(buffer.len());
    Ok(String::from_utf16_lossy(&buffer[..end]))
}

// 作用域结束时解除测试进程自己的注册，不影响其他应用的快捷键。
struct Registration(HWND, i32);
impl Drop for Registration {
    fn drop(&mut self) {
        unsafe {
            let _ = UnregisterHotKey(Some(self.0), self.1);
        }
    }
}

// 确保错误分支也销毁本测试创建的窗口，才能恢复原线程桌面。
struct TestWindow(HWND);
impl Drop for TestWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

/// 在新建且未激活的 WinSta0 桌面内执行测试，并在结束时恢复调用线程的桌面。
/// 回调只可操作测试创建的对象，不得切换桌面或访问共享剪贴板。
pub(crate) unsafe fn with_private_desktop<F>(work: F) -> windows::core::Result<()>
where
    F: FnOnce(
        windows::Win32::System::StationsAndDesktops::HDESK,
        &str,
    ) -> windows::core::Result<()>,
{
    unsafe {
        let old_station = GetProcessWindowStation()?;
        let old_desktop = GetThreadDesktop(GetCurrentThreadId())?;
        // 请求桌面测试所需的窗口站权限，但不请求访问剪贴板或切换桌面权限。
        let station = OpenWindowStationW(w!("WinSta0"), false, 0x003b)?;
        SetProcessWindowStation(station)?;
        if object_name(HANDLE(GetProcessWindowStation()?.0))? != "WinSta0" {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                "无法确认交互式窗口站",
            ));
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let desktop_name = format!("PromptlyPrivateAppTest-{}-{nonce}", std::process::id());
        let wide: Vec<u16> = desktop_name.encode_utf16().chain(Some(0)).collect();
        // 不请求 DESKTOP_SWITCHDESKTOP 权限；不会切换用户的桌面或改变前台窗口。
        let desktop = CreateDesktopW(
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS(0),
            0x00cf,
            None,
        )?;
        SetThreadDesktop(desktop)?;
        if object_name(HANDLE(GetThreadDesktop(GetCurrentThreadId())?.0))? != desktop_name {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                "无法确认测试桌面",
            ));
        }
        // 只读取输入桌面的名称；不能确认其不同于测试桌面时拒绝继续。
        let input = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)?;
        let input_name = object_name(HANDLE(input.0));
        CloseDesktop(input)?;
        if input_name?.eq_ignore_ascii_case(&desktop_name) {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                "测试桌面意外成为输入桌面",
            ));
        }
        println!("已连接交互式窗口站中的新建、非激活桌面");
        let result = work(desktop, &desktop_name);
        SetThreadDesktop(old_desktop)?;
        CloseDesktop(desktop)?;
        SetProcessWindowStation(old_station)?;
        CloseWindowStation(station)?;
        result
    }
}

unsafe fn run_test() -> windows::core::Result<()> {
    unsafe {
        with_private_desktop(|_, _| {
            // 与桌面框架一致，使用本线程拥有的不可见测试窗口接收快捷键消息。
            let window = TestWindow(CreateWindowExW(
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
            println!("已在测试桌面创建不可见窗口");
            let modifiers = MOD_CONTROL | MOD_ALT | MOD_SHIFT;
            // F24 通常不在普通键盘上；若已被占用立即失败，不接管或移除其他注册。
            RegisterHotKey(Some(window.0), 0x4a10, modifiers, u32::from(VK_F24.0))?;
            let original = Registration(window.0, 0x4a10);
            println!("测试快捷键注册成功");
            match RegisterHotKey(Some(window.0), 0x4a11, modifiers, u32::from(VK_F24.0)) {
                Err(_) => println!("同桌面重复注册被拒绝"),
                Ok(()) => {
                    let _duplicate = Registration(window.0, 0x4a11);
                    return Err(windows::core::Error::new(
                        windows::core::HRESULT(0x80004005u32 as i32),
                        "重复快捷键未被拒绝",
                    ));
                }
            }
            drop(original);
            RegisterHotKey(Some(window.0), 0x4a12, modifiers, u32::from(VK_F24.0))?;
            drop(Registration(window.0, 0x4a12));
            println!("释放后重新注册和释放成功");
            drop(window);
            Ok(())
        })
    }
}
