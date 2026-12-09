# Proposal

## Why

用户向 AI Agent 提交的需求常有错字、冗余和表达含糊，手动整理会打断工作。Promptly 需要提供独立、快捷且尊重原意的提示词优化流程，避免把优化过程带入正式开发会话。

## What Changes

- 新建 Windows 桌面应用：用户选中文本并按全局快捷键，优先获取选区；失败时读取用户事先复制的剪贴板文本，标明来源和原文。
- 使用 OpenAI API Key 调用模型，提供“简洁”和“润色”模式；在结果浮窗中查看、编辑、切换模式、重新生成并复制。
- 生成成功后，若剪贴板自捕获基准以来未被其他操作更改，尝试自动复制结果；否则保留结果供手动复制。用户自行粘贴，Promptly 不修改目标输入框。
- 提供基础设置、快捷键与托盘入口、Key 安全管理、默认关闭且可删除的本地历史，以及独立窗口中的手动输入兜底。
- 先验证 Codex App 输入框的选区获取与剪贴板兜底，明确实测兼容范围；不能假设所有 Windows 应用均支持直接读取。
- 本版不支持 Codex CLI 或 ChatGPT 登录、自动替换和跨应用自动撤销、用量费用管理、选区旁自动按钮、原生右键菜单、云同步。

## Capabilities

### New Capabilities

- `text-capture`: 全局快捷键触发、选区读取、剪贴板兜底与来源识别。
- `prompt-optimization`: 两种模式、独立模型请求、结果编辑、重新生成和错误处理。
- `result-delivery`: 结果浮窗、自动和手动复制、剪贴板变化保护。
- `local-workspace`: API 配置与凭据、本地历史、手动工作区和托盘。

### Modified Capabilities

无；当前项目没有既有规格。

## Impact

项目当前没有应用代码，将新增 Windows 桌面前后端、调用 OpenAI Responses API 和本地数据存储；需要 Windows 快捷键、剪贴板、托盘和安全凭据能力。Tauri 2、React、TypeScript、Rust 与 SQLite 是首选候选，具体可行性和 Codex App 兼容性须在实施中验证。
