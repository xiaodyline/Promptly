// 在无头浏览器中模拟固定节奏的 IPC；所有请求均由本地文件响应，禁止网络访问。
import { strict as assert } from 'node:assert';
import { readdir } from 'node:fs/promises';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const versions = { baseline: join(root, 'src-tauri/target/dfc3502/dist'), candidate: join(root, 'dist') };
const args = process.argv.slice(2), selected = args.filter(x => !x.startsWith('--samples='));
const sampleArg = args.find(x => x.startsWith('--samples='));
const samples = sampleArg ? Number(sampleArg.slice(10)) : 20;
if (!selected.length || selected.some((name) => !(name in versions)) || !Number.isInteger(samples) || samples < 1 || samples > 20) throw new Error('用法：node scripts/test-response-latency.mjs baseline [candidate] [--samples=1..20]');
for (const version of selected) {
  try { await readdir(versions[version]); }
  catch { throw new Error(version === 'baseline' ? '缺少基线构建：请从提交 dfc3502 的独立检出运行 npm ci 和 npm run build，再将其 desktop/dist 放到 desktop/src-tauri/target/dfc3502/dist。' : '缺少候选构建：请先在 desktop 运行 npm run build。'); }
}
const origin = 'http://promptly.invalid';
const browser = await chromium.launch({ channel: process.env.PROMPTLY_TEST_BROWSER || 'msedge', headless: true });
let failed = false;

/** 模拟固定的分片节奏和复制结果，时间戳均使用页面同一时钟。 */
function mockDesktop({ kind }) {
  const model = 'gpt-5.4-mini';
  const settings = { provider:'OpenAI', opacity:95, profiles:{ OpenAI:{model,effort:'medium'}, DeepSeek:{model:'deepseek-flash',effort:'medium'} }, model, history_enabled:false, shortcut:'Ctrl+Alt+Shift+P', popup_enabled:false };
  const chunks = kind === 'short' ? ['第一段内容。','第二段内容。','最终内容。'] : Array.from({length: 12}, (_, i) => `第${i}段合成文本。`.repeat(20));
  const delays = kind === 'burst' ? chunks.map((_, i) => 120 + i * 2) : chunks.map((_, i) => 120 + i * 70);
  const expected = chunks.join('');
  let ticket = 0, canceled = false;
  window.bench = { expected, marks:{}, snapshots:[], canceled:false };
  const mark = (name) => { window.bench.marks[name] ??= performance.now(); };
  window.isTauri = true;
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    metadata:{ currentWindow:{label:'main'} }, transformCallback:() => 1,
    async invoke(command, args) {
      switch (command) {
        case 'plugin:event|listen': case 'register_editor': return 1;
        case 'plugin:event|unlisten': case 'note_editor_edit': case 'take_capture': return null;
        case 'get_settings': return { catalog:{OpenAI:[model], DeepSeek:['deepseek-flash']}, keys:{OpenAI:true,DeepSeek:false}, settings, key_configured:true, shortcut_error:null };
        case 'begin_operation': canceled = false; return {ticket:++ticket,clipboard_marker:null};
        case 'cancel_operation': canceled = true; window.bench.canceled = true; mark('cancelIpc'); return null;
        case 'optimize': {
          mark('optimize');
          const start = performance.now();
          for (let i=0; i<chunks.length; i++) {
            await new Promise(resolve => setTimeout(resolve, Math.max(0, start + delays[i] - performance.now())));
            if (canceled) throw new Error('已取消');
            args.onProgress?.onmessage({seq:i,text:chunks[i]});
          }
          await new Promise(resolve => setTimeout(resolve, 80));
          mark('resolved');
          return {optimized_text:expected, questions:[], history_id:null, history_warning:null};
        }
        case 'auto_copy': mark('copyIpc'); if (args.text !== expected) throw new Error('复制正文不完整'); return 'copied';
        case 'list_history': return {items:[],next_before:null};
        default: throw new Error('未模拟命令 ' + command);
      }
    },
  };
  document.addEventListener('click', (event) => {
    const button = event.target.closest('button');
    if (!button) return;
    if (/开始优化|重新生成/.test(button.textContent)) mark('click');
    if (button.textContent.trim() === '取消') mark('cancelClick');
  }, true);
  const observe = (painting = false) => {
    const b = window.bench, preview = document.querySelector('.stream-preview');
    if (document.querySelector('button.cancel')) mark('feedback');
    if (preview && preview.textContent.trim()) {
      mark('firstPreview');
      b.snapshots.push(preview.textContent);
      if (painting && getComputedStyle(preview).opacity !== '0' && preview.getClientRects().length) mark('firstFrame');
    }
    else if (b.marks.firstPreview && !b.marks.resolved && !b.canceled) b.previewDisappeared = true;
    const result = document.querySelector('textarea[aria-label="优化结果"]');
    if (result?.value === expected) {
      mark('committed');
      if (painting && !preview && getComputedStyle(result).opacity !== '0' && result.getClientRects().length) {
        mark('firstFrame');
        mark('finalVisible');
      }
    }
    if (b.marks.cancelClick && document.body.textContent.includes('已取消')) mark('cancelFeedback');
  };
  new MutationObserver(() => observe()).observe(document, {subtree:true, childList:true, characterData:true, attributes:true});
  // DOM 写入可能早于下一次实际绘制。两版均只在浏览器准备绘制时记录正文首帧和最终稿。
  const frame = () => { observe(true); requestAnimationFrame(frame); }; requestAnimationFrame(frame);
}

