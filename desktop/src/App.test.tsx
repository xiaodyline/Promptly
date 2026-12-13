import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App';

// jsdom 未提供原生模态行为，仅模拟开关属性；焦点限制与恢复另在浏览器中验证。
if (typeof HTMLDialogElement.prototype.showModal !== 'function') {
  HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  HTMLDialogElement.prototype.close = function () { this.open = false; };
}

const calls = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ Channel: class { constructor(public onmessage: (value: unknown) => void) {} }, invoke: calls.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: calls.listen }));

type Deferred<T> = { promise: Promise<T>; resolve: (value: T) => void };
function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

const initial = { catalog: { OpenAI: ['test-model','gpt-6-luna'], DeepSeek: ['deepseek-flash','deepseek-v4-pro'] },
  keys: { OpenAI: true, DeepSeek: false }, settings: { provider:'OpenAI', opacity:95,
    profiles: { OpenAI:{model:'test-model',effort:'medium'}, DeepSeek:{model:'deepseek-flash',effort:'medium'} }, model: 'test-model', history_enabled: false, shortcut: 'Ctrl+Alt+Shift+P', popup_enabled: false }, key_configured: true, shortcut_error: null };
const result = (text: string) => ({ optimized_text: text, questions: [], history_id: null, history_warning: null });

beforeEach(() => {
  calls.invoke.mockReset();
  calls.listen.mockReset().mockResolvedValue(() => {});
  calls.invoke.mockImplementation((command: string) => {
    if (command === 'protect_input') return Promise.resolve(1);
    if (command === 'set_history_enabled' || command === 'set_popup_enabled') return Promise.resolve(true);
    if (command === 'get_settings') return Promise.resolve(initial);
    if (command === 'register_editor') return Promise.resolve(1);
    if (command === 'note_editor_edit') return Promise.resolve();
    if (command === 'take_capture') return Promise.resolve(null);
    if (command === 'begin_operation') return Promise.resolve({ ticket: 1, clipboard_marker: null });
    if (command === 'auto_copy') return Promise.resolve('skipped');
    if (command === 'cancel_operation') return Promise.resolve();
    return Promise.reject(`未模拟的命令: ${command}`);
  });
});
afterEach(cleanup);

it('工作台断流只撤销预览，点击重试仍使用原输入和实际模式', async () => {
  const fallback = calls.invoke.getMockImplementation()!;
  let attempts = 0;
  let fail!: (message: string) => void;
  calls.invoke.mockImplementation((cmd, args) => {
    if (cmd !== 'optimize') return fallback(cmd, args);
    if (++attempts === 1) {
      args.onProgress.onmessage({ seq: 0, text: '尚未完成的输出' });
      return new Promise((_resolve, reject) => { fail = reject; });
    }
    return Promise.resolve(result('已核验正文'));
  });
  render(<App />);
  fireEvent.change(await screen.findByLabelText('原始需求'), { target: { value: '保留原输入' } });
  fireEvent.click(screen.getByRole('button', { name: '开始优化' }));
  await screen.findByText('尚未完成的输出');
  expect(screen.queryByRole('button', { name:'复制' })).toBeNull();
  expect(calls.invoke.mock.calls.some(([cmd]) => cmd === 'auto_copy')).toBe(false);
  await act(async () => fail('模型响应中断，请重试'));
  expect(screen.queryByText('尚未完成的输出')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: '简洁' }));
  fireEvent.click(screen.getByRole('button', { name: '重试' }));
  await screen.findByDisplayValue('已核验正文');
  expect(calls.invoke).toHaveBeenCalledWith('optimize', expect.objectContaining({
    original: '保留原输入', mode: 'enhance', retry: true,
  }));
  expect(attempts).toBe(2);
});

