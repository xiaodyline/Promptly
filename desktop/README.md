# Promptly 桌面应用 0.4.0

Promptly 使用 React、TypeScript、Tauri 2 和 Rust。0.4.0 提供流式预览、连接复用与后台划词交付，见[响应与发布验收](evaluation/response/README.md)。0.3.0 加入[可开关的划词浮窗](evaluation/selection-popup-0.3.0.md)。既有工作台和 Windows MVP 的验证范围分别见 [0.2.0 审查记录](evaluation/workspace-0.2.0.md)和 [MVP 归档](../openspec/changes/archive/2026-12-12-promptly-windows-mvp/)。

## 运行和构建

### 生成免安装 ZIP

在干净的 Windows x64 检出目录中准备下述开发依赖、Python 3.12 和 PowerShell 7。在仓库根目录运行以下命令，输出目录每次必须为空。

```powershell
Set-Location desktop
npm ci
npm run tauri build -- --no-bundle
Set-Location ..
python tools/release/package_zip.py tools/release/out
```

脚本校验程序版本、架构、许可和解压前后的摘要。公开下载使用 ZIP，后面的 NSIS 命令仅用于旧流程验证。见[发布说明](../docs/release.md)。

### 开发与测试

需要 Windows x64、Microsoft Edge WebView2 Runtime、Rust stable MSVC、Visual Studio C++ 构建组件、Node.js 和 npm。下列命令从 `desktop` 目录运行，先确保 Cargo 已在当前进程的 `PATH` 中。本次使用 Node.js 24.14.1、npm 11.11.0 和 Cargo 1.100.1。

| 目的 | 命令 |
| --- | --- |
| 按锁文件安装依赖 | `npm ci` |
| 启动桌面应用 | `npm run tauri dev` |
| 核对 npm、Cargo、Tauri 版本和 TypeScript 类型 | `npm run check` |
| 前端单元与交互测试 | `npm test` |
| 构建前端并执行布局回归 | `npm run test:layout` |
| Rust 格式和测试 | `cargo fmt --manifest-path src-tauri/Cargo.toml --check` 和 `cargo test --locked --manifest-path src-tauri/Cargo.toml --all-targets` |
| 生成 Windows 可执行文件 | `npm run tauri build -- --no-bundle` |
| 将刚构建的程序打成未签名的 NSIS 安装包 | `npm run tauri -- bundle --bundles nsis --ci --no-sign --no-binary-patching` |
| 使用 PowerShell 7 和 7-Zip 核对安装包版本、架构和内含程序 SHA-256 | `./scripts/verify-windows-package.ps1` |
| 用当前发布程序检查 Edge 选区、鼠标位置及密码框 | `node scripts/test-browser-selection.mjs --release` |
| 在非激活桌面验证工作台和划词浮窗 | `./scripts/test-private-app-window.ps1` |
| 用当前发布程序验证非前台目标会被拒绝 | `./scripts/test-private-desktop-hotkey.ps1 -FocusProbe` |

`npm run build` 先检查版本和类型，再用 Vite 生成 `dist`。单独运行 `npm run dev` 仅启动 Vite，桌面 IPC 需要 Tauri。前端的 `useEditorBridge` 接收窗口与采集事件，`useWorkspace` 协调请求和编辑，`useSettings`、`useHistory` 分别负责设置和历史。全局快捷键由 Rust 后端注册。

布局回归使用本机 Edge 和模拟 IPC，覆盖 6 种工作台尺寸与 340、400 像素宽的浮窗，截图写入 `src-tauri/target/layout`。发布程序和安装包分别位于 `src-tauri/target/release/promptly.exe` 与 `src-tauri/target/release/bundle/nsis/`。测试时的合成响应仅在调试构建和隔离脚本中启用。

## 前后端边界

工作台、划词浮窗和后台状态提示均加载应用打包的本地页面，生产环境 CSP 将脚本限制在本地，样式允许本地资源和内联样式，前端连接仅允许 Tauri IPC。开发环境额外允许本地 Vite WebSocket。导航守卫只允许 Tauri 本地源和 `about:blank`，调试构建额外允许 `http://localhost:1420`。未安装 URL 打开插件，前端没有直接调用 OpenAI 或读取已保存凭据的命令。Rust 按生效配置只向 OpenAI Responses 或 DeepSeek Chat Completions 发送单次请求，凭据分别保存在 Windows 的 Promptly.OpenAI 和 Promptly.DeepSeek，失败不切换服务。升级沿用旧 OpenAI 型号和 Key，未知型号需重选。

主窗口通过 Tauri 命令读取或保存普通设置、注册快捷键、保存或删除 Key、同步编辑版本、开始或取消优化、处理结果复制、读取捕获结果及管理历史。编辑版本接口仅传递会话标识和数字，不传递文本。前端可获取“是否配置 Key”的状态。系统快捷键、窗口和托盘逻辑留在后端。

