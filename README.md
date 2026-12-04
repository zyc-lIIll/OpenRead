# OpenRead

OpenRead 是面向多学科阅读任务的 Windows 桌面阅读器。用户在一个工作区管理原文，通过模型辅助阅读，并把阅读中形成的讲解、讨论和批注与原文关联起来。

阅读工作区有三个产品模块。**Source** 是只读原文。**Explanation** 是围绕材料展开的主对话，产品目标还包括可保存和切换版本的讲解文档。**Annotation** 从原文、讲解或已有讨论中的位置打开局部对话，目标是把讨论整理为可追溯的便签。当前已实现 PDF 阅读、Source 初始化、Explanation 主对话，以及使用独立 Annotation Agent 的运行期批注对话；便签整理和跨运行期持久化尚未实现。

## 文档导航

| 文档 | 说明 |
| --- | --- |
| [AGENTS.md](AGENTS.md) | 开工阅读、代码放置、协作施工和安全约定 |
| [ACR v1 文件公约](ACR/README.md) · [ACR 后端](desktop/backend/acr/README.md) | ZIP/JSON 档案格式和当前导入、导出实现 |
| [Agent 总览](desktop/backend/agent/README.md) · [统一模型请求与响应](desktop/backend/agent/model/README.md) | Agent 共用接口、显示公约和服务商协议边界 |
| [Source 初始化](desktop/backend/agent/initial/README.md) · [Explanation](desktop/backend/agent/explanation/README.md) · [Annotation Agent](desktop/backend/agent/annotation/README.md) | 对话与初始化工作流 |
| [Agent 工具](desktop/backend/agent/tool/README.md) · [Explanation 工具](desktop/backend/agent/tool/explanation/README.md) · [Source 上下文](desktop/backend/agent/tool/source/README.md) · [共用阅读 skills](desktop/backend/agent/skill/README.md) · [Explanation skills](desktop/backend/agent/skill/explanation/README.md) | 共用工具、Agent 专属工具和提示词内容 |
| [Source 导入与解析](desktop/backend/source/README.md) · [Markdown 锚点](desktop/backend/source/markdown/README.md) | 后端原文读取和稳定定位 |
| [应用框架](desktop/frontend/app_ui/README.md) · [共用 Chat UI](desktop/frontend/agent_ui/chat_ui/README.md) · [Annotation UI](desktop/frontend/agent_ui/annotation_ui/README.md) | 前端应用、聊天和批注浮窗 |
| [Source 阅读 UI](desktop/frontend/source_ui/README.md) · [格式阅读器](desktop/frontend/source/README.md) · [PDF](desktop/frontend/source/PDF/README.md) · [Markdown / TeX](desktop/frontend/source/markdown/README.md) | 原文与概览的呈现和交互 |
| [服务商配置](desktop/backend/providers/README.md) · [ChatGPT 授权](desktop/backend/ai-verification/README.md) | 两种模型来源的配置与授权 |

## ACR 文件

ACR（Annotation Co-Reading）是 OpenRead 的开放阅读档案格式。`.acr` 使用 ZIP 容器和根目录 `manifest.json` 控制的 JSON 结构，保存 PDF/Markdown 原始 Source、对话、Explanation 文档版本、Annotation 便签关系和阅读附件。Markdown 批注锚点以原始 UTF-8 字节范围定位；运行期引用编号不能充当持久 ID。

兼容阅读器应能在没有原文件目录、账号或缓存时重现档案中的阅读内容。ACR 不保存 OAuth token、API Key、隐藏推理或模型路由 ID。OpenRead 已实现受支持子集的 ACR v1 导入和导出；讲解文档版本、便签正文和附件尚未实现，导入遇到这些内容会拒绝档案。完整字段、关系和安全边界见 [ACR v1 文件公约](ACR/README.md)。

## 当前实现与项目目标

