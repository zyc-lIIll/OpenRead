use super::*;
use serde_json::Value;
use std::{
    fs,
    io::{self, Read},
    path::PathBuf,
};
use zip::ZipArchive;

fn snapshot(source_id: &str) -> ExportSnapshot {
    ExportSnapshot {
        overviews: HashMap::from([(
            source_id.to_owned(),
            SourceOverview {
                markdown: "# 概览".into(),
                citations: vec![OverviewCitation {
                    title: "背景资料".into(),
                    url: "https://example.com/paper".into(),
                }],
                notes: vec!["供精读使用".into()],
            },
        )]),
        conversations: vec![
            Conversation {
                id: "thread_explanation".into(),
                kind: ConversationKind::Explanation,
                title: Some("论文讨论".into()),
                created_at: Some("2026-12-03T00:00:00Z".into()),
                messages: vec![
                    Message {
                        id: "message_user".into(),
                        role: MessageRole::User,
                        created_at: None,
                        parts: vec![MessagePart {
                            text: "解释一下".into(),
                            citations: vec![],
                        }],
                    },
                    Message {
                        id: "message_assistant".into(),
                        role: MessageRole::Assistant,
                        created_at: None,
                        parts: vec![MessagePart {
                            text: "见第 2 页".into(),
                            citations: vec![Citation {
                                offset: 2,
                                target: CitationTarget::Source {
                                    source_id: source_id.into(),
                                    page_number: 2,
                                },
                            }],
                        }],
                    },
                ],
            },
            Conversation {
                id: "thread_annotation".into(),
                kind: ConversationKind::Annotation,
                title: Some("批注讨论".into()),
                created_at: None,
                messages: vec![Message {
                    id: "message_annotation".into(),
                    role: MessageRole::User,
                    created_at: None,
                    parts: vec![MessagePart {
                        text: "为什么？".into(),
                        citations: vec![],
                    }],
                }],
            },
        ],
        annotations: vec![
            Annotation {
                id: "b2b05bd2-e0b6-4bcf-8911-1ecb9d9cc7b4".into(),
                title: Some("原文批注".into()),
                discussion_id: Some("thread_annotation".into()),
                parent_annotation_id: None,
                note: None,
                anchor: AnnotationAnchor::Pdf {
                    source_id: source_id.into(),
                    page_number: 1,
                    rect: PageRect {
                        x: 0.1,
                        y: 0.2,
                        width: 0.3,
                        height: 0.1,
                    },
                    quote: "原文摘录".into(),
                    excerpt: "前后上下文原文摘录后文".into(),
                },
            },
            Annotation {
                id: "cedbcfd5-1300-468a-97c4-0d321a3989e2".into(),
                title: None,
                discussion_id: None,
                parent_annotation_id: Some("b2b05bd2-e0b6-4bcf-8911-1ecb9d9cc7b4".into()),
                note: None,
                anchor: AnnotationAnchor::Conversation {
                    conversation_id: "thread_annotation".into(),
                    message_id: "message_annotation".into(),
                    role: MessageRole::User,
                    start: 0,
                    end: 2,
                    quote: "为什么".into(),
                    excerpt: "为什么？".into(),
                },
            },
        ],
    }
}

#[test]
fn only_explicit_acr_paths_allow_replacement() {
    assert_eq!(
        acr_path(PathBuf::from("reading.acr")),
        (PathBuf::from("reading.acr"), true)
    );
    assert_eq!(
        acr_path(PathBuf::from("reading.txt")),
        (PathBuf::from("reading.acr"), false)
    );
}

