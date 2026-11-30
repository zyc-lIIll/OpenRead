### Explanation skills

Skills 分为两类：

- `skill/` 根目录保存开放 skill，例如语言表达习惯、用户体验偏好及不同文本类型的讲解方式。它们按需通过 `get_skill_menu` 查看目录，再通过 `get_skill` 获取具体内容；工具返回会作为消息加入上下文，不会改写 system instructions。
- `skill/explanation/` 保存 Explanation 专属的 work_type 指引。当前对话的 work_type 由 `select_work_type` 选择，选中后由后端加入 instructions，并保存在当前对话中。

Explanation 当前有以下五种 work_type：

- source_explanation：提问形如“请你 逐页详细/大致/... 讲解一下 <source1><source2><...> 的全部内容 / 某些部分”；

- knowledge_question：用户的描述重心在某个知识点而非一个 source。用户提示词中可以包含 source 文件，但是核心是讲解某知识点或提出某个问题；

- reading_discussion：用户的重点是提出自己的看法，给出自己的评论或者自己的一些细碎的模糊的 idea。用户提示词中可以包含 source 文件或提问，但是核心是用户自己的看法；

- review：用户提出请你帮忙梳理或总结之前的 annotation 或者 explanation；

- other：其余请求。

#### 文本类型 skill

OpenRead 面向多学科阅读。遇到特定学科或文本类型时，可以先用 `get_skill_menu` 查看开放 skill 目录，再用 `get_skill` 加载确实有帮助的内容。无需为了每次回复机械地加载 skill；遵循用户明确提出的表达和讲解偏好。
