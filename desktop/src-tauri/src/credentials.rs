const SERVICE: &str = "Promptly.OpenAI";
const ACCOUNT: &str = "api-key";

/// 凭据访问边界；测试可模拟系统拒绝，而无需读取或更改用户的真实 Key。
pub trait CredentialStore: Send + Sync {
    /// 保存非空 Key；系统拒绝时不得回退到普通文件。
    fn save(&self, key: &str) -> Result<(), String>;
    /// 读取仅供本地请求使用的 Key；前端只能获取是否配置的状态。
    fn read(&self) -> Result<Option<String>, String>;
    /// 删除当前应用的 Key，不影响其他服务的凭据。
    fn delete(&self) -> Result<(), String>;
}

/// 使用当前 Windows 用户的系统凭据存储。
pub struct WindowsCredentials {
    service: String,
    account: String,
}

impl Default for WindowsCredentials {
    fn default() -> Self {
        Self {
            service: SERVICE.into(),
            account: ACCOUNT.into(),
        }
    }
}

impl WindowsCredentials {
    /// 保留原 OpenAI 目标以免升级时搬运或暴露密钥。
    pub fn deepseek() -> Self {
        Self {
            service: "Promptly.DeepSeek".into(),
            account: ACCOUNT.into(),
        }
    }

    fn entry(&self) -> Result<keyring::Entry, String> {
        keyring::Entry::new(&self.service, &self.account).map_err(|_| "安全存储不可用".into())
    }
}

impl CredentialStore for WindowsCredentials {
    fn save(&self, key: &str) -> Result<(), String> {
        if key.trim().is_empty() {
            return Err("请输入 API Key".into());
        }
        self.entry()?
            .set_password(key.trim())
            .map_err(|_| "无法安全保存 API Key".into())
    }

    fn read(&self) -> Result<Option<String>, String> {
        match self.entry()?.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err("无法读取安全存储中的 API Key".into()),
        }
    }

    fn delete(&self) -> Result<(), String> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err("无法删除 API Key".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_credential_store_roundtrip_with_temporary_entry() {
        const FLAG: &str = "PROMPTLY_CREDENTIAL_TEST_SERVICE";
        if let Ok(service) = std::env::var(FLAG) {
            let entry = WindowsCredentials {
                service,
                account: "temporary".into(),
            };
            assert_eq!(entry.read().unwrap().as_deref(), Some("not-a-real-key"));
            entry.save("updated-test-value").unwrap();
            return;
        }
        // 使用进程专属的非密钥数据，清理器确保失败时也删除测试凭据。
        let service = format!("Promptly.Test.{}", std::process::id());
        let entry = WindowsCredentials {
            service: service.clone(),
            account: "temporary".into(),
        };
        struct Cleanup<'a>(&'a WindowsCredentials);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.0.delete();
            }
        }
        let _cleanup = Cleanup(&entry);
        assert!(entry.save("  ").is_err());
        entry.save("not-a-real-key").unwrap();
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
        assert_eq!(entry.read().unwrap().as_deref(), Some("updated-test-value"));
        entry.delete().unwrap();
        assert!(entry.read().unwrap().is_none());
    }
}
