# Promptly

[中文](README.md) · [Windows downloads](https://github.com/xiaodyline/Promptly/releases) · [Changelog](CHANGELOG.md)

Promptly is a Windows desktop editor for AI prompts. Fix typos and trim repeated phrases before sending a message.

## Why I built it

I often type as I think. I miss words, hit the wrong key or repeat myself. Both the original message and the corrections then stay in the agent’s context. I wanted a chance to review my wording first, while keeping references like “the one above” when the conversation already makes them clear.

## Two examples

Both project test cases used Concise mode. The original Chinese inputs and outputs are shown verbatim.

| Task | Input | Output |
| --- | --- | --- |
| Fix a typo | 把这个界面的安扭改成蓝色，不要动其他样式。 | 把这个界面的按钮改成蓝色，其他样式保持不变。 |
| Trim repetition | 麻烦帮我看一下，能不能请你检查一下这个配置文件有没有问题，主要是检查一下配置。 | 请检查这个配置文件是否存在问题，重点检查配置内容。 |

The first example corrects the word for “button” and keeps the other styles unchanged. The model also asked “是要将界面中的所有按钮改成蓝色，还是只改某个按钮？” (All buttons or a particular one?). The second shortens a request to check a configuration file and returned no questions. Only the edited text is copied.

**Cost per request** averaged **US$0.000165** across these two calls using gpt-6-luna with medium reasoning on December 13, 2026, at standard rates. [Usage and calculation](docs/examples.md)

![Original text and editable output side by side](desktop/evaluation/desktop-experience/1060-workspace.png)

## Run on Windows x64

Download `Promptly-vX.Y.Z-windows-x64.zip` from [Releases](https://github.com/xiaodyline/Promptly/releases) once the first build passes acceptance. The Source code archives contain the source files. Check the ZIP against `SHA256SUMS.txt`, unzip and run `Promptly.exe`. The executable is unsigned and requires [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/). Quit from the tray before extracting an update.

### Build locally

Install Git, Node.js 24, Rust stable MSVC, Visual Studio C++ Build Tools and WebView2. Run these commands in PowerShell.

```powershell
git clone https://github.com/xiaodyline/Promptly.git
Set-Location Promptly/desktop
npm ci
npm run tauri build -- --no-bundle
.\src-tauri\target\release\promptly.exe
```

### First edit

1. In Settings (设置), select OpenAI or DeepSeek. Save your own API key (保存 Key), select a model and reasoning level, then save settings (保存设置).
2. Choose 简洁 to fix typos and remove repetition or 增强 to organize tasks and constraints. Press `Ctrl+Enter`, review the draft and paste it into your target app. Copy manually after edits or if the clipboard changed.
3. Optionally enable the [selection popup](desktop/evaluation/desktop-experience/1060-popup-enabled.png). Select text in a supported app and click a mode to send it. Recover background results from the tray. Automatic copying has its own switch.

## Privacy and billing

Your provider receives the submitted text and bills your account. Each edit, retry or connection test sends a separate request. The default shortcut `Ctrl+Alt+Shift+P` may send previous clipboard text if selection capture fails.

Keys are stored separately in Windows Credential Manager. Settings and optional history live in the Windows user's application data folder. History is off by default and uses an unencrypted local database.

[Development](desktop/README.md) · [Publishing](docs/release.md) · [MIT license](LICENSE)
