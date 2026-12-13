import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState, useRef } from 'react';
import { version } from '../package.json';
import { Help } from './Feedback';
import type { Provider, Effort, SettingsPage } from './domain';
import { Icon } from './Icon';
import type { Ask } from './ConfirmDialog';
import type { SettingsState } from './useSettings';

const pages = {model:'模型与服务', popup:'划词浮窗', shortcut:'快捷键', privacy:'历史与隐私', about:'关于'} as const;

// 原生端先确认保护，再开放输入。严格模式重挂载时按取得令牌的顺序释放。
let guardQueue = Promise.resolve();
function useProtection(active:boolean) {
  const [ready,setReady] = useState(false);
  useEffect(() => {
    setReady(false);
    if (!active) return;
    let disposed=false;
    let token:number | undefined;
    guardQueue = guardQueue.then(async () => {
      if (disposed) return;
      token = await invoke<number>('protect_input');
      if (!disposed && token) setReady(true);
    }).catch(() => {});
    return () => {
      disposed=true;
      guardQueue = guardQueue.then(async () => {
        if (token) await invoke('protect_input',{release:token});
      }).catch(() => {});
    };
  }, [active]);
  return active && ready;
}

/** 开关按持久化结果显示，等待期间禁止重复提交。 */
function Toggle({label,active,disabled,change}:{label:string;active:boolean;disabled:boolean;change:(value:boolean)=>void}) {
  return <button role="switch" aria-label={label} aria-checked={active} disabled={disabled} onClick={()=>change(!active)}>
    <span>{active?'已开启':'已关闭'}</span><span className="switch-track"/>
  </button>;
}

