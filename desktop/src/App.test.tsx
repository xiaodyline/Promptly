import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App';

const calls = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: calls.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: calls.listen }));

type Deferred<T> = { promise: Promise<T>; resolve: (value: T) => void };
function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

const initial = { settings: { model: 'test-model', history_enabled: false, shortcut: 'Ctrl+Alt+Shift+P' }, key_configured: true, shortcut_error: null };
const result = (text: string) => ({ optimized_text: text, questions: [], history_id: null, history_warning: null });

beforeEach(() => {
  calls.invoke.mockReset();
  calls.listen.mockReset().mockResolvedValue(() => {});
  calls.invoke.mockImplementation((command: string) => {
    if (command === 'get_settings') return Promise.resolve(initial);
    if (command === 'take_capture') return Promise.resolve(null);
    if (command === 'begin_operation') return Promise.resolve({ ticket: 1, clipboard_marker: null });
    if (command === 'auto_copy') return Promise.resolve('skipped');
    if (command === 'cancel_operation') return Promise.resolve();
    return Promise.reject(`未模拟的命令: ${command}`);
  });
});
afterEach(cleanup);

describe('优化工作区', () => {
  it('生成时保留原文，并在无法安全自动复制时提示手动复制', async () => {
    calls.invoke.mockImplementation((command: string) => command === 'optimize' ? Promise.resolve(result('清晰的需求')) :
      command === 'get_settings' ? Promise.resolve(initial) : command === 'take_capture' ? Promise.resolve(null) :
      command === 'begin_operation' ? Promise.resolve({ ticket: 1, clipboard_marker: null }) : Promise.resolve('skipped'));
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '原始需求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('清晰的需求'));
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('原始需求');
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('手动复制'));
  });

  it('重新生成期间的编辑不会被迟到结果覆盖或自动复制', async () => {
    const next = deferred<ReturnType<typeof result>>();
    let generated = 0;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'get_settings') return Promise.resolve(initial);
      if (command === 'take_capture') return Promise.resolve(null);
      if (command === 'begin_operation') return Promise.resolve({ ticket: ++generated, clipboard_marker: null });
      if (command === 'optimize') return generated === 1 ? Promise.resolve(result('第一版')) : next.promise;
      if (command === 'auto_copy') return Promise.resolve('skipped');
      return Promise.resolve();
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '需求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('第一版'));
    await waitFor(() => expect(screen.getByRole('button', { name: /重新生成/ }).hasAttribute('disabled')).toBe(false));
    fireEvent.click(screen.getByRole('button', { name: /重新生成/ }));
    await waitFor(() => expect(screen.getByRole('button', { name: '取消' })).toBeTruthy());
    fireEvent.change(screen.getByLabelText('优化结果'), { target: { value: '我的编辑' } });
    next.resolve(result('迟到的新结果'));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用新结果' })).toBeTruthy());
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('我的编辑');
    expect(calls.invoke.mock.calls.filter(([command]) => command === 'auto_copy')).toHaveLength(1);
  });

  it('取消后迟到响应不会覆盖结果或触发复制', async () => {
    const pending = deferred<ReturnType<typeof result>>();
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => command === 'optimize' ? pending.promise : fallback(command));
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '需求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(true));
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    pending.resolve(result('不应显示'));
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('已取消'));
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'auto_copy')).toBe(false);
  });

  it('打开历史记录后，旧请求不能覆盖记录或触发自动复制', async () => {
    const pending = deferred<ReturnType<typeof result>>();
    const cancel = deferred<void>();
    const record = { id: 7, original: '历史原文', result: '历史结果', mode: 'concise', model: 'test-model', created_at: '2026-01-01' };
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'optimize') return pending.promise;
      if (command === 'cancel_operation') return cancel.promise;
      if (command === 'list_history') return Promise.resolve([record]);
      return fallback(command);
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '新请求原文' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(true));
    fireEvent.click(screen.getByRole('button', { name: /历史记录/ }));
    await waitFor(() => expect(screen.getByRole('button', { name: '查看' })).toBeTruthy());
    fireEvent.click(screen.getByRole('button', { name: '查看' }));
    expect(screen.getByText('来源：历史记录')).toBeTruthy();
    expect(screen.getByRole('button', { name: /正在优化/ }).hasAttribute('disabled')).toBe(true);
    await act(async () => { pending.resolve(result('迟到结果')); cancel.resolve(); });
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('历史原文');
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('历史结果');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'auto_copy')).toBe(false);
    await waitFor(() => expect(screen.getByRole('button', { name: /重新生成/ }).hasAttribute('disabled')).toBe(false));
  });

  it('快捷键捕获标明剪贴板来源并使用捕获快照', async () => {
    let receive: (() => Promise<void>) | undefined;
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => { if (event === 'promptly-capture') receive = handler; return Promise.resolve(() => {}); });
    let captured = false;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'get_settings') return Promise.resolve(initial);
      if (command === 'take_capture') {
        if (!captured) { captured = true; return Promise.resolve(null); }
        return Promise.resolve({ text: '已复制的文本', source: '剪贴板', clipboard_marker: null });
      }
      if (command === 'begin_operation') return Promise.resolve({ ticket: 5, clipboard_marker: null });
      if (command === 'optimize') return Promise.resolve(result('优化结果'));
      if (command === 'auto_copy') return Promise.resolve('skipped');
      return Promise.resolve();
    });
    render(<App />);
    await waitFor(() => expect(receive).toBeDefined());
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command]) => command === 'take_capture')).toBe(true));
    await act(async () => { await receive!(); });
    await waitFor(() => expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('已复制的文本'));
    expect(screen.getByText('来源：剪贴板')).toBeTruthy();
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command, args]) => command === 'optimize' && args?.original === '已复制的文本')).toBe(true));
  });

  it('窗口关闭事件取消等待状态并忽略迟到结果', async () => {
    let close: (() => void) | undefined;
    const pending = deferred<ReturnType<typeof result>>();
    calls.listen.mockImplementation((event: string, handler: () => void) => {
      if (event === 'promptly-cancel') close = handler;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => command === 'optimize' ? pending.promise : fallback(command));
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '需求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(true));
    await act(async () => { close!(); pending.resolve(result('不应显示')); });
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('');
    expect(screen.getByRole('button', { name: /开始优化/ }).hasAttribute('disabled')).toBe(false);
    expect(calls.invoke.mock.calls.some(([command]) => command === 'auto_copy')).toBe(false);
  });

  it('保存密钥后清空输入框，不回显已保存内容', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => command === 'save_key' ? Promise.resolve() : fallback(command));
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: /设置/ }));
    const input = screen.getByPlaceholderText('输入新的 API Key') as HTMLInputElement;
    fireEvent.change(input, { target: { value: 'not-a-real-key' } });
    fireEvent.click(screen.getByRole('button', { name: '保存 Key' }));
    await waitFor(() => expect(input.value).toBe(''));
    expect(input.type).toBe('password');
  });

  it('只有自动复制成功才显示已复制，编辑后清除状态', async () => {
    const marker = { sequence: 5, owner: '1a', formats: [13] };
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'get_settings') return Promise.resolve(initial);
      if (command === 'take_capture') return Promise.resolve(null);
      if (command === 'begin_operation') return Promise.resolve({ ticket: 1, clipboard_marker: marker });
      if (command === 'optimize') return Promise.resolve(result('生成正文'));
      if (command === 'auto_copy') return Promise.resolve('copied');
      return Promise.resolve();
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '需求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(screen.getByRole('button', { name: '已复制' })).toBeTruthy());
    expect(calls.invoke.mock.calls.some(([command, args]) => command === 'auto_copy' && args?.text === '生成正文')).toBe(true);
    fireEvent.change(screen.getByLabelText('优化结果'), { target: { value: '修改后的正文' } });
    expect(screen.getByRole('button', { name: '复制' })).toBeTruthy();
  });
});
