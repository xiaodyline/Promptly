import { cleanup, fireEvent, render } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { playback, StreamPreview } from './Streaming';

describe('正文流与等待反馈', () => {
  beforeEach(() => { vi.useFakeTimers(); });
  afterEach(() => { cleanup(); vi.useRealTimers(); });

  it('立即反馈后延迟加载动画，在首段到达时停止等待提示', () => {
    const paint = vi.fn();
    const p = playback(paint, false);
    vi.advanceTimersByTime(299);
    expect(paint).not.toHaveBeenCalled();
    for (const [ms, label] of [[1, '正在生成…'], [2700, '正在处理中…'], [5000, '响应较慢，请稍候']] as const) {
      vi.advanceTimersByTime(ms);
      expect(paint.mock.lastCall?.[0].waiting).toBe(label);
    }
    p.receive({ seq: 0, text: '前缀' });
    expect(paint.mock.lastCall?.[0]).toMatchObject({ text: '前缀', waiting: '', loading: false });
    p.dispose();
    vi.runAllTimers();
    expect(paint).toHaveBeenCalledTimes(4);
  });

  it.each([20, 21, 200, 201, 2000])('按积压平滑呈现 %i 个字素，收尾不超过 150ms', length => {
    const seen: string[] = [];
    const p = playback(view => seen.push(view.text), false);
    const text = '👨‍👧'.repeat(length);
    p.receive({ seq: 0, text });
    if (length <= 20) expect(seen[0]).toBe(text);
    else expect(seen[0].length).toBeLessThan(text.length);
    p.finish(text);
    vi.advanceTimersByTime(150);
    expect(seen[seen.length - 1]).toBe('');
    for (let i = 0; i < seen.length - 1; i++) {
      expect(seen[i].endsWith('👧')).toBe(true);
      expect(seen[i].startsWith(seen[i - 1] ?? '')).toBe(true);
    }
  });

  it('整段一次返回仍有过渡，交互可立即结束，已结束通道忽略迟到片段', () => {
    const paint = vi.fn();
    const p = playback(paint, false);
    const full = '长文'.repeat(300);
    p.finish(full);
    expect(paint.mock.calls[0][0].text.length).toBeLessThan(full.length);
    p.skip();
    expect(paint.mock.lastCall?.[0].text).toBe('');
    p.receive({ seq: 0, text: '迟到' });
    vi.runAllTimers();
    expect(paint).toHaveBeenCalledTimes(2);
  });

  it('一批长文在三帧内追平，完成时不再附加第二次播放', () => {
    const frames: string[] = [];
    const p = playback(view => frames.push(view.text), false);
    const text = '只展示一次'.repeat(110);
    p.receive({ seq: 0, text });
    vi.advanceTimersByTime(64);
    expect(frames).toHaveLength(3);
    expect(frames[2]).toBe(text);
    p.finish(text);
    expect(frames[3]).toBe('');
  });

  it('终态到达时只剩一帧的已知正文立即交付，不重新拆成三帧', () => {
    const paint = vi.fn();
    const p = playback(paint, false);
    const text = '文'.repeat(300);
    p.receive({ seq: 0, text });
    vi.advanceTimersByTime(32);
    expect(paint.mock.lastCall?.[0].text).toBe(text.slice(0, 200));
    p.finish(text);
    expect(paint.mock.lastCall?.[0].text).toBe('');
    vi.runAllTimers();
    expect(paint).toHaveBeenCalledTimes(3);
  });

  it('终态额外带来未预览的长后缀时仍然分段', () => {
    const paint = vi.fn();
    const p = playback(paint, false);
    const text = '文'.repeat(300);
    p.receive({ seq: 0, text });
    vi.advanceTimersByTime(32);
    p.finish(text + '后缀'.repeat(300));
    expect(paint.mock.lastCall?.[0]).toMatchObject({ text: text.slice(0, 200), finishing: true });
    vi.advanceTimersByTime(32);
    expect(paint.mock.lastCall?.[0].text.length).toBeGreaterThan(200);
    vi.advanceTimersByTime(118);
    expect(paint.mock.lastCall?.[0].text).toBe('');
  });

  it('绘制停滞不吞掉分段，150ms 截止时即使没有绘制回调也能结束', () => {
    const raf = vi.spyOn(window, 'requestAnimationFrame').mockReturnValue(55);
    const cancel = vi.spyOn(window, 'cancelAnimationFrame');
    try {
      const seen: string[] = [];
      const p = playback(view => seen.push(view.text), false);
      const text = '突发正文'.repeat(100);
      p.receive({ seq: 0, text });
      p.finish(text);
      vi.advanceTimersByTime(149);
      expect(seen[0].length).toBeGreaterThan(0);
      expect(seen[0].length).toBeLessThan(text.length);
      expect(seen.every(s => s === seen[0])).toBe(true);
      vi.advanceTimersByTime(1);
      expect(seen[seen.length - 1]).toBe('');
      expect(cancel).toHaveBeenCalledWith(55);
    } finally {
      raf.mockRestore();
      cancel.mockRestore();
    }
  });

  it('短句与终态同一批到达时只淡入一次，可随时直接编辑完整值', () => {
    const paint = vi.fn();
    const p = playback(paint, false);
    p.receive({ seq: 0, text: '短句' });
    p.finish('短句');
    expect(paint.mock.lastCall?.[0]).toMatchObject({ text: '短句', finishing: true });
    p.skip();
    expect(paint.mock.lastCall?.[0].text).toBe('');
    vi.runAllTimers();
    expect(paint).toHaveBeenCalledTimes(3);
  });

  it('减少动效时立即展示，丢弃重复、乱序和已取消的增量', () => {
    const paint = vi.fn();
    const p = playback(paint, true);
    p.receive({ seq: 2, text: '乱序' });
    p.receive({ seq: 0, text: '甲'.repeat(300) });
    p.receive({ seq: 0, text: '重复' });
    p.receive({ seq: 1, text: '乙' });
    p.dispose();
    p.receive({ seq: 2, text: '迟到' });
    expect(paint.mock.lastCall?.[0].text).toBe('甲'.repeat(300) + '乙');
    expect(paint).toHaveBeenCalledTimes(2);
  });

  it('预览不允许复制或拖出，手动阅读时暂停跟随', () => {
    const preview = (text: string) => <StreamPreview text={text} finishing={false} skip={vi.fn()} />;
    const { getByRole, rerender } = render(preview('甲'));
    const panel = getByRole('region');
    expect(fireEvent.copy(panel)).toBe(false);
    expect(fireEvent.contextMenu(panel)).toBe(false);
    expect(fireEvent.dragStart(panel)).toBe(false);
    expect(fireEvent.keyDown(panel, { ctrlKey: true, key: 'c' })).toBe(false);
    Object.defineProperties(panel, { scrollHeight: { value: 300 }, clientHeight: { value: 100 } });
    panel.scrollTop = 30;
    fireEvent.scroll(panel);
    rerender(preview('甲乙'));
    expect(panel.scrollTop).toBe(30);
    panel.scrollTop = 200;
    fireEvent.scroll(panel);
    rerender(preview('甲乙丙'));
    expect(panel.scrollTop).toBe(300);
  });
});
