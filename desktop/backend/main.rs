#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod acr;
mod agent;
#[path = "ai-verification/mod.rs"]
mod ai_verification;
mod providers;
mod source;

use std::path::PathBuf;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
fn open_external_url(app: AppHandle, url: String) -> Result<(), String> {
    let url = url::Url::parse(&url).map_err(|_| "外部链接无效。")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("仅支持打开 HTTP 或 HTTPS 外部链接。".into());
    }
    app.opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|_| "无法打开外部链接。".into())
}

fn startup_acr_path() -> Option<PathBuf> {
    let mut args = std::env::args_os().skip(1);
    while let Some(argument) = args.next() {
        if argument == "--open-acr" {
            return args.next().map(PathBuf::from);
        }
    }
    None
}

fn main() {
    let acr_path = startup_acr_path();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(move |app| {
            app.manage(providers::Store::new(
                app.path().app_local_data_dir()?.join("providers.json"),
            ));
            let mut workspace = source::Workspace::new()?;
            let startup_archive = match acr_path.as_deref() {
                Some(path) => acr::load_archive(path, &workspace).map(Some),
                None => Ok(None),
            };
            if startup_archive.is_err() {
                workspace.cleanup();
                workspace = source::Workspace::new()?;
            }
            app.manage(workspace);
            app.manage(source::pdf::ParserBridge::default());
            app.manage(ai_verification::ChatGptService::new(
                app.path().app_local_data_dir()?.join("chatgpt"),
            ));
            let agent = agent::initialize(app.handle().clone()).map_err(std::io::Error::other)?;
            if let Ok(Some(archive)) = &startup_archive {
                agent::restore_acr_threads(app.handle(), &agent, archive)
                    .map_err(std::io::Error::other)?;
            }
            app.manage(agent);
            app.manage(acr::StartupArchive::new(startup_archive));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            providers::list_providers,
            providers::save_provider,
            providers::delete_provider,
            source::import_sources,
            source::read_markdown_source,
            source::remove_source,
            acr::export_acr,
            acr::open_acr,
            acr::get_startup_acr,
            source::pdf::pdf_file_size,
            source::pdf::pdf_read_range,
            source::pdf::pdf_connect_parser,
            source::pdf::pdf_resolve_parse,
            source::pdf::pdf_read_document,
            source::pdf::pdf_read_page,
            ai_verification::chatgpt::chatgpt_account_status,
            ai_verification::chatgpt::chatgpt_sign_in,
            ai_verification::chatgpt::chatgpt_cancel_sign_in,
            ai_verification::chatgpt::chatgpt_sign_out,
            agent::get_chatkit_connection,
            agent::list_chat_models,
            agent::refresh_chatgpt_model_catalog,
            agent::initial::initialize_source,
            agent::initial::cancel_source_initialization,
            open_external_url
        ])
        .build(tauri::generate_context!())
        .expect("OpenRead could not start")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                app.state::<source::Workspace>().cleanup();
            }
        });
}
