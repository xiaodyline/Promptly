import { Help } from './Feedback';
import { StreamPreview } from './Streaming';
import { useRef, type KeyboardEvent } from 'react';
import { Icon } from './Icon';
import type { Ask } from './ConfirmDialog';
import { modeLabel, modes, type Settings } from './domain';
import type { WorkspaceState } from './useWorkspace';

/** 将待确认项放在编辑器之外，复制时只传递正文。 */
function Questions({ items }: { items: string[] }) {
  if (!items.length) return null;
  return <div className="questions" tabIndex={0}>
    <strong>待确认</strong>
    {items.map((item, index) => <p key={index}>{item}</p>)}
  </div>;
}

/** 展示候选的实际生成模式和完整内容，明确选择后才替换已有编辑。 */
function CandidatePreview({ state }: { state: WorkspaceState }) {
  const { candidate, chooseCandidate } = state;
  if (!candidate) return null;
  return <section className="candidate" aria-label="新结果预览" aria-live="polite">
    <div className="candidate-content">
      <strong>新结果 · {modeLabel(candidate.mode)}</strong>
      <span className="candidate-hint">你的编辑已保留</span>
      {candidate.original !== state.original && <p>此候选对应此前原文</p>}
      <div className="preview-body" tabIndex={0}>{candidate.result.optimized_text}</div>
      <Questions items={candidate.result.questions} />
      {candidate.result.history_warning && <p>{candidate.result.history_warning}</p>}
    </div>
    <div className="inline-actions">
      <button className="secondary" onClick={() => chooseCandidate(false)}>保留现有编辑</button>
      <button className="primary" onClick={() => chooseCandidate(true)}>使用新结果</button>
    </div>
  </section>;
}

