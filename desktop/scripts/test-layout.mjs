// 直接渲染打包页面。所有资源由测试进程从 dist 提供，不连接服务或访问 Windows 用户数据。
import { strict as assert } from 'node:assert';
import { mkdir, readdir } from 'node:fs/promises';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const dist = join(root, 'dist');
const output = join(root, 'src-tauri', 'target', 'layout');
const origin = 'http://127.0.0.1';
const files = new Map();
for (const file of await readdir(dist, { withFileTypes: true, recursive: true })) {
  if (!file.isFile()) continue;
  const path = join(file.parentPath, file.name);
  files.set('/' + relative(dist, path).replaceAll('\\', '/'), path);
}
assert.ok(files.has('/index.html'), '请先运行 npm run build');
await mkdir(output, { recursive: true });

/** 固定模拟 IPC 只存在于测试浏览器中，防止真实应用误用测试数据。 */
function mockDesktop() {
  let ticket = 0;
  const sample = {
    original: '帮我整理一份项目周报，重点说下进度、遇到的问题和下周的工作，不要超过 500 字。',
    result: '请撰写一份 500 字以内的项目周报，涵盖本周进度、遇到的问题及下周工作计划。',
    model: 'gpt-6-luna', mode: 'enhance', questions: ['本周有哪些具体进展和问题？'],
    created_at: '2026-12-10 06:31:00', id: 8,
  };
  const catalog = { OpenAI:[sample.model,'gpt-5.4-mini','model-'.repeat(120)],DeepSeek:['deepseek-flash','deepseek-v4-pro'] };
  const settings = { provider:'OpenAI',opacity:95,profiles:{OpenAI:{model:sample.model,effort:'medium'},DeepSeek:{model:'deepseek-flash',effort:'medium'}},model: sample.model, history_enabled: true, shortcut: 'Ctrl+Alt+Shift+P', popup_enabled: false };
  let history = [
    sample,
    { ...sample, id: 7, mode: 'concise', created_at: '2026-12-09 02:12:00', original: '我有一份用户反馈，麻烦你看看能不能帮我把重复意见合并一下。', result: '请合并用户反馈中重复的意见。' },
    { ...sample, id: 6, created_at: '2026-12-08 12:40:00', original: '帮我把这段技术文档改成给初学者看的版本，保留示例代码。', result: '请将这段技术文档改写为初学者易懂的版本，保留示例代码。' },
  ];
  const popup = location.search.startsWith('?popup');
  const longPopup = location.search === '?popup-long';
  window.isTauri = true;
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: location.search === '?notice' ? 'selection-status' : popup ? 'selection' : 'main' } },
    transformCallback: () => 1,
    async invoke(command, args) {
      switch (command) {
        case 'plugin:event|listen': case 'register_editor': return 1;
        case 'background_notice': return {id: 91, revision: 4, history_warning: true, copied: false, failed: false, concise: false};
        case 'show_notice': window.noticeShown = args.id === 91 && args.revision === 4; return;
        case 'plugin:event|unlisten': case 'note_editor_edit': case 'take_capture': case 'cancel_operation': return null;
        case 'arm_selection': return args.revision;
        case 'protect_input': return 1;
        case 'history_count': return history.length;
        case 'set_popup_auto_copy': case 'set_history_enabled':
        case 'set_popup_enabled': return args.enabled;
        case 'selection_snapshot':
          if(location.search==='?popup-restored') {
            const row=JSON.parse(sessionStorage.getItem('completed'));
            return {id:7,revision:1,phase:'idle',restored:1,generated:{version:1,mode:row.mode,
              optimized_text:row.result,questions:row.questions,copied:false,copy_warning:'剪贴板已变化，请手动复制'}};
          }
          return { id: 7, maxHeight: longPopup ? 305 : 400, pinned: false, revision: 0 };
        case 'popup_opacity': return;
        case 'fit_selection': window.popupWidth=args.width; window.popupHeight = args.height; return;
        case 'selection_action': case 'note_selection_edit': return;
        case 'optimize_selection':
          if (location.search==='?popup-chain') {
            if(!args.input.activation) throw new Error('没收到按下时的基准');
            await new Promise(resolve=>{window.completeHidden=resolve;});
            const row={...sample,result:'后台生成，保留……',mode:args.input.mode};
            sessionStorage.setItem('completed',JSON.stringify(row));
            return {copied:false,optimized_text:row.result,questions:row.questions,copy_warning:'剪贴板已变化，请手动复制'};
          }
          if (location.search === '?popup-stream') {
            const text = '合成正文段落。'.repeat(90);
            // 一整个网络包到达后也必须分帧呈现，不能先显示完整编辑稿再倒退。
            args.onProgress.onmessage({seq:0, text});
            window.delivered = performance.now();
            return { copied:true, optimized_text:text, questions:[], history_id:null, history_warning:null };
          }
          return { copied:true, optimized_text: longPopup ? '长结果'.repeat(300) : sample.result,
            questions: longPopup ? ['X'.repeat(600), '问题'.repeat(300)] : sample.questions,
            history_id: null, history_warning: null };
        case 'get_settings':
          if (location.search === '?first') {
            return {catalog,keys:{OpenAI:false,DeepSeek:false}, settings: { ...settings, model: '', history_enabled: false }, key_configured: false, shortcut_error: null };
          }
          return { catalog,keys:{OpenAI:true,DeepSeek:false},settings, key_configured: true, shortcut_error: null };
        case 'begin_operation': return { ticket: ++ticket, clipboard_marker: null };
        case 'optimize': {
          // 由测试明确放行，复现生成过程中编辑旧结果的分支。
          if (args.original.startsWith('把本周项目进展')) {
            await new Promise((done) => { window.releaseResult = done; });
            return { optimized_text: '请将本周的项目进展、未解决的问题和下周计划整理为一份不超过 300 字的周报。',
              questions: ['哪些问题需要其他团队协助解决？'], history_id: null, history_warning: null };
          }
          const long = args.original.length > 500;
          return { optimized_text: long ? '长结果'.repeat(400) : sample.result,
            questions: long ? ['X'.repeat(600), '问题'.repeat(300)] : sample.questions,
            history_id: null, history_warning: null };
        }
        case 'auto_copy': return 'skipped';
        case 'copy_result': case 'copy_selection': return { history_warning: null };
        case 'list_history':
          if(location.search==='?chain') return {items:[JSON.parse(sessionStorage.getItem('completed'))],matched:1,total:1,next_before:null};
          if (args.query === '长文本') return { items: [{ ...sample, model: 'x'.repeat(400), original: 'X'.repeat(600) }], next_before: null };
          return { items: history, total:history.length, matched:history.length, next_before: null };
        case 'delete_history':
          if (args.clearAll !== (args.id === null)) throw '删除范围不明确';
          history = args.clearAll ? [] : history.filter((item) => item.id !== args.id);
          return;
        case 'save_settings': return { ...settings, model: args.model, profiles:{...settings.profiles,[args.provider]:{model:args.model,effort:args.effort}} };
        default: throw new Error('未模拟命令 ' + command);
      }
    },
  };
}

