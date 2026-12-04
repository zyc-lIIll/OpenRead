# Markdown 结构锚点

`desktop/backend/source/markdown/` 从已取得的 Markdown 文本中解析结构和资源引用，并定义 Annotation 使用的 UTF-8 `SourceRange`。它属于后端原文解析层，不导入文件、不渲染页面、不计算屏幕坐标，也不存储内容。

## 接口与输出

`parse(markdown)` 返回标题与图片集合：

- `headings` 保存标题等级、纯文本、标题范围和包含子标题的章节范围。章节在下一个同级或更高级标题之前结束。
- `images` 保存目标地址、标题、替代文字、Markdown 引用范围和所属标题路径。

所有源范围从 0 开始，采用左闭右开的 UTF-8 字节偏移。前端用这些偏移回到源文本；图片可见矩形由前端根据当前 DOM 和布局计算。

Markdown 文件由父级 `Workspace` 导入并按 Source ID 读取；导入和每次读取都限制为 16 MiB 有效 UTF-8。Reader 的 Markdown 选择将渲染文字映射回原文 UTF-8 字节范围。创建 Annotation 时，ChatKit 后端重新读取对应 Source，并校验范围非空、未越界且两端位于 UTF-8 字符边界。该范围只用于 Markdown Source 锚点，不改变标题/章节解析输出。

Annotation 上下文由 SourceRange 重新生成：保留选区前后各最多 150 个字符；超长选区保留首尾各 2,000 个字符并标出省略部分。单个 ACR 中派生的 Markdown 批注上下文合计最多 32 MiB，避免重复锚点放大档案内容。

当前 Markdown Source 不参与 Source 概览初始化或 Agent 全文检索；相对图片资源、标题导航和跨运行期锚点持久化尚未实现。字段和 Source 三层职责见[后端 Source README](../README.md)及[前端 Markdown README](../../../frontend/source/markdown/README.md)。
