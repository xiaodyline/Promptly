# Promptly

Promptly 是 Windows 桌面提示词编辑器。它调用 OpenAI 将原文精简或增强，保留原文和可编辑结果供你比对，最后由你粘贴到目标窗口。

默认的「增强」会梳理任务依赖，按原文约束补充必要核验。「简洁」只纠错、去重和调整语序。两种模式每次只请求一次，待确认项单独显示。

下方截图来自 0.3.0，旧版「润色」已升级为「增强」。打开旧记录仍显示原来的模式，再次生成默认使用增强。

![Promptly 0.3.0 工作台，左栏为原始需求，右栏为可编辑结果和待确认项](desktop/evaluation/ui-0.3.0/1060-copied.png)

## 第一次使用

1. 在「设置」中分别保存自己的 OpenAI API Key 和模型名称。右上角显示的是已配置的模型。
2. 在「工作台」输入原文，选择「简洁」或「增强」，按 `Ctrl+Enter` 优化。检查正文和待确认项，按需要编辑。
3. 看到「已复制」后回到目标应用粘贴。剪贴板有变化或不支持自动复制时，使用工作台的复制按钮。

本地历史默认关闭。开启后，只有从发起优化到保存全程都允许记录的请求才会写入。历史保存在未加密的本地数据库，API Key 单独保存在 Windows 凭据管理器。

## 在其他应用里划词

打开「[设置](desktop/evaluation/ui-0.3.0/1060-settings.png) → 划词浮窗」。开关默认关闭，切换后立即生效，重启后保留。工作台底部的划词状态也能直接进入设置。

1. 用鼠标拖选文字或双击选词，松手后在鼠标旁预览原文。主窗口可以留在托盘里。
2. 点击「简洁」或「增强」才会把选中的原文发给 OpenAI。在浮窗内编辑结果，点「复制」只复制正文。
3. 点击外部或按 `Esc` 收起浮窗。要跨窗口保留内容，先点图钉。点齿轮可回到设置关闭自动弹出。

![划词后预览原文](desktop/evaluation/ui-0.3.0/400-preview.png)
![润色后的可编辑正文和待确认项，使用示例数据](desktop/evaluation/ui-0.3.0/400-popup-result.png)

划词预览只使用 Windows UI Automation 能读取的选区，遇到已识别的密码框、空选区或不支持的应用会静默跳过。预览不会读写剪贴板或保存历史。

全局快捷键仍可单独使用。先选中并复制目标文本，再按默认快捷键 `Ctrl+Alt+Shift+P`。快捷键会优先读取选区，失败时可能直接发送剪贴板中的旧文本。取消会停止本地等待，已经发送的内容无法撤回。

## 开发与验证

在 Windows x64 上准备 Node.js、Rust MSVC、Visual Studio C++ 构建工具和 WebView2 后，从仓库根目录启动。

```powershell
Set-Location desktop
npm ci
npm run tauri dev
```

- [开发、打包和数据说明](desktop/README.md)列出复现命令、IPC 边界和 Windows 隔离测试。
- [0.3.0 划词浮窗验证](desktop/evaluation/selection-popup-0.3.0.md)记录选区读取、双窗口交互、重启和剪贴板测试。
- [0.2.0 审查与验收记录](desktop/evaluation/workspace-0.2.0.md)记录问题、改动和验证范围。
- [OpenSpec 规格](openspec/specs/)按文本采集、提示词优化、结果交付和本地工作区划分。在仓库根目录运行 `openspec validate --all --strict` 检查规格。