`src-tauri/capabilities/default.json` 只给主窗口授予 `core:default`，`selection.json` 只给划词浮窗授予事件监听和取消监听权限。后端再按窗口标签限制自定义命令。浮窗只能获取会话元数据、调整自身、发起本次优化与复制，不能管理凭据、浏览历史或取消工作台请求。

下表列出已注册的自定义命令和对应验证方法。

| 命令 | 验证方法 |
| --- | --- |
| `get_settings`、`save_settings`、`save_key`、`delete_key` | 模拟运行时 IPC 覆盖保存、读取状态和失败。隔离真实窗口验证设置和合成 Key 保存。 |
| `register_editor`、`note_editor_edit`、`take_capture`、`begin_operation`、`cancel_operation` | 模拟运行时验证参数、票据与编辑版本。隔离真实窗口通过合成采集事件验证部分完整调用链。 |
| `optimize` | 模拟运行时验证缺少配置和失效票据。隔离真实窗口使用固定结果验证成功路径，另有本机模拟服务及真实 Responses API 验证。 |
| `copy_result`、`auto_copy` | 隔离窗口站通过模拟运行时 IPC、实际 Windows 剪贴板和实际工作进程检查成功与拒绝。自动复制使用指定隔离桌面的测试启动器。 |
| `list_history`、`delete_history` | 按原文和正文检索本地记录，`query` 为字面关键词，`beforeId` 为上一页返回的 `next_before`。每页至多 30 条，末页游标为空。删除单条必须传正数 `id` 和 `clearAll: false`，清空全部必须明确传 `clearAll: true` 且不提供有效编号。模拟 IPC 验证查询、删除及非法参数，隔离窗口站检查复制后回写。 |
| `save_shortcut` | 隔离真实窗口通过设置界面验证冲突、保存和重启注册。 |
| `set_popup_enabled`、`popup_opacity` | 主窗口单独保存开关，隔离桌面验证启用、关闭固定浮窗和重启恢复。 |
| `selection_snapshot`、`fit_selection`、`selection_action` | 划词浮窗读取内存快照，按内容调整位置和大小。隔离桌面验证显隐、展开和固定。 |
| `note_selection_edit` | 仅更新该浮窗当前版本的内存编辑稿，拒绝迟到编辑。关闭会话后清除，编辑本身不触发历史写入。 |
| `background_notice`、`show_notice` | 仅限独立状态窗口，读取模式与成功标记，按当前选区和轮次显示短时提示。无正文、凭据、服务端错误或工作台命令权限。 |
| `optimize_selection`、`copy_selection` | 首轮提交选区编号、模式和请求序号。后续提交生成版本和当前正文，历史关联由后端核对。隔离桌面使用内存剪贴板。 |

`cargo test --manifest-path src-tauri/Cargo.toml ipc_tests` 使用 Tauri 模拟运行时和项目配置，检查本地 IPC 参数、过期票据、远程来源和未注册命令。导航源判断有独立测试。模拟运行时与应用共用通用命令注册清单。依赖真实窗口运行时的快捷键设置命令由真实窗口测试覆盖。模拟运行时不会启动真实 WebView，真实窗口的导航及生命周期仍需桌面验收。

凭据测试使用临时 Windows 凭据项和合成值，检查跨进程读取、更新和删除。IPC 测试注入存储拒绝、读取及删除失败，并检查公开设置与数据库不包含测试密钥。缺少 Key 或模型时测试确认不会进入网络发送。真实 Responses API 的旧版验证见原始评估记录，本次离线测试使用合成值。

快捷键逻辑测试模拟注册冲突、注销和数据库保存失败。若回滚时系统仍无法释放新键，应用提示重启，事件处理只接受当前已保存的快捷键。旧版交互桌面曾实测快捷键触发、更换和旧键不再唤起。本次使用非激活桌面验证冲突与重启注册，托盘完整行为仍需单独验收。

## 使用与数据

