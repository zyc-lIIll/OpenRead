use serde_json::{json, Value};

use crate::{
    agent::tool::SourceCitation,
    source::{pdf as parser, Workspace},
};

pub async fn page_count(
    bridge: &parser::ParserBridge,
    workspace: &Workspace,
    source_id: &str,
) -> Option<u32> {
    parser::read_document(bridge, workspace, source_id)
        .await
        .ok()
        .map(|document| document.page_count)
}

pub async fn read_source(
    bridge: &parser::ParserBridge,
    workspace: &Workspace,
    source_id: &str,
    start: u32,
    end: u32,
    citation_index: &mut usize,
) -> Result<(Value, Vec<SourceCitation>), String> {
    let source_name = workspace.source_name(source_id)?;
    let source_id = source_id.to_owned();
    let mut pages = Vec::new();
    let mut citations = Vec::new();
    for page in start..=end {
        let info = parser::read_page(bridge, workspace, &source_id, page).await?;
        *citation_index += 1;
        let id = format!("r{}", citation_index);
        citations.push(SourceCitation {
            id: id.clone(),
            source_id: source_id.clone(),
            source_name: source_name.clone(),
            page_number: page,
        });
        pages.push(json!({"citation_id":id,"anchor":{"source_id":source_id,"kind":"pdf_page","page":page},"text":info.text}));
    }
    Ok((json!({"source_id":source_id,"pages":pages}), citations))
}

pub fn page_range(args: &Value) -> Result<(u32, u32), String> {
    let start = args
        .get("page_start")
        .and_then(Value::as_u64)
        .and_then(|number| u32::try_from(number).ok())
        .filter(|number| *number > 0)
        .ok_or("page_start 必须为正页码。")?;
    let end = args
        .get("page_end")
        .and_then(Value::as_u64)
        .and_then(|number| u32::try_from(number).ok())
        .filter(|number| *number >= start && *number - start < 5)
        .ok_or("页码范围无效；每次最多读取 5 页。")?;
    Ok((start, end))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageImage {
    pub page_number: u32,
    pub data_url: String,
}

pub fn format_page_ranges(pages: &[u32]) -> String {
    let mut pages = pages.to_vec();
    pages.sort_unstable();
    pages.dedup();
    if pages.is_empty() {
        return String::new();
    }
    let mut ranges = Vec::new();
    let mut start = pages[0];
    let mut end = start;
    for page in pages.into_iter().skip(1) {
        if end.checked_add(1) == Some(page) {
            end = page;
        } else {
            ranges.push(format_range(start, end));
            start = page;
            end = page;
        }
    }
    ranges.push(format_range(start, end));
    ranges.join("、")
}

fn format_range(start: u32, end: u32) -> String {
    if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    }
}

#[cfg(test)]
#[path = "../../../../../tests/agent_source_pdf.rs"]
mod tests;