| 模块 | 当前状态 |
| --- | --- |
| 桌面工作区 | Tauri 欢迎页、设置和全屏 Source/Explanation 双栏阅读台已实现；左上角 OpenRead 标志打开设置，Source 初始化或对话生成期间也可切换，后台 Reader 保持挂载。左侧窄轨道显示当前可见 Source 锚点的批注编号与聚合数量。会话与 Source 工作区仅在当前运行期存在。 |
| Source | 已实现 PDF 导入、阅读、按页文字解析和页面图像；`.md` / `.markdown` 导入、GFM/TeX 阅读和 Markdown 文本选区 Annotation 也已实现。Markdown 原始 HTML 不执行；相对资源导入、概览初始化和 Agent 全文读取尚未实现。 |
| Source 初始化 | 已实现全文概览。后端将 PDF 全部可提取文字连同总页数一次性交给模型，并最多附加前 8 页图像；不按页面分段更新。概览含文章脉络和推荐讲解分段，保存在前后端内存中，不持久化。 |
| Explanation | 已实现五类 work_type、开放 skill 按需获取、固定启动工具顺序、计划核对、双阶段输出控制、按需搜索、可点击引用和运行期多 thread 标签。回答完成后直接结束；ChatKit 保留完整可见历史，并在后续请求中提供该历史。标签可删除，切换标签时其他会话继续生成。讲解文档版本及跨会话保存尚未实现。 |
| Annotation | PDF/Markdown Source 或 OpenRead 聊天消息中的文字选区可打开跨双栏的可拖动、可缩放原生浮窗；Markdown 锚点保存 UTF-8 字节 SourceRange。收起后锚点保留标记；PDF 标记靠 Source 左边界显示，Markdown 标记按锚点所在行显示，聊天标记位于对应消息行左侧。邻近 Source 标记合并成数量气泡并可从列表恢复会话；确认删除会移除标记和运行期 thread。每条用户消息由 Annotation Agent 从阶段一开始：共用工具与 Annotation 专属 `organize_output` 默认 auto；若阶段一无本机函数调用且无搜索进度，则追加一次 required organizer 请求。阶段一文字只作临时 Activity，阶段二以 Delta 输出正文。ChatGPT 路由可联网搜索，阶段一搜索引用目录进入后续模型上下文。便签、附件和跨运行期持久化尚未实现。 |
| 模型和账号 | 支持恢复 ChatGPT 登录和上次的账号模型列表，启动时刷新目录。API 服务商模型来自本机配置。Explanation 的 ChatGPT 连接失败时可持续重连，用户可终止回复。Windows 安装环境中的登录、授权和真实模型请求仍待验收。 |
| ACR 与其他格式 | 已实现受支持子集的 ZIP/JSON ACR v1 导入和整个运行期工作区导出，包含 PDF/Markdown Source、概览、对话、引用和 PDF/Markdown/对话批注锚点。Markdown 原件限制 16 MiB 且要求有效 UTF-8；批注范围按 UTF-8 字节验证。讲解文档版本、附件和便签正文不受支持，遇到会拒绝档案。移除 Source 后旧对话仍保留正文，导出时省略其失效引用。TXT、EPUB、DOC/DOCX、PPT/PPTX 为产品目标。 |
| Windows 安装包 | NSIS 使用圆角应用图标，并注册当前用户 `.acr` 文件关联和专用 ACR 图标；双击通过 `--open-acr` 在独立窗口打开。推送 `v*` 标签会运行 Windows x64 发布工作流并附加安装包与 SHA256。0.1.0 安装包未签名；安装器关联/卸载、真实登录、额度授权和模型请求仍需按用户环境分别验收。 |

本页将当前行为、产品目标和格式草案分开标注。目标或草案内容不代表已实现功能。

## 当前架构

前端负责页面呈现和阅读交互。本地 Rust 后端负责导入原件、校验输入、账号与服务商配置、Agent 工作流及模型协议。Source 按格式在三处配合：`backend/source/` 负责导入和解析，`frontend/source/` 负责呈现和选区，`backend/agent/tool/source/` 负责把解析结果组织成 Agent 可用的上下文。

