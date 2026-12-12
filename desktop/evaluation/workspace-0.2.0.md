# Promptly 0.2.0 审查与验收

2026-12-12 在 Windows x64 上从 `3ba5de5` 开始审查。OpenSpec 变更 [refine-promptly-workspace](../../openspec/changes/archive/2026-12-12-refine-promptly-workspace/tasks.md) 已完成 13 项任务并归档。沿用 Tauri 2、React 和 Rust，将界面状态拆开管理，并把历史许可、请求失效和快捷键约束放在 Rust 端统一判定。

## 发现与修复

| 影响 | 复现方式 | 0.2.0 的处理 |
| --- | --- | --- |
| 未授权保存 | 开始生成或复制后关闭历史再开启，旧版只在最后检查开关 | 操作开始时记录许可版本，关闭时使旧许可失效，SQLite 在写入时再次核对。复制成功与回写失败分别反馈 |
| 误删历史 | 模拟 IPC 省略删除参数，空编号进入清空分支 | 验证单条编号和清空标志，拒绝缺失或矛盾的指令。搜索中清空也明确说明范围。删除、清空、移除 Key 和重置工作台均需确认 |
| 旧请求干扰编辑 | 取消后旧请求仍等待网络。生成期间编辑右栏，或复制时切换记录 | 票据失效会唤醒本地等待并丢弃请求。提交写入前再次检查。新结果先作为候选预览，旧复制回包不能改变当前提示 |
| 结果归属不清 | 修改原文后旧结果和已复制状态仍像当前结果 | 标出此前原文和实际生成模式，修改、撤销、重做都会撤销复制成功标记。空闲隐藏不再提示取消 |
| 历史无法找回 | 存入 240 条记录，查找最早一条，或重新打开带待确认项的结果 | 以编号为游标，每页最多 30 条，全库字面检索，本地时间展示。旧表补列并保留原编号。切页、删除和查询并发时丢弃旧响应 |
| 设置状态误导 | 未设置 Key 时查看状态，保存等待中继续输入，离开设置页再返回 | 分离草稿、已生效配置与读取失败，提交互斥，保留后续输入。离开设置或隐藏窗口清空未提交的 Key |
| 快捷键误触 | 尝试将单键或常用编辑键注册为可能立即发送文本的全局快捷键 | 启动、保存和事件处理共用规则，按解析后的等价组合判定。冲突时保留手动入口，最小化后可恢复窗口 |
| 小窗口操作受阻 | 缩小窗口，生成中修改结果，查看长文字和候选操作 | 工作台、历史、设置独立视图，缩短紧凑窗口工具栏。原文框支持 Ctrl+Enter，过滤输入法选词和重复按键。确认框默认聚焦取消 |
| 构建与测试漂移 | 清单允许安装缺失所需 API 的 React 版本，测试副本被重复计数，焦点探针读取旧可执行文件 | 核对锁文件、产品版本和 Vite 类型，移除未使用的前端依赖，排除 Cargo 产物目录，焦点检查拒绝版本不一致的程序 |

## 界面预览

截图使用打包页面和合成数据，未读取个人历史或调用模型。

[首次使用](ui-0.2.0/1060-first.png) · [复制成功](ui-0.2.0/1060-copied.png) · [需手动复制](ui-0.2.0/1060-result.png) · [小窗口候选](ui-0.2.0/760-candidate.png) · [历史](ui-0.2.0/1060-history.png) · [设置](ui-0.2.0/1060-settings.png)

## 验证记录

以下命令从 `desktop` 运行。两种 Rust 配置包含重复用例，分别计数。

