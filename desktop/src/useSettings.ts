import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import { message, type Feedback, type PublicSettings, type Settings, type Provider, type Effort } from './domain';

type Write = 'settings' | 'shortcut' | 'popup' | 'saveKey' | 'deleteKey' | 'autoCopy';
const empty: Settings = { provider: 'OpenAI', opacity: 100, profiles: {
  OpenAI: { model: '', effort: 'medium' }, DeepSeek: { model: '', effort: 'medium' },
}, model: '', shortcut: '', history_enabled: false, popup_enabled: false, popup_auto_copy: true };

/** 分开管理落盘配置和本次草稿。工作台仅使用已确认的值，未保存的 Key 不进入普通配置。 */
export function useSettings() {
  const [saved, setSaved] = useState<Settings | null>(null);
  const [edits, setEdits] = useState<Partial<Settings> & { effort?: Effort }>({});
  const [keyInput, setKeyInput] = useState('');
  const [keys, setKeys] = useState<Partial<Record<Provider, boolean>>>({});
  const [catalog, setCatalog] = useState<PublicSettings['catalog']>({ OpenAI: [], DeepSeek: [] });
  const [opacity, setOpacity] = useState<number>();
  const opacityQueue = useRef(Promise.resolve());
  const opacityVersion = useRef(0);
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
      setCatalog(data.catalog);
      if (version === credentialVersion.current) setKeys(data.keys);
      setShortcutError(data.shortcut_error);
      setPopupError(data.popup_error);
    }).catch((error) => { if (!disposed) setLoadError(message(error)); });
    return () => { disposed = true; };
  }, [attempt]);

  function retry() {
    setLoadError('');
    setAttempt((previous) => previous + 1);
  }

  const provider = edits.provider ?? saved?.provider ?? 'OpenAI';
  const profile = saved?.profiles[provider] ?? empty.profiles[provider];
  const draft = { ...empty, ...saved, ...profile, ...edits };
  const keyConfigured = keys[provider] ?? null;
  const models = catalog[provider];
  const valid = models.includes(draft.model);
  function chooseProvider(next: Provider) {
    setKeyInput('');
    setEdits(({ shortcut }) => ({
      ...(shortcut !== undefined && { shortcut }), provider: next,
    }));
  }

  // 预览只修改背景，提交按顺序落盘。旧回复不能回滚用户后续的拖动。
  function adjustOpacity(value: number, commit: boolean) {
    setOpacity(value);
    const version = ++opacityVersion.current;

    opacityQueue.current = opacityQueue.current.then(async () => {
      // 丢弃积压的预览，不丢已确认的保存。避免旧预览在新值之后到达。
      if (!commit && version !== opacityVersion.current) return;
      try {
        await invoke('popup_opacity', { value, commit });
        if (commit) setSaved(old => old && { ...old, opacity: value });
      } catch (error) {
        if (commit && version === opacityVersion.current) setFeedback({ text: message(error), tone: 'error' });
      } finally {
        if (commit && version === opacityVersion.current) setOpacity(undefined);
      }
    });
  }
  const dirty = !!saved && (provider !== saved.provider || draft.effort !== profile.effort || draft.model !== saved.model);
  const shortcutDirty = !!saved && draft.shortcut !== saved.shortcut;

  function edit(patch: Partial<Settings> & { effort?: Effort }) {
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
      setFeedback(success ? { text: success, tone: 'success' } : null);
    } catch (error) {
      setFeedback({ text: message(error), tone: 'error' });
    } finally {
      writing.current = false;
      setSaving(null);
    }
  }

  function saveSettings() {
    if (!saved || !valid) return;
    return write('settings', async () => {
      const value = await invoke<Settings>('save_settings', {
        provider, effort: draft.effort, model: draft.model,
      });
      setSaved((current) => current && { ...current, provider: value.provider, profiles: value.profiles, model: value.model });
      setEdits((latest) => {
        const remaining = { ...latest };
        if (latest.effort === draft.effort) delete remaining.effort;
        if (latest.model === draft.model) delete remaining.model;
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
    }, '');
  }

  // 独立开关不借用模型草稿，模型响应到达也不会覆盖历史许可。
  const [savingHistory, setSavingHistory] = useState(false);
  const historyLock = useRef(false);
  async function setHistory(enabled:boolean) {
    if (!saved || historyLock.current) return;
    historyLock.current = true;
    setSavingHistory(true);
    try {
      const value = await invoke<boolean>('set_history_enabled', {enabled});
      setSaved(old => old && {...old, history_enabled:value});
    } catch (e) { setFeedback({text:message(e),tone:'error'}); }
    finally { historyLock.current = false; setSavingHistory(false); }
  }

  function setAutoCopy(enabled:boolean) {
    if (!saved) return;
    return write('autoCopy', async () => {
      const value = await invoke<boolean>('set_popup_auto_copy', {enabled});
      setSaved(old => old && {...old, popup_auto_copy:value});
    }, '');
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
    if (!saved || !keyInput.trim()) return;
    return write('saveKey', async () => {
      // 提交立即清掉表单中的值，失败也不回填。后续输入属于下一次操作。
      setKeyInput('');
      try {
        await invoke('save_key', { provider, key: keyInput });
      } catch (error) {
        // 即使 IPC 意外回显参数也不将本次密钥展示到提示中。
        if (message(error).includes(keyInput.trim())) throw '无法安全保存 API Key';
        throw error;
      }
      credentialVersion.current++;
      setKeys(old => ({ ...old, [provider]: true }));
    }, 'API Key 已安全保存。');
  }

  function deleteKey() {
    if (!keyConfigured) return;
    return write('deleteKey', async () => {
      setKeyInput('');
      await invoke('delete_key', { provider });
      credentialVersion.current++;
      setKeys(old => ({ ...old, [provider]: false }));
    }, 'API Key 已删除。');
  }

  const connection = loadError ? '读取失败' : !saved ? '正在读取配置' :
    !keys[saved.provider] ? '配置 API Key' : !catalog[saved.provider].includes(saved.model) ? '配置模型' : '已配置';
  const ready = connection === '已配置';

  return {
    models, valid, chooseProvider, adjustOpacity, opacity: opacity ?? saved?.opacity ?? 100,
    saved, draft, edit, dirty, shortcutDirty, saving, feedback, shortcutError, popupError, loadError,
    retry, connection, ready, keyConfigured, keyInput, setKeyInput,
    setHistory, savingHistory, setAutoCopy, saveSettings, saveShortcut, setPopupEnabled, saveKey, deleteKey, dismissNotice: () => setFeedback(null),
  };
}

export type SettingsState = ReturnType<typeof useSettings>;
