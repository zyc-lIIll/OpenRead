# PDF 阅读器

`source/PDF/` 显示当前 PDF，并提供页面状态、选区几何、解析桥和区域截图接口。`PdfViewer.tsx` 负责阅读交互，`PdfViewer.css` 定义样式，`document.ts` 对接 PDF.js 和解析命令，`geometry.ts` 处理归一化页内矩形。页码与缩放状态交回 `app_ui`，按 Source 标签保存。

PDF 导入、阅读、逐页文字解析与初始化图像已接入。PDF.js worker、字体、字符映射和解码资源随前端打包。PDF 文字选区会提供屏幕选区和稳定页内矩形给 Reader，用于打开当前 Annotation 浮窗。

## 阅读和解析接口

- `pdfReadDocument(sourceId)` 返回页数。
- `pdfReadPage(sourceId, pageNumber)` 返回该页文字、可见边界、旋转和 PDF 用户单位。读取不要求页面正在屏幕上。
- `selectedPdfText(sourceId)` 返回当前页文字选区、页码和归一化矩形。
- `PdfViewer` 在鼠标或键盘完成选区时将上述锚点、临时 DOM `Range` 和屏幕矩形通过 `onTextSelection` 交给 `app_ui`。屏幕矩形与 Range 只用于当次交互和重排标记，不写入稳定锚点。
- `capturePdfRegion(sourceId, pageNumber, rect)` 返回指定区域的 PNG，可用于扫描页、公式和图片。
- PDF 解析经 Rust bridge 校验 Source ID 和图像数据。Source 初始化页图最长边为 2,048 px，单张不超过 4 MiB。

页码从 1 开始且包括封面。矩形以未旋转可见页面左上角为原点，宽高归一化至 `0–1`。保存位置时将 Source ID、页码与矩形一起使用，不以缩放、滚动或屏幕像素作为稳定锚点。

## 引用跳转与 Annotation 目标

Explanation PDF 引用由 `app_ui` 激活 Source。阅读器等文档加载后验证页码并跳转。当前页状态按文件标签保留。

PDF 文字选区入口目前可打开跨 Source/Explanation 双栏的 Annotation 浮窗。折叠批注的稳定页内矩形交给 `PdfViewer` 绘制淡锚点标记；Reader 将锚点可见矩形映射到左侧 44px 标记区域，并将气泡贴近 Source 左边界显示，不绘制区域分隔线。标记仅在对应 Source 为当前标签且锚点仍与 PDF 可视区域相交时显示；若气泡占位将重叠，相邻标记按实际位置合并为数量气泡。首轮模型输入还包含选区前后最多各 150 个字符，用户气泡只显示所输入的问题。临时 Range 断开或 PDF 重绘时，会用 PDF 页内归一化矩形和当前 `PageViewport` 重新投影，支持页面旋转和缩放；页面几何尚未就绪时标记等页面渲染完成后显示。

产品目标还包括整页提问、拖动矩形框选和向 Annotation 传递截图及锚点。整页/框选入口、截图预览和本地 OCR 尚未实现。扫描 PDF 有文本层时可提取文字，无文本层时可把图像交给视觉模型。需要密码的文件会在当前标签报告。
