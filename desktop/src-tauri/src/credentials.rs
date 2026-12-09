const SERVICE: &str = "Promptly.OpenAI";
const ACCOUNT: &str = "api-key";

/// 凭据访问边界；测试可模拟系统拒绝，而无需读取或更改用户的真实 Key。
pub trait CredentialStore: Send + Sync {
    fn save(&self, key: &str) -> Result<(), String>;
    fn read(&self) -> Result<Option<String>, String>;
    fn delete(&self) -> Result<(), String>;
}

/// 使用当前 Windows 用户的系统凭据存储。
pub struct WindowsCredentials;

impl CredentialStore for WindowsCredentials {
    fn save(&self, key: &str) -> Result<(), String> {
        save(key)
    }

    fn read(&self) -> Result<Option<String>, String> {
        read()
    }

    fn delete(&self) -> Result<(), String> {
        delete()
    }
}

/// 将用户提供的 Key 保存到 Windows 凭据管理器，失败时不回退明文。
pub fn save(key: &str) -> Result<(), String> {
    if key.trim().is_empty() {
        return Err("请输入 API Key".into());
    }
    entry()?
        .set_password(key.trim())
        .map_err(|_| "无法安全保存 API Key".into())
}

/// 仅供本地请求使用，不通过前端接口返回密钥。
pub fn read() -> Result<Option<String>, String> {
    match entry()?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => Err("无法读取安全存储中的 API Key".into()),
    }
}

/// 删除本应用的凭据，不影响其他应用的密钥。
pub fn delete() -> Result<(), String> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err("无法删除 API Key".into()),
    }
}

fn entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, ACCOUNT).map_err(|_| "安全存储不可用".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_credential_store_roundtrip_with_temporary_entry() {
        const FLAG: &str = "PROMPTLY_CREDENTIAL_TEST_SERVICE";
        if let Ok(service) = std::env::var(FLAG) {
            let entry = keyring::Entry::new(&service, "temporary").unwrap();
            assert_eq!(entry.get_password().unwrap(), "not-a-real-key");
            entry.set_password("updated-test-value").unwrap();
            return;
        }
        // 使用进程专属的非密钥数据，清理器确保失败时也删除测试凭据。
        let service = format!("Promptly.Test.{}", std::process::id());
        let entry = keyring::Entry::new(&service, "temporary").unwrap();
        struct Cleanup<'a>(&'a keyring::Entry);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.0.delete_credential();
            }
        }
        let _cleanup = Cleanup(&entry);
        entry.set_password("not-a-real-key").unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "credentials::tests::windows_credential_store_roundtrip_with_temporary_entry",
                "--nocapture",
            ])
            .env(FLAG, &service)
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(entry.get_password().unwrap(), "updated-test-value");
        entry.delete_credential().unwrap();
        assert!(matches!(entry.get_password(), Err(keyring::Error::NoEntry)));
    }
}
