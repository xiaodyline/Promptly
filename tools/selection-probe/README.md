# 选区与剪贴板只读探针

用于在 Windows 上手动检查当前前台输入控件是否暴露 UI Automation `TextPattern`，并比较用户预先复制的测试文本。程序不会修改输入框或剪贴板，不发送网络请求，也不会打印实际选区和剪贴板内容。它不是 Promptly 应用，也不能证明剪贴板并发保护已经可用。

## 编译

在项目根目录的 PowerShell 中执行：

```powershell
$probeDir = Join-Path $env:TEMP 'PromptlySelectionProbe'
New-Item -ItemType Directory -Force -Path $probeDir | Out-Null
& 'C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe' /nologo /target:exe "/out:$probeDir\SelectionProbe.exe" /reference:System.Windows.Forms.dll /reference:'C:\Windows\Microsoft.NET\Framework64\v4.0.30319\WPF\UIAutomationClient.dll' /reference:'C:\Windows\Microsoft.NET\Framework64\v4.0.30319\WPF\UIAutomationTypes.dll' 'tools\selection-probe\Program.cs'
```

本机自带的 .NET Framework 和上述程序集可用；其他 Windows 环境需要先确认这些文件存在。

当前开发机记录：Windows build `10.0.22000`、Codex App `26.1201.5006.0`（x64）。探针已编译并检查无效参数处理；尚未取得 Codex App 的选区或剪贴板实测结果。

## 单行和剪贴板兜底

1. 在 Codex App 的输入框准备一段未发送的测试文字 `Promptly 测试 ABC 123`，不要覆盖已有草稿。
2. 在 PowerShell 中执行 `& "$env:TEMP\PromptlySelectionProbe\SelectionProbe.exe" single`。
3. 在倒计时结束前切回 Codex App，选中完整测试文字，并按 `Ctrl+C`。不要发送消息。
4. 倒计时结束后查看控制台输出。`支持 TextPattern` 和 `选区与测试文本匹配` 表示直接读取结果；`剪贴板与测试文本匹配` 表示读取预复制文本的结果。请只分享输出的状态，不要分享其他草稿内容。

## 多行和空选区

- 多行：输入两行 `Promptly 第一行`、`第二行 ABC 123`，运行探针时使用 `multi`，选中并复制这两行。
- 空选区：运行时使用 `empty`，切回输入框只放置光标，不选中文字。剪贴板可能仍有旧内容，输出只作为状态，不能将其视为当前选区。

探针会先检查受保护属性，再检查焦点是否属于前台窗口；识别为受保护字段时不会读取选区或剪贴板。由于不同控件的 UI Automation 实现可能不同，无法确认焦点归属时会停止读取。后续还需要单独验证焦点切换、超时、密码控件和剪贴板并发场景。
