import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { SelectionPopup } from './SelectionPopup';

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: ipc.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: ipc.listen }));

const source = { id: 1, text: '测试原文', pinned: false, revision: 0 };
const response = { optimized_text: '优化后的正文', questions: ['是否保留示例？'], history_id: 8, history_warning: null };
let refresh: () => Promise<void>;

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
  ipc.listen.mockReset().mockImplementation(async (_event, handler) => {
    refresh = handler;
    return () => {};
  });
  ipc.invoke.mockReset().mockImplementation(async (command: string) => {
    if (command === 'selection_snapshot') return source;
    if (command === 'optimize_selection') return response;
    if (command === 'copy_selection') return { history_warning: null };
    if (command === 'selection_action' || command === 'fit_selection') return;
    throw '浮窗触发了预期以外的操作';
  });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

function click(name: string) { fireEvent.click(screen.getByRole('button', { name })); }

describe('划词浮窗', () => {
  it('预览时只读取选区，明确选择模式才生成，编辑后只复制正文', async () => {
    render(<SelectionPopup />);
    await screen.findByText(source.text);
    expect(ipc.invoke.mock.calls.map(([cmd]) => cmd)).toEqual(['selection_snapshot']);
    click('增强');
    const result = await screen.findByLabelText('优化结果');
    expect(ipc.invoke).toHaveBeenCalledWith('optimize_selection', { id: 1, mode: 'enhance', revision: 1 });
    expect(screen.getByText('增强结果')).toBeTruthy();
    expect(screen.getByText('是否保留示例？')).toBeTruthy();
    expect(ipc.invoke.mock.calls.some(([cmd]) => cmd.includes('copy'))).toBe(false);
    fireEvent.change(result, { target: { value: '手动修改' } });
    click('复制');
    await screen.findByText('已复制');
    expect(ipc.invoke).toHaveBeenCalledWith('copy_selection', { id: 1, text: '手动修改' });
    fireEvent.change(result, { target: { value: ' ' } });
    expect(screen.getByRole('button', { name: '复制' }).hasAttribute('disabled')).toBe(true);
    click('简洁');
    await screen.findByText('简洁结果');
    expect(ipc.invoke).toHaveBeenCalledWith('optimize_selection', { id: 1, mode: 'concise', revision: 3 });
  });

  it('取消和新划词均不接收旧请求，关闭后不再保留正文', async () => {
    render(<SelectionPopup />);
    await screen.findByText(source.text);
    let resolve!: (result: typeof response) => void;
    const defer = () => ipc.invoke.mockImplementationOnce(() => new Promise((done) => { resolve = done; }));
    defer();
    click('简洁');
    click('取消');
    await screen.findByText('增强');
    expect(ipc.invoke).toHaveBeenCalledWith('selection_action', { id: 1, action: 'cancel', revision: 2 });
    await act(async () => resolve(response));
    expect(screen.queryByLabelText('优化结果')).toBeNull();
    defer();
    click('增强');
    ipc.invoke.mockResolvedValueOnce({ ...source, id: 2, text: '新选区' });
    await act(refresh);
    await act(async () => resolve(response));
    expect(screen.getByText('新选区')).toBeTruthy();
    expect(screen.queryByLabelText('优化结果')).toBeNull();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(ipc.invoke).toHaveBeenCalledWith('selection_action', { id: 2, action: 'dismiss' });
    ipc.invoke.mockResolvedValueOnce(null);
    await act(refresh);
    expect(screen.queryByText('新选区')).toBeNull();
  });

  it('保留原文和可用结果，固定、配置入口和错误反馈使用当前选区编号', async () => {
    render(<SelectionPopup />);
    await screen.findByText(source.text);
    click('固定浮窗');
    await screen.findByRole('button', { name: '取消固定' });
    expect(ipc.invoke).toHaveBeenCalledWith('selection_action', { id: 1, action: 'pin' });
    ipc.invoke.mockRejectedValueOnce('请先配置 OpenAI API Key');
    click('增强');
    await screen.findByText('请先配置 OpenAI API Key');
    expect(screen.getByText(source.text)).toBeTruthy();
    click('简洁');
    await screen.findByLabelText('优化结果');
    ipc.invoke.mockRejectedValueOnce('复制失败，请重试');
    click('复制');
    await screen.findByText('复制失败，请重试');
    expect(screen.getByDisplayValue('优化后的正文')).toBeTruthy();
    click('划词设置');
    expect(ipc.invoke).toHaveBeenCalledWith('selection_action', { id: 1, action: 'settings' });
  });

  it('快照读取乱序时只显示最后一次选区', async () => {
    let resolve!: (value: typeof source) => void;
    ipc.invoke.mockImplementationOnce(() => new Promise((done) => { resolve = done; }));
    render(<SelectionPopup />);
    await waitFor(() => expect(ipc.invoke).toHaveBeenCalledWith('selection_snapshot'));
    ipc.invoke.mockResolvedValueOnce({ ...source, id: 3, text: '新内容' });
    await act(refresh);
    await act(async () => resolve(source));
    expect(screen.queryByText(source.text)).toBeNull();
    expect(screen.getByText('新内容')).toBeTruthy();
  });
});