| 验证 | 结果 |
| --- | --- |
| `npm ci --offline --ignore-scripts`，`npm ls --depth=0`，`npm run build` | 隔离目录按锁文件安装、检查应用与配置类型、核对 0.2.0 版本并构建通过 |
| `npm test` | 68 项通过。新增断言复现并覆盖搜索乱序、删除中离开再返回、草稿和复制状态等问题 |
| `npm run test:layout` | 本机 Edge 使用模拟 IPC。1060×760、760×580、880×650、1440×900 和 744×542 各 13 个状态。65 张截图检查横向溢出，关键按钮检查可见范围和中心点命中，另检查键盘与焦点恢复 |
| `cargo fmt` 和 `cargo clippy` | 桌面应用和探针均通过格式检查。Clippy 使用 `--all-targets -- -D warnings`，应用默认配置及隔离测试配置均通过 |
| `cargo test --locked --offline --manifest-path src-tauri/Cargo.toml --all-targets` | 默认配置通过 45 项库测试和 2 项工作进程测试 |
| 同一命令加 `--features private-desktop-test` | 通过 47 项库测试和 3 项工作进程测试。两种配置都默认跳过 3 项，隔离剪贴板另行执行，2 项真实模型测试未调用 |
| `./scripts/test-isolated-clipboard.ps1` | 修复模拟 IPC 阻塞所有者窗口消息的问题后连续通过 3 次。覆盖真实子进程、自动复制、内容变化、占用、延迟渲染、手动复制与历史更新 |
| `./scripts/test-isolated-clipboard.ps1 -Notepad` | 经典记事本的中文单行、多行、空选区检查通过。未取得 TextPattern，中文单行和多行走预复制文本兜底，模拟优化后手动粘贴和撤销通过 |
| `./scripts/test-private-desktop-hotkey.ps1` | 非激活桌面上验证注册、重复注册被拒、释放与重新注册 |
| `./scripts/test-private-app-window.ps1` | 隔离真实 Tauri 和 WebView2，使用临时数据库、固定 Key 和合成结果。检查 IPC、CSP、缺少配置、快捷键冲突与重启、最小化恢复、编辑撤销、复制失败保留和关闭隐藏。每轮使用独立 WebView2 目录并复用测试数据库，解决重启时的配置占用 |

剪贴板、记事本和真实窗口脚本的成功复测均报告交互剪贴板序列号前后一致。未读取交互剪贴板内容。

## 发布包

使用 [构建说明](../README.md) 中的两条 Tauri 命令先生成 Windows x64 程序，再打包为未签名的 NSIS 安装程序。两者的产品版本和文件版本均为 0.2.0。产物位于本地 `src-tauri/target/release`，不随 Git 提交。

| 本次构建产物 | 字节 | SHA-256 |
| --- | ---: | --- |
| `promptly.exe` | 8,314,880 | `1448C000DE05C7C255A748B78847B408FE51891931E4CAFCB5F4C19A4C91E38E` |
| `bundle/nsis/Promptly_0.2.0_x64-setup.exe` | 3,060,300 | `C9E3A2978E505D6B84B540463D3B9745D4DE3BB77072601E0FFABA7DECF7DB0A` |

- `./scripts/verify-windows-package.ps1` 检查版本、x64 图形程序类型和压缩内容。7-Zip 21.07 流式读取的包内程序与发布程序 SHA-256 相同。7-Zip 将部分 NSIS 指令标为 `BadCmd=13`，本次没有运行安装脚本。
- `./scripts/test-private-desktop-hotkey.ps1 -FocusProbe` 先验证会拒绝旧版 0.1.0，再用新建的 0.2.0 程序复测。隔离控件获得线程焦点但未成为前台窗口，选区工作进程返回 `unavailable` 且未返回文本。
- 直接调用发布版工作进程，空目标句柄和无效剪贴板命令分别返回 `unavailable` 和 `error`，均不返回文本。

## 验证边界

- 本轮未使用个人 API Key，未调用真实 OpenAI 接口。模拟响应验证请求流程，不能据此评估模型的改写质量。
- 非激活桌面使用合成采集事件，禁用托盘。尚未验证 Codex App 的选区直读、实际快捷键到目标应用粘贴的完整路径和真实托盘菜单。
- 未安装、升级或卸载用户的桌面应用。旧版实机记录见 [桌面](windows-runtime.md)、[记事本](windows-notepad.md)和[剪贴板](windows-clipboard.md)。

## 规格复核

按 `spec-driven` 流程完成[提案](../../openspec/changes/archive/2026-12-12-refine-promptly-workspace/proposal.md)、[设计](../../openspec/changes/archive/2026-12-12-refine-promptly-workspace/design.md)、[规格差异](../../openspec/changes/archive/2026-12-12-refine-promptly-workspace/specs/)和实施验收。四份主规格合计新增 9 项要求，修订 1 项，既有场景全部保留。归档前后均通过 `openspec validate --all --strict`。

| 主规格 | 合并后要求数 | 场景数 |
| --- | ---: | ---: |
| [本地工作区](../../openspec/specs/local-workspace/spec.md) | 9 | 20 |
| [提示词优化](../../openspec/specs/prompt-optimization/spec.md) | 7 | 16 |
| [结果交付](../../openspec/specs/result-delivery/spec.md) | 6 | 14 |
| [文本采集](../../openspec/specs/text-capture/spec.md) | 4 | 11 |
