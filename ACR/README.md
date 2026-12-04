# ACR v1 文件公约

ACR（Annotation Co-Reading）是移交原始材料和阅读成果的开放档案格式。`.acr` 使用标准 ZIP 容器，根目录的 `manifest.json` 是文件索引；兼容阅读器不依赖导出机器上的原文件路径、账号或运行缓存。

ACR v1 支持 PDF 与 UTF-8 Markdown Source。Markdown 批注锚点使用原始文件中的 UTF-8 字节范围。OpenRead 当前实现受支持子集的 v1 导入与导出：PDF/Markdown Source、Source 概览、Explanation/Annotation 可见对话、引用和 PDF/Markdown/对话批注锚点。整理后的便签正文、Explanation 文档版本和附件尚未实现；导入器遇到这些数据会拒绝整个档案，不会静默丢弃。

只支持 PDF 的旧版阅读器可继续读取纯 PDF 档案，但可能拒绝包含 Markdown Source 或 Markdown 批注锚点的 v1 档案。

## 容器与路径

```text
reading.acr
├── manifest.json
├── sources/{sourceId}/original.pdf                # PDF Source
├── sources/{sourceId}/original.md                 # Markdown Source
├── sources/{sourceId}/overview.json             # 可选
├── conversations/{conversationId}.json
├── explanations/{explanationId}.json             # 有讲解文档时
├── explanations/{explanationId}/versions/{versionId}.md
├── annotations.json
└── attachments/{attachmentId}.{extension}
```

