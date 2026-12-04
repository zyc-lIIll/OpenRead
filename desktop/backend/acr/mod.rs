use std::{
    collections::{HashMap, HashSet},
    env,
    fs::File,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    process::Command,
};

use chrono::{SecondsFormat, Utc};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use tauri::{Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

use crate::source::{ArchiveSource, SourceFormat, Workspace, MAX_MARKDOWN_BYTES};

const FORMAT: &str = "openread-acr";
const MAX_ARCHIVE_ENTRIES: usize = 10_000;
const MAX_CENTRAL_DIRECTORY_BYTES: u64 = 16 * 1024 * 1024;
const MAX_JSON_BYTES: u64 = 32 * 1024 * 1024;
const MAX_JSON_TOTAL_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_EXPANDED_BYTES: u64 = 32 * 1024 * 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveBootstrap {
    pub sources: Vec<crate::source::SourceSummary>,
    pub overviews: HashMap<String, SourceOverview>,
    pub conversations: Vec<Conversation>,
    pub annotations: Vec<Annotation>,
}

pub struct StartupArchive(std::sync::Mutex<Result<Option<ArchiveBootstrap>, String>>);

impl StartupArchive {
    pub fn new(archive: Result<Option<ArchiveBootstrap>, String>) -> Self {
        Self(std::sync::Mutex::new(archive))
    }
}

#[tauri::command]
pub fn get_startup_acr(
    state: State<'_, StartupArchive>,
) -> Result<Option<ArchiveBootstrap>, String> {
    let mut archive = state
        .0
        .lock()
        .map_err(|_| "ACR 启动状态暂不可用。".to_string())?;
    std::mem::replace(&mut *archive, Ok(None))
}

#[tauri::command]
pub async fn open_acr(window: WebviewWindow) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(file) = window
            .dialog()
            .file()
            .set_parent(&window)
            .add_filter("OpenRead ACR", &["acr"])
            .blocking_pick_file()
        else {
            return Ok(false);
        };
        let path = file
            .into_path()
            .map_err(|_| "无法读取所选 ACR 文件路径。".to_string())?;
        let executable = env::current_exe().map_err(|_| "无法启动新的阅读窗口。".to_string())?;
        Command::new(executable)
            .arg("--open-acr")
            .arg(path)
            .spawn()
            .map_err(|_| "无法打开 ACR 阅读窗口。".to_string())?;
        Ok(true)
    })
    .await
    .map_err(|_| "无法打开 ACR 文件选择器。".to_string())?
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSnapshot {
    pub(crate) overviews: HashMap<String, SourceOverview>,
    pub(crate) conversations: Vec<Conversation>,
    pub(crate) annotations: Vec<Annotation>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceOverview {
    pub(crate) markdown: String,
    pub(crate) citations: Vec<OverviewCitation>,
    pub(crate) notes: Vec<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OverviewCitation {
    pub(crate) title: String,
    pub(crate) url: String,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ConversationKind {
    Explanation,
    Annotation,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Conversation {
    pub(crate) id: String,
    pub(crate) kind: ConversationKind,
    pub(crate) title: Option<String>,
    pub(crate) created_at: Option<String>,
    pub(crate) messages: Vec<Message>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Message {
    pub(crate) id: String,
    pub(crate) role: MessageRole,
    pub(crate) created_at: Option<String>,
    pub(crate) parts: Vec<MessagePart>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MessageRole {
    User,
    Assistant,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MessagePart {
    pub(crate) text: String,
    pub(crate) citations: Vec<Citation>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Citation {
    pub(crate) offset: usize,
    pub(crate) target: CitationTarget,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum CitationTarget {
    Source {
        source_id: String,
        page_number: u32,
    },
    Url {
        url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Annotation {
    pub(crate) id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) discussion_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) parent_annotation_id: Option<String>,
    pub(crate) anchor: AnnotationAnchor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) note: Option<Value>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum AnnotationAnchor {
    Pdf {
        source_id: String,
        page_number: u32,
        rect: PageRect,
        quote: String,
        excerpt: String,
    },
    Markdown {
        source_id: String,
        source_range: crate::source::markdown::SourceRange,
        quote: String,
        excerpt: String,
    },
    Conversation {
        conversation_id: String,
        message_id: String,
        role: MessageRole,
        start: usize,
        end: usize,
        quote: String,
        excerpt: String,
    },
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageRect {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manifest {
    format: String,
    version: u8,
    created_at: String,
    sources: Vec<ManifestSource>,
    conversations: Vec<ManifestConversation>,
    explanations: Vec<ManifestExplanation>,
    annotations_file: String,
    attachments: Vec<ManifestAttachment>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestSource {
    id: String,
    name: String,
    mime_type: String,
    file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    overview_file: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestConversation {
    id: String,
    kind: ConversationKind,
    title: Option<String>,
    file: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestExplanation {
    id: String,
    file: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestAttachment {
    id: String,
    mime_type: String,
    file: String,
    sha256: String,
}

#[derive(Serialize)]
struct AnnotationFile<'a> {
    annotations: &'a [Annotation],
}

#[derive(Deserialize)]
struct ImportedAnnotations {
    annotations: Vec<Annotation>,
}

#[tauri::command]
pub async fn export_acr(window: WebviewWindow, snapshot: ExportSnapshot) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(file) = window
            .dialog()
            .file()
            .set_parent(&window)
            .add_filter("OpenRead ACR", &["acr"])
            .set_file_name("OpenRead.acr")
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = file
            .into_path()
            .map_err(|_| "无法读取 ACR 保存路径。".to_string())?;
        let (path, replace_existing) = acr_path(path);
        let workspace = window.state::<Workspace>();
        write_archive(&path, &workspace, &snapshot, replace_existing)?;
        Ok(true)
    })
    .await
    .map_err(|_| "无法导出 ACR 文件。".to_string())?
}

fn acr_path(path: PathBuf) -> (PathBuf, bool) {
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("acr"))
    {
        (path, true)
    } else {
        (path.with_extension("acr"), false)
    }
}

struct ArchiveLayout {
    entry_count: usize,
    central_directory_offset: u64,
    central_directory_size: u64,
}

fn preflight_archive(file: &mut File) -> Result<ArchiveLayout, String> {
    const EOCD_SIGNATURE: &[u8; 4] = b"PK\x05\x06";
    const ZIP64_LOCATOR_SIGNATURE: &[u8; 4] = b"PK\x06\x07";
    const ZIP64_EOCD_SIGNATURE: &[u8; 4] = b"PK\x06\x06";
    const EOCD_MAX_LENGTH: u64 = 22 + u16::MAX as u64;

    let file_size = file
        .metadata()
        .map_err(|_| "无法读取 ACR 文件。".to_string())?
        .len();
    let tail_size = file_size.min(EOCD_MAX_LENGTH) as usize;
    if tail_size < 22 {
        return Err("ACR 文件不是有效的 ZIP 档案。".into());
    }
    file.seek(io::SeekFrom::End(-(tail_size as i64)))
        .map_err(|_| "ACR 文件不是有效的 ZIP 档案。".to_string())?;
    let mut tail = vec![0; tail_size];
    file.read_exact(&mut tail)
        .map_err(|_| "ACR 文件不是有效的 ZIP 档案。".to_string())?;
    let eocd_offset = tail
        .windows(4)
        .enumerate()
        .rev()
        .find_map(|(offset, signature)| {
            if signature != EOCD_SIGNATURE || offset + 22 > tail.len() {
                return None;
            }
            let comment_size = u16::from_le_bytes([tail[offset + 20], tail[offset + 21]]) as usize;
            (offset + 22 + comment_size == tail.len()).then_some(offset)
        })
        .ok_or_else(|| "ACR 文件不是有效的 ZIP 档案。".to_string())?;
    let eocd_file_offset = file_size - tail_size as u64 + eocd_offset as u64;
    let disk_number = u16::from_le_bytes([tail[eocd_offset + 4], tail[eocd_offset + 5]]);
    let directory_disk = u16::from_le_bytes([tail[eocd_offset + 6], tail[eocd_offset + 7]]);
    let entries_on_disk = u16::from_le_bytes([tail[eocd_offset + 8], tail[eocd_offset + 9]]);
    let entries_total = u16::from_le_bytes([tail[eocd_offset + 10], tail[eocd_offset + 11]]);
    let classic_directory_size =
        u32::from_le_bytes(tail[eocd_offset + 12..eocd_offset + 16].try_into().unwrap());
    let mut directory_offset =
        u32::from_le_bytes(tail[eocd_offset + 16..eocd_offset + 20].try_into().unwrap()) as u64;
    let mut count = entries_total as u64;
    let mut directory_size = classic_directory_size as u64;
    let mut directory_end = eocd_file_offset;
    let comment_size = u16::from_le_bytes([tail[eocd_offset + 20], tail[eocd_offset + 21]]);
    if comment_size != 0 {
        return Err("ACR ZIP 不支持档案注释。".into());
    }
    if disk_number != 0 || directory_disk != 0 {
        return Err("ACR 不支持跨磁盘 ZIP 档案。".into());
    }

    if eocd_file_offset >= 20 {
        let locator_offset = eocd_file_offset - 20;
        file.seek(io::SeekFrom::Start(locator_offset))
            .map_err(|_| "ACR 文件 ZIP 目录无效。".to_string())?;
        let mut locator = [0; 20];
        file.read_exact(&mut locator)
            .map_err(|_| "ACR 文件 ZIP 目录无效。".to_string())?;
        if &locator[..4] == ZIP64_LOCATOR_SIGNATURE {
            let eocd64_offset = u64::from_le_bytes(locator[8..16].try_into().unwrap());
            if u32::from_le_bytes(locator[4..8].try_into().unwrap()) != 0
                || u32::from_le_bytes(locator[16..20].try_into().unwrap()) != 1
            {
                return Err("ACR 不支持跨磁盘 ZIP 档案。".into());
            }
            file.seek(io::SeekFrom::Start(eocd64_offset))
                .map_err(|_| "ACR 文件 ZIP64 目录无效。".to_string())?;
            let mut eocd64 = [0; 56];
            file.read_exact(&mut eocd64)
                .map_err(|_| "ACR 文件 ZIP64 目录无效。".to_string())?;
            let record_size = u64::from_le_bytes(eocd64[4..12].try_into().unwrap());
            let record_end = eocd64_offset
                .checked_add(12)
                .and_then(|offset| offset.checked_add(record_size));
            if &eocd64[..4] != ZIP64_EOCD_SIGNATURE
                || record_size < 44
                || record_size > 1024 * 1024
                || record_end != Some(locator_offset)
            {
                return Err("ACR 文件 ZIP64 目录无效。".into());
            }
            let zip64_disk = u32::from_le_bytes(eocd64[16..20].try_into().unwrap());
            let zip64_directory_disk = u32::from_le_bytes(eocd64[20..24].try_into().unwrap());
            let zip64_entries_on_disk = u64::from_le_bytes(eocd64[24..32].try_into().unwrap());
            let zip64_entries_total = u64::from_le_bytes(eocd64[32..40].try_into().unwrap());
            let zip64_directory_size = u64::from_le_bytes(eocd64[40..48].try_into().unwrap());
            let zip64_directory_offset = u64::from_le_bytes(eocd64[48..56].try_into().unwrap());
            if zip64_disk != 0
                || zip64_directory_disk != 0
                || zip64_entries_on_disk != zip64_entries_total
                || (entries_on_disk != u16::MAX && entries_on_disk as u64 != zip64_entries_on_disk)
                || (entries_total != u16::MAX && entries_total as u64 != zip64_entries_total)
                || (classic_directory_size != u32::MAX
                    && classic_directory_size as u64 != zip64_directory_size)
            {
                return Err("ACR ZIP 目录信息不一致。".into());
            }
            count = zip64_entries_total;
            directory_size = zip64_directory_size;
            directory_offset = zip64_directory_offset;
            directory_end = eocd64_offset;
        }
    }

    if entries_on_disk != u16::MAX && entries_total != u16::MAX && entries_on_disk != entries_total
    {
        return Err("ACR ZIP 条目数量不一致。".into());
    }
    if count > MAX_ARCHIVE_ENTRIES as u64 {
        return Err("ACR 文件包含过多条目。".into());
    }
    if directory_size > MAX_CENTRAL_DIRECTORY_BYTES {
        return Err("ACR ZIP 目录超过大小限制。".into());
    }
    if directory_offset.checked_add(directory_size) != Some(directory_end) {
        return Err("ACR ZIP 目录位置无效。".into());
    }
    Ok(ArchiveLayout {
        entry_count: count as usize,
        central_directory_offset: directory_offset,
        central_directory_size: directory_size,
    })
}

fn validate_central_directory(
    file: &mut File,
    offset: u64,
    size: u64,
    entry_count: usize,
) -> Result<(), String> {
    const CENTRAL_FILE_SIGNATURE: &[u8; 4] = b"PK\x01\x02";

    file.seek(io::SeekFrom::Start(offset))
        .map_err(|_| "ACR ZIP 目录无效。".to_string())?;
    let mut names = HashSet::with_capacity(entry_count);
    let mut consumed = 0u64;
    for _ in 0..entry_count {
        let mut header = [0; 46];
        file.read_exact(&mut header)
            .map_err(|_| "ACR ZIP 目录无效。".to_string())?;
        if &header[..4] != CENTRAL_FILE_SIGNATURE {
            return Err("ACR ZIP 目录无效。".into());
        }
        let name_size = u16::from_le_bytes([header[28], header[29]]) as usize;
        let extra_size = u16::from_le_bytes([header[30], header[31]]) as usize;
        let comment_size = u16::from_le_bytes([header[32], header[33]]) as usize;
        let record_size = 46u64 + name_size as u64 + extra_size as u64 + comment_size as u64;
        consumed = consumed
            .checked_add(record_size)
            .filter(|consumed| *consumed <= size)
            .ok_or("ACR ZIP 目录无效。")?;
        let mut name = vec![0; name_size];
        file.read_exact(&mut name)
            .map_err(|_| "ACR ZIP 目录无效。".to_string())?;
        if !names.insert(name) {
            return Err("ACR 文件包含重复条目。".into());
        }
        file.seek(io::SeekFrom::Current((extra_size + comment_size) as i64))
            .map_err(|_| "ACR ZIP 目录无效。".to_string())?;
    }
    if consumed != size {
        return Err("ACR ZIP 目录信息与条目数量不一致。".into());
    }
    Ok(())
}

fn write_archive(
    path: &Path,
    workspace: &Workspace,
    snapshot: &ExportSnapshot,
    replace_existing: bool,
) -> Result<(), String> {
    let sources = workspace.archive_sources()?;
    let mut snapshot = snapshot.clone();
    let manifest = validate(&snapshot, &sources)?;
    let mut expanded_size = 0u64;
    let mut json_size = 0u64;
    let mut markdown_excerpt_bytes = 0u64;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut staged = tempfile::NamedTempFile::new_in(parent)
        .map_err(|_| "无法创建 ACR 临时文件。".to_string())?;

    {
        let mut zip = ZipWriter::new(&mut staged);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        for source in &sources {
            let (extension, size_limit) = match source.format {
                SourceFormat::Pdf => ("pdf", MAX_SOURCE_BYTES),
                SourceFormat::Markdown => ("md", MAX_MARKDOWN_BYTES),
            };
            let file_name = format!("sources/{}/original.{extension}", source.id);
            let mut file =
                File::open(&source.path).map_err(|_| "无法读取 Source 文件。".to_string())?;
            let size = file
                .metadata()
                .map_err(|_| "无法读取 Source 文件。".to_string())?
                .len();
            if size > size_limit {
                return Err("ACR Source 文件超过大小限制。".into());
            }
            expanded_size = expanded_size
                .checked_add(size)
                .filter(|size| *size <= MAX_EXPANDED_BYTES)
                .ok_or("ACR 文件的总展开大小超过限制。")?;
            match source.format {
                SourceFormat::Pdf => {
                    let mut prefix = vec![0; size.min(1024) as usize];
                    file.read_exact(&mut prefix)
                        .map_err(|_| "无法读取 PDF 文件。".to_string())?;
                    if !has_pdf_header(&prefix) {
                        return Err("ACR Source 文件不是有效的 PDF。".into());
                    }
                    file.seek(io::SeekFrom::Start(0))
                        .map_err(|_| "无法读取 PDF 文件。".to_string())?;
                    zip.start_file(file_name, stored.large_file(size >= u32::MAX as u64))
                        .map_err(|_| "无法写入 ACR Source。".to_string())?;
                    let copied = io::copy(&mut file.take(size.saturating_add(1)), &mut zip)
                        .map_err(|_| "无法写入 ACR Source。".to_string())?;
                    if copied != size {
                        return Err("ACR Source 文件在导出期间发生变化。".into());
                    }
                }
                SourceFormat::Markdown => {
                    let mut bytes = Vec::with_capacity(size as usize);
                    file.take(size.saturating_add(1))
                        .read_to_end(&mut bytes)
                        .map_err(|_| "无法读取 Markdown 文件。".to_string())?;
                    if bytes.len() as u64 != size {
                        return Err("ACR Source 文件在导出期间发生变化。".into());
                    }
                    let markdown = String::from_utf8(bytes)
                        .map_err(|_| "ACR Markdown Source 必须使用有效的 UTF-8 编码。")?;
                    canonicalize_markdown_excerpts(
                        &mut snapshot.annotations,
                        &source.id,
                        &markdown,
                        &mut markdown_excerpt_bytes,
                    )?;
                    zip.start_file(file_name, stored)
                        .map_err(|_| "无法写入 ACR Source。".to_string())?;
                    zip.write_all(markdown.as_bytes())
                        .map_err(|_| "无法写入 ACR Source。".to_string())?;
                }
            }

            if let Some(overview) = snapshot.overviews.get(&source.id) {
                write_json(
                    &mut zip,
                    &format!("sources/{}/overview.json", source.id),
                    overview,
                    deflated,
                    &mut json_size,
                    &mut expanded_size,
                )?;
            }
        }

        for conversation in &snapshot.conversations {
            write_json(
                &mut zip,
                &format!("conversations/{}.json", conversation.id),
                conversation,
                deflated,
                &mut json_size,
                &mut expanded_size,
            )?;
        }
        write_json(
            &mut zip,
            "annotations.json",
            &AnnotationFile {
                annotations: &snapshot.annotations,
            },
            deflated,
            &mut json_size,
            &mut expanded_size,
        )?;
        write_json(
            &mut zip,
            "manifest.json",
            &manifest,
            deflated,
            &mut json_size,
            &mut expanded_size,
        )?;
        zip.finish()
            .map_err(|_| "无法完成 ACR 压缩文件。".to_string())?;
    }

    staged
        .as_file()
        .sync_all()
        .map_err(|_| "无法保存 ACR 文件。".to_string())?;
    if replace_existing {
        staged
            .persist(path)
            .map_err(|_| "无法替换 ACR 文件。".to_string())?;
    } else {
        staged
            .persist_noclobber(path)
            .map_err(|_| "无法保存 ACR 文件；目标文件可能已存在。".to_string())?;
    }
    Ok(())
}

pub(crate) fn load_archive(path: &Path, workspace: &Workspace) -> Result<ArchiveBootstrap, String> {
    let mut file = File::open(path).map_err(|_| "无法读取 ACR 文件。".to_string())?;
    let layout = preflight_archive(&mut file)?;
    validate_central_directory(
        &mut file,
        layout.central_directory_offset,
        layout.central_directory_size,
        layout.entry_count,
    )?;
    file.seek(io::SeekFrom::Start(0))
        .map_err(|_| "无法读取 ACR 文件。".to_string())?;
    let mut zip = ZipArchive::new(file).map_err(|_| "ACR 文件不是有效的 ZIP 档案。".to_string())?;
    if zip.offset() != 0
        || zip.len() != layout.entry_count
        || zip.central_directory_start() != layout.central_directory_offset
    {
        return Err("ACR 文件包含重复或不一致的 ZIP 条目。".into());
    }

    let mut files = HashSet::new();
    let mut expanded_size = 0u64;
    let mut json_size = 0u64;
    for index in 0..zip.len() {
        let entry = zip
            .by_index(index)
            .map_err(|_| "ACR 文件条目损坏。".to_string())?;
        let name = entry.name().to_owned();
        if !safe_archive_path(&name, entry.is_dir())
            || entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err("ACR 文件包含无效路径或链接。".into());
        }
        if entry.is_dir() {
            continue;
        }
        files.insert(name.clone());
        let size = entry.size();
        let per_file_limit = if name.ends_with("/original.pdf") {
            MAX_SOURCE_BYTES
        } else if name.ends_with("/original.md") {
            MAX_MARKDOWN_BYTES
        } else {
            json_size = json_size
                .checked_add(size)
                .filter(|size| *size <= MAX_JSON_TOTAL_BYTES)
                .ok_or("ACR JSON 数据总量超过限制。")?;
            MAX_JSON_BYTES
        };
        if size > per_file_limit {
            return Err("ACR 文件中的单个条目超过大小限制。".into());
        }
        expanded_size = expanded_size
            .checked_add(size)
            .filter(|size| *size <= MAX_EXPANDED_BYTES)
            .ok_or("ACR 文件的总展开大小超过限制。")?;
    }

    let manifest: Manifest = read_json(&mut zip, "manifest.json")?;
    if manifest.format != FORMAT || manifest.version != 1 {
        return Err("ACR 格式或版本不受支持。".into());
    }
    if manifest.annotations_file != "annotations.json" {
        return Err("ACR 批注文件路径无效。".into());
    }
    if !manifest.explanations.is_empty() || !manifest.attachments.is_empty() {
        return Err("当前版本暂不支持包含讲解文档或附件的 ACR。".into());
    }

    let mut expected_files =
        HashSet::from(["manifest.json".to_owned(), "annotations.json".to_owned()]);
    let mut source_ids = HashSet::new();
    let mut source_entries = Vec::with_capacity(manifest.sources.len());
    for source in &manifest.sources {
        let (format, extension) = match source.mime_type.as_str() {
            "application/pdf" => (SourceFormat::Pdf, "pdf"),
            "text/markdown" => (SourceFormat::Markdown, "md"),
            _ => return Err("ACR Source 信息无效或重复。".into()),
        };
        if !safe_component(&source.id)
            || !source_ids.insert(source.id.as_str())
            || source.name.trim().is_empty()
            || source.name.chars().count() > 512
        {
            return Err("ACR Source 信息无效或重复。".into());
        }
        let original = format!("sources/{}/original.{extension}", source.id);
        if source.file != original || !expected_files.insert(original) {
            return Err("ACR Source 文件路径无效。".into());
        }
        if let Some(overview_file) = &source.overview_file {
            let expected = format!("sources/{}/overview.json", source.id);
            if *overview_file != expected || !expected_files.insert(expected) {
                return Err("ACR 概览文件路径无效。".into());
            }
        }
        source_entries.push(ArchiveSource {
            id: source.id.clone(),
            name: source.name.clone(),
            path: PathBuf::new(),
            format,
        });
    }

    let mut conversation_ids = HashSet::new();
    for conversation in &manifest.conversations {
        if !safe_component(&conversation.id) || !conversation_ids.insert(conversation.id.as_str()) {
            return Err("ACR 对话 ID 无效或重复。".into());
        }
        let expected = format!("conversations/{}.json", conversation.id);
        if conversation.file != expected || !expected_files.insert(expected) {
            return Err("ACR 对话文件路径无效。".into());
        }
    }
    if files != expected_files {
        return Err("ACR 清单与 ZIP 文件内容不一致。".into());
    }

    let mut overviews = HashMap::new();
    for source in &manifest.sources {
        if let Some(path) = &source.overview_file {
            overviews.insert(source.id.clone(), read_json(&mut zip, path)?);
        }
    }
    let mut conversations = Vec::with_capacity(manifest.conversations.len());
    for entry in &manifest.conversations {
        let conversation: Conversation = read_json(&mut zip, &entry.file)?;
        if conversation.id != entry.id || conversation.kind != entry.kind {
            return Err("ACR 对话内容与清单不一致。".into());
        }
        conversations.push(conversation);
    }
    let annotations: ImportedAnnotations = read_json(&mut zip, "annotations.json")?;
    let mut snapshot = ExportSnapshot {
        overviews,
        conversations,
        annotations: annotations.annotations,
    };
    validate(&snapshot, &source_entries)?;
    let mut markdown_excerpt_bytes = 0u64;
    for source in &manifest.sources {
        let contents = zip
            .by_name(&source.file)
            .map_err(|_| "ACR Source 文件缺失。".to_string())?;
        let size = contents.size();
        let format = if source.mime_type == "application/pdf" {
            SourceFormat::Pdf
        } else {
            SourceFormat::Markdown
        };
        let size_limit = match format {
            SourceFormat::Pdf => MAX_SOURCE_BYTES,
            SourceFormat::Markdown => MAX_MARKDOWN_BYTES,
        };
        if size > size_limit {
            return Err("ACR Source 文件超过大小限制。".into());
        }
        let mut contents = ExactSizeReader::new(contents, size);
        match format {
            SourceFormat::Pdf => {
                let prefix_size = size.min(1024) as usize;
                let mut prefix = vec![0; prefix_size];
                contents
                    .read_exact(&mut prefix)
                    .map_err(|_| "ACR Source 文件无法读取。".to_string())?;
                if !has_pdf_header(&prefix) {
                    return Err("ACR Source 文件不是有效的 PDF。".into());
                }
                workspace.import_archive_source(
                    source.id.clone(),
                    source.name.clone(),
                    io::Cursor::new(prefix).chain(contents),
                    format,
                )?;
            }
            SourceFormat::Markdown => {
                let mut bytes = Vec::with_capacity(size as usize);
                contents
                    .read_to_end(&mut bytes)
                    .map_err(|_| "ACR Markdown Source 文件无法读取。".to_string())?;
                let markdown = String::from_utf8(bytes)
                    .map_err(|_| "ACR Markdown Source 必须使用有效的 UTF-8 编码。")?;
                canonicalize_markdown_excerpts(
                    &mut snapshot.annotations,
                    &source.id,
                    &markdown,
                    &mut markdown_excerpt_bytes,
                )?;
                workspace.import_archive_source(
                    source.id.clone(),
                    source.name.clone(),
                    io::Cursor::new(markdown.into_bytes()),
                    format,
                )?;
            }
        }
    }
    for (source_id, overview) in &snapshot.overviews {
        workspace.set_overview(source_id, overview.markdown.clone())?;
    }

    Ok(ArchiveBootstrap {
        sources: manifest
            .sources
            .into_iter()
            .map(|source| crate::source::SourceSummary {
                id: source.id,
                name: source.name,
                format: if source.mime_type == "application/pdf" {
                    SourceFormat::Pdf
                } else {
                    SourceFormat::Markdown
                },
            })
            .collect(),
        overviews: snapshot.overviews,
        conversations: snapshot.conversations,
        annotations: snapshot.annotations,
    })
}

struct ExactSizeReader<R> {
    reader: R,
    remaining: u64,
}

impl<R> ExactSizeReader<R> {
    fn new(reader: R, size: u64) -> Self {
        Self {
            reader,
            remaining: size,
        }
    }
}

impl<R: Read> Read for ExactSizeReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            let mut extra = [0];
            return if self.reader.read(&mut extra)? == 0 {
                Ok(0)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive entry exceeds its declared size",
                ))
            };
        }
        let length = if self.remaining >= buffer.len() as u64 {
            buffer.len()
        } else {
            self.remaining as usize
        };
        let read = self.reader.read(&mut buffer[..length])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "archive entry is shorter than its declared size",
            ));
        }
        self.remaining -= read as u64;
        Ok(read)
    }
}

fn read_json<T: DeserializeOwned>(zip: &mut ZipArchive<File>, path: &str) -> Result<T, String> {
    let file = zip
        .by_name(path)
        .map_err(|_| "ACR 文件缺少必需的 JSON 条目。".to_string())?;
    let declared_size = file.size();
    if declared_size > MAX_JSON_BYTES {
        return Err("ACR JSON 条目超过大小限制。".into());
    }
    let mut contents = Vec::with_capacity(declared_size as usize);
    ExactSizeReader::new(file, declared_size)
        .read_to_end(&mut contents)
        .map_err(|_| "ACR JSON 条目无法解压。".to_string())?;
    serde_json::from_slice(&contents).map_err(|_| "ACR JSON 内容无效。".into())
}

fn safe_archive_path(path: &str, directory: bool) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') {
        return false;
    }
    let path = if directory {
        let Some(path) = path.strip_suffix('/') else {
            return false;
        };
        path
    } else {
        path
    };
    !path.is_empty()
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        })
}

