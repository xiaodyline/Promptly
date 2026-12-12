import { useRef, type KeyboardEvent } from 'react';
import type { Ask } from './ConfirmDialog';
import { modeLabel, type Settings } from './domain';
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
  return <section className="candidate" aria-label="新结果预览">
    <div className="candidate-content">
      <strong>新结果 · {modeLabel(candidate.mode)}</strong>
      {candidate.original !== state.original && <p>此候选对应此前原文</p>}
      <div className="preview-body" tabIndex={0}>{candidate.result.optimized_text}</div>
      <Questions items={candidate.result.questions} />
      {candidate.result.history_warning && <p>{candidate.result.history_warning}</p>}
    </div>
    <div className="inline-actions">
      <button onClick={() => chooseCandidate(false)}>保留现有编辑</button>
      <button onClick={() => chooseCandidate(true)}>使用新结果</button>
    </div>
  </section>;
}

/** 展示一次优化所涉及的原文、编辑结果和交付选择。 */
export function Workspace({ state, settings, shortcutError, ask }: { state: WorkspaceState; settings: Settings | null; shortcutError: string | null; ask: Ask }) {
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

  return <>
    <div className="mode-row">
      <div><strong>优化方式</strong><p>选择适合当前内容的处理方式</p></div>
      <div className="segmented" role="group" aria-label="优化方式">
        {(['concise', 'polish'] as const).map((choice) =>
          <button key={choice} className={mode === choice ? 'selected' : ''}
            aria-pressed={mode === choice} onClick={() => state.setMode(choice)}>{modeLabel(choice)}</button>)}
      </div>
    </div>
    <div className="editor-grid">
      <section className="editor-card">
        <div className="card-title">
          <div><strong>原始需求</strong><span>来源：{source}</span></div>
          <span>{original.length} 字</span>
        </div>
        <textarea ref={input} aria-label="原始需求" value={original} readOnly={busy}
          onKeyDown={handleOriginalKey} aria-keyshortcuts="Control+Enter"
          onChange={(event) => state.editOriginal(event.target.value)}
          placeholder="输入或粘贴需要优化的文字" />
      </section>
      <section className="editor-card">
        <div className="card-title">
          <div><strong>优化结果</strong><span>{resultMode ? `由${modeLabel(resultMode)}模式生成` : '生成后可继续编辑'}</span></div>
          <div>
            <button className="text-button" disabled={!state.undoAvailable || autoCopying} onClick={() => state.moveResultHistory('undo')}>撤销</button>
            <button className="text-button" disabled={!state.redoAvailable || autoCopying} onClick={() => state.moveResultHistory('redo')}>重做</button>
            <button className="text-button" disabled={!result.trim() || copying || autoCopying} onClick={state.copy}>
              {copying || autoCopying ? '复制中…' : copied ? '已复制' : '复制'}
            </button>
          </div>
        </div>
        {stale && <div className="stale-note">原文已修改，当前结果对应此前的原文。</div>}
        <textarea aria-label="优化结果" value={result} readOnly={autoCopying}
          onChange={(event) => state.editResult(event.target.value)} onKeyDown={handleResultKey}
          placeholder="优化结果将在这里显示" />
        <Questions items={questions} />
      </section>
    </div>
    <CandidatePreview state={state} />
    <div className="action-row">
      <p>{mode === 'concise' ? '删去冗余，尽量保持原有信息。' : '修正表达和明显错字，不擅自决定需求。'}</p>
      <div>
        <button className="text-button" disabled={!state.canReset} onClick={askReset}>清空工作台</button>
        {busy && <button className="secondary" onClick={state.cancel}>取消</button>}
        <button className="primary" disabled={busy || !original.trim()} onClick={state.submit} title="Ctrl+Enter">
          {busy ? '正在优化…' : resultMode && !stale ? '重新生成' : '开始优化'} <span aria-hidden>→</span>
        </button>
      </div>
    </div>
    {shortcutError && <div className="shortcut-error">快捷键不可用 · {shortcutError}</div>}
    <div className="privacy-note">快捷键 {shortcutError ? '未启用' : settings?.shortcut}：选区不可读时使用当前剪贴板，内容可能过期，并可能立即发送到 OpenAI；已识别的受保护控件除外，部分控件可能无法识别。取消无法撤回已发送内容，OpenAI 可能按其 API 数据政策保留部分内容。结果满足条件时会自动复制并覆盖剪贴板；状态不明时需手动复制。历史默认关闭。关闭窗口后应用驻留托盘。</div>
  </>;
}
