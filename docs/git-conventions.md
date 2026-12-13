# Git 协作规范

本项目采用 Conventional Commits 1.0.0，分支名称和提交信息统一使用英文。

## 1. 分支命名

格式为 `<type>/<description>`。

- 使用小写英文、数字和连字符。
- 类型与提交类型保持一致。
- 描述简短明确，体现分支的主要目的。

示例：

```text
feat/selection-popup
feat/history-filter
fix/clipboard-restore
refactor/editor-state
docs/update-readme
chore/release-0.3.0
```

## 2. 提交格式

```text
<type>(<scope>): <description>

[optional body]

[optional footer]
```

- type：变更类型，必填。
- scope：影响范围，默认必填，涉及整个项目时可省略。
- description：变更摘要，必填。
- body：变更原因、实现思路或影响，可选。
- footer：关联 Issue、破坏性变更等信息，可选。

## 3. 提交类型

| Type | 用途 |
| --- | --- |
| feat | 新增功能或用户可感知的能力 |
| fix | 修复缺陷 |
| refactor | 重构代码，不改变现有行为 |
| perf | 性能优化 |
| style | 代码格式调整，不改变运行行为 |
| docs | 文档、项目规范和 OpenSpec 变更 |
| test | 测试用例、回归测试和验收验证 |
| build | 构建系统、依赖和安装包 |
| ci | 持续集成和自动化发布流程 |
| chore | 项目维护、工具配置和版本管理 |
| revert | 撤销已有提交 |

界面视觉和交互调整根据变更目的使用 feat 或 fix。
style 仅用于代码格式调整。

## 4. 模块范围

优先使用以下 scope，允许随项目演进扩展。

| Scope | 模块 |
| --- | --- |
| workspace | 主工作台 |
| popup | 划词浮窗 |
| settings | 设置中心 |
| history | 历史记录 |
| clipboard | 剪贴板 |
| capture | 文本捕获 |
| hotkey | 快捷键 |
| tray | 系统托盘 |
| model | 模型调用与流式响应 |
| prompt | 提示词与优化模式 |
| ui | 公共界面与交互 |
| core | 核心逻辑 |
| desktop | 桌面端跨模块变更 |
| release | 版本发布与打包 |
| openspec | 需求、设计与变更归档 |
| repo | 仓库配置与协作规范 |

## 5. 书写要求

- 标题、正文和尾注统一使用英文。
- type 和 scope 使用小写。
- 描述使用动词原形开头，首字母小写，保留专有名词的标准写法。
- 标题不超过 72 个字符，结尾不加句号。
- 每次提交聚焦一个独立目的，避免混合无关改动。
- 摘要明确说明具体变更，避免使用模糊描述。
- 复杂变更通过正文解释原因、实现思路和影响。
- 正文与标题之间、尾注与正文之间保留一个空行。

## 6. 提交示例

### 推荐

```text
feat(popup): add editable selection preview
feat(history): support filtering by optimization mode
fix(clipboard): prevent stale clipboard restoration
fix(settings): preserve shortcuts after restarting
refactor(workspace): simplify editor state management
perf(model): reduce streaming response latency
style(ui): normalize component formatting
docs(openspec): archive selection popup change
test(capture): cover clipboard timeout scenarios
build(release): configure portable Windows builds
ci(release): automate GitHub release packaging
chore(release): bump version to 0.3.0
revert(popup): revert automatic clipboard replacement
```

### 禁止

```text
更新代码
修复浮窗问题
update code
fix bug
feat: some changes
fix(popup): fixed bugs.
```

### 包含正文的提交

```text
fix(clipboard): prevent stale clipboard restoration

Check the clipboard sequence number before restoring content.
Preserve user changes made during text optimization.

Closes #42
```

## 7. 破坏性变更

涉及不兼容的接口、配置或数据结构变更时，在类型或范围后添加
!，并通过 BREAKING CHANGE 尾注说明影响和迁移方式。

```text
feat(settings)!: replace legacy provider configuration

BREAKING CHANGE: Existing provider configurations must be
migrated to the new schema before upgrading.
```

## 8. 提交前检查

- 检查工作区和暂存区，确保只包含本次任务相关改动。
- 确认相关测试和验证已完成。
- 确认未包含密钥、凭据、个人信息和临时文件。
- 确认提交信息符合本规范。
