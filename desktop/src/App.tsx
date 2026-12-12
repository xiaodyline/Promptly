import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
import { message, type HistoryItem, type HistoryPage, type PublicSettings, type Section, type Settings } from './domain';
import { Workspace } from './Workspace';
import { useWorkspace } from './useWorkspace';
import { useConfirmation } from './ConfirmDialog';
import './App.css';

/** 负责页面导航，持续挂载编辑会话以接收窗口和快捷键事件。 */
export default function App() {
  const [section, setSection] = useState<Section>('workspace');
  const [notice, setNotice] = useState('');
  const [settings, setSettings] = useState<Settings>({ model: '', history_enabled: false, shortcut: 'Ctrl+Alt+Shift+P' });
  const [keyConfigured, setKeyConfigured] = useState(false);
  const [keyInput, setKeyInput] = useState('');
  const [history, setHistory] = useState<HistoryItem[]>([]);
  const [shortcutInput, setShortcutInput] = useState('');
  const { ask, dismiss, dialog } = useConfirmation();
  const workspace = useWorkspace(
    () => { dismiss(); setSection('workspace'); },
    () => { dismiss(); setKeyInput(''); },
  );
  const currentNotice = section === 'workspace' ? workspace.feedback?.text || notice : notice;

  useEffect(() => {
    void invoke<PublicSettings>('get_settings').then((data) => {
      setSettings(data.settings);
      setKeyConfigured(data.key_configured);
      setShortcutInput(data.settings.shortcut);
      if (data.shortcut_error) setNotice(data.shortcut_error);
    }).catch((error) => setNotice(message(error)));
  }, []);

  async function saveSettings() {
    try {
      const submitted = { ...settings };
      const updated = await invoke<Settings>('save_settings', { model: submitted.model, historyEnabled: submitted.history_enabled });
      setSettings((current) => ({
        ...current,
        model: current.model === submitted.model ? updated.model : current.model,
        history_enabled: current.history_enabled === submitted.history_enabled ? updated.history_enabled : current.history_enabled,
        shortcut: updated.shortcut,
      }));
      setNotice('设置已保存。');
    } catch (error) { setNotice(message(error)); }
  }

  async function saveShortcut() {
    try {
      const submitted = shortcutInput;
      const updated = await invoke<Settings>('save_shortcut', { shortcut: submitted });
      setSettings((current) => ({ ...current, shortcut: updated.shortcut }));
      setShortcutInput((current) => current === submitted ? updated.shortcut : current);
      setNotice('快捷键已更新。');
    } catch (error) { setNotice(message(error)); }
  }

  async function saveKey() {
    const submitted = keyInput;
    try { await invoke('save_key', { key: submitted }); setKeyConfigured(true); setNotice('API Key 已安全保存。'); }
    catch (error) { setNotice(message(error)); }
    finally { setKeyInput((current) => current === submitted ? '' : current); }
  }

  async function deleteKey() {
    try { await invoke('delete_key'); setKeyConfigured(false); setNotice('API Key 已删除。'); }
    catch (error) { setNotice(message(error)); }
  }

  async function showHistory() {
    setSection('history');
    try { setHistory((await invoke<HistoryPage>('list_history')).items); }
    catch (error) { setNotice(message(error)); }
  }

  async function removeHistory(id: number | null) {
    try { await invoke('delete_history', { id }); setHistory((await invoke<HistoryPage>('list_history')).items); setNotice('历史记录已删除。'); }
    catch (error) { setNotice(message(error)); }
  }

  return <div className="app-shell">
    <aside className="sidebar">
      <div className="brand"><span className="brand-mark">P</span><span>Promptly<small>提示词工作台</small></span></div>
      <nav aria-label="主导航">
        <button className={section === 'workspace' ? 'nav active' : 'nav'} onClick={() => setSection('workspace')}>✦ <span>工作台</span></button>
        <button className={section === 'history' ? 'nav active' : 'nav'} onClick={showHistory}>◷ <span>历史记录</span></button>
        <button className={section === 'settings' ? 'nav active' : 'nav'} onClick={() => setSection('settings')}>⚙ <span>设置</span></button>
      </nav>
      <div className="sidebar-note">本地工作区<span>文本仅在发起优化时发送至 OpenAI。</span></div>
    </aside>
    <main>
      <header><div><p className="eyebrow">PROMPT WORKSPACE</p><h1>{section === 'workspace' ? '让需求表达更清楚' : section === 'history' ? '历史记录' : '设置'}</h1></div><span className="status-dot">{keyConfigured ? '已配置 API Key' : '需要配置 API Key'}</span></header>
      {currentNotice && <div role="status" className="notice">{currentNotice}<button onClick={() => { setNotice(''); workspace.setNotice(''); }} aria-label="关闭提示">×</button></div>}
      {section === 'workspace' && <Workspace state={workspace} settings={settings} ask={ask} />}
      {section === 'history' && <section className="panel"><div className="section-heading"><div><h2>本地历史</h2><p>历史记录保存在这台设备，删除不保证安全擦除底层残留。</p></div><button className="secondary" disabled={!history.length} onClick={() => removeHistory(null)}>清空历史</button></div>{history.length === 0 ? <div className="empty">暂无历史记录</div> : history.map((item) => <article className="history-item" key={item.id}><div><strong>{item.mode === 'concise' ? '简洁' : '润色'}</strong><span>{item.created_at} · {item.model}</span></div><p>{item.original}</p><div className="history-actions"><button onClick={() => workspace.openHistory(item)}>查看</button><button onClick={() => removeHistory(item.id)}>删除</button></div></article>)}</section>}
      {section === 'settings' && <section className="panel settings"><h2>OpenAI 连接</h2><p>使用你自己的 API Key，保存在 Windows 凭据管理器中。若系统账户启用凭据漫游，Key 可能随账户出现在其他设备。</p><label>API Key <span>{keyConfigured ? '已配置' : '未配置'}</span><input type="password" value={keyInput} onChange={(event) => setKeyInput(event.target.value)} placeholder="输入新的 API Key" autoComplete="off" /></label><div className="inline-actions"><button className="secondary" disabled={!keyInput.trim()} onClick={saveKey}>保存 Key</button><button className="text-button" disabled={!keyConfigured} onClick={deleteKey}>删除 Key</button></div><label>模型<input value={settings.model} onChange={(event) => setSettings({ ...settings, model: event.target.value })} placeholder="输入可用的 OpenAI 模型名称" /></label><label className="toggle"><input type="checkbox" checked={settings.history_enabled} onChange={(event) => setSettings({ ...settings, history_enabled: event.target.checked })} /> 保存本地历史记录</label><p>关闭保存不删除已有记录；本地历史未默认加密。</p><button className="primary" onClick={saveSettings}>保存设置</button><h2 className="subheading">全局快捷键</h2><label>快捷键<input value={shortcutInput} onChange={(event) => setShortcutInput(event.target.value)} placeholder="Ctrl+Alt+Shift+P" /></label><p>选区不可读时使用当前剪贴板；已识别的受保护控件不读取，部分控件可能无法识别。结果满足条件时自动复制，可能覆盖剪贴板。</p><button className="secondary" onClick={saveShortcut}>保存快捷键</button></section>}
    </main>
    {dialog}
  </div>;
}
