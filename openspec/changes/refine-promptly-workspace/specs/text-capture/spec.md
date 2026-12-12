# Spec Delta

## ADDED Requirements

### Requirement: 全局快捷键防误触
系统 MUST 仅注册包含 Ctrl、Alt 或系统键中至少一项的有效组合键，并保留工作台的 Ctrl+Enter 以及常用的 Ctrl+C、Ctrl+V、Ctrl+X、Ctrl+Z、Ctrl+Y、Ctrl+A 编辑键。配置无效或未成功注册时，界面应标明不可用。

#### Scenario: 保存普通按键或编辑键
- **WHEN** 用户尝试保存单键、仅含 Shift 的组合或上述保留组合
- **THEN** 系统拒绝注册，给出可用示例，保留原注册与设置

#### Scenario: 启动时存在不可用配置
- **WHEN** 旧版本保存了不符合要求或已被占用的快捷键
- **THEN** 保留原设置供用户修正，不启用该键或静默替换为其他键，工作台仍可手动使用

#### Scenario: 恢复使用
- **WHEN** 用户成功注册符合要求的组合
- **THEN** 工作台展示新组合并移除不可用标识，旧组合不再触发采集
