# Explanation 主对话 Agent

`explanation/` 实现阅读台右侧主对话。它通过 ChatKit 接收新消息，负责本对话 work_type、工具循环、阶段切换、上下文和回复结束处理。Explanation 是共用双阶段显示公约的当前实现示例，公约本身见 [Agent 总览](../README.md)。

## Explanation 实际流程

图中阶段 1/2 分别对应取材和正式输出。Explanation 的 work_type 状态和阶段转换名称属于本 Agent。模型协议细节见[统一模型请求与响应](../model/README.md)。

```mermaid
flowchart TD
    A[ChatKit 用户消息] --> B[explanation::stream]
    B --> C[解析 Route，读取 thread work_type 并组装 instructions]
    C --> D[list_sources required]
    D --> E[get_overview required，接收 source_ids 列表]
    E -->|新线程首次消息| F[select_work_type required]
    E -->|已有线程后续消息| Q[should_create_new_explanation required]
    Q -->|false 或用户拒绝| F
    Q -->|true 且用户接受| X[结束当前 loop，在新线程自动重发当前问题]
    F -->|source_explanation / review| GP[organize_plan required]
    F -->|其他 work_type| G[阶段 1 auto 工具循环]
    GP --> G
    G -->|工具、搜索结果| G
    G -->|文本而非工具调用| H[仅 organize_output required]
    H --> I[切换阶段 2]
    G -->|organize_output| I
    I --> J[阶段 2 正式输出，普通工具 auto]
    J -->|工具结果| J
    J -->|正文完成| K[隐藏 required 控制轮]
    K -->|continue_collection| G
    K -->|finish_explanation| L{是否有计划}
    L -->|是| M[update_plan required，最多 3 次核对]
    M -->|继续| G
    M -->|结束| N[overview_explanation required，隐藏更新线程摘要]
    L -->|否| N
    N --> O[回复完成，保留可见历史并压缩后续模型上下文]
```

新线程首次消息使用三个隔离的 required 轮次；已有 thread 的后续消息会在 `get_overview` 后插入 required 新建建议轮次。用户拒绝后调用 `select_work_type`；用户接受则结束当前 loop，并把相同问题和模型自动发送到新 thread。普通阶段一请求使用 auto，且不再开放 `select_work_type`。所选类型仍保存在 ChatKit thread；source 讲解和复盘在普通取材前增加计划创建轮。阶段一仅文本输出时下一轮只允许 `organize_output`。阶段二正文完成后，由独立 required 控制轮选择继续或结束；source 讲解和复盘先核对计划，结束后以隐藏工具更新线程概览。

## 文件职责

| 文件或目录 | 职责 |
| --- | --- |
| `mod.rs` | 解析并固定路由；拼接 `system.md`、`skill_prompt.md` 和按 thread 状态选择的长 prompt；注册工具、启动循环并发送结束事件 |
| `agent_loop.rs` | Explanation 启动轮次、工具白名单、阶段控制、计划状态、隐藏摘要、截断续写、引用和片段边界 |
| `system.md` | 对话角色、安全边界、Source 使用、引用和回答要求 |
| `skill_prompt.md`、`select_work_type_prompt.md` | 开放 skill 使用规则；尚未选 work_type 时的低成本选择提示 |
| `tool/explanation/` | work_type、新建建议、阶段控制、计划和概览 schema；handler 返回 thread 状态更新 |
| `tool/markdown.rs` | 只按编译期白名单读取内置 Markdown 指引，不接受任意路径 |
| `skill/explanation/` | 五类 Explanation work_type 的长 Markdown 指引 |
| `skill/` | 多 Agent 共用的开放 skill；由 `get_skill_menu` / `get_skill` 按需加入 input |

所有指引通过 `include_str!` 编译进程序，当前没有用户编辑或覆盖设置。`system_prompt` 明确拼接哪些 Markdown；开放 skill 工具结果只进入 messages，不改写 instructions。

## Work Type 与 Skill

`select_work_type` 在新 thread 的第 3 个模型轮次选择或确认 work_type；已有 thread 的消息在新建建议轮结束后调用它（通常是第 4 轮）。它支持 Source 讲解、知识问题、伴读讨论、复盘或其他。选择保存在当前 ChatKit thread 内；不同 thread 的类型互不影响。work_type 与线程概览都只保存在进程内，应用退出后清除。

基础 instructions 固定包含 `system.md`、`skill_prompt.md`、工具可用性规则和 `select_work_type_prompt.md`；已选择时还拼入对应的 `skill/explanation/*.md`。work_type 选择后重建条件 prompt，不累加旧类型内容。阶段一或阶段二的固定提示按当前模型请求阶段附加。

`get_skill_menu` 返回 `skill/README.md` 中的开放 skill 目录；`get_skill` 返回某个白名单 skill 的完整内容。两种工具结果通过 `function_call_output` 加入 `input`，不会进入 instructions。开放 skill 工具在阶段一和阶段二都可用。

## 每次模型请求的上下文