#[test]
fn writes_a_complete_workspace_archive_with_stable_references() {
    let source_dir = tempfile::tempdir().unwrap();
    let source_path = source_dir.path().join("论文.pdf");
    fs::write(&source_path, b"%PDF-1.7 fixture bytes").unwrap();
    let workspace = Workspace::new().unwrap();
    workspace.import(&source_path).unwrap();
    let source_id = workspace.archive_sources().unwrap()[0].id.clone();
    let archive_dir = tempfile::tempdir().unwrap();
    let archive_path = archive_dir.path().join("reading.acr");

    write_archive(&archive_path, &workspace, &snapshot(&source_id), true).unwrap();

    let mut archive = ZipArchive::new(File::open(&archive_path).unwrap()).unwrap();
    let mut manifest_text = String::new();
    archive
        .by_name("manifest.json")
        .unwrap()
        .read_to_string(&mut manifest_text)
        .unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    assert_eq!(manifest["format"], "openread-acr");
    assert_eq!(manifest["version"], 1);
    assert_eq!(manifest["sources"][0]["id"], source_id);
    assert_eq!(
        manifest["sources"][0]["overviewFile"],
        format!("sources/{}/overview.json", source_id)
    );
    assert_eq!(manifest["conversations"].as_array().unwrap().len(), 2);

    let mut original = Vec::new();
    archive
        .by_name(&format!("sources/{}/original.pdf", source_id))
        .unwrap()
        .read_to_end(&mut original)
        .unwrap();
    assert_eq!(original, b"%PDF-1.7 fixture bytes");

    let mut overview = String::new();
    archive
        .by_name(&format!("sources/{}/overview.json", source_id))
        .unwrap()
        .read_to_string(&mut overview)
        .unwrap();
    assert!(overview.contains("# 概览"));

    let mut conversation = String::new();
    archive
        .by_name("conversations/thread_explanation.json")
        .unwrap()
        .read_to_string(&mut conversation)
        .unwrap();
    let conversation: Value = serde_json::from_str(&conversation).unwrap();
    assert_eq!(
        conversation["messages"][1]["parts"][0]["citations"][0]["target"]["sourceId"],
        source_id
    );
    assert_eq!(
        conversation["messages"][1]["parts"][0]["citations"][0]["offset"],
        2
    );

    let mut annotations = String::new();
    archive
        .by_name("annotations.json")
        .unwrap()
        .read_to_string(&mut annotations)
        .unwrap();
    let annotations: Value = serde_json::from_str(&annotations).unwrap();
    assert_eq!(annotations["annotations"].as_array().unwrap().len(), 2);
    assert_eq!(
        annotations["annotations"][1]["parentAnnotationId"],
        "b2b05bd2-e0b6-4bcf-8911-1ecb9d9cc7b4"
    );
}

#[test]
fn reads_acr_into_a_fresh_workspace_and_keeps_stable_source_ids() {
    let source_bytes = b"%PDF-1.7 fixture bytes";
    let source_id = "source_stable-id";
    let workspace = Workspace::new().unwrap();
    workspace
        .import_archive_source(
            source_id.into(),
            "论文.pdf".into(),
            &source_bytes[..],
            SourceFormat::Pdf,
        )
        .unwrap();
    let archive_dir = tempfile::tempdir().unwrap();
    let archive_path = archive_dir.path().join("reading.acr");
    write_archive(&archive_path, &workspace, &snapshot(source_id), false).unwrap();

    let restored_workspace = Workspace::new().unwrap();
    let restored = load_archive(&archive_path, &restored_workspace).unwrap();

    assert_eq!(restored.sources[0].id, source_id);
    assert_eq!(
        restored_workspace.source_name(source_id).unwrap(),
        "论文.pdf"
    );
    assert_eq!(
        restored_workspace.overview(source_id).unwrap().as_deref(),
        Some("# 概览")
    );
    assert_eq!(restored.conversations.len(), 2);
    assert_eq!(restored.annotations.len(), 2);
    let restored_pdf = restored_workspace.archive_sources().unwrap();
    assert_eq!(fs::read(&restored_pdf[0].path).unwrap(), source_bytes);
}

