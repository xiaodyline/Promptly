# Promptly 桌面应用

Windows 本地提示词优化工作区，使用 React、TypeScript、Tauri 2 和 Rust。当前仍在实施 OpenSpec `promptly-windows-mvp`，不能将本目录视为已验收发布版。

## 开发环境

- Windows x64，Microsoft Edge WebView2 Runtime。
- Rust stable 的 MSVC 工具链、Visual Studio C++ 构建组件、Node.js 和 npm。
- 首次在 `desktop` 目录运行 `npm install`；开发使用 `npm run tauri dev`。前端检查使用 `npm test` 和 `npm run build`，Rust 测试使用 `cargo test --manifest-path src-tauri/Cargo.toml`。
- 本机构建可执行文件使用 `npm run tauri build -- --no-bundle`。NSIS 安装、同版本更新及默认保留数据的卸载已在本机验证；托盘完整流程尚未验收。
- `package-lock.json` 与 `src-tauri/Cargo.lock` 固定依赖；运行前将 Rust 工具链目录加入当前进程 `PATH`。
- 本机验证环境：Windows 11 专业版 `10.0.22000`、WebView2 Runtime `158.0.4370.61`、Rust/Cargo `1.100.1`、Node `24.14.1`、npm `11.11.0`；依赖锁定版本包括 Tauri `2.13.0`、React `19.3.1`、TypeScript `6.0.3`、Vite `8.4.2`。

## 前后端边界

主窗口加载应用打包的本地页面，生产环境 CSP 将脚本限制在本地，样式允许本地资源和内联样式，前端连接仅允许 Tauri IPC；开发环境额外允许本地 Vite WebSocket。导航守卫只允许 Tauri 本地源和 `about:blank`，调试构建额外允许 `http://localhost:1420`，其他地址不在主窗口加载。未安装 URL 打开插件，前端没有直接调用 OpenAI 或读取已保存凭据的命令。Rust 后端将模型请求固定发往 OpenAI Responses API。

主窗口通过 Tauri 命令读取或保存普通设置、注册快捷键、保存或删除 Key、同步编辑版本、开始或取消优化、处理结果复制、读取捕获结果及管理历史。编辑版本接口仅传递会话标识和数字，不传递文本。前端可获取“是否配置 Key”的状态，但无法通过这些命令读取已保存的 Key；系统快捷键、窗口和托盘逻辑留在后端。权限清单位于 `src-tauri/capabilities/default.json`；当前只授予主窗口 `core:default`，自定义命令由后端显式注册。

已注册的自定义命令及验证范围：

| 命令 | 验证方法 |
| --- | --- |
| `get_settings`、`save_settings`、`save_key`、`delete_key` | 模拟运行时 IPC 覆盖保存、读取状态和失败；隔离真实窗口验证设置和合成 Key 保存。 |
| `register_editor`、`note_editor_edit`、`take_capture`、`begin_operation`、`cancel_operation` | 模拟运行时验证参数、票据与编辑版本；隔离真实窗口通过合成采集事件验证部分完整调用链。 |
| `optimize` | 模拟运行时验证缺少配置和失效票据；隔离真实窗口使用固定结果验证成功路径，另有本机模拟服务及真实 Responses API 验证。 |
| `copy_result`、`auto_copy` | 隔离窗口站通过模拟运行时 IPC、实际 Windows 剪贴板和实际工作进程检查成功与拒绝；自动复制使用指定隔离桌面的测试启动器。 |
| `list_history`、`delete_history` | 按原文和正文检索本地记录，`query` 为字面关键词，`beforeId` 为上一页返回的 `next_before`。每页至多 30 条，末页游标为空。模拟运行时 IPC 验证查询、删除和清空，手动复制成功后的历史更新在隔离窗口站检查。 |
| `save_shortcut` | 隔离真实窗口通过设置界面验证冲突、保存和重启注册。 |

`cargo test --manifest-path src-tauri/Cargo.toml ipc_tests` 使用 Tauri 模拟运行时和项目配置，检查本地 IPC 参数、过期票据、远程来源和未注册命令；导航源判断有独立测试。模拟运行时与应用共用通用命令注册清单；依赖真实窗口运行时的快捷键设置命令由真实窗口测试覆盖。模拟运行时不会启动真实 WebView，真实窗口的导航及生命周期仍需桌面验收。

凭据测试使用临时 Windows 凭据项和合成值，检查跨进程读取、更新和删除；IPC 测试注入存储拒绝、读取及删除失败，并检查公开设置与数据库不包含测试密钥。缺少 Key 或模型时测试确认不会进入网络发送。真实应用重启后已使用用户配置的 Key 完成 Responses API 请求，没有读取或删除该 Key。

快捷键逻辑测试模拟注册冲突、注销和数据库保存失败；若回滚时系统仍无法释放新键，应用提示重启，事件处理只接受当前已保存的快捷键。交互桌面已实测快捷键触发、更换和旧键不再唤起；冲突与重启注册使用非激活测试桌面验证，托盘完整行为仍需验收。

## 使用与数据