```text
desktop/
  frontend/                         TypeScript、React、CSS、Vite
    app_ui/                          欢迎页、设置、阅读台和页面状态
    agent_ui/
      chat_ui/                       原生共用聊天、消息、输入和模型选择
      annotation_ui/                 PDF/聊天选区 Annotation 浮窗，消息渲染复用 chat_ui
    source_ui/                       通用 Source 概览视图
    source/
      PDF/                            PDF 阅读、文本选区和区域截图接口
      markdown/                       Markdown / TeX 呈现
  backend/                           Rust、Tauri
    agent/
      model/                          统一模型请求和 Responses / Chat Completions 适配
      tool/                           共用工具注册、调度和 Source 上下文读取
        annotation/                    Annotation 专属阶段控制
        explanation/                  Explanation 专属工具
        markdown.rs                   按白名单加载内置 Markdown 指引
      initial/                        Source 概览初始化流水线
      skill/                          多 Agent 共用的开放 skills
        explanation/                  Explanation 专属工作流指引
      explanation/                    Explanation 入口、基础提示词和独立 loop
      annotation/                     Annotation 首轮上下文、Markdown prompt 与独立双阶段 loop
      chatkit.rs                      本机 ChatKit 协议与运行期线程
      citation.rs                     流式引用标记解析和正文位置计算
    source/                           导入原件、格式解析和稳定锚点
    providers/                        本机 API 服务商配置
    ai-verification/                  ChatGPT 登录和额度授权
    acr/                              ACR ZIP/JSON 工作区导入与导出
ACR/                                  开放文件公约
tests/                                后端、前端和协议测试
```

PDF 页码从 1 开始且包含封面，页内矩形以页面左上角归一化。Markdown 源范围使用从 0 开始、左闭右开的 UTF-8 字节偏移；Annotation 保留该范围，标题层级作为解析出的章节锚点。缩放、滚动和屏幕像素不作为持久定位信息。前后端职责、凭据和输入边界详见 [AGENTS.md](AGENTS.md) 及对应模块 README。

### 技术栈

- 桌面壳与本机命令使用 Tauri 2。后端使用 Rust、Axum、Tokio、Serde 和 reqwest。
- 前端使用 TypeScript、React 和 Vite；聊天消息与输入由 OpenRead 本机组件呈现。PDF 阅读使用 PDF.js，Markdown 使用 react-markdown / GFM，数学公式使用 KaTeX。
- `agent/chatkit.rs` 保留本机 ChatKit 兼容 HTTP/SSE 传输与线程接口；它不加载远端前端组件。对话请求仍按所选模型路由访问对应服务商。
- API Key 服务商走通用 Chat Completions 适配器。ChatGPT 登录路由走 Responses 适配器。用户可在设置表单提交新 API Key，保存后的 Key 与 OAuth token 仅由后端读取并用于请求，界面不读取已保存的 Key。

## Agent 模型请求与响应公约

工作流构造统一 OpenRead 请求，适配器负责服务商协议和流式响应解析，Agent 自己决定工具循环和业务阶段。模型层当前只有 ChatGPT Responses 和通用 Chat Completions 两种适配器。

```mermaid
flowchart TD
    A[Source 初始化 / 对话 Agent] --> B[以不透明路由 ID 解析并固定 Route 快照]
    B --> C[构造统一 Request]
    C --> D[model/mod.rs 按快照选适配器并发送]
    D --> E[chatgpt.rs · Responses]
    D --> F[other.rs · Chat Completions]
    E --> G[对应模型服务]
    F --> G
    G --> H[适配器解码并归一化 StreamEvent / Turn / Error]
    H --> A
    A -->|本机函数调用| I[当前 Agent 校验本轮工具]
    I --> J[tool::dispatch]
    J --> K[function_call_output 加入 input]
    K --> C
    G -->|服务商内建工具结果、进度和引用| H
```

这套请求与响应边界由 Source 初始化、Explanation 和 Annotation 使用。完整请求字段、事件、取消与不透明续传上下文约定见[模型 README](desktop/backend/agent/model/README.md)。

## Agent 双阶段显示公约

对话 Agent 的新回复从阶段 1 开始。每个 Agent 自己管理循环、工具集合和阶段转换。下图中的转换工具名称是通用示意，具体名称和校验方式由 Agent 定义。

```mermaid
flowchart TD
    A[用户输入] -->|启动回复并标记进入阶段 1| B[有序 message / input]
    C[agent call result] --> B
    B --> D[model/ 统一请求与响应]
    D --> E[LLM 回答]
    E --> F[当前 Agent loop]
    F -->|阶段 1 · 取材和工具调用| G[执行本轮工具并产生临时 Activity]
    G -->|服务商内建工具| H[web search 等]
    G -->|本机工具| I[tool::dispatch]
    I --> J[工具结果追加到 input]
    J --> C
    H --> C
    G -->|有效阶段转换信号| M[标记下一轮进入阶段 2]
    M --> C
    G --> U[本机 OpenRead Chat UI 临时显示取材文字、搜索进度和真实工具状态]
    F -->|阶段 2 · 面向用户的正式输出| N[清除当前片段 Activity，以 Delta 流式追加正文]
    N -->|正常完成| Z[回复结束]
    N -->|续写当前片段| C
    N -->|完成片段并补充资料，下一轮进入阶段 1| C
```