/** 保留每个尺寸的渲染结果，同时检查两层滚动容器和主要按钮的可见范围。 */
async function verifyLayout(page, width, stage, controls = []) {
  // 同时覆盖常规设置、紧凑分类和历史筛选。长型号必须留出箭头空间。
  if (['settings', 'settings-long', 'history'].includes(stage)) {
    const fields = await page.locator('select:visible').evaluateAll(nodes => nodes.map(node => {
      const style = getComputedStyle(node);
      return style.appearance === 'none' && style.backgroundImage !== 'none'
        && parseFloat(style.paddingRight) >= 40 && style.textOverflow === 'ellipsis'
        && node.offsetHeight >= 34;
    }));
    assert.equal(fields.length, stage === 'history' ? 1 : width <= 800 ? 4 : 3);
    assert.ok(fields.every(Boolean), width + ' ' + stage + ' 下拉框样式不一致');
  }
  await page.evaluate(async () => {
    await document.fonts.ready;
    await Promise.all([...document.images].map((image) => image.decode()));
  });
  await page.screenshot({ path: join(output, width + '-' + stage + '.png'), animations: 'disabled' });
  const overflow = await page.evaluate(() => [...document.querySelectorAll(
    'html, body, main, .page, .editor-card, .card-title, .editor-tools, .history-toolbar, .panel, dialog[open], .selection-card, .popup-footer, .popup-source',
  )].filter((node) => node.scrollWidth > node.clientWidth + 1).map((node) => node.className || node.nodeName));
  assert.deepEqual(overflow, [], width + ' ' + stage + ' 存在横向溢出 ' + overflow);
  for (const name of controls) {
    const button = page.getByRole('button', { name, exact: true });
    const box = await button.boundingBox();
    assert.ok(box && box.x >= 0 && box.x + box.width <= width && box.y >= 0 && box.y + box.height <= page.viewportSize().height,
      width + ' ' + stage + ' 主操作不可见 ' + name + ' ' + JSON.stringify(box));
    // 仅检查坐标会漏掉被布局层遮住的按钮。中心点应当能命中按钮或它的子元素。
    assert.ok(await button.evaluate((node) => {
      const { left, top, width, height } = node.getBoundingClientRect();
      return node.contains(document.elementFromPoint(left + width / 2, top + height / 2));
    }), width + ' ' + stage + ' 主操作被遮挡 ' + name);
  }
}

