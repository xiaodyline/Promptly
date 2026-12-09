# Promptly 桌面应用

Windows 本地提示词优化工作区，使用 React、TypeScript、Tauri 2 和 Rust。当前仍在实施 OpenSpec `promptly-windows-mvp`，不能将本目录视为已验收发布版。

## 开发环境

- Windows x64，Microsoft Edge WebView2 Runtime。
- Rust stable 的 MSVC 工具链、Visual Studio C++ 构建组件、Node.js 和 npm。
- 首次在 `desktop` 目录运行 `npm install`；开发使用 `npm run tauri dev`。前端检查使用 `npm test` 和 `npm run build`，Rust 测试使用 `cargo test --manifest-path src-tauri/Cargo.toml`。
- 本机构建可执行文件使用 `npm run tauri build -- --no-bundle`；完整安装、托盘和卸载流程尚未验收。
- `package-lock.json` 与 `src-tauri/Cargo.lock` 固定依赖；运行前将 Rust 工具链目录加入当前进程 `PATH`。

## 使用与数据

在设置中保存自己的 OpenAI API Key 和模型名称。Key 交给 Windows 凭据管理器，普通数据库和日志不保存明文；优化请求发送到 OpenAI，取消不能撤回已发送内容。本地历史默认关闭，可手动开启、删除和清空；未启用数据库加密，删除不承诺安全擦除。

全局快捷键尝试通过隔离进程读取选区，失败后在确认目标安全且焦点未变化时读取用户预先复制的剪贴板文本。Codex App 的 Rust 原生路径尚未实测；当前版本**不执行自动复制**，结果需要手动点击复制。隔离剪贴板写入测试及桌面端到端流程仍未通过验收，请以 OpenSpec 任务进度为准。遇到不支持或无法确认的情况可使用手动工作区。

设置和历史由系统应用数据目录下的 SQLite 数据库存放；API Key 由 Windows 凭据管理器单独存放。当前尚未验证安装程序升级或卸载时的数据保留行为；如需删除，可在应用内删除历史和 Key。数据库删除不等于安全擦除。
