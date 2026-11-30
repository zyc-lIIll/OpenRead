# Explanation 专属工具

`tool/explanation/` 保存只供 Explanation 使用的模型函数 schema 和 handler。每条新线程消息依次 required 开放 `list_sources`、`get_overview`、`select_work_type`；已有线程的后续消息会在概览后 required 开放 `should_create_new_explanation`，用户拒绝新建后再选择 work_type。此后阶段一不再提供 work_type 选择。取材阶段提供 `organize_output`，正式输出完成后单独 required 开放 `continue_collection` 与 `finish_explanation`。`source_explanation` 和 `review` 还使用 `organize_plan`、`update_plan`；每种 work_type 结束前使用隐藏的 `overview_explanation` 更新线程摘要。完整工具轮次由 Explanation loop 决定。

`select_work_type` 校验五种 work_type，并通过工具 action 更新 thread 状态。`should_create_new_explanation` 只返回新建建议；loop 暂停等待现有 ChatKit 确认操作。用户接受后当前 loop 结束，ChatKit 在新线程中自动发送相同问题和模型；拒绝后继续选择 work_type。`open_explanation` 不是模型函数。控制、计划和概览 schema 由此处生成，参数校验、计划状态及阶段转换由 `explanation/agent_loop.rs` 执行。

Explanation work_type 指引见 [`agent/skill/explanation/`](../../skill/explanation/README.md)。Markdown 仅通过 `agent/tool/markdown.rs` 中的编译期白名单载入；工具 handler 不接受模型或调用方提供的文件路径。工具注册与 handler 约定见[共用工具 README](../README.md)，loop 规则见[Explanation README](../../explanation/README.md)。
