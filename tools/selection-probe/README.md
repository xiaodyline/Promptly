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

当前开发机记录：Windows build `10.0.22000`、Codex App `26.1201.5006.0`（x64）。第一次手动测试时前台是 Windows Terminal，并非 Codex App；该控件读取选区时发生 `AccessViolationException`。第二次用户确认前台为 `ChatGPT`，受保护字段为 `False`、焦点属于前台窗口、`TextPattern` 可用，但选区读取子进程退出码为 `-1073741819`（访问冲突），未读取剪贴板。该单次观察表明直接读取尚不可靠，不能证明此 API 或 Codex 一定不支持其他实现；多行、空选区、焦点变化和密码控件仍未完成 Codex 实测。

记事本 `11.2609.11.0` 使用新建测试文件选中单行后，探针同样检测到非受保护字段、焦点属于前台窗口且支持 `TextPattern`，但读取子进程以 `-1073741819` 退出。由于 Codex 和记事本均通过同一 .NET Framework 探针访问，现象不能单独归因于目标应用，需对其他实现单独验证。使用 Windows Forms 从当前剪贴板读取已写入的测试字符串并做内存比较，结果一致；此次只覆盖纯文本读取，未覆盖并发、延迟渲染或剪贴板恢复。进行该测试时辅助代码加载失败，写入的测试文本未能自动恢复原有剪贴板内容；后续测试不得以覆盖用户现有剪贴板的方式进行。

另用 Rust 原生 Windows API 分别在本进程和独立子进程创建隐藏 RichEdit 控件，通过 UI Automation 读取单行中文、多行、空选区并检查密码属性，八项均通过。跨进程提供方运行自己的消息循环；测试不切换用户窗口或焦点，也不访问剪贴板。它不代表 Codex 或记事本的原生读取已经通过。测试代码位于 `tools/native-selection-probe`，可执行 `cargo run -- --self-test` 复现。

在自动复制关闭的配置下，以应用的剪贴板子进程只读调用当前剪贴板：状态为成功，读到非空文本，与 Windows Forms 的独立只读结果完全一致，读取前后序列号一致；当前内容与预设测试文本不一致，未输出或记录实际内容。该结果仅证明当时能读取并还原当前文本，不能证明所读内容是目标选区，也未验证并发复制、延迟渲染和完整快捷键流程。

## 单行和剪贴板兜底

1. 在 Codex App 的输入框准备一段未发送的测试文字 `Promptly 测试 ABC 123`，不要覆盖已有草稿。
2. 在 PowerShell 中执行 `& "$env:TEMP\PromptlySelectionProbe\SelectionProbe.exe" single`。
3. 在 30 秒倒计时结束前切回 Codex App，选中完整测试文字，并按 `Ctrl+C`。不要发送消息，保持 Codex App 窗口在最前面直到倒计时结束，不要提前切回 PowerShell。
4. 倒计时结束后，等待约 7 秒，再切回 PowerShell 查看输出。`前台进程` 不能是 Windows Terminal；`支持 TextPattern` 和 `选区与测试文本匹配` 表示直接读取结果；`剪贴板与测试文本匹配` 表示读取预复制文本的结果。请只分享输出的状态，不要分享其他草稿内容。

## 多行和空选区

- 多行：输入两行 `Promptly 第一行`、`第二行 ABC 123`，运行探针时使用 `multi`，选中并复制这两行。
- 空选区：运行时使用 `empty`，切回输入框只放置光标，不选中文字。剪贴板可能仍有旧内容，输出只作为状态，不能将其视为当前选区。

探针会先检查受保护属性，再检查焦点是否属于前台窗口；识别为受保护字段时不会读取选区或剪贴板。选区读取在独立子进程中完成，超时或崩溃不会令主进程直接崩溃。由于不同控件的 UI Automation 实现可能不同，无法确认焦点归属时会停止读取。后续还需要单独验证焦点切换、密码控件和剪贴板并发场景。
