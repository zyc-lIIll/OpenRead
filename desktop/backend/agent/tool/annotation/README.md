# Annotation 阶段控制工具

`tool/annotation/` 提供 Annotation loop 使用的本地阶段控制 schema 和参数校验。它不属于 `shared_registry()`，也不执行资料读取。

`organize_output` 只在 Annotation 阶段一开放；有效的空对象参数由 `annotation/agent_loop.rs` 解释为进入阶段二。阶段一普通请求将它与全部共用工具一同设为 `Auto`；无工具调用时，loop 单独发起只开放它的 `Required` 请求。阶段二不开放该控制工具。

此名称与 `tool/explanation/` 的 `organize_output` 相同，但 schema 由本目录独立定义，状态转换由 Annotation loop 独立处理，不读取或修改 Explanation 的 work_type、计划或 thread 概览。
