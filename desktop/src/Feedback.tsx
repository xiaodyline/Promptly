import { useEffect, useId, useRef, useState } from 'react';
import { Icon } from './Icon';
import type { Feedback } from './domain';

/** 每条提示独立计时。编辑后立即清除旧复制反馈，其他错误保留到期。 */
export function Toasts({ value }: { value: Feedback | null }) {
  const [items, setItems] = useState<Feedback[]>([]);
  const seen = useRef(new WeakSet<Feedback>());
  const timers = useRef(new Set<number>());
  useEffect(() => {
    const pending = timers.current;
    return () => { pending.forEach(id => window.clearTimeout(id)); pending.clear(); seen.current = new WeakSet(); };
  }, []);
  useEffect(() => {
    // 切回页面时不重新播放已经消费的消息。
    if (value && seen.current.has(value)) return;
    if (value) seen.current.add(value);
    setItems(old => [...old.filter(item => !item.copy && item.text !== value?.text), ...(value ? [value] : [])].slice(-3));
    if (!value) return;
    const timer = window.setTimeout(() => {
      setItems(old => old.filter(item => item !== value));
      timers.current.delete(timer);
    }, ['error', 'warning'].includes(value.tone) ? 4000 : 2000);
    timers.current.add(timer);
  }, [value]);
  if (!items.length) return null;
  return <div className="toasts" role="status" aria-live="polite">
    {items.map(item => <div key={item.text} className={'toast ' + item.tone}>
      <Icon name={item.tone === 'success' ? 'check' : item.tone === 'info' ? 'info' : 'alert'} size={16} />
      <span>{item.text}</span>
    </div>)}
  </div>;
}

/** 以视口定位帮助，避免卡片边缘和滚动容器裁切。 */
export function Help({ label, children }: { label: string; children: React.ReactNode }) {
  const id = useId();
  const [position, setPosition] = useState<React.CSSProperties>();
  function show(target: HTMLElement) {
    const rect = target.getBoundingClientRect();
    setPosition({ left: Math.max(10, Math.min(rect.left, window.innerWidth - 310)),
      ...(rect.bottom + 180 > window.innerHeight ? { bottom: window.innerHeight - rect.top + 6 } : { top: rect.bottom + 6 }) });
  }
  return <button type="button" aria-label={label} className="help" aria-describedby={position ? id : undefined}
    onMouseEnter={e => show(e.currentTarget)} onFocus={e => show(e.currentTarget)}
    onMouseLeave={e => { if (document.activeElement !== e.currentTarget) setPosition(undefined); }}
    onBlur={() => setPosition(undefined)} onKeyDown={e => { if (e.key === 'Escape') setPosition(undefined); }}>
    <Icon name="info" size={16} />
    {position && <span id={id} role="tooltip" style={position}>{children}</span>}
  </button>;
}