fn has_pdf_header(prefix: &[u8]) -> bool {
    // shortcut: validate the PDF header here; PDF.js parses the document when a page is opened.
    prefix.windows(5).any(|bytes| bytes == b"%PDF-")
}

fn canonicalize_markdown_excerpts(
    annotations: &mut [Annotation],
    source_id: &str,
    markdown: &str,
    excerpt_bytes: &mut u64,
) -> Result<(), String> {
    for annotation in annotations {
        if let AnnotationAnchor::Markdown {
            source_id: anchored_source_id,
            source_range,
            excerpt,
            ..
        } = &mut annotation.anchor
        {
            if anchored_source_id == source_id {
                let canonical = crate::source::markdown::excerpt(markdown, *source_range)?;
                *excerpt_bytes = excerpt_bytes
                    .checked_add(canonical.len() as u64)
                    .filter(|size| *size <= MAX_JSON_BYTES)
                    .ok_or("ACR Markdown 批注上下文总量超过限制。")?;
                *excerpt = canonical;
            }
        }
    }
    Ok(())
}

fn write_json<W: Write + Seek, T: Serialize>(
    zip: &mut ZipWriter<W>,
    path: &str,
    value: &T,
    options: SimpleFileOptions,
    json_size: &mut u64,
    expanded_size: &mut u64,
) -> Result<(), String> {
    let mut contents = BoundedBuffer {
        bytes: Vec::new(),
        limit: MAX_JSON_BYTES,
    };
    serde_json::to_writer(&mut contents, value).map_err(|_| "ACR JSON 条目超过大小限制。")?;
    contents
        .write_all(b"\n")
        .map_err(|_| "ACR JSON 条目超过大小限制。")?;
    let size = contents.bytes.len() as u64;
    *json_size = json_size
        .checked_add(size)
        .filter(|size| *size <= MAX_JSON_TOTAL_BYTES)
        .ok_or("ACR JSON 数据总量超过限制。")?;
    *expanded_size = expanded_size
        .checked_add(size)
        .filter(|size| *size <= MAX_EXPANDED_BYTES)
        .ok_or("ACR 文件的总展开大小超过限制。")?;
    zip.start_file(path, options)
        .map_err(|_| "无法写入 ACR 元数据。".to_string())?;
    zip.write_all(&contents.bytes)
        .map_err(|_| "无法写入 ACR 元数据。".to_string())
}

