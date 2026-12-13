import { Questions, Tip, Toasts } from './Feedback';
import { invoke } from '@tauri-apps/api/core';
import { useMemo, useRef, useState, useLayoutEffect } from 'react';
import { Icon } from './Icon';
import { message, modeLabel, type HistoryItem } from './domain';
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

// 使用本地自然日分组，跨夏令时时不假定每天都等于 24 小时。
function group(value: string) {
  const day = new Date(value.replace(' ', 'T') + (/^\d{4}-\d\d-\d\d /.test(value) ? 'Z' : ''));
  const today = new Date();
  if (day.toDateString() === today.toDateString()) return '今天';
  today.setDate(today.getDate() - 1);
  return day.toDateString() === today.toDateString() ? '昨天' : '更早';
}

/** 纯文本匹配不解释 HTML 和正则元字符，与 SQLite lower 的 ASCII 大小写规则保持一致。 */
function Highlight({text, query}: {text:string; query:string}) {
  const lower = (s:string) => s.replace(/[A-Z]/g, c => c.toLowerCase());
  const needle = lower(query.trim());
  if (!needle) return text;
  const haystack = lower(text);
  const parts = [];
  let start = 0;
  for (let i = haystack.indexOf(needle); i >= 0; i = haystack.indexOf(needle, start)) {
    parts.push(text.slice(start, i), <mark key={i}>{text.slice(i,i+needle.length)}</mark>);
    start = i + needle.length;
  }
  return <>{parts}{text.slice(start)}</>;
}

