import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { message, modeLabel, type Mode, type Result } from './domain';
import { Icon } from './Icon';
import './styles/selection.css';

type Selection = { id: number; text: string; pinned: boolean; revision: number };
type Action = 'pin' | 'unpin' | 'dismiss' | 'settings' | 'cancel';
type Task = Mode | 'copy' | 'cancel';

/** 先监听再读取，覆盖 WebView 初始化期间的划词。旧响应不能复活已关闭的选区。 */
export function SelectionPopup() {
  const [selection, setSelection] = useState<Selection | null>(null);
  useEffect(() => {
    let disposed = false;
    let revision = 0;
    let unlisten: (() => void) | undefined;
    async function refresh() {
      const current = ++revision;
      try {
        const value = await invoke<Selection | null>('selection_snapshot');
        if (!disposed && current === revision) setSelection(value);
      } catch {
        if (!disposed && current === revision) setSelection(null);
      }
    }
    void listen('promptly-selection-changed', refresh).then((stop) => {
      if (disposed) { stop(); return; }
      unlisten = stop;
      void refresh();
    }).catch(() => { if (!disposed) setSelection(null); });
    return () => { disposed = true; unlisten?.(); };
  }, []);

  // 一次选区对应一套独立的编辑、复制和取消状态，重复选中相同文字也不复用结果。
  return selection && <SelectionCard key={selection.id} selection={selection} />;
}

