import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import { message, type HistoryItem, type HistoryPage } from './domain';

type Phase = 'initial' | 'more' | 'ready' | 'failed';

/** 只在历史页可见时查询。退出页面会使查询失效，已经确认的删除仍需等待完成。 */
export function useHistory(visible: boolean, refresh: number, onDeleted: (id: number | null) => void) {
  const [mode, setMode] = useState('');
  const [total, setTotal] = useState(0);
  const [matched, setMatched] = useState(0);
  const [items, setItems] = useState<HistoryItem[]>([]);
  const [query, setQuery] = useState('');
  const [next, setNext] = useState<number | null>(null);
  const [phase, setPhase] = useState<Phase>('initial');
  const [error, setError] = useState('');
  const [deleting, setDeleting] = useState(false);
  const [retryAfterDelete, setRetryAfterDelete] = useState(0);
  const [deleteError, setDeleteError] = useState('');
  const sequence = useRef(0);
  const removing = useRef(false);
  const needsRefresh = useRef(false);

  async function load(keyword: string, beforeId: number | null) {
    const ticket = ++sequence.current;
    setPhase(beforeId === null ? 'initial' : 'more');
    setError('');
    try {
      const page = await invoke<HistoryPage>('list_history', { query: keyword.trim(), beforeId, ...(mode && {mode}) });
      if (ticket !== sequence.current) return;
      setItems((previous) => beforeId === null ? page.items : [...previous, ...page.items]);
      setTotal(page.total ?? page.items.length);
      setMatched(page.matched ?? page.items.length);
      setNext(page.next_before);
      setPhase('ready');
    } catch (failure) {
      if (ticket !== sequence.current) return;
      setError(message(failure));
      setPhase('failed');
    }
  }

  useEffect(() => {
    if (!visible) {
      // 离开后不保留历史内容，但重新进入时必须等待正在执行的删除。
      setQuery('');
      setItems([]);
      setNext(null);
      setPhase('initial');
      setError('');
      setDeleteError('');
      return;
    }
    if (removing.current) {
      needsRefresh.current = true;
      return;
    }
    // 搜索输入短暂防抖，输入期间不能让上一条查询结果闪回。
    setPhase('initial');
    setItems([]);
    setNext(null);
    setError('');
    const timer = window.setTimeout(() => { void load(query, null); }, query.trim() ? 200 : 0);
    return () => {
      window.clearTimeout(timer);
      sequence.current++;
    };
  }, [visible, query, mode, refresh, retryAfterDelete]);

  function search(value: string) {
    if (value === query) return;
    sequence.current++;
    setQuery(value);
    setDeleteError('');
  }

  async function remove(id: number | null) {
    if (removing.current) return;
    removing.current = true;
    sequence.current++;
    setDeleting(true);
    setPhase('ready');
    setError('');
    setDeleteError('');
    try {
      // 清空需要独立的明确指令，不能让丢失的编号默认升级为删除全部。
      await invoke('delete_history', { id, clearAll: id === null });
      // 仅移除目标，不重置已加载的其他页。即使旧请求迟到也不会带回删除项。
      setTotal(v => id === null ? 0 : Math.max(0,v-1));
      setMatched(v => id === null ? 0 : Math.max(0,v-1));
      setItems((previous) => id === null ? [] : previous.filter((item) => item.id !== id));
      if (id === null) {
        setNext(null);
        setQuery('');
      } else if (items.length === 1 && next !== null) {
        needsRefresh.current = true;
      }
      onDeleted(id);
    } catch (failure) {
      setDeleteError(message(failure));
    } finally {
      removing.current = false;
      setDeleting(false);
      if (needsRefresh.current) {
        needsRefresh.current = false;
        setRetryAfterDelete((value) => value + 1);
      }
    }
  }

  return {
    items, query, mode, total, matched, setMode, phase, next, error, deleting, deleteError, search, remove,
    reload: () => load(query, next),
  };
}

export type HistoryState = ReturnType<typeof useHistory>;
