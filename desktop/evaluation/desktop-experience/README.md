# Promptly 桌面体验验收 · 2026-12-13

应用变更截至 fd12d42。版本号沿用 0.4.0，未执行安装、发布或覆盖用户正在使用的程序。下面的命令在 desktop 目录运行。

## 自动回归

| 检查 | 结果 |
|---|---|
| `npm test` | 122 项通过，含组合输入、减少动态效果、长文、断流、取消和手动重试 |
| `npm run build` | 版本、类型检查与打包通过 |
| `cargo fmt --manifest-path src-tauri/Cargo.toml --check` | 通过 |
| `cargo test --locked --manifest-path src-tauri/Cargo.toml --all-targets` | 83 项库测试与 2 项工作进程集成测试通过，默认跳过隔离剪贴板及 3 项在线测试 |
| `npm run test:layout` | [布局与联动日志](layout.txt)，6 个主窗口视口和 2 个浮窗宽度通过 |
| `./scripts/test-settings-upgrade.ps1` | 使用 5372079 中 0.4.0 的 Store 创建合成库，新版打开、保存、重启，再使用旧版读取。模型、档位、历史、旧模式、问题和 91% 不透明度保留。凭据代码一致，独立临时凭据跨进程读写及清理通过 |

## 真实系统及模拟范围

- [真实 Windows 窗口](windows.txt)运行 `./scripts/test-private-app-window.ps1`。非激活桌面上的 Tauri 与 WebView2 实测配置、快捷键注册冲突、保存与重启、浮窗操作、最小化恢复和编辑撤销。使用合成输入、测试凭据、固定响应和内存复制，未在用户交互桌面触发真实全局快捷键。
- [隔离剪贴板](clipboard.txt)运行 `./scripts/test-isolated-clipboard.ps1`。在独立窗口站操作真实系统剪贴板和子进程，覆盖非文本、变化保护、锁占用、超时及手动复制。两项隔离测试均检查交互剪贴板序列号未变。
- Edge 使用模拟 IPC 测量 1060×760、760×580、944×730、880×650、1440×900、744×542 和 340、400 宽浮窗。设备缩放因子覆盖 100%、125%、150%，未改变 Windows 系统缩放。检查横向溢出、主要控件命中、焦点、键盘和长文。
- 同一条合成记录从划词、模拟后台完成、托盘恢复到历史预览、工作台打开和设置变更。Rust 另测隐藏会话、菜单找回、重复动作、历史许可和状态脱敏。真实系统托盘菜单及物理按键到模型的全链路未实测。快速点按在松开前未确认基准会跳过自动复制。
- 连接测试走本地回环服务，验证固定输入、超时、鉴权错误和不重试。独立的[点号质量实测](../runs/punctuation-v1-review.md)共两轮 12 次真实请求，第二轮 6 项通过。52 组旧回放仅验证传输一致性。

## 截图

[工作台](1060-workspace.png) · [最小窗口](760-workspace.png) · [编辑结果](744-result.png) · [短浮窗](340-popup-result.png) · [长浮窗](400-popup-long.png) · [历史双栏](1060-history.png) · [窄屏列表](744-history.png) · [窄屏详情](744-detail.png)

[模型与服务](1060-settings.png) · [划词浮窗](1060-popup-enabled.png) · [快捷键](1060-shortcut.png) · [历史与隐私](1060-privacy.png) · [关于](1060-about.png) · [紧凑设置](744-settings.png)