describe('设置和凭据状态', () => {
  it('新密钥需原生确认才允许输入，切换分类清除并解除保护', async () => {
    render(<App/>);
    fireEvent.click(await screen.findByText('test-model'));
    const key = screen.getByLabelText('API Key') as HTMLInputElement;
    expect(key.readOnly).toBe(true);
    fireEvent.focus(key);
    await waitFor(()=>expect(key.readOnly).toBe(false));
    fireEvent.change(key,{target:{value:'synthetic-placeholder'}});
    fireEvent.click(screen.getByText('显示'));
    expect(key.type).toBe('text');
    fireEvent.click(screen.getByRole('button',{name:'关于'}));
    await waitFor(()=>expect(calls.invoke).toHaveBeenCalledWith('protect_input',{release:1}));
    fireEvent.click(screen.getByRole('button',{name:'模型与服务'}));
    const restored=screen.getByLabelText('API Key') as HTMLInputElement;
    expect(restored.type).toBe('password');
    expect(restored.value).toBe('');
    expect(calls.invoke.mock.calls.some(([cmd])=>['begin_operation','optimize','copy_result','save_key'].includes(cmd))).toBe(false);
  });

  it('后台历史刷新后预览、打开并切换隐私设置保留编辑区', async () => {
    let refresh!: (event:{payload:string})=>void;
    calls.listen.mockImplementation(async (event,cb)=>{ if(event==='promptly-popup-action')refresh=cb; return ()=>{}; });
    let items:unknown[]=[];
    const fallback=calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((cmd,args)=>cmd==='list_history'
      ? Promise.resolve({items,matched:items.length,total:items.length,next_before:null}):fallback(cmd,args));
    render(<App/>);
    fireEvent.click(screen.getByText('历史记录'));
    await screen.findByText('暂无历史记录');
    items=[{id:9,original:'原文',result:'保留……',mode:'enhance',model:'demo',created_at:'2026-12-13 00:00:00',questions:['问题']}];
    act(()=>refresh({payload:'history'}));
    fireEvent.click(await screen.findByText('在工作台打开'));
    await screen.findByDisplayValue('保留……');
    fireEvent.click(screen.getByText('历史保存已关闭'));
    fireEvent.click(screen.getByRole('switch'));
    await screen.findByText('已开启');
    fireEvent.click(screen.getByText('工作台'));
    expect(screen.getByDisplayValue('保留……')).toBeTruthy();
    expect(calls.invoke.mock.calls.some(([cmd])=>['auto_copy','optimize'].includes(cmd))).toBe(false);
  });

  it('测试仅提交已保存的目标，配置变化后丢弃迟到反馈', async () => {
    const pending=deferred<void>();
    const fallback=calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((cmd,args)=>cmd==='test_connection'?pending.promise:fallback(cmd,args));
    render(<App/>);
    fireEvent.click(await screen.findByText('test-model'));
    fireEvent.click(screen.getByText('测试连接'));
    expect(calls.invoke).toHaveBeenCalledWith('test_connection',{provider:'OpenAI',model:'test-model'});
    fireEvent.change(screen.getByLabelText('模型'),{target:{value:'gpt-6-luna'}});
    await act(async()=>pending.resolve());
    expect(screen.queryByText('连接成功')).toBeNull();
    expect(calls.invoke.mock.calls.some(([c])=>['auto_copy','optimize','copy_result','list_history'].includes(c))).toBe(false);
  });

  it('录制时拒绝保留键，Esc 取消不采集也不保存', async () => {
    render(<App/>);
    fireEvent.click(await screen.findByText('全局快捷键'));
    const button = screen.getByLabelText('快捷键');
    fireEvent.click(button);
    await screen.findByText('请按组合键，Esc 取消');
    fireEvent.keyDown(button,{ctrlKey:true,code:'KeyC',key:'c'});
    expect(screen.getByText('该组合保留给编辑操作')).toBeTruthy();
    fireEvent.keyDown(button,{key:'Escape'});
    await waitFor(()=>expect(calls.invoke).toHaveBeenCalledWith('protect_input',{release:1}));
    expect(calls.invoke.mock.calls.some(([cmd])=>['begin_operation','optimize','save_shortcut'].includes(cmd))).toBe(false);
  });

  it('浮窗子项按开关展开，自动复制设置失败维持旧值', async () => {
    render(<App/>);
    fireEvent.click(await screen.findByText('划词浮窗已关闭'));
    expect(screen.queryByRole('slider')).toBeNull();
    fireEvent.click(screen.getByRole('switch'));
    const auto = await screen.findByRole('switch',{name:'生成后自动复制'});
    fireEvent.click(auto);
    await screen.findByText(/未模拟的命令: set_popup_auto_copy/);
    expect(auto.getAttribute('aria-checked')).toBe('true');
    expect(calls.invoke.mock.calls.some(([cmd])=>cmd==='optimize_selection')).toBe(false);
  });

  it('联动下拉、密钥隔离与帮助键盘关闭', async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'test-model' }));
    expect(screen.getByPlaceholderText('••••••••••••')).toBeTruthy();
    fireEvent.change(screen.getByLabelText('API Key'), { target:{value:'草稿'} });
    fireEvent.change(screen.getByLabelText('提供商'), { target:{value:'DeepSeek'} });
    expect((screen.getByLabelText('API Key') as HTMLInputElement).value).toBe('');
    expect(screen.getByDisplayValue('deepseek-flash')).toBeTruthy();
    expect(screen.getByDisplayValue('中')).toBeTruthy();
    const help = screen.getByLabelText('思考等级说明');
    fireEvent.focus(help);
    expect(screen.getByRole('tooltip').textContent).toContain('max');
    fireEvent.keyDown(help, { key:'Escape' });
    expect(screen.queryByRole('tooltip')).toBeNull();
    expect(screen.getByRole('button', { name: 'test-model' })).toBeTruthy();
  });
  it('只保存选择的提供商和档位，切回后还原对应的 Key 和型号', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => command === 'save_settings'
      ? Promise.resolve({ ...initial.settings,provider:'DeepSeek',model:'deepseek-v4-pro',
        profiles:{ ...initial.settings.profiles, DeepSeek:{model:'deepseek-v4-pro',effort:'high'} } }) : fallback(command));
    render(<App />);
    fireEvent.click(await screen.findByRole('button',{name:'test-model'}));
    fireEvent.change(screen.getByLabelText('提供商'),{target:{value:'DeepSeek'}});
    fireEvent.change(screen.getByLabelText('模型'),{target:{value:'deepseek-v4-pro'}});
    fireEvent.change(screen.getByLabelText('思考等级'),{target:{value:'high'}});
    fireEvent.click(screen.getByRole('button',{name:'保存设置'}));
    await screen.findByRole('button',{name:'配置 API Key'});
    expect(calls.invoke).toHaveBeenCalledWith('save_settings',{provider:'DeepSeek',model:'deepseek-v4-pro',effort:'high'});
    fireEvent.change(screen.getByLabelText('提供商'),{target:{value:'OpenAI'}});
    expect(screen.getByDisplayValue('test-model')).toBeTruthy();
    expect(screen.getByPlaceholderText('••••••••••••')).toBeTruthy();
    fireEvent.change(screen.getByLabelText('提供商'),{target:{value:'DeepSeek'}});
    expect(screen.getByDisplayValue('高')).toBeTruthy();
  });
  it('快速调节不透明度后保存失败恢复生效值', async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: 'test-model' }));
    fireEvent.click(screen.getByRole('button',{name:'划词浮窗'}));
    fireEvent.click(screen.getByRole('switch',{name:'划词后自动显示浮窗'}));
    const slider = await screen.findByRole('slider') as HTMLInputElement;
    expect(slider.value).toBe('95');
    for (const value of ['80','100']) fireEvent.change(slider, { target:{value} });
    fireEvent.pointerUp(slider);
    await waitFor(() => expect(slider.value).toBe('95'));
  });
  it('划词开关独立保存，失败不回显已开启，保留其他草稿并避免重复点击', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    const save = deferred<boolean>();
    let attempts = 0;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'set_popup_enabled') return ++attempts === 1 ? Promise.reject('暂时无法保存') : save.promise;
      return fallback(command);
    });
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: '划词浮窗已关闭' }));
    fireEvent.click(screen.getByRole('button',{name:'模型与服务'}));
    await screen.findByDisplayValue('test-model');
    fireEvent.change(screen.getByLabelText('模型'), { target: { value: 'gpt-6-luna' } });
    fireEvent.click(screen.getByRole('button',{name:'划词浮窗'}));
    const toggle = screen.getByRole('switch', { name: '划词后自动显示浮窗' });
    fireEvent.click(toggle);
    await screen.findByText('暂时无法保存');
    expect(toggle.getAttribute('aria-checked')).toBe('false');
    fireEvent.click(toggle);
    fireEvent.click(toggle);
    expect(attempts).toBe(2);
    expect(calls.invoke).toHaveBeenCalledWith('set_popup_enabled', { enabled: true });
    expect(calls.invoke.mock.calls.some(([cmd]) => cmd === 'save_settings')).toBe(false);
    await act(async () => save.resolve(true));
    expect(toggle.getAttribute('aria-checked')).toBe('true');
    fireEvent.click(screen.getByRole('button',{name:'模型与服务'}));
    expect(screen.getByDisplayValue('gpt-6-luna')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '工作台' }));
    expect(screen.getByText('划词浮窗已开启')).toBeTruthy();
    expect(screen.getByText('test-model')).toBeTruthy();
  });

  it('先编辑再读取或保存时只更新生效值，后续草稿保持不动', async () => {
    const read = deferred<typeof initial>();
    const save = deferred<typeof initial.settings>();
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'get_settings') return read.promise;
      if (command === 'save_settings') return save.promise;
      return fallback(command);
    });
    render(<App />);
    expect(screen.getByText('正在读取配置')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '设置' }));
    const model = screen.getByLabelText('模型') as HTMLInputElement;
    const button = screen.getByRole('button', { name: '保存设置' });

    expect(button.hasAttribute('disabled')).toBe(true);
    await act(async () => read.resolve(initial));
    fireEvent.change(model, { target: { value: 'gpt-6-luna' } });
    expect(model.value).toBe('gpt-6-luna');
    fireEvent.click(button);
    fireEvent.click(button);
    expect(calls.invoke.mock.calls.filter(([name]) => name === 'save_settings')).toHaveLength(1);
    fireEvent.change(model, { target: { value: 'test-model' } });
    fireEvent.click(screen.getByRole('button',{name:'历史与隐私'}));
    fireEvent.click(screen.getByRole('switch', { name: '保存本地历史记录' }));
    await act(async () => save.resolve({ ...initial.settings, model: '' }));
    expect(screen.getByText('配置模型')).toBeTruthy();
    expect(model.value).toBe('test-model');
    expect(screen.getByRole('switch').getAttribute('aria-checked')).toBe('true');
    fireEvent.click(screen.getByRole('button',{name:'模型与服务'}));
    expect(screen.getByText(/设置有未保存的更改/)).toBeTruthy();
  });

  it('读取失败时不写入默认值，可重试并从连接入口配置', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    let attempts = 0;
    calls.invoke.mockImplementation((command: string) => command === 'get_settings'
      ? ++attempts === 1 ? Promise.reject('无法读取安全存储') : Promise.resolve({ ...initial, keys: { ...initial.keys, OpenAI:false }, key_configured: false })
      : fallback(command));
    render(<App />);
    fireEvent.click(await screen.findByRole('button', { name: '读取失败' }));
    const save = screen.getByRole('button', { name: '保存设置' });
    fireEvent.click(save);
    expect(calls.invoke.mock.calls.some(([name]) => name === 'save_settings')).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: '重新读取' }));
    await screen.findByRole('button', { name: '配置 API Key' });
    expect(screen.getByDisplayValue('test-model')).toBeTruthy();
    expect(screen.queryByText(/无法读取安全存储/)).toBeNull();
  });

  it('读取后保存新的 Key 更新状态，删除需明确确认', async () => {
    const read = deferred<typeof initial>();
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'get_settings') return read.promise;
      if (command === 'save_key' || command === 'delete_key') return Promise.resolve();
      return fallback(command);
    });
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: '设置' }));
    await act(async () => read.resolve({ ...initial, keys: { ...initial.keys, OpenAI:false }, key_configured: false }));
    fireEvent.change(screen.getByLabelText('API Key'), { target: { value: '合成值' } });
    fireEvent.click(screen.getByRole('button', { name: '保存 Key' }));
    await screen.findByText(/已安全保存/);

    fireEvent.click(screen.getByLabelText('密钥操作'));
    const remove = screen.getByRole('button', { name: '删除 Key' });
    expect(remove.hasAttribute('disabled')).toBe(false);
    fireEvent.click(remove);
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    expect(calls.invoke.mock.calls.some(([name]) => name === 'delete_key')).toBe(false);
    fireEvent.click(remove);
    fireEvent.click(screen.getByRole('button', { name: '确认删除' }));
    await screen.findByRole('button', { name: '配置 API Key' });
    expect(calls.invoke.mock.calls.filter(([name]) => name === 'delete_key')).toHaveLength(1);
    expect(remove.hasAttribute('disabled')).toBe(true);
  });

  it('切页和隐藏都会清空未提交的密钥，保留普通gpt-6-luna', async () => {
    let hide!: () => void;
    calls.listen.mockImplementation((event: string, callback: () => void) => {
      if (event === 'promptly-cancel') hide = callback;
      return Promise.resolve(() => {});
    });
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: '设置' }));
    await screen.findByDisplayValue('test-model');
    fireEvent.change(screen.getByLabelText('模型'), { target: { value: 'gpt-6-luna' } });
    fireEvent.change(screen.getByLabelText('API Key'), { target: { value: '合成值' } });
    fireEvent.click(screen.getByRole('button', { name: '工作台' }));
    fireEvent.click(screen.getByRole('button', { name: '设置' }));
    const key = screen.getByLabelText('API Key') as HTMLInputElement;
    expect(key.value).toBe('');
    fireEvent.change(key, { target: { value: '另一个合成值' } });
    await act(async () => hide());
    expect(key.value).toBe('');
    expect(screen.getByDisplayValue('gpt-6-luna')).toBeTruthy();
    expect(calls.invoke.mock.calls.some(([name]) => name === 'save_key')).toBe(false);
  });

  it('启动快捷键失败可见，成功保存才恢复可用标识', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'get_settings') return Promise.resolve({ ...initial, shortcut_error: '旧快捷键已占用' });
      if (command === 'save_shortcut') return Promise.resolve({ ...initial.settings, shortcut: 'Ctrl+Alt+F12' });
      return fallback(command);
    });
    render(<App />);
    await screen.findByText(/快捷键不可用/);
    fireEvent.click(screen.getByRole('button', { name: '设置' }));
    fireEvent.click(screen.getByRole('button',{name:'快捷键'}));
    fireEvent.click(screen.getByLabelText('快捷键'));
    await screen.findByText('请按组合键，Esc 取消');
    fireEvent.keyDown(screen.getByLabelText('快捷键'),{key:'F12',code:'F12',ctrlKey:true,altKey:true});
    fireEvent.click(screen.getByRole('button', { name: '保存快捷键' }));
    await screen.findByText(/快捷键已更新/);
    fireEvent.click(screen.getByRole('button', { name: '工作台' }));
    expect(screen.queryByText(/快捷键不可用/)).toBeNull();
    expect(screen.getByText(/Ctrl\+Alt\+F12/)).toBeTruthy();
  });
});

