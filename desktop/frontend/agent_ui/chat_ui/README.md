# 共用 Chat UI

`agent_ui/chat_ui/` 提供 Explanation 与 Annotation 共用的 OpenRead 聊天界面。页面由本机 React/WebView DOM 渲染，消息文字可选中；目录不加载 ChatKit 前端组件、远端脚本或 iframe。

## 组件与调用

- `ChatSession.tsx` 管理一条运行期会话、历史消息、SSE 状态、取消、模型调用和 thread 生命周期。它通过本机 Bearer 连接调用后端现有的 ChatKit 兼容 HTTP/SSE 接口；React 组件不依赖 ChatKit SDK。生成状态回调供 Reader 在 ACR 导出前等待所有会话完成。
- `chatTransport.ts` 负责本机请求头、用户输入格式、SSE 分帧和 thread 列表解析；`chatTypes.ts` 定义组件间共用的消息、引用、选区及回调数据。
- `ChatMessageList.tsx`、`ChatMessageView.tsx`、`ChatWelcome.tsx` 分别负责消息列表、单条消息与空状态。用户消息显示气泡，助手正文使用 Markdown/GFM/KaTeX 正常排版；引用锚点在正文对应位置显示并交由 Reader 跳转。
- `ChatComposer.tsx` 提供主题化输入框、模型选择、ChatGPT 思考强度、发送和停止；输入框随文字自动增高，最高 180px 后滚动，发送时立即清空。`AgentActivity.tsx` 用浅灰状态行呈现公开 Activity、工具调用及思考/重连状态。
- `chat.css` 只负责聊天和消息组件的排版与主题色，不承载会话状态或后端业务。
- `app_ui/Reader` 为每个 Explanation 标签挂载一个 `ChatSession`。`annotation_ui/AnnotationWindow.tsx` 只负责批注浮窗，并组合相同聊天组件。隐藏标签和收起的浮窗保持挂载，使后台生成继续。

## 交互与边界

- 聊天输入、用户气泡和助手正文按应用白、黑、暖黄和系统主题呈现。空会话显示 OpenRead 标志和“今天能为你做些什么？”。
- 可在用户或助手消息内选中文字并打开“向 OpenRead 提问”。Reader 以 thread key、消息 ID、角色和消息文本偏移保存运行期锚点；关闭后标记显示在对应消息行左侧，邻近标记按屏幕位置合并为数量气泡和讨论列表。
- 消息正文中的 Source 引用可跳回 PDF 页；网页引用和 Markdown 外链只允许通过本机 `open_external_url` 打开 HTTP(S)。原始 HTML 不执行。
- 前端调用沿用本机 `agent/chatkit.rs` 的线程、SSE、取消、确认和删除协议。Explanation 与 Annotation 在新建 thread 时选择各自 Agent；Annotation 的首条模型输入附带选区附近文字，用户消息气泡保留用户原问题。Thread、消息、批注和锚点仍只在当前运行期保留；用户可从阅读台导出为 ACR 档案。
- 不支持附件、语音输入或跨运行期聊天持久化。发送体验与聊天模型请求的详细上下文策略见后端 [Annotation README](../../../backend/agent/annotation/README.md)。

后端共用显示事件见 [Agent README](../../../backend/agent/README.md)，本机传输和凭据边界见后端 `agent/chatkit.rs`。
