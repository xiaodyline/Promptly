import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import { message, type Feedback, type PublicSettings, type Settings } from './domain';

type Write = 'settings' | 'shortcut' | 'popup' | 'saveKey' | 'deleteKey';
const empty: Settings = { model: '', shortcut: '', history_enabled: false, popup_enabled: false };

/** 分开管理落盘配置和本次草稿。工作台仅使用已确认的值，未保存的 Key 不进入普通配置。 */
export function useSettings() {
  const [saved, setSaved] = useState<Settings | null>(null);
  const [edits, setEdits] = useState<Partial<Settings>>({});
  const [keyInput, setKeyInput] = useState('');
  const [keyConfigured, setKeyConfigured] = useState<boolean | null>(null);
  const [shortcutError, setShortcutError] = useState<string | null>(null);
  const [popupError, setPopupError] = useState<string | null>(null);
  const [loadError, setLoadError] = useState('');
  const [attempt, setAttempt] = useState(0);
  const [saving, setSaving] = useState<Write | null>(null);
  const [feedback, setFeedback] = useState<Feedback | null>(null);
  const writing = useRef(false);
  const credentialVersion = useRef(0);

  useEffect(() => {
    let disposed = false;
    const version = credentialVersion.current;
    // 读取期间的草稿单独保存，严格模式卸载和重试后的旧响应不再影响页面。
    void invoke<PublicSettings>('get_settings').then((data) => {
      if (disposed) return;
      setSaved(data.settings);
      if (version === credentialVersion.current) setKeyConfigured(data.key_configured);
      setShortcutError(data.shortcut_error);
      setPopupError(data.popup_error);
    }).catch((error) => { if (!disposed) setLoadError(message(error)); });
    return () => { disposed = true; };
  }, [attempt]);

  function retry() {
    setLoadError('');
    setAttempt((previous) => previous + 1);
  }

  const draft = { ...empty, ...saved, ...edits };
  const dirty = !!saved && (draft.model !== saved.model || draft.history_enabled !== saved.history_enabled);
  const shortcutDirty = !!saved && draft.shortcut !== saved.shortcut;

  function edit(patch: Partial<Settings>) {
    setEdits((previous) => ({ ...previous, ...patch }));
    setFeedback(null);
  }

  // 写操作共用一把锁。输入框保持可编辑，响应只清除本次成功提交且此后未改的字段。
  async function write(action: Write, operation: () => Promise<void>, success: string) {
    if (writing.current) return;
    writing.current = true;
    setSaving(action);
    setFeedback(null);
    try {
      await operation();
      setFeedback({ text: success, tone: 'success' });
    } catch (error) {
      setFeedback({ text: message(error), tone: 'error' });
    } finally {
      writing.current = false;
      setSaving(null);
    }
  }

  function saveSettings() {
    if (!saved) return;
    return write('settings', async () => {
      const value = await invoke<Settings>('save_settings', {
        model: draft.model, historyEnabled: draft.history_enabled,
      });
      setSaved((current) => current && { ...current, model: value.model, history_enabled: value.history_enabled });
      setEdits((latest) => {
        const remaining = { ...latest };
        if (latest.model === draft.model) delete remaining.model;
        if (latest.history_enabled === draft.history_enabled) delete remaining.history_enabled;
        return remaining;
      });
    }, '设置已保存。');
  }

  /** 开关单独立即保存，成功后才更新显示。失败时仍可重试，保留其他设置的草稿。 */
  function setPopupEnabled(enabled: boolean) {
    if (!saved) return;
    return write('popup', async () => {
      const value = await invoke<boolean>('set_popup_enabled', { enabled });
      setSaved((current) => current && { ...current, popup_enabled: value });
      setPopupError(null);
    }, enabled ? '划词浮窗已开启。' : '划词浮窗已关闭。');
  }

  function saveShortcut() {
    if (!saved || !draft.shortcut.trim()) return;
    return write('shortcut', async () => {
      const value = await invoke<Settings>('save_shortcut', { shortcut: draft.shortcut });
      setSaved((current) => current && { ...current, shortcut: value.shortcut });
      setEdits((latest) => {
        if (latest.shortcut !== draft.shortcut) return latest;
        const remaining = { ...latest };
        delete remaining.shortcut;
        return remaining;
      });
      setShortcutError(null);
    }, '快捷键已更新。');
  }

  function saveKey() {
    if (!keyInput.trim()) return;
    return write('saveKey', async () => {
      // 提交立即清掉表单中的值，失败也不回填。后续输入属于下一次操作。
      setKeyInput('');
      try {
        await invoke('save_key', { key: keyInput });
      } catch (error) {
        // 即使 IPC 意外回显参数也不将本次密钥展示到提示中。
        if (message(error).includes(keyInput.trim())) throw '无法安全保存 API Key';
        throw error;
      }
      credentialVersion.current++;
      setKeyConfigured(true);
    }, 'API Key 已安全保存。');
  }

  function deleteKey() {
    if (!keyConfigured) return;
    return write('deleteKey', async () => {
      setKeyInput('');
      await invoke('delete_key');
      credentialVersion.current++;
      setKeyConfigured(false);
    }, 'API Key 已删除。');
  }

  const connection = loadError ? '读取失败' : !saved ? '正在读取配置' :
    !keyConfigured ? '配置 API Key' : !saved.model.trim() ? '配置模型' : '已配置';
  const ready = !!(saved?.model.trim() && keyConfigured);

  return {
    saved, draft, edit, dirty, shortcutDirty, saving, feedback, shortcutError, popupError, loadError,
    retry, connection, ready, keyConfigured, keyInput, setKeyInput,
    saveSettings, saveShortcut, setPopupEnabled, saveKey, deleteKey, dismissNotice: () => setFeedback(null),
  };
}

export type SettingsState = ReturnType<typeof useSettings>;
