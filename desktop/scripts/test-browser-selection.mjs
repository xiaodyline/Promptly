// 在临时 Edge 配置里验证真实 UIA 工作进程。仅使用本页合成文字，不读取剪贴板或打开用户文档。
import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';

const profile = process.argv.includes('--release') ? 'release' : 'debug';
const exe = fileURLToPath(new URL('../src-tauri/target/' + profile + '/promptly.exe', import.meta.url));
const title = 'PromptlySelection-' + randomUUID();
const sample = 'Promptly 中文划词测试文本';
const browser = await chromium.launch({
  channel: 'msedge', headless: false,
  args: ['--no-first-run', '--disable-background-networking', '--disable-sync', '--window-size=680,480'],
});
try {
  const page = await browser.newPage({ viewport: null });
  await page.route('**/*', (route) => route.abort());
  await page.setContent('<title>' + title + '</title><style>body{font:20px sans-serif}textarea{width:500px;height:80px}</style>'
    + '<p>' + sample + '</p><textarea>' + sample + '</textarea><p><input type=password value=test-example></p>'
    + '<span>Promptly</span>');
  await page.bringToFront();
  const paragraph = page.locator('p').first();
  const box = await paragraph.boundingBox();
  // Playwright 的鼠标事件只发给临时页面，不移动系统鼠标，也不向其他应用发送按键。
  await page.mouse.move(box.x + 1, box.y + 8);
  await page.mouse.down();
  await page.mouse.move(box.x + 380, box.y + 8, { steps: 10 });
  await page.mouse.up();
  assert.equal(await page.evaluate(() => String(window.getSelection()).trim()), sample);
  // 仅传入具有本轮随机标题的测试窗口句柄。焦点切换时产品工作进程必须拒绝读取。
  const handle = execFileSync('pwsh', ['-NoProfile', '-NonInteractive', '-Command',
    "Get-Process -Name msedge | Where-Object { $_.MainWindowTitle -like '*" + title + "*' } | Select-Object -ExpandProperty MainWindowHandle"],
    { windowsHide: true, encoding: 'utf8' }).trim();
  assert.match(handle, /^[1-9]\d+$/, '未找到独立测试页面');

  /** 仅检查工作进程结果是否与本页一致，不打印返回的选区。 */
  async function check(label, locator, status, expected = sample) {
    const point = await locator.evaluate((element) => {
      const rect = element.getBoundingClientRect();
      const border = (outerWidth - innerWidth) / 2;
      return [
        screenX + border + rect.left + rect.width / 2,
        screenY + outerHeight - innerHeight - border + rect.top + rect.height / 2,
      ].map((n) => String(Math.round(n * devicePixelRatio)));
    });
    const start = Date.now();
    const data = execFileSync(exe, ['--promptly-selection-worker', handle, 'popup', ...point],
      { windowsHide: true, encoding: 'utf8', timeout: 3000 });
    const result = JSON.parse(data.trim());
    assert.equal(result.status, status, label + ' 状态不符，收到 ' + result.status);
    assert.ok(status === 'selected' ? result.text?.trim() === expected : result.text === null, label + ' 内容不符');
    console.log(label + ' 通过，耗时 ' + (Date.now() - start) + ' ms');
  }

  await check('首次拖选网页正文', paragraph, 'selected');
  const word = page.locator('span');
  await word.dblclick();
  await check('双击选词', word, 'selected', 'Promptly');
  const textarea = page.locator('textarea');
  await textarea.selectText();
  await check('多行输入框', textarea, 'selected');
  await check('鼠标位于焦点输入框以外', paragraph, 'off_target');
  await textarea.evaluate((element) => element.setSelectionRange(0, 0));
  await check('空选区', textarea, 'empty');
  const password = page.locator('input');
  await password.selectText();
  await check('密码框', password, 'protected');
} finally {
  await browser.close();
}
