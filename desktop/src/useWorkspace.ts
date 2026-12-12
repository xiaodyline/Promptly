import { invoke } from '@tauri-apps/api/core';
import { useRef, useState } from 'react';
import { message, type Candidate, type Captured, type HistoryItem, type Mode, type OperationStart, type Result } from './domain';
import { useEditorBridge } from './useEditorBridge';

/** 在页面间保留本次编辑，分别跟踪已显示的结果和下一次请求使用的原文、模式。 */
export function useWorkspace(onReveal: () => void, onHide: () => void) {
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
  const [resultOriginal, setResultOriginal] = useState<string | null>(null);
  const resultRef = useRef('');
  const undoHistory = useRef<string[]>([]);
  const redoHistory = useRef<string[]>([]);
  const {
    requestVersion, activeTicket, pendingBegin, latestCaptureTicket,
    editVersion, originalEditVersion, editorSession, markOriginalEdit, markResultEdit,
  } = useEditorBridge({
    onCapture: (captured, edit) => { void optimize(captured.text, mode, captured, edit); },
    onInterrupt: () => { setBusy(false); setAutoCopying(false); },
    onHide: () => {
      onHide();
      setBusy(false);
      setAutoCopying(false);
      setNotice('已取消，已发送的请求无法撤回。');
    },
    onNotice: setNotice,
  });

  // 改动原文时保留另一栏的编辑和归属，仅撤掉本次复制的成功标识。
  function editOriginal(next: string) {
    markOriginalEdit();
    setOriginal(next);
    setSource('手动输入');
    setCopied(false);
    setNotice('');
  }

  // 新请求取代旧请求；生成期间发生的编辑不会被迟到结果覆盖。
  async function optimize(input: string, chosen: Mode, capture: Captured | null = null,
    captureOriginalEdit = originalEditVersion.current,) {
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
      const start = await invoke<OperationStart>('begin_operation', { fromCapture: !!capture, clipboardMarker: capture?.clipboard_marker ?? null, captureTicket: capture?.ticket ?? null });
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
        setOriginal(snapshot);
        setSource(capture.source); onReveal();
      }
      const value = await invoke<Result>('optimize', { ticket: start.ticket, original: snapshot, mode: chosen });
      if (request !== requestVersion.current) return;
      if (edit !== editVersion.current) {
        setCandidate({ result: value, mode: chosen, original: snapshot });
        setNotice('已有结果已保留；可选择使用新结果。');
      } else {
        applyResult(value, chosen, snapshot);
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

  function applyResult(value: Result, chosen: Mode, snapshot: string) {
    setResultOriginal(snapshot);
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

  // 切换记录会替换整个工作区，先使旧请求失效，再允许发起新的请求。
  async function openHistory(item: HistoryItem) {
    const version = ++requestVersion.current;
    activeTicket.current = null; pendingBegin.current = null;
    editVersion.current++;
    markOriginalEdit();
    setBusy(true); setCandidate(null); setCopied(false); setNotice('');
    setOriginal(item.original); setResultOriginal(item.original);
    resetResultHistory(); resultRef.current = item.result;
    setSource('历史记录'); setResult(item.result); setResultMode(item.mode);
    setMode(item.mode);
    setHistoryId(item.id); setQuestions(item.questions ?? []); onReveal();
    try { await invoke('cancel_operation'); }
    catch (error) { if (version === requestVersion.current) setNotice(message(error)); }
    finally { if (version === requestVersion.current) { setAutoCopying(false); setBusy(false); } }
  }


  function chooseCandidate(useNew: boolean) {
    if (!candidate) return;
    if (useNew) applyResult(candidate.result, candidate.mode, candidate.original);
    setCandidate(null);
    setNotice(candidate.result.history_warning ?? '');
  }

  const stale = resultOriginal !== null && resultOriginal !== original;
  return {
    original, source, result, stale, questions, mode, resultMode, candidate,
    undoAvailable, redoAvailable, busy, copying, autoCopying, copied, notice, setNotice,
    editOriginal, editResult, moveResultHistory, chooseCandidate, openHistory,
    setMode, cancel, copy, submit: () => optimize(original, mode),
  };
}

export type WorkspaceState = ReturnType<typeof useWorkspace>;
