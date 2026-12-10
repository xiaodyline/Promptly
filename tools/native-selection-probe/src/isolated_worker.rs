//! 在已验证的隔离桌面运行 Promptly 真实剪贴板子进程。

use std::{
    io::Write,
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::Path,
};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0,
};
use windows::Win32::System::JobObjects::AssignProcessToJobObject;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    GetExitCodeProcess, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

struct Child {
    process: HANDLE,
    thread: HANDLE,
}
impl Drop for Child {
    fn drop(&mut self) {
        unsafe {
            let _ = TerminateProcess(self.process, 1);
            let _ = WaitForSingleObject(self.process, 2000);
            let _ = CloseHandle(self.thread);
            let _ = CloseHandle(self.process);
        }
    }
}

/// 读取已复制的固定合成文本；子进程在实际访问剪贴板前自行校验窗口站。
pub fn read(
    station: &str,
    job: HANDLE,
    input_path: &Path,
    output_path: &Path,
    expected: &str,
) -> Result<serde_json::Value, String> {
    let response = call(
        station,
        job,
        input_path,
        output_path,
        &serde_json::json!({"action":"read","track_marker":true}),
        false,
    )?;
    if response["status"] != "ok" || response["text"] != expected {
        return Err("子进程读取结果不匹配或未通过隔离检查".into());
    }
    Ok(response["marker"].clone())
}

/// 在独立窗口站运行产品采集流程，核对预复制文本、来源和同一快照基准。
pub fn capture(
    station: &str,
    job: HANDLE,
    input_path: &Path,
    output_path: &Path,
    expected: &str,
) -> Result<serde_json::Value, String> {
    let response = call(
        station,
        job,
        input_path,
        output_path,
        &serde_json::json!({}),
        true,
    )?;
    if response["status"] != "ok"
        || response["captured"]["text"] != expected
        || response["captured"]["source"] != "剪贴板"
    {
        return Err("产品采集结果或来源不匹配".into());
    }
    Ok(response["captured"]["clipboard_marker"].clone())
}

/// 用读取时得到的基准请求自动复制固定的模拟结果。
pub fn write(
    station: &str,
    job: HANDLE,
    input_path: &Path,
    output_path: &Path,
    marker: serde_json::Value,
    text: &str,
) -> Result<(), String> {
    if marker.is_null() {
        return Err("本次读取没有可用的自动复制基准".into());
    }
    let response = call(
        station,
        job,
        input_path,
        output_path,
        &serde_json::json!({"action":"write","marker":marker,"text":text}),
        false,
    )?;
    if response["status"] != "copied" {
        return Err("隔离剪贴板未通过自动复制检查".into());
    }
    Ok(())
}

// 标准输入和输出仅包含固定测试材料；子进程运行前必须通过窗口站检查。
fn call(
    station: &str,
    job: HANDLE,
    input_path: &Path,
    output_path: &Path,
    request: &serde_json::Value,
    full_capture: bool,
) -> Result<serde_json::Value, String> {
    let executable =
        std::env::var_os("PROMPTLY_ISOLATED_APP_PATH").ok_or("缺少 Promptly 测试程序")?;
    std::fs::write(
        input_path,
        serde_json::to_vec(request).map_err(|_| "测试请求无效")?,
    )
    .map_err(|_| "无法建立测试输入")?;
    let input = std::fs::File::open(input_path).map_err(|_| "无法打开测试输入")?;
    let mut output = std::fs::File::create(output_path).map_err(|_| "无法建立测试输出")?;
    output.flush().map_err(|_| "无法准备测试输出")?;
    let input_handle = HANDLE(input.as_raw_handle());
    let output_handle = HANDLE(output.as_raw_handle());
    let application: Vec<u16> = executable.encode_wide().chain(Some(0)).collect();
    let action = if full_capture {
        "--promptly-isolated-capture-test"
    } else {
        "--promptly-clipboard-worker"
    };
    let mut command: Vec<u16> = format!("\"{}\" {action}", executable.to_string_lossy())
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut desktop: Vec<u16> = format!("{station}\\PromptlyNotepadTest")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut environment: Vec<_> = std::env::vars_os()
        .filter(|(key, _)| {
            let name = key.to_string_lossy().to_ascii_uppercase();
            name != "PROMPTLY_TEST_EXPECTED_STATION"
                && name != "OPENAI_API_KEY"
                && !name.starts_with("WEBVIEW2_")
                && !name.starts_with("PROMPTLY_PRIVATE_")
        })
        .collect();
    environment.push(("PROMPTLY_TEST_EXPECTED_STATION".into(), station.into()));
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
        SetHandleInformation(input_handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)
            .map_err(|_| "无法准备测试输入句柄")?;
        SetHandleInformation(output_handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)
            .map_err(|_| "无法准备测试输出句柄")?;
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut_ptr()),
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: input_handle,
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
            Some(environment_block.as_ptr().cast()),
            PCWSTR::null(),
            &startup,
            &mut process,
        )
        .map_err(|_| "无法在隔离桌面启动 Promptly 子进程")?;
        let child = Child {
            process: process.hProcess,
            thread: process.hThread,
        };
        AssignProcessToJobObject(job, child.process).map_err(|_| "无法约束 Promptly 子进程")?;
        if ResumeThread(child.thread) == u32::MAX {
            return Err("无法运行 Promptly 子进程".into());
        }
        drop(input);
        drop(output);
        if WaitForSingleObject(child.process, 5000) != WAIT_OBJECT_0 {
            return Err("Promptly 子进程超时".into());
        }
        let mut status = 1;
        GetExitCodeProcess(child.process, &mut status).map_err(|_| "无法读取子进程状态")?;
        if status != 0 {
            return Err("Promptly 子进程异常退出".into());
        }
    }
    let bytes = std::fs::read(output_path).map_err(|_| "无法读取测试响应")?;
    serde_json::from_slice(&bytes).map_err(|_| "子进程响应无效".into())
}
