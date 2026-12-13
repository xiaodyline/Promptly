//! 非激活桌面上的一次性窗口测试入口，仅用于调试构建。
use crate::credentials::CredentialStore;
use std::{
    io::Write,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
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
    if !expected.starts_with("PromptlyPrivateAppTest-")
        || !expected
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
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
    // 测试探针为每个非激活桌面新建独立配置。只接受本轮目录，禁止重用或跳转到用户配置。
    let base = root.join("webview");
    let profile = base.join(expected.as_ref());
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").map(PathBuf::from) != Some(profile.clone())
        || !std::fs::symlink_metadata(&profile)
            .is_ok_and(|meta| meta.is_dir() && !meta.is_symlink())
        || profile
            .canonicalize()
            .map_err(|_| "WebView 测试目录不可用")?
            != profile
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

const SYNTHETIC_KEY: &str = "promptly-synthetic-key";

// 只在已验证的隔离调试窗口注入；不读取剪贴板、不发网络请求或输出敏感值。
pub const IPC_PROBE_JS: &str = r#"
(async () => {
  const status = document.createElement('div');
  status.id = 'promptly-private-ipc-probe';
  status.textContent = '隔离 IPC 检查中';
  status.style.cssText = 'position:fixed;top:0;left:0;z-index:9999;background:white;color:black';
  document.body.appendChild(status);
  let publicSettings = false, deniedPlugin = false, missingCommand = false, blockedConnection = false;
  try {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    const settings = await invoke('get_settings');
    publicSettings = typeof settings.key_configured === 'boolean' && !('key' in settings);
    try { await invoke('plugin:global-shortcut|is_registered', { shortcut: 'Ctrl+Alt+Shift+F24' }); }
    catch (error) { deniedPlugin = String(error).toLowerCase().includes('not allowed'); }
    try { await invoke('read_secret'); }
    catch (error) { missingCommand = String(error).toLowerCase().includes('not found'); }
    // data: 请求不访问网络；只有观察到 CSP 事件才视为策略拒绝。
    blockedConnection = await new Promise((resolve) => {
      const timer = setTimeout(() => { document.removeEventListener('securitypolicyviolation', onViolation); resolve(false); }, 2000);
      function onViolation(event) {
        if (event.violatedDirective === 'connect-src' && event.blockedURI === 'data') {
          clearTimeout(timer); document.removeEventListener('securitypolicyviolation', onViolation); resolve(true);
        }
      }
      document.addEventListener('securitypolicyviolation', onViolation);
      fetch('data:text/plain,promptly-csp-probe').catch(() => {});
    });
  } catch (_) {}
  status.textContent = publicSettings && deniedPlugin && missingCommand && blockedConnection
    ? '隔离 IPC 边界通过'
    : `隔离 IPC 边界失败 设置:${publicSettings} 插件:${deniedPlugin} 命令:${missingCommand} 连接:${blockedConnection}`;
  const trigger = document.createElement('button');
  trigger.textContent = '触发隔离采集';
  trigger.style.cssText = 'position:fixed;top:24px;left:0;z-index:9999';
  trigger.onclick = () => {
    // 只检查本窗口中的固定合成内容；UIA 不一定将相邻文本暴露为同一标签。
    const captureStatus = document.createElement('div');
    captureStatus.textContent = '隔离采集检查中';
    captureStatus.style.cssText = 'position:fixed;top:48px;left:0;z-index:9999;background:white;color:black';
    document.body.appendChild(captureStatus);
    let attempts = 0;
    const timer = setInterval(() => {
      const input = document.querySelector('textarea[aria-label="原始需求"]');
      const title = input?.closest('.editor-card')?.querySelector('.card-title');
      if (input?.value === '隔离采集：保留用户原意。' && title?.textContent.includes('来源：剪贴板')) {
        captureStatus.textContent = '隔离采集来源检查通过';
        clearInterval(timer);
      } else if (++attempts >= 100) {
        captureStatus.textContent = '隔离采集来源检查失败';
        clearInterval(timer);
      }
    }, 100);
    void window.__TAURI_INTERNALS__.invoke('plugin:event|emit', { event: 'promptly-private-trigger', payload: null });
  };
  document.body.appendChild(trigger);
  // 开关和图钉由探针通过 UIA 操作。此入口只替代非激活桌面上无法产生的外部选区。
  const selection = document.createElement('button');
  selection.textContent = '触发隔离划词';
  selection.style.cssText = 'position:fixed;top:72px;left:0;z-index:9999';
  selection.onclick = () => {
    void window.__TAURI_INTERNALS__.invoke('plugin:event|emit', { event: 'promptly-private-selection', payload: null });
  };
  document.body.appendChild(selection);
  // 非激活桌面无法发出物理按键，仅向已受保护的录制控件派发合成 F22/F23。
  for (const key of ['F22','F23']) {
    const trigger=document.createElement('button');
    trigger.textContent='隔离录制'+key;
    trigger.style.cssText='position:fixed;right:0;bottom:'+(key==='F22'?0:30)+'px;z-index:9999';
    trigger.onclick=()=>{
      const button=document.querySelector('button[aria-label="快捷键"]');
      button?.click();
      const timer=setInterval(()=>{
        if (!button?.isConnected) {clearInterval(timer);return;}
        if (!button.textContent.includes('请按组合键')) return;
        clearInterval(timer);
        button.dispatchEvent(new KeyboardEvent('keydown',{key,code:key,bubbles:true,ctrlKey:true,altKey:true,shiftKey:true}));
      },30);
    };
    document.body.appendChild(trigger);
  }
  const focus=document.createElement('button');
  focus.textContent='隔离聚焦密钥';
  focus.style.cssText='position:fixed;right:0;bottom:60px;z-index:9999';
  focus.onclick=()=>{
    const input=document.querySelector('#key');
    input?.focus();
    let remaining=100;
    const timer=setInterval(()=>{
      if(!input?.isConnected || --remaining===0){clearInterval(timer);return;}
      if(input.readOnly || input.disabled)return;
      clearInterval(timer);
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(input,'promptly-synthetic-key');
      input.dispatchEvent(new Event('input',{bubbles:true}));
    },30);
  };
  document.body.appendChild(focus);
})();
"#;

/// 测试凭据只接受固定合成值并保存在内存；从不读取真实 Key。
#[derive(Default)]
pub struct TestCredentials(AtomicBool);
impl CredentialStore for TestCredentials {
    fn save(&self, key: &str) -> Result<(), String> {
        if key != SYNTHETIC_KEY {
            return Err("测试环境只接受固定合成 Key".into());
        }
        self.0.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn read(&self) -> Result<Option<String>, String> {
        Ok(self.0.load(Ordering::SeqCst).then(|| SYNTHETIC_KEY.into()))
    }
    fn delete(&self) -> Result<(), String> {
        self.0.store(false, Ordering::SeqCst);
        Ok(())
    }
}

/// 只返回固定合成结果，不执行网络请求；仍使用产品的请求与响应校验。
pub fn synthetic_result(
    model: &str,
    original: &str,
    mode: &str,
) -> Result<crate::model::Optimized, String> {
    crate::model::request_body(model, original, mode)?;
    crate::model::parse_response(
        &serde_json::json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"{\"optimized_text\":\"模拟整理后的需求\",\"questions\":[\"测试待确认项\"]}"}]}]}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_credentials_accept_only_the_fixed_synthetic_key() {
        let store = TestCredentials::default();
        assert!(store.save("synthetic-test-key").is_err());
        assert!(store.read().unwrap().is_none());
        store.save(SYNTHETIC_KEY).unwrap();
        assert_eq!(store.read().unwrap().as_deref(), Some(SYNTHETIC_KEY));
        assert!(store.save("another-key").is_err());
        assert_eq!(store.read().unwrap().as_deref(), Some(SYNTHETIC_KEY));
        store.delete().unwrap();
        assert!(store.read().unwrap().is_none());
    }

    #[test]
    fn synthetic_result_uses_the_same_input_and_output_validation() {
        assert!(synthetic_result("", "需求", "enhance").is_err());
        assert!(synthetic_result("test-model", "需求", "unknown").is_err());
        let result = synthetic_result("test-model", "需求", "enhance").unwrap();
        assert_eq!(result.optimized_text, "模拟整理后的需求");
        assert_eq!(result.questions, ["测试待确认项"]);
    }
}
