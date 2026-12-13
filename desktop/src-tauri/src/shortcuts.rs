//! 管理快捷键的校验、系统注册与持久化回滚。
use super::AppState;
use crate::store::Settings;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut};

/// 快捷键可能直接发送剪贴板内容，不允许普通输入或常用编辑动作触发。
fn validated_shortcut(input: &str) -> Result<Shortcut, String> {
    let example = "请输入有效组合键，例如 Ctrl+Alt+Shift+P";
    let shortcut = input.trim().parse::<Shortcut>().map_err(|_| example)?;
    if !shortcut
        .mods
        .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER)
    {
        return Err("快捷键需包含 Ctrl、Alt 或 Super，例如 Ctrl+Alt+Shift+P".into());
    }
    // 解析后匹配，防止 Control+KeyC 等等价写法绕开编辑键保留规则。
    if shortcut.mods == Modifiers::CONTROL
        && matches!(
            shortcut.key,
            Code::KeyA
                | Code::KeyC
                | Code::KeyV
                | Code::KeyX
                | Code::KeyY
                | Code::KeyZ
                | Code::Enter
                | Code::NumpadEnter
        )
    {
        return Err("该组合已保留给编辑操作，请改用 Ctrl+Alt+Shift+P 等快捷键".into());
    }
    Ok(shortcut)
}

/// 仅接受当前已保存且有效的快捷键，阻止回滚失败遗留的注册触发采集。
pub(super) fn shortcut_is_active(configured: &str, received: &Shortcut) -> bool {
    validated_shortcut(configured).as_ref() == Ok(received)
}

/// 启动冲突或旧键不再符合规则时保留配置，用户可从设置手动修复。
pub(super) fn register_configured(
    registry: &impl ShortcutRegistry,
    input: &str,
) -> Result<(), String> {
    validated_shortcut(input)?;
    registry
        .register(input.trim())
        .map_err(|_| "快捷键注册失败，请在设置中修改".into())
}

// 包装系统注册操作，便于在不注册用户全局快捷键的情况下测试回滚。
pub(super) trait ShortcutRegistry {
    fn is_registered(&self, shortcut: &str) -> bool;
    fn register(&self, shortcut: &str) -> Result<(), ()>;
    fn unregister(&self, shortcut: &str) -> Result<(), ()>;
}

impl ShortcutRegistry for tauri::AppHandle {
    fn is_registered(&self, shortcut: &str) -> bool {
        self.global_shortcut().is_registered(shortcut)
    }
    fn register(&self, shortcut: &str) -> Result<(), ()> {
        self.global_shortcut().register(shortcut).map_err(|_| ())
    }
    fn unregister(&self, shortcut: &str) -> Result<(), ()> {
        self.global_shortcut().unregister(shortcut).map_err(|_| ())
    }
}

