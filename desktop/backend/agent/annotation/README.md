# Annotation Agent

`annotation/` 实现局部批注讨论的独立对话 Agent。它复用统一模型请求、共用工具注册、Citation Formatter 和 `CompletionEvent`，自行管理首轮上下文、工具循环及回答结束。

## 调用和上下文

Reader 通过本机 ChatKit `threads.create` 请求启动 Annotation：

```json
{
  "agent": {
    "type": "annotation",
    "context": {
      "kind": "source",
      "source_id": "<workspace source UUID>",
      "page_number": 1,
      "excerpt": "选区及其前后文"
    }
  }
}
```

Source 上下文按 Source UUID 查名称与概览，并经 PDF parser bridge 校验页码；Source 不要求已完成概览初始化。聊天锚点使用 `kind: "thread"`，提交父 thread ID 和选区附近文字。后端从内存中读取父 thread 的公开用户/助手消息快照；未知父 thread、无效 Source ID、页码为零或超出文档范围会拒绝创建。thread 创建后 Agent 类型固定，后续用户消息不能切换。

短 persona prompt 定义了局部解释、公式推导、观点交流和启发式讨论职责。`annotation/mod.rs` 在它后面明确拼接 Source 锚点与可用概览，或父 thread 的公开对话快照。首轮模型 `input` 的第一条 user message 被扩展为选区附近文字与用户问题；ChatKit 中保存和显示的用户消息保持原样。后续请求从同一 thread 构造正常历史，并追加用户的新问题，不会再次创建批注浮窗时的预填文本。

## Agent loop

`annotation/agent_loop.rs` 每轮以 `ToolChoice::Auto` 注册共用工具注册表中的全部工具。它开放 `list_sources`、`get_overview`、`read_source`、`get_skill_menu` 和 `get_skill`；支持内建搜索的 ChatGPT 路由额外开放 `web_search`。通用 API 路由没有搜索工具。工具 schema 和 dispatch 使用同一注册表；Source UUID、页码、初始化状态和输出大小继续由后端校验。

模型响应通过统一 `model::Request`、`Turn` 和 `Context` 处理。正文通过 `Delta` 逐块写入助手消息；后续需要工具时先结束当前正文片段，再以临时 `Activity` 显示工具调用和搜索进度。`[[cite:rN]]` 由共用 Citation Formatter 校验并转成可点击 PDF 引用，ChatGPT 每轮搜索引用按正文偏移保留并转成链接引用。取消或模型错误会清理临时 Activity，并保留已流出的正文和已识别引用。

每条回复最多 24 次模型请求、32 次本机工具调用；单次输出最多续写 3 次。达到上限会结束当前回复并提示用户缩小问题范围。

## 文件职责和限制

- `mod.rs` 定义 Annotation 的短 prompt、Source/thread context、隐藏首条模型输入增强和流入口。
- `agent_loop.rs` 实现 `auto` 工具循环、工具 Activity、续写、引用和回复结束。
- `chatkit.rs` 在创建 thread 时验证 launch context 并保存固定的 `ThreadAgent`；Explanation 的工作流和状态不属于 Annotation。

当前支持 PDF Source 锚点以及 Explanation/Annotation 聊天消息锚点，不支持页面截图、附件、便签整理或跨运行期持久化。thread、锚点、父 thread 快照和 Source 概览都只在当前进程工作区中存在。
