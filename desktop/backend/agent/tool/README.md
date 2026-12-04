# Agent 工具注册与调度

`agent/tool/` 根目录提供多个 Agent 共用的函数注册项及 Source 工具。它负责模型 schema 与本机 handler 的绑定，不决定 Agent 阶段或本轮开放哪些工具。Agent 专属工具放在对应子目录，例如 `explanation/` 和 `annotation/`。

## 工具接口

每个 `ToolDefinition` 包含函数 JSON Schema 和处理函数。Agent loop 从注册表选择本轮工具子集，用同一子集生成请求 `tools` 并限制 `tool::dispatch`。这样模型只能请求本轮已注册的函数。dispatch 检查工具名称与 JSON 格式；具体 handler 反序列化并校验参数、Source ID 和页码。

处理结果以 `ToolExecution` 返回模型可见的工具内容、原文引用和可执行动作。Agent 把工具内容作为 `function_call_output` 加入后续 `input`；只有明确的 Agent action 会更新后端状态或触发用户操作。

## 当前共用工具

- `list_sources` 列出已初始化且 Agent 当前可读取的 PDF Source 和页数。
- `get_overview` 按 `source_ids` 数组读取一个或多个已初始化 Source 的运行期 Markdown 概览；空数组返回空结果，未初始化或无效 ID 会被拒绝。
- `read_source` 通过 PDF.js 桥按页读取已初始化 Source 的原文并返回本轮引用目标。单次最多 5 页。
- `get_skill_menu` 返回开放 skill 目录；`get_skill` 按 ID 返回一个 `skill/` 根目录 skill，内容作为工具结果进入 `input`。

Source ID 由 `Workspace` 校验；普通导入使用 UUID，ACR 导入保留档案 ID。工具不接受任意路径，单次输出不超过 48,000 字节。

Explanation 自己控制 `select_work_type`、`should_create_new_explanation`、`organize_output`、`continue_collection`、`finish_explanation`、`organize_plan` 和 `update_plan`。`should_create_new_explanation` 在已有 thread 的启动轮请求是否新建；`select_work_type` 选择 work_type；其余工具负责阶段切换与计划进度。结束控制和计划核对完成后直接结束回复，不生成隐藏线程总结。`open_explanation` 是用户确认后执行的 ChatKit action，不作为模型函数暴露。Annotation 不注册这些 Explanation 专属控制工具。

Annotation 有自己的 `tool/annotation/organize_output` 阶段控制 schema。名称与 Explanation 的 `organize_output` 相同，但状态和转换完全独立：Annotation 用它从取材阶段进入正式回答阶段，不读取或更新 Explanation work_type、计划或 thread 概览。它由 Annotation loop 手动处理，不加入 shared registry，也不通过 `tool::dispatch` 执行。

## 子目录

- `overview.rs` 当前提供 Source 概览结果封装，由 `get_overview` 使用。
- `source/` 提供按格式读取 Agent 上下文。当前只有 PDF reader；对话 `read_source` 每次最多读取 5 页。Source 初始化全文读取独立于此共享工具。详细接口见 [Source 上下文 README](source/README.md)。
- `annotation/` 定义 Annotation 专属 `organize_output` schema 和空参数校验；阶段行为由 `annotation/agent_loop.rs` 管理。详见 [Annotation 阶段控制 README](annotation/README.md)。
- `explanation/` 保存 Explanation 专属的 work_type、新建建议和阶段控制工具。详细接口见 [Explanation 工具 README](explanation/README.md)。Annotation 的资料工具来自根目录 shared registry，阶段控制单独位于 `annotation/`。
- `markdown.rs` 按固定 key 的编译期白名单读取 `agent/skill/` 下的 Markdown；`get_skill` 只接受开放 skill ID，不读取任意文件路径。

Explanation 按工作阶段选择共用注册表中的工具子集，并以相同子集限制 dispatch。Annotation 在阶段一和阶段二均以 `Auto` 开放全部共用工具，阶段一额外开放 Annotation 本地 `organize_output`；若阶段一没有本机函数调用且没有 ChatGPT 搜索进度，则单独发出只开放该控制工具的 `Required` 请求。`web_search` 通过 ChatGPT 内建搜索和 `SearchProgress` 工作，不是本机函数调用。Markdown 导入、OCR、区域锚点和持久化尚未实现。
