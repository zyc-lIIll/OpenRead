# ACR 后端导出

`desktop/backend/acr/` 负责将当前阅读工作区写为 `.acr` ZIP 档案，并在启动新窗口时解析受支持的 ACR v1 档案。稳定格式、JSON 字段、路径和兼容规则见顶层 [ACR v1 文件公约](../../../ACR/README.md)。

## 接口与调用方

- `export_acr` 是 Tauri 命令，由阅读台“文件 → 导出 ACR”调用。它打开保存对话框，读取当前 `Workspace` 中所有 PDF/Markdown 原件，并接收前端收集的 Source 概览、公开对话和 Annotation 锚点快照。
- `open_acr` 是 Tauri 命令，由阅读台“文件 → 打开 ACR…”调用。它选择 `.acr` 文件并启动一个带独立运行期工作区的新 OpenRead 进程。
- 新进程启动时 `load_archive` 校验 ZIP 与 v1 数据，把 PDF/Markdown 和概览导入 `Workspace`，将对话恢复到 ChatKit 线程，再通过 `get_startup_acr` 把 Source、概览、对话和批注锚点交给阅读台。
- 文件名和容器路径由后端按稳定 ID 生成；前端不能传本机路径。后端校验 Source、对话、消息、页码、矩形、引用 URL 和关系后才写文件。
- PDF 与 Markdown 原件按字节写入 ZIP；PDF 不二次压缩。JSON 使用 UTF-8；完成 ZIP 后同步临时文件并替换目标。用户在对话框选择 `.acr` 路径时按系统确认结果替换；若需要改写扩展名则不覆盖已有目标。写入或校验失败时保留旧档案。
- 等待已挂载 Explanation 和 Annotation 生成结束后，阅读台读取 ChatKit thread；`threads.get_by_id` 等待该 thread 当前请求结束，从而包含用户终止时保存的部分回复。等待期间可取消导出，工作区变更和新消息输入会禁用，已有 Explanation 操作确认仍可处理。

## 当前边界

ACR v1 支持 PDF 和 UTF-8 Markdown Source、Source 概览、Explanation/Annotation 对话与引用、PDF/Markdown/对话批注锚点。Markdown 原件使用 `text/markdown` 与 `sources/{id}/original.md`，锚点保存 UTF-8 字节范围。解释文档版本、附件和非空 Annotation `note` 尚不支持，导入时会拒绝整份档案。导入与导出均限制 10,000 个 ZIP 条目、每个 PDF 16 GiB、每个 Markdown 16 MiB、每个 JSON 32 MiB、JSON 总量 128 MiB、展开总量 32 GiB；导入另限制 ZIP 中央目录 16 MiB，并要求普通 ZIP 结构（无前置数据或档案注释）。导入和导出会检查 PDF 头标识，Markdown 要求有效 UTF-8 且批注范围必须位于字符边界内。导入的 Source ID 保持稳定。

Windows NSIS 安装器在当前用户的 `.acr` 文件关联中注册 `OpenRead.ACR`，用 `icons/acr-file.ico` 显示图标，并通过 `--open-acr "%1"` 启动独立阅读窗口。卸载时仅在关联仍指向 OpenRead 时恢复安装前的默认处理程序；若用户之后改选了其他程序则保留该选择。

Source 原件来自后端运行期工作区；概览完整字段、ChatKit `threads.get_by_id` 返回的用户/助手消息与引用、以及前端 Annotation 锚点由阅读台组装。指向已移除 Source 的消息引用目标与无效概览 URL 不写入档案，但保留消息正文和概览正文。运行期临时 Activity、屏幕位置、模型路由和账号凭据不会写入档案。

导入和导出均只能校验页码为正整数，不能在读取 PDF 页数前验证页码上界。阅读器兼容性仍需公开样例和独立实现验收。
