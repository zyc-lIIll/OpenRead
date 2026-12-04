# Source 导入与解析

`desktop/backend/source/` 管理本次运行期间导入的原件、格式解析接口和可回到原文的稳定锚点。它不负责 UI 呈现，也不负责把内容整理成模型上下文。

## Source 的三段职责

| 区域 | 职责 |
| --- | --- |
| `desktop/backend/source/` | 导入原件、校验读取请求、提供格式解析和稳定锚点 |
| `desktop/frontend/source/` | 呈现原文，执行选区和屏幕区域交互 |
| `desktop/backend/agent/tool/source/` | 以格式专属范围读取和切分 Agent 上下文 |

后端通过 `Workspace` 为普通导入分配运行期 Source UUID 并维护只读原件副本；打开 ACR 时保留档案中的稳定 Source ID，并使用独立生成的本机文件名保存副本，以支持 Windows 上大小写不同的合法 ID。前端只使用 Source ID 调用后端接口，不直接传任意路径。`read_markdown_source` 只按 Source ID 读取 Markdown，最大 16 MiB 并要求有效 UTF-8。Source 移除只清理工作区副本，用户原文件保留。

`Workspace::archive_sources` 仅供 `backend/acr/` 导出器取得已导入 PDF/Markdown 原件的内部路径和格式；路径不通过 Tauri 命令暴露给前端。ACR 导出按 Source 格式写入相应 MIME 类型和固定容器路径；完整格式见 [ACR v1 公约](../../../ACR/README.md)。

## 格式模块

- `PDF/` 暴露分页读取和异步解析桥接。PDF.js 在前端提供文字、版面信息和 PNG 页面图像；Rust 校验回传数据并管理原件。扫描页没有文字层时仍可将页面图像交给视觉模型，当前不做本地 OCR。
- `markdown/` 使用 `pulldown-cmark` 从 Markdown 文本解析标题层级、标题和章节范围、图片引用及所属标题路径。范围是从 0 开始、左闭右开的 UTF-8 字节偏移。该模块不负责导入或渲染页面。

`import_sources` 通过现有系统文件选择器导入 PDF、`.md` 和 `.markdown`。Markdown 原件复制到运行期 Workspace；超过 16 MiB 或不是有效 UTF-8 的文件会被拒绝。`read_markdown_source(source_id)` 仅返回受限的 UTF-8 文本，Source ID 必须已在当前 Workspace 中登记。当前没有 Markdown 概览初始化或 Agent 全文读取，也不导入相对图片资源；TXT、EPUB、DOC/DOCX、PPT/PPTX 尚未实现。

解析字段和范围约定见 [Markdown 锚点 README](markdown/README.md)。Agent 按页读取 PDF 的细节见 [Agent Source 上下文 README](../agent/tool/source/README.md)。