阶段 1 的可见内容是模型公开输出的过程文字、搜索进度和实际工具状态，不包括隐藏推理或服务商不透明上下文。阶段 2 的 `Delta` 写入同一条助手消息。需要下一片段资料时先完成当前片段，再回阶段 1。取消或错误时清理临时显示，保留已输出正文和已完成引用。

Explanation 和 Annotation loop 都实现这套显示约定，前端由 OpenRead 原生 Chat UI 呈现本机 HTTP/SSE 事件。两个 Agent 各自管理工具和上下文；Source 初始化不是对话 Agent，继续使用独立进度与结果接口。阶段事件、调用入口和引用解析的职责见 [Agent README](desktop/backend/agent/README.md)。

## Source 初始化

`initial/` 把导入的 PDF 分成有页码边界的片段，并结合页面文字与 PNG 图像更新一份 Markdown 阅读概览。它帮助用户和 Explanation 找到结构、概念关系和后续精读重点，不代替原文，也不直接生成完整讲解。

ChatGPT 路由可按需联网搜索。API Key 路由没有通用搜索实现，会明确说明未执行搜索。最终概览包含整篇 Source 的建议阅读分段；Explanation 可按需选择一项或多项已初始化 Source 的概览。未初始化 Source 对模型隐藏。Source 概览只保存在阅读器和 `Workspace` 内存中，移除 Source 或退出程序时清除。Source 初始化的调用、取消、分段和失败回退见[初始化 README](desktop/backend/agent/initial/README.md)。

## Explanation

Explanation 是围绕当前 Source 的主对话 Agent。它可以回答独立知识问题、讲解材料、伴读讨论或回顾。需要证据时先读概览，再按需回读 PDF 页面；引用从流式正文标记转换为可点击的 PDF 页或网页注释。

新 thread 的首次消息依次 required 调用 `list_sources`、`get_overview`、`select_work_type`。已有 thread 的后续消息在概览后增加 required 的 `should_create_new_explanation` 建议轮；接受建议会结束当前 loop，并在新的 Explanation 标签中自动发送原问题和模型，拒绝后继续 work_type 选择。每个标签保留独立运行期 thread 和 OpenRead Chat UI，会话切换不会中断其他会话的生成。后续阶段一工具设为 auto；source 讲解和复盘会先建立本轮计划。阶段二完成正文后另有 required 的继续/结束控制轮；选择结束并完成必要的计划核对后直接结束回复，不生成隐藏对话总结。后续模型请求使用 ChatKit 保存的完整可见历史。线程与 work_type 只在进程内存中。实现流程、上下文组装和阶段控制见[Explanation README](desktop/backend/agent/explanation/README.md)。

## Annotation

Annotation 的目标入口包括选中文字或完整公式、PDF 页面及页面区域。它与锚点分开管理浮窗屏幕位置，允许关闭后恢复讨论、从回复继续追问，并把完整讨论整理为 `comment` 或 `question` 便签。用户无需事先选择便签类型。便签需要关联回完整讨论，ACR 也要保存锚点和关系。

当前前端支持从 PDF/Markdown Source、Explanation 消息和 Annotation 消息选择文字后打开 Annotation 浮窗。Markdown 批注保存 UTF-8 字节 SourceRange；浮窗收起后，活动 Markdown Source 上的所在行保留编号标记。PDF 标记贴近 Source 左侧边界，聊天标记落在对应消息行左侧；邻近 Source 标记按实际位置合并成数量气泡。聊天选择会附带锚点前后各最多 150 个字符；PDF Source 概览、Markdown 锚点附近原文或父 thread 的公开对话快照加入模型上下文，不显示在用户消息气泡中。Markdown 全文概览和 Agent 全文读取尚未实现。