/** 展示一次优化所涉及的原文、编辑结果和交付选择。 */
export function Workspace({ state, settings, shortcutError, ask, onSettings }: {
  state: WorkspaceState;
  settings: Settings | null;
  shortcutError: string | null;
  ask: Ask;
  onSettings: () => void;
}) {
  const input = useRef<HTMLTextAreaElement>(null);
  const { mode, original, source, result, resultMode, questions, busy, copying, copied, autoCopying, stale } = state;

  function handleOriginalKey(event: KeyboardEvent<HTMLTextAreaElement>) {
    // 中文输入法确认候选时也可能产生 Enter，不得将未确认的输入发送给模型。
    if (event.key !== 'Enter' || !event.ctrlKey || event.altKey || event.shiftKey || event.metaKey ||
        event.nativeEvent.isComposing || event.keyCode === 229) return;
    event.preventDefault();
    if (!event.repeat) void state.submit();
  }

  function askReset() {
    ask({
      title: '清空当前工作台？',
      detail: '将清除原文、结果和本次编辑，无法撤销。已保存的历史和剪贴板内容会保留。',
      action: '确认清空',
      onConfirm: () => { state.reset(); input.current?.focus(); },
    });
  }

  function handleResultKey(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.nativeEvent.isComposing || event.altKey || !(event.ctrlKey || event.metaKey)) return;
    const key = event.key.toLowerCase();
    if (key === 'z' || key === 'y') {
      event.preventDefault();
      state.moveResultHistory(key === 'y' || event.shiftKey ? 'redo' : 'undo');
    }
  }

  const repeat = !!resultMode && !stale;
  const inProgress = copying || autoCopying;
  const label = {
    idle: repeat ? '重新生成' : '开始优化',
    opening: '切换记录中…',
    canceling: '正在取消…',
    generating: autoCopying ? '已生成' : '正在优化…',
  }[state.phase];
  const canCancel = state.phase === 'generating' && !autoCopying;
  const { stream } = state;
  const separate = !!result && !stream.finishing;

  return <>
    <div className="workspace-toolbar">
      <h1>提示词优化</h1>
      <div className="segmented" role="group" aria-label="优化方式">
        {modes.map((choice) =>
          <button key={choice} className={mode === choice ? 'selected' : ''}
            aria-pressed={mode === choice} onClick={() => state.setMode(choice)}>
            <Icon name={choice} size={16} />{modeLabel(choice)}
          </button>)}
      </div>
      <Help label="优化方式说明">简洁会纠错、去冗余并调整语序。增强还会梳理任务顺序，补充原文要求的必要核验。</Help>
      <button className="reset-button" disabled={!state.canReset} onClick={askReset}>
        <Icon name="reset" size={16} />清空工作台
      </button>
    </div>
    <div className="editor-grid">
      <section className="editor-card original-card">
        <div className="card-title">
          <h2><Icon name="original" />原始需求</h2>
          <span className="source">来源：{source}</span>
        </div>
        <div className="editing-area">
          <textarea ref={input} aria-label="原始需求" value={original} readOnly={busy}
            onKeyDown={handleOriginalKey} aria-keyshortcuts="Control+Enter"
            onChange={(event) => state.editOriginal(event.target.value)}
            placeholder="输入或粘贴需要优化的文字…" />
        </div>
        <div className="editor-tools">
          <span className="count">{original.length.toLocaleString()} 字</span>
          <div className="inline-actions">
            {canCancel && <button className="secondary cancel" onClick={state.cancel}>取消</button>}
            <button className="primary generate" disabled={busy || !original.trim()} onClick={state.submit} title="Ctrl+Enter">
              <Icon name={busy && stream.loading ? 'loader' : repeat ? 'refresh' : 'spark'} size={17} />{label}
              {!busy && <span className="key-tip" aria-hidden>Ctrl <Icon name="enter" size={14} /></span>}
            </button>
          </div>
        </div>
      </section>
      <section className="editor-card result-card">
        <div className="card-title">
          <h2><Icon name="spark" />优化结果</h2>
          {resultMode && <span>由{modeLabel(resultMode)}模式生成</span>}
          {state.retry && <button className="retry-stream" onClick={state.retry}>重试</button>}
          {canCancel && result && <span aria-live="polite">{stream.waiting || (stream.text ? '正在生成新稿' : '')}</span>}
        </div>
        {stale && <div className="stale-note"><Icon name="info" size={16} />原文已修改，当前结果对应此前的原文。</div>}
        <div className={'editing-area' + (stream.text && separate ? ' with-preview' : '')}>
          <textarea aria-label="优化结果" value={result} readOnly={autoCopying || (!!stream.text && !result)}
            onFocus={stream.skip}
            onChange={(event) => state.editResult(event.target.value)} onKeyDown={handleResultKey} />
          {stream.text && <StreamPreview {...stream} />}
          {!result && !stream.text && <div className="result-placeholder" aria-live="polite">
            {busy ? stream.loading && <Icon name="loader" size={32} /> : <img src="/result-empty.svg" alt="" />}
            <strong>{busy ? stream.waiting || label : '优化结果将在这里显示'}</strong>
            {canCancel && <span>可随时取消本次请求</span>}

          </div>}
        </div>
        <Questions items={questions} />
        <div className="editor-tools">
          <div className="edit-actions">
            <button className="undo" aria-label="撤销" title="撤销 (Ctrl+Z)" disabled={!state.undoAvailable || autoCopying}
              onClick={() => state.moveResultHistory('undo')}><Icon name="undo" /></button>
            <button className="undo" aria-label="重做" title="重做 (Ctrl+Y)" disabled={!state.redoAvailable || autoCopying}
              onClick={() => state.moveResultHistory('redo')}><Icon name="redo" /></button>
            <span className="count">{result.length.toLocaleString()} 字</span>
          </div>
          <button className={copied ? 'copy-button copied' : 'copy-button'} disabled={!result.trim() || inProgress} onClick={state.copy}>
            <Icon name={inProgress ? 'loader' : copied ? 'check' : 'copy'} size={16} />
            {inProgress ? '复制中…' : copied ? '已复制' : '复制'}
          </button>
        </div>
      </section>
    </div>
    <CandidatePreview state={state} />
    <footer className="workspace-footer">
      <div className="quick-info">
        <button className="shortcut-link" onClick={onSettings}>
          <Icon name="keyboard" />
          {shortcutError ? <span className="field-error">快捷键不可用 · {shortcutError}</span>
            : <><span>全局快捷键</span>{settings?.shortcut && <kbd>{settings.shortcut}</kbd>}</>}
        </button>
        {settings && <button onClick={onSettings}>
          <Icon name="selection" size={16} />划词浮窗{settings.popup_enabled ? '已开启' : '已关闭'}
        </button>}
        {settings && <button onClick={onSettings}>
          <Icon name="history" size={16} />{settings.history_enabled ? '历史保存已开启' : '历史保存已关闭'}
        </button>}
      </div>
      <div className="privacy-link">发送与复制
        <Help label="发送与复制说明">快捷键在选区不可读时使用当前剪贴板，内容可能过期，并可能立即发送到 {settings?.provider ?? 'OpenAI'}。取消无法撤回已发送内容。工作台和浮窗在满足条件时会自动复制并覆盖剪贴板。已识别的受保护控件不会读取。{settings?.provider ?? 'OpenAI'} 可能按其 API 数据政策保留部分内容。历史默认关闭。关闭窗口后应用驻留托盘。</Help>
      </div>
    </footer>
  </>;
}
