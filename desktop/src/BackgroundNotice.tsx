import { useEffect, useLayoutEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { Icon } from './Icon';

type Status = {
  id: number; revision: number; concise: boolean;
  reason?: 'disabled' | 'changed' | 'unverified' | 'unknown' | 'failed';
  failed: boolean; copied: boolean; history_warning: boolean;
};

/** 仅接收固定状态分类，后台通知窗口不获取原文、生成稿或具体服务端错误。 */
export function BackgroundNotice() {
  const [status, setStatus] = useState<Status | null>(null);
  useEffect(() => {
    let active = true, version = 0;
    async function refresh() {
      const request = ++version;
      const value = await invoke<Status | null>('background_notice').catch(() => null);
      if (active && request === version) setStatus(value);
    }
    const stop = listen('promptly-status-changed', refresh);
    void stop.then(() => { if (active) void refresh(); }).catch(() => {});
    return () => { active = false; void stop.then(fn => fn()).catch(() => {}); };
  }, []);
  useLayoutEffect(() => {
    if (status) void invoke('show_notice', { id: status.id, revision: status.revision }).catch(() => {});
  }, [status]);
  if (!status) return null;
  const mode = status.concise ? '简洁' : '增强';
  const ok = status.copied && !status.history_warning;
  const reason = status.reason && ({
    disabled:'自动复制已关闭', changed:'剪贴板已变化', unverified:'无法确认剪贴板状态',
    unknown:'复制结果未知，剪贴板可能已改变', failed:'复制失败',
  })[status.reason];
  const text = status.failed ? mode + '失败' : mode + (status.copied ? '完成，已复制到剪贴板' : '完成，' + (reason || '未自动复制'));
  return <div role="status" className={'background-notice' + (ok ? '' : ' warning')}>
    <Icon name={ok ? 'check' : 'alert'} size={18} />
    <div>{text}
      {!ok && <small>{status.history_warning ? '历史未保存 · ' : ''}从托盘查看划词任务</small>}
    </div>
  </div>;
}
