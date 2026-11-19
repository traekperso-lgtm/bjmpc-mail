//! Couche Tauri : expose le moteur à l'interface (commandes + événements).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bjmpc_mail_core::store::{Contact, Draft, Event};
use bjmpc_mail_core::{Account, AccountView, Engine, FolderInfo, ListQuery, MessageDetail, MessageSummary, Outgoing, Settings, SyncProgress};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;

type Eng<'a> = State<'a, Arc<Engine>>;
type Res<T> = Result<T, String>;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

/// Exécute un travail bloquant (réseau, disque) hors du fil de l'interface.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?.map_err(err)
}

#[derive(Serialize)]
struct AppState {
    settings: Settings,
    accounts: Vec<AccountView>,
    version: String,
    syncing: bool,
}

#[tauri::command]
fn get_state(engine: Eng, app: AppHandle) -> AppState {
    AppState {
        settings: engine.settings(),
        accounts: engine.accounts(),
        version: app.package_info().version.to_string(),
        syncing: engine.is_syncing(),
    }
}

#[tauri::command]
fn folders(engine: Eng, account_id: String) -> Res<Vec<FolderInfo>> {
    engine.archive().folders(&account_id).map_err(err)
}

#[tauri::command]
fn unread_inbox(engine: Eng) -> Res<i64> {
    engine.archive().count_unread_inbox().map_err(err)
}

#[tauri::command]
fn list_messages(engine: Eng, query: ListQuery) -> Res<Vec<MessageSummary>> {
    engine.list_messages(&query).map_err(err)
}

#[tauri::command]
fn get_message(engine: Eng, id: i64) -> Res<MessageDetail> {
    engine.message(id).map_err(err)
}

#[tauri::command]
async fn set_seen(engine: Eng<'_>, id: i64, seen: bool) -> Res<()> {
    let e = engine.inner().clone();
    blocking(move || e.set_seen(id, seen)).await
}

#[tauri::command]
async fn delete_message(engine: Eng<'_>, id: i64) -> Res<()> {
    let e = engine.inner().clone();
    blocking(move || e.delete_message(id)).await
}

#[tauri::command]
fn restore_message(engine: Eng, id: i64) -> Res<()> {
    engine.restore_message(id).map_err(err)
}

#[tauri::command]
fn save_attachment(engine: Eng, id: i64, index: usize, dest: PathBuf) -> Res<()> {
    engine.save_attachment(id, index, &dest).map_err(err)
}

#[tauri::command]
fn open_attachment(engine: Eng, app: AppHandle, id: i64, index: usize) -> Res<()> {
    let path = engine.attachment_to_temp(id, index).map_err(err)?;
    app.opener().open_path(path.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
fn open_url(app: AppHandle, url: String) -> Res<()> {
    if !(url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:")) {
        return Err("lien non pris en charge".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
fn open_archive_folder(engine: Eng, app: AppHandle) -> Res<()> {
    let dir = engine.archive().root().to_path_buf();
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
fn reveal_message_file(engine: Eng, app: AppHandle, id: i64) -> Res<()> {
    let (_, _, _, path) = engine.archive().locate(id).map_err(err)?;
    app.opener().reveal_item_in_dir(path).map_err(|e| e.to_string())
}

#[tauri::command]
async fn send(engine: Eng<'_>, outgoing: Outgoing) -> Res<()> {
    let e = engine.inner().clone();
    blocking(move || e.send(&outgoing)).await
}

#[tauri::command]
async fn add_password_account(engine: Eng<'_>, account: Account, password: String, test: bool) -> Res<Account> {
    let e = engine.inner().clone();
    blocking(move || e.add_password_account(account, &password, test)).await
}

#[tauri::command]
async fn add_oauth_account(engine: Eng<'_>, app: AppHandle, provider: String, login_hint: String, display_name: String) -> Res<Account> {
    let e = engine.inner().clone();
    blocking(move || {
        e.add_oauth_account(&provider, &login_hint, &display_name, &|url| {
            app.opener().open_url(url, None::<&str>).map_err(|x| anyhow::anyhow!("ouverture du navigateur impossible : {x}"))
        })
    })
    .await
}

#[tauri::command]
fn update_account(engine: Eng, account: Account, password: Option<String>) -> Res<()> {
    engine.update_account(account, password.as_deref()).map_err(err)
}

#[tauri::command]
fn remove_account(engine: Eng, id: String, delete_local: bool) -> Res<()> {
    engine.remove_account(&id, delete_local).map_err(err)
}

#[tauri::command]
fn update_settings(engine: Eng, settings: Settings) -> Res<()> {
    engine.update_settings(settings).map_err(err)
}

/// Lance la synchronisation en arrière-plan ; l'avancement arrive par l'événement « sync-progress ».
#[tauri::command]
fn sync_now(engine: Eng, app: AppHandle, account_id: Option<String>) {
    let e = engine.inner().clone();
    std::thread::spawn(move || run_sync(&e, &app, account_id));
}

fn run_sync(e: &Engine, app: &AppHandle, account_id: Option<String>) {
    let emit = |p: SyncProgress| {
        let _ = app.emit("sync-progress", p);
    };
    match account_id {
        Some(id) => {
            let _ = e.sync_account(&id, &emit);
        }
        None => {
            e.sync_all(&emit);
        }
    }
    let _ = app.emit("sync-finished", ());
}

#[tauri::command]
fn events(engine: Eng, from: i64, to: i64) -> Res<Vec<Event>> {
    engine.archive().events(from, to).map_err(err)
}

#[tauri::command]
fn contacts(engine: Eng, search: String) -> Res<Vec<Contact>> {
    engine.archive().contacts(&search).map_err(err)
}

#[tauri::command]
fn save_draft(engine: Eng, id: Option<i64>, data: serde_json::Value) -> Res<i64> {
    engine.archive().save_draft(id, &data).map_err(err)
}

#[tauri::command]
fn drafts(engine: Eng) -> Res<Vec<Draft>> {
    engine.archive().drafts().map_err(err)
}

#[tauri::command]
fn delete_draft(engine: Eng, id: i64) -> Res<()> {
    engine.archive().delete_draft(id).map_err(err)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let engine = match Engine::open_default() {
        Ok(e) => Arc::new(e),
        Err(e) => {
            eprintln!("BJMPC Mail ne peut pas démarrer : {e:#}");
            std::process::exit(1);
        }
    };
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(engine.clone())
        .setup(move |app| {
            // Synchronisation automatique : au démarrage puis selon l'intervalle choisi.
            let handle = app.handle().clone();
            let e = engine.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(2));
                let mut waited = u64::MAX;
                loop {
                    let interval = e.settings().sync_interval_min as u64 * 60;
                    if interval > 0 && waited >= interval && !e.is_syncing() && !e.accounts().is_empty() {
                        run_sync(&e, &handle, None);
                        waited = 0;
                    }
                    std::thread::sleep(Duration::from_secs(15));
                    waited = waited.saturating_add(15);
                }
            });
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_title("BJMPC Mail");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            folders,
            unread_inbox,
            list_messages,
            get_message,
            set_seen,
            delete_message,
            restore_message,
            save_attachment,
            open_attachment,
            open_url,
            open_archive_folder,
            reveal_message_file,
            send,
            add_password_account,
            add_oauth_account,
            update_account,
            remove_account,
            update_settings,
            sync_now,
            events,
            contacts,
            save_draft,
            drafts,
            delete_draft
        ])
        .run(tauri::generate_context!())
        .expect("erreur au lancement de BJMPC Mail");
}