- 使用未加密 ZIP。允许 ZIP64；PDF/Markdown 原件使用 Store，JSON 使用 Deflate，UTF-8 编码。
- 容器路径相对于档案根目录，使用 `/`，不以 `/` 开头，不含 `\` 或 `..`。不得有重复 ZIP 条目。Manifest 中的对象路径必须对应真实条目；ID 生成的路径段只允许 `[A-Za-z0-9_-]`，长度为 1–128 字符。
- 对象 ID 区分大小写。Source、对话、讲解、便签和附件 ID 在各自集合中唯一；消息 ID 在所属对话内唯一。ID 在格式迁移、导入和再次导出时保持不变。
- `manifest.json` 和 `annotations.json` 必须存在。每个已存在的 Source、对话、讲解和附件文件必须在 manifest 中声明。未使用的可选集合为空数组；不存在的 Source 概览不声明 `overviewFile`。

## Manifest

v1 的 `manifest.json` 结构如下。`title` 可为空，导出器将无标题写为 `null`；其他可选路径字段不存在时省略。

```json
{
  "format": "openread-acr",
  "version": 1,
  "createdAt": "2026-12-03T00:00:00Z",
  "sources": [{
    "id": "source-uuid",
    "name": "paper.pdf",
    "mimeType": "application/pdf",
    "file": "sources/source-uuid/original.pdf",
    "overviewFile": "sources/source-uuid/overview.json"
  }],
  "conversations": [{
    "id": "thread_id",
    "kind": "explanation",
    "title": "对话标题",
    "file": "conversations/thread_id.json"
  }],
  "explanations": [],
  "annotationsFile": "annotations.json",
  "attachments": []
}
```

`format` 固定为 `openread-acr`。`version` 是不兼容格式版本；v1 阅读器忽略未知字段，遇到不支持的版本则拒绝读取。`createdAt` 是 UTC RFC 3339 时间。Source 的 `mimeType` 为 `application/pdf` 或 `text/markdown`，对应文件路径必须分别为 `sources/{sourceId}/original.pdf` 或 `sources/{sourceId}/original.md`。对话 `kind` 为 `explanation` 或 `annotation`。`explanations` 项含 `id` 与 `file`；`attachments` 项含 `id`、`mimeType`、`file` 与小写 64 位十六进制 SHA-256。

## Source 文件

- `sources/{sourceId}/original.pdf` 和 `sources/{sourceId}/original.md` 按原始字节保存。Markdown 文件须为有效 UTF-8。Source 的 `id` 是稳定标识，`name` 是显示用原文件名；文件名不参与容器路径。
- 可选的 `overview.json` 含 `markdown` 字符串、`citations` 数组和 `notes` 字符串数组。每条 citation 含 `title` 和绝对 HTTP(S) `url`。导出时无效的概览 citation URL 会省略；读取端仍须验证并限制外链协议。

## Conversation 文件

`conversations/{conversationId}.json` 结构为：

```json
{
  "id": "thread_id",
  "kind": "explanation",
  "title": "对话标题",
  "createdAt": "2026-12-03T00:00:00Z",
  "messages": [{
    "id": "message_id",
    "role": "assistant",
    "createdAt": null,
    "parts": [{
      "text": "见第 2 页",
      "citations": [{
      "offset": 2,
        "target": { "type": "source", "sourceId": "source-uuid", "pageNumber": 2 }
      }]
    }]
  }]
}
```

`title` 和 `createdAt` 在 v1 JSON 中总是存在，值为字符串或 `null`。消息按发生顺序排列；`role` 是 `user` 或 `assistant`。每条消息含稳定 `id`、`role`、可空的 `createdAt` 和 `parts`。每个 part 含原始 Markdown `text` 与 `citations`；读取端应禁用原始 HTML，并只通过安全的 HTTP(S) 处理外链。

引用使用 `{ "offset": n, "target": ... }`。`offset` 是从 0 开始的 Unicode 标量位置，按当前 part 的 `text` 计数，允许等于文本长度。Source 目标为 `{ "type": "source", "sourceId": "…", "pageNumber": 1 }`；`pageNumber` 从 1 开始，包含封面，且不得超过原 PDF 页数。网页目标为 `{ "type": "url", "url": "https://…", "title": "…" }`，`title` 可省略。URL 必须是有主机名且不含用户名或密码的 HTTP(S) 绝对地址。

运行期 `[[cite:rN]]` / `[[cite:wN]]` 编号不能作为持久 ID。若用户先移除了被消息引用的 Source，导出仍保留消息正文，但省略指向该 Source 的引用目标；其他有效引用保留。不可安全打开的消息 URL 引用也会省略。

## Explanation 文件

有已保存讲解文档时，`manifest.explanations` 声明对应的 `explanations/{explanationId}.json`：

```json
{
  "id": "explanation_id",
  "conversationId": "thread_id",
  "currentVersionId": "version_2",
  "versions": [
    { "id": "version_1", "createdAt": "2026-12-03T00:00:00Z", "file": "explanations/explanation_id/versions/version_1.md" },
    { "id": "version_2", "createdAt": "2026-12-04T00:00:00Z", "file": "explanations/explanation_id/versions/version_2.md" }
  ]
}
```

`conversationId` 必须指向所属 Explanation 对话；`currentVersionId` 必须指向 `versions` 中的一项。版本按创建顺序排列。版本文件是 UTF-8 Markdown。当前 OpenRead 尚无讲解文档版本功能，因此不会生成这些文件或清单项。

## Annotation 文件

`annotations.json` 顶层含 `annotations` 数组。每个批注对象使用以下字段：

```json
{
  "annotations": [
    {
      "id": "annotation_uuid",
      "title": "可选标题",
      "discussionId": "thread_annotation",
      "parentAnnotationId": null,
      "note": {
        "type": "question",
        "text": "便签正文",
        "attachmentIds": ["attachment_id"]
      },
      "anchor": {
        "type": "pdf",
        "sourceId": "source-uuid",
        "pageNumber": 2,
        "rect": { "x": 0.1, "y": 0.2, "width": 0.3, "height": 0.1 },
        "quote": "原文摘录",
        "excerpt": "前后上下文原文摘录后文"
      }
    }
  ]
}
```

`title`、`discussionId`、`parentAnnotationId` 和 `note` 都可省略；当前导出器不输出 `note`。若有便签，`note.type` 为 `comment` 或 `question`，`text` 是便签正文，`attachmentIds` 是可选附件 ID 数组。`discussionId` 指向该批注自己的 Annotation 对话。`parentAnnotationId` 只用于嵌套批注；若锚点指向 Annotation 对话，它必须指向拥有该对话的父批注。父子链不得成环。

PDF 锚点的 `rect` 使用浮点数：`x`、`y` 是归一化页坐标，`width`、`height` 是归一化宽高；未旋转可见页左上角为原点，各值必须落在页边界内且宽高大于 0。页码从 1 开始并包含封面。

Markdown 锚点形状为：

```json
{
  "type": "markdown",
  "sourceId": "source-markdown",
  "sourceRange": { "start": 12, "end": 28 },
  "quote": "选中的文字",
  "excerpt": "锚点附近的 Markdown 原文"
}
```

`sourceRange.start/end` 是原始 UTF-8 Markdown 中从 0 开始、左闭右开的字节偏移；两端必须落在有效 UTF-8 字符边界内，且 `end` 不得超过 Source 字节长度。`sourceId` 必须指向 `text/markdown` Source。`quote` 是渲染后选中的文字，可能不与原始 Markdown 子串完全一致。

对话消息锚点形状为：

```json
{
  "type": "conversation",
  "conversationId": "thread_id",
  "messageId": "message_id",
  "role": "assistant",
  "start": 0,
  "end": 5,
  "quote": "选中的文字",
  "excerpt": "带前后文的选区"
}
```

`start/end` 是左闭右开的 UTF-16 code unit 偏移。OpenRead v1 按 Markdown 渲染后消息容器中 DOM 文本节点的顺序计算，并使用 `Range.toString()` 得到选区；该值可能包含渲染后的引用标签或仍在 DOM 中的辅助文本，不能假设它等于 Markdown 源字符串的位置。`quote` 与 `excerpt` 是跨渲染器定位的主要依据，偏移只在 DOM 文本规则兼容时作为定位提示。`role` 与目标消息角色必须一致，`conversationId` 和 `messageId` 必须存在。

## Attachment 文件

附件字节放在 `attachments/{attachmentId}.{extension}`，由 `manifest.attachments` 中的 `file` 精确指向。扩展名只允许 1–16 个小写 ASCII 字母或数字；`sha256` 对文件原始字节计算。便签通过 `note.attachmentIds` 关联附件；每个 ID 必须在 manifest 中存在。读取端应以 `mimeType` 为准，不从扩展名推断或执行内容。当前 OpenRead 尚未实现附件生成。

## 校验、安全与当前实现

- 导出前检查 Source、对话、消息、页码、矩形、URL、附件引用及批注关系；ZIP 路径由稳定 ID 和固定片段生成。当前导出对页码仅能检查为正整数，尚不读取 PDF 页数验证上界。
- 导入端只接受 `openread-acr` v1，检查 ZIP 路径、重复项、符号链接、manifest 与实际文件集合、对象 ID、关系和内容。导入与导出均限制 10,000 个 ZIP 条目、单个 PDF 16 GiB、单个 Markdown 16 MiB、单个 JSON 32 MiB、JSON 合计 128 MiB、全部展开内容 32 GiB；导入另限制 ZIP 中央目录 16 MiB，并要求无前置数据和档案注释的标准 ZIP。导入和导出都会检查 PDF 头标识；页面实际解析由 PDF.js 在阅读时完成，页码在解析前无法核对是否超过 PDF 实际页数。
- PDF 超过 4 GiB 时以 ZIP64 写入。导出先在目标目录生成临时文件，关闭并同步 ZIP 后替换目标。用户在保存对话框明确选中 `.acr` 目标时允许替换；若程序需要改写扩展名，则不覆盖已存在目标。
- ACR 不保存 OAuth token、API Key、模型路由 ID、提示词、隐藏推理、Agent 内部摘要、临时 Activity、屏幕坐标或本机绝对路径。
- 当前导出包含所有运行期 PDF/Markdown（包括未初始化 Source）、已初始化概览、公开用户/助手对话、可安全使用的引用和批注锚点。不可用 Source 的引用目标及无法安全打开的消息/概览 URL 会省略；尚未实现的数据集合为空。
- 阅读台“文件 → 打开 ACR…”会在独立 OpenRead 进程/窗口中打开档案，恢复受支持内容并允许继续阅读、对话和再次导出。导入的工作区与普通运行期工作区隔离；关闭进程后不自动保存本地会话。
- 导入目前拒绝包含非空 `explanations` 或 `attachments` 集合，以及带非空 `note` 的 Annotation；这些类型虽有 v1 格式定义，但尚无 OpenRead 对应功能。

后端导入/导出见 [`desktop/backend/acr/`](../desktop/backend/acr/README.md)，原件来源见 [`desktop/backend/source/`](../desktop/backend/source/README.md)，阅读台入口见 [`desktop/frontend/app_ui/`](../desktop/frontend/app_ui/README.md)。声明跨阅读器兼容前，以同一公开档案验证导出、干净环境打开和独立实现解析。
