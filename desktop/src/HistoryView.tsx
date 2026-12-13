import { Help, Toasts } from './Feedback';
import { useMemo } from 'react';
import { Icon } from './Icon';
import { modeLabel, type HistoryItem } from './domain';
import type { HistoryState } from './useHistory';
import type { Ask } from './ConfirmDialog';

type Props = {
  enabled?: boolean;
  history: HistoryState;
  ask: Ask;
  onOpen: (item: HistoryItem) => void;
  onSettings: () => void;
};

const localDate = new Intl.DateTimeFormat('zh-CN', {
  year: 'numeric', month: '2-digit', day: '2-digit',
  hour: '2-digit', minute: '2-digit', hourCycle: 'h23',
});

/** SQLite 的 datetime('now') 不带时区标记，按 UTC 解释后再显示为设备本地时间。 */
export function formatHistoryTime(value: string) {
  const timestamp = /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/.test(value)
    ? value.replace(' ', 'T') + 'Z' : value;
  const date = new Date(timestamp);
  return Number.isNaN(date.valueOf()) ? value : localDate.format(date);
}

/** 搜索仅作用于本机原文与结果。清空始终作用于全部历史，确认时明确该范围。 */
export function HistoryView({ enabled, history, ask, onOpen, onSettings }: Props) {
  const { items, query, phase, next, error, deleting, deleteError } = history;
  const notice = useMemo(() => deleteError ? { tone: 'error' as const, text: deleteError } : null, [deleteError]);

  function confirmRemoval(item?: HistoryItem) {
    ask({
      title: item ? '删除这条历史记录？' : '清空全部历史记录？',
      detail: item ? `将删除“${item.original.slice(0, 60)}${item.original.length > 60 ? '…' : ''}”及对应结果，操作无法撤销。`
        : '所有历史记录都将删除，包括未加载的记录和当前搜索未显示的记录。操作无法撤销。',
      action: item ? '确认删除' : '确认清空',
      onConfirm: () => { void history.remove(item?.id ?? null); },
    });
  }

  return <section className="history-view">
    <div className="history-toolbar">
      <div className="search">
        <Icon name="search" />
        <input type="search" aria-label="搜索历史记录" placeholder="搜索原文或优化结果" value={query}
          disabled={deleting} onChange={(event) => history.search(event.target.value)} />
        {query && <button aria-label="清除搜索" disabled={deleting} onClick={() => history.search('')}><Icon name="close" size={16} /></button>}
      </div>
      <button className="secondary destructive" disabled={!items.length || deleting} onClick={() => confirmRemoval()}>
        <Icon name="trash" size={16} />清空历史
      </button>
    </div>
    <div className="history-info">
      <Help label="历史存储说明">仅保存在本机，删除不保证安全擦除底层残留。</Help>
      {enabled !== undefined && <button className="text-button" onClick={onSettings}>
        {enabled ? '历史保存已开启' : '历史保存已关闭'}
      </button>}
    </div>
    <Toasts value={notice} />
    <div className="history-list panel" aria-busy={phase === 'initial' || phase === 'more' || deleting}>
      {phase === 'initial' && <div className="empty" role="status">正在读取历史…</div>}
      {phase === 'ready' && !items.length && <div className="empty">
        <div className="empty-icon"><Icon name={query.trim() ? 'search' : 'history'} size={32} /></div>
        <strong>{query.trim() ? '没有匹配的记录' : '暂无历史记录'}</strong>
        {query.trim() ? <button className="text-button" onClick={() => history.search('')}>查看全部记录</button> :
          enabled === false && <button className="secondary" onClick={onSettings}>前往设置开启保存</button>}
      </div>}
      {items.map((item) => <article className="history-item" key={item.id}>
        <div className="history-body">
          <div className="history-meta">
            <strong><Icon name={item.mode === 'polish' ? 'enhance' : item.mode} size={14} />{modeLabel(item.mode)}</strong>
            <span>{item.model}</span>
            <time>{formatHistoryTime(item.created_at)}</time>
          </div>
          <p className="history-original" id={`original-${item.id}`}>{item.original}</p>
          <p className="history-output">{item.result}</p>
        </div>
        <div className="history-actions">
          <button className="secondary" aria-describedby={`original-${item.id}`} disabled={deleting}
            onClick={() => onOpen(item)}>查看</button>
          <button className="text-button destructive" aria-describedby={`original-${item.id}`} disabled={deleting}
            onClick={() => confirmRemoval(item)} aria-label="删除" title="删除"><Icon name="trash" size={17} /></button>
        </div>
      </article>)}
      {phase === 'failed' && <div className="notice error" role="alert">
        {error}<button onClick={history.reload}>重试</button>
      </div>}
      {next !== null && phase !== 'failed' &&
        <button className="load-more" disabled={phase !== 'ready' || deleting} onClick={history.reload}>
          {phase === 'more' ? '正在加载…' : '加载更多'}
        </button>}
    </div>
  </section>;
}
