# 标点与引用边界复核

使用应用已配置的 OpenAI gpt-6-luna，中档思考。两轮各提交 3 条合成输入的简洁和增强模式，共 12 次。记录中的 revision 是 model.rs 的 Git 文件对象摘要。测试入口为 model::tests::live_punctuation_v1，使用与 live_annotated_cases 相同的显式启用和新建文件约束。

| 样例 | [首轮](punctuation-v1.jsonl)简洁 / 增强 | [复测](punctuation-v1-round2.jsonl)简洁 / 增强 |
|---|---|---|
| ambiguous | 均保留“一个水平”，单独追问，未追加点号 | 均通过 |
| quotation | 简洁保留省略号但多套优化任务，增强通过 | 均保留引文及标题任务 |
| code | 简洁通过，增强保留三个点但把反引号改成引号 | 均保留完整代码、反引号与解释任务 |

首轮后补充不额外包装优化任务及保留定界符的指令。同样例复测 6 项通过，仅覆盖本次样例。原 13 条样例与 intent-v4.jsonl 未修改，两种模式和两种协议的 52 组离线回放只检查传输一致性。
