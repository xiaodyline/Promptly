# Proposal

## Why

Promptly 已能构建 Windows 程序，但用户还缺少从 GitHub 下载、解压、运行和核对版本的完整路径。首发 v0.5.0 需要把桌面体验优化后的真实效果、单次费用和可复核的发布包一起交给用户。

## What Changes

- 在 xiaodyline/Promptly 提供 MIT 许可、中文产品首页和独立英文版。说明口语、错漏字和反复纠正给 Agent 上下文带来的干扰，直接展示操作、效果与费用。
- 通过 GitHub Actions 手动发版，自动同步版本、执行检查、生成 Windows x64 ZIP 和 SHA-256，按版本追加 CHANGELOG.md 并生成 Release 说明。
- 以可追溯的少量典型案例展示原文、原始输出和待确认项。用同批请求的真实计费用量核算平均费用。
- 完成桌面优化、公开内容检查和免安装验收后首发。保留现有用户数据位置与开发者本地构建入口。

## Capabilities

### New Capabilities

- `desktop-release`：管理桌面版本从候选构建到下载使用的完整行为，包括发版一致性、用户可见的发布信息和失败恢复。

### Modified Capabilities

## Impact

涉及 GitHub Actions、发布脚本、desktop 版本文件、测试用量采集、根目录文档和许可。与 refine-promptly-desktop-experience 共用最终候选版本，桌面交互、提示词策略、凭据存储和应用内自动更新均不在本变更范围。
