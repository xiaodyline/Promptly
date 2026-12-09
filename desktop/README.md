# Promptly 桌面应用

Windows 本地提示词优化工作区，使用 React、TypeScript、Tauri 2 和 Rust。当前仍在实施 OpenSpec `promptly-windows-mvp`，不能将本目录视为已验收发布版。

## 开发环境

- Windows x64，Microsoft Edge WebView2 Runtime。
- Rust stable 的 MSVC 工具链、Visual Studio C++ 构建组件、Node.js 和 npm。
- 首次在 `desktop` 目录运行 `npm install`；开发使用 `npm run tauri dev`。前端检查使用 `npm test` 和 `npm run build`，Rust 测试使用 `cargo test --manifest-path src-tauri/Cargo.toml`。
- 本机构建可执行文件使用 `npm run tauri build -- --no-bundle`；完整安装、托盘和卸载流程尚未验收。
- `package-lock.json` 与 `src-tauri/Cargo.lock` 固定依赖；运行前将 Rust 工具链目录加入当前进程 `PATH`。

## 前后端边界

主窗口加载应用打包的本地页面，生产环境 CSP 将脚本限制在本地，样式允许本地资源和内联样式，前端连接仅允许 Tauri IPC；开发环境额外允许本地 Vite WebSocket。未安装 URL 打开插件，前端没有直接调用 OpenAI 或读取已保存凭据的命令。Rust 后端将模型请求固定发往 OpenAI Responses API。

主窗口通过 Tauri 命令读取或保存普通设置、注册快捷键、保存或删除 Key、开始或取消优化、处理结果复制、读取捕获结果及管理历史。前端可获取“是否配置 Key”的状态，但无法通过这些命令读取已保存的 Key；系统快捷键、窗口和托盘逻辑留在后端。权限清单位于 `src-tauri/capabilities/default.json`；当前只授予主窗口 `core:default`，自定义命令由后端显式注册。

## 使用与数据

在设置中保存自己的 OpenAI API Key 和模型名称。Key 交给 Windows 凭据管理器，普通数据库和日志不保存明文；所用库采用 `CRED_PERSIST_ENTERPRISE`，若 Windows 账户启用凭据漫游，Key 可能随同一账户出现在其他设备（[Windows 凭据持久化说明](https://learn.microsoft.com/windows/win32/api/wincred/ns-wincred-credentialw)）。优化请求发送到 OpenAI，取消不能撤回已发送内容。本地历史默认关闭，可手动开启、删除和清空；未启用数据库加密，删除不承诺安全擦除。

全局快捷键尝试通过隔离进程读取选区；读取失败、焦点变化或目标无法确认时，使用用户预先复制的剪贴板文本作为兜底，并明确标记来源。已识别的受保护控件会阻止选区读取及剪贴板兜底，但 Windows 不保证所有应用均能被可靠识别，剪贴板也可能包含之前复制的内容。Codex App 的 Rust 原生路径尚未实测；当前版本**不执行自动复制**，结果需要手动点击复制。隔离剪贴板写入测试及桌面端到端流程仍未通过验收，请以 OpenSpec 任务进度为准。遇到不可用的情况可使用手动工作区。

自动复制的 Windows 写入集成测试尝试创建独立窗口站，缩小所请求的窗口站权限后仍在创建阶段返回 `0x80070005`；因此该测试标记为忽略，不能通过改写用户剪贴板代替。纯逻辑测试覆盖基准变化和写入错误分支，但不能替代真实系统剪贴板的并发与延迟渲染验收。

设置和历史由系统应用数据目录下的 SQLite 数据库存放；API Key 由 Windows 凭据管理器单独存放。当前尚未验证安装程序升级或卸载时的数据保留行为；如需删除，可在应用内删除历史和 Key。数据库删除不等于安全擦除。