struct BoundedBuffer {
    bytes: Vec<u8>,
    limit: u64,
}

impl Write for BoundedBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if (self.bytes.len() as u64).saturating_add(bytes.len() as u64) > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "JSON entry exceeds its size limit",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn validate(snapshot: &ExportSnapshot, sources: &[ArchiveSource]) -> Result<Manifest, String> {
    let entry_count = sources
        .len()
        .saturating_add(snapshot.overviews.len())
        .saturating_add(snapshot.conversations.len())
        .saturating_add(2);
    if entry_count > MAX_ARCHIVE_ENTRIES {
        return Err("ACR ZIP 条目数量超过限制。".into());
    }
    let source_ids = sources
        .iter()
        .map(|source| source.id.as_str())
        .collect::<HashSet<_>>();
    let source_formats = sources
        .iter()
        .map(|source| (source.id.as_str(), source.format))
        .collect::<HashMap<_, _>>();
    if snapshot
        .overviews
        .keys()
        .any(|id| !source_ids.contains(id.as_str()))
    {
        return Err("ACR 概览引用了不存在的 Source。".into());
    }
    for overview in snapshot.overviews.values() {
        for citation in &overview.citations {
            validate_url(&citation.url)?;
        }
    }

    let mut conversation_ids = HashSet::new();
    let mut conversations = HashMap::new();
    for conversation in &snapshot.conversations {
        if !safe_component(&conversation.id) || !conversation_ids.insert(conversation.id.as_str()) {
            return Err("ACR 对话 ID 无效或重复。".into());
        }
        let mut message_ids = HashSet::new();
        for message in &conversation.messages {
            if message.id.is_empty() || !message_ids.insert(message.id.as_str()) {
                return Err("ACR 消息 ID 无效或重复。".into());
            }
            for part in &message.parts {
                let char_count = part.text.chars().count();
                for citation in &part.citations {
                    if citation.offset > char_count {
                        return Err("ACR 引用位置超出正文范围。".into());
                    }
                    match &citation.target {
                        CitationTarget::Source {
                            source_id,
                            page_number,
                        } => {
                            if source_formats.get(source_id.as_str()) != Some(&SourceFormat::Pdf)
                                || *page_number == 0
                            {
                                return Err("ACR 引用指向无效的 Source 页码。".into());
                            }
                        }
                        CitationTarget::Url { url, .. } => validate_url(url)?,
                    }
                }
            }
        }
        conversations.insert(conversation.id.as_str(), conversation);
    }

