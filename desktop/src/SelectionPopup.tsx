import { Toasts } from './Feedback';
import { StreamPreview, canRetry, useStreaming } from './Streaming';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { message, type Feedback, type Mode, type Result } from './domain';
import { Icon } from './Icon';
import './styles/selection.css';

type Selection = { id: number; opacity: number; pinned: boolean; revision: number; maxHeight?: number };
type Action = 'pin' | 'unpin' | 'dismiss' | 'settings' | 'cancel';
type Delivery = Result & { copied: boolean; copy_warning?: string };
const modeLabel = (mode: Mode) => mode === 'enhance' ? '润色' : '简洁';
type Task = Mode | 'copy' | 'cancel';

/** 先监听再读取，覆盖 WebView 初始化期间的划词。旧响应不能复活已关闭的选区。 */
export function SelectionPopup() {
  const [selection, setSelection] = useState<Selection | null>(null);
  useEffect(() => {
    let active = true;
    const subscription = listen<number>('promptly-opacity', ({payload}) => {
      if (active) setSelection(old => old && { ...old, opacity:payload });
    });
    return () => { active = false; void subscription.then(stop => stop()).catch(() => {}); };
  }, []);
  useEffect(() => {
    let disposed = false;
    let revision = 0;
    let unlisten: (() => void) | undefined;
    async function refresh() {
      const current = ++revision;
      try {
        const value = await invoke<Selection | null>('selection_snapshot');
        if (!disposed && current === revision) setSelection(value);
      } catch { /* 临时读取失败保留当前组件，避免丢失编辑稿和撤销栈。 */ }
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

/** 首次只展示操作栏，后续按当前可见编辑稿继续改写。 */
function SelectionCard({ selection }: { selection: Selection }) {
  const { id } = selection;
  const stream = useStreaming();
  const [failed, setFailed] = useState<Mode | null>(null);
  const frame = useRef<HTMLDivElement>(null);
  const [pinned, setPinned] = useState(selection.pinned);
  const [result, setResult] = useState<(Result & { mode: Mode; version: number }) | null>(null);
  const [task, setTask] = useState<Task | null>(null);
  const [copied, setCopied] = useState(false);
  const [notice, setNotice] = useState<Feedback | null>(null);
  const setError = (text:string) => setNotice(text ? {text, tone:'error'} : null);
  const operation = useRef(selection.revision);
  const busy = useRef(false);
  const generating = task === 'concise' || task === 'enhance';

  const compact = !result && !task;
  useLayoutEffect(() => {
    const card = frame.current!;
    let lastHeight = 0;
    function fit() {
      const height = Math.ceil(card.getBoundingClientRect().height);
      if (!height || lastHeight === height) return;
      lastHeight = height;
      // 初次渲染即发出显示请求，隐藏的 WebView 可能暂不派发 ResizeObserver 回调。
      void invoke('fit_selection', { id, height, width: compact ? Math.ceil(card.scrollWidth) : 400 }).catch(() => {});
    }
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(card);
    return () => observer.disconnect();
  }, [id, compact]);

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

  async function run(next: Mode | 'copy', retry = false) {
    if (busy.current || (result && !result.optimized_text.trim())) return;
    busy.current = true;
    stream.skip();
    setFailed(null);
    const revision = ++operation.current;
    setTask(next);
    setCopied(false);
    setError('');
    try {
      if (next === 'copy' && result) {
        const feedback = await invoke<Pick<Result, 'history_warning'>>('copy_selection', {
          id, version: result.version, text: result.optimized_text,
        });
        if (revision !== operation.current) return;
        setCopied(true);
        setNotice({ text: feedback.history_warning ?? '已复制到剪贴板', tone:feedback.history_warning ? 'warning' : 'success', copy:true });
      } else if (next !== 'copy') {
        const preview = stream.begin();
        const value = await invoke<Delivery>('optimize_selection', { id, mode: next, revision,
          onProgress: preview.channel(), ...(retry && { retry }),
          ...(result && { version:result.version, draft:result.optimized_text }) });
        if (revision !== operation.current) return;
        preview.finish(value.optimized_text);
        setResult({ ...value, mode: next, version:revision });
        const status = value.copied ? modeLabel(next) + '完成，已复制到剪贴板' : value.copy_warning ?? '请手动复制';
        setNotice({ text:[status, value.history_warning].filter(Boolean).join('。'),
          tone:value.copied && !value.history_warning ? 'success' : 'warning', copy:true });
      }
    } catch (reason) {
      if (revision === operation.current) {
        stream.reset();
        if (next !== 'copy' && canRetry(reason)) setFailed(next);
        setError(message(reason));
      }
    } finally {
      if (revision === operation.current) { busy.current = false; setTask(null); }
    }
  }

  async function cancel() {
    // 先让迟到的 Promise 失效，后端确认取消后才允许再次提交。
    ++operation.current;
    stream.reset();
    setTask('cancel');
    await act('cancel');
    busy.current = false;
    setTask(null);
  }

  const buttons = <>
    <button aria-label="划词设置" title="划词设置" onClick={() => void act('settings')}><Icon name="settings" size={16} /></button>
    <button aria-label="关闭浮窗" title="关闭 (Esc)" onClick={() => void act('dismiss')}><Icon name="close" size={17} /></button>
  </>;
  return <div className={compact ? 'popup-frame compact' : 'popup-frame'} ref={frame}
    style={{ maxHeight: selection.maxHeight ?? 440 }}>
    <section className="selection-card" aria-label="划词浮窗" style={{ backgroundColor: 'rgb(255 255 255 / ' + (selection.opacity ?? 95) + '%)' }}>
      {compact ? <div className="compact-actions">
        <img src="/promptly.svg" width="22" height="22" alt="" />
        <button className="quick" onClick={() => void run('concise')}><Icon name="concise" size={16} />简洁</button>
        <button className="primary" onClick={() => void run('enhance')}><Icon name="enhance" size={16} />润色</button>
        {failed && <button className="retry-stream" onClick={() => void run(failed, true)}>重试</button>}
        {buttons}
      </div> : <header className="popup-header">
        <img src="/promptly.svg" width="23" height="23" alt="" />
        <strong>Promptly</strong>
        {failed && <button className="retry-stream" onClick={() => void run(failed, true)}>重试</button>}
        <button aria-label={pinned ? '取消固定' : '固定浮窗'} aria-pressed={pinned}
          title={pinned ? '取消固定' : '固定后保留本次选区'} onClick={() => void act(pinned ? 'unpin' : 'pin')}>
          <Icon name="pin" size={16} />
        </button>
        {buttons}
      </header>}
      {(result || generating || stream.text) && <div className={'popup-result' + (stream.text ? ' streaming' : '') + (stream.finishing ? ' settling' : '')}>
        {result && <div className="popup-draft">
        <label htmlFor="popup-result"><Icon name="spark" size={16} />{modeLabel(result.mode)}结果</label>
        <textarea id="popup-result" aria-label="优化结果" readOnly={!!task} rows={3}
          onFocus={stream.skip}
          spellCheck={false} value={result.optimized_text}
          onChange={(event) => {
            stream.skip();
            setFailed(null);
            setResult({ ...result, optimized_text: event.target.value });
            setCopied(false);
            setError('');
          }} />
        {result.questions.length > 0 && <div className="questions" tabIndex={0}>
          <strong>待确认</strong>{result.questions.map((question, index) => <p key={index}>{question}</p>)}
        </div>}
        </div>}
        {stream.text && <StreamPreview {...stream} />}
      </div>}
      {!compact && <footer className="popup-footer">
        {generating || task === 'cancel' ? <>
          <span className="popup-pending" role="status">{stream.loading && <Icon name="loader" size={16} />}
            {task === 'cancel' ? '正在取消…' : stream.waiting || '正在' + modeLabel(task) + '…'}
          </span>
          <button className="secondary" onClick={cancel} disabled={task === 'cancel'}>取消</button>
        </> : <>
          {(['concise','enhance'] as const).map(mode =>
            <button key={mode} className="popup-retry" title="使用当前正文继续改写"
              disabled={!!task || !result?.optimized_text.trim()} onClick={() => void run(mode)}>
              <Icon name={mode} size={16} />{mode === 'enhance' ? '重新润色' : '简洁'}
            </button>)}
          {result && <button className={copied ? 'secondary popup-copy copied' : 'primary popup-copy'}
            onClick={() => void run('copy')} disabled={!!task || !result.optimized_text.trim()}>
            <Icon name={task === 'copy' ? 'loader' : copied ? 'check' : 'copy'} size={15} />
            {task === 'copy' ? '复制中…' : copied ? '已复制' : '复制'}
          </button>}
        </>}
      </footer>}
      <Toasts value={notice} />
    </section>
  </div>;
}
