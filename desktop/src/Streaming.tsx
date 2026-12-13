import { Channel } from '@tauri-apps/api/core';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import './styles/streaming.css';

export type Delta = { seq: number; text: string };

/** 仅传输中断、超时和未完成允许直接重试，配置问题需用户先修正。 */
export function canRetry(error: unknown) {
  return typeof error === 'string' && /响应中断|请求超时|响应未完成|网络请求失败/.test(error);
}
type Display = { text: string; waiting: string; finishing: boolean; loading: boolean };
const empty: Display = { text: '', waiting: '', finishing: false, loading: false };
const segmenter = new Intl.Segmenter('zh', { granularity: 'grapheme' });

/** 每轮独占缓冲和时钟。完整正文通过原命令交付，显示进度永远不决定是否可复制。 */
export function playback(paint: (view: Display) => void, reduced: boolean) {
  let active = true, ended = false, next = 0, displayed = '', pending = '';
  let frame: number | undefined;
  let deadline = 0, steps = 0, fadeUntil = 0;
  const timers = new Set<number>();
  function later(fn: () => void, ms: number) {
    const id = window.setTimeout(() => {
      timers.delete(id);
      if (active) fn();
    }, ms);
    timers.add(id);
    return id;
  }

  function dispose() {
    active = false;
    if (frame !== undefined) window.cancelAnimationFrame(frame);
    for (const timer of timers) window.clearTimeout(timer);
    timers.clear();
  }
  function stop() {
    if (!active) return;
    dispose();
    paint(empty);
  }
  // 短请求直接反馈按钮状态，避免加载动画一闪而过。
  for (const [ms, waiting] of [[300, '正在生成…'], [3000, '正在处理中…'], [8000, '响应较慢，请稍候']] as const) {
    later(() => {
      if (!ended && !displayed && !pending) paint({ ...empty, waiting, loading: true });
    }, ms);
  }

  // 按实际绘制时机推进，避免页面繁忙时多个定时器在一次绘制前用完所有分段。
  // 后台可能不再收到绘制回调，完成和取消始终走各自的独立路径。
  function scheduleFrame() {
    const due = performance.now() + 30;
    function advance() {
      if (!active) return;
      if (performance.now() < due) frame = window.requestAnimationFrame(advance);
      else draw();
    }
    frame = window.requestAnimationFrame(advance);
  }

  function draw() {
    frame = undefined;
    if (!pending) { if (ended) stop(); return; }
    if (ended && performance.now() >= deadline) { stop(); return; }
    // 只切分积压的后缀，按字素分段，避免切断 emoji。突发长文按比例追赶，末尾不逐字播放。
    const units = reduced ? [] : Array.from(segmenter.segment(pending), part => part.segment);
    // 每批最多四帧，长文压到三帧。固定剩余帧数可避免每帧只展示余量的三分之一造成拖尾。
    if (steps === 0) steps = displayed.length + pending.length > 200 ? 3 : 4;
    const count = units.length <= 20 ? units.length : Math.max(10, Math.ceil(units.length / steps));
    const part = reduced ? pending : units.slice(0, count).join('');
    pending = pending.slice(part.length);
    steps = pending ? steps - 1 : 0;
    fadeUntil = !displayed && units.length <= 20 ? performance.now() + 120 : 0;
    displayed += part;
    if (ended && !pending && (reduced || displayed.length > part.length)) { stop(); return; }
    paint({ ...empty, text: displayed, finishing: ended });
    if (ended && !pending) later(stop, 120);
    else if (!reduced) scheduleFrame();
  }

  function receive(delta: Delta) {
    if (!active || ended || delta.seq !== next || !delta.text) return;
    next++;
    // 大量新文本抵达时重新分配展示量，避免恰逢上一批末帧时一口气贴出整段。
    if (delta.text.length > 20 && delta.text.length > pending.length) steps = 0;
    pending += delta.text;
    if (frame === undefined) draw();
  }
  return {
    channel: () => new Channel<Delta>(receive),
    receive,
    finish(text: string) {
      if (!active || ended) return;
      ended = true;
      if (reduced || !text.startsWith(displayed)) { stop(); return; }
      if (displayed === text) {
        // 短句与终态同批抵达时保留正在进行的淡入，不重新播放或拦住完整稿的交互。
        const remaining = fadeUntil - performance.now();
        if (remaining <= 0) { stop(); return; }
        if (frame !== undefined) window.cancelAnimationFrame(frame);
        paint({ ...empty, text, finishing: true });
        later(stop, remaining);
        return;
      }
      // 若末帧先于排队的 IPC 片段抵达，改用校验过的全文，仅补齐尚未展示的后缀。
      deadline = performance.now() + 150;
      const rest = text.slice(displayed.length);
      // 按原节奏下一帧就能追平时，直接交给完整编辑稿。只有此前未收到的长后缀才需要重新分段。
      if (steps === 1 && pending === rest) { stop(); return; }
      pending = rest;
      if (steps < 2 && pending.length > 20) steps = 3;
      later(stop, 150);
      // 终态与首片可能落在同一事件循环。沿用已经排好的下一帧，避免一次渲染吞掉前两段。
      if (frame !== undefined && displayed) paint({ ...empty, text: displayed, finishing: true });
      else draw();
    },
    skip() { if (ended) stop(); },
    dispose,
  };
}

/** 两个窗口共享展示规则，各自保持当前请求和取消状态。 */
export function useStreaming(hidden = false) {
  const [view, paint] = useState<Display>(empty);
  const current = useRef<ReturnType<typeof playback> | null>(null);
  const suspended = useRef(hidden);
  const latest = useRef(empty);
  useLayoutEffect(() => {
    suspended.current = hidden;
    if (!hidden) paint(latest.current);
  }, [hidden]);
  useEffect(() => () => current.current?.dispose(), []);
  function reset() {
    current.current?.dispose();
    current.current = null;
    latest.current = empty;
    paint(empty);
  }
  function begin() {
    reset();
    const reduced = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false;
    current.current = playback(next => {
      latest.current = next;
      if (!suspended.current) paint(next);
    }, reduced);
    return current.current;
  }
  return { ...view, begin, reset, skip: () => current.current?.skip() };
}

/** 只读预览没有表单值。用户向上阅读时保持其位置，回到底部才继续跟随。 */
export function StreamPreview({ text, finishing, skip }: Pick<Display, 'text' | 'finishing'> & { skip: () => void }) {
  const panel = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  useLayoutEffect(() => {
    if (panel.current && follow.current) panel.current.scrollTop = panel.current.scrollHeight;
  }, [text]);
  return <div ref={panel} className={'stream-preview' + (finishing ? ' finishing' : '')}
    aria-label="正文预览" aria-live="off" role="region" tabIndex={0} draggable={false}
    onScroll={({ currentTarget: element }) => {
      follow.current = element.scrollHeight - element.clientHeight - element.scrollTop <= 3;
    }}
    onCopy={event => event.preventDefault()} onDragStart={event => event.preventDefault()}
    onContextMenu={event => event.preventDefault()} onPointerDown={event => {
      if (!finishing) return;
      // 点击已完成的收尾层直接进入编辑，不要求用户再点一次。
      const editor = event.currentTarget.parentElement?.querySelector('textarea');
      skip();
      if (editor) { event.preventDefault(); editor.focus(); }
    }}
    onKeyDown={event => {
      if ((event.ctrlKey || event.metaKey) && ['a', 'c', 'x'].includes(event.key.toLowerCase())) event.preventDefault();
      if (finishing) skip();
    }}>{text}</div>;
}
