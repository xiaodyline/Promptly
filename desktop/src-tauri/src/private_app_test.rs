//! 非激活桌面上的一次性窗口测试入口，仅用于调试构建。
use crate::credentials::CredentialStore;
use std::{io::Write, path::PathBuf};
use windows::Win32::{
    Foundation::HANDLE,
    System::{
        StationsAndDesktops::{
            CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetProcessWindowStation,
            GetThreadDesktop, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
        },
        Threading::GetCurrentThreadId,
    },
};

fn name(handle: HANDLE) -> Result<String, String> {
    let mut text = [0u16; 512];
    unsafe {
        GetUserObjectInformationW(
            handle,
            UOI_NAME,
            Some(text.as_mut_ptr().cast()),
            std::mem::size_of_val(&text) as u32,
            None,
        )
        .map_err(|_| "无法核对测试桌面")?;
    }
    let end = text
        .iter()
        .position(|value| *value == 0)
        .ok_or("桌面名称无效")?;
    String::from_utf16(&text[..end]).map_err(|_| "桌面名称无效".into())
}

/// 校验当前线程位于非激活测试桌面并使用测试专属应用和 WebView 目录。
pub fn root() -> Result<Option<PathBuf>, String> {
    let Some(expected) = std::env::var_os("PROMPTLY_PRIVATE_APP_DESKTOP") else {
        return Ok(None);
    };
    let expected = expected.to_string_lossy();
    if !expected.starts_with("PromptlyPrivateAppTest-") {
        return Err("测试桌面名称无效".into());
    }
    // 工作进程只能在独立窗口站使用；本测试使用 WinSta0，必须显式强制拒绝访问剪贴板。
    if std::env::var_os("PROMPTLY_TEST_EXPECTED_STATION").as_deref()
        != Some(std::ffi::OsStr::new("deny-interactive-station"))
    {
        return Err("未启用测试剪贴板保护".into());
    }
    unsafe {
        if name(HANDLE(
            GetProcessWindowStation().map_err(|_| "窗口站不可用")?.0,
        ))? != "WinSta0"
            || name(HANDLE(
                GetThreadDesktop(GetCurrentThreadId())
                    .map_err(|_| "桌面不可用")?
                    .0,
            ))? != expected
        {
            return Err("测试窗口站或桌面不匹配".into());
        }
        // 测试目录和空凭据只有在确认当前测试桌面未接收用户输入时启用。
        let input = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
            .map_err(|_| "无法确认输入桌面")?;
        let input_name = name(HANDLE(input.0));
        CloseDesktop(input).map_err(|_| "无法关闭输入桌面句柄")?;
        if input_name?.eq_ignore_ascii_case(&expected) {
            return Err("测试桌面意外成为输入桌面".into());
        }
    }
    let root = PathBuf::from(std::env::var_os("PROMPTLY_PRIVATE_APP_ROOT").ok_or("缺少测试目录")?)
        .canonicalize()
        .map_err(|_| "测试目录不可用")?;
    let temp = std::env::temp_dir()
        .canonicalize()
        .map_err(|_| "临时目录不可用")?;
    if root.parent() != Some(temp.as_path())
        || !root
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("PromptlyAppSmoke-"))
    {
        return Err("测试目录位置无效".into());
    }
    let marker = root.join("promptly-private-test.marker");
    let marker_meta = std::fs::symlink_metadata(&marker).map_err(|_| "缺少测试目录标记")?;
    if !marker_meta.is_file()
        || marker_meta.file_type().is_symlink()
        || marker_meta.len() > 128
        || std::fs::read_to_string(marker)
            .map_err(|_| "无法读取测试目录标记")?
            .trim()
            != "Promptly synthetic private desktop test v1"
    {
        return Err("测试目录标记无效".into());
    }
    for relative in ["app", "webview"] {
        let child = root.join(relative);
        let metadata = std::fs::symlink_metadata(&child).map_err(|_| "测试子目录不可用")?;
        if metadata.file_type().is_symlink()
            || child
                .canonicalize()
                .map_err(|_| "测试子目录不可用")?
                .parent()
                != Some(root.as_path())
        {
            return Err("测试子目录位置无效".into());
        }
    }
    let database = root.join("app").join("promptly.sqlite3");
    match std::fs::symlink_metadata(database) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err("测试数据库不能是链接".into());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("测试数据库不可用".into()),
    }
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").map(PathBuf::from)
        != Some(root.join("webview"))
    {
        return Err("WebView 测试目录不匹配".into());
    }
    Ok(Some(root))
}

/// 向测试目录追加不包含用户数据的状态，用于判断后台进程是否已注册快捷键。
pub fn checkpoint(root: &Option<PathBuf>, text: &str) {
    if let Some(root) = root
        && let Some(desktop) = std::env::var_os("PROMPTLY_PRIVATE_APP_DESKTOP")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join(format!("{}.stages", desktop.to_string_lossy())))
    {
        let _ = writeln!(file, "{text}");
    }
}

/// 测试程序绝不读取真实 Key 或发出模型请求。
pub struct NoCredentials;
impl CredentialStore for NoCredentials {
    fn save(&self, _: &str) -> Result<(), String> {
        Err("测试环境不支持保存 Key".into())
    }
    fn read(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn delete(&self) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_credentials_never_store_or_return_a_key() {
        let store = NoCredentials;
        assert!(store.save("synthetic-test-key").is_err());
        assert!(store.read().unwrap().is_none());
        store.delete().unwrap();
        assert!(store.read().unwrap().is_none());
    }
}
