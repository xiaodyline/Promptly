import { useId, useLayoutEffect, useRef, useState } from 'react';
import { Icon } from './Icon';

type Confirmation = {
  title: string;
  detail: string;
  action: string;
  onConfirm: () => void;
};
export type Ask = (confirmation: Confirmation) => void;

/** 页面切换或窗口隐藏时可统一放弃尚未确认的操作。 */
export function useConfirmation() {
  const [pending, ask] = useState<Confirmation | null>(null);
  const dismiss = () => ask(null);
  const dialog = pending && <ConfirmDialog key={pending.title} request={pending} dismiss={dismiss} />;
  return { ask, dismiss, dialog };
}

/** 使用原生模态框限制键盘焦点，优先聚焦取消，防止回车误删。 */
function ConfirmDialog({ request, dismiss }: { request: Confirmation; dismiss: () => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const label = useId();
  const description = useId();
  useLayoutEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    cancel.current?.focus();
    return () => dialog.close();
  }, [request]);

  function confirm() {
    // 先关闭对话框再执行一次副作用，后续等待由相应页面的按钮表示。
    if (!ref.current?.open) return;
    ref.current.close();
    dismiss();
    request.onConfirm();
  }

  return <dialog ref={ref} className="confirm-dialog" aria-labelledby={label} aria-describedby={description}
    onCancel={(event) => { event.preventDefault(); dismiss(); }}
    onKeyDown={(event) => {
      if (event.key === 'Escape') { event.preventDefault(); dismiss(); }
    }}>
    <h2 id={label}><Icon name="alert" size={20} />{request.title}</h2>
    <p id={description}>{request.detail}</p>
    <div className="inline-actions">
      <button ref={cancel} className="secondary" onClick={dismiss}>取消</button>
      <button className="danger" onClick={confirm}>{request.action}</button>
    </div>
  </dialog>;
}
