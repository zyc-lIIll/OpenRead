# Source 格式阅读 UI

`desktop/frontend/source/` 按原文格式放置阅读器、渲染和阅读选区交互。该层负责当前页面的呈现与几何信息。导入、解析和持久定位归后端 `desktop/backend/source/`；模型上下文读取归后端 `desktop/backend/agent/tool/source/`。页面框架、标签和通用概览由 `app_ui/` 与 `source_ui/` 管理。

## 子模块和状态

- [`PDF/`](PDF/README.md) 实现已支持的 PDF 阅读、页码与缩放状态、文字选区及区域图像接口。整页/框选入口尚未实现。
- [`markdown/`](markdown/README.md) 使用 `MarkdownRenderer.tsx` 呈现 Markdown / TeX 概览、聊天内容和 Markdown Source 正文。Reader 按导入时的格式字段展示 PDF 或 Markdown；Source 选区回传 UTF-8 字节范围，Reader 负责创建 Annotation 和恢复活动 Source 上的折叠标记。

PDF 与 Markdown 已可通过文字选区打开 Annotation。Markdown 选择使用原文 UTF-8 字节范围，PDF 使用页码和归一化页内矩形；屏幕位置与稳定锚点分别处理。Markdown 图片相对资源、概览初始化和 Agent 全文读取尚未实现。
