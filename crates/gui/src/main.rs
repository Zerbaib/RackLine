//! Rackline en interface graphique (Tauri + xterm.js).
//!
//! Ce fichier ne fait que relier les commandes Tauri à `api` : toute la
//! logique (et ses tests) est dans `api.rs`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;

use api::{GuiState, HostForm, Settings, SetupForm};
use rackline_core::config::Config;
use rackline_core::model::Id;
use tauri::{Emitter, State};

type R<T> = Result<T, String>;

fn e(err: rackline_core::Error) -> String {
    err.to_string()
}

#[tauri::command]
async fn status(s: State<'_, GuiState>) -> R<api::Status> {
    Ok(s.status().await)
}

#[tauri::command]
async fn link(s: State<'_, GuiState>) -> R<api::LinkView> {
    s.link().await.map_err(e)
}

#[tauri::command]
async fn link_retry(s: State<'_, GuiState>) -> R<api::LinkView> {
    s.link_retry().await.map_err(e)
}

#[tauri::command]
async fn poste(s: State<'_, GuiState>) -> R<rackline_core::poste::Snapshot> {
    s.poste().await.map_err(e)
}

/// Sortie des sessions SSH : événements `ssh-data` et `ssh-closed`.
struct TauriSink(tauri::AppHandle);

#[derive(Clone, serde::Serialize)]
struct SshData {
    id: u32,
    data: Vec<u8>,
}

#[derive(Clone, serde::Serialize)]
struct SshClosed {
    id: u32,
    reason: String,
}

impl api::SessionSink for TauriSink {
    fn data(&self, id: u32, data: Vec<u8>) {
        let _ = self.0.emit("ssh-data", SshData { id, data });
    }

    fn closed(&self, id: u32, reason: String) {
        let _ = self.0.emit("ssh-closed", SshClosed { id, reason });
    }
}

#[tauri::command]
async fn ssh_open(
    app: tauri::AppHandle,
    s: State<'_, GuiState>,
    host_id: Id,
    cols: u16,
    rows: u16,
) -> R<api::Opened> {
    let sink = std::sync::Arc::new(TauriSink(app));
    s.ssh_open(host_id, cols, rows, sink).await.map_err(e)
}

#[tauri::command]
fn ssh_write(s: State<'_, GuiState>, id: u32, data: String) -> R<()> {
    s.ssh_write(id, data.as_bytes()).map_err(e)
}

#[tauri::command]
fn ssh_resize(s: State<'_, GuiState>, id: u32, cols: u16, rows: u16) -> R<()> {
    s.ssh_resize(id, cols, rows).map_err(e)
}

#[tauri::command]
fn ssh_close(s: State<'_, GuiState>, id: u32) {
    s.ssh_close(id);
}

#[tauri::command]
async fn host_metrics(
    s: State<'_, GuiState>,
    host_id: Id,
) -> R<rackline_core::metrics::RemoteMetrics> {
    s.host_metrics(host_id).await.map_err(e)
}

#[tauri::command]
async fn forget_host_keys(s: State<'_, GuiState>, host_id: Id) -> R<()> {
    s.forget_host_keys(host_id).await.map_err(e)
}

#[tauri::command]
fn batch_needs_confirmation(s: State<'_, GuiState>, command: String) -> bool {
    s.batch_needs_confirmation(&command)
}

#[tauri::command]
async fn batch_start(
    s: State<'_, GuiState>,
    host_ids: Vec<Id>,
    command: String,
    parallel: usize,
    timeout: u64,
) -> R<u32> {
    s.batch_start(&host_ids, &command, parallel, timeout)
        .await
        .map_err(e)
}

#[tauri::command]
fn batch_state(s: State<'_, GuiState>, id: u32, selected: Option<Id>) -> R<api::BatchView> {
    s.batch_state(id, selected).map_err(e)
}

#[tauri::command]
async fn batch_rerun(s: State<'_, GuiState>, id: u32) -> R<u32> {
    s.batch_rerun(id).await.map_err(e)
}

#[tauri::command]
fn batch_save(s: State<'_, GuiState>, id: u32) -> R<String> {
    s.batch_save(id).map_err(e)
}

#[tauri::command]
fn batch_close(s: State<'_, GuiState>, id: u32) {
    s.batch_close(id)
}

#[tauri::command]
async fn sftp_open(s: State<'_, GuiState>, host_id: Id) -> R<api::SftpOpened> {
    s.sftp_open(host_id).await.map_err(e)
}

#[tauri::command]
async fn sftp_list(
    s: State<'_, GuiState>,
    id: u32,
    path: String,
) -> R<Vec<rackline_core::sftp::Entry>> {
    s.sftp_list(id, &path).await.map_err(e)
}

#[tauri::command]
async fn sftp_download(s: State<'_, GuiState>, id: u32, path: String) -> R<String> {
    s.sftp_download(id, &path).await.map_err(e)
}

#[tauri::command]
async fn sftp_upload(
    s: State<'_, GuiState>,
    id: u32,
    dir: String,
    name: String,
    data: Vec<u8>,
) -> R<()> {
    s.sftp_upload(id, &dir, &name, &data).await.map_err(e)
}