/** 所有窗口只读取本次 dist 和合成数据，阻止测试页面意外连接外部资源。 */
async function createPage(browser, width, height) {
    const page = await browser.newPage({ deviceScaleFactor:width===340 || width===944 ? 1.5 : width===880 ? 1.25 : 1, viewport: { width, height }, locale: 'zh-CN', timezoneId: 'Asia/Shanghai' });
    const errors = [];
    page.setDefaultTimeout(5000);
    page.on('pageerror', (error) => errors.push(error.message));
    await page.route('**/*', async (route) => {
      const url = new URL(route.request().url());
      const path = files.get(url.pathname === '/' ? '/index.html' : url.pathname);
      if (url.origin !== origin || !path) {
        errors.push('页面发起了非打包资源请求');
        return route.abort();
      }
      return route.fulfill({ path });
    });
    await page.addInitScript(mockDesktop);
    return { page, errors };
}

/** 用前端实际提交给 Windows 的高度复现原生窗口，避免大视口掩盖裁切或按钮遮挡。 */
async function popupLayout(page, stage, controls) {
  // 收尾动画在真实浏览器中继续执行。静态布局验收测量最终稿，单独的回放测试检查中间帧。
  await page.locator('.stream-preview').waitFor({state:'detached'});
  await page.waitForFunction(() => {
    const frame = document.querySelector('.popup-frame');
    return frame && window.popupHeight === Math.ceil(frame.getBoundingClientRect().height);
  });
  const height = await page.evaluate(() => window.popupHeight);
  assert.ok(height <= (stage==='popup-long' ? 305 : 400), '浮窗不应超过工作区上限 ' + height);
  const { width } = page.viewportSize();
  await page.setViewportSize({ width, height });
  await verifyLayout(page, width, stage, ['关闭浮窗', ...controls]);
  assert.ok(await page.evaluate(() => document.documentElement.scrollHeight <= innerHeight + 1));
}

