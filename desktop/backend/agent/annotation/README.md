# Annotation Agent

`annotation/` 实现运行期的局部批注对话 Agent。它复用统一模型请求、共用工具注册、引用格式化器和 `CompletionEvent`，并由自己的 loop 管理两阶段回复。每条用户消息都从阶段一开始。

## 启动上下文与提示词

Reader 通过本机 ChatKit `threads.create` 请求启动 Annotation：

```json
{
  "agent": {
    "type": "annotation",
    "context": {
      "kind": "source",
      "source_id": "<workspace source UUID>",
      "page_number": 1,
      "excerpt": "选区及其前后各最多 150 个字符"
    }
  }
}
```

Markdown Source 使用独立的字节范围上下文：

```json
{
  "agent": {
    "type": "annotation",
    "context": {
      "kind": "markdown",
      "source_id": "<workspace source ID>",
      "source_range": { "start": 0, "end": 24 }
    }
  }
}
```

PDF Source 上下文按 ID 查询 Source 名称和可用概览，并经 PDF parser bridge 校验页码；Source 不要求已初始化。Markdown Source 上下文按 ID 重新读取不超过 16 MiB 的 UTF-8 原文，校验 Source 类型、范围非空且未越界、起止位置均为 UTF-8 字符边界，再从范围两侧各取最多 150 个字符作为隐藏上下文；不传全文或概览。聊天锚点使用 `kind: "thread"`，提交父 thread ID 和选区附近文字。后端从内存中读取父 thread 的公开用户/助手消息快照。未知父 thread、无效 Source ID、无效页码或字节范围会拒绝创建；thread 创建后 Agent 类型固定。

`system.md` 定义 Annotation 的角色、资料安全边界和引用规则。`mod.rs` 通过 `include_str!("system.md")` 加载该文件，并在其后拼接 Source 锚点及 PDF 概览、Markdown 锚点附近原文，或父 thread 的公开对话快照。首条模型 input 把这段摘录与用户问题放在一起；ChatKit 中保存和显示的用户消息保持原样。后续模型请求保留完整 thread input，用户后续消息不会丢失。

## 双阶段 loop

阶段一在 instructions 末尾追加：`请你不要直接输出讲解，如果需要调用工具获取额外的信息就直接调用工具，否则调用 organize_output 工具进入阶段二`。阶段一使用 `ToolChoice::Auto`，开放所有共用工具、Annotation 本地 `organize_output`，并在 ChatGPT 路由开放 `web_search`。阶段一模型文字只通过临时 `Activity` 播报，从不写入助手正文 `Delta`。ChatGPT 内建搜索通过 `SearchProgress` 报告，不在 `turn.tool_calls` 中；搜索-only 轮次会保留搜索上下文并继续阶段一 Auto 请求。

如果普通阶段一轮次没有本机函数调用且未观察到搜索进度，Agent 保留阶段一 instructions 和当前 thread input，再发起一次阶段一请求：只开放 `organize_output`，使用 `ToolChoice::Required`，并在本次请求的 input 末尾加入强制调用提示。该提示不会追加到持久模型历史。有效的 `organize_output` 调用结束取材并转入阶段二。

阶段二在 instructions 末尾追加：`请结合之前的调研结果给出面向用户的回答，不输出额外内容`。它保留当前 thread input 与用户问题，以 `ToolChoice::Auto` 开放全部共用工具，并在 ChatGPT 路由开放 `web_search`。正式正文通过 `Delta` 写入同一条助手消息；若阶段二调用工具，先结束当前正文片段，再继续阶段二。每条后续用户消息都会重新进入阶段一。

阶段一获得的 ChatGPT 网页搜索引用会整理为隐藏引用目录并追加到后续模型 input；阶段二正文使用 `[[cite:wN]]` 标记引用它们。阶段二本身的搜索引用按正文位置生成网页 Citation。`[[cite:rN]]` 由共用 Citation Formatter 校验并转换为可点击 PDF 引用。阶段二已流出正文后发生模型错误时，Agent 刷出未完成格式片段和引用、结束当前片段，并报告“响应中断，已保留生成内容”。

每条回复最多进行 24 次模型请求和 32 次本机工具调用。连续截断的输出最多续写 3 次；任一正常完成的模型响应会将续写计数归零。达到请求或工具调用上限会结束回复并提示用户缩小问题范围。

## 文件职责与边界

- `mod.rs` 定义系统提示词加载、Source/thread 上下文、隐藏首条模型 input 增强和流入口。
- `system.md` 保存 Annotation 的较长角色、安全和引用 prompt。
- `agent_loop.rs` 实现阶段路由、工具循环、临时 Activity、正式输出、引用和回复结束。
- `tool/annotation/` 定义 Annotation 专属 `organize_output` schema 与空参数校验。该函数名与 Explanation 相同，但阶段转换独立，不读写 Explanation 的 work_type、计划或 thread 概览。
- `chatkit.rs` 创建 thread 时验证启动上下文并保存固定的 `ThreadAgent`；Explanation 的工作流和状态不属于 Annotation。

当前支持 PDF 和 Markdown Source 锚点，以及 Explanation/Annotation 聊天消息锚点；Markdown Source 不参与概览初始化或 Agent 全文读取。页面截图、附件、便签整理和跨运行期持久化尚未实现。ACR v1 可保存 Markdown Source 原件和批注字节范围；thread、锚点、父 thread 快照和 Source 概览都只在当前进程工作区中存在。