    let mut annotation_ids = HashSet::new();
    let mut annotation_threads = HashMap::new();
    let mut annotation_parents = HashMap::new();
    for annotation in &snapshot.annotations {
        if annotation.note.is_some() {
            return Err("当前版本暂不支持包含便签正文的 ACR。".into());
        }
        if !safe_component(&annotation.id) || !annotation_ids.insert(annotation.id.as_str()) {
            return Err("ACR 批注 ID 无效或重复。".into());
        }
        if let Some(discussion_id) = &annotation.discussion_id {
            if !conversations
                .get(discussion_id.as_str())
                .is_some_and(|conversation| conversation.kind == ConversationKind::Annotation)
            {
                return Err("ACR 批注引用了无效的讨论。".into());
            }
            if annotation_threads
                .insert(discussion_id.as_str(), annotation.id.as_str())
                .is_some()
            {
                return Err("ACR 讨论只能关联一条批注。".into());
            }
        }
        if let Some(parent_id) = &annotation.parent_annotation_id {
            annotation_parents.insert(annotation.id.as_str(), parent_id.as_str());
        }
        match &annotation.anchor {
            AnnotationAnchor::Pdf {
                source_id,
                page_number,
                rect,
                quote,
                ..
            } => {
                if source_formats.get(source_id.as_str()) != Some(&SourceFormat::Pdf)
                    || *page_number == 0
                {
                    return Err("ACR 批注指向无效的 Source 页码。".into());
                }
                if !valid_rect(rect) || quote.is_empty() {
                    return Err("ACR PDF 批注锚点无效。".into());
                }
            }
            AnnotationAnchor::Markdown {
                source_id,
                source_range,
                quote,
                ..
            } => {
                if source_formats.get(source_id.as_str()) != Some(&SourceFormat::Markdown)
                    || source_range.start >= source_range.end
                    || quote.is_empty()
                {
                    return Err("ACR Markdown 批注锚点无效。".into());
                }
            }
            AnnotationAnchor::Conversation {
                conversation_id,
                message_id,
                role,
                start,
                end,
                quote,
                ..
            } => {
                let Some(conversation) = conversations.get(conversation_id.as_str()) else {
                    return Err("ACR 批注指向不存在的对话。".into());
                };
                let Some(message) = conversation
                    .messages
                    .iter()
                    .find(|message| message.id == *message_id)
                else {
                    return Err("ACR 批注指向不存在的消息。".into());
                };
                if message.role != *role || start >= end || quote.is_empty() {
                    return Err("ACR 对话批注锚点无效。".into());
                }
            }
        }
    }