在设置中保存自己的 OpenAI API Key 和模型名称。Key 交给 Windows 凭据管理器，普通数据库和日志不保存明文；所用库采用 `CRED_PERSIST_ENTERPRISE`，若 Windows 账户启用凭据漫游，Key 可能随同一账户出现在其他设备（[Windows 凭据持久化说明](https://learn.microsoft.com/windows/win32/api/wincred/ns-wincred-credentialw)）。优化请求发送到 OpenAI，取消不能撤回已发送内容。本地历史默认关闭，可手动开启、删除和清空；未启用数据库加密，删除不承诺安全擦除。

使用时先在目标输入框选中文字并复制，再按 `Ctrl+Alt+Shift+P`。应用显示原文、来源和优化结果；自动复制成功时可返回目标输入框手动粘贴，否则点击“复制”。直接选区读取在系统原生 `RICHEDIT50W` 的合成测试中可用；WinForms 富文本样例未取得 `TextPattern`，会使用剪贴板兜底。Codex App 的直接读取及端到端流程尚未验收。

首次打开的工作台底部说明快捷键可能立即发送旧剪贴板内容、取消与自动复制的限制，历史页说明删除不等于安全擦除。快捷键取得文本后会展示来源、原文和取消按钮；发送可能已经开始，取消不能撤回。

请求设置 `store: false`，但这不代表服务端零保留；具体适用范围以 [OpenAI API 数据控制说明](https://developers.openai.com/api/docs/guides/your-data)和账户配置为准。

Responses 请求使用 [Structured Outputs 的 `text.format` 格式](https://developers.openai.com/api/docs/guides/structured-outputs)，只发送本次原文和编辑指令，不接续会话或提供执行工具。完整原文编码在 JSON 数据字段中，减少原文中的外层任务被误当成本次模型指令的风险；模型仍可能误改语义，须检查结果。客户端不自动跟随 HTTP 重定向；遇到重定向时显示失败并保留原文，避免转发请求正文。认证、限流、超时、拒答、截断和无效结果等路径通过本地模拟服务与界面测试；真实模型样例及其局限见 `evaluation/runs/`。

网络请求可读取用户已启用的 Windows 手动系统代理，也遵循进程中的 HTTP(S) 代理环境变量；应用不会更改系统代理设置。单一 HTTP 代理地址已通过独立进程、临时注册表键和本地模拟代理验证，其他格式及 PAC 自动配置尚未验证。这不能证明具体代理线路或 OpenAI API 当前可连接。

全局快捷键尝试通过隔离进程读取选区；读取失败、焦点变化或目标无法确认时，使用用户预先复制的剪贴板文本作为兜底，并明确标记来源。已识别的受保护控件会阻止选区读取及剪贴板兜底，但 Windows 不保证所有应用均能被可靠识别，剪贴板也可能包含之前复制的内容。优化结果在剪贴板的序列号、所有者、格式与内容摘要均可确认且未变化时自动复制，写入会替换原内容；状态不明、格式不支持或检测到变化时保留结果并提示手动复制。Windows 剪贴板提供程序的并发行为无法完全控制，因此不能承诺检测所有变化。

Windows 集成测试通过独立登录会话创建新窗口站，并验证其与交互窗口站不同后，再在隔离剪贴板上测试真实子进程、变化保护、占用、延迟渲染及清空前后失败。使用 PowerShell 7 和 Rust 工具链运行 `./scripts/test-isolated-clipboard.ps1` 可复现；脚本使用不会经过网络验证的虚构凭据建立测试会话，不使用用户密码。Codex App 的 Rust 原生选区路径和完整桌面端到端流程尚未验收，请以 OpenSpec 任务进度为准。

环境、测试方法、观察和剩余竞争限制见 [Windows 剪贴板验证记录](evaluation/windows-clipboard.md)。

另可运行 `./scripts/test-isolated-clipboard.ps1 -Notepad`，在独立桌面验证经典记事本与 Promptly 剪贴板子进程的衔接；版本与限制见 [经典记事本验证记录](evaluation/windows-notepad.md)。

Codex 探针、快捷键、浮窗、托盘和凭据的当前观察与未验证范围见 [Windows 桌面能力验证记录](evaluation/windows-runtime.md)。

可运行 `./scripts/test-private-desktop-hotkey.ps1`，在不切换的测试桌面短暂验证 Windows 原生快捷键注册、冲突与释放；它不会发送按键或访问剪贴板，也不等同于实际 Tauri 应用的端到端测试。

可运行 `./scripts/test-private-app-window.ps1`，在非激活测试桌面验证真实窗口、部分 WebView 与 IPC 流程；脚本使用空凭据与仅在内存中的固定假凭据，并以固定结果模拟生成，禁用测试时的托盘和真实文本采集。测试按钮使用固定原文检查采集事件到结果界面的路径；它不等同于实际快捷键、剪贴板或模型调用。测试数据保留在系统临时目录，测试范围及复用目录的方法见桌面能力验证记录。

设置和历史由系统应用数据目录下的 SQLite 数据库存放；API Key 由 Windows 凭据管理器单独存放。NSIS 卸载脚本提供删除应用数据的选项，默认不勾选；脚本本身没有删除 Windows 凭据的步骤。实际安装、同版本更新和不删除应用数据的卸载已验证保留设置与历史；勾选删除应用数据的卸载未实测。若要移除 Key，请先在应用设置中删除，或卸载后在 Windows 凭据管理器中删除 Promptly 的凭据。数据库删除不等于安全擦除。
