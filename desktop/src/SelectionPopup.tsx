import { Toasts } from './Feedback';
import { StreamPreview, canRetry, useStreaming } from './Streaming';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { modeLabel, message, type Feedback, type Mode, type Result } from './domain';
import { Icon } from './Icon';
import './styles/selection.css';

type Generated = Delivery & { mode: Mode; version: number; edit?: number };
type Selection = {
  id: number; opacity: number; pinned: boolean; revision: number; maxHeight?: number;
  hidden?: boolean; restored?: number; phase?: 'idle' | 'running' | 'committing';
  mode?: Mode; preview?: string; error?: string; generated?: Generated;
};
type Action = 'pin' | 'unpin' | 'dismiss' | 'settings' | 'cancel';
type Delivery = Result & { copied: boolean; copy_warning?: string };
type Task = Mode | 'copy' | 'cancel';

function delivered(value: Delivery, mode: Mode): Feedback {
  const status = value.copied ? modeLabel(mode) + '完成，已复制到剪贴板' : value.copy_warning ?? '请手动复制';
  return { text: [status, value.history_warning].filter(Boolean).join('。'),
    tone: value.copied && !value.history_warning ? 'success' : 'warning', copy: true };
}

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
  const stream = useStreaming(selection.hidden);
  const [failed, setFailed] = useState<Mode | null>(null);
  const frame = useRef<HTMLDivElement>(null);
  const [pinned, setPinned] = useState(selection.pinned);
  const [result, setResult] = useState<Generated | null>(selection.generated ?? null);
  const [task, setTask] = useState<Task | null>(selection.phase && selection.phase !== 'idle' ? selection.mode ?? null : null);
  const [copied, setCopied] = useState(!!selection.generated?.copied);
  const [notice, setNotice] = useState<Feedback | null>(null);
  const setError = (text:string) => setNotice(text ? {text, tone:'error'} : null);
  const operation = useRef(selection.revision);
  const edit = useRef(selection.generated?.edit ?? 0);
  const busy = useRef(!!task);
  const generating = task === 'concise' || task === 'enhance';
  const [recovering, setRecovering] = useState(!!task);
  const [snapshotText, setSnapshotText] = useState(selection.preview ?? '');
  const shown = recovering ? snapshotText : stream.text;

  // 仅重载后的页面需要临时读取进度。原页面继续消费自己的 Channel，不重复提交。
  useEffect(() => {
    if (!recovering || selection.hidden) return;
    let active = true;
    let timer: number;
    async function update() {
      try {
        const current = await invoke<Selection | null>('selection_snapshot');
        if (!active || !current || current.id !== id || current.revision !== operation.current) return;
        setSnapshotText(current.preview ?? '');
        if (current.phase === 'idle') {
          setResult(current.generated ?? null);
          edit.current = current.generated?.edit ?? 0;
          setCopied(!!current.generated?.copied);
          if (current.error) {
            setError(current.error);
            setFailed(canRetry(current.error) ? current.mode ?? null : null);
          } else if (current.generated) setNotice(delivered(current.generated, current.generated.mode));
          busy.current = false;
          setTask(null);
          setRecovering(false);
          return;
        }
      } catch { /* 恢复途中短暂的 IPC 故障不应清空稿件。 */ }
      if (active) timer = window.setTimeout(update, 200);
    }
    void update();
    return () => { active = false; window.clearTimeout(timer); };
  }, [recovering, selection.hidden, id]);

  // 从托盘找回时，即使原 Toast 已消失也要能知道为何未复制或为何中断。
  useEffect(() => {
    if (selection.hidden || selection.phase !== 'idle' || selection.revision !== operation.current) return;
    if (selection.error) {
      setError(selection.error);
      setFailed(canRetry(selection.error) ? selection.mode ?? null : null);
    } else if (selection.generated && selection.generated.version === selection.revision
        && (selection.generated.copied || selection.generated.copy_warning)) {
      setNotice(delivered(selection.generated, selection.generated.mode));
    }
  }, [selection.restored, selection.hidden]);

  const compact = !result && !task;
  useLayoutEffect(() => {
    if (selection.hidden) return;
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
  }, [id, compact, selection.hidden, selection.restored]);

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

  // 只接受在按钮释放前已经返回的原生凭据，迟到的响应不能补作点击基准。
  const armed = useRef<{button: HTMLButtonElement; kind: string; nonce?: number} | null>(null);
  function activationProps(mode: Mode, retry = false) {
    function arm(button: HTMLButtonElement, kind: string) {
      const pending = { button, kind };
      armed.current = pending;
      void invoke<number | null>('arm_selection', { id, revision: operation.current + 1, kind })
        .then(nonce => {
          if (nonce && armed.current === pending) armed.current.nonce = nonce;
        }).catch(() => {});
    }
    function submit(button: HTMLButtonElement, kind: string) {
      const current = armed.current;
      armed.current = null;
      void run(mode, retry, current?.button === button && current.kind === kind ? current.nonce : undefined);
    }
    return {
      onPointerDown(e: React.PointerEvent<HTMLButtonElement>) {
        if (e.button === 0) arm(e.currentTarget, 'pointer');
      },
      onPointerCancel() { armed.current = null; },
      onBlur() { armed.current = null; },
      onKeyDown(e: React.KeyboardEvent<HTMLButtonElement>) {
        if (e.key !== 'Enter' && e.key !== ' ') return;
        e.preventDefault();
        if (!e.repeat) arm(e.currentTarget, e.key);
      },
      onKeyUp(e: React.KeyboardEvent<HTMLButtonElement>) {
        if (armed.current?.button === e.currentTarget && armed.current.kind === e.key) {
          e.preventDefault();
          submit(e.currentTarget, e.key);
        }
      },
      onClick(e: React.MouseEvent<HTMLButtonElement>) { submit(e.currentTarget, e.detail ? 'pointer' : 'assistive'); },
    };
  }

  async function run(next: Mode | 'copy', retry = false, activation?: number) {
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
          id, version: result.version, edit: edit.current, text: result.optimized_text,
        });
        if (revision !== operation.current) return;
        setCopied(true);
        setNotice({ text: feedback.history_warning ?? '已复制到剪贴板', tone:feedback.history_warning ? 'warning' : 'success', copy:true });
      } else if (next !== 'copy') {
        const preview = stream.begin();
        const value = await invoke<Delivery>('optimize_selection', {
          input: { id, mode: next, revision, ...(activation ? { activation } : {}), ...(retry && { retry }),
            ...(result && { version: result.version, draft: result.optimized_text }) },
          onProgress: preview.channel(),
        });
        if (revision !== operation.current) return;
        preview.finish(value.optimized_text);
        edit.current = 0;
        setCopied(value.copied);
        setResult({ ...value, mode: next, version:revision });
        setNotice(delivered(value, next));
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
    const before = operation.current++;
    stream.reset();
    setRecovering(false);
    setTask('cancel');
    try {
      await invoke('selection_action', { id, action: 'cancel', revision: operation.current });
    } catch (reason) {
      // 提交已赢得竞态时取回后端最终结果，不能把已复制的本轮误报为已取消。
      operation.current = before;
      setError(message(reason));
      setTask(task);
      setRecovering(true);
      return;
    }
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
        <button className="quick" {...activationProps('concise')}><Icon name="concise" size={16} />简洁</button>
        <button className="primary" {...activationProps('enhance')}><Icon name="enhance" size={16} />{modeLabel('enhance')}</button>
        {failed && <button className="retry-stream" {...activationProps(failed, true)}>重试</button>}
        {buttons}
      </div> : <header className="popup-header">
        <img src="/promptly.svg" width="23" height="23" alt="" />
        <strong>Promptly</strong>
        {failed && <button className="retry-stream" {...activationProps(failed, true)}>重试</button>}
        <button aria-label={pinned ? '取消固定' : '固定浮窗'} aria-pressed={pinned}
          title={pinned ? '取消固定' : '固定后保留本次选区'} onClick={() => void act(pinned ? 'unpin' : 'pin')}>
          <Icon name="pin" size={16} />
        </button>
        {buttons}
      </header>}
      {(result || generating || shown) && <div className={'popup-result' + (shown ? ' streaming' : '') + (stream.finishing ? ' settling' : '')}>
        {result && <div className="popup-draft">
        <label htmlFor="popup-result"><Icon name="spark" size={16} />{modeLabel(result.mode)}结果</label>
        <textarea id="popup-result" aria-label="优化结果" readOnly={!!task} rows={3}
          onFocus={stream.skip}
          spellCheck={false} value={result.optimized_text}
          onChange={(event) => {
            stream.skip();
            setFailed(null);
            // 同步只保留本轮内存草稿。序号保护快速输入，编辑本身不保存历史。
            void invoke('note_selection_edit', { id, version: result.version, edit: ++edit.current,
              text: event.target.value }).catch(() => {});
            setResult({ ...result, optimized_text: event.target.value });
            setCopied(false);
            setError('');
          }} />
        {result.questions.length > 0 && <div className="questions" tabIndex={0}>
          <strong>待确认</strong>{result.questions.map((question, index) => <p key={index}>{question}</p>)}
        </div>}
        </div>}
        {shown && <StreamPreview {...stream} text={shown} />}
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
              disabled={!!task || !result?.optimized_text.trim()} {...activationProps(mode)}>
              <Icon name={mode} size={16} />{modeLabel(mode)}
            </button>)}
          {result && <button className={copied ? 'secondary popup-copy copied' : 'primary popup-copy'} title={copied ? '再次复制当前正文' : '复制当前正文'}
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
