import { invoke } from '@tauri-apps/api/core';
import { useState } from 'react';
import { message, type HistoryItem, type HistoryPage, type Section } from './domain';
import { Workspace } from './Workspace';
import { useWorkspace } from './useWorkspace';
import { useConfirmation } from './ConfirmDialog';
import { SettingsView } from './SettingsView';
import { useSettings } from './useSettings';
import './App.css';

/** 负责页面导航，持续挂载编辑会话以接收窗口和快捷键事件。 */
export default function App() {
  const [section, setSection] = useState<Section>('workspace');
  const [notice, setNotice] = useState('');
  const config = useSettings();
  const [history, setHistory] = useState<HistoryItem[]>([]);
  const { ask, dismiss, dialog } = useConfirmation();
  function navigate(next: Section) {
    if (next !== 'settings') config.setKeyInput('');
    dismiss();
    setSection(next);
  }
  const workspace = useWorkspace(
    () => navigate('workspace'),
    () => { dismiss(); config.setKeyInput(''); },
  );
  const currentNotice = section === 'workspace' ? workspace.feedback?.text :
    section === 'settings' ? config.feedback?.text : notice;

  function dismissNotice() {
    if (section === 'workspace') workspace.setNotice('');
    else if (section === 'settings') config.dismissNotice();
    else setNotice('');
  }

  async function showHistory() {
    navigate('history');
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
        <button aria-current={section === 'workspace' ? 'page' : undefined} className={section === 'workspace' ? 'nav active' : 'nav'} onClick={() => navigate('workspace')}><span aria-hidden>✦</span><span>工作台</span></button>
        <button aria-current={section === 'history' ? 'page' : undefined} className={section === 'history' ? 'nav active' : 'nav'} onClick={showHistory}><span aria-hidden>◷</span><span>历史记录</span></button>
        <button aria-current={section === 'settings' ? 'page' : undefined} className={section === 'settings' ? 'nav active' : 'nav'} onClick={() => navigate('settings')}><span aria-hidden>⚙</span><span>设置</span></button>
      </nav>
      <div className="sidebar-note">本地工作区<span>文本仅在发起优化时发送至 OpenAI。</span></div>
    </aside>
    <main>
      <header><div><p className="eyebrow">PROMPT WORKSPACE</p><h1>{section === 'workspace' ? '让需求表达更清楚' : section === 'history' ? '历史记录' : '设置'}</h1></div><button className={config.ready ? 'status-dot ready' : 'status-dot'}
        onClick={() => navigate('settings')}>{config.connection}</button></header>
      {config.loadError && <div className="notice error" role="alert">
        <span>读取配置失败，{config.loadError}</span><button onClick={config.retry}>重新读取</button>
      </div>}
      {currentNotice && <div role="status" className="notice">{currentNotice}<button onClick={dismissNotice} aria-label="关闭提示">×</button></div>}
      {section === 'workspace' && <Workspace state={workspace} settings={config.saved} shortcutError={config.shortcutError} ask={ask} />}
      {section === 'history' && <section className="panel"><div className="section-heading"><div><h2>本地历史</h2><p>历史记录保存在这台设备，删除不保证安全擦除底层残留。</p></div><button className="secondary" disabled={!history.length} onClick={() => removeHistory(null)}>清空历史</button></div>{history.length === 0 ? <div className="empty">暂无历史记录</div> : history.map((item) => <article className="history-item" key={item.id}><div><strong>{item.mode === 'concise' ? '简洁' : '润色'}</strong><span>{item.created_at} · {item.model}</span></div><p>{item.original}</p><div className="history-actions"><button onClick={() => workspace.openHistory(item)}>查看</button><button onClick={() => removeHistory(item.id)}>删除</button></div></article>)}</section>}
      {section === 'settings' && <SettingsView state={config} ask={ask} />}
    </main>
    {dialog}
  </div>;
}
