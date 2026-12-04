# Agent Source 上下文读取

`agent/tool/source/` 从已导入的 Source 读取模型需要的原文上下文，并在结果中提供可验证的稳定锚点。底层导入和解析归 `desktop/backend/source/`；这里校验页码范围、管理模型输入片段并生成当前回复可用的引用编号。

## PDF 子模块

当前只有 `pdf.rs`。它通过 PDF parser bridge 获取页数和页面文字，支持对话工具 `read_source` 按页读取。Source 初始化由 `agent/initial/` 独立读取全文，不复用本模块的工具调用或分段逻辑；页面图像也由初始化流程直接从 `source/PDF/` 获取。

PDF 页码从 1 开始且包含封面。`read_source` 单次最多读取 5 页。初始化图像上限和页图尺寸见 [初始化 README](../../initial/README.md)。输出中的临时引用编号仅在当前对话回复中有效，后续不可持久化为 ACR ID。

未来增加格式模块时只在 `source/` 中组织该格式的 Agent 上下文。Source 列表与概览等通用工具保留在父级 [`tool/`](../README.md)。当前没有其他格式 reader。
