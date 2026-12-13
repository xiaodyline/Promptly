import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { SelectionPopup } from './SelectionPopup';

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ Channel: class { constructor(public onmessage: (value: unknown) => void) {} }, invoke: ipc.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: ipc.listen }));

const source = { id: 1, text: '测试原文', pinned: false, revision: 0 };
const response = { copied:true, optimized_text: '优化后的正文', questions: ['是否保留示例？'], history_id: 8, history_warning: null };
let refresh: () => Promise<void>;

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
  ipc.listen.mockReset().mockImplementation(async (_event, handler) => {
    if (_event === 'promptly-selection-changed') refresh = handler;
    return () => {};
  });
  ipc.invoke.mockReset().mockImplementation(async (command: string) => {
    if (command === 'selection_snapshot') return source;
    if (command === 'optimize_selection') return response;
    if (command === 'copy_selection') return { history_warning: null };
    if (command === 'selection_action' || command === 'fit_selection' || command === 'note_selection_edit') return;
    throw '浮窗触发了预期以外的操作';
  });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

function click(name: string) { fireEvent.click(screen.getByRole('button', { name })); }

describe('划词浮窗', () => {
  it.each(['pointer', 'Enter', ' '])('按下凭据仅用于本轮，生成 IPC 延迟不重新取值 %s', async kind => {
    const fallback = ipc.invoke.getMockImplementation()!;
    let nonce = 0;
    ipc.invoke.mockImplementation(async (cmd, args) => {
      if (cmd === 'arm_selection') return ++nonce;
      if (cmd === 'optimize_selection' && nonce === 2) throw '模型响应中断，请重试';
      return fallback(cmd, args);
    });
    render(<SelectionPopup />);
    for (const name of ['增强', '简洁', '重试']) {
      const button = await screen.findByRole('button', { name });
      if (kind === 'pointer') {
        await act(async () => { fireEvent.pointerDown(button, {button:0}); });
        fireEvent.click(button, {detail:1});
      } else {
        await act(async () => { fireEvent.keyDown(button, {key:kind}); });
        fireEvent.keyUp(button, {key:kind});
      }
      await waitFor(() => expect(ipc.invoke.mock.calls.filter(([c])=>c==='optimize_selection').at(-1)?.[1].input.activation).toBe(nonce));
      if (name === '增强') await screen.findByLabelText('优化结果');
    }
    expect(nonce).toBe(3);
    await screen.findByDisplayValue(response.optimized_text);
  });

  it.each(['一个水平', '「等等……」', 'const copy = [...items];', '原文......'])(
    '逐字符到达后复制和再提交只使用原样正文 %s', async text => {
      render(<SelectionPopup />);
      await screen.findByText('增强');
      ipc.invoke.mockImplementationOnce(async (_, args) => {
        Array.from(text).forEach((part, seq) => args.onProgress.onmessage({ seq, text: part }));
        return { ...response, copied: false, optimized_text: text };
      });
      click('增强');
      await screen.findByDisplayValue(text);
      click('复制');
      await screen.findByRole('button', { name: '已复制' });
      expect(ipc.invoke).toHaveBeenCalledWith('copy_selection', { id: 1, version: 1, edit: 0, text });
      click('简洁');
      expect(ipc.invoke).toHaveBeenCalledWith('optimize_selection', {
        onProgress: expect.anything(),
        input: { id: 1, version: 1, revision: 3, mode: 'concise', draft: text },
      });
      await screen.findByDisplayValue(response.optimized_text);
    },
  );

  it('超时找回保留结果和历史告警，只有点击才手动复制', async () => {
    const copy_warning = '复制结果未知，剪贴板可能已改变，请检查后手动复制';
    ipc.invoke.mockResolvedValueOnce({ ...source, revision: 1, restored: 1, phase: 'idle',
      generated: { ...response, version: 1, copied: false, mode: 'enhance', copy_warning, history_warning: '历史未保存' } });
    render(<SelectionPopup />);
    await screen.findByText(copy_warning + '。历史未保存');
    expect(ipc.invoke.mock.calls.some(([cmd]) => cmd === 'copy_selection')).toBe(false);
    click('复制');
    await screen.findByRole('button', { name: '已复制' });
    expect(ipc.invoke.mock.calls.filter(([cmd]) => cmd === 'copy_selection')).toHaveLength(1);
  });

  it('隐藏时不重现窗口，托盘找回已完成稿不重复生成或复制', async () => {
    const saved = { ...source, hidden: true, mode: 'enhance', phase: 'idle', revision: 4,
      generated: { ...response, mode: 'enhance', version:4, copied:false, copy_warning:'剪贴板已变化' } };
    ipc.invoke.mockResolvedValueOnce(saved);
    render(<SelectionPopup />);
    await screen.findByDisplayValue(response.optimized_text);
    expect(ipc.invoke.mock.calls.some(([cmd]) => cmd === 'fit_selection')).toBe(false);
    ipc.invoke.mockResolvedValueOnce({ ...saved, hidden:false, restored:1 });
    await act(refresh);
    expect(await screen.findByText('剪贴板已变化')).toBeTruthy();
    expect(await screen.findByText('是否保留示例？')).toBeTruthy();
    expect(ipc.invoke.mock.calls.some(([cmd]) => cmd === 'optimize_selection' || cmd === 'copy_selection')).toBe(false);
    expect(screen.getByRole('button', {name:'复制'})).toBeTruthy();
  });

  it('页面重载后可从 Rust 轮次恢复在途预览与失败重试入口', async () => {
    const active = { ...source, phase:'running', mode:'concise', revision:5, preview:'进度' };
    ipc.invoke.mockImplementation(async cmd => cmd === 'selection_snapshot' ? active : undefined);
    render(<SelectionPopup />);
    await screen.findByText('进度');
    ipc.invoke.mockImplementation(async cmd => cmd === 'selection_snapshot'
      ? { ...active, phase:'idle', error:'模型响应中断，请重试', preview:'' } : undefined);
    await screen.findByText('重试');
    expect(screen.queryByText('进度')).toBeNull();
    expect(ipc.invoke.mock.calls.some(([cmd]) => cmd === 'optimize_selection')).toBe(false);
  });

  it('中断时撤销预览，手动重试只发送失败输入，取消后丢弃迟到的片段', async () => {
    render(<SelectionPopup />);
    await screen.findByText('增强');
    click('简洁');
    const editor = await screen.findByLabelText('优化结果');
    fireEvent.change(editor, { target: { value: '编辑稿' } });
    const fallback = ipc.invoke.getMockImplementation()!;
    const results: { reject: (message:string)=>void; progress:(text:string)=>void }[] = [];
    ipc.invoke.mockImplementation((cmd, args) => cmd !== 'optimize_selection' ? fallback(cmd, args)
      : new Promise((_resolve, reject) => {
        results.push({ reject, progress: text => args.onProgress.onmessage({ seq:0, text }) });
      }));
    click('增强');
    expect(screen.getByDisplayValue('编辑稿')).toBe(editor);
    act(() => results[0].progress('临时片段'));
    expect(screen.getByText('临时片段')).toBeTruthy();
    expect(screen.queryByRole('button', { name: '复制' })).toBeNull();
    await act(async () => results[0].reject('模型响应中断，请重试'));
    expect(screen.getByText('模型响应中断，请重试')).toBeTruthy();
    expect(screen.queryByText('临时片段')).toBeNull();
    expect(screen.getByDisplayValue('编辑稿')).toBe(editor);
    expect(results).toHaveLength(1);
    click('重试');
    expect(results).toHaveLength(2);
    expect(ipc.invoke).toHaveBeenCalledWith('optimize_selection', { onProgress:expect.anything(),input:expect.objectContaining({
      id: 1, draft: '编辑稿', mode: 'enhance', retry: true, version: 1,
    })});
    click('取消');
    act(() => results[1].progress('迟到的片段'));
    expect(screen.queryByText('迟到的片段')).toBeNull();
    expect(await screen.findByDisplayValue('编辑稿')).toBe(editor);
  });

  it('首次超时可按原模式重试，不回传原文', async () => {
    render(<SelectionPopup />);
    await screen.findByText('增强');
    ipc.invoke.mockRejectedValueOnce('请求超时，请重试');
    click('简洁');
    await screen.findByText('重试');
    click('重试');
    await screen.findByLabelText('优化结果');
    expect(ipc.invoke).toHaveBeenCalledWith('optimize_selection', {
      input:{ id: 1, mode: 'concise', revision: 2, retry: true }, onProgress: expect.anything(),
    });
  });

  it('预览时只读取选区，明确选择模式才生成，编辑后只复制正文', async () => {
    render(<SelectionPopup />);
    await screen.findByText('增强');
    expect(screen.queryByText(source.text)).toBeNull();
    expect(ipc.invoke.mock.calls.map(([cmd]) => cmd)).toEqual(['selection_snapshot']);
    click('增强');
    const result = await screen.findByLabelText('优化结果');
    expect(ipc.invoke).toHaveBeenCalledWith('optimize_selection', { onProgress: expect.anything(), input: {  id: 1, mode: 'enhance', revision: 1 } });
    expect(screen.getByText('增强结果')).toBeTruthy();
    expect(screen.getByText('是否保留示例？')).toBeTruthy();
    expect(ipc.invoke.mock.calls.some(([cmd]) => cmd.includes('copy'))).toBe(false);
    fireEvent.change(result, { target: { value: '手动修改' } });
    click('复制');
    await screen.findByText('已复制');
    expect(ipc.invoke).toHaveBeenCalledWith('note_selection_edit', { id: 1, version:1, edit:1, text: '手动修改' });
    expect(ipc.invoke).toHaveBeenCalledWith('copy_selection', { id: 1, version:1, edit:1, text: '手动修改' });
    fireEvent.change(result, { target: { value: ' ' } });
    expect(screen.getByRole('button', { name: '复制' }).hasAttribute('disabled')).toBe(true);
    expect((screen.getByRole('button',{name:'增强'}) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(result,{target:{value:'丙'}});
    click('简洁');
    await screen.findByText('简洁结果');
    expect(await screen.findByText('简洁完成，已复制到剪贴板')).toBeTruthy();
    expect(ipc.invoke).toHaveBeenCalledWith('optimize_selection', { onProgress: expect.anything(), input: {  id: 1, mode: 'concise', revision: 3, version:1, draft:'丙' } });
  });

  it('取消和新划词均不接收旧请求，关闭后不再保留正文', async () => {
    render(<SelectionPopup />);
    await screen.findByText('增强');
    expect(screen.queryByText(source.text)).toBeNull();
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
    expect(screen.queryByText('新选区')).toBeNull();
    expect(screen.queryByLabelText('优化结果')).toBeNull();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(ipc.invoke).toHaveBeenCalledWith('selection_action', { id: 2, action: 'dismiss' });
    ipc.invoke.mockResolvedValueOnce(null);
    await act(refresh);
    expect(screen.queryByText('新选区')).toBeNull();
  });

  it('保留原文和可用结果，固定、配置入口和错误反馈使用当前选区编号', async () => {
    render(<SelectionPopup />);
    await screen.findByText('增强');
    expect(screen.queryByText(source.text)).toBeNull();
    ipc.invoke.mockRejectedValueOnce('请先配置 OpenAI API Key');
    click('增强');
    await screen.findByText('请先配置 OpenAI API Key');
    expect(screen.queryByText(source.text)).toBeNull();
    click('简洁');
    await screen.findByLabelText('优化结果');
    click('固定浮窗');
    await screen.findByRole('button', { name: '取消固定' });
    expect(ipc.invoke).toHaveBeenCalledWith('selection_action', { id: 1, action: 'pin' });
    ipc.invoke.mockRejectedValueOnce('复制失败，请重试');
    click('已复制');
    await screen.findByText('复制失败，请重试');
    expect(screen.getByDisplayValue('优化后的正文')).toBeTruthy();
    click('划词设置');
    expect(ipc.invoke).toHaveBeenCalledWith('selection_action', { id: 1, action: 'settings' });
  });

  it('未编辑时继续增强结果，编辑后只发新稿，失败保留正文', async () => {
    render(<SelectionPopup />);
    await screen.findByText('增强');
    click('增强');
    const result = await screen.findByLabelText('优化结果');
    expect(await screen.findByText('增强完成，已复制到剪贴板')).toBeTruthy();
    ipc.invoke.mockResolvedValueOnce({...response, copied:false,copy_warning:'复制失败',history_warning:'历史失败'});
    click('增强');
    expect((result as HTMLTextAreaElement).readOnly).toBe(true);
    await screen.findByText('复制失败。历史失败');
    expect(ipc.invoke).toHaveBeenCalledWith('optimize_selection',{ onProgress: expect.anything(), input: { id:1,version:1,revision:2,mode:'enhance',draft:response.optimized_text} });
    fireEvent.change(result,{ target:{value:'丙'} });
    ipc.invoke.mockRejectedValueOnce('网络异常');
    click('增强');
    await screen.findByText('网络异常');
    expect(ipc.invoke).toHaveBeenCalledWith('optimize_selection',{ onProgress: expect.anything(), input: { id:1,version:2,revision:3,mode:'enhance',draft:'丙'} });
    expect(screen.getByDisplayValue('丙')).toBeTruthy();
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
    click('增强');
    await screen.findByLabelText('优化结果');
    expect(ipc.invoke).toHaveBeenCalledWith('optimize_selection',{ onProgress: expect.anything(), input: { id:3,mode:'enhance',revision:1} });
  });
});
