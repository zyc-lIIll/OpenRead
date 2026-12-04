# 更新日志

## [0.1.0] - 2026-12-05

OpenRead 首个公开发行版本，提供 Windows x64 桌面安装包。

### 功能

- 导入并阅读 PDF 和 UTF-8 Markdown；Markdown Source 支持文字批注。
- 使用 Explanation 对话和 Annotation 浮窗辅助阅读，支持运行期 Source 与消息锚点。
- 以 ACR v1 导入、导出受支持的 PDF/Markdown 原件、概览、对话及批注锚点。
- 安装器使用圆角应用图标，注册当前 Windows 用户的 `.acr` 文件关联和专用档案图标。

### 当前限制

- 安装包未做 Authenticode 签名，Windows 可能显示下载或运行提示。
- Markdown Source 暂不支持概览初始化、Agent 全文检索和相对图片资源。
- ACR 暂不支持便签正文、讲解文档版本和附件；不受支持的数据会使档案导入失败。
- 会话仅在当前运行期存在；账号授权和真实模型请求仍需按用户环境分别验收。
