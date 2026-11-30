# Explanation Work Type Skills

`agent/skill/explanation/` 保存 Explanation 专属的五种工作范式指引：Source 讲解、知识问题、伴读讨论、复盘和其他。`select_work_type` 校验 work_type 并更新当前 ChatKit thread 的状态；当前类型对应的 Markdown 会加入后续模型请求的 instructions。切换类型时重建条件 instructions，不会把旧指引累加进去。

五个 work_type 沿用现有 ID：`source_explanation`、`knowledge_question`、`reading_discussion`、`review`、`other`。共用开放 skill 位于 [`../README.md`](../README.md)，通过 `get_skill_menu` / `get_skill` 按需以工具结果加入 messages；它们不会被自动拼进 instructions。

Explanation 基础角色与安全边界见 [`../../explanation/system.md`](../../explanation/system.md)，skill 分类和使用方式见 [`../../explanation/skill_prompt.md`](../../explanation/skill_prompt.md)。长 Markdown 通过编译期白名单打包，当前没有用户编辑和覆盖 UI。
