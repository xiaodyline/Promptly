# Proposal

## Why

划词后直接展开原文会遮挡当前应用，常驻反馈和长说明也挤占配置空间。用户希望一次点击完成改写与复制，并能直接在编辑稿上继续润色。

## What Changes

- 普通消息改为自动消失的 Toast，帮助改为悬停或聚焦查看。仅保留删除 Key、删除单条历史、清空历史与非空工作台的操作确认。
- **BREAKING** 模型自由输入改为 OpenAI、DeepSeek 联动下拉，隔离凭据，用掩码标识已保存 Key，提供低、中、高三档思考，默认中。保留旧配置供迁移。
- **BREAKING** 划词仅显示微透操作栏，点击「简洁」或「润色」才展开。浮窗再次生成使用当前正文，成功默认安全自动复制，剪贴板变化时保留新内容。
- 支持实时预览浮窗不透明度，默认 95%。保持工作台原文、快捷键兜底和手动粘贴流程。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `local-workspace` 负责配置、凭据、反馈与帮助。
- `text-capture` 将划词预览改为无原文操作栏。
- `prompt-optimization` 支持双提供商和浮窗逐轮改写。
- `result-delivery` 负责浮窗交互、结果编辑与安全自动复制。

## Impact

涉及 React 双窗口、Tauri IPC、Windows 凭据与剪贴板、SQLite 设置、模型协议、布局及桌面回归。新增 DeepSeek 官方请求目的地，仅在选用后发送。