describe('本地历史查询', () => {
  const item = (id: number) => ({
    id, original: `原文${id}`, result: `结果${id}`, model: 'test-model',
    mode: 'polish', created_at: '2026-01-01 23:30:00', questions: [`问题${id}`],
  });
  const page = (id: number, next: number | null = null) => ({ items: [item(id)], next_before: next });

  it('预览、复制和取消替换均不改动原稿，模式筛选独立传递', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((cmd, args) => cmd === 'list_history'
      ? Promise.resolve({items:[item(2),item(1)],total:2,matched:2,next_before:null})
      : cmd === 'copy_result' ? Promise.resolve({history_warning:null}) : fallback(cmd,args));
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), {target:{value:'未保存'}});
    fireEvent.click(screen.getByRole('button',{name:'历史记录'}));
    const first = await screen.findByRole('button',{name:/原文2/});
    fireEvent.keyDown(first, {key:'ArrowDown'});
    expect(screen.getByText('问题1')).toBeTruthy();
    fireEvent.click(screen.getByText('复制正文'));
    await screen.findByText('已复制');
    expect(calls.invoke).toHaveBeenCalledWith('copy_result',{text:'结果1',historyId:null});
    fireEvent.doubleClick(first);
    fireEvent.click(screen.getByText('取消'));
    fireEvent.change(screen.getByLabelText('筛选模式'), {target:{value:'enhance'}});
    await waitFor(()=>expect(calls.invoke).toHaveBeenCalledWith('list_history',{mode:'enhance',query:'',beforeId:null}));
    fireEvent.click(screen.getByRole('button',{name:'工作台'}));
    expect(screen.getByDisplayValue('未保存')).toBeTruthy();
  });

  it('确认期间任务完成必须再次确认，目标被移除后不覆盖当前结果', async () => {
    const pending = deferred<ReturnType<typeof result>>();
    let refresh!: (event:{payload:string}) => void;
    calls.listen.mockImplementation(async (event,cb) => { if(event==='promptly-popup-action') refresh=cb; return () => {}; });
    let removed = false;
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((cmd,args) => cmd==='list_history' ? Promise.resolve(removed ? {items:[],next_before:null}:page(3))
      : cmd==='optimize' ? pending.promise : fallback(cmd,args));
    render(<App/>);
    fireEvent.change(screen.getByLabelText('原始需求'), {target:{value:'工作稿'}});
    fireEvent.click(screen.getByRole('button',{name:/开始优化/}));
    await waitFor(()=>expect(calls.invoke.mock.calls.some(([cmd])=>cmd==='optimize')).toBe(true));
    fireEvent.click(screen.getByText('历史记录'));
    fireEvent.click(await screen.findByText('在工作台打开'));
    await act(async()=>pending.resolve(result('完成稿')));
    fireEvent.click(screen.getByText('确认替换'));
    expect(screen.getByRole('dialog')).toBeTruthy();
    removed = true;
    act(()=>refresh({payload:'history'}));
    await screen.findByText('暂无历史记录');
    fireEvent.click(screen.getByText('确认替换'));
    fireEvent.click(screen.getByText('工作台'));
    expect(screen.getByDisplayValue('完成稿')).toBeTruthy();
  });

  it('旧润色记录只读恢复，再次生成使用增强且保留原记录', async () => {
    const old = page(31);
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'list_history') return Promise.resolve(old);
      if (command === 'optimize') return Promise.resolve({ ...result('新结果'), history_id: 32 });
      return fallback(command);
    });
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: '历史记录' }));
    fireEvent.click(await screen.findByRole('button', { name: '在工作台打开' }));
    expect(screen.getByText('由润色模式生成')).toBeTruthy();
    expect(screen.getByRole('button', { name: '增强' }).getAttribute('aria-pressed')).toBe('true');
    expect(calls.invoke.mock.calls.some(([cmd]) => cmd === 'optimize')).toBe(false);
    fireEvent.click(await screen.findByRole('button', { name: /重新生成/ }));
    await screen.findByText('由增强模式生成');
    expect(calls.invoke.mock.calls.filter(([cmd]) => cmd === 'optimize')).toEqual([
      ['optimize', { onProgress: expect.anything(),  ticket: 1, original: '原文31', mode: 'enhance' }],
    ]);
    expect(old.items[0]).toEqual(item(31));
  });

  it('分页追加、查询后查看并按本地时间恢复待确认项', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string, args: { beforeId: number | null }) => {
      if (command === 'list_history') return Promise.resolve(args.beforeId === null ? page(31, 31) : page(1));
      return fallback(command);
    });
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: '历史记录' }));
    fireEvent.click(await screen.findByRole('button', { name: '加载更多' }));
    await screen.findAllByText('原文1');
    expect(screen.getAllByText('原文31')[0]).toBeTruthy();
    expect(calls.invoke).toHaveBeenCalledWith('list_history', { query: '', beforeId: 31 });
    const time = new Intl.DateTimeFormat('zh-CN', {
      year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hourCycle: 'h23',
    }).format(new Date(Date.UTC(2026, 0, 1, 23, 30)));
    expect(screen.getByText(time)).toBeTruthy();
    expect(screen.queryByText('加载更多')).toBeNull();
    fireEvent.doubleClick(screen.getAllByText('原文1')[0]);
    expect(screen.getByDisplayValue('结果1')).toBeTruthy();
    expect(screen.getByText('问题1')).toBeTruthy();
    expect(calls.invoke.mock.calls.some(([name]) => ['auto_copy', 'optimize'].includes(name))).toBe(false);
  });

  it('旧搜索结果迟到不覆盖最新查询，过滤时清空明确包含隐藏记录', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    const old = deferred<ReturnType<typeof page>>();
    let cleared = false;
    calls.invoke.mockImplementation((command: string, args: { query?: string }) => {
      if (command === 'list_history') {
        if (cleared) return Promise.resolve({ items: [], next_before: null });
        return args.query === '' ? old.promise : Promise.resolve(page(8));
      }
      if (command === 'delete_history') { cleared = true; return Promise.resolve(); }
      return fallback(command);
    });
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: '历史记录' }));
    await waitFor(() => expect(calls.invoke).toHaveBeenCalledWith('list_history', { query: '', beforeId: null }));
    expect(screen.getByText('正在读取历史…')).toBeTruthy();
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: '中文%_' } });
    await screen.findAllByText('原文8');
    expect(calls.invoke).toHaveBeenCalledWith('list_history', { query: '中文%_', beforeId: null });
    await act(async () => old.resolve(page(5)));
    expect(screen.queryByText('原文5')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '更多操作' }));
    fireEvent.click(screen.getByRole('button', { name: '清空历史' }));
    expect(screen.getByRole('dialog').textContent).toContain('当前搜索未显示');
    fireEvent.click(screen.getByRole('button', { name: '确认清空' }));
    expect(calls.invoke).toHaveBeenCalledWith('delete_history', { id: null, clearAll: true });
    await screen.findByText('暂无历史记录');
    expect((screen.getByRole('searchbox') as HTMLInputElement).value).toBe('');
  });

  it('失败可重试，删除后的迟到分页不得恢复已删除记录', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    const late = deferred<ReturnType<typeof page>>();
    let count = 0;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'list_history') {
        count++;
        if (count === 1) return Promise.reject('数据库暂不可用');
        if (count === 2) return Promise.resolve({ items: [item(3), item(2)], next_before: 2 });
        return late.promise;
      }
      if (command === 'delete_history') return Promise.resolve();
      return fallback(command);
    });
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: '历史记录' }));
    await screen.findByText('数据库暂不可用');
    expect(screen.queryByText('暂无历史记录')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '重试' }));
    fireEvent.click(await screen.findByRole('button', { name: '加载更多' }));
    fireEvent.click(screen.getAllByRole('button', { name: '删除' })[0]);
    fireEvent.click(screen.getByRole('button', { name: '确认删除' }));
    expect(calls.invoke).toHaveBeenCalledWith('delete_history', { id: 3, clearAll: false });
    await waitFor(() => expect(screen.queryByText('原文3')).toBeNull());
    await act(async () => late.resolve(page(3)));
    expect(screen.queryByText('原文3')).toBeNull();
    expect(screen.getAllByText('原文2')[0]).toBeTruthy();
  });

  it('删除未返回就离开并重进历史，完成后不再显示旧行', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    const removed = deferred<void>();
    let deleted = false;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'list_history') return Promise.resolve(deleted ? { items: [], next_before: null } : page(6));
      if (command === 'delete_history') return removed.promise;
      return fallback(command);
    });
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: '历史记录' }));
    fireEvent.click(await screen.findByRole('button', { name: '删除' }));
    fireEvent.click(screen.getByRole('button', { name: '确认删除' }));
    fireEvent.click(screen.getByRole('button', { name: '设置' }));
    fireEvent.click(screen.getByRole('button', { name: '历史记录' }));
    // 回到历史页时，前一个页面提交的删除仍在执行，不能再读出旧快照。
    await act(async () => { await new Promise((done) => setTimeout(done, 0)); });
    expect(calls.invoke.mock.calls.filter(([name]) => name === 'list_history')).toHaveLength(1);
    deleted = true;
    await act(async () => removed.resolve());
    await screen.findByText('暂无历史记录');
    expect(screen.queryByText('原文6')).toBeNull();
  });

  it('无搜索匹配与空历史分别展示', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => command === 'list_history'
      ? Promise.resolve({ items: [], next_before: null }) : fallback(command));
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: '历史记录' }));
    await screen.findByText('暂无历史记录');
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: '不匹配' } });
    await screen.findByText('没有匹配的记录');
    fireEvent.click(screen.getByRole('button', { name: '清除搜索' }));
    await screen.findByText('暂无历史记录');
  });
});

