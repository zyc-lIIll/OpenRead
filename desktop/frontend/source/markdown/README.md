# Markdown / TeX 阅读呈现

`source/markdown/` 负责 Markdown / TeX 呈现和 Source 文字选区。`MarkdownRenderer.tsx` 被 Markdown Source、Source 概览和 OpenRead Chat UI 共用，使用 `react-markdown`、GFM、`remark-math` 与 KaTeX 插件；可选的 Source 选区回调只由 Reader 开启。它也把后端给出的消息引用索引转换为可点击的行内引用入口，不负责聊天布局或会话。

## 渲染规则

- 按 Markdown 结构呈现标题、段落、表格、链接、图片和代码。原始 HTML 不执行。
- 外部链接仅开放 HTTP(S)，并由 Rust 后端打开。页面内锚点可保留。
- 行内公式使用 `$...$` 或 `\(...\)`，块级公式使用 `$$...$$` 或 `\[...\]`。单行块级公式需要独占一行并保留引用或列表前缀；多行公式交由 Markdown 解析器识别。
- 代码节点始终显示为代码，即使围栏语言写作 `math`。公式仅改变显示，源 Markdown/TeX 不修改。
- Chat UI 可传入消息内的引用索引和点击回调；Source 初始化概览仍通过独立的标题与引用展示方式呈现。
- Source 使用与聊天相同的 GFM / TeX 渲染，跳过原始 HTML；外部链接只允许 HTTP(S)，由本机后端打开。相对图片资源没有导入或路径解析支持。

## 锚点和选区

Reader 通过 `read_markdown_source(sourceId)` 取得当前 Workspace 中不超过 16 MiB 的 UTF-8 文本。Source 选择只提交 Source ID 和从 0 开始、左闭右开的 UTF-8 字节 `SourceRange`；渲染器把选区映射回原文，并在数学分隔符预处理后仍使用原文位置。后端重新读取 Source 并校验范围边界。

Source 选区会把所选文字、附近原文和字节范围传给 Annotation；折叠标记在 Source 活动时按对应行显示。图片屏幕矩形按当前 DOM 计算，不能作为稳定 Source 锚点保存。聊天消息选区仍由 `chat_ui/` 根据原生 DOM 选区保存消息内偏移；它不是 Markdown Source 锚点。标题/章节结构解析见[后端 Markdown 锚点 README](../../../backend/source/markdown/README.md)。

Markdown Source 不支持 Source 概览初始化、Agent 全文读取、相对图片资源或跨运行期 Annotation 持久化。ACR v1 可以导入/导出 Markdown 原件和 Markdown 批注锚点；锚点保留此处定义的 UTF-8 字节 SourceRange。KaTeX 公式经 DOM 呈现后，公式内文字选区以整个原始公式作为锚点范围。