/** 搜索仅作用于本机原文与结果。清空始终作用于全部历史，确认时明确该范围。 */
export function HistoryView({ enabled, history, ask, onOpen, onSettings }: Props) {
  const { items, query, phase, next, error, deleting, deleteError } = history;
  const [selected, select] = useState<number>();
  const [detail, setDetail] = useState(false);
  const [more, setMore] = useState(false);
  const [copyState, setCopyState] = useState('');
  const [copyError, setCopyError] = useState('');
  const seq = useRef(0);
  const rows = useRef(new Map<number,HTMLButtonElement>());
  const back = useRef<HTMLButtonElement>(null);
  const current = items.find(item => item.id === selected) ?? items[0];
  useLayoutEffect(() => {
    ++seq.current;
    setCopyState('');
    setCopyError('');
    if (!current) setDetail(false);
  }, [current]);
  useLayoutEffect(() => {
    if (detail && back.current?.offsetWidth) back.current.focus();
  }, [detail]);
  // 不传记录编号，历史页的复制不参与工作台编辑保存。
  async function copy(text:string, key:string) {
    const ticket = ++seq.current;
    setCopyError('');
    try {
      await invoke('copy_result', {text, historyId:null});
      if (ticket === seq.current) setCopyState(key);
    } catch (e) {
      if (ticket === seq.current) { setCopyState(''); setCopyError(message(e)); }
    }
  }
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
      <select aria-label="筛选模式" value={history.mode} disabled={deleting} onChange={e => history.setMode(e.target.value)}>
        <option value="">全部模式</option><option value="concise">简洁</option><option value="enhance">增强</option>
      </select>
      <Tip text="仅保存在本机，删除不保证安全擦除底层残留。"><button className="text-button" onClick={onSettings}>
        历史保存{enabled ? '已开启' : '已关闭'}</button></Tip>
      <div className="more" onBlur={e => { if (!e.currentTarget.contains(e.relatedTarget)) setMore(false); }}
        onKeyDown={e => { if (e.key === 'Escape') setMore(false); }}>
        <button aria-label="更多操作" aria-expanded={more} onClick={() => setMore(!more)}>•••</button>
        {more && <button className="secondary destructive" disabled={!history.total || deleting}
          onClick={() => { setMore(false); confirmRemoval(); }}>清空历史</button>}
      </div>
    </div>
    <Toasts value={notice} />
    {copyError && <div role="alert" className="notice error">{copyError}</div>}
    <div className={'archive panel' + (detail ? ' showing' : '') + (!current ? ' empty-list' : '')}>
    <div className="archive-index">
    <div className="history-list" aria-busy={phase === 'initial' || phase === 'more' || deleting}>
      {phase === 'initial' && <div className="empty" role="status">正在读取历史…</div>}
      {phase === 'ready' && !items.length && <div className="empty">
        <div className="empty-icon"><Icon name={(query.trim() || history.mode) ? 'search' : 'history'} size={32} /></div>
        <strong>{(query.trim() || history.mode) ? '没有匹配的记录' : '暂无历史记录'}</strong>
        {(query.trim() || history.mode) ? <button className="text-button" onClick={() => { history.setMode(''); history.search(''); }}>查看全部记录</button> :
          enabled === false && <button className="secondary" onClick={onSettings}>前往设置开启保存</button>}
      </div>}
      {items.map((item,i) => <div key={item.id}>
        {(!i || group(item.created_at) !== group(items[i-1].created_at)) && <h3>{group(item.created_at)}</h3>}
        <div className="archive-row" data-current={current?.id === item.id}>
          <button className="archive-entry" aria-pressed={current?.id === item.id} disabled={deleting}
            ref={node => { if (node) rows.current.set(item.id,node); else rows.current.delete(item.id); }}
            onClick={() => {select(item.id); setDetail(true);}} onDoubleClick={() => onOpen(item)}
            onKeyDown={e => {
              if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
              e.preventDefault();
              const next = items[i+(e.key === 'ArrowDown' ? 1 : -1)];
              if (next) { select(next.id); rows.current.get(next.id)?.focus(); }
            }}>
            <span><Highlight text={item.original} query={query} /></span>
            <small>{modeLabel(item.mode)} · {formatHistoryTime(item.created_at).slice(-5)}</small>
          </button>
          <div className="row-tools">
            <button aria-label={copyState === 'row'+item.id ? '已复制' : '复制结果'} disabled={deleting}
              onClick={() => void copy(item.result,'row'+item.id)}><Icon name={copyState === 'row'+item.id ? 'check':'copy'} size={15}/></button>
            <button className="destructive" aria-label="删除" disabled={deleting} onClick={() => confirmRemoval(item)}><Icon name="trash" size={15}/></button>
          </div>
        </div>
      </div>)}
      {phase === 'failed' && <div className="notice error" role="alert">
        {error}<button onClick={history.reload}>重试</button>
      </div>}
      {next !== null && phase !== 'failed' &&
        <button className="load-more" disabled={phase !== 'ready' || deleting} onClick={history.reload}>
          {phase === 'more' ? '正在加载…' : '加载更多'}
        </button>}
    </div>
    <div className="history-count">{phase === 'ready' && <>{history.mode || query.trim() ? '匹配 '+history.matched+' 条 · ' : ''}共 {history.total} 条</>}</div>
    </div>
    {current && <section className="archive-detail" key={current.id} aria-label="历史详情">
      <button ref={back} className="text-button back" onClick={() => {
        setDetail(false);
        requestAnimationFrame(() => rows.current.get(current.id)?.focus());
      }}>‹ 返回列表</button>
      <div className="history-meta"><strong>{modeLabel(current.mode)}</strong><span>{current.model}</span><time>{formatHistoryTime(current.created_at)}</time></div>
      <div className="detail-body">
        {(['original','result'] as const).map(key => <section key={key}>
          <h2>{key === 'original' ? '原始需求':'优化结果'}
            <button className="text-button" disabled={deleting} onClick={() => void copy(current[key],key)}>
              <Icon name={copyState===key?'check':'copy'} size={15}/>{copyState===key?'已复制':key==='original'?'复制原文':'复制正文'}
            </button>
          </h2>
          <p><Highlight text={current[key]} query={query}/></p>
        </section>)}
        <Questions items={current.questions ?? []}/>
      </div>
      <footer><button className="text-button destructive" disabled={deleting} onClick={() => confirmRemoval(current)}>删除记录</button>
        <button className="primary" disabled={deleting} onClick={() => onOpen(current)}>在工作台打开</button></footer>
    </section>}
    </div>
  </section>;
}