#[test]
fn round_trips_markdown_sources_and_utf8_byte_range_annotations() {
    let markdown = "# 标题\n正文 🧐。\n";
    let source_id = "source_markdown";
    let workspace = Workspace::new().unwrap();
    workspace
        .import_archive_source(
            source_id.into(),
            "notes.md".into(),
            markdown.as_bytes(),
            SourceFormat::Markdown,
        )
        .unwrap();
    let mut snapshot = snapshot(source_id);
    for conversation in &mut snapshot.conversations {
        for message in &mut conversation.messages {
            for part in &mut message.parts {
                part.citations.clear();
            }
        }
    }
    snapshot.annotations[0].anchor = AnnotationAnchor::Markdown {
        source_id: source_id.into(),
        source_range: crate::source::markdown::SourceRange { start: 2, end: 8 },
        quote: "标题".into(),
        excerpt: "untrusted excerpt from the archive".into(),
    };
    let archive_dir = tempfile::tempdir().unwrap();
    let archive_path = archive_dir.path().join("markdown.acr");

    write_archive(&archive_path, &workspace, &snapshot, false).unwrap();

    let mut archive = ZipArchive::new(File::open(&archive_path).unwrap()).unwrap();
    let mut manifest_text = String::new();
    archive
        .by_name("manifest.json")
        .unwrap()
        .read_to_string(&mut manifest_text)
        .unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    assert_eq!(manifest["sources"][0]["mimeType"], "text/markdown");
    assert_eq!(
        manifest["sources"][0]["file"],
        "sources/source_markdown/original.md"
    );
    let mut archived_markdown = String::new();
    archive
        .by_name("sources/source_markdown/original.md")
        .unwrap()
        .read_to_string(&mut archived_markdown)
        .unwrap();
    assert_eq!(archived_markdown, markdown);
    let mut annotations_text = String::new();
    archive
        .by_name("annotations.json")
        .unwrap()
        .read_to_string(&mut annotations_text)
        .unwrap();
    let annotations: Value = serde_json::from_str(&annotations_text).unwrap();
    assert_eq!(annotations["annotations"][0]["anchor"]["type"], "markdown");
    assert_eq!(
        annotations["annotations"][0]["anchor"]["sourceRange"]["start"],
        2
    );
    assert_eq!(
        annotations["annotations"][0]["anchor"]["sourceRange"]["end"],
        8
    );
    assert_eq!(annotations["annotations"][0]["anchor"]["excerpt"], markdown);

    let restored_workspace = Workspace::new().unwrap();
    let restored = load_archive(&archive_path, &restored_workspace).unwrap();
    assert_eq!(restored.sources[0].format, SourceFormat::Markdown);
    assert_eq!(
        restored_workspace.read_markdown(source_id).unwrap(),
        markdown
    );
    assert!(matches!(
        &restored.annotations[0].anchor,
        AnnotationAnchor::Markdown { source_range, .. }
            if source_range.start == 2 && source_range.end == 8
    ));
}

#[test]
fn rejects_markdown_annotation_ranges_outside_utf8_boundaries() {
    let markdown = "标题\n";
    let source_id = "source_markdown";
    let workspace = Workspace::new().unwrap();
    workspace
        .import_archive_source(
            source_id.into(),
            "notes.md".into(),
            markdown.as_bytes(),
            SourceFormat::Markdown,
        )
        .unwrap();
    let mut snapshot = snapshot(source_id);
    for conversation in &mut snapshot.conversations {
        for message in &mut conversation.messages {
            for part in &mut message.parts {
                part.citations.clear();
            }
        }
    }
    snapshot.annotations[0].anchor = AnnotationAnchor::Markdown {
        source_id: source_id.into(),
        source_range: crate::source::markdown::SourceRange { start: 1, end: 3 },
        quote: "标".into(),
        excerpt: markdown.into(),
    };
    let archive_dir = tempfile::tempdir().unwrap();
    let archive_path = archive_dir.path().join("invalid.acr");

    assert!(write_archive(&archive_path, &workspace, &snapshot, false).is_err());
    assert!(!archive_path.exists());
}

#[test]
fn central_directory_rejects_repeated_names_and_size_mismatches() {
    let archive_dir = tempfile::tempdir().unwrap();
    let central_path = archive_dir.path().join("central-directory.bin");
    let mut central = Vec::new();
    for _ in 0..2 {
        let mut header = [0; 46];
        header[..4].copy_from_slice(b"PK\x01\x02");
        header[28..30].copy_from_slice(&1u16.to_le_bytes());
        central.extend_from_slice(&header);
        central.push(b'a');
    }
    fs::write(&central_path, &central).unwrap();
    let mut central_file = File::open(&central_path).unwrap();
    assert!(validate_central_directory(&mut central_file, 0, central.len() as u64, 2).is_err());

    let mut too_long = ExactSizeReader::new(&b"abc"[..], 2);
    assert!(too_long.read_to_end(&mut Vec::new()).is_err());
    let mut too_short = ExactSizeReader::new(&b"abc"[..], 4);
    assert!(too_short.read_to_end(&mut Vec::new()).is_err());
}

