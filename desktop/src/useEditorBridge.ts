import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useEffect, useEffectEvent, useRef } from 'react';
import { type Captured, message } from './domain';

type EditorEvents = {
  onCapture: (capture: Captured, edit: number) => void;
  onInterrupt: () => void;
  onHide: () => void;
  onNotice: (text: string) => void;
};

/**
 * 在应用存活期间订阅一次 Tauri 事件。版本号随页面切换保留，
 * 事件回调读取最近一次提交的编辑状态，避免每次输入都重新订阅和消费采集槽。
 */
export function useEditorBridge(events: EditorEvents) {
  const receiveCapture = useEffectEvent(events.onCapture);
  const interrupted = useEffectEvent(events.onInterrupt);
  const hidden = useEffectEvent(events.onHide);
  const setNotice = useEffectEvent(events.onNotice);
  const requestVersion = useRef(0);
  const activeTicket = useRef<number | null>(null);
  const pendingBegin = useRef<number | null>(null);
  const latestCaptureTicket = useRef(0);
  const editVersion = useRef(0);
  const originalEditVersion = useRef(0);
  const editorSession = useRef<number | null>(null);
  const editorRegistration = useRef<Promise<number> | null>(null);
  const captureStart = useRef<{ ticket: number; originalEdit: number } | null>(null);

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
    if (ticket === undefined || !Number.isSafeInteger(ticket) || ticket <= 0) return;
    latestCaptureTicket.current = Math.max(latestCaptureTicket.current, ticket);
    if (pendingBegin.current !== null || activeTicket.current === null || ticket <= activeTicket.current) return;
    requestVersion.current++;
    activeTicket.current = null;
    interrupted();
  }

  useEffect(() => { void ensureEditorSession().catch(() => {}); }, []);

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
        receiveCapture(captured, captureEdit);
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
    }).catch((error) => { if (!disposed) setNotice(message(error)); });
    return () => { disposed = true; unlisten?.(); unlistenStart?.(); };
  }, []);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    // 窗口隐藏时后端已取消请求；同步重置界面，重新打开后不会停留在等待状态。
    void listen('promptly-cancel', () => {
      requestVersion.current++;
      activeTicket.current = null; pendingBegin.current = null;
      captureStart.current = null;
      hidden();
    }).then((stop) => { if (disposed) stop(); else unlisten = stop; })
      .catch((error) => { if (!disposed) setNotice(message(error)); });
    return () => { disposed = true; unlisten?.(); };
  }, []);


  return {
    requestVersion, activeTicket, pendingBegin, latestCaptureTicket,
    editVersion, originalEditVersion, editorSession, markOriginalEdit, markResultEdit,
  };
}