    for annotation in &snapshot.annotations {
        if let AnnotationAnchor::Conversation {
            conversation_id, ..
        } = &annotation.anchor
        {
            if conversations
                .get(conversation_id.as_str())
                .is_some_and(|conversation| conversation.kind == ConversationKind::Annotation)
            {
                let Some(parent_id) = &annotation.parent_annotation_id else {
                    return Err("嵌套批注缺少父批注关系。".into());
                };
                if annotation_threads.get(conversation_id.as_str()).copied()
                    != Some(parent_id.as_str())
                {
                    return Err("ACR 批注父子关系与目标对话不一致。".into());
                }
            }
        }
        if let Some(parent_id) = &annotation.parent_annotation_id {
            if !annotation_ids.contains(parent_id.as_str()) {
                return Err("ACR 批注父子关系无效。".into());
            }
            let AnnotationAnchor::Conversation {
                conversation_id, ..
            } = &annotation.anchor
            else {
                return Err("ACR Source 批注不能引用父批注。".into());
            };
            if annotation_threads.get(conversation_id.as_str()).copied() != Some(parent_id.as_str())
            {
                return Err("ACR 批注父子关系与目标对话不一致。".into());
            }
        }
    }
    for annotation_id in annotation_parents.keys() {
        let mut visited = HashSet::new();
        let mut current = *annotation_id;
        while let Some(parent_id) = annotation_parents.get(current) {
            if !visited.insert(current) {
                return Err("ACR 批注关系不能形成循环。".into());
            }
            current = parent_id;
        }
    }
    if snapshot.conversations.iter().any(|conversation| {
        conversation.kind == ConversationKind::Annotation
            && !annotation_threads.contains_key(conversation.id.as_str())
    }) {
        return Err("ACR Annotation 对话缺少批注锚点。".into());
    }