/** 管理连接、保存策略、划词浮窗与快捷键，各组操作分别提交，密码只接受新输入。 */
export function SettingsView({ state, ask, page, onPage }: { state: SettingsState; ask: Ask; page: SettingsPage; onPage: (page: SettingsPage) => void }) {
  const { saved, draft, saving, keyConfigured, keyInput, edit, dirty, shortcutDirty } = state;
  const unavailable = !saved || !!saving;
  const masked = !!keyConfigured && !keyInput;
  const { provider } = draft;

  const [show,setShow] = useState(false);
  const [editingKey,setEditingKey] = useState(false);
  const [menu,setMenu] = useState(false);
  const [recording,record] = useState(false);
  const [count,setCount] = useState<number>();
  const [savedAction, setSavedAction] = useState('');
  useEffect(() => {
    const text = state.feedback?.tone==='success' ? state.feedback.text : '';
    setSavedAction(text);
    const timer = window.setTimeout(()=>setSavedAction(''),2000);
    return ()=>window.clearTimeout(timer);
  },[state.feedback]);
  const [note,setNote] = useState('');
  const [checking,check] = useState(false);

  const protectedInput = useProtection((page==='model' && editingKey) || (page==='shortcut' && recording));
  const testId=useRef(0);
  useEffect(() => {
    setMenu(false); setShow(false); setEditingKey(false); record(false);
    function clear() { setShow(false); setEditingKey(false); record(false); }
    window.addEventListener('promptly-clear-input', clear);
    return () => window.removeEventListener('promptly-clear-input', clear);
  }, [page, provider]);
  useEffect(() => { if (!keyInput) { setShow(false); if (document.activeElement?.id !== 'key') setEditingKey(false); } }, [keyInput]);
  useEffect(() => {
    let valid=true;
    if(page==='privacy') void invoke<number>('history_count').then(n=>{if(valid)setCount(n);}).catch(()=>{if(valid)setCount(undefined);});
    return ()=>{valid=false;};
  }, [page]);
  useEffect(() => {
    testId.current++;
    setNote(''); check(false);
  }, [page, provider, draft.model, draft.effort, keyInput, keyConfigured, saving]);
  async function probe() {
    if (!saved || checking || dirty || keyInput) return;
    const id=++testId.current;
    check(true); setNote('');
    try {
      await invoke('test_connection',{provider,model:saved.model});
      if(id===testId.current) setNote('连接成功');
    } catch(e) {
      if(id===testId.current) setNote(typeof e==='string'?e:'连接测试失败');
    } finally {if(id===testId.current) check(false);}
  }

  function askDeleteKey() {
    ask({
      title: '删除已保存的 API Key？',
      detail: '将从 Windows 凭据管理器删除 ' + provider + ' 的密钥。',
      action: '确认删除',
      onConfirm: () => { void state.deleteKey(); },
    });
  }

  function clearHistory() {
    ask({ title:'清空全部历史记录？', detail:'所有本地记录都将删除，无法撤销。', action:'确认清空',
      onConfirm:()=>{void invoke('delete_history',{id:null,clearAll:true}).then(()=>setCount(0)).catch(()=>setNote('清空失败，请重试'));} });
  }

  return <div className="settings-grid panel">
    <aside aria-label="设置分类">
      {(Object.keys(pages) as SettingsPage[]).map(id=><button key={id} aria-current={page===id?'page':undefined}
        onClick={()=>onPage(id)}>{pages[id]}</button>)}
    </aside>
    <select className="category-picker" aria-label="设置分类" value={page} onChange={e=>onPage(e.target.value as SettingsPage)}>
      {Object.entries(pages).map(([id,label])=><option key={id} value={id}>{label}</option>)}
    </select>
    {page==='model' && <section className="settings">
      <h2><Icon name="key" />模型连接</h2>
      <label htmlFor="provider">提供商</label>
      <select id="provider" value={provider} disabled={unavailable} onChange={e => state.chooseProvider(e.target.value as Provider)}>
        <option>OpenAI</option><option>DeepSeek</option>
      </select>
      <form onSubmit={event => { event.preventDefault(); void state.saveKey(); }}>
        <div className="field-heading"><label htmlFor="key">API Key</label>
          <Help label="密钥说明">分别存入 Windows 凭据管理器，启用漫游后可能同步到其他设备。输入新值后点保存 Key 替换。</Help></div>
        <div className="key-row">
        <input id="key" aria-label="API Key" type={keyInput && show ? 'text':'password'} value={keyInput} disabled={!saved}
          readOnly={!protectedInput} onFocus={()=>setEditingKey(true)} onBlur={()=>{if(!keyInput)setEditingKey(false);}}
          onChange={event => state.setKeyInput(event.target.value)}
          placeholder={masked ? '••••••••••••' : '输入 API Key'} autoComplete="off" spellCheck={false} />
        <button type="button" className="text-button" disabled={!keyInput || !protectedInput} onClick={()=>setShow(!show)}>{show?'隐藏':'显示'}</button>
          <button type="submit" className="secondary" disabled={!keyInput.trim() || !!saving}>
            {saving === 'saveKey' ? '保存中…' : savedAction==='API Key 已安全保存。' && !keyInput ? 'API Key 已安全保存。' : '保存 Key'}
          </button>
          <div className="more" onKeyDown={e=>{if(e.key==='Escape')setMenu(false);}}>
          <button type="button" aria-expanded={menu} aria-label="密钥操作" onClick={()=>setMenu(!menu)}>•••</button>
          {menu && <button type="button" className="secondary destructive" disabled={!keyConfigured || !!saving} onClick={askDeleteKey}>
            {saving === 'deleteKey' ? '删除中…' : '删除 Key'}
          </button>}</div>
        </div>
      </form>
      <form className="model-settings" onSubmit={(event) => { event.preventDefault(); void state.saveSettings(); }}>
        <label htmlFor="model">模型 {dirty && <span>设置有未保存的更改</span>}</label>
        <select id="model" aria-label="模型" value={draft.model} disabled={!saved} onChange={e => edit({ model: e.target.value })}>
          {!state.valid && <option disabled value={draft.model}>{saved ? (draft.model + ' · 请重选') : '读取中…'}</option>}
          {state.models.map(model => <option key={model}>{model}</option>)}
        </select>
        <div className="field-heading"><label htmlFor="effort">思考等级</label>
          <Help label="思考等级说明">默认中档，兼顾速度和质量。低、中、高分别对应 {provider === 'DeepSeek' ? 'low、high、max' : 'low、medium、high'}。</Help></div>
        <select id="effort" value={draft.effort} onChange={e => edit({ effort: e.target.value as Effort })}>
          <option value="low">低</option><option value="medium">中</option><option value="high">高</option>
        </select>
        <p>低档优先响应速度，中档兼顾速度与质量，高档适合复杂任务。</p>
        <p>{dirty || keyInput ? '请先保存更改再测试连接。' : `测试将向 ${provider} 发送固定示例，可能产生 API 费用。`}</p>
        {note && <p role="status">{note}</p>}
        <div className="settings-actions">
        <button type="button" className="text-button" onClick={()=>edit({model:state.models[0],effort:'medium'})} disabled={unavailable}>恢复默认型号与档位</button>
        <button type="button" className="secondary" onClick={()=>void probe()} disabled={unavailable||checking||dirty||!!keyInput||!keyConfigured||!state.valid}>{checking?'测试中…':'测试连接'}</button>
        <button type="submit" className="primary" disabled={unavailable || !state.valid}>{saving === 'settings' ? '保存中…' : savedAction==='设置已保存。' && !dirty ? '设置已保存。' : '保存设置'}</button>
        </div>
      </form>
    </section>}
    {page==='popup' && <section className="popup-setting">
      <div><h2><Icon name="selection"/>划词浮窗</h2>
        <Toggle label="划词后自动显示浮窗" active={!!saved?.popup_enabled} disabled={unavailable} change={state.setPopupEnabled}/>
      </div>
      <p>拖选或双击选词后显示操作栏，点击简洁或增强才发送到 {saved?.provider}。</p>
      {saved?.popup_enabled && <>
        <label className="slider-heading" htmlFor="opacity">不透明度 <span>{state.opacity}%</span></label>
        <input id="opacity" type="range" min="80" max="100" step="1" value={state.opacity} disabled={!saved}
          onChange={e => state.adjustOpacity(+e.target.value, false)}
          onPointerUp={e => state.adjustOpacity(+e.currentTarget.value, true)}
          onKeyUp={e => state.adjustOpacity(+e.currentTarget.value, true)}
          onBlur={e => { if (+e.target.value !== saved?.opacity) state.adjustOpacity(+e.target.value, true); }} />
        <div className="sample-selection" aria-hidden="true" inert>
          <div className="compact"><div className="selection-card" style={{backgroundColor:`rgb(255 255 255 / ${state.opacity}%)`}}>
            <div className="compact-actions"><img src="/promptly.svg" alt="" width="22"/>
            <button className="quick"><Icon name="concise" size={16}/>简洁</button>
            <button className="primary"><Icon name="enhance" size={16}/>增强</button>
            <Icon name="settings"/><Icon name="close"/></div>
          </div></div>
        </div>
        <div><strong>生成后自动复制</strong><Toggle label="生成后自动复制" active={saved.popup_auto_copy ?? true} disabled={unavailable} change={state.setAutoCopy}/></div>
        <p>生成期间剪贴板未变化时，结果会替换原有文字、截图、富文本或文件列表。</p>
        <button className="text-button" disabled={unavailable} onClick={()=>{state.adjustOpacity(100,true); void state.setAutoCopy(true);}}>恢复不透明度与自动复制默认值</button>
      </>}
      {state.popupError && <p className="field-error">{state.popupError}<button className="text-button" onClick={()=>void state.setPopupEnabled(true)}>重试</button></p>}
    </section>}
    {page==='shortcut' && <section className="settings">
      <h2><Icon name="keyboard"/>全局快捷键</h2>
      <p>使用 Ctrl、Alt 或系统键组合。选区不可读时可能立即发送旧剪贴板内容到 {saved?.provider}。</p>
      <div className="settings-actions">
        <button aria-label="快捷键" className="secondary" disabled={unavailable}
          onBlur={()=>{record(false);setNote('');}} onClick={()=>record(true)}
          onKeyDown={e=>{
            if (!recording) return;
            e.preventDefault();
            if(e.key==='Escape'){record(false);setNote('');return;}
            if(!protectedInput||e.repeat||['Control','Alt','Shift','Meta'].includes(e.key))return;
            if(!e.ctrlKey&&!e.altKey&&!e.metaKey){setNote('请加入 Ctrl、Alt 或系统键');return;}
            const code=e.code.replace(/^Key|^Digit/,'');
            if(!code || (e.ctrlKey&&!e.altKey&&!e.shiftKey&&!e.metaKey&&['C','V','X','Z','Y','A','Enter','NumpadEnter'].includes(code))) {
              setNote('该组合保留给编辑操作');return;
            }
            edit({shortcut:[e.ctrlKey&&'Ctrl',e.altKey&&'Alt',e.shiftKey&&'Shift',e.metaKey&&'Super',code].filter(Boolean).join('+')});
            setNote('');record(false);
          }}>
          {recording ? protectedInput?'请按组合键，Esc 取消':'准备录制…' : draft.shortcut.split('+').map((k,i)=><kbd key={i}>{k}</kbd>)}
        </button>
        <button className="secondary" disabled={unavailable||recording||!shortcutDirty} onClick={()=>void state.saveShortcut()}>{savedAction==='快捷键已更新。' && !shortcutDirty ? '快捷键已更新。':'保存快捷键'}</button>
        <button className="text-button" onClick={()=>edit({shortcut:'Ctrl+Alt+Shift+P'})}>恢复默认快捷键</button>
      </div>
      <p>点击当前组合键录制，保存后生效。{shortcutDirty && '快捷键未保存'}</p>
      {(note || state.shortcutError) && <p className="field-error">{note || state.shortcutError}</p>}
      <dl>{[['开始优化','Ctrl + Enter'],['撤销','Ctrl + Z'],['重做','Ctrl + Y'],['关闭浮窗','Esc']].map(([name,key])=>
        <div key={name}><dt>{name}</dt><dd>{key}</dd></div>)}</dl>
    </section>}
    {page==='privacy' && <section className="popup-setting">
      <div><h2>保存本地历史记录</h2><Toggle label="保存本地历史记录" active={!!saved?.history_enabled} disabled={!saved||state.savingHistory} change={state.setHistory}/></div>
      <p>仅在全程开启时记录原文、结果和待确认项。历史仅保存在本机，未加密。关闭后保留已有记录，删除不保证安全擦除。</p>
      <div><strong>{count===undefined?'记录数量未知':`共 ${count} 条记录`}</strong><button disabled={!count} className="text-button destructive" onClick={clearHistory}>清空历史</button></div>
      {note && <p role="alert">{note}</p>}
      <h2>发送与复制</h2>
      <p>优化时将原文发送至 {saved?.provider}，服务方可能按 API 政策保留部分内容。快捷键在选区不可读时可能立即发送剪贴板中的旧文本。取消无法撤回已发内容。</p>
      <p>工作台和划词浮窗自动复制时会替换剪贴板。已识别的受保护输入会跳过，部分应用无法可靠识别。关闭窗口后仍驻留托盘。</p>
    </section>}
    {page==='about' && <section className="settings">
      <h2><img src="/promptly.svg" width="32" alt=""/>Promptly {version}</h2>
      <p>在 Windows 上整理需求、优化提示词并复制到常用应用。</p>
      <details><summary>开源组件许可</summary>
        <p>Promptly 使用 MIT 许可，© 2026 xiaodyline。完整条款见压缩包内的 LICENSE。</p>
        <p>React、Vite 使用 MIT 许可。Tauri 使用 MIT 或 Apache-2.0 双许可。</p>
      </details>
      <button className="text-button" onClick={()=>onPage('privacy')}>查看隐私说明</button>
    </section>}
  </div>;
}
