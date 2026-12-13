import { cleanup, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { BackgroundNotice } from './BackgroundNotice';

const mocked = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocked.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: mocked.listen }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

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
