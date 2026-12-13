import { Help } from './Feedback';
import type { Provider, Effort, SettingsPage } from './domain';
import { Icon } from './Icon';
import type { Ask } from './ConfirmDialog';
import type { SettingsState } from './useSettings';

/** 管理连接、保存策略、划词浮窗与快捷键，各组操作分别提交，密码只接受新输入。 */
export function SettingsView({ state, ask }: { state: SettingsState; ask: Ask; page: SettingsPage; onPage: (page: SettingsPage) => void }) {
  const { saved, draft, saving, keyConfigured, keyInput, edit, dirty, shortcutDirty } = state;
  const unavailable = !saved || !!saving;
  const masked = !!keyConfigured && !keyInput;
  const { provider } = draft;

  function askDeleteKey() {
    ask({
      title: '删除已保存的 API Key？',
      detail: '将从 Windows 凭据管理器删除 ' + provider + ' 的密钥。',
      action: '确认删除',
      onConfirm: () => { void state.deleteKey(); },
    });
  }

  return <div className="settings-grid">
    <section className="panel settings">
      <h2><Icon name="key" />模型连接</h2>
      <label htmlFor="provider">提供商</label>
      <select id="provider" value={provider} disabled={unavailable} onChange={e => state.chooseProvider(e.target.value as Provider)}>
        <option>OpenAI</option><option>DeepSeek</option>
      </select>
      <form onSubmit={event => { event.preventDefault(); void state.saveKey(); }}>
        <div className="field-heading"><label htmlFor="key">API Key</label>
          <Help label="密钥说明">分别存入 Windows 凭据管理器，启用漫游后可能同步到其他设备。输入新值后点保存 Key 替换。</Help></div>
        <input id="key" aria-label="API Key" type="password" value={keyInput} disabled={!saved}
          onChange={event => state.setKeyInput(event.target.value)}
          placeholder={masked ? '••••••••••••' : '输入 API Key'} autoComplete="off" spellCheck={false} />
        <div className="inline-actions">
          <button type="submit" className="secondary" disabled={!keyInput.trim() || !!saving}>
            {saving === 'saveKey' ? '保存中…' : '保存 Key'}
          </button>
          <button type="button" className="text-button destructive" disabled={!keyConfigured || !!saving} onClick={askDeleteKey}>
            {saving === 'deleteKey' ? '删除中…' : '删除 Key'}
          </button>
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
        <button type="submit" className="primary" disabled={unavailable || !state.valid}>{saving === 'settings' ? '保存中…' : '保存设置'}</button>
      </form>
    </section>
    <div className="settings-side">
      <section className="panel popup-setting">
        <div>
          <h2><Icon name="selection" />划词浮窗<Help label="划词说明">拖选或双击选词后显示操作栏，点击简洁或增强才发送到生效的提供商。</Help></h2>
          <button role="switch" aria-label="划词后自动显示浮窗"
            aria-checked={!!saved?.popup_enabled} disabled={unavailable}
            onClick={() => void state.setPopupEnabled(!saved?.popup_enabled)}>
            <span>{saving === 'popup' ? '保存中…' : !saved ? '未读取' : saved.popup_enabled ? '已开启' : '已关闭'}</span>
            <span className="switch-track" />
          </button>
        </div>
        <label className="slider-heading" htmlFor="opacity">不透明度 <span>{state.opacity}%</span></label>
        <input id="opacity" type="range" min="80" max="100" step="1" value={state.opacity} disabled={!saved}
          onChange={e => state.adjustOpacity(+e.target.value, false)}
          onPointerUp={e => state.adjustOpacity(+e.currentTarget.value, true)}
          onKeyUp={e => state.adjustOpacity(+e.currentTarget.value, true)}
          onBlur={e => { if (+e.target.value !== saved?.opacity) state.adjustOpacity(+e.target.value, true); }} />
        <div className="opacity-preview" aria-hidden="true"><span style={{ background: 'rgb(255 255 255 / ' + state.opacity + '%)' }}>简洁　 ·　 增强</span></div>
        {state.popupError && <p className="field-error">{state.popupError}
          <button className="text-button" disabled={unavailable} onClick={() => void state.setPopupEnabled(true)}>重试</button>
        </p>}
      </section>
      <section className="panel settings">
        <h2><Icon name="keyboard" />全局快捷键<Help label="快捷键说明">包含 Ctrl、Alt 或 Super，避开常用编辑键和 Ctrl+Enter。选区不可读时可能立即发送旧剪贴板内容到 {saved?.provider}。取消不能撤回，生成成功可能覆盖剪贴板。</Help></h2>
        <form onSubmit={(event) => { event.preventDefault(); void state.saveShortcut(); }}>
          {shortcutDirty && <label htmlFor="shortcut"><span>快捷键未保存</span></label>}
          <input id="shortcut" aria-label="快捷键" value={draft.shortcut} placeholder="Ctrl+Alt+Shift+P"
            spellCheck={false} onChange={(event) => edit({ shortcut: event.target.value })} />

          {state.shortcutError && <p className="field-error">{state.shortcutError}</p>}
          <button type="submit" className="secondary" disabled={unavailable || !draft.shortcut.trim()}>
            {saving === 'shortcut' ? '保存中…' : '保存快捷键'}
          </button>
        </form>
      </section>
      <section className="panel settings history-toggle">
        <label className="toggle"><input type="checkbox" checked={draft.history_enabled}
          onChange={e => edit({ history_enabled: e.target.checked })} />保存本地历史记录</label>
        <Help label="历史说明">点击保存设置后生效。仅全程开启时记录原文、结果和待确认项。历史未加密，关闭后保留已有记录。</Help>
      </section>
    </div>
  </div>;
}
