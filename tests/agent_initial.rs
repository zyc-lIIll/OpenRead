use super::overview_input;

#[test]
fn overview_input_includes_total_pages_and_all_supplied_page_text() {
    let input = overview_input(
        "示例文档",
        213,
        &[(1, "目录".into()), (2, "摘要".into()), (213, "结论".into())],
    );
    assert!(input.contains("PDF 总页数：213"));
    assert!(input.contains("全文逐页可提取文字"));
    assert!(input.contains("【第 2 页】\n摘要"));
    assert!(input.contains("【第 213 页】\n结论"));
}
