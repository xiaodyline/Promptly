import { invoke } from '@tauri-apps/api/core';
import { useRef, useState } from 'react';
import { message, type Candidate, type Captured, type Feedback, type HistoryItem, type Mode, type ResultMode, type OperationStart, type Result, type Tone } from './domain';
import { useEditorBridge } from './useEditorBridge';
import { useStreaming, canRetry } from './Streaming';
import type { Provider } from './domain';

/** 在页面间保留本次编辑，分别跟踪已显示的结果和下一次请求使用的原文、模式。 */
export function useWorkspace(onReveal: () => void, onHide: () => void, onHistoryChange: () => void, provider?: Provider) {
  const stream = useStreaming();
  const [failed, setFailed] = useState<{ input: string; mode: Mode; provider?: Provider } | null>(null);
  function clearPreview() {
    stream.reset();
    setFailed(null);
  }
  const [original, setOriginal] = useState('');
  const [source, setSource] = useState('手动输入');
  const [result, setResult] = useState('');
  const [undoAvailable, setUndoAvailable] = useState(false);
  const [redoAvailable, setRedoAvailable] = useState(false);
  const [questions, setQuestions] = useState<string[]>([]);
  const [mode, setMode] = useState<Mode>('enhance');
  const [resultMode, setResultMode] = useState<ResultMode | null>(null);
  const [historyId, setHistoryId] = useState<number | null>(null);
  const [candidate, setCandidate] = useState<Candidate | null>(null);
  const [phase, setPhase] = useState<'idle' | 'generating' | 'canceling' | 'opening'>('idle');
  const busy = phase !== 'idle';
  const [copied, setCopied] = useState(false);
  const [copying, setCopying] = useState(false);
  const [autoCopying, setAutoCopying] = useState(false);
  const [feedback, setFeedback] = useState<Feedback | null>(null);
  const copyVersion = useRef(0);
  const [resultOriginal, setResultOriginal] = useState<string | null>(null);
  const resultRef = useRef('');
  const undoHistory = useRef<string[]>([]);
  const redoHistory = useRef<string[]>([]);
  const {
    requestVersion, activeTicket, pendingBegin, latestCaptureTicket,
    editVersion, originalEditVersion, editorSession, markOriginalEdit, markResultEdit,
  } = useEditorBridge({
    onCapture: (captured, edit) => { void optimize(captured.text, mode, captured, edit); },
    onInterrupt: () => { clearPreview(); invalidateCopy(); setPhase('idle'); setAutoCopying(false); },
    onHide: () => {
      clearPreview();
      onHide();
      if (busy) {
        setPhase('idle');
        setAutoCopying(false);
        if (phase !== 'opening' && !autoCopying) setNotice('已取消，已发送的请求无法撤回。');
      }
      // 空闲时关闭只是隐藏窗口，不应制造取消警告或留下过期的复制进度。
      if (copying) invalidateCopy();
    },
    onNotice: (text) => { onReveal(); setNotice(text, 'warning'); },
  });

  function setNotice(text: string, tone: Tone = 'info', copy = false) {
    setFeedback(text ? { text, tone, copy } : null);
  }

  // 切换任务后只允许新任务更新复制按钮。已提交的系统复制无法靠前端撤回。
  function invalidateCopy() {
    copyVersion.current++;
    setCopying(false);
    setCopied(false);
  }

  // 改动原文时保留另一栏的编辑和归属，仅撤掉本次复制的成功标识。
  function editOriginal(next: string) {
    clearPreview();
    markOriginalEdit();
    setOriginal(next);
    setSource('手动输入');
    invalidateCopy();
    setNotice('');
  }

  // 新请求取代旧请求；生成期间发生的编辑不会被迟到结果覆盖。
  async function optimize(
    input: string, chosen: Mode, capture: Captured | null = null,
    captureOriginalEdit = originalEditVersion.current,
    retry = false,
  ) {
    if (!input.trim()) { setNotice('请先输入需要优化的文字'); return; }
    const request = ++requestVersion.current;
    setFailed(null);
    const preview = stream.begin();
    pendingBegin.current = request; activeTicket.current = null;
    const baselineResult = capture?.editor_baseline?.session === editorSession.current ? capture?.editor_baseline?.result_revision : undefined;
    // 快捷键从采集开始计算编辑版本；基准未知时保守保留已有结果。
    const edit = capture && resultRef.current && !Number.isSafeInteger(baselineResult)
      ? -1 : capture && Number.isSafeInteger(baselineResult) ? baselineResult! : editVersion.current;
    const snapshot = input;
    invalidateCopy();
    setPhase('generating'); setAutoCopying(false); setNotice(''); setCandidate(null);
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
      const value = await invoke<Result>('optimize', {
        ticket: start.ticket, original: snapshot, mode: chosen, onProgress: preview.channel(), ...(retry && { retry }),
      });
      if (value.history_id != null) onHistoryChange();
      if (request !== requestVersion.current) return;
      if (edit !== editVersion.current) {
        stream.reset();
        setCandidate({ result: value, mode: chosen, original: snapshot });
        // 候选本身提供选择和提示，避免重复横幅把选择按钮推到可见区域之外。
        setNotice('');
      } else {
        preview.finish(value.optimized_text);
        applyResult(value, chosen, snapshot);
        await autoCopy(start, value, request);
      }
    } catch (error) {
      if (request === requestVersion.current) {
        stream.reset();
        if (canRetry(error)) setFailed({ input: snapshot, mode: chosen, provider });
        setNotice(message(error), 'error');
      }
    } finally {
      if (request === requestVersion.current) {
        if (activeTicket.current === null) stream.reset();
        pendingBegin.current = null; activeTicket.current = null; setPhase('idle');
      }
    }
  }

  /** 历史写入和剪贴板写入独立反馈，失败时保留正文和两项错误。 */
  async function autoCopy(start: OperationStart, value: Result, request: number) {
    const warning = value.history_warning ? `${value.history_warning}。` : '';
    const displayedVersion = editVersion.current;
    setAutoCopying(true);
    try {
      const outcome = await invoke<'copied' | 'skipped'>('auto_copy', {
        ticket: start.ticket, marker: start.clipboard_marker, text: value.optimized_text,
      });
      if (request !== requestVersion.current || editVersion.current !== displayedVersion) return;
      const success = outcome === 'copied';
      setCopied(success);
      const status = success ? '已自动复制。' : '剪贴板已变化或无法确认，请手动复制。';
      setNotice(status + warning, success && !warning ? 'success' : 'warning', true);
    } catch (error) {
      if (request === requestVersion.current) setNotice(`结果已生成，${message(error)}。${warning}`, 'warning', true);
    } finally {
      if (request === requestVersion.current) setAutoCopying(false);
    }
  }

  function applyResult(value: Result, chosen: Mode, snapshot: string) {
    invalidateCopy();
    setResultOriginal(snapshot);
    // 新生成结果是新编辑起点，避免撤销时回到另一条任务的正文。
    resetResultHistory();
    resultRef.current = value.optimized_text;
    setResult(value.optimized_text); setQuestions(value.questions); setResultMode(chosen);
    setHistoryId(value.history_id); setCandidate(null);
    markResultEdit();
  }

  /** 编辑、撤销、重做都让复制成功提示失效，保留无关的请求错误。 */
  function replaceEditedText(next: string) {
    stream.skip();
    resultRef.current = next;
    setResult(next);
    setCopied(false);
    setFeedback((current) => current?.copy ? null : current);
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
    replaceEditedText(next);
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
    replaceEditedText(previous);
  }

  async function cancel() {
    clearPreview();
    invalidateCopy();
    const version = ++requestVersion.current;
    activeTicket.current = null; pendingBegin.current = null;
    setPhase('canceling');
    try { await invoke('cancel_operation'); if (version === requestVersion.current) setNotice('已取消，已发送的请求无法撤回。'); }
    catch (error) { if (version === requestVersion.current) setNotice(message(error), 'error'); }
    finally { if (version === requestVersion.current) { setAutoCopying(false); setPhase('idle'); } }
  }

  async function copy() {
    stream.skip();
    if (!result.trim() || copying || autoCopying) return;
    const operation = ++copyVersion.current;
    const version = editVersion.current;
    setCopying(true);
    try {
      const feedback = await invoke<{ history_warning: string | null }>('copy_result', { text: result, historyId });
      if (historyId !== null && !feedback.history_warning) onHistoryChange();
      if (operation !== copyVersion.current) return;
      if (version !== editVersion.current) {
        setCopied(false);
        setNotice(`此前正文已复制，当前内容已修改，请再次复制。${feedback.history_warning ?? ''}`, 'warning', true);
      } else {
        setCopied(true);
        if (feedback.history_warning) setNotice(`已复制，但${feedback.history_warning}。`, 'warning', true);
        else setNotice('已复制优化正文。', 'success', true);
      }
    } catch (error) {
      if (operation !== copyVersion.current) return;
      setCopied(false);
      setNotice(message(error), 'error', true);
    } finally {
      if (operation === copyVersion.current) setCopying(false);
    }
  }

  // 切换记录会替换整个工作区，先使旧请求失效，再允许发起新的请求。
  async function openHistory(item: HistoryItem) {
    clearPreview();
    invalidateCopy();
    const version = ++requestVersion.current;
    activeTicket.current = null; pendingBegin.current = null;
    editVersion.current++;
    markOriginalEdit();
    setPhase('opening'); setAutoCopying(false); setCandidate(null); setNotice('');
    setOriginal(item.original); setResultOriginal(item.original);
    resetResultHistory(); resultRef.current = item.result;
    setSource('历史记录'); setResult(item.result); setResultMode(item.mode);
    // 保留原生成标签，仅为下一次提交选择有效模式。
    setMode(item.mode === 'polish' ? 'enhance' : item.mode);
    setHistoryId(item.id); setQuestions(item.questions ?? []); onReveal();
    try { await invoke('cancel_operation'); }
    catch (error) { if (version === requestVersion.current) setNotice(message(error)); }
    finally { if (version === requestVersion.current) { setAutoCopying(false); setPhase('idle'); } }
  }


  function chooseCandidate(useNew: boolean) {
    if (!candidate) return;
    if (useNew) applyResult(candidate.result, candidate.mode, candidate.original);
    setCandidate(null);
    setNotice(candidate.result.history_warning ?? '', 'warning');
  }

  /** 删除历史不清空当前编辑，但不再让后续复制尝试写回已删除的记录。 */
  function detachHistory(id: number | null) {
    setHistoryId((current) => id === null || current === id ? null : current);
    setCandidate((current) => {
      if (!current || (id !== null && current.result.history_id !== id)) return current;
      return { ...current, result: { ...current.result, history_id: null } };
    });
  }

  /** 用户确认后只重置当前工作台。两个编辑版本同时前进，旧采集和撤销不能带回正文。 */
  function reset() {
    if (busy || copying) return;
    clearPreview();
    requestVersion.current++;
    invalidateCopy();
    resetResultHistory();
    editVersion.current++;
    markOriginalEdit();
    setOriginal('');
    setSource('手动输入');
    resultRef.current = '';
    setResult('');
    setResultOriginal(null);
    setResultMode(null);
    setHistoryId(null);
    setCandidate(null);
    setQuestions([]);
    setNotice('');
  }

  function submit() {
    // 事件可能在 React 刷新按钮状态前连发，票据引用同步去重。
    if (busy || !original.trim() || pendingBegin.current !== null || activeTicket.current !== null) return;
    return optimize(original, mode);
  }

  // 显式重试不重新采集剪贴板，也不将已编辑的候选或另一服务的草稿作为输入。
  const retry = failed && failed.provider === provider && failed.input === original ? () => {
    if (!busy && pendingBegin.current === null && activeTicket.current === null) {
      void optimize(failed.input, failed.mode, null, originalEditVersion.current, true);
    }
  } : null;

  const stale = resultOriginal !== null && resultOriginal !== original;
  const canReset = !busy && !copying && !!(original || result || resultMode || candidate || undoAvailable || redoAvailable);
  return {
    original, source, result, stale, questions, mode, resultMode, candidate, stream, retry,
    undoAvailable, redoAvailable, busy, phase, copying, autoCopying, copied, feedback, setNotice,
    editOriginal, editResult, moveResultHistory, chooseCandidate, openHistory,
    setMode, cancel, copy, submit, canReset, reset, detachHistory,
  };
}

export type WorkspaceState = ReturnType<typeof useWorkspace>;
