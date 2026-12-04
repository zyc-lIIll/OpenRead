use serde::Serialize;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tauri::{Manager, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

#[allow(dead_code)]
pub mod markdown;
#[path = "PDF/mod.rs"]
pub mod pdf;

const SUPPORTED_EXTENSIONS: &[&str] = &["pdf", "md", "markdown"];
pub(crate) const MAX_MARKDOWN_BYTES: u64 = 16 * 1024 * 1024;

pub(crate) fn valid_source_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

#[derive(Clone)]
pub struct Workspace {
    root: Arc<tempfile::TempDir>,
    sources: Arc<Mutex<HashMap<String, SourceRecord>>>,
    overviews: Arc<Mutex<HashMap<String, String>>>,
}

struct SourceRecord {
    name: String,
    file_name: String,
    format: SourceFormat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SourceFormat {
    Pdf,
    Markdown,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceSummary {
    pub id: String,
    pub name: String,
    pub format: SourceFormat,
}

impl Workspace {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            root: Arc::new(tempfile::Builder::new().prefix("openread-").tempdir()?),
            sources: Arc::new(Mutex::new(HashMap::new())),
            overviews: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub fn cleanup(&self) {
        if let Ok(_sources) = self.sources.lock() {
            let _ = fs::remove_dir_all(self.root.path());
        }
    }

    pub(crate) fn import(&self, path: &Path) -> Result<SourceEntry, String> {
        let name = path
            .file_name()
            .ok_or("无法获取文件名。")?
            .to_string_lossy();
        let format = path
            .extension()
            .and_then(|ext| ext.to_str())
            .and_then(|extension| {
                if extension.eq_ignore_ascii_case("pdf") {
                    Some(SourceFormat::Pdf)
                } else if extension.eq_ignore_ascii_case("md")
                    || extension.eq_ignore_ascii_case("markdown")
                {
                    Some(SourceFormat::Markdown)
                } else {
                    None
                }
            });
        let Some(format) = format.filter(|_| path.is_file()) else {
            return Err(format!(
                "无法导入「{name}」。请选择可读取的 PDF 或 Markdown 文件。"
            ));
        };

        let name = name.into_owned();
        let id = Uuid::new_v4().to_string();
        match format {
            SourceFormat::Pdf => self.store_source(
                id,
                name,
                File::open(path).map_err(|_| "无法读取 PDF 文件。")?,
                format,
            ),
            SourceFormat::Markdown => {
                let file = File::open(path).map_err(|_| "无法读取 Markdown 文件。")?;
                if file
                    .metadata()
                    .map_err(|_| "无法读取 Markdown 文件。")?
                    .len()
                    > MAX_MARKDOWN_BYTES
                {
                    return Err("Markdown 文件超过 16 MiB 大小限制。".into());
                }
                let mut bytes = Vec::new();
                file.take(MAX_MARKDOWN_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| "无法读取 Markdown 文件。")?;
                if bytes.len() as u64 > MAX_MARKDOWN_BYTES {
                    return Err("Markdown 文件超过 16 MiB 大小限制。".into());
                }
                let markdown = String::from_utf8(bytes)
                    .map_err(|_| "Markdown 文件必须使用有效的 UTF-8 编码。")?;
                self.store_source(id, name, Cursor::new(markdown.into_bytes()), format)
            }
        }
    }

    pub(crate) fn import_archive_source(
        &self,
        id: String,
        name: String,
        source: impl Read,
        format: SourceFormat,
    ) -> Result<SourceEntry, String> {
        match format {
            SourceFormat::Pdf => self.store_source(id, name, source, format),
            SourceFormat::Markdown => {
                let mut bytes = Vec::new();
                source
                    .take(MAX_MARKDOWN_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| "无法读取 Markdown 文件。")?;
                if bytes.len() as u64 > MAX_MARKDOWN_BYTES {
                    return Err("Markdown 文件超过 16 MiB 大小限制。".into());
                }
                let markdown = String::from_utf8(bytes)
                    .map_err(|_| "Markdown 文件必须使用有效的 UTF-8 编码。")?;
                self.store_source(id, name, Cursor::new(markdown.into_bytes()), format)
            }
        }
    }

    fn store_source(
        &self,
        id: String,
        name: String,
        mut source: impl Read,
        format: SourceFormat,
    ) -> Result<SourceEntry, String> {
        if !valid_source_id(&id) {
            return Err("Source ID 无效。".into());
        }
        let file_name = Uuid::new_v4().to_string();
        let destination = self.root.path().join(&file_name);
        let mut file =
            File::create_new(&destination).map_err(|_| "Source ID 重复。".to_string())?;
        if io::copy(&mut source, &mut file).is_err() {
            let _ = fs::remove_file(&destination);
            return Err("无法复制 ACR Source。".into());
        }
        let mut sources = match self.sources.lock() {
            Ok(sources) => sources,
            Err(_) => {
                let _ = fs::remove_file(&destination);
                return Err("无法访问导入工作区。".into());
            }
        };
        if sources.contains_key(&id) {
            let _ = fs::remove_file(&destination);
            return Err("Source ID 重复。".into());
        }
        sources.insert(
            id.clone(),
            SourceRecord {
                name: name.clone(),
                file_name,
                format,
            },
        );
        Ok(SourceEntry { id, name, format })
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        let mut sources = self.sources.lock().map_err(|_| "无法访问导入工作区。")?;
        if let Some(source) = sources.get(id) {
            fs::remove_file(self.root.path().join(&source.file_name))
                .map_err(|_| "无法移除导入副本。")?;
            sources.remove(id);
            if let Ok(mut overviews) = self.overviews.lock() {
                overviews.remove(id);
            }
        }
        Ok(())
    }

    pub fn list_sources(&self) -> Result<Vec<SourceSummary>, String> {
        let sources = self.sources.lock().map_err(|_| "无法访问导入工作区。")?;
        let overviews = self.overviews.lock().map_err(|_| "无法访问导入工作区。")?;
        Ok(sources
            .iter()
            .filter(|(id, _)| overviews.contains_key(id.as_str()))
            .map(|(id, source)| SourceSummary {
                id: id.to_string(),
                name: source.name.clone(),
                format: source.format,
            })
            .collect())
    }

    pub fn overview(&self, id: &str) -> Result<Option<String>, String> {
        let sources = self.sources.lock().map_err(|_| "无法访问导入工作区。")?;
        if !sources.contains_key(id) {
            return Err("找不到该 Source。".into());
        }
        let overviews = self.overviews.lock().map_err(|_| "无法访问导入工作区。")?;
        Ok(overviews.get(id).cloned())
    }

    pub fn set_overview(&self, id: &str, markdown: String) -> Result<(), String> {
        let sources = self.sources.lock().map_err(|_| "无法访问导入工作区。")?;
        if !sources.contains_key(id) {
            return Err("找不到该 Source。".into());
        }
        self.overviews
            .lock()
            .map_err(|_| "无法访问导入工作区。")?
            .insert(id.to_owned(), markdown);
        Ok(())
    }

    fn file_size(&self, id: &str) -> Result<u64, String> {
        let sources = self.sources.lock().map_err(|_| "无法访问导入工作区。")?;
        let source = sources
            .get(id)
            .ok_or_else(|| "找不到该 Source。".to_string())?;
        if source.format != SourceFormat::Pdf {
            return Err("该 Source 不是 PDF 文件。".into());
        }
        fs::metadata(self.root.path().join(&source.file_name))
            .map(|metadata| metadata.len())
            .map_err(|_| "无法读取 PDF 文件。".into())
    }

    pub fn source_name(&self, id: &str) -> Result<String, String> {
        self.sources
            .lock()
            .map_err(|_| "无法访问导入工作区。")?
            .get(id)
            .map(|source| source.name.clone())
            .ok_or_else(|| "找不到该 Source。".into())
    }

    pub(crate) fn read_markdown(&self, id: &str) -> Result<String, String> {
        let sources = self.sources.lock().map_err(|_| "无法访问导入工作区。")?;
        let source = sources
            .get(id)
            .ok_or_else(|| "找不到该 Source。".to_string())?;
        if source.format != SourceFormat::Markdown {
            return Err("该 Source 不是 Markdown 文件。".into());
        }
        let file = File::open(self.root.path().join(&source.file_name))
            .map_err(|_| "无法读取 Markdown 文件。")?;
        let mut bytes = Vec::new();
        file.take(MAX_MARKDOWN_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "无法读取 Markdown 文件。")?;
        if bytes.len() as u64 > MAX_MARKDOWN_BYTES {
            return Err("Markdown 文件超过 16 MiB 大小限制。".into());
        }
        String::from_utf8(bytes).map_err(|_| "Markdown 文件必须使用有效的 UTF-8 编码。".into())
    }

    pub(crate) fn archive_sources(&self) -> Result<Vec<ArchiveSource>, String> {
        let sources = self.sources.lock().map_err(|_| "无法访问导入工作区。")?;
        let mut entries = sources
            .iter()
            .map(|(id, source)| {
                let path = self.root.path().join(&source.file_name);
                if !path.is_file() {
                    return Err("无法读取 Source 文件。".to_string());
                }
                Ok(ArchiveSource {
                    id: id.clone(),
                    name: source.name.clone(),
                    path,
                    format: source.format,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(entries)
    }

    fn read_range(&self, id: &str, offset: u64, length: usize) -> Result<Vec<u8>, String> {
        const MAX_RANGE_LENGTH: usize = 1024 * 1024;
        if length == 0 || length > MAX_RANGE_LENGTH {
            return Err("读取长度必须在 1 字节到 1 MiB 之间。".into());
        }
        let end = offset
            .checked_add(length as u64)
            .ok_or("读取范围超出文件大小。")?;
        let sources = self.sources.lock().map_err(|_| "无法访问导入工作区。")?;
        let source = sources
            .get(id)
            .ok_or_else(|| "找不到该 Source。".to_string())?;
        if source.format != SourceFormat::Pdf {
            return Err("该 Source 不是 PDF 文件。".into());
        }
        let mut file = File::open(self.root.path().join(&source.file_name))
            .map_err(|_| "无法读取 PDF 文件。")?;
        if end > file.metadata().map_err(|_| "无法读取 PDF 文件。")?.len() {
            return Err("读取范围超出文件大小。".into());
        }
        use std::io::{Read, Seek, SeekFrom};
        file.seek(SeekFrom::Start(offset))
            .map_err(|_| "无法读取 PDF 文件。")?;
        let mut bytes = vec![0; length];
        file.read_exact(&mut bytes)
            .map_err(|_| "无法读取 PDF 文件。")?;
        Ok(bytes)
    }
}

pub(crate) struct ArchiveSource {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub format: SourceFormat,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceEntry {
    id: String,
    name: String,
    format: SourceFormat,
}

#[derive(Default, Serialize)]
pub struct ImportResult {
    imported: Vec<SourceEntry>,
    errors: Vec<String>,
}

#[tauri::command]
pub async fn import_sources(window: WebviewWindow) -> Result<ImportResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut result = ImportResult::default();
        let files = window
            .dialog()
            .file()
            .set_parent(&window)
            .add_filter("PDF 和 Markdown", SUPPORTED_EXTENSIONS)
            .blocking_pick_files()
            .unwrap_or_default();
        let workspace = window.state::<Workspace>();
        for file in files {
            match file
                .into_path()
                .map_err(|_| "无法读取所选文件路径。".to_string())
                .and_then(|path| workspace.import(&path))
            {
                Ok(entry) => result.imported.push(entry),
                Err(error) => result.errors.push(error),
            }
        }
        result
    })
    .await
    .map_err(|_| "无法打开文件选择器。".into())
}

#[tauri::command]
pub async fn read_markdown_source(
    workspace: tauri::State<'_, Workspace>,
    source_id: String,
) -> Result<String, String> {
    let workspace = (*workspace).clone();
    tauri::async_runtime::spawn_blocking(move || workspace.read_markdown(&source_id))
        .await
        .map_err(|_| "无法读取 Markdown 文件。".to_string())?
}

#[tauri::command]
pub fn remove_source(
    workspace: tauri::State<'_, Workspace>,
    bridge: tauri::State<'_, pdf::ParserBridge>,
    id: String,
) -> Result<(), String> {
    bridge.remove_source(&workspace, &id)
}

#[cfg(test)]
#[path = "../../../tests/source.rs"]
mod tests;
