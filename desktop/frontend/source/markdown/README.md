# Markdown / TeX 阅读呈现

`source/markdown/` 负责 Markdown 内容的前端呈现和未来的 Source 选区交互，不负责文件导入或章节锚点解析。`MarkdownRenderer.tsx` 被 Source 概览和 OpenRead Chat UI 共用，使用 `react-markdown`、GFM、`remark-math` 与 KaTeX 插件；它也把后端给出的消息引用索引转换为可点击的行内引用入口，不负责聊天布局或会话。

## 渲染规则

- 按 Markdown 结构呈现标题、段落、表格、链接、图片和代码。原始 HTML 不执行。
- 外部链接仅开放 HTTP(S)，并由 Rust 后端打开。页面内锚点可保留。
- 行内公式使用 `$...$` 或 `\(...\)`，块级公式使用 `$$...$$` 或 `\[...\]`。单行块级公式需要独占一行并保留引用或列表前缀；多行公式交由 Markdown 解析器识别。
- 代码节点始终显示为代码，即使围栏语言写作 `math`。公式仅改变显示，源 Markdown/TeX 不修改。
- Chat UI 可传入消息内的引用索引和点击回调；Source 初始化概览仍通过独立的标题与引用展示方式呈现。

## 锚点和选区

后端 [`source/markdown/`](../../../backend/source/markdown/README.md) 提供标题层级、章节范围、图片源文本范围和标题路径。Markdown 导入接入后，前端可据此实现标题导航与回到源文本。

未来 Markdown Source 选区需要返回所选文字及 UTF-8 源范围、完整公式及其标题路径，或者当前渲染区域对应的截图和 Markdown 锚点。公式选择应覆盖完整 TeX 表达式。图片屏幕矩形按当前 DOM 计算，不能作为稳定 Source 锚点保存。聊天消息选区则由 `chat_ui/` 根据原生 DOM 选区保存消息内偏移；它不是 Markdown Source 的持久锚点。各格式通用的职责边界见[前端 Source 阅读 UI](../README.md)。

Markdown 文件导入、正文阅读器和 Source 公式选区尚未实现。