1. 选择提供商，分别保存 API Key 和模型配置。已存 Key 显示固定圆点，思考等级默认中，滑块单独保存背景不透明度（80%–100%，缺省 100%，已保存值不变）。悬停或聚焦信息图标查看说明。点击快捷键卡片录制，Esc 取消。录制与密钥操作期间暂停新采集。未保存的模型和快捷键不会生效。历史开关即时独立保存，关闭后再开启不会补存旧请求。离开设置页或关闭窗口会清空未提交的 Key。右上角仅显示本地配置。主动点击「测试连接」时使用已保存的目标和固定示例，可能产生一次 API 费用，15 秒超时，不自动重试，不写历史或剪贴板。
2. 在原文框输入或粘贴文本，选择简洁或增强，按 `Ctrl+Enter`。输入法选词、按住不放和已有任务进行中不会重复发送。生成中修改右栏时，新结果先作为候选供你选择，采用候选后请手动复制。
3. 原文改动后，旧结果会标明对应此前的原文。结果区可用 `Ctrl+Z` 撤销、`Ctrl+Y` 重做。复制仅包含正文。清空工作台需要确认，保留历史和剪贴板。取消或关闭窗口会停止本地等待，无法撤回已发送的请求。空闲时关闭窗口只会隐藏它。
4. 使用全局快捷键前，在目标输入框选中并复制要处理的文字，再按 `Ctrl+Alt+Shift+P`。读取选区失败时可能直接发送旧剪贴板内容。结果复制后由你粘贴。新快捷键至少包含 Ctrl、Alt 或 Super 之一。仅含 Ctrl 加 A、C、V、X、Y、Z 或回车的组合保留给编辑。旧版不合规的键仍可在设置中修改，启动时不注册。

### 划词浮窗

未固定时，操作栏和空闲结果失焦会关闭。生成中切到其他应用只会隐藏浮窗，后台继续生成。完成时沿用点击时的剪贴板基准，无法确认未变化就跳过复制。状态提示不显示正文、不抢焦点。可以在托盘「查看划词任务」中找回编辑稿、检查待确认项或手动复制，也可在生成中通过「取消划词任务」停止等待。

主动关闭、取消、有效的新划词替换、全局快捷键或禁用浮窗会结束旧任务。固定后仅切换窗口或划选其他文本不会替换会话。仅保留当前会话的内存状态，退出后不能从托盘找回，历史保存仍由用户设置控制。已派发的系统写入和已发送的网络请求无法撤回。

在设置中单独开启「划词浮窗」。开关默认关闭，立即保存，保留其余配置草稿。开启后在其他应用拖选或双击选词，浮窗会出现在松手位置附近，不主动抢焦点。操作栏隐藏原文，点击「简洁」或「增强」发送选区。再次操作只发送当前编辑稿。浮窗自动复制默认开启，偏好独立保存。关闭后仍可手动复制，重新开启只对新请求生效。剪贴板未变化时自动复制会覆盖原内容，包括图片、富文本和文件列表，仍可手动复制正文。图钉可跨窗口保留当前内容，齿轮打开设置。关闭开关会收起浮窗并停止它的本地等待，全局快捷键和工作台继续可用。

Rust 只在开关开启时观察鼠标按键状态，在手势起止时取点。松手后立即启动独立进程，通过 Windows UI Automation 复核前台窗口、控件归属、密码标识、焦点和松手位置，连续读到同一选区才显示操作栏。新手势会撤销旧探测。目标不支持、超时、选区无效或已过期时静默跳过。只有全局快捷键允许剪贴板兜底，操作栏不使用剪贴板，不调用模型，也不写历史。手动优化沿用已保存的模型和历史许可。

### 本地存储

