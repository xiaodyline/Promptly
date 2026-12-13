import { cleanup, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { BackgroundNotice } from './BackgroundNotice';

const mocked = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocked.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: mocked.listen }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

it.each([['disabled','自动复制已关闭'], ['changed','剪贴板已变化'], ['unverified','无法确认'], ['unknown','复制结果未知'], ['failed','复制失败']])(
  '托盘通知区分 %s 并保留历史失败', async (reason, label) => {
    mocked.listen.mockResolvedValue(() => {});
    mocked.invoke.mockImplementation(async cmd => cmd === 'background_notice'
      ? {id:1, revision:2, reason, history_warning:true} : undefined);
    render(<BackgroundNotice />);
    const notice = await screen.findByRole('status');
    expect(notice.textContent).toContain(label);
    expect(notice.textContent).toContain('历史未保存');
  });

it.each([
  [true, false, false, '简洁完成，已复制到剪贴板'],
  [false, false, false, '简洁完成，未自动复制'],
  [false, true, false, '简洁失败'],
  [true, false, true, '历史未保存'],
] as const)('通知只展示本轮脱敏状态 %s %s %s', async (copied, failed, history_warning, expected) => {
  mocked.listen.mockResolvedValue(() => {});
  mocked.invoke.mockImplementation(async command => command === 'background_notice'
    ? { id:1, revision:2, concise:true, copied, failed, history_warning, text:'不可显示' } : undefined);
  render(<BackgroundNotice />);
  await waitFor(() => expect(screen.getByRole('status').textContent).toContain(expected));
  expect(screen.queryByText('不可显示')).toBeNull();
  expect(mocked.invoke.mock.calls).toEqual([['background_notice'], ['show_notice', { id:1, revision:2 }]]);
});
