# Promptly

[English](README_EN.md) · [Windows 下载](https://github.com/xiaodyline/Promptly/releases) · [更新记录](CHANGELOG.md)

Promptly 是一个 Windows 桌面提示词编辑器。把想说的话写下来，发送给 AI 前，先纠正错别字，删掉多余的口头话。

## 为什么做 Promptly

平时和 Agent 对话时，我经常想到哪儿写到哪儿。打字快了难免有错别字，有时候说了半天，其实就一个意思。没表达清楚的地方，还得反复补充解释。这样一来，不仅浪费了 Token，之前那些不准确的描述也会留在上下文里，干扰 Agent 对后续需求的理解。

有时候，我会专门开一个新对话，让 AI 帮我优化提示词，再把结果复制回原来的对话。虽然效果不错，但频繁地来回切换、复制粘贴，确实有点麻烦，也容易打断思路。

所以我做了 Promptly。我希望能在原来的输入框里随手写下自己的想法，按一下快捷键就能整理好提示词，确认后再发送，整个过程尽量不打断原来的思路。

## 改写效果

下面是两个项目测试用例，都使用「简洁」模式。正文和待确认项保留模型原始输出。

| 场景 | 输入 | 改写后 |
| --- | --- | --- |
| 纠正错字 | 把这个界面的安扭改成蓝色，不要动其他样式。 | 把这个界面的按钮改成蓝色，其他样式保持不变。 |
| 精简口语 | 麻烦帮我看一下，能不能请你检查一下这个配置文件有没有问题，主要是检查一下配置。 | 请检查这个配置文件是否存在问题，重点检查配置内容。 |

第一条另有待确认项「是要将界面中的所有按钮改成蓝色，还是只改某个按钮？」第二条没有追问。待确认项单独显示，复制时只取正文。

**单次成本**　2026-12-13 使用 gpt-6-luna 中档思考实测，两次请求按标准价平均约 **US$0.000165/次**。[查看用量与计算过程](docs/examples.md)

![工作台左侧输入原文，右侧预览并编辑结果](desktop/evaluation/desktop-experience/1060-workspace.png)

## 开始使用

### 下载免安装版

1. 打开 [Releases](https://github.com/xiaodyline/Promptly/releases)，选择 `Promptly-vX.Y.Z-windows-x64.zip`。GitHub 自动生成的 Source code 是源码。首版验收通过后才会提供程序包。
2. 对照 `SHA256SUMS.txt` 核验 ZIP，解压后打开 `Promptly.exe`。程序未签名，需要 Windows x64 和 [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)。
3. 更新时先从托盘退出，再解压新版。配置和历史保存在当前 Windows 账户的应用数据目录，换目录无需搬迁。

### 本地编译

准备 Git、Node.js 24、Rust stable MSVC、Visual Studio C++ 构建工具和 WebView2，在 PowerShell 中运行以下命令。

```powershell
git clone https://github.com/xiaodyline/Promptly.git
Set-Location Promptly/desktop
npm ci
npm run tauri build -- --no-bundle
.\src-tauri\target\release\promptly.exe
```

### 第一次优化

1. 打开「设置」，选择 OpenAI 或 DeepSeek，填写自己的 API Key 并点击「保存 Key」。选择模型和思考等级，点击「保存设置」。
2. 在工作台选择「简洁」进行纠错、去重，或用「增强」整理任务顺序和约束。输入原文后按 `Ctrl+Enter`。对照原文检查结果，编辑后可再次复制。
3. 切回目标应用粘贴。若剪贴板已变化，请手动点「复制」。

也可以在设置中开启[划词浮窗](desktop/evaluation/desktop-experience/1060-popup-enabled.png)。在支持读取选区的应用中选中文字，点击「简洁」或「增强」才发送。切走后可从托盘找回结果。自动复制可以单独关闭。

## 隐私与费用

优化时，原文会发送给所选模型服务商，由你的 API 账户付费。每次优化、重试或主动测试连接都会单独发出请求。使用默认快捷键 `Ctrl+Alt+Shift+P` 时，读取选区失败可能发送剪贴板中的旧文本，请先确认内容。

两家密钥分别保存在 Windows 凭据管理器。本地历史默认关闭，开启后存入未加密的本地数据库。解压目录中不保存密钥或历史。

[开发与验证](desktop/README.md) · [发布手册](docs/release.md) · [MIT 许可](LICENSE)