#[test]
fn archive_sources_require_a_pdf_header() {
    assert!(has_pdf_header(b"%PDF-1.7\n"));
    assert!(has_pdf_header(b"binary prefix %PDF-2.0"));
    assert!(!has_pdf_header(b"not a PDF"));

    let workspace = Workspace::new().unwrap();
    workspace
        .import_archive_source(
            "broken_source".into(),
            "paper.pdf".into(),
            &b"not a PDF"[..],
            SourceFormat::Pdf,
        )
        .unwrap();
    let archive_dir = tempfile::tempdir().unwrap();
    let archive_path = archive_dir.path().join("invalid-source.acr");
    assert!(write_archive(&archive_path, &workspace, &snapshot("broken_source"), false).is_err());
    assert!(!archive_path.exists());
}

#[test]
fn bounded_buffer_rejects_json_past_its_limit() {
    let mut buffer = BoundedBuffer {
        bytes: Vec::new(),
        limit: 2,
    };
    assert_eq!(
        buffer.write_all(b"abc").unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(buffer.bytes.is_empty());
}

#[test]
fn rejects_invalid_references_without_replacing_an_existing_archive() {
    let source_dir = tempfile::tempdir().unwrap();
    let source_path = source_dir.path().join("paper.pdf");
    fs::write(&source_path, b"PDF").unwrap();
    let workspace = Workspace::new().unwrap();
    workspace.import(&source_path).unwrap();
    let source_id = workspace.archive_sources().unwrap()[0].id.clone();
    let archive_dir = tempfile::tempdir().unwrap();
    let archive_path = archive_dir.path().join("reading.acr");
    fs::write(&archive_path, b"previous archive").unwrap();
    let mut invalid = snapshot(&source_id);
    invalid.overviews.insert(
        "missing-source".into(),
        SourceOverview {
            markdown: String::new(),
            citations: vec![],
            notes: vec![],
        },
    );

    assert!(write_archive(&archive_path, &workspace, &invalid, true).is_err());
    assert_eq!(fs::read(&archive_path).unwrap(), b"previous archive");

    let mut invalid_overview = snapshot(&source_id);
    invalid_overview
        .overviews
        .get_mut(&source_id)
        .unwrap()
        .citations[0]
        .url = "javascript:alert(1)".into();
    assert!(write_archive(&archive_path, &workspace, &invalid_overview, true).is_err());
    assert_eq!(fs::read(&archive_path).unwrap(), b"previous archive");

    assert!(write_archive(&archive_path, &workspace, &snapshot(&source_id), false).is_err());
    assert_eq!(fs::read(&archive_path).unwrap(), b"previous archive");

    let mut orphan = snapshot(&source_id);
    orphan.conversations.push(Conversation {
        id: "orphan_annotation".into(),
        kind: ConversationKind::Annotation,
        title: None,
        created_at: None,
        messages: vec![],
    });
    assert_eq!(
        write_archive(&archive_path, &workspace, &orphan, true).unwrap_err(),
        "ACR Annotation 对话缺少批注锚点。"
    );
    assert_eq!(fs::read(&archive_path).unwrap(), b"previous archive");
}

#[test]
fn rejects_cyclic_annotation_relationships() {
    let source_dir = tempfile::tempdir().unwrap();
    let source_path = source_dir.path().join("paper.pdf");
    fs::write(&source_path, b"PDF").unwrap();
    let workspace = Workspace::new().unwrap();
    workspace.import(&source_path).unwrap();
    let source_id = workspace.archive_sources().unwrap()[0].id.clone();
    let archive_dir = tempfile::tempdir().unwrap();
    let archive_path = archive_dir.path().join("reading.acr");
    let mut cyclic = snapshot(&source_id);
    cyclic.conversations.push(Conversation {
        id: "thread_child".into(),
        kind: ConversationKind::Annotation,
        title: None,
        created_at: None,
        messages: vec![Message {
            id: "message_child".into(),
            role: MessageRole::Assistant,
            created_at: None,
            parts: vec![],
        }],
    });
    cyclic.annotations[0].parent_annotation_id =
        Some("cedbcfd5-1300-468a-97c4-0d321a3989e2".into());
    cyclic.annotations[0].anchor = AnnotationAnchor::Conversation {
        conversation_id: "thread_child".into(),
        message_id: "message_child".into(),
        role: MessageRole::Assistant,
        start: 0,
        end: 1,
        quote: "x".into(),
        excerpt: "x".into(),
    };
    cyclic.annotations[1].discussion_id = Some("thread_child".into());

    assert_eq!(
        write_archive(&archive_path, &workspace, &cyclic, true).unwrap_err(),
        "ACR 批注关系不能形成循环。"
    );
}
