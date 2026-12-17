//! Rackline en interface graphique (Tauri + xterm.js).
//!
//! Ce fichier ne fait que relier les commandes Tauri à `api` : toute la
//! logique (et ses tests) est dans `api.rs`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;

use api::{GuiState, HostForm, Settings, SetupForm};
use rackline_core::config::Config;
use rackline_core::model::Id;
use tauri::State;

type R<T> = Result<T, String>;

fn e(err: rackline_core::Error) -> String {
    err.to_string()
}

#[tauri::command]
async fn status(s: State<'_, GuiState>) -> R<api::Status> {
    Ok(s.status().await)
}

#[tauri::command]
async fn poste(s: State<'_, GuiState>) -> R<rackline_core::poste::Snapshot> {
    s.poste().await.map_err(e)
}

#[tauri::command]
async fn setup(s: State<'_, GuiState>, form: SetupForm) -> R<()> {
    s.setup(form).await.map_err(e)
}

#[tauri::command]
async fn unlock(s: State<'_, GuiState>, password: String) -> R<()> {
    s.unlock(&password).await.map_err(e)
}

#[tauri::command]
async fn lock(s: State<'_, GuiState>) -> R<()> {
    s.lock().await;
    Ok(())
}

#[tauri::command]
async fn tree(s: State<'_, GuiState>) -> R<rackline_core::tree::Tree> {
    s.tree().await.map_err(e)
}

#[tauri::command]
async fn host_detail(s: State<'_, GuiState>, id: Id) -> R<api::HostDetail> {
    s.host_detail(id).await.map_err(e)
}

#[tauri::command]
async fn save_host(s: State<'_, GuiState>, form: HostForm) -> R<rackline_core::model::Host> {
    s.save_host(form).await.map_err(e)
}

#[tauri::command]
async fn delete_host(s: State<'_, GuiState>, id: Id) -> R<()> {
    s.delete_host(id).await.map_err(e)
}

#[tauri::command]
async fn move_host(s: State<'_, GuiState>, id: Id, category_id: Option<Id>) -> R<()> {
    s.move_host(id, category_id).await.map_err(e)
}

#[tauri::command]
async fn create_category(s: State<'_, GuiState>, parent_id: Option<Id>, name: String) -> R<Id> {
    s.create_category(parent_id, &name).await.map_err(e)
}

#[tauri::command]
async fn update_category(
    s: State<'_, GuiState>,
    id: Id,
    name: String,
    parent_id: Option<Id>,
) -> R<()> {
    s.update_category(id, &name, parent_id).await.map_err(e)
}

#[tauri::command]
async fn shift_category(s: State<'_, GuiState>, id: Id, delta: i32) -> R<()> {
    s.shift_category(id, delta).await.map_err(e)
}

#[tauri::command]
async fn delete_category(s: State<'_, GuiState>, id: Id) -> R<()> {
    s.delete_category(id).await.map_err(e)
}

#[tauri::command]
async fn vault(s: State<'_, GuiState>) -> R<api::VaultView> {
    s.vault().await.map_err(e)
}

#[tauri::command]
async fn add_credential(
    s: State<'_, GuiState>,
    name: String,
    username: String,
    password: String,
) -> R<Id> {
    let password = zeroize::Zeroizing::new(password);
    s.add_credential(&name, &username, &password)
        .await
        .map_err(e)
}

#[tauri::command]
async fn import_key(
    s: State<'_, GuiState>,
    name: String,
    private_key: String,
    public_key: String,
) -> R<Id> {
    let private_key = zeroize::Zeroizing::new(private_key);
    s.import_key(&name, &private_key, &public_key)
        .await
        .map_err(e)
}

#[tauri::command]
async fn delete_credential(s: State<'_, GuiState>, id: Id) -> R<()> {
    s.delete_credential(id).await.map_err(e)
}

#[tauri::command]
async fn delete_key(s: State<'_, GuiState>, id: Id) -> R<()> {
    s.delete_key(id).await.map_err(e)
}

#[tauri::command]
async fn settings(s: State<'_, GuiState>) -> R<Settings> {
    s.settings().await.map_err(e)
}

#[tauri::command]
async fn save_settings(s: State<'_, GuiState>, settings: Settings) -> R<()> {
    s.save_settings(settings).await.map_err(e)
}

fn main() {
    let path = std::env::var_os("RACKLINE_CONFIG")
        .map(Into::into)
        .unwrap_or_else(Config::default_path);
    tauri::Builder::default()
        .manage(GuiState::new(path))
        .invoke_handler(tauri::generate_handler![
            status,
            poste,
            setup,
            unlock,
            lock,
            tree,
            host_detail,
            save_host,
            delete_host,
            move_host,
            create_category,
            update_category,
            shift_category,
            delete_category,
            vault,
            add_credential,
            import_key,
            delete_credential,
            delete_key,
            settings,
            save_settings,
        ])
        .run(tauri::generate_context!())
        .expect("lancement de Rackline");
}