const browser = await chromium.launch({ channel: process.env.PROMPTLY_TEST_BROWSER || 'msedge', headless: true });
try {
  {
    const {page,errors} = await createPage(browser,312,88);
    await page.goto(origin+'/?notice');
    await page.waitForFunction(()=>window.noticeShown);
    assert.equal(await page.locator('textarea,button,.app-shell').count(),0);
    assert.ok(await page.locator('.background-notice').evaluate(node=>node.getBoundingClientRect().bottom<=innerHeight));
    await verifyLayout(page,312,'background');
    assert.deepEqual(errors,[]);
    await page.close();
  }
  {
    const {page,errors}=await createPage(browser,400,400);
    await page.goto(origin+'/?popup-stream');
    await page.getByRole('button',{name:'简洁',exact:true}).waitFor();
    const frames=await page.evaluate(async()=>{
      const frames=[];
      await document.fonts.ready;
      // 无头浏览器冷启动时，合成器可能连续停顿超过 150ms。先确认能持续采样，
      // 再开始计时。绘制完全暂停时仍须按时交付的分支由独立时钟测试覆盖。
      let last = performance.now(), stable = 0;
      for (let i = 0; i < 90 && stable < 6; i++) {
        await new Promise(resolve => requestAnimationFrame(resolve));
        const now = performance.now();
        stable = now - last <= 32 ? stable + 1 : 0;
        last = now;
      }
      if (stable < 6) throw new Error('浏览器无法连续采样绘制帧');
      document.querySelector('.quick').click();
      for(let i=0;i<35;i++){
        await new Promise(resolve=>requestAnimationFrame(resolve));
        const preview=document.querySelector('.stream-preview');
        const editor=document.querySelector('textarea');
        if(!editor) continue;
        const card=document.querySelector('.popup-frame').getBoundingClientRect();
        frames.push({length:preview?.textContent.length??editor.value.length,
          blocked:!!document.querySelector('.popup-copy')?.disabled,
          elapsed:performance.now()-window.delivered, height:card.height, width:card.width,
          selectable:preview && getComputedStyle(preview).userSelect!=='none',
          visible: Number(getComputedStyle(preview ?? editor.parentElement).opacity) > 0});
        if(!preview) break;
      }
      return frames;
    });
    assert.ok(frames.length>=2 && frames[0].length<frames.at(-1).length, '长文必须有中间帧 '+JSON.stringify(frames));
    assert.ok(frames.every((f,i)=>f.visible && !f.blocked && !f.selectable && f.height<=400 && f.width===400 && (!i||f.length>=frames[i-1].length)), JSON.stringify(frames));
    assert.equal(frames.at(-1).length, '合成正文段落。'.length * 90);
    // 最后一帧在定时器截止后由浏览器调度，允许额外的绘制帧；逻辑上限由假时钟精确检查。
    assert.ok(frames.at(-1).elapsed<230, '收尾未及时结束 '+JSON.stringify(frames));
    assert.deepEqual(errors,[]);
    await page.close();
    console.log('突发长文逐帧预览和交付检查通过');
  }
  // 串联同一条合成记录。后台与托盘只模拟 IPC，Rust 另测实际会话和菜单状态转换。
  {
    const {page,errors}=await createPage(browser,400,400);
    const button=name=>page.getByRole('button',{name,exact:true});
    await page.emulateMedia({reducedMotion:'reduce'});
    await page.goto(origin+'/?popup-chain');
    await button('增强').click({delay:80});
    await page.waitForFunction(()=>!!window.completeHidden);
    await page.evaluate(()=>{document.body.hidden=true;window.completeHidden();});
    await page.waitForFunction(()=>!!sessionStorage.getItem('completed'));
    await page.goto(origin+'/?popup-restored');
    await page.getByText('剪贴板已变化，请手动复制').waitFor();
    assert.equal(await page.locator('textarea').inputValue(),'后台生成，保留……');
    await page.setViewportSize({width:1060,height:760});
    await page.goto(origin+'/?chain');
    await button('历史记录').click();
    await page.getByText('后台生成，保留……').waitFor();
    await button('在工作台打开').click();
    await button('历史保存已开启').click();
    await page.getByRole('switch').click();
    await page.getByText('已关闭',{exact:true}).waitFor();
    await button('工作台').click();
    assert.equal(await page.getByLabel('优化结果',{exact:true}).inputValue(),'后台生成，保留……');
    await button('历史保存已关闭').waitFor();
    assert.deepEqual(errors,[]);
    await page.close();
    console.log('划词、模拟后台与托盘恢复、历史打开及设置切换通过');
  }
  for (const width of [400, 340]) {
    const { page, errors } = await createPage(browser, width, 188);
    const button = (name) => page.getByRole('button', { name, exact: true });
    await page.goto(origin + '/?popup');
    await page.waitForFunction(() => window.popupWidth > 0);
    const compactWidth = await page.evaluate(() => window.popupWidth);
    assert.ok(compactWidth < 330 && compactWidth >= 240);
    await page.setViewportSize({width:compactWidth,height:188});
    await page.evaluate(dark => { document.body.style.background = dark ? '#242840' : '#fff'; }, width === 340);
    await popupLayout(page, 'preview', ['简洁', '增强']);
    await button('增强').click();
    await button('已复制').waitFor();
    await page.setViewportSize({width,height:400});
    await button('已复制').waitFor();
    await popupLayout(page, 'popup-result', ['固定浮窗','简洁', '增强', '已复制']);
    assert.equal(await page.locator('.toast').count(),0);
    await button('已复制').click();
    await button('已复制').waitFor();
    await page.goto(origin + '/?popup-long');
    assert.equal(await page.locator('.popup-source').count(),0);
    await button('简洁').click();
    await button('已复制').waitFor();
    await popupLayout(page, 'popup-long', ['增强', '已复制']);
    await button('增强').click();
    await button('已复制').waitFor();
    assert.deepEqual(errors, []);
    await page.close();
    console.log(width + ' 紧凑操作栏、展开、长文本和操作范围通过');
  }
  for (const [width, height] of [[1060, 760], [760, 580], [944, 730], [880, 650], [1440, 900], [744, 542]]) {
    const { page, errors } = await createPage(browser, width, height);
    await page.goto(origin);
    const button = (name) => page.getByRole('button', { name, exact: true });
    const original = page.getByLabel('原始需求', { exact: true });
    await button('gpt-6-luna').waitFor();
    await verifyLayout(page, width, 'workspace', ['开始优化']);
    await original.fill('帮我整理一份项目周报，重点说下进度、遇到的问题和下周的工作，不要超过 500 字。');
    await original.press('Control+Enter');
    await page.getByText('本周有哪些具体进展和问题？').waitFor();
    await button('重新生成').waitFor();
    await verifyLayout(page, width, 'result', ['重新生成', '复制']);
    await button('复制').click();
    await button('已复制').waitFor();
    assert.equal(await page.getByText('已复制优化正文。').count(),0);
    await verifyLayout(page, width, 'copied', ['重新生成', '已复制']);
    await original.fill('把本周项目进展、遗留问题和下周计划整理成周报，这次控制在 300 字以内。');
    await button('开始优化').click();
    await page.waitForFunction(() => !!window.releaseResult);
    await verifyLayout(page, width, 'pending', ['取消']);
    const edited = '请按进度、风险、下周计划三个小节整理本周项目周报，保留各项工作的负责人。';
    await page.getByLabel('优化结果', { exact: true }).fill(edited);
    await page.evaluate(() => window.releaseResult());
    await button('使用新结果').waitFor();
    await verifyLayout(page, width, 'candidate', ['保留现有编辑', '使用新结果']);
    await button('保留现有编辑').click();
    assert.equal(await page.getByLabel('优化结果', { exact: true }).inputValue(), edited);
    await button('清空工作台').focus();
    await page.keyboard.press('Enter');
    await page.getByRole('dialog').waitFor();
    assert.ok(await button('取消').evaluate((node) => node === document.activeElement));
    await page.keyboard.press('Tab');
    assert.ok(await button('确认清空').evaluate((node) => node === document.activeElement));
    await page.keyboard.press('Escape');
    await page.getByRole('dialog').waitFor({ state: 'hidden' });
    assert.ok(await button('清空工作台').evaluate((node) => node === document.activeElement));
    await original.fill('长文本'.repeat(300));
    await button('开始优化').click();
    await page.getByText('X'.repeat(600), { exact: true }).waitFor();
    await verifyLayout(page, width, 'long', ['重新生成', '复制']);
    await button('历史记录').click();
    await page.locator('.archive-entry').first().waitFor();
    await page.locator('.archive-entry').first().click();
    await button('在工作台打开').waitFor();
    assert.equal(await page.locator('.workspace-page').count(),0);
    await verifyLayout(page,width,'detail',['在工作台打开']);
    if (width <= 800) await button('‹ 返回列表').click();
    await verifyLayout(page, width, 'history');
    const filter = page.getByLabel('筛选模式');
    await filter.focus();
    await page.keyboard.press('ArrowDown');
    assert.equal(await filter.inputValue(), 'concise');
    await page.keyboard.press('ArrowUp');
    assert.equal(await filter.inputValue(), '');
    await page.getByRole('searchbox').fill('长文本');
    await page.locator('.archive-entry').getByText('X'.repeat(600), {exact:true}).waitFor();
    await verifyLayout(page, width, 'history-long');
    await page.locator('.archive-entry').first().hover();
    await button('删除').first().click();
    await verifyLayout(page, width, 'confirm', ['取消', '确认删除']);
    await button('取消').click();
    await button('设置').click();
    const category = async (id, label) => {
      if (width <= 800) await page.locator('.category-picker').selectOption(id);
      else await button(label).click();
    };
    await verifyLayout(page, width, 'settings', ['保存 Key', '保存设置']);
    const model = page.getByLabel('模型', {exact:true});
    await model.selectOption('gpt-5.4-mini');
    await button('恢复默认型号与档位').click();
    assert.equal(await model.inputValue(), 'gpt-6-luna');
    await category('popup','划词浮窗');
    await page.getByRole('switch', { name: '划词后自动显示浮窗' }).click();
    await page.getByRole('slider').waitFor();
    await verifyLayout(page, width, 'popup-enabled');
    await category('shortcut','快捷键');
    await verifyLayout(page,width,'shortcut',['保存快捷键']);
    await category('privacy','历史与隐私');
    await verifyLayout(page,width,'privacy');
    await category('about','关于');
    await verifyLayout(page,width,'about');
    await category('model','模型与服务');
    await page.getByLabel('模型', { exact: true }).selectOption('model-'.repeat(120));
    await button('保存设置').click();
    await page.getByText('设置已保存。').waitFor();
    await verifyLayout(page, width, 'settings-long');
    await button('工作台').click();
    await verifyLayout(page, width, 'workspace-long-model');
    await page.goto(origin + '/?first');
    await button('配置 API Key').waitFor();
    await verifyLayout(page, width, 'first', ['配置 API Key', '开始优化']);
    assert.equal(await page.getByLabel('发送与复制说明').count(),0);
    await button('简洁').hover();
    await page.getByRole('tooltip').filter({hasText:'纠错'}).waitFor();
    await page.mouse.move(1,1);
    await button('增强').focus();
    await page.keyboard.press('Escape');
    assert.equal(await page.getByRole('tooltip').count(),0);
    await page.locator('.shortcut-link').focus();
    assert.ok(await page.getByText(/OpenAI 可能按其 API 数据政策保留部分内容/).isVisible());
    await page.locator('.shortcut-link').click();
    await button('保存快捷键').waitFor();
    await button('工作台').click();
    await button('划词浮窗已关闭').click();
    await page.getByRole('switch', { name:'划词后自动显示浮窗' }).waitFor();
    await button('工作台').click();
    await button('历史保存已关闭').click();
    await page.getByRole('switch', { name:'保存本地历史记录' }).waitFor();
    await button('配置 API Key').click();
    await page.getByLabel('API Key', {exact:true}).focus();
    await page.getByLabel('API Key', { exact: true }).fill('synthetic-placeholder');
    await button('工作台').click();
    await button('设置').click();
    assert.equal(await page.getByLabel('API Key', { exact: true }).inputValue(), '');
    assert.deepEqual(errors, []);
    await page.close();
    console.log(width + '×' + height + ' 三页、长文本、键盘与确认框通过');
  }
  console.log('截图目录 ' + output);
} finally {
  await browser.close();
}
