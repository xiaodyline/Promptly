import { useState } from 'react';
import type { Section } from './domain';
import { HistoryView } from './HistoryView';
import { Workspace } from './Workspace';
import { useWorkspace } from './useWorkspace';
import { useConfirmation } from './ConfirmDialog';
import { SettingsView } from './SettingsView';
import { useSettings } from './useSettings';
import './App.css';

/** 负责页面导航，持续挂载编辑会话以接收窗口和快捷键事件。 */
export default function App() {
  const [section, setSection] = useState<Section>('workspace');
  const config = useSettings();
  const [historyRevision, setHistoryRevision] = useState(0);
  const { ask, dismiss, dialog } = useConfirmation();
  function navigate(next: Section) {
    if (next !== 'settings') config.setKeyInput('');
    dismiss();
    setSection(next);
  }
  const workspace = useWorkspace(
    () => navigate('workspace'),
    () => { dismiss(); config.setKeyInput(''); },
    () => setHistoryRevision((current) => current + 1),
  );
  const currentNotice = section === 'workspace' ? workspace.feedback?.text :
    section === 'settings' ? config.feedback?.text : null;

  function dismissNotice() {
    if (section === 'workspace') workspace.setNotice('');
    else if (section === 'settings') config.dismissNotice();
  }

  return <div className="app-shell">
    <aside className="sidebar">
      <div className="brand"><span className="brand-mark">P</span><span>Promptly<small>提示词工作台</small></span></div>
      <nav aria-label="主导航">
        <button aria-current={section === 'workspace' ? 'page' : undefined} className={section === 'workspace' ? 'nav active' : 'nav'} onClick={() => navigate('workspace')}><span aria-hidden>✦</span><span>工作台</span></button>
        <button aria-current={section === 'history' ? 'page' : undefined} className={section === 'history' ? 'nav active' : 'nav'} onClick={() => navigate('history')}><span aria-hidden>◷</span><span>历史记录</span></button>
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
      {section === 'history' && <HistoryView enabled={config.saved?.history_enabled} refresh={historyRevision}
        onOpen={workspace.openHistory} onDeleted={workspace.detachHistory} onSettings={() => navigate('settings')} ask={ask} />}
      {section === 'settings' && <SettingsView state={config} ask={ask} />}
    </main>
    {dialog}
  </div>;
}
