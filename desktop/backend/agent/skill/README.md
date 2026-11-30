# 开放 Skills 目录

`agent/skill/` 根目录保存可供 Agent 按需获取的开放 skill，包含语言习惯、用户体验和文本类型指引。它们不决定 Agent 的工作范式，也不控制 loop。Agent 专属 skill 放在对应子目录；Explanation 的五种 work_type 指引见 [`explanation/`](explanation/README.md)。

`get_skill_menu` 将本页目录作为工具结果返回；模型再用 `get_skill` 按 ID 获取具体内容。当前开放 skill 为：

| ID | 内容 |
| --- | --- |
| `math` | 数学与理科：符号、定义、前提、推导和边界条件 |
| `formal_paper` | 理论与形式化论文：研究问题、定义、假设、定理和证明范围 |
| `empirical` | 实验与工程论文：设计、基线、指标、消融、误差和限制 |
| `humanities` | 人文社科：概念语境、立场、论证、历史背景和争议 |

工具只加载编译期白名单中的 Markdown，不枚举任意文件路径。新增开放 skill 时需同步更新白名单与本目录；当前没有用户编辑或覆盖设置。
