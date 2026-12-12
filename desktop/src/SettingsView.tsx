import { Icon } from './Icon';
import type { Ask } from './ConfirmDialog';
import type { SettingsState } from './useSettings';

/** 管理连接、保存策略、划词浮窗与快捷键，各组操作分别提交，密码只接受新输入。 */
export function SettingsView({ state, ask }: { state: SettingsState; ask: Ask }) {
  const { saved, draft, saving, keyConfigured, keyInput, edit, dirty, shortcutDirty } = state;
  const unavailable = !saved || !!saving;
  const keyStatus = keyConfigured === null ? '未知' : keyConfigured ? '已配置' : '未配置';

  function askDeleteKey() {
    ask({
      title: '删除已保存的 API Key？',
      detail: '将从 Windows 凭据管理器中删除 Promptly 保存的密钥。下次优化前需要重新配置。',
      action: '确认删除',
      onConfirm: () => { void state.deleteKey(); },
    });
  }

  return <div className="settings-grid">
    <section className="panel settings">
      <h2><Icon name="key" />OpenAI 连接</h2>
      <form onSubmit={(event) => { event.preventDefault(); void state.saveKey(); }}>
        <label htmlFor="key">API Key <span>{keyStatus}</span></label>
        <input id="key" aria-label="API Key" type="password" value={keyInput}
          onChange={(event) => state.setKeyInput(event.target.value)}
          placeholder="输入新的 API Key" autoComplete="off" spellCheck={false} />
        <p>密钥保存在 Windows 凭据管理器中。启用凭据漫游后，密钥可能随账户同步到其他设备。</p>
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
        <input id="model" aria-label="模型" value={draft.model} placeholder="输入可用的 OpenAI 模型名称"
          spellCheck={false} onChange={(event) => edit({ model: event.target.value })} />
        <label className="toggle">
          <input type="checkbox" checked={draft.history_enabled}
            onChange={(event) => edit({ history_enabled: event.target.checked })} />
          保存本地历史记录
        </label>
        <p>仅在优化全程开启保存时，才记录原文、结果和待确认项。历史未加密，关闭后保留已有记录。</p>
        <button type="submit" className="primary" disabled={unavailable}>{saving === 'settings' ? '保存中…' : '保存设置'}</button>
      </form>
    </section>
    <div className="settings-side">
      <section className="panel popup-setting">
        <div>
          <h2><Icon name="selection" />划词浮窗</h2>
          <button role="switch" aria-label="划词后自动显示浮窗" aria-describedby="popup-hint"
            aria-checked={!!saved?.popup_enabled} disabled={unavailable}
            onClick={() => void state.setPopupEnabled(!saved?.popup_enabled)}>
            <span>{saving === 'popup' ? '保存中…' : !saved ? '未读取' : saved.popup_enabled ? '已开启' : '已关闭'}</span>
            <span className="switch-track" />
          </button>
        </div>
        <p id="popup-hint">在支持读取选区的应用中拖选或双击文字，自动显示预览。点击「简洁」或「润色」后才发送到 OpenAI。</p>
        {state.popupError && <p className="field-error">{state.popupError}
          <button className="text-button" disabled={unavailable} onClick={() => void state.setPopupEnabled(true)}>重试</button>
        </p>}
      </section>
      <section className="panel settings">
        <h2><Icon name="keyboard" />全局快捷键</h2>
        <form onSubmit={(event) => { event.preventDefault(); void state.saveShortcut(); }}>
          <label htmlFor="shortcut">快捷键 {shortcutDirty && <span>快捷键未保存</span>}</label>
          <input id="shortcut" aria-label="快捷键" value={draft.shortcut} placeholder="Ctrl+Alt+Shift+P"
            spellCheck={false} onChange={(event) => edit({ shortcut: event.target.value })} />
          <p>组合需包含 Ctrl、Alt 或 Super。请避开复制、粘贴等常用编辑键和 Ctrl+Enter。</p>
          {state.shortcutError && <p className="field-error">{state.shortcutError}</p>}
          <button type="submit" className="secondary" disabled={unavailable || !draft.shortcut.trim()}>
            {saving === 'shortcut' ? '保存中…' : '保存快捷键'}
          </button>
        </form>
      </section>
      <section className="panel local-guide">
        <h2><Icon name="lock" />发送与复制</h2>
        <p>快捷键优先读取选区。读取失败时可能立即将旧剪贴板内容发送到 OpenAI，已识别的受保护控件除外。</p>
        <p>划词浮窗读不到选区时不弹出，结果需手动复制。工作台在剪贴板未变化时尝试自动复制。取消无法撤回已发送的内容。</p>
      </section>
    </div>
  </div>;
}
