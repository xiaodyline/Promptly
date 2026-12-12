# Promptly

Promptly 是 Windows 桌面提示词编辑器。它调用 OpenAI 将原文精简或润色，保留原文和可编辑结果供你比对，最后由你粘贴到目标窗口。

![Promptly 0.2.0 工作台，左栏为原始需求，右栏为可编辑结果和待确认项](desktop/evaluation/ui-0.2.0/1060-result.png)

## 第一次使用

1. 在「设置」中分别保存自己的 OpenAI API Key 和模型名称。右上角显示的是已配置的模型。
2. 在「工作台」输入原文，选择「简洁」或「润色」，按 `Ctrl+Enter` 优化。检查正文和待确认项，按需要编辑。
3. 看到「已复制」后回到目标应用粘贴。剪贴板有变化或不支持自动复制时，使用工作台的复制按钮。

从其他应用使用时，先选中并复制目标文本，再按默认全局快捷键 `Ctrl+Alt+Shift+P`。快捷键会优先读取选区，失败时可能直接发送剪贴板中的旧文本。取消会停止本地等待，已经发送的内容无法撤回。

本地历史默认关闭。开启后，只有从发起优化到保存全程都允许记录的请求才会写入。历史保存在未加密的本地数据库，API Key 单独保存在 Windows 凭据管理器。

## 开发与验证

在 Windows x64 上准备 Node.js、Rust MSVC、Visual Studio C++ 构建工具和 WebView2 后，从仓库根目录启动。

```powershell
Set-Location desktop
npm ci
npm run tauri dev
```

- [开发、打包和数据说明](desktop/README.md)列出复现命令、IPC 边界和 Windows 隔离测试。
- [0.2.0 审查与验收记录](desktop/evaluation/workspace-0.2.0.md)记录问题、改动和验证范围。
- [OpenSpec 规格](openspec/specs/)按文本采集、提示词优化、结果交付和本地工作区划分。在仓库根目录运行 `openspec validate --all --strict` 检查规格。