#[tauri::command]
async fn sftp_mkdir(s: State<'_, GuiState>, id: u32, path: String) -> R<()> {
    s.sftp_mkdir(id, &path).await.map_err(e)
}

#[tauri::command]
async fn sftp_rename(s: State<'_, GuiState>, id: u32, from: String, to: String) -> R<()> {
    s.sftp_rename(id, &from, &to).await.map_err(e)
}

#[tauri::command]
async fn sftp_remove(s: State<'_, GuiState>, id: u32, path: String, is_dir: bool) -> R<()> {
    s.sftp_remove(id, &path, is_dir).await.map_err(e)
}

#[tauri::command]
async fn sftp_close(s: State<'_, GuiState>, id: u32) -> R<()> {
    s.sftp_close(id).await;
    Ok(())
}

#[tauri::command]
async fn import_hosts(
    s: State<'_, GuiState>,
    source: String,
    path: String,
    category_id: Option<Id>,
) -> R<rackline_core::import::Report> {
    s.import_hosts(&source, &path, category_id).await.map_err(e)
}

#[tauri::command]
async fn backup_info(s: State<'_, GuiState>) -> R<api::BackupInfo> {
    s.backup_info().await.map_err(e)
}

#[tauri::command]
async fn backup_export(
    s: State<'_, GuiState>,
    path: String,
    contents: rackline_core::backup::Contents,
    password: String,
) -> R<String> {
    let password = zeroize::Zeroizing::new(password);
    s.backup_export(&path, contents, &password).await.map_err(e)
}

#[tauri::command]
async fn backup_inspect(
    s: State<'_, GuiState>,
    path: String,
    password: String,
    mode: rackline_core::backup::Mode,
) -> R<api::BackupPreview> {
    let password = zeroize::Zeroizing::new(password);
    s.backup_inspect(&path, &password, mode).await.map_err(e)
}

#[tauri::command]
async fn backup_restore(
    s: State<'_, GuiState>,
    path: String,
    password: String,
    mode: rackline_core::backup::Mode,
) -> R<String> {
    let password = zeroize::Zeroizing::new(password);
    s.backup_restore(&path, &password, mode).await.map_err(e)
}

#[tauri::command]
async fn setup_test(s: State<'_, GuiState>, form: SetupForm) -> R<String> {
    s.setup_test(form).await.map_err(e)
}

/// Nouvelle paire de clés WireGuard : (privée, publique).
#[tauri::command]
fn wg_generate() -> R<(String, String)> {
    let (private, public) = rackline_core::tunnel::generate_keypair().map_err(e)?;
    Ok((private.to_string(), public))
}

/// Réglages du tunnel lus dans un fichier WireGuard standard (`.conf`).
#[tauri::command]
fn wg_parse_conf(text: String) -> R<rackline_core::config::TunnelInput> {
    rackline_core::config::TunnelInput::from_wg_conf(&text).map_err(e)
}

#[tauri::command]
async fn local_tunnel(s: State<'_, GuiState>, password: String) -> R<api::LocalTunnel> {
    s.local_tunnel(&password).await.map_err(e)
}

#[tauri::command]
async fn save_local_tunnel(
    s: State<'_, GuiState>,
    password: String,
    tunnel: rackline_core::config::TunnelInput,
) -> R<()> {
    s.save_local_tunnel(&password, tunnel).await.map_err(e)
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
async fn status_page(s: State<'_, GuiState>) -> R<api::StatusPageView> {
    s.status_page().await.map_err(e)
}

#[tauri::command]
async fn save_status_page(
    s: State<'_, GuiState>,
    settings: rackline_core::statut::Settings,
    hosts: Vec<api::PublicHostView>,
) -> R<()> {
    s.save_status_page(settings, hosts).await.map_err(e)
}

#[tauri::command]
async fn save_probe(
    s: State<'_, GuiState>,
    id: Option<Id>,
    probe: rackline_core::statut::NewProbe,
) -> R<rackline_core::statut::Probe> {
    s.save_probe(id, probe).await.map_err(e)
}

#[tauri::command]
async fn delete_probe(s: State<'_, GuiState>, id: Id) -> R<()> {
    s.delete_probe(id).await.map_err(e)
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
            setup_test,
            wg_generate,
            wg_parse_conf,
            local_tunnel,
            save_local_tunnel,
            link,
            link_retry,
            backup_info,
            backup_export,
            backup_inspect,
            backup_restore,
            status,
            poste,
            ssh_open,
            ssh_write,
            ssh_resize,
            ssh_close,
            forget_host_keys,
            host_metrics,
            batch_needs_confirmation,
            batch_start,
            batch_state,
            batch_rerun,
            batch_save,
            batch_close,
            sftp_open,
            sftp_list,
            sftp_download,
            sftp_upload,
            sftp_mkdir,
            sftp_rename,
            sftp_remove,
            sftp_close,
            import_hosts,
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
            status_page,
            save_status_page,
            save_probe,
            delete_probe,
            settings,
            save_settings,
        ])
        .run(tauri::generate_context!())
        .expect("lancement de Rackline");
}
