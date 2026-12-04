# Source 初始化 Agent

`initial/` 将已导入 PDF 的全文可提取文字一次性交给模型，生成一份 Markdown 阅读概览和推荐讲解分段。概览帮助后续阅读和 Explanation 理解文章脉络、结构与原文位置；它不等同于 Explanation，也不替代原文。

## 调用接口与数据流

前端从 `app_ui/reader.tsx` 调用 `initialize_source`，传 Source ID、模型路由 ID、默认 ChatGPT 思考强度和进度通道。后端通过 `Workspace` 校验 Source，不接受任意文件路径。`cancel_source_initialization` 按 Source 取消正在进行的任务。

PDF 总页数、逐页文字和前 8 页可用图像由 `source/PDF/` 解析取得。全文文字和 PNG 图像作为一个完整用户输入通过 `agent/model/` 送给模型，不按页面分段更新；ChatGPT 搜索可能触发后续模型请求，通用 API 路由没有搜索能力。初始化处理图像回退、进度、取消和结构化结果，不进入对话 Agent 的双阶段 loop 或 `CompletionEvent`。

成功返回 Markdown 概览、搜索来源和阅读限制说明。初始化本身只将概览保存在前端阅读器与后端 `Workspace` 内存中，可由 Explanation 的 `get_overview` 工具按需读取；阅读台导出 ACR 时会把当前概览写入档案。移除 Source 或退出程序且未导出时，概览会清除。

## 全文输入与模型请求

初始化先逐页读取全文文字，再一次性构造包含 PDF 总页数和逐页内容的用户输入，不按页面或片段更新概览。页面图像只提供前 8 页；每张 PNG 最长边不超过 2,048 px、大小不超过 4 MiB。模型收到 `overview_partition_prompt.md`，直接生成不超过 6,000 字符的整体概览，并在末尾推荐按章节或页码划分的讲解范围。大文档可能超过所选模型的上下文上限，此时请求会失败，不会退回分段生成。

自动思考强度省略 Responses API 字段；低、中、高只用于 ChatGPT 路由。ChatGPT 可按需调用内建搜索，搜索来源单独返回。通用 API 路由没有搜索功能，会说明未检索外部资料。

## 图像、失败和取消

扫描页没有文字层时，前 8 页可通过页面图像提供给支持视觉输入的模型；其他页只提供文字层，本模块不做本地 OCR。图像无法生成或服务商拒绝图像输入时改用全文文字并记录说明。取消返回 `cancelled`，不保存未完成概览。

## 子模块与状态

`initial/` 包含初始化 Tauri 命令、任务协调、请求流程、取消和进度处理；`overview_partition_prompt.md` 保存整体概览的长指引，程序在请求 instructions 中明确拼接该指引。Source 对话工具与初始化流程分开：`agent/tool/source/` 的 PDF 读取接口供对话 Agent 使用。该流水线已实现，Markdown 概览由前端安全渲染；概览不跨会话保存，当前运行期概览随 ACR 导出。