    let manifest_sources = sources
        .iter()
        .map(|source| {
            let (mime_type, extension) = match source.format {
                SourceFormat::Pdf => ("application/pdf", "pdf"),
                SourceFormat::Markdown => ("text/markdown", "md"),
            };
            ManifestSource {
                id: source.id.clone(),
                name: source.name.clone(),
                mime_type: mime_type.into(),
                file: format!("sources/{}/original.{extension}", source.id),
                overview_file: snapshot
                    .overviews
                    .contains_key(&source.id)
                    .then(|| format!("sources/{}/overview.json", source.id)),
            }
        })
        .collect();
    let manifest_conversations = snapshot
        .conversations
        .iter()
        .map(|conversation| ManifestConversation {
            id: conversation.id.clone(),
            kind: conversation.kind,
            title: conversation.title.clone(),
            file: format!("conversations/{}.json", conversation.id),
        })
        .collect();

    Ok(Manifest {
        format: FORMAT.into(),
        version: 1,
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        sources: manifest_sources,
        conversations: manifest_conversations,
        explanations: Vec::new(),
        annotations_file: "annotations.json".into(),
        attachments: Vec::new(),
    })
}

fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn valid_rect(rect: &PageRect) -> bool {
    [rect.x, rect.y, rect.width, rect.height]
        .iter()
        .all(|value| value.is_finite())
        && rect.x >= 0.0
        && rect.y >= 0.0
        && rect.width > 0.0
        && rect.height > 0.0
        && rect.x + rect.width <= 1.0 + f64::EPSILON
        && rect.y + rect.height <= 1.0 + f64::EPSILON
}

fn validate_url(value: &str) -> Result<(), String> {
    let url = url::Url::parse(value).map_err(|_| "ACR 引用 URL 无效。")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("ACR 引用 URL 只允许 HTTP(S)。".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../../tests/acr.rs"]
mod tests;
