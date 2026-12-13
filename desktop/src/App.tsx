import { Toasts } from './Feedback';
import { useEffect, useEffectEvent, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import type { Section, SettingsPage } from './domain';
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
  const [settingsPage, setSettingsPage] = useState<SettingsPage>('model');
  function openSettings(page: SettingsPage = 'model') {
    setSettingsPage(page);
    navigate('settings');
  }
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
    if (action === 'settings') openSettings('popup');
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
    config.saved?.provider,
  );
  // 切换页面时保留在途删除，避免新页面在后端提交前取到旧记录。
  const history = useHistory(section === 'history', historyRevision, workspace.detachHistory);
  const feedback = section === 'workspace' ? workspace.feedback : section === 'settings' ? config.feedback : null;
  const connection = config.ready ? config.saved?.model : config.connection;

  return <div className="app-shell">
    <header className="topbar">
      <div className="bar-content">
        <div className="brand"><img width="30" height="30" src="/promptly.svg" alt="" />Promptly</div>
        <nav aria-label="主导航">
          {pages.map(({ id, label }) =>
            <button key={id} aria-current={section === id ? 'page' : undefined}
              className="nav" onClick={() => navigate(id)}>
              <Icon name={id} /><span>{label}</span>
            </button>)}
        </nav>
        <button className={config.ready ? 'connection ready' : 'connection'}
          title={config.ready ? `${config.saved?.provider} · ${connection}，点击管理连接` : config.connection}
          onClick={() => openSettings()}>
          <span className="connection-name">{connection}</span><Icon name="arrow" size={14} />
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
        <Toasts value={feedback} />
        {section === 'workspace' && <Workspace state={workspace} settings={config.saved}
          shortcutError={config.shortcutError} ask={ask} onSettings={openSettings} />}
        {section === 'history' && <HistoryView enabled={config.saved?.history_enabled} history={history}
          onOpen={workspace.openHistory} onSettings={() => openSettings('privacy')} ask={ask} />}
        {section === 'settings' && <SettingsView state={config} ask={ask} page={settingsPage} onPage={setSettingsPage} />}
      </div>
    </main>
    {dialog}
  </div>;
}
