// 图标共用 24 单位描边网格，控件的可访问名称由可见文字或 aria-label 提供。
const paths = {
  selection: 'M9 4H5a1 1 0 0 0-1 1v4m0 6v4a1 1 0 0 0 1 1h4m6-16h4a1 1 0 0 1 1 1v4M8 9V8h8v1m-4-1v8m-2 0h4m2-2 5 2-2.5 1.5L17 20Z',
  pin: 'm13 3 8 8m-2-2-5 5-.5 4.5-8-8L10 10l5-5M10 14l-7 7',
  down: 'm6 9 6 6 6-6',
  workspace: 'M5 3.5h14A1.5 1.5 0 0 1 20.5 5v14a1.5 1.5 0 0 1-1.5 1.5H5a1.5 1.5 0 0 1-1.5-1.5V5A1.5 1.5 0 0 1 5 3.5ZM3.5 9h17M10 9v11.5',
  history: 'M3 5v5h5M3.3 10A9 9 0 1 1 5 18M12 7v5l3.5 2',
  settings: 'M10 3h4l.8 2.3 2.1 1.2 2.4-.4 2 3.5-1.6 1.9v2.2l1.5 1.6-2 3.5-2.3-.4-2.1 1.2L14 22h-4l-.8-2.4-2.1-1.2-2.4.4-2-3.5 1.6-1.8v-2.2L2.7 9.6l2-3.5 2.4.4 2.1-1.2L10 3ZM15.5 12.5a3.5 3.5 0 1 1-7 0 3.5 3.5 0 0 1 7 0Z',
  concise: 'M4 5h16M4 12h10M4 19h13',
  enhance: 'M3 21 16 8M6 18l.6-7.5 6-6a5 5 0 0 1 7 7l-6 6L6 18ZM11 13h7',
  original: 'M12 5H6a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2v-6M10 14l1-4 7-7a2.1 2.1 0 0 1 3 3l-7 7-4 1Z',
  spark: 'M10 4c1.2 6.3 2.7 7.8 9 9-6.3 1.2-7.8 2.7-9 9-1.2-6.3-2.7-7.8-9-9 6.3-1.2 7.8-2.7 9-9ZM19 2v6m-3-3h6',
  copy: 'M15 8V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h3M10 8h9a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-9a2 2 0 0 1-2-2v-9a2 2 0 0 1 2-2Z',
  check: 'm4.5 12.5 5 5 10-11',
  undo: 'M9 5 3 11l6 6M3 11h11a7 7 0 0 1 7 7v1',
  redo: 'm15 5 6 6-6 6M21 11H10a7 7 0 0 0-7 7v1',
  reset: 'm3.5 15.5 10-11a2 2 0 0 1 2.8 0l4 4a2 2 0 0 1 0 2.8L12 20H8l-4.5-4.5ZM8 10.5l7 7M11.5 20H21',
  trash: 'M3.5 6h17M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7m4-7v7',
  keyboard: 'M4 5h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2ZM6 9h.1M10 9h.1M14 9h.1M18 9h.1M6 12h.1M10 12h.1M14 12h.1M18 12h.1M8 15.5h8',
  lock: 'M5 10h14v11H5zM8 10V7a4 4 0 0 1 8 0v3M12 14v3',
  search: 'M17 17l4 4M19 11a8 8 0 1 1-16 0 8 8 0 0 1 16 0Z',
  arrow: 'M9 6l6 6-6 6',
  close: 'M6 6l12 12M6 18 18 6',
  info: 'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0ZM12 11v5m0-9v.2',
  alert: 'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0ZM12 8v5m0 3v.1',
  enter: 'M20 5v10H4m5-5-5 5 5 5',
  key: 'M21 8.5a5.5 5.5 0 1 1-11 0 5.5 5.5 0 0 1 11 0ZM11.5 12.5 3 21M5 19l-2-2m5-1-2-2',
  loader: 'M21 12a9 9 0 1 1-9-9',
  stop: 'M6 6h12v12H6z',
  refresh: 'M3 5v5h5M3.2 10A9 9 0 1 1 5 18',
} as const;

/** 纯装饰矢量图标，不引入外部字体或网络资源。 */
export function Icon({ name, size = 18 }: { name: keyof typeof paths; size?: number }) {
  return <svg aria-hidden="true" className={name === 'loader' ? 'icon spinning' : 'icon'}
    width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor"
    strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
    <path d={paths[name]} />
  </svg>;
}