| 部分 | Explanation 内容 |
| --- | --- |
| `tools` | required 启动、计划、阶段控制和摘要轮仅开放目标工具；普通阶段一/二分别开放自己的工具集并使用 auto。dispatch 使用同轮白名单。 |
| `instructions` | `system.md` + `skill_prompt.md` + 工具规则 + work_type 选择提示与当前 skill + 当前阶段提示；计划创建/核对和隐藏摘要轮另附各自短提示。 |
| `input` | 新消息开始时使用线程摘要及其后的未概括历史；前三个启动轮各自追加对应工具提示。后续 thread 的新建建议被拒绝后，work_type 轮不再追加该提示。临时启动提示不写入持久 input，Responses 续传仍按持久消息边界插入原始输出。loop 再按序追加用户/助手文本、工具调用和结果、计划表及网页来源目录。 |
| `Context` | 模型层的不透明协议续传数据，和上述三部分分开传递，不序列化进 messages。 |

## 阶段行为与验证

- **阶段 1 · 取材**：新线程首次消息依次只开放 required `list_sources`、`get_overview`（`source_ids` 数组）和 `select_work_type`。已有线程后续消息在前两轮后只开放 required `should_create_new_explanation`；false 时再只开放 required `select_work_type`，true 时显示新建确认并暂停 loop。接受后新线程自动发送原问题和原模型，拒绝后继续当前 thread。未初始化 Source 不会列出，也不能通过 `get_overview` 或 `read_source` 读取。后续普通阶段一轮开放 Source、skill、`organize_output` 和统一的 `web_search`，使用 auto。若只返回文本，下一轮仅开放 required `organize_output`。source 讲解和复盘在选择 work_type 后额外 required 调用 `organize_plan`。
- **计划核对**：计划存于当前用户消息的 loop 本地状态，按阶段一/二循环记录目标；进入阶段一时作为一次消息加入 `input`。阶段二结束选择后，source 讲解和复盘以唯一的 required `update_plan` 轮更新进度。完成状态与继续/结束选择不一致时最多调用三次；仍冲突则采用最初选择。
- **阶段 2 · 正式输出**：普通输出轮开放 `get_skill_menu` 和 `get_skill`，使用 auto，正文通过 `Delta` 写入同一条助手消息。正文完成后进入仅开放 `continue_collection` 和 `finish_explanation` 的 required 控制轮。继续会结束当前片段并回阶段一；结束会触发隐藏摘要更新。`continue_output` 已移除。
- **隐藏摘要、截断与结束**：最终接受结束选择后 required 调用 `overview_explanation`，替换当前 ChatKit thread 唯一的 Markdown 概览，不发送正文或 Activity。后续模型输入用概览替代其覆盖的旧消息，ChatKit 仍保留完整可见记录。服务商输出上限截断会在当前阶段自动续写，最多连续 8 次；单次回复最多 64 次模型请求、64 次工具调用。
- **失败与取消**：只在收到完整且有效的函数调用后应用控制。取消或错误清理临时播报并保留已完成正文与引用。工具参数、工具结果和模型层不透明 `Context` 不进入 UI。

一次用户消息的 loop 中跨阶段保留完整 `input` 和模型返回的 opaque Context，以 `KeepAll` 使用当前消息历史。线程概览只替代已覆盖的较早 ChatKit 消息；概览生成失败或回复未完整保存时保留旧概览和未概括消息，避免丢失上下文。

## Source 工具与引用

共享注册表提供 `list_sources`、`get_overview` 和 `read_source`。`list_sources` 只列出已初始化 Source；`get_overview` 一次接收一个或多个 Source ID；`read_source` 也拒绝读取未初始化 Source。当前 Source 读取仅支持 PDF。概览是阅读导航，不代替原文证据。需要引用时由 `read_source` 返回实际页码和本回复有效的 `rN` 编号。网页搜索返回的 URL 被校验后编为 `wN`，并作为不可信来源资料加回后续 `input`。

`agent/citation.rs` 缓冲跨 chunk 的 `[[cite:rN]]` / `[[cite:wN]]` 标记、校验目标并计算正文位置，ChatKit 再转换成可点击 PDF 页码或 URL 注释。临时编号不会持久化到 ACR。

## 新开 Explanation 建议

已有 thread 的后续用户消息在 `get_overview` 后单独 required 调用 `should_create_new_explanation`。返回 true 后，ChatKit 立即显示现有新建确认操作并等待选择；确认接受后当前 loop 结束，原问题和原模型自动发送至新 thread。拒绝或等待超过 10 分钟会继续 work_type 选择；建议绑定到当前用户消息，过期后不可接受。

## 当前限制

当前只对 PDF 提供原文工具和页码引用。ChatGPT 路由可提供内建搜索，通用 API 路由明确没有搜索实现。线程、消息和运行期引用只保存在当前进程；跨会话持久化、讲解文档版本和 ACR 读写尚未实现。Annotation 使用独立 Agent，详见 [Annotation README](../annotation/README.md)。