/** 每次独立页面避免残留状态；只放行当前构建产物。 */
async function run(version, kind, cancel) {
  const dist = versions[version], files = new Map();
  for (const entry of await readdir(dist, {recursive:true,withFileTypes:true})) {
    if (entry.isFile()) { const path=join(entry.parentPath,entry.name); files.set('/'+relative(dist,path).replaceAll('\\','/'),path); }
  }
  assert(files.has('/index.html'), `缺少构建产物 ${dist}`);
  const page = await browser.newPage({viewport:{width:1060,height:760}});
  const errors=[];
  page.on('pageerror', e => errors.push(e.message));
  await page.route('**/*', route => {
    const url=new URL(route.request().url()), path=files.get(url.pathname === '/' ? '/index.html' : url.pathname);
    if (url.origin !== origin || !path) { errors.push('非本地产物请求'); return route.abort(); }
    return route.fulfill({path});
  });
  try {
    await page.addInitScript(mockDesktop,{kind});
    await page.goto(origin);
    await page.getByRole('button',{name:'gpt-5.4-mini',exact:true}).waitFor();
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    await page.getByLabel('原始需求',{exact:true}).fill('合成测试文本');
    await page.getByRole('button',{name:'开始优化',exact:true}).click();
    await page.getByRole('button',{name:'取消',exact:true}).waitFor();
    if (cancel) {
      await page.getByRole('button',{name:'取消',exact:true}).click();
      await page.getByText('已取消，已发送的请求无法撤回。').waitFor();
    } else {
      await page.waitForFunction(() => window.bench.marks.copyIpc && window.bench.marks.finalVisible, null, {timeout:5000});
    }
    const b=await page.evaluate(() => window.bench);
    assert.deepEqual(errors,[]);
    assert(b.marks.click && b.marks.feedback, '缺少开始反馈');
    if (cancel) assert(b.marks.cancelClick && b.marks.cancelIpc && b.marks.cancelFeedback, '缺少取消反馈');
    else {
      assert(b.marks.committed && b.marks.finalVisible && b.marks.copyIpc && b.marks.resolved, '缺少最终提交、可见结果或自动复制');
      assert(b.marks.copyIpc - b.marks.resolved < 300, '收尾阻塞自动复制');
      if (version === 'candidate') {
        assert(b.marks.firstPreview && b.marks.firstFrame < b.marks.resolved, '未在完成前展示预览');
        assert(b.snapshots.every((text,i,all) => i === 0 || text.startsWith(all[i-1])), '预览发生回退或闪烁');
        assert(!b.previewDisappeared, '完成前预览消失');
      }
    }
    return b.marks;
  } finally { await page.close(); }
}

/** 计时从点击开始。基线的首次正文绘制与最终稿是同一帧，取消时只计算取消反馈。 */
function report(version, kind, rows, failures) {
  const metrics = ['feedback','first','committed','copyIpc','finalVisible','cancelFeedback'];
  const count = Object.values(failures).reduce((a,b)=>a+b,0);
  const output = {version,kind,n:rows.length+count,失败率:count/(rows.length+count),失败分类:failures};
  for (const key of metrics) {
    const values=rows.map(m => key === 'cancelFeedback' ? m.cancelFeedback-m.cancelClick : m[key === 'first' ? 'firstFrame' : key]-m.click).filter(Number.isFinite).sort((a,b)=>a-b);
    if (values.length) output[key]={n:values.length,P50:Math.round(values[Math.ceil(values.length*.5)-1]),P95:Math.round(values[Math.ceil(values.length*.95)-1])};
  }
  console.log(JSON.stringify(output));
}
/** 只输出固定错误类别，不输出页面、文本、路径或异常原文。 */
function classify(error) {
  const message = String(error?.message ?? '');
  if (message.includes('Timeout')) return '等待超时';
  if (message.includes('非本地产物请求')) return '网络隔离';
  if (message.includes('复制正文不完整')) return '复制内容';
  if (message.includes('收尾阻塞')) return '复制延迟';
  if (message.includes('预览')) return '预览校验';
  if (message.includes('缺少')) return '状态缺失';
  return '其他错误';
}
try {
  for (const version of selected) for (const kind of ['short','long','burst']) {
    const completed=[]; const canceled=[]; const completionFailures={}, cancelFailures={};
    for (let i=0;i<samples;i++) {
      try { completed.push(await run(version,kind,false)); }
      catch (error) { const key=classify(error); completionFailures[key]=(completionFailures[key] ?? 0)+1; failed=true; }
      try { canceled.push(await run(version,kind,true)); }
      catch (error) { const key=classify(error); cancelFailures[key]=(cancelFailures[key] ?? 0)+1; failed=true; }
    }
    report(version,kind+'-完成',completed,completionFailures);
    report(version,kind+'-取消',canceled,cancelFailures);
  }
} finally { await browser.close(); }
if (failed) process.exitCode=1;
