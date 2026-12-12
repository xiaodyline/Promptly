import { useEffect, useEffectEvent, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import type { Section } from './domain';
import { HistoryView } from './HistoryView';
import { useHistory } from './useHistory';
import { Workspace } from './Workspace';
import { useWorkspace } from './useWorkspace';
import { useConfirmation } from './ConfirmDialog';
import { SettingsView } from './SettingsView';
import { useSettings } from './useSettings';
import { Icon } from './Icon';
import './App.css';

const pages = [
  { id: 'workspace', label: '工作台' },
  { id: 'history', label: '历史记录' },
  { id: 'settings', label: '设置' },
] as const;

/** 负责页面导航，持续挂载编辑会话以接收窗口和快捷键事件。 */
export default function App() {
  const [section, setSection] = useState<Section>('workspace');
  const config = useSettings();
  const main = useRef<HTMLElement>(null);
  const [historyRevision, setHistoryRevision] = useState(0);
  const { ask, dismiss, dialog } = useConfirmation();
  function navigate(next: Section) {
    if (next !== 'settings') config.setKeyInput('');
    dismiss();
    if (main.current && section !== next) main.current.scrollTop = 0;
    setSection(next);
  }
  // 浮窗只通知导航或历史变化，不把原文和结果写进工作台的编辑会话。
  const handlePopup = useEffectEvent((action: string) => {
    if (action === 'settings') navigate('settings');
    if (action === 'history') setHistoryRevision((current) => current + 1);
  });
  useEffect(() => {
    let disposed = false;
    const stop = listen<string>('promptly-popup-action', ({ payload }) => {
      if (!disposed) handlePopup(payload);
    }).catch(() => undefined);
    return () => { disposed = true; void stop.then((unlisten) => unlisten?.()); };
  }, []);
  const workspace = useWorkspace(
    () => navigate('workspace'),
    () => { dismiss(); config.setKeyInput(''); },
    () => setHistoryRevision((current) => current + 1),
  );
  // 切换页面时保留在途删除，避免新页面在后端提交前取到旧记录。
  const history = useHistory(section === 'history', historyRevision, workspace.detachHistory);
  const feedback = section === 'workspace' ? workspace.feedback : section === 'settings' ? config.feedback : null;
  const connection = config.ready ? config.saved?.model : config.connection;

  function dismissNotice() {
    if (section === 'workspace') workspace.setNotice('');
    else config.dismissNotice();
  }

  return <div className="app-shell">
    <header className="topbar">
      <div className="bar-content">
        <div className="brand"><img width="36" height="36" src="/promptly.svg" alt="" />Promptly</div>
        <nav aria-label="主导航">
          {pages.map(({ id, label }) =>
            <button key={id} aria-current={section === id ? 'page' : undefined}
              className="nav" onClick={() => navigate(id)}>
              <Icon name={id} /><span>{label}</span>
            </button>)}
        </nav>
        <button className={config.ready ? 'connection ready' : 'connection'}
          title={config.ready ? `当前模型 · ${connection}，点击管理连接` : config.connection}
          onClick={() => navigate('settings')}>
          <span className="dot" /><span className="connection-name">{connection}</span><Icon name="arrow" size={14} />
        </button>
      </div>
    </header>
    <main ref={main}>
      <div className={`page ${section}-page`}>
        {section !== 'workspace' && <div className="page-title">
          <h1>{section === 'history' ? '历史记录' : '设置'}</h1>
        </div>}
        {config.loadError && <div className="notice error" role="alert">
          <Icon name="alert" /><span>读取配置失败，{config.loadError}</span><button onClick={config.retry}>重新读取</button>
        </div>}
        {feedback && <div role="status" className={`notice ${feedback.tone}`}>
          <Icon name={feedback.tone === 'success' ? 'check' : feedback.tone === 'info' ? 'info' : 'alert'} />
          <span>{feedback.text}</span>
          <button onClick={dismissNotice} aria-label="关闭提示"><Icon name="close" size={16} /></button>
        </div>}
        {section === 'workspace' && <Workspace state={workspace} settings={config.saved}
          shortcutError={config.shortcutError} ask={ask} onSettings={() => navigate('settings')} />}
        {section === 'history' && <HistoryView enabled={config.saved?.history_enabled} history={history}
          onOpen={workspace.openHistory} onSettings={() => navigate('settings')} ask={ask} />}
        {section === 'settings' && <SettingsView state={config} ask={ask} />}
      </div>
    </main>
    {dialog}
  </div>;
}