describe('优化工作区', () => {
  it('仅空闲时的原文区 Ctrl+Enter 可提交，换行、中文输入法和重复按键不提交', async () => {
    const pending = deferred<ReturnType<typeof result>>();
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => command === 'optimize' ? pending.promise : fallback(command));
    render(<App />);
    const input = screen.getByLabelText('原始需求');
    const chord = { key: 'Enter', ctrlKey: true };
    fireEvent.keyDown(input, chord);
    fireEvent.change(input, { target: { value: '需要保留的输入' } });
    expect(fireEvent.keyDown(input, { key: 'Enter' })).toBe(true);
    fireEvent.keyDown(input, { ...chord, isComposing: true });
    fireEvent.keyDown(input, { ...chord, keyCode: 229 });
    fireEvent.keyDown(input, { ...chord, repeat: true });
    fireEvent.keyDown(screen.getByLabelText('优化结果'), chord);
    expect(calls.invoke.mock.calls.some(([command]) => command === 'begin_operation')).toBe(false);
    fireEvent.keyDown(input, chord);
    fireEvent.keyDown(input, chord);
    await waitFor(() => expect(calls.invoke).toHaveBeenCalledWith('optimize', { onProgress: expect.anything(),  ticket: 1, original: '需要保留的输入', mode: 'enhance' }));
    expect(calls.invoke.mock.calls.filter(([command]) => command === 'begin_operation')).toHaveLength(1);
    expect(screen.getByRole('button', { name: '清空工作台' }).hasAttribute('disabled')).toBe(true);
    await act(async () => pending.resolve(result('已完成')));
  });

  it('清空确认可取消，确认后编辑、问题、复制和历史关联均清空，保留持久数据', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'optimize') return Promise.resolve({ ...result('正文'), questions: ['还有问题？'], history_id: 12 });
      if (command === 'auto_copy') return Promise.resolve('copied');
      if (command === 'copy_result') return Promise.resolve({ history_warning: null });
      return fallback(command);
    });
    render(<App />);
    expect(screen.queryByRole('button', { name: '清空工作台' })).toBeNull();
    const input = screen.getByLabelText('原始需求') as HTMLTextAreaElement;
    const output = screen.getByLabelText('优化结果') as HTMLTextAreaElement;
    fireEvent.change(input, { target: { value: '原文' } });
    fireEvent.keyDown(input, { key: 'Enter', ctrlKey: true });
    await screen.findByRole('button', { name: '已复制' });
    const clear = screen.getByRole('button', { name: '清空工作台' });
    fireEvent.click(clear);
    expect(document.activeElement).toBe(screen.getByRole('button', { name: '取消' }));
    fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(output.value).toBe('正文');
    fireEvent.change(output, { target: { value: '正文修改' } });
    fireEvent.click(clear);
    fireEvent.click(screen.getByRole('button', { name: '确认清空' }));
    expect(input.value).toBe('');
    expect(output.value).toBe('');
    expect(document.activeElement).toBe(input);
    expect(screen.queryByText('还有问题？')).toBeNull();
    expect(screen.queryByRole('button', { name: '撤销' })).toBeNull();
    fireEvent.keyDown(output, { key: 'z', ctrlKey: true });
    expect(output.value).toBe('');
    expect(calls.invoke.mock.calls.some(([name]) => ['delete_history','copy_result'].includes(name))).toBe(false);
    fireEvent.change(output, { target: { value: '独立编辑' } });
    fireEvent.click(screen.getByRole('button', { name: '复制' }));
    await screen.findByRole('button', { name: '已复制' });
    expect(calls.invoke).toHaveBeenCalledWith('copy_result', { text: '独立编辑', historyId: null });
  });

  it('改写原文后区分旧结果，失败仍允许查看，恢复原文后解除标记', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    let attempts = 0;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'optimize') return ++attempts === 1 ? Promise.resolve(result('甲的结果')) : Promise.reject('网络请求失败');
      if (command === 'auto_copy') return Promise.resolve('copied');
      return fallback(command);
    });
    render(<App />);
    const input = screen.getByLabelText('原始需求');
    fireEvent.change(input, { target: { value: '甲' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await screen.findByRole('button', { name: '已复制' });
    fireEvent.change(input, { target: { value: '乙' } });
    expect(screen.getByText(/原文已修改/)).toBeTruthy();
    expect(screen.queryByText('已复制')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await screen.findByText(/网络请求失败/);
    expect(screen.getByText(/原文已修改/)).toBeTruthy();
    expect(screen.getByDisplayValue('甲的结果')).toBeTruthy();
    fireEvent.change(input, { target: { value: '甲' } });
    expect(screen.queryByText(/原文已修改/)).toBeNull();
    expect(screen.getByRole('button', { name: /重新生成/ })).toBeTruthy();
  });

  it('查看候选的正文、模式和问题后可保留现有编辑，迟到结果不会触发复制', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    const pending = deferred<{ optimized_text: string; questions: string[] }>();
    calls.invoke.mockImplementation((command: string) => command === 'optimize' ? pending.promise : fallback(command));
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '甲' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(calls.invoke).toHaveBeenCalledWith('optimize', expect.anything()));
    fireEvent.change(screen.getByLabelText('优化结果'), { target: { value: '我的修改' } });
    fireEvent.click(screen.getByRole('button', { name: '简洁' }));
    await act(async () => pending.resolve({ optimized_text: '候选正文', questions: ['候选问题？'] }));
    const preview = screen.getByRole('region', { name: '新结果预览' });
    expect(preview.textContent).toContain('增强');
    expect(preview.textContent).toContain('候选正文');
    expect(preview.textContent).toContain('候选问题？');
    fireEvent.click(screen.getByRole('button', { name: '保留现有编辑' }));
    expect(screen.queryByText('候选正文')).toBeNull();
    expect(screen.getByDisplayValue('我的修改')).toBeTruthy();
    expect(calls.invoke.mock.calls.some(([command]) => command === 'auto_copy')).toBe(false);
  });

  it('首次进入工作台可查看发送、剪贴板和历史说明', async () => {
    calls.invoke.mockImplementation((command: string) => command === 'list_history' ? Promise.resolve({ items: [], next_before: null }) :
      command === 'get_settings' ? Promise.resolve({ ...initial, keys: { ...initial.keys, OpenAI:false }, key_configured: false }) : Promise.resolve(null));
    render(<App />);
    fireEvent.focus(screen.getByRole('button', {name:/全局快捷键/}));
    const privacy = screen.getByText(/选区不可读时使用当前剪贴板/).textContent!;
    expect(privacy).toContain('内容可能过期');
    expect(privacy).toContain('可能立即发送到 OpenAI');
    expect(privacy).toContain('取消无法撤回');
    expect(privacy).toContain('自动复制并覆盖剪贴板');

    const detail = screen.getByText(/OpenAI 可能按其 API 数据政策保留部分内容/);
    expect(detail.getAttribute('role')).toBe('tooltip');
    expect(detail.textContent).toContain('历史默认关闭');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: /历史记录/ }));
    fireEvent.focus(await screen.findByRole('button', {name:/历史保存已/}));
    await waitFor(() => expect(screen.getByText(/删除不保证安全擦除/)).toBeTruthy());
  });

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
      if (command === 'protect_input') return Promise.resolve(1);
    if (command === 'set_history_enabled' || command === 'set_popup_enabled') return Promise.resolve(true);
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
    expect(screen.queryByText('来源：手动输入')).toBeNull();
    expect(screen.getByText('由增强模式生成')).toBeTruthy();
    await waitFor(() => expect(screen.getByRole('button', { name: /重新生成/ }).hasAttribute('disabled')).toBe(false));
    fireEvent.click(screen.getByRole('button', { name: /重新生成/ }));
    await waitFor(() => expect(screen.getByRole('button', { name: '取消' })).toBeTruthy());
    fireEvent.change(screen.getByLabelText('优化结果'), { target: { value: '我的编辑' } });
    fireEvent.click(screen.getByRole('button', { name: '简洁' }));
    expect(screen.getByText('由增强模式生成')).toBeTruthy();
    next.resolve(result('迟到的新结果'));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用新结果' })).toBeTruthy());
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('我的编辑');
    expect(calls.invoke.mock.calls.filter(([command]) => command === 'auto_copy')).toHaveLength(1);
    fireEvent.click(screen.getByRole('button', { name: '使用新结果' }));
    expect(calls.invoke.mock.calls.filter(([command]) => command === 'auto_copy')).toHaveLength(1);
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('迟到的新结果');
    expect(screen.getByText('由增强模式生成')).toBeTruthy();
    expect(screen.getByRole('button', { name: '简洁' }).className).toContain('selected');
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

  it.each([true, false])('新快捷键采集失败时解除旧等待，开始通知送达：%s', async (hasStartNotice) => {
    let started: ((event: { payload: number }) => void) | undefined;
    let receive: ((event?: { payload: number }) => Promise<void>) | undefined;
    let polls = 0;
    const old = deferred<ReturnType<typeof result>>();
    calls.listen.mockImplementation((event: string, handler: typeof started | typeof receive) => {
      if (event === 'promptly-capture-start') started = handler as typeof started;
      if (event === 'promptly-capture') receive = handler as typeof receive;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return ++polls === 1 ? Promise.resolve(null) : Promise.reject('剪贴板为空，请先复制文字');
      if (command === 'optimize') return old.promise;
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '旧请求原文' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(true));
    if (hasStartNotice) act(() => { started!({ payload: 2 }); });
    await act(async () => { await receive!({ payload: 2 }); });
    expect(screen.getByRole('status').textContent).toContain('剪贴板为空');
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).readOnly).toBe(false);
    expect(screen.getByRole('button', { name: /开始优化/ }).hasAttribute('disabled')).toBe(false);
    await act(async () => { old.resolve(result('失效结果')); });
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'auto_copy')).toBe(false);
  });

  it('旧采集通知迟到时不会取消正在启动的新手动请求', async () => {
    let started: ((event: { payload: number }) => void) | undefined;
    let receive: ((event?: { payload: number }) => Promise<void>) | undefined;
    let polls = 0;
    const begin = deferred<{ ticket: number; clipboard_marker: null }>();
    calls.listen.mockImplementation((event: string, handler: typeof started | typeof receive) => {
      if (event === 'promptly-capture-start') started = handler as typeof started;
      if (event === 'promptly-capture') receive = handler as typeof receive;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return ++polls === 1 ? Promise.resolve(null) : Promise.reject('旧采集失败');
      if (command === 'begin_operation') return begin.promise;
      if (command === 'optimize') return Promise.resolve(result('新手动结果'));
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '新的手动输入' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command]) => command === 'begin_operation')).toBe(true));
    act(() => { started!({ payload: 1 }); });
    await act(async () => { await receive!({ payload: 1 }); });
    await act(async () => { begin.resolve({ ticket: 2, clipboard_marker: null }); });
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('新手动结果'));
  });

  it('较旧的采集票据不会中断已开始的新手动请求', async () => {
    let started: ((event: { payload: number }) => void) | undefined;
    let receive: ((event?: { payload: number }) => Promise<void>) | undefined;
    let polls = 0;
    const newer = deferred<ReturnType<typeof result>>();
    calls.listen.mockImplementation((event: string, handler: typeof started | typeof receive) => {
      if (event === 'promptly-capture-start') started = handler as typeof started;
      if (event === 'promptly-capture') receive = handler as typeof receive;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return ++polls === 1 ? Promise.resolve(null) : Promise.reject('旧采集失败');
      if (command === 'begin_operation') return Promise.resolve({ ticket: 3, clipboard_marker: null });
      if (command === 'optimize') return newer.promise;
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '新的手动请求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(true));
    act(() => { started!({ payload: 2 }); });
    await act(async () => { await receive!({ payload: 2 }); });
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).readOnly).toBe(true);
    await act(async () => { newer.resolve(result('新手动结果')); });
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('新手动结果'));
  });

  it('旧请求的启动响应迟到时不覆盖新采集失败提示', async () => {
    let receive: ((event?: { payload: number }) => Promise<void>) | undefined;
    let polls = 0;
    const begin = deferred<{ ticket: number; clipboard_marker: null }>();
    calls.listen.mockImplementation((event: string, handler: typeof receive) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return ++polls === 1 ? Promise.resolve(null) : Promise.reject('新采集失败');
      if (command === 'begin_operation') return begin.promise;
      if (command === 'optimize') return Promise.reject('旧请求已取消');
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '旧请求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command]) => command === 'begin_operation')).toBe(true));
    await act(async () => { await receive!({ payload: 2 }); });
    await act(async () => { begin.resolve({ ticket: 1, clipboard_marker: null }); });
    await waitFor(() => expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).readOnly).toBe(false));
    expect(screen.getByRole('status').textContent).toContain('新采集失败');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(false);
  });

  it('取消后重新生成使用相同原文和新模式，旧响应不覆盖新结果', async () => {
    const old = deferred<ReturnType<typeof result>>();
    let ticket = 0;
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string, args: { ticket?: number } | undefined) => {
      if (command === 'begin_operation') return Promise.resolve({ ticket: ++ticket, clipboard_marker: null });
      if (command === 'optimize') return args?.ticket === 1 ? old.promise : Promise.resolve(result('新模式的结果'));
      return fallback(command);
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '不会重新读取的原文' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(true));
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    await waitFor(() => expect(screen.getByRole('button', { name: /开始优化/ }).hasAttribute('disabled')).toBe(false));
    fireEvent.click(screen.getByRole('button', { name: '简洁' }));
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('新模式的结果'));
    await act(async () => { old.resolve(result('过期结果')); });
    const requests = calls.invoke.mock.calls.filter(([command]) => command === 'optimize');
    expect(requests[1][1]).toMatchObject({ original: '不会重新读取的原文', mode: 'concise' });
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('新模式的结果');
    expect(calls.invoke.mock.calls.filter(([command]) => command === 'auto_copy')).toHaveLength(1);
  });

  it('打开历史记录后，旧请求不能覆盖记录或触发自动复制', async () => {
    const pending = deferred<ReturnType<typeof result>>();
    const cancel = deferred<void>();
    const record = { id: 7, original: '历史原文', result: '历史结果', mode: 'concise', model: 'test-model', created_at: '2026-01-01' };
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'optimize') return pending.promise;
      if (command === 'cancel_operation') return cancel.promise;
      if (command === 'list_history') return Promise.resolve({ items: [record], next_before: null });
      return fallback(command);
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '新请求原文' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(true));
    fireEvent.click(screen.getByRole('button', { name: /历史记录/ }));
    await waitFor(() => expect(screen.getByRole('button', { name: '在工作台打开' })).toBeTruthy());
    fireEvent.click(screen.getByRole('button', { name: '在工作台打开' }));
    fireEvent.click(screen.getByRole('button', { name:'确认替换' }));
    expect(screen.getByText('来源：历史记录')).toBeTruthy();
    expect(screen.getByRole('button', { name: /切换记录中/ }).hasAttribute('disabled')).toBe(true);
    expect(screen.queryByText('正在优化…')).toBeNull();
    await act(async () => { pending.resolve(result('迟到结果')); cancel.resolve(); });
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('历史原文');
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('历史结果');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'auto_copy')).toBe(false);
    await waitFor(() => expect(screen.getByRole('button', { name: /重新生成/ }).hasAttribute('disabled')).toBe(false));
  });

  it('历史界面可删除单条并清空剩余记录', async () => {
    let records = [
      { id: 1, original: '第一条原文', result: '第一条结果', mode: 'polish', model: 'test-model', created_at: '2026-01-01' },
      { id: 2, original: '第二条原文', result: '第二条结果', mode: 'concise', model: 'test-model', created_at: '2026-01-02' },
    ];
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string, args: { id?: number | null } | undefined) => {
      if (command === 'list_history') return Promise.resolve({ items: [...records], next_before: null });
      if (command === 'delete_history') { records = args?.id == null ? [] : records.filter((record) => record.id !== args.id); return Promise.resolve(); }
      return fallback(command);
    });
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: /历史记录/ }));
    await waitFor(() => expect(screen.getAllByText('第一条原文')[0]).toBeTruthy());
    fireEvent.click(screen.getAllByRole('button', { name: '删除' })[0]);
    expect(calls.invoke.mock.calls.some(([name]) => name === 'delete_history')).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    expect(screen.getAllByText('第一条原文')[0]).toBeTruthy();
    fireEvent.click(screen.getAllByRole('button', { name: '删除' })[0]);
    fireEvent.click(screen.getByRole('button', { name: '确认删除' }));
    await waitFor(() => expect(screen.queryByText('第一条原文')).toBeNull());
    expect(screen.getAllByText('第二条原文')[0]).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '更多操作' }));
    fireEvent.click(screen.getByRole('button', { name: '清空历史' }));
    fireEvent.click(screen.getByRole('button', { name: '确认清空' }));
    await waitFor(() => expect(screen.getByText('暂无历史记录')).toBeTruthy());
    fireEvent.click(screen.getByRole('button', { name: '更多操作' }));
    expect(screen.getByRole('button', { name: '清空历史' }).hasAttribute('disabled')).toBe(true);
  });

  it('快捷键捕获标明剪贴板来源并使用捕获快照', async () => {
    let receive: (() => Promise<void>) | undefined;
    const marker = { sequence: 8, owner: 'owner', formats: [13], digest: 'snapshot-hash' };
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => { if (event === 'promptly-capture') receive = handler; return Promise.resolve(() => {}); });
    let captured = false;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'protect_input') return Promise.resolve(1);
    if (command === 'set_history_enabled' || command === 'set_popup_enabled') return Promise.resolve(true);
    if (command === 'get_settings') return Promise.resolve(initial);
      if (command === 'take_capture') {
        if (!captured) { captured = true; return Promise.resolve(null); }
        return Promise.resolve({ text: '已复制的文本', source: '剪贴板', clipboard_marker: marker, ticket: 5 });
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
    expect(calls.invoke.mock.calls.some(([command, args]) => command === 'begin_operation' && args?.captureTicket === 5 && args?.clipboardMarker === marker)).toBe(true);
  });

  it('剪贴板兜底展示原文、来源和取消，并将原文作为唯一请求输入', async () => {
    let receive: (() => Promise<void>) | undefined;
    let polls = 0;
    const pending = deferred<ReturnType<typeof result>>();
    const text = '预先复制的中文\n第二行';
    const marker = { sequence: 8, owner: 'owner', formats: [13], digest: 'snapshot-hash' };
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return Promise.resolve(++polls === 1 ? null : { text, source: '剪贴板', clipboard_marker: marker, ticket: 5 });
      if (command === 'optimize') return pending.promise;
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    fireEvent.click(screen.getByRole('button', { name: '简洁' }));
    await act(async () => { await receive!(); });
    await waitFor(() => expect(screen.getByRole('button', { name: '取消' })).toBeTruthy());
    expect(calls.invoke.mock.calls.find(([cmd]) => cmd === 'optimize')?.[1]?.mode).toBe('concise');
    expect(screen.getByText('来源：剪贴板')).toBeTruthy();
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe(text);
    expect(calls.invoke.mock.calls.find(([command]) => command === 'optimize')?.[1]?.original).toBe(text);
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    await act(async () => { pending.resolve(result('取消后不能展示')); });
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'auto_copy')).toBe(false);
  });

  it('手动开始新请求后，迟到的快捷键采集不会覆盖原文', async () => {
    let receive: (() => Promise<void>) | undefined;
    const capture = deferred<{ text: string; source: string; clipboard_marker: null; ticket: number }>();
    const pending = deferred<ReturnType<typeof result>>();
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    let polls = 0;
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return ++polls === 1 ? Promise.resolve(null) : capture.promise;
      if (command === 'optimize') return pending.promise;
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    const event = receive!();
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '手动输入的新请求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(true));
    await act(async () => { capture.resolve({ text: '迟到的旧采集', source: '剪贴板', clipboard_marker: null, ticket: 1 }); await event; });
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('手动输入的新请求');
    expect(calls.invoke.mock.calls.filter(([command]) => command === 'begin_operation')).toHaveLength(1);
  });

  it('等待快捷键采集时手动输入，迟到的采集不会覆盖或发送输入', async () => {
    let receive: (() => Promise<void>) | undefined;
    const capture = deferred<{ text: string; source: string; clipboard_marker: null; ticket: number }>();
    let polls = 0;
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return ++polls === 1 ? Promise.resolve(null) : capture.promise;
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    const event = receive!();
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '我正在输入的内容' } });
    await act(async () => { capture.resolve({ text: '迟到的采集', source: '剪贴板', clipboard_marker: null, ticket: 1 }); await event; });
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('我正在输入的内容');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'begin_operation' || command === 'optimize')).toBe(false);
  });

  it('快捷键票据校验期间原文变化时不覆盖输入或发送请求', async () => {
    let receive: (() => Promise<void>) | undefined;
    const start = deferred<{ ticket: number; clipboard_marker: null }>();
    let polls = 0;
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return Promise.resolve(++polls === 1 ? null : { text: '采集的内容', source: '剪贴板', clipboard_marker: null, ticket: 1 });
      if (command === 'begin_operation') return start.promise;
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    await act(async () => { await receive!(); });
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command]) => command === 'begin_operation')).toBe(true));
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '校验期间的输入' } });
    await act(async () => { start.resolve({ ticket: 1, clipboard_marker: null }); });
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('校验期间的输入');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(false);
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('已保留手动输入'));
  });

  it('快捷键触发后采集尚未完成时手动输入，不使用迟到内容', async () => {
    let started: ((event: { payload: number }) => void) | undefined;
    let receive: (() => Promise<void>) | undefined;
    let polls = 0;
    calls.listen.mockImplementation((event: string, handler: typeof started | typeof receive) => {
      if (event === 'promptly-capture-start') started = handler as typeof started;
      if (event === 'promptly-capture') receive = handler as typeof receive;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return Promise.resolve(++polls === 1 ? null : { text: '较早的采集', source: '剪贴板', clipboard_marker: null, ticket: 7 });
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    expect(started).toBeDefined();
    act(() => { started!({ payload: 7 }); });
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '采集期间输入' } });
    await act(async () => { await receive!(); });
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('采集期间输入');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'begin_operation' || command === 'optimize')).toBe(false);
  });

  it.each([{ session: 1, revision: 0 }, null, { session: 2, revision: 1 }])('采集开始通知丢失时保留手动输入，基准：%s', async (baseline) => {
    let receive: (() => Promise<void>) | undefined;
    let polls = 0;
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return Promise.resolve(++polls === 1 ? null : { text: '旧采集', source: '剪贴板', clipboard_marker: null, ticket: 7, editor_baseline: baseline });
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '开始通知丢失后的输入' } });
    await act(async () => { await receive!(); });
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('开始通知丢失后的输入');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'begin_operation' || command === 'optimize')).toBe(false);
  });

  it('开始通知丢失但编辑发生在触发之前时，版本一致仍自动优化', async () => {
    let receive: (() => Promise<void>) | undefined;
    let polls = 0;
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return Promise.resolve(++polls === 1 ? null : { text: '用户主动采集', source: '剪贴板', clipboard_marker: null, ticket: 8, editor_baseline: { session: 1, revision: 1 } });
      if (command === 'optimize') return Promise.resolve(result('新结果'));
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '触发前输入' } });
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command, args]) => command === 'note_editor_edit' && JSON.stringify(args) === JSON.stringify({ session: 1, revision: 1, resultRevision: 0 }))).toBe(true));
    await act(async () => { await receive!(); });
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('新结果'));
    expect(calls.invoke.mock.calls.find(([command]) => command === 'optimize')?.[1]?.original).toBe('用户主动采集');
  });

  it('编辑版本尚未同步时保留输入，重试后可使用新的采集', async () => {
    let receive: (() => Promise<void>) | undefined;
    let polls = 0;
    const editNotice = deferred<void>();
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'note_editor_edit') return editNotice.promise;
      if (command === 'take_capture') {
        polls++;
        return Promise.resolve(polls === 1 ? null : { text: '新的采集', source: '剪贴板', clipboard_marker: null, ticket: polls, editor_baseline: { session: 1, revision: polls === 2 ? 0 : 1 } });
      }
      if (command === 'optimize') return Promise.resolve(result('新结果'));
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '先前手动输入' } });
    await act(async () => { await receive!(); });
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('先前手动输入');
    expect(screen.getByRole('status').textContent).toContain('请重新触发快捷键');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(false);
    await act(async () => { editNotice.resolve(); });
    await act(async () => { await receive!(); });
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('新结果'));
  });

  it('编辑会话失效时重新注册，同步后可再次触发', async () => {
    let receive: (() => Promise<void>) | undefined;
    let polls = 0;
    let session = 0;
    let notes = 0;
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'register_editor') return Promise.resolve(++session);
      if (command === 'note_editor_edit') return ++notes === 1 ? Promise.reject('编辑会话已失效') : Promise.resolve();
      if (command === 'take_capture') {
        polls++;
        return Promise.resolve(polls === 1 ? null : { text: '新采集', source: '剪贴板', clipboard_marker: null, ticket: polls, editor_baseline: { session: polls === 2 ? 1 : 2, revision: 1, result_revision: 0 } });
      }
      if (command === 'optimize') return Promise.resolve(result('新结果'));
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '手动输入' } });
    await waitFor(() => expect(notes).toBe(1));
    await act(async () => { await receive!(); });
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('手动输入');
    await waitFor(() => expect(notes).toBe(2));
    expect(session).toBe(2);
    await act(async () => { await receive!(); });
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('新结果'));
  });

  it.each([[true, 1], [false, 1], [false, undefined]])('快捷键采集期间编辑旧结果时保留候选，通知：%s，结果基准：%s', async (hasStartNotice, resultRevision) => {
    let started: ((event: { payload: number }) => void) | undefined;
    let receive: (() => Promise<void>) | undefined;
    let polls = 0;
    let generated = 0;
    calls.listen.mockImplementation((event: string, handler: typeof started | typeof receive) => {
      if (event === 'promptly-capture-start') started = handler as typeof started;
      if (event === 'promptly-capture') receive = handler as typeof receive;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string, args: { captureTicket?: number } | undefined) => {
      if (command === 'take_capture') return Promise.resolve(++polls === 1 ? null : { text: '新的原文', source: '剪贴板', clipboard_marker: null, ticket: 2, editor_baseline: { session: 1, revision: 1, result_revision: resultRevision } });
      if (command === 'begin_operation') return Promise.resolve({ ticket: args?.captureTicket ?? 1, clipboard_marker: null });
      if (command === 'optimize') return Promise.resolve(result(++generated === 1 ? '原结果' : '新结果'));
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '初始原文' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('原结果'));
    await waitFor(() => expect(screen.getByRole('button', { name: /重新生成/ }).hasAttribute('disabled')).toBe(false));
    if (hasStartNotice) act(() => { started!({ payload: 2 }); });
    fireEvent.change(screen.getByLabelText('优化结果'), { target: { value: '采集期间的编辑' } });
    await act(async () => { await receive!(); });
    await waitFor(() => expect(screen.getByRole('button', { name: '使用新结果' })).toBeTruthy());
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('采集期间的编辑');
    expect(calls.invoke.mock.calls.filter(([command]) => command === 'auto_copy')).toHaveLength(1);
  });

  it('手动编辑后再次主动触发快捷键，采用最新一次采集', async () => {
    let started: ((event: { payload: number }) => void) | undefined;
    let receive: (() => Promise<void>) | undefined;
    let polls = 0;
    calls.listen.mockImplementation((event: string, handler: typeof started | typeof receive) => {
      if (event === 'promptly-capture-start') started = handler as typeof started;
      if (event === 'promptly-capture') receive = handler as typeof receive;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string, args: { captureTicket?: number } | undefined) => {
      if (command === 'take_capture') return Promise.resolve(++polls === 1 ? null : { text: '新采集内容', source: '剪贴板', clipboard_marker: null, ticket: 8, editor_baseline: { session: 1, revision: 1 } });
      if (command === 'begin_operation') return Promise.resolve({ ticket: args?.captureTicket ?? 1, clipboard_marker: null });
      if (command === 'optimize') return Promise.resolve(result('新结果'));
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    act(() => { started!({ payload: 7 }); });
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '手动编辑' } });
    act(() => { started!({ payload: 8 }); started!({ payload: 7 }); });
    await act(async () => { await receive!(); });
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('新结果'));
    expect(calls.invoke.mock.calls.find(([command]) => command === 'optimize')?.[1]?.original).toBe('新采集内容');
  });

  it('再次触发快捷键后，旧请求的迟到结果不会覆盖或复制', async () => {
    let receive: (() => Promise<void>) | undefined;
    let polls = 0;
    const old = deferred<ReturnType<typeof result>>();
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string, args: { ticket?: number; captureTicket?: number } | undefined) => {
      if (command === 'take_capture') {
        polls++;
        return Promise.resolve(polls === 1 ? null : { text: polls === 2 ? '旧原文' : '新原文', source: '剪贴板', clipboard_marker: null, ticket: polls - 1 });
      }
      if (command === 'begin_operation') return Promise.resolve({ ticket: args?.captureTicket, clipboard_marker: null });
      if (command === 'optimize') return args?.ticket === 1 ? old.promise : Promise.resolve(result('新结果'));
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    await act(async () => { await receive!(); });
    await waitFor(() => expect(calls.invoke.mock.calls.some(([command, args]) => command === 'optimize' && args?.ticket === 1)).toBe(true));
    await act(async () => { await receive!(); });
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('新结果'));
    await act(async () => { old.resolve(result('过期结果')); });
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('新原文');
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('新结果');
    const copies = calls.invoke.mock.calls.filter(([command]) => command === 'auto_copy');
    expect(copies).toHaveLength(1);
    expect(copies[0][1]?.text).toBe('新结果');
  });

  it('失效的快捷键票据不会替换工作区原文', async () => {
    let receive: (() => Promise<void>) | undefined;
    let polls = 0;
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string, args: { fromCapture?: boolean } | undefined) => {
      if (command === 'take_capture') return Promise.resolve(++polls === 1 ? null : { text: '过期采集', source: '剪贴板', clipboard_marker: null, ticket: 1, editor_baseline: { session: 1, revision: 1 } });
      if (command === 'begin_operation' && args?.fromCapture) return Promise.reject('请求已取消或被新请求取代');
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '正在编辑的原文' } });
    await act(async () => { await receive!(); });
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('请求已取消'));
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('正在编辑的原文');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(false);
  });

  it('没有可用剪贴板文本时显示原因，不发送优化请求', async () => {
    let receive: (() => Promise<void>) | undefined;
    let polls = 0;
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return ++polls === 1 ? Promise.resolve(null) : Promise.reject('剪贴板没有可用文本，请先复制');
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    await act(async () => { await receive!(); });
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('请先复制'));
    expect(calls.invoke.mock.calls.some(([command]) => command === 'optimize')).toBe(false);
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

  it('空闲隐藏不会误报取消或清空编辑内容', async () => {
    let close!: () => void;
    calls.listen.mockImplementation((event: string, handler: () => void) => {
      if (event === 'promptly-cancel') close = handler;
      return Promise.resolve(() => {});
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '仍在编写' } });
    await act(async () => close());
    expect(screen.queryByText(/已取消/)).toBeNull();
    expect(screen.getByDisplayValue('仍在编写')).toBeTruthy();
  });

  it.each([true, false])('旧任务手动复制返回不覆盖新结果的反馈，旧复制成功：%s', async (succeeded) => {
    const fallback = calls.invoke.getMockImplementation()!;
    const previous = deferred<void>();
    let number = 0;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'optimize') return Promise.resolve(result(`正文${++number}`));
      if (command === 'copy_result') return previous.promise.then(() => {
        if (!succeeded) throw '旧复制失败';
        return { history_warning: '旧历史保存失败' };
      });
      if (command === 'auto_copy') return Promise.resolve(number === 2 ? 'copied' : 'skipped');
      return fallback(command);
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '原文' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await screen.findByDisplayValue('正文1');
    fireEvent.click(screen.getByRole('button', { name: '复制' }));
    fireEvent.click(screen.getByRole('button', { name: /重新生成/ }));
    await screen.findByDisplayValue('正文2');
    await act(async () => previous.resolve());
    expect(screen.queryByText(/已自动复制/)).toBeNull();
    expect(screen.queryByText(/旧历史保存失败/)).toBeNull();
    expect(screen.getByRole('button', { name: '已复制' })).toBeTruthy();
  });

  it('同时保留历史写入和自动复制的错误', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'optimize') return Promise.resolve({ ...result('仍可用'), history_warning: '无法保存历史记录' });
      if (command === 'auto_copy') return Promise.reject('无法写入剪贴板');
      return fallback(command);
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '待处理' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    const status = await screen.findByRole('status');
    expect(status.textContent).toContain('无法保存历史记录');
    expect(status.textContent).toContain('无法写入剪贴板');
    expect(screen.getByDisplayValue('仍可用')).toBeTruthy();
  });

  it('保存密钥后清空输入框，不回显已保存内容', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => command === 'save_key' ? Promise.resolve() : fallback(command));
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: /设置/ }));
    const input = await screen.findByPlaceholderText('••••••••••••') as HTMLInputElement;
    fireEvent.change(input, { target: { value: 'not-a-real-key' } });
    fireEvent.click(screen.getByRole('button', { name: '保存 Key' }));
    await waitFor(() => expect(input.value).toBe(''));
    expect(input.type).toBe('password');
  });

  it('安全存储拒绝时显示失败并清空本次提交的密钥', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => command === 'save_key' ? Promise.reject('无法安全保存 API Key') : fallback(command));
    render(<App />);
    fireEvent.click(screen.getByRole('button', { name: /设置/ }));
    const input = await screen.findByPlaceholderText('••••••••••••') as HTMLInputElement;
    fireEvent.change(input, { target: { value: 'synthetic-secret' } });
    fireEvent.click(screen.getByRole('button', { name: '保存 Key' }));
    await waitFor(() => expect(input.value).toBe(''));
    expect((await screen.findByRole('status')).textContent).toContain('无法安全保存 API Key');
    expect(screen.getByRole('status').textContent).not.toContain('synthetic-secret');
  });

  it('只有自动复制成功才显示已复制，编辑后清除状态', async () => {
    const marker = { sequence: 5, owner: '1a', formats: [13], digest: 'example-hash' };
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'protect_input') return Promise.resolve(1);
    if (command === 'set_history_enabled' || command === 'set_popup_enabled') return Promise.resolve(true);
    if (command === 'get_settings') return Promise.resolve(initial);
      if (command === 'take_capture') return Promise.resolve(null);
      if (command === 'begin_operation') return Promise.resolve({ ticket: 1, clipboard_marker: marker });
      if (command === 'optimize') return Promise.resolve({ ...result('生成正文'), questions: ['需要确认的内容'] });
      if (command === 'auto_copy') return Promise.resolve('copied');
      return Promise.resolve();
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '需求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(screen.getByRole('button', { name: '已复制' })).toBeTruthy());
    expect(calls.invoke.mock.calls.some(([command, args]) => command === 'auto_copy' && args?.text === '生成正文')).toBe(true);
    expect(screen.getByText('需要确认的内容')).toBeTruthy();
    fireEvent.change(screen.getByLabelText('优化结果'), { target: { value: '修改后的正文' } });
    expect(screen.getByRole('button', { name: '复制' })).toBeTruthy();
    expect(screen.queryByText(/已自动复制/)).toBeNull();
    fireEvent.change(screen.getByLabelText('优化结果'), { target: { value: '    \n' } });
    expect(screen.getByRole('button', { name:'复制' }).hasAttribute('disabled')).toBe(true);
    expect(calls.invoke.mock.calls.some(([command]) => command === 'copy_result')).toBe(false);
  });

  it('自动复制正在核对时暂不允许修改或再次复制新结果', async () => {
    const pendingCopy = deferred<'skipped'>();
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'optimize') return Promise.resolve(result('待复制正文'));
      if (command === 'auto_copy') return pendingCopy.promise;
      return fallback(command);
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '需求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).readOnly).toBe(true));
    expect(screen.getByRole('button', { name: '复制中…' }).hasAttribute('disabled')).toBe(true);
    await act(async () => { pendingCopy.resolve('skipped'); });
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).readOnly).toBe(false);
    expect(screen.getByRole('button', { name: '复制' }).hasAttribute('disabled')).toBe(false);
  });

  it('自动复制清空后失败时保留结果并提示原剪贴板可能已变化', async () => {
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'optimize') return Promise.resolve(result('需要保留的结果'));
      if (command === 'auto_copy') return Promise.reject('写入剪贴板失败；原内容可能已被清空');
      return fallback(command);
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '需求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('原内容可能已被清空'));
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('需要保留的结果');
    expect(screen.getByRole('button', { name: '复制' }).hasAttribute('disabled')).toBe(false);
  });

  it('手动复制返回前编辑结果，不会将新内容误标为已复制', async () => {
    const pending = deferred<{ history_warning: null }>();
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'optimize') return Promise.resolve(result('原结果'));
      if (command === 'copy_result') return pending.promise;
      return fallback(command);
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '需求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('原结果'));
    fireEvent.click(screen.getByRole('button', { name: '复制' }));
    fireEvent.change(screen.getByLabelText('优化结果'), { target: { value: '修改后的结果' } });
    await act(async () => { pending.resolve({ history_warning: null }); });
    expect(screen.getByRole('button', { name: '复制' })).toBeTruthy();
    expect(screen.getByRole('status').textContent).toContain('请再次复制');
  });

  it('切换模式重新生成使用原文，并且复制仅包含编辑后的正文', async () => {
    let ticket = 0;
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'begin_operation') return Promise.resolve({ ticket: ++ticket, clipboard_marker: null });
      if (command === 'optimize') return Promise.resolve({ ...result(`第 ${ticket} 版`), questions: ['需要确认什么？'] });
      if (command === 'copy_result') return Promise.resolve({ history_warning: null });
      return fallback(command);
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '最初需求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(screen.getByRole('button', { name: /重新生成/ }).hasAttribute('disabled')).toBe(false));
    fireEvent.click(screen.getByRole('button', { name: '简洁' }));
    fireEvent.click(screen.getByRole('button', { name: /重新生成/ }));
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('第 2 版'));
    const requests = calls.invoke.mock.calls.filter(([command]) => command === 'optimize');
    expect(screen.getByText('由简洁模式生成')).toBeTruthy();
    expect(requests[0][1]).toMatchObject({ original: '最初需求', mode: 'enhance' });
    expect(requests[1][1]).toMatchObject({ original: '最初需求', mode: 'concise' });
    fireEvent.change(screen.getByLabelText('优化结果'), { target: { value: '编辑后的正文' } });
    fireEvent.click(screen.getByRole('button', { name: '复制' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '已复制' })).toBeTruthy());
    const copy = calls.invoke.mock.calls.find(([command]) => command === 'copy_result');
    expect(copy?.[1]?.text).toBe('编辑后的正文');
    expect(screen.getByText('需要确认什么？')).toBeTruthy();
  });

  it('结果编辑支持按钮及键盘撤销和重做，新结果清除旧编辑历史', async () => {
    let count = 0;
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => command === 'optimize' ? Promise.resolve(result(++count === 1 ? '生成原稿' : '新的生成结果')) : fallback(command));
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '原始需求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    const editor = screen.getByLabelText('优化结果') as HTMLTextAreaElement;
    await waitFor(() => expect(editor.value).toBe('生成原稿'));
    await waitFor(() => expect(screen.getByRole('button', { name: /重新生成/ }).hasAttribute('disabled')).toBe(false));
    fireEvent.change(editor, { target: { value: '第一次编辑' } });
    fireEvent.change(editor, { target: { value: '第二次编辑' } });
    fireEvent.click(screen.getByRole('button', { name: '撤销' }));
    expect(editor.value).toBe('第一次编辑');
    fireEvent.keyDown(editor, { key: 'z', ctrlKey: true });
    expect(editor.value).toBe('生成原稿');
    fireEvent.keyDown(editor, { key: 'y', ctrlKey: true });
    expect(editor.value).toBe('第一次编辑');
    fireEvent.change(editor, { target: { value: '新的编辑' } });
    expect(screen.getByRole('button', { name: '重做' }).hasAttribute('disabled')).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: /重新生成/ }));
    await waitFor(() => expect(editor.value).toBe('新的生成结果'));
    expect(screen.getByRole('button', { name: '撤销' }).hasAttribute('disabled')).toBe(true);
    fireEvent.keyDown(editor, { key: 'z', ctrlKey: true });
    expect(editor.value).toBe('新的生成结果');
  });

  it.each([
    'API Key 无效或没有模型访问权限',
    'OpenAI 接口返回重定向（HTTP 307），请求未转发',
    '请求受限或账户额度不足，请稍后重试并检查账户',
    '请求超时，请重试',
    '模型拒绝处理该请求',
    '模型响应未完成，请重试',
    '模型结果为空',
    '模型结果格式不正确',
  ])('模型错误“%s”保留原文且不自动复制', async (reason) => {
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => command === 'optimize' ? Promise.reject(reason) : fallback(command));
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '不能丢失的原文' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain(reason));
    expect((screen.getByLabelText('原始需求') as HTMLTextAreaElement).value).toBe('不能丢失的原文');
    expect(calls.invoke.mock.calls.some(([command]) => command === 'auto_copy')).toBe(false);
  });

  it('复制失败时保留正文，允许用户重试', async () => {
    let attempts = 0;
    const fallback = calls.invoke.getMockImplementation()!;
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'optimize') return Promise.resolve(result('可重试的正文'));
      if (command === 'copy_result') return ++attempts === 1 ? Promise.reject('剪贴板不可用') : Promise.resolve({ history_warning: null });
      return fallback(command);
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '需求' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('可重试的正文'));
    fireEvent.click(screen.getByRole('button', { name: '复制' }));
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('剪贴板不可用'));
    expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('可重试的正文');
    fireEvent.click(screen.getByRole('button', { name: '复制' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '已复制' })).toBeTruthy());
  });

  it('采集不到选区和剪贴板后仍可手动输入、优化和复制', async () => {
    let receive: (() => Promise<void>) | undefined;
    let polls = 0;
    const fallback = calls.invoke.getMockImplementation()!;
    calls.listen.mockImplementation((event: string, handler: () => Promise<void>) => {
      if (event === 'promptly-capture') receive = handler;
      return Promise.resolve(() => {});
    });
    calls.invoke.mockImplementation((command: string) => {
      if (command === 'take_capture') return ++polls === 1 ? Promise.resolve(null) : Promise.reject('剪贴板为空，请先复制文字');
      if (command === 'optimize') return Promise.resolve(result('手动输入的优化结果'));
      if (command === 'copy_result') return Promise.resolve({ history_warning: null });
      return fallback(command);
    });
    render(<App />);
    await waitFor(() => expect(polls).toBe(1));
    await act(async () => { await receive!(); });
    expect(screen.getByRole('status').textContent).toContain('剪贴板为空');
    fireEvent.change(screen.getByLabelText('原始需求'), { target: { value: '手动输入原文' } });
    fireEvent.click(screen.getByRole('button', { name: /开始优化/ }));
    await waitFor(() => expect((screen.getByLabelText('优化结果') as HTMLTextAreaElement).value).toBe('手动输入的优化结果'));
    expect(calls.invoke.mock.calls.find(([command]) => command === 'optimize')?.[1]?.original).toBe('手动输入原文');
    fireEvent.click(screen.getByRole('button', { name: '复制' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '已复制' })).toBeTruthy());
  });
});