/** 小窗只展示本次选区。生成和复制都必须由用户点击，模式按钮始终基于原文重试。 */
function SelectionCard({ selection }: { selection: Selection }) {
  const { id, text } = selection;
  const frame = useRef<HTMLDivElement>(null);
  const preview = useRef<HTMLParagraphElement>(null);
  const [expandable, setExpandable] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [pinned, setPinned] = useState(selection.pinned);
  const [result, setResult] = useState<(Result & { mode: Mode }) | null>(null);
  const [task, setTask] = useState<Task | null>(null);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState('');
  const operation = useRef(selection.revision);
  const busy = useRef(false);
  const generating = task === 'concise' || task === 'polish';

  useLayoutEffect(() => {
    const card = frame.current!;
    const source = preview.current!;
    let lastHeight = 0;
    function fit() {
      if (!source.classList.contains('expanded')) {
        setExpandable(source.scrollHeight > source.clientHeight + 1);
      }
      const height = Math.ceil(card.getBoundingClientRect().height);
      if (!height || lastHeight === height) return;
      lastHeight = height;
      // 初次渲染即发出显示请求，隐藏的 WebView 可能暂不派发 ResizeObserver 回调。
      void invoke('fit_selection', { id, height }).catch(() => {});
    }
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(card);
    return () => observer.disconnect();
  }, [id]);

  async function act(action: Action) {
    try {
      await invoke('selection_action', { id, action, ...(action === 'cancel' && { revision: operation.current }) });
      if (action === 'pin' || action === 'unpin') setPinned(action === 'pin');
    } catch (reason) { setError(message(reason)); }
  }

  useEffect(() => {
    // 用户点击浮窗获得焦点后也支持 Escape。未激活状态由 Windows 观察循环处理。
    function onKey(event: KeyboardEvent) {
      if (event.key === 'Escape' && !event.isComposing && event.keyCode !== 229 && !event.repeat) void act('dismiss');
    }
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [id]);

  async function run(next: Mode | 'copy') {
    if (busy.current || (next === 'copy' && !result?.optimized_text.trim())) return;
    busy.current = true;
    const revision = ++operation.current;
    setTask(next);
    setCopied(false);
    setError('');
    try {
      if (next === 'copy' && result) {
        const feedback = await invoke<Pick<Result, 'history_warning'>>('copy_selection', {
          id, text: result.optimized_text,
        });
        if (revision !== operation.current) return;
        setCopied(true);
        if (feedback.history_warning) setError(feedback.history_warning);
      } else if (next !== 'copy') {
        const value = await invoke<Result>('optimize_selection', { id, mode: next, revision });
        if (revision !== operation.current) return;
        setResult({ ...value, mode: next });
      }
    } catch (reason) {
      if (revision === operation.current) setError(message(reason));
    } finally {
      if (revision === operation.current) { busy.current = false; setTask(null); }
    }
  }

  async function cancel() {
    // 先让迟到的 Promise 失效，后端确认取消后才允许再次提交。
    ++operation.current;
    setTask('cancel');
    await act('cancel');
    busy.current = false;
    setTask(null);
  }

  return <div className="popup-frame" ref={frame}>
    <section className="selection-card" aria-label="划词浮窗">
      <header className="popup-header">
        <img src="/promptly.svg" width="23" height="23" alt="" />
        <strong>Promptly</strong>
        <span className="popup-count">选区 · {text.length.toLocaleString()} 字</span>
        <button aria-label={pinned ? '取消固定' : '固定浮窗'} aria-pressed={pinned}
          title={pinned ? '取消固定' : '固定后保留本次选区'} onClick={() => void act(pinned ? 'unpin' : 'pin')}>
          <Icon name="pin" size={16} />
        </button>
        <button aria-label="划词设置" title="划词设置" onClick={() => void act('settings')}><Icon name="settings" size={16} /></button>
        <button aria-label="关闭浮窗" title="关闭 (Esc)" onClick={() => void act('dismiss')}><Icon name="close" size={17} /></button>
      </header>
      <div className="popup-source">
        <p ref={preview} className={expanded ? 'expanded' : ''} tabIndex={expanded ? 0 : undefined}>{text}</p>
        {expandable && <button aria-label={expanded ? '收起原文' : '展开原文'} aria-expanded={expanded}
          title={expanded ? '收起原文' : '展开原文'} onClick={() => setExpanded(!expanded)}>
          <Icon name="down" size={15} />
        </button>}
      </div>
      {result && <div className="popup-result">
        <label htmlFor="popup-result"><Icon name="spark" size={16} />{modeLabel(result.mode)}结果</label>
        <textarea id="popup-result" aria-label="优化结果" readOnly={!!task} rows={3}
          spellCheck={false} value={result.optimized_text}
          onChange={(event) => {
            setResult({ ...result, optimized_text: event.target.value });
            setCopied(false);
            setError('');
          }} />
        {result.questions.length > 0 && <div className="questions" tabIndex={0}>
          <strong>待确认</strong>{result.questions.map((question, index) => <p key={index}>{question}</p>)}
        </div>}
      </div>}
      {result?.history_warning && <p className="popup-warning" role="status">{result.history_warning}</p>}
      {error && <p className="popup-error" role="alert"><Icon name="alert" size={15} />{error}</p>}
      <footer className="popup-footer">
        {generating || task === 'cancel' ? <>
          <span className="popup-pending" role="status"><Icon name="loader" size={16} />
            {task === 'cancel' ? '正在取消…' : '正在' + modeLabel(task) + '…'}
          </span>
          <button className="secondary" onClick={cancel} disabled={task === 'cancel'}>取消</button>
        </> : <>
          {!result && <span className="popup-privacy"><Icon name="lock" size={13} />点击后发送至 OpenAI</span>}
          {(['concise', 'polish'] as const).map((mode) =>
            <button key={mode} className={result ? 'popup-retry' : mode === 'polish' ? 'primary' : 'secondary'}
              title={result ? '用原文重新' + modeLabel(mode) : '发送至 OpenAI 进行' + modeLabel(mode)}
              disabled={!!task} onClick={() => void run(mode)}>
              <Icon name={mode} size={16} />{modeLabel(mode)}
            </button>)}
          {result && <button className={copied ? 'secondary popup-copy copied' : 'primary popup-copy'}
            onClick={() => void run('copy')} disabled={!!task || !result.optimized_text.trim()}>
            <Icon name={task === 'copy' ? 'loader' : copied ? 'check' : 'copy'} size={15} />
            {task === 'copy' ? '复制中…' : copied ? '已复制' : '复制'}
          </button>}
        </>}
      </footer>
    </section>
  </div>;
}