Annotation 对每条用户消息执行自己的双阶段流程。阶段一以 `Auto` 提供全部共用工具和 Annotation 专属 `organize_output`；若本轮无本机函数调用且无 ChatGPT 搜索进度，Agent 保留原问题并追加一次只开放 organizer 的 `Required` 请求。搜索-only 轮次会继续阶段一 Auto 请求。阶段一的模型文字只作为临时 Activity。有效 organizer 调用进入阶段二，后者继续使用完整 thread input 与共用工具，以 `Delta` 输出正式正文。ChatGPT 路由在两个阶段都可使用 `web_search`；阶段一得到的网页引用作为隐藏引用目录供阶段二正文引用。每条后续用户消息重新从阶段一开始。会话仅存在当前运行期；便签整理、附件和持久化仍未实现。后端行为见[Annotation Agent README](desktop/backend/agent/annotation/README.md)，前端边界见 [Annotation UI README](desktop/frontend/agent_ui/annotation_ui/README.md)。

## Windows 构建与发布

开发环境需有 Node.js、Rust MSVC 工具链和 Tauri Windows 构建依赖。在 Windows PowerShell 中运行：

```powershell
cd desktop/frontend
npm ci
$env:CARGO_TARGET_DIR = Join-Path $env:TEMP "openread-target"
npm run tauri -- dev
```

构建本地 NSIS 验收包：

```powershell
$env:CARGO_TARGET_DIR = Join-Path $env:TEMP "openread-target"
npm run tauri -- build
```

### 从 WSL 工作区构建本地测试包

如果源码位于 WSL 文件系统，可在 Windows PowerShell 中整段运行以下命令。它会把当前源码（包括未提交改动）复制到 Windows 临时目录再构建，不使用仓库里的 `node_modules`、`frontend/dist` 或 `backend/target`。Cargo 构建缓存保留在 Windows 临时目录，后续构建可复用。若仓库位置或 WSL 发行版变化，请更新 `$src`。

```powershell
$src = "\\wsl.localhost\Ubuntu-22.04\home\zyc\projects\OpenRead"
$build = Join-Path $env:TEMP ("OpenRead-build-" + [guid]::NewGuid().ToString("N"))
$target = Join-Path $env:TEMP "openread-target"
$oldCargoTargetDir = $env:CARGO_TARGET_DIR

New-Item -ItemType Directory -Path $build | Out-Null
robocopy $src $build /E /COPY:DAT /R:1 /W:1 /XD "$src\.git" "$src\desktop\backend\target" "$src\desktop\frontend\node_modules" "$src\desktop\frontend\dist" /NFL /NDL /NJH /NJS /NP
if ($LASTEXITCODE -ge 8) { throw "复制源码失败，robocopy 错误码：$LASTEXITCODE" }

Push-Location (Join-Path $build "desktop\frontend")
try {
    npm.cmd ci --no-audit --no-fund
    if ($LASTEXITCODE -ne 0) { throw "安装前端依赖失败" }

    $env:CARGO_TARGET_DIR = $target
    npm.cmd run tauri -- build
    if ($LASTEXITCODE -ne 0) { throw "Tauri 构建失败" }
}
finally {
    if ($null -eq $oldCargoTargetDir) {
        Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
    } else {
        $env:CARGO_TARGET_DIR = $oldCargoTargetDir
    }
    Pop-Location
}

$installer = Get-ChildItem (Join-Path $target "release\bundle\nsis") -Filter "OpenRead_*_x64-setup.exe" |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 1 -ExpandProperty FullName

if (-not $installer) { throw "没有找到 NSIS 安装包" }
Write-Host "安装包：$installer"
Remove-Item -LiteralPath $build -Recurse -Force
```

安装包位于 `$env:CARGO_TARGET_DIR\release\bundle\nsis\`。构建目录和验收文件放在系统临时目录。推送与 Tauri/Cargo/npm 版本一致的 `v*` 标签，会由 [Windows 发布工作流](.github/workflows/release.yml)构建 NSIS x64 安装包并发布安装包及 SHA256；该工作流从 [CHANGELOG](CHANGELOG.md) 读取对应版本说明。安装包未做 Authenticode 签名，Windows 可能显示安全提示。真实登录、额度授权和模型请求需要分别从用户入口验收。

正式安装包通过 [GitHub Releases](https://github.com/zyc-lIIll/OpenRead/releases) 分发。聊天前端使用本机 WebView 组件，不需 ChatKit origin 登记；本机聊天传输及凭据边界见 [Chat UI README](desktop/frontend/agent_ui/chat_ui/README.md)。
