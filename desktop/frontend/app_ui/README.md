# 应用框架 UI

`app_ui/` 负责欢迎页、设置页和全屏双栏阅读台的页面结构、导航与页面级状态。Source 阅读呈现、聊天消息和 Annotation 浮窗交互由对应前端模块提供。

## 当前入口与接口

- 欢迎页提供 ChatGPT 登录和直接进入阅读台使用 API Key 两种入口。
- 阅读台管理 Source 标签、PDF 当前页与缩放状态、概览查看、右侧 Explanation thread 标签、共用 Chat UI 和引用跳转。左侧保留 44px 批注标记区域，不画分隔线；标记贴近 Source 左边界，左上角 OpenRead 标志打开设置。
- 设置分为通用、API Key、账号三栏。通用项包括默认模型、思考强度、黑/白/暖黄/跟随系统主题和批注标记透明度。服务商编辑表单可以提交用户输入的新 API Key；后端读取结果只返回 `hasKey`，不返回已保存的 Key。OAuth token 不交给前端。
- PDF 导入后，用户可选择初始化本次导入的 Source。初始化逐个执行，可查看进度、取消并切回概览。

当前已实现阅读台基础框架、Explanation 主对话入口和独立 Annotation Agent。PDF Source、Explanation 消息和 Annotation 消息内的文字选区可打开全局 Annotation 浮窗；Source 概览或父 thread 对话与选区附近文字会作为隐藏上下文传入首轮，用户消息中只显示自己输入的问题。

## 阅读台产品约定

- 左栏为 Source，右栏为 Explanation。标签切换保留每个 PDF 的页码和缩放状态。
- Explanation 标签各对应一个运行期 thread。隐藏标签的 OpenRead Chat UI 会话保持挂载并继续生成；“＋”创建空白对话。标签上的垃圾桶删除对话前会确认，删除后不能恢复；删除当前标签时切换到相邻标签，删除最后一个标签时保留新的空白对话。接受 Agent 的新建建议会新增标签，并自动把原问题和原模型发送到新 thread，不复制旧历史。
- Source 移除只从本次工作区移除后端导入副本，原文件保留；其关联批注会从界面移除并清理对应运行期 threads，若清理失败会显示可重试提示。移除非当前标签时保持当前选择；移除当前标签时优先选择右侧，再选择左侧仍存在的标签。
- 两栏可拖动或键盘调整，比例范围为 30%–70%。中央分隔线 1px 并留出可操作热区。Source 与 Explanation 标签栏高 36px，内容过多时横向滚动。
- 阅读台使用顶满窗口的布局，左侧 44px 批注标记区域按锚点可见状态显示编号气泡；标记靠近 Source 左边界，区域不画分隔线，相邻标记按实际位置合并为数量气泡，点开后可选讨论恢复。浮窗可以跨 Source 与 Explanation 移动、四边和角缩放；收起会保留会话并留下原文淡标记。
- `source/PDF/PdfViewer.tsx` 回传 PDF 选区并绘制淡锚点；Native Chat UI 在用户或助手消息内回传选中文字和消息偏移。Reader 统一拥有批注会话。浮窗壳位于 `agent_ui/annotation_ui/AnnotationWindow.tsx`，消息和输入由 `agent_ui/chat_ui/` 提供。标记和会话只保存在当前运行期。切换 Source 后，非当前 PDF Source 的标记隐藏；锚点离开 PDF 可视区域时轨道标记隐藏。确认删除批注会删除对应运行期 thread。
- 阅读台在 Source 初始化和 Explanation / Annotation 回复生成期间可切换到设置；Reader 保持挂载，后台任务继续运行。收起 Annotation 也保留已挂载的 OpenRead Chat UI 会话。
- 主题仅改变应用 UI，PDF 页面保持文件原本外观。欢迎页和设置页使用最底层淡水墨图片；阅读台不叠加装饰背景。

## 设置与模型来源

应用启动时读取本机 API 服务商模型和上次登录账号的 ChatGPT 模型目录。ChatGPT 目录在启动、账号授权变化或用户手动刷新时查询。设置与阅读台共用目录，页面切换直接读取当前结果；进入设置只重读本机账号状态，不重新请求模型目录。遇到临时错误时继续显示该账号上次成功获取的模型列表。

设置分别保存 API 和 ChatGPT 默认模型。聊天框可切换当前对话模型；Source 初始化使用所选来源的默认模型。ChatGPT 默认思考强度支持自动、低、中、高，聊天框可覆盖当前和后续对话请求。自动省略 Responses API 参数；API Key 路由不显示或发送该选项。

账号页显示当前 ChatGPT 账号和额度授权状态，并可切换 ChatGPT/API 模型来源。关闭 ChatGPT 来源选择不会退出账号。额度授权需针对当前账号明确请求。真实登录、额度授权和模型请求必须在目标 Windows 环境验收。账号说明保留“额度来自于……”的来源提示。

## 相关模块

- [`agent_ui/chat_ui/`](../agent_ui/chat_ui/README.md) 实现阅读台共用聊天。
- [`source_ui/`](../source_ui/README.md) 呈现 Source 概览和通用原文区域。
- [`source/PDF/`](../source/PDF/README.md) 实现 PDF 阅读、页码跳转和选区接口。
- [`agent_ui/annotation_ui/`](../agent_ui/annotation_ui/README.md) 说明批注浮窗边界；Explanation 主聊天直接使用 [`agent_ui/chat_ui/`](../agent_ui/chat_ui/README.md)。

视觉 Demo 在 [`reference/approved-demo/`](../../../reference/approved-demo/)，只作外观参考。产品行为以根 README 和本模块文档为准；模型路由和授权逻辑不绑定到视觉组件。
