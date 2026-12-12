import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useEffect, useRef, useState } from 'react';
import './App.css';

type Mode = 'concise' | 'polish';
type Settings = { model: string; history_enabled: boolean; shortcut: string };
type PublicSettings = { settings: Settings; key_configured: boolean; shortcut_error: string | null };
type ClipboardMarker = { sequence: number; owner: string; formats: number[]; digest: string };
type Captured = { text: string; source: string; clipboard_marker: ClipboardMarker | null; ticket: number; editor_baseline: { session: number; revision: number; result_revision: number } | null };
type OperationStart = { ticket: number; clipboard_marker: ClipboardMarker | null };
type Result = { optimized_text: string; questions: string[]; history_id: number | null; history_warning: string | null };
type HistoryItem = { id: number; original: string; result: string; mode: Mode; model: string; created_at: string };
type HistoryPage = { items: HistoryItem[]; next_before: number | null };
type Candidate = { result: Result; mode: Mode };

// 所有错误均以界面提示呈现，不将原文或密钥写入浏览器日志。
function message(error: unknown): string {
  return typeof error === 'string' ? error : '操作失败，请重试';
}

export default function App() {
  const [section, setSection] = useState<'workspace' | 'history' | 'settings'>('workspace');
  const [original, setOriginal] = useState('');
  const [source, setSource] = useState('手动输入');
  const [result, setResult] = useState('');
  const [undoAvailable, setUndoAvailable] = useState(false);
  const [redoAvailable, setRedoAvailable] = useState(false);
  const [questions, setQuestions] = useState<string[]>([]);
  const [mode, setMode] = useState<Mode>('polish');
  const [resultMode, setResultMode] = useState<Mode | null>(null);
  const [historyId, setHistoryId] = useState<number | null>(null);
  const [candidate, setCandidate] = useState<Candidate | null>(null);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const [copying, setCopying] = useState(false);
  const [autoCopying, setAutoCopying] = useState(false);
  const [notice, setNotice] = useState('');
  const [settings, setSettings] = useState<Settings>({ model: '', history_enabled: false, shortcut: 'Ctrl+Alt+Shift+P' });
  const [keyConfigured, setKeyConfigured] = useState(false);
  const [keyInput, setKeyInput] = useState('');
  const [history, setHistory] = useState<HistoryItem[]>([]);
  const [shortcutInput, setShortcutInput] = useState('');
  const requestVersion = useRef(0);
  const activeTicket = useRef<number | null>(null);
  const pendingBegin = useRef<number | null>(null);
  const latestCaptureTicket = useRef(0);
  const editVersion = useRef(0);
  const originalEditVersion = useRef(0);
  const editorSession = useRef<number | null>(null);
  const editorRegistration = useRef<Promise<number> | null>(null);
  const captureStart = useRef<{ ticket: number; originalEdit: number } | null>(null);
  const modeRef = useRef<Mode>(mode);
  const originalRef = useRef(original);
  const resultRef = useRef(result);
  const undoHistory = useRef<string[]>([]);
  const redoHistory = useRef<string[]>([]);
  modeRef.current = mode;
  originalRef.current = original;
  resultRef.current = result;

  // 只同步递增的版本号和会话标识，不把用户文本交给编辑状态接口。
  function ensureEditorSession(): Promise<number> {
    if (!editorRegistration.current) {
      editorRegistration.current = invoke<number>('register_editor').then((session) => {
        if (!Number.isSafeInteger(session) || session <= 0) throw new Error('编辑会话不可用');
        editorSession.current = session;
        return session;
      }).catch((error) => { editorRegistration.current = null; throw error; });
    }
    return editorRegistration.current;
  }

  function syncEditorVersions() {
    const revision = originalEditVersion.current;
    const resultRevision = editVersion.current;
    void ensureEditorSession().then(async (session) => {
      try { await invoke('note_editor_edit', { session, revision, resultRevision }); }
      catch {
        // 只失效出错的会话，避免迟到错误覆盖后来已成功注册的新会话。
        if (editorSession.current === session) { editorSession.current = null; editorRegistration.current = null; }
      }
    }).catch(() => {});
  }

  function markOriginalEdit() { originalEditVersion.current++; syncEditorVersions(); }
  function markResultEdit() { editVersion.current++; syncEditorVersions(); }

  // 只使已确认票据更旧的请求失效，避免迟到通知取消正在启动的新手动请求。
  function supersedeOlderRequest(ticket: number | undefined) {
    if (!Number.isSafeInteger(ticket) || ticket! <= 0) return;
    latestCaptureTicket.current = Math.max(latestCaptureTicket.current, ticket!);
    if (pendingBegin.current !== null || activeTicket.current === null || ticket! <= activeTicket.current) return;
    requestVersion.current++;
    activeTicket.current = null;
    setBusy(false); setAutoCopying(false);
  }

  useEffect(() => { void ensureEditorSession().catch(() => {}); }, []);

  useEffect(() => {
    void invoke<PublicSettings>('get_settings').then((data) => {
      setSettings(data.settings);
      setKeyConfigured(data.key_configured);
      setShortcutInput(data.settings.shortcut);
      if (data.shortcut_error) setNotice(data.shortcut_error);
    }).catch((error) => setNotice(message(error)));
  }, []);

  useEffect(() => {
    let disposed = false;
    // 先订阅事件再读取待处理槽，避免快捷键恰好发生在页面初始化期间。
    const receive = async (ticket?: number) => {
      supersedeOlderRequest(ticket);
      const request = requestVersion.current;
      const originalEdit = originalEditVersion.current;
      const startedBeforeRead = captureStart.current;
      try {
        const captured = await invoke<Captured | null>('take_capture');
        if (!captured || disposed || request !== requestVersion.current) return;
        const started = captureStart.current;
        const captureEdit = started?.ticket === captured.ticket ? started.originalEdit : originalEdit;
        if (started?.ticket === captured.ticket) captureStart.current = null;
        const baseline = captured.editor_baseline;
        const baselineMatches = baseline?.session === editorSession.current && baseline?.revision === originalEditVersion.current;
        // 用户已开始手动编辑时，迟到的采集既不能覆盖输入，也不能自动发送。
        if (originalEdit !== originalEditVersion.current || captureEdit !== originalEditVersion.current) {
          setNotice('已保留手动输入，快捷键采集结果未使用。');
          return;
        }
        if (originalEditVersion.current > 0 && !baselineMatches) {
          // 同步可能延迟或会话已失效，重新同步后允许用户再次触发。
          syncEditorVersions();
          setNotice('无法确认采集期间的编辑状态，已保留手动输入；请重新触发快捷键。');
          return;
        }
        void optimize(captured.text, modeRef.current, captured.clipboard_marker, captured, captureEdit);
      } catch (error) {
        if (captureStart.current === startedBeforeRead) captureStart.current = null;
        if (!disposed && request === requestVersion.current && originalEdit === originalEditVersion.current && (!startedBeforeRead || startedBeforeRead.originalEdit === originalEditVersion.current)) setNotice(message(error));
      }
    };
    let unlisten: (() => void) | undefined;
    let unlistenStart: (() => void) | undefined;
    // 先订阅开始事件，再订阅采集结果并读取待处理槽。
    void listen<number>('promptly-capture-start', (event) => {
      if (!captureStart.current || event.payload > captureStart.current.ticket) {
        supersedeOlderRequest(event.payload);
        captureStart.current = { ticket: event.payload, originalEdit: originalEditVersion.current };
      }
    }).then((stop) => {
      if (disposed) { stop(); return; }
      unlistenStart = stop;
      return listen<number>('promptly-capture', (event) => receive(event?.payload));
    }).then((stop) => {
      if (!stop) return;
      if (disposed) stop();
      else { unlisten = stop; void receive(); }
    }).catch((error) => setNotice(message(error)));
    return () => { disposed = true; unlisten?.(); unlistenStart?.(); };
  }, []);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    // 窗口隐藏时后端已取消请求；同步重置界面，重新打开后不会停留在等待状态。
    void listen('promptly-cancel', () => {
      requestVersion.current++;
      activeTicket.current = null; pendingBegin.current = null;
      setBusy(false);
      setAutoCopying(false);
      setNotice('已取消；已发送的请求无法撤回。');
    }).then((stop) => { if (disposed) stop(); else unlisten = stop; })
      .catch((error) => { if (!disposed) setNotice(message(error)); });
    return () => { disposed = true; unlisten?.(); };
  }, []);

  // 新请求取代旧请求；生成期间发生的编辑不会被迟到结果覆盖。
  async function optimize(input = originalRef.current, chosen = modeRef.current, marker: ClipboardMarker | null = null, capture: Captured | null = null, captureOriginalEdit = originalEditVersion.current) {
    if (!input.trim()) { setNotice('请先输入需要优化的文字'); return; }
    const request = ++requestVersion.current;
    pendingBegin.current = request; activeTicket.current = null;
    const baselineResult = capture?.editor_baseline?.session === editorSession.current ? capture?.editor_baseline?.result_revision : undefined;
    // 快捷键从采集开始计算编辑版本；基准未知时保守保留已有结果。
    const edit = capture && resultRef.current && !Number.isSafeInteger(baselineResult)
      ? -1 : capture && Number.isSafeInteger(baselineResult) ? baselineResult! : editVersion.current;
    const snapshot = input;
    setBusy(true); setAutoCopying(false); setNotice(''); setCandidate(null); setCopied(false);
    try {
      const start = await invoke<OperationStart>('begin_operation', { fromCapture: !!capture, clipboardMarker: marker, captureTicket: capture?.ticket ?? null });
      if (request !== requestVersion.current) return;
      // 启动响应可能迟到；如果更新的快捷键已触发，不再发起旧模型请求。
      if (latestCaptureTicket.current > start.ticket) return;
      pendingBegin.current = null; activeTicket.current = start.ticket;
      if (capture && captureOriginalEdit !== originalEditVersion.current) {
        setNotice('已保留手动输入，快捷键采集结果未使用。');
        return;
      }
      // 票据已通过后端校验后才替换原文，避免过期采集覆盖较新的手动输入。
      if (capture) {
        setOriginal(snapshot); originalRef.current = snapshot;
        setSource(capture.source); setSection('workspace');
      }
      const value = await invoke<Result>('optimize', { ticket: start.ticket, original: snapshot, mode: chosen });
      if (request !== requestVersion.current) return;
      if (edit !== editVersion.current) {
        setCandidate({ result: value, mode: chosen });
        setNotice('已有结果已保留；可选择使用新结果。');
      } else {
        applyResult(value, chosen);
        const displayedVersion = editVersion.current;
        setAutoCopying(true);
        try {
          const copyResult = await invoke<'copied' | 'skipped'>('auto_copy', { ticket: start.ticket, marker: start.clipboard_marker, text: value.optimized_text });
          if (request !== requestVersion.current) return;
          const didCopy = copyResult === 'copied';
          if (editVersion.current === displayedVersion) setCopied(didCopy);
          const copyStatus = didCopy && editVersion.current === displayedVersion ? '已自动复制。' : '剪贴板已变化或无法确认，请手动复制。';
          setNotice(value.history_warning ? `${copyStatus}但${value.history_warning}。` : copyStatus);
        } catch (error) {
          if (request === requestVersion.current) setNotice(`结果已生成，${message(error)}。`);
        } finally {
          if (request === requestVersion.current) setAutoCopying(false);
        }
      }
    } catch (error) {
      if (request === requestVersion.current) setNotice(message(error));
    } finally {
      if (request === requestVersion.current) { pendingBegin.current = null; activeTicket.current = null; setBusy(false); }
    }
  }

  function applyResult(value: Result, chosen: Mode) {
    // 新生成结果是新编辑起点，避免撤销时回到另一条任务的正文。
    resetResultHistory();
    resultRef.current = value.optimized_text;
    setResult(value.optimized_text); setQuestions(value.questions); setResultMode(chosen);
    setHistoryId(value.history_id); setCandidate(null); setCopied(false);
    markResultEdit();
  }

  function resetResultHistory() {
    undoHistory.current = []; redoHistory.current = [];
    setUndoAvailable(false); setRedoAvailable(false);
  }

  function editResult(next: string) {
    if (next === resultRef.current) return;
    // 限制内存中的编辑版本数量，避免大段文本的每次输入无限累积。
    undoHistory.current = [...undoHistory.current.slice(-19), resultRef.current];
    redoHistory.current = [];
    setUndoAvailable(true); setRedoAvailable(false);
    resultRef.current = next; setResult(next); setCopied(false); markResultEdit();
  }

  function moveResultHistory(direction: 'undo' | 'redo') {
    if (autoCopying) return;
    const from = direction === 'undo' ? undoHistory.current : redoHistory.current;
    const to = direction === 'undo' ? redoHistory.current : undoHistory.current;
    const previous = from.pop();
    if (previous === undefined) return;
    to.push(resultRef.current);
    if (to.length > 20) to.shift();
    setUndoAvailable(undoHistory.current.length > 0); setRedoAvailable(redoHistory.current.length > 0);
    resultRef.current = previous; setResult(previous); setCopied(false); markResultEdit();
  }

  async function cancel() {
    const version = ++requestVersion.current;
    activeTicket.current = null; pendingBegin.current = null;
    setBusy(true);
    try { await invoke('cancel_operation'); if (version === requestVersion.current) setNotice('已取消；已发送的请求无法撤回。'); }
    catch (error) { if (version === requestVersion.current) setNotice(message(error)); }
    finally { if (version === requestVersion.current) { setAutoCopying(false); setBusy(false); } }
  }

  async function copy() {
    const version = editVersion.current;
    setCopying(true);
    try {
      const feedback = await invoke<{ history_warning: string | null }>('copy_result', { text: result, historyId });
      if (version !== editVersion.current) {
        setCopied(false);
        setNotice(`已复制此前的正文；当前内容已修改，请再次复制。${feedback.history_warning ? `但${feedback.history_warning}。` : ''}`);
      } else {
        setCopied(true);
        setNotice(feedback.history_warning ? `已复制，但${feedback.history_warning}。` : '已复制优化正文。');
      }
    } catch (error) { setCopied(false); setNotice(message(error)); }
    finally { setCopying(false); }
  }

  async function saveSettings() {
    try {
      const submitted = { ...settings };
      const updated = await invoke<Settings>('save_settings', { model: submitted.model, historyEnabled: submitted.history_enabled });
      setSettings((current) => ({
        ...current,
        model: current.model === submitted.model ? updated.model : current.model,
        history_enabled: current.history_enabled === submitted.history_enabled ? updated.history_enabled : current.history_enabled,
        shortcut: updated.shortcut,
      }));
      setNotice('设置已保存。');
    } catch (error) { setNotice(message(error)); }
  }

  async function saveShortcut() {
    try {
      const submitted = shortcutInput;
      const updated = await invoke<Settings>('save_shortcut', { shortcut: submitted });
      setSettings((current) => ({ ...current, shortcut: updated.shortcut }));
      setShortcutInput((current) => current === submitted ? updated.shortcut : current);
      setNotice('快捷键已更新。');
    } catch (error) { setNotice(message(error)); }
  }

  async function saveKey() {
    const submitted = keyInput;
    try { await invoke('save_key', { key: submitted }); setKeyConfigured(true); setNotice('API Key 已安全保存。'); }
    catch (error) { setNotice(message(error)); }
    finally { setKeyInput((current) => current === submitted ? '' : current); }
  }

  async function deleteKey() {
    try { await invoke('delete_key'); setKeyConfigured(false); setNotice('API Key 已删除。'); }
    catch (error) { setNotice(message(error)); }
  }

  async function showHistory() {
    setSection('history');
    try { setHistory((await invoke<HistoryPage>('list_history')).items); }
    catch (error) { setNotice(message(error)); }
  }

  async function removeHistory(id: number | null) {
    try { await invoke('delete_history', { id }); setHistory((await invoke<HistoryPage>('list_history')).items); setNotice('历史记录已删除。'); }
    catch (error) { setNotice(message(error)); }
  }

  // 切换记录会替换整个工作区，先使旧请求失效，再允许发起新的请求。
  async function openHistory(item: HistoryItem) {
    const version = ++requestVersion.current;
    activeTicket.current = null; pendingBegin.current = null;
    editVersion.current++;
    markOriginalEdit();
    setBusy(true); setCandidate(null); setCopied(false); setNotice('');
    setOriginal(item.original); originalRef.current = item.original;
    resetResultHistory(); resultRef.current = item.result;
    setSource('历史记录'); setResult(item.result); setResultMode(item.mode);
    setMode(item.mode); modeRef.current = item.mode;
    setHistoryId(item.id); setQuestions([]); setSection('workspace');
    try { await invoke('cancel_operation'); }
    catch (error) { if (version === requestVersion.current) setNotice(message(error)); }
    finally { if (version === requestVersion.current) { setAutoCopying(false); setBusy(false); } }
  }

  return <div className="app-shell">
    <aside className="sidebar">
      <div className="brand"><span className="brand-mark">P</span><span>Promptly<small>提示词工作台</small></span></div>
      <nav aria-label="主导航">
        <button className={section === 'workspace' ? 'nav active' : 'nav'} onClick={() => setSection('workspace')}>✦ <span>工作台</span></button>
        <button className={section === 'history' ? 'nav active' : 'nav'} onClick={showHistory}>◷ <span>历史记录</span></button>
        <button className={section === 'settings' ? 'nav active' : 'nav'} onClick={() => setSection('settings')}>⚙ <span>设置</span></button>
      </nav>
      <div className="sidebar-note">本地工作区<span>文本仅在发起优化时发送至 OpenAI。</span></div>
    </aside>
    <main>
      <header><div><p className="eyebrow">PROMPT WORKSPACE</p><h1>{section === 'workspace' ? '让需求表达更清楚' : section === 'history' ? '历史记录' : '设置'}</h1></div><span className="status-dot">{keyConfigured ? '已配置 API Key' : '需要配置 API Key'}</span></header>
      {notice && <div role="status" className="notice">{notice}<button onClick={() => setNotice('')} aria-label="关闭提示">×</button></div>}
      {section === 'workspace' && <>
        <div className="mode-row"><div><strong>优化方式</strong><p>选择适合当前内容的处理方式</p></div><div className="segmented" aria-label="优化方式"><button className={mode === 'concise' ? 'selected' : ''} onClick={() => setMode('concise')}>简洁</button><button className={mode === 'polish' ? 'selected' : ''} onClick={() => setMode('polish')}>润色</button></div></div>
        <div className="editor-grid">
          <section className="editor-card"><div className="card-title"><div><strong>原始需求</strong><span>来源：{source}</span></div><span>{original.length} 字</span></div><textarea aria-label="原始需求" value={original} readOnly={busy} onChange={(event) => { markOriginalEdit(); originalRef.current = event.target.value; setOriginal(event.target.value); setSource('手动输入'); }} placeholder="例如：按快捷键后润色选中的文字，并支持撤销……" /></section>
          <section className="editor-card"><div className="card-title"><div><strong>优化结果</strong><span>{resultMode ? `由${resultMode === 'concise' ? '简洁' : '润色'}模式生成` : '生成后可继续编辑'}</span></div><div><button className="text-button" disabled={!undoAvailable || autoCopying} onClick={() => moveResultHistory('undo')}>撤销</button><button className="text-button" disabled={!redoAvailable || autoCopying} onClick={() => moveResultHistory('redo')}>重做</button><button className="text-button" disabled={!result || copying || autoCopying} onClick={copy}>{copying || autoCopying ? '复制中…' : copied ? '已复制' : '复制'}</button></div></div><textarea aria-label="优化结果" value={result} readOnly={autoCopying} onChange={(event) => editResult(event.target.value)} onKeyDown={(event) => { if (event.nativeEvent.isComposing || event.altKey || !(event.ctrlKey || event.metaKey)) return; const key = event.key.toLowerCase(); if (key === 'z' || key === 'y') { event.preventDefault(); moveResultHistory(key === 'y' || event.shiftKey ? 'redo' : 'undo'); } }} placeholder="优化结果将在这里显示" />{questions.length > 0 && <div className="questions"><strong>待确认</strong>{questions.map((item, index) => <p key={index}>{item}</p>)}</div>}</section>
        </div>
        {candidate && <div className="candidate">新结果已准备好，现有编辑不会被覆盖。<button onClick={() => applyResult(candidate.result, candidate.mode)}>使用新结果</button></div>}
        <div className="action-row"><p>{mode === 'concise' ? '删去冗余，尽量保持原有信息。' : '修正表达和明显错字，不擅自决定需求。'}</p><div>{busy && <button className="secondary" onClick={cancel}>取消</button>}<button className="primary" disabled={busy || !original.trim()} onClick={() => optimize()}>{busy ? '正在优化…' : result ? '重新生成' : '开始优化'} <span>→</span></button></div></div>
        <div className="privacy-note">快捷键 {settings.shortcut}：选区不可读时使用当前剪贴板，内容可能过期，并可能立即发送到 OpenAI；已识别的受保护控件除外，部分控件可能无法识别。取消无法撤回已发送内容，OpenAI 可能按其 API 数据政策保留部分内容。结果满足条件时会自动复制并覆盖剪贴板；状态不明时需手动复制。历史默认关闭。关闭窗口后应用驻留托盘。</div>
      </>}
      {section === 'history' && <section className="panel"><div className="section-heading"><div><h2>本地历史</h2><p>历史记录保存在这台设备，删除不保证安全擦除底层残留。</p></div><button className="secondary" disabled={!history.length} onClick={() => removeHistory(null)}>清空历史</button></div>{history.length === 0 ? <div className="empty">暂无历史记录</div> : history.map((item) => <article className="history-item" key={item.id}><div><strong>{item.mode === 'concise' ? '简洁' : '润色'}</strong><span>{item.created_at} · {item.model}</span></div><p>{item.original}</p><div className="history-actions"><button onClick={() => openHistory(item)}>查看</button><button onClick={() => removeHistory(item.id)}>删除</button></div></article>)}</section>}
      {section === 'settings' && <section className="panel settings"><h2>OpenAI 连接</h2><p>使用你自己的 API Key，保存在 Windows 凭据管理器中。若系统账户启用凭据漫游，Key 可能随账户出现在其他设备。</p><label>API Key <span>{keyConfigured ? '已配置' : '未配置'}</span><input type="password" value={keyInput} onChange={(event) => setKeyInput(event.target.value)} placeholder="输入新的 API Key" autoComplete="off" /></label><div className="inline-actions"><button className="secondary" disabled={!keyInput.trim()} onClick={saveKey}>保存 Key</button><button className="text-button" disabled={!keyConfigured} onClick={deleteKey}>删除 Key</button></div><label>模型<input value={settings.model} onChange={(event) => setSettings({ ...settings, model: event.target.value })} placeholder="输入可用的 OpenAI 模型名称" /></label><label className="toggle"><input type="checkbox" checked={settings.history_enabled} onChange={(event) => setSettings({ ...settings, history_enabled: event.target.checked })} /> 保存本地历史记录</label><p>关闭保存不删除已有记录；本地历史未默认加密。</p><button className="primary" onClick={saveSettings}>保存设置</button><h2 className="subheading">全局快捷键</h2><label>快捷键<input value={shortcutInput} onChange={(event) => setShortcutInput(event.target.value)} placeholder="Ctrl+Alt+Shift+P" /></label><p>选区不可读时使用当前剪贴板；已识别的受保护控件不读取，部分控件可能无法识别。结果满足条件时自动复制，可能覆盖剪贴板。</p><button className="secondary" onClick={saveShortcut}>保存快捷键</button></section>}
    </main>
  </div>;
}