- Key 保存在 Windows 凭据管理器中，普通数据库和日志不保存明文。所用库采用 `CRED_PERSIST_ENTERPRISE`，启用凭据漫游后可能随同一账户同步到其他设备，见 [Windows 凭据持久化说明](https://learn.microsoft.com/windows/win32/api/wincred/ns-wincred-credentialw)。删除 Key 前会请求确认。
- 设置和历史存放在应用数据目录的 `promptly.sqlite3`。历史默认关闭。仅当请求开始到写入期间持续开启，才记录原文、结果、模式、模型、时间与待确认项。旧表自动补列，旧记录的待确认项为空。手动复制编辑后的正文时，同样要求复制期间持续开启历史，复制成功后才更新关联记录。关闭保存保留已有记录。
- 历史按新到旧每页 30 条，搜索会查找全部记录的原文和结果，按字面匹配，时间按本地时区显示。打开记录会替换工作台内容。删除一条和清空全部都需要确认，清空也会删除未加载和搜索未命中的记录。历史未加密，删除不保证安全擦除。

### 发送与采集

OpenAI 请求设置 `store: false`，但这不代表服务端零保留。具体适用范围以 [OpenAI API 数据控制说明](https://developers.openai.com/api/docs/guides/your-data)和账户配置为准。

OpenAI Responses 使用 [Structured Outputs](https://developers.openai.com/api/docs/guides/structured-outputs)，DeepSeek Chat 使用 JSON Object。两者均以 SSE 接收片段。每次只发送本轮输入和编辑指令，不接续历史或提供执行工具。两个窗口按服务复用 HTTP 连接，凭据每次独立设置，不跟随重定向、不自动重发、不缓存优化结果。模型仍可能误改语义，须检查结果。

工作台和浮窗只预览解码完整的正文，预览不能编辑或复制，不包含推理、原始 JSON 或待确认项。收到正常终态并通过整份校验后即可操作，动画不会推迟复制。等待超过 3 秒和 8 秒时更新进度提示。断流或超时会撤销临时预览，保留原稿和已有编辑。点击「重试」沿用本轮输入和模式，重新检查剪贴板。输入或提供商变更后需重新明确生成。工作台等待时可继续编辑旧稿，新结果将作为候选，不自动复制。

网络请求可读取用户已启用的 Windows 手动系统代理，也遵循进程中的 HTTP(S) 代理环境变量。应用不会更改系统代理设置。单一 HTTP 代理地址已通过独立进程、临时注册表键和本地模拟代理验证，其他格式及 PAC 自动配置尚未验证。这不能证明具体代理线路或 OpenAI API 当前可连接。

全局快捷键尝试通过隔离进程读取选区。读取失败、焦点变化或目标无法确认时，使用用户预先复制的剪贴板文本作为兜底，并明确标记来源。已识别的受保护控件会阻止选区读取及剪贴板兜底，但 Windows 不保证所有应用均能被可靠识别，剪贴板也可能包含之前复制的内容。工作台的优化结果在剪贴板的序列号、所有者、格式与内容摘要均可确认且未变化时自动复制，写入会替换原内容。状态不明、格式不支持或检测到变化时保留结果并提示手动复制。Windows 剪贴板提供程序的并发行为无法完全控制，因此不能承诺检测所有变化。

## Windows 集成验证

Windows 集成测试通过独立登录会话创建新窗口站，并验证其与交互窗口站不同后，再在隔离剪贴板上测试真实子进程、变化保护、占用、延迟渲染及清空前后失败。使用 PowerShell 7 和 Rust 工具链运行 `./scripts/test-isolated-clipboard.ps1` 可复现。脚本使用不会经过网络验证的虚构凭据建立测试会话，不使用用户密码。Codex App 的 Rust 原生选区路径和完整桌面端到端流程尚未验收，请以 OpenSpec 任务进度为准。

环境、测试方法、观察和剩余竞争限制见 [Windows 剪贴板验证记录](evaluation/windows-clipboard.md)。

另可运行 `./scripts/test-isolated-clipboard.ps1 -Notepad`，在独立桌面验证经典记事本与 Promptly 剪贴板子进程的衔接。版本与限制见 [经典记事本验证记录](evaluation/windows-notepad.md)。

Codex 探针、快捷键、浮窗、托盘和凭据的当前观察与未验证范围见 [Windows 桌面能力验证记录](evaluation/windows-runtime.md)。

可运行 `./scripts/test-private-desktop-hotkey.ps1`，在不切换的测试桌面短暂验证 Windows 原生快捷键注册、冲突与释放。它不会发送按键或访问剪贴板，也不等同于实际 Tauri 应用的端到端测试。

运行 `node scripts/test-browser-selection.mjs --release` 会短暂打开独立的 Edge 测试窗口。脚本在本地合成页面里模拟拖选，用发布版工作进程读取网页正文和多行输入框，核对空选区、密码框和鼠标位置不符时的返回值，最后关闭测试浏览器。运行期间保持测试页面在前台。

运行 `./scripts/test-private-app-window.ps1`，在非激活测试桌面验证两个真实窗口、WebView 与 IPC 流程。脚本使用空凭据与仅在内存中的固定假凭据，并以固定结果模拟生成，禁用测试时的托盘和真实文本采集。测试按钮使用固定原文检查采集事件到结果界面的路径。测试数据保留在系统临时目录，复用目录的方法见桌面能力验证记录。该脚本会多次启动 `target/debug/promptly.exe`，运行时请依次执行其他会重建该文件的 Rust 测试。

## 卸载

NSIS 卸载脚本提供删除应用数据的选项，默认不勾选。脚本本身没有删除 Windows 凭据的步骤。0.1.0 的安装、同版本更新和保留数据卸载曾验证设置与历史仍在。0.2.0 至 0.4.0 未执行安装和卸载。若要移除 Key，请先在应用设置中删除，或卸载后在 Windows 凭据管理器中删除 Promptly 的凭据。数据库删除不等于安全擦除。

工作台悬停或聚焦模式可查看说明，Esc 收起。快捷键、划词、历史状态分别链接对应设置。浮窗在按下时核对原生输入，释放前无法确认基准时只提供手动复制。成功只更新按钮，异常信息显示在下方。两处待确认项均可折叠，始终不随正文复制。

历史页按本地日期分组，支持原文或结果字面检索和模式筛选。旧润色记录归入增强筛选并保留原标签。单击或上下键预览，窄屏返回列表继续浏览。复制不回写记录。双击或在工作台打开会先检查草稿与在途生成，更多菜单可清空全部。
