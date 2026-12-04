use super::*;

#[test]
fn imports_same_name_pdfs_as_separate_copies_and_preserves_originals() {
    let first_dir = tempfile::tempdir().unwrap();
    let second_dir = tempfile::tempdir().unwrap();
    let first = first_dir.path().join("paper.PDF");
    let second = second_dir.path().join("paper.PDF");
    fs::write(&first, b"%PDF-1.7 first").unwrap();
    fs::write(&second, b"%PDF-1.7 second").unwrap();
    let workspace = Workspace::new().unwrap();
    let a = workspace.import(&first).unwrap();
    let b = workspace.import(&second).unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(a.name, b.name);
    assert_eq!(workspace.source_name(&a.id).unwrap(), "paper.PDF");
    let copy = workspace
        .archive_sources()
        .unwrap()
        .into_iter()
        .find(|source| source.id == a.id)
        .unwrap()
        .path;
    assert_eq!(fs::read(&copy).unwrap(), b"%PDF-1.7 first");
    workspace.remove(&a.id).unwrap();
    assert!(workspace.source_name(&a.id).is_err());
    assert!(!copy.exists());
    let remaining = workspace.archive_sources().unwrap();
    assert!(remaining.iter().any(|source| source.id == b.id));
    assert!(remaining[0].path.exists());
    workspace.cleanup();
    assert!(!workspace.root.path().exists());
    assert_eq!(fs::read(&first).unwrap(), b"%PDF-1.7 first");
    assert_eq!(fs::read(&second).unwrap(), b"%PDF-1.7 second");
}

#[test]
fn acr_source_ids_keep_case_sensitive_identity_on_the_local_filesystem() {
    let workspace = Workspace::new().unwrap();
    workspace
        .import_archive_source(
            "Source".into(),
            "upper.pdf".into(),
            &b"upper"[..],
            SourceFormat::Pdf,
        )
        .unwrap();
    workspace
        .import_archive_source(
            "source".into(),
            "lower.pdf".into(),
            &b"lower"[..],
            SourceFormat::Pdf,
        )
        .unwrap();

    assert_eq!(workspace.source_name("Source").unwrap(), "upper.pdf");
    assert_eq!(workspace.source_name("source").unwrap(), "lower.pdf");
    let files = workspace.archive_sources().unwrap();
    assert_eq!(files.len(), 2);
    assert_ne!(files[0].path, files[1].path);
}

#[test]
fn imports_and_reads_utf8_markdown_sources() {
    let dir = tempfile::tempdir().unwrap();
    let markdown_path = dir.path().join("notes.markdown");
    let markdown = "# 标题\n\n正文 🧐。\n";
    fs::write(&markdown_path, markdown.as_bytes()).unwrap();
    let workspace = Workspace::new().unwrap();

    let source = workspace.import(&markdown_path).unwrap();

    assert_eq!(source.format, SourceFormat::Markdown);
    assert_eq!(workspace.read_markdown(&source.id).unwrap(), markdown);
    let archived = workspace.archive_sources().unwrap();
    assert_eq!(archived[0].format, SourceFormat::Markdown);
    assert_eq!(fs::read(&archived[0].path).unwrap(), markdown.as_bytes());
}

#[test]
fn rejects_invalid_utf8_markdown_sources() {
    let dir = tempfile::tempdir().unwrap();
    let markdown_path = dir.path().join("broken.md");
    fs::write(&markdown_path, [0xff, 0xfe]).unwrap();
    let workspace = Workspace::new().unwrap();

    assert!(workspace.import(&markdown_path).is_err());
    assert!(workspace.archive_sources().unwrap().is_empty());
}

#[test]
fn markdown_annotation_excerpt_is_bounded_and_checks_utf8_boundaries() {
    let before = "前".repeat(160);
    let after = "后".repeat(160);
    let markdown = format!("{before}🙂{after}");
    let range = markdown::SourceRange {
        start: before.len(),
        end: before.len() + "🙂".len(),
    };

    let excerpt = markdown::excerpt(&markdown, range).unwrap();

    assert_eq!(excerpt.chars().count(), 301);
    assert!(excerpt.starts_with(&"前".repeat(150)));
    assert!(excerpt.ends_with(&"后".repeat(150)));
    assert!(markdown::excerpt(
        &markdown,
        markdown::SourceRange {
            start: range.start + 1,
            end: range.end,
        }
    )
    .is_err());
}

#[test]
fn markdown_annotation_excerpt_caps_very_large_selections() {
    let before = "前".repeat(10);
    let selected = "🧐".repeat(5_000);
    let after = "后".repeat(10);
    let markdown = format!("{before}{selected}{after}");
    let excerpt = markdown::excerpt(
        &markdown,
        markdown::SourceRange {
            start: before.len(),
            end: before.len() + selected.len(),
        },
    )
    .unwrap();

    assert!(excerpt.chars().count() < 4_400);
    assert!(excerpt.starts_with(&format!("{before}{}", "🧐".repeat(2_000))));
    assert!(excerpt.contains("…[中间选区已省略]…"));
    assert!(excerpt.ends_with(&format!("{}{}", "🧐".repeat(2_000), after)));
}

#[test]
fn rejects_unsupported_extensions_and_missing_files() {
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().join("notes.txt");
    fs::write(&text, b"%PDF-1.7").unwrap();
    let workspace = Workspace::new().unwrap();
    assert!(workspace.import(&text).is_err());
    assert!(workspace.import(&dir.path().join("missing.pdf")).is_err());
    assert_eq!(fs::read_dir(workspace.root.path()).unwrap().count(), 0);
}

#[test]
fn overview_is_scoped_to_workspace_and_removed_with_source() {
    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("overview.pdf");
    fs::write(&pdf, b"%PDF-1.7").unwrap();
    let workspace = Workspace::new().unwrap();
    let source = workspace.import(&pdf).unwrap();
    let id = source.id.as_str();
    assert_eq!(workspace.overview(id).unwrap(), None);
    assert!(workspace.list_sources().unwrap().is_empty());
    workspace.set_overview(id, "# Paper".into()).unwrap();
    assert_eq!(workspace.overview(id).unwrap().as_deref(), Some("# Paper"));
    let listed = workspace.list_sources().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, source.id);
    workspace.remove(id).unwrap();
    assert!(workspace.overview(id).is_err());
    assert!(workspace.list_sources().unwrap().is_empty());
}