/// 先注册新键再注销旧键，持久化失败时尽力恢复原注册。
pub(super) fn update_shortcut(
    registry: &impl ShortcutRegistry,
    state: &AppState,
    shortcut: &str,
) -> Result<Settings, String> {
    let _guard = state
        .shortcut_update
        .lock()
        .map_err(|_| "快捷键设置暂时不可用")?;
    let mut settings = state.store.settings()?;
    let next = shortcut.trim();
    validated_shortcut(next)?;
    // 不同书写顺序可能对应同一个系统组合键，不能重复注册后再注销原键。
    let same_shortcut = next == settings.shortcut
        || matches!(
            (next.parse::<Shortcut>(), settings.shortcut.parse::<Shortcut>()),
            (Ok(left), Ok(right)) if left == right
        );
    if same_shortcut {
        if !registry.is_registered(&settings.shortcut) {
            registry
                .register(next)
                .map_err(|_| "快捷键无效或已被其他应用占用")?;
        }
        if next != settings.shortcut {
            state.store.save_shortcut(next)?;
            settings.shortcut = next.into();
        }
        if let Ok(mut status) = state.shortcut_error.lock() {
            *status = None;
        }
        return Ok(settings);
    }
    registry
        .register(next)
        .map_err(|_| "快捷键无效或已被其他应用占用")?;
    let had_old = registry.is_registered(settings.shortcut.as_str());
    if had_old && registry.unregister(settings.shortcut.as_str()).is_err() {
        if registry.unregister(next).is_err() {
            if let Ok(mut status) = state.shortcut_error.lock() {
                *status = Some("快捷键释放失败，请退出并重启应用".into());
            }
            return Err("原快捷键仍可用，但新快捷键释放失败，请退出并重启应用".into());
        }
        return Err("无法替换原快捷键，已保留原设置".into());
    }
    let old = settings.shortcut.clone();
    settings.shortcut = next.to_string();
    if let Err(error) = state.store.save_shortcut(&settings.shortcut) {
        let new_released = registry.unregister(next).is_ok();
        let old_restored = !had_old || registry.register(old.as_str()).is_ok();
        if !old_restored && !new_released {
            if let Ok(mut status) = state.shortcut_error.lock() {
                *status = Some("快捷键恢复和释放失败，请退出并重启应用".into());
            }
            return Err("设置保存失败，原快捷键恢复及新快捷键释放均失败，请退出并重启应用".into());
        }
        if !old_restored {
            if let Ok(mut status) = state.shortcut_error.lock() {
                *status = Some("快捷键恢复失败，请重新设置".into());
            }
            return Err("设置保存失败，原快捷键恢复失败，请重新设置".into());
        }
        if !new_released {
            if let Ok(mut status) = state.shortcut_error.lock() {
                *status = Some("快捷键释放失败，请退出并重启应用".into());
            }
            return Err("设置保存失败，新快捷键释放失败，请退出并重启应用".into());
        }
        return Err(error);
    }
    if let Ok(mut status) = state.shortcut_error.lock() {
        *status = None;
    }
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RequestCoordinator, credentials, store::Store};
    use std::sync::{Arc, Mutex};
    #[derive(Default)]
    struct FakeShortcuts {
        registered: Mutex<std::collections::HashSet<Shortcut>>,
        fail_register: Mutex<Option<String>>,
        fail_unregister: Mutex<Option<String>>,
    }

    impl ShortcutRegistry for FakeShortcuts {
        fn is_registered(&self, shortcut: &str) -> bool {
            shortcut
                .parse::<Shortcut>()
                .ok()
                .is_some_and(|key| self.registered.lock().unwrap().contains(&key))
        }
        fn register(&self, shortcut: &str) -> Result<(), ()> {
            if self.fail_register.lock().unwrap().as_deref() == Some(shortcut) {
                return Err(());
            }
            let key = shortcut.parse::<Shortcut>().map_err(|_| ())?;
            self.registered
                .lock()
                .unwrap()
                .insert(key)
                .then_some(())
                .ok_or(())
        }
        fn unregister(&self, shortcut: &str) -> Result<(), ()> {
            if self.fail_unregister.lock().unwrap().as_deref() == Some(shortcut) {
                return Err(());
            }
            let key = shortcut.parse::<Shortcut>().map_err(|_| ())?;
            self.registered
                .lock()
                .unwrap()
                .remove(&key)
                .then_some(())
                .ok_or(())
        }
    }

    #[test]
    fn equivalent_shortcut_spellings_do_not_register_a_duplicate() {
        let state = AppState {
            store: Store::open(std::path::Path::new(":memory:")).unwrap(),
            credentials: Arc::new(credentials::WindowsCredentials::default()),
            deepseek: Arc::new(credentials::WindowsCredentials::deepseek()),
            requests: RequestCoordinator::default(),
            shortcut_error: Mutex::new(Some("旧状态".into())),
            shortcut_update: Mutex::new(()),
        };
        let registry = FakeShortcuts::default();
        let old = state.store.settings().unwrap().shortcut;
        let equivalent = "Alt+Ctrl+Shift+P";
        assert_eq!(
            old.parse::<Shortcut>().unwrap(),
            equivalent.parse::<Shortcut>().unwrap()
        );
        registry.register(&old).unwrap();
        // 若误走注册逻辑，此次更新必须失败。
        *registry.fail_register.lock().unwrap() = Some(equivalent.into());
        assert_eq!(
            update_shortcut(&registry, &state, equivalent)
                .unwrap()
                .shortcut,
            equivalent
        );
        assert_eq!(state.store.settings().unwrap().shortcut, equivalent);
        assert!(registry.is_registered(&old));
        assert!(state.shortcut_error.lock().unwrap().is_none());

        // 启动时注册失败后，同一组合换一种写法仍应尝试恢复注册。
        registry.unregister(equivalent).unwrap();
        *registry.fail_register.lock().unwrap() = None;
        assert_eq!(
            update_shortcut(&registry, &state, &old).unwrap().shortcut,
            old
        );
        assert!(registry.is_registered(equivalent));

        // 保存失败时仍保留原配置及原有注册，不注销或重复注册组合键。
        state.store.0.lock().unwrap().execute_batch("CREATE TRIGGER reject_shortcut BEFORE UPDATE ON settings WHEN NEW.name = 'shortcut' BEGIN SELECT RAISE(FAIL, 'test'); END;").unwrap();
        assert!(update_shortcut(&registry, &state, equivalent).is_err());
        assert_eq!(state.store.settings().unwrap().shortcut, old);
        assert!(registry.is_registered(&old));
    }

    #[test]
    fn shortcut_changes_preserve_configuration_on_failures() {
        let state = AppState {
            store: Store::open(std::path::Path::new(":memory:")).unwrap(),
            credentials: Arc::new(credentials::WindowsCredentials::default()),
            deepseek: Arc::new(credentials::WindowsCredentials::deepseek()),
            requests: RequestCoordinator::default(),
            shortcut_error: Mutex::new(None),
            shortcut_update: Mutex::new(()),
        };
        let registry = FakeShortcuts::default();
        let old = state.store.settings().unwrap().shortcut;
        registry.register(&old).unwrap();
        let next = "Ctrl+Alt+Shift+Q";
        *registry.fail_register.lock().unwrap() = Some(next.into());
        assert!(update_shortcut(&registry, &state, next).is_err());
        assert!(registry.is_registered(&old));
        assert_eq!(state.store.settings().unwrap().shortcut, old);
        *registry.fail_register.lock().unwrap() = None;
        *registry.fail_unregister.lock().unwrap() = Some(old.clone());
        assert!(update_shortcut(&registry, &state, next).is_err());
        assert!(registry.is_registered(&old));
        assert!(!registry.is_registered(next));
        assert_eq!(state.store.settings().unwrap().shortcut, old);
        *registry.fail_unregister.lock().unwrap() = None;
        update_shortcut(&registry, &state, next).unwrap();
        assert!(!registry.is_registered(&old));
        assert!(registry.is_registered(next));
        assert_eq!(state.store.settings().unwrap().shortcut, next);
        // 注入数据库写失败，验证新快捷键撤销、旧快捷键恢复。
        state.store.0.lock().unwrap().execute_batch("CREATE TRIGGER reject_shortcut BEFORE UPDATE ON settings WHEN NEW.name = 'shortcut' BEGIN SELECT RAISE(FAIL, 'test'); END;").unwrap();
        assert!(update_shortcut(&registry, &state, &old).is_err());
        assert!(!registry.is_registered(&old));
        assert!(registry.is_registered(next));
        assert_eq!(state.store.settings().unwrap().shortcut, next);
        // 回滚时若新键也无法注销，必须提示；事件筛选仍只允许旧配置。
        *registry.fail_unregister.lock().unwrap() = Some(old.clone());
        let error = update_shortcut(&registry, &state, &old).unwrap_err();
        assert!(error.contains("释放失败"));
        assert!(registry.is_registered(&old));
        assert!(registry.is_registered(next));
        assert_eq!(state.store.settings().unwrap().shortcut, next);
        let received = old.parse::<Shortcut>().unwrap();
        assert!(!shortcut_is_active(next, &received));
        assert!(shortcut_is_active(&old, &received));
    }

    #[test]
    fn startup_and_changes_reject_typing_keys_without_displacing_the_old_registration() {
        let state = AppState {
            store: Store::open(std::path::Path::new(":memory:")).unwrap(),
            credentials: Arc::new(credentials::WindowsCredentials::default()),
            deepseek: Arc::new(credentials::WindowsCredentials::deepseek()),
            requests: RequestCoordinator::default(),
            shortcut_error: Mutex::new(None),
            shortcut_update: Mutex::new(()),
        };
        let registry = FakeShortcuts::default();
        let old = state.store.settings().unwrap().shortcut;
        register_configured(&registry, &old).unwrap();
        for key in [
            "",
            "A",
            "Shift+P",
            "Ctrl+Enter",
            "Ctrl+NumpadEnter",
            "Control+KeyC",
            "Ctrl+V",
            "Ctrl+X",
            "Ctrl+Y",
            "Ctrl+Z",
            "Ctrl+A",
            "Ctrl++P",
        ] {
            assert!(
                register_configured(&registry, key)
                    .unwrap_err()
                    .contains("Ctrl+Alt+Shift+P")
            );
            assert!(update_shortcut(&registry, &state, key).is_err(), "{key}");
            if let Ok(parsed) = key.parse() {
                assert!(!shortcut_is_active(key, &parsed));
            }
            assert_eq!(registry.registered.lock().unwrap().len(), 1);
            assert_eq!(state.store.settings().unwrap().shortcut, old);
        }
        assert!(
            register_configured(&registry, &old)
                .unwrap_err()
                .contains("注册失败")
        );
        assert!(registry.is_registered(&old));
        for allowed in ["Alt+F12", "Ctrl+Alt+Shift+P", "Super+Q", "Control+Shift+K"] {
            assert!(validated_shortcut(allowed).is_ok(), "{allowed}");
        }
        // 旧配置未能注册时不能静默改成默认键。用户主动保存后恢复使用。
        registry.unregister(&old).unwrap();
        state.store.save_shortcut("A").unwrap();
        assert!(register_configured(&registry, "A").is_err());
        assert!(registry.registered.lock().unwrap().is_empty());
        update_shortcut(&registry, &state, &old).unwrap();
        assert!(registry.is_registered(&old));
        assert_eq!(state.store.settings().unwrap().shortcut, old);
    }
}
