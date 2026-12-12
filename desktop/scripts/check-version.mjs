import { strict as assert } from 'node:assert';
import { readFileSync } from 'node:fs';

/** 使用发布清单所在目录作为基准，避免从仓库根目录运行检查时读错文件。 */
function read(path) {
  return readFileSync(new URL('../' + path, import.meta.url), 'utf8');
}

const pkg = JSON.parse(read('package.json'));
const lock = JSON.parse(read('package-lock.json'));
const tauri = JSON.parse(read('src-tauri/tauri.conf.json'));

// 只取应用自身的包块，避免将依赖或 Rust 工具链版本当作产品版本。
const manifest = read('src-tauri/Cargo.toml').split(/^\[/m).find(block => block.startsWith('package]'));
const app = read('src-tauri/Cargo.lock').split(/^\[\[package\]\]/m)
  .find(block => block.match(/^name = "([^"]+)"\s*$/m)?.[1] === pkg.name);
const version = block => block?.match(/^version\s*=\s*"([^"]+)"/m)?.[1];

assert.ok(pkg.version, 'package.json 缺少版本号');
for (const [path, actual] of [
  ['package-lock.json', lock.version],
  ['package-lock.json 根包', lock.packages[''].version],
  ['tauri.conf.json', tauri.version],
  ['Cargo.toml', version(manifest)],
  ['Cargo.lock', version(app)],
]) {
  assert.equal(actual, pkg.version, path + ' 的版本应与 package.json 一致');
}
console.log(tauri.productName + ' ' + pkg.version + ' 版本一致');
