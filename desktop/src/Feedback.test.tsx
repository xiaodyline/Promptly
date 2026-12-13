import { act, render, cleanup } from '@testing-library/react';
import { it, expect, vi, afterEach } from 'vitest';
import { Toasts } from './Feedback';

afterEach(() => { cleanup(); vi.useRealTimers(); });
it('不同消息独立计时，编辑稿不继承旧复制提示', () => {
  vi.useFakeTimers();
  const view = render(<Toasts value={{ text:'保存成功',tone:'success' }} />);
  view.rerender(<Toasts value={{ text:'保存失败',tone:'error' }} />);
  expect(view.container.textContent).toBe('保存成功保存失败');
  act(() => vi.advanceTimersByTime(2000));
  expect(view.container.textContent).toBe('保存失败');
  act(() => vi.advanceTimersByTime(2000));
  expect(view.container.textContent).toBe('');
  view.rerender(<Toasts value={{text:'已复制',tone:'success',copy:true}} />);
  view.rerender(<Toasts value={null} />);
  expect(view.container.textContent).toBe('');
});
