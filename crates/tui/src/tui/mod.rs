//! Interface terminal (`rackline tui`).
//!
//! Même découpage que la GUI : arbre des hôtes à gauche, onglets et fiche
//! de l'hôte à droite, barre d'état en bas.

mod app;
mod backup;
mod batch;
mod files;
mod pagestatut;
mod sites;
pub mod status;
mod term;
mod ui;

#[cfg(test)]
mod tests;

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Result;
use rackline_core::Error;
use rackline_core::config::{Config, TunnelInput};
use rackline_core::workspace::{Monture, Workspace};
use ratatui::Terminal;
use ratatui::backend::Backend;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use zeroize::Zeroizing;

use app::{App, Confirm, Field, Form, FormKind, Item, Mode, VaultEntry};

/// Source d'événements clavier : le vrai terminal, ou un script en test.
pub trait Events {
    /// Prochain événement, ou `None` si rien n'arrive avant `timeout`.
    fn next(&mut self, timeout: Duration) -> Result<Option<Event>>;
}

/// Événements du terminal (crossterm).
struct TerminalEvents;

impl Events for TerminalEvents {
    fn next(&mut self, timeout: Duration) -> Result<Option<Event>> {
        Ok(if event::poll(timeout)? {
            Some(event::read()?)
        } else {
            None
        })
    }
}

/// Attente sans délai pour les écrans de saisie.
const FOREVER: Duration = Duration::from_secs(3600);

/// Lance la TUI.
pub async fn run(path: &Path) -> Result<()> {
    let mut terminal = ratatui::init();
    let res = main_loop(&mut terminal, path, &mut TerminalEvents).await;
    ratatui::restore();
    res
}

/// Lance `rl status`. Entrée sur un hôte ouvre la TUI complète dessus.
pub async fn run_status(path: &Path) -> Result<()> {
    let mut terminal = ratatui::init();
    let res = status_then_tui(&mut terminal, path, &mut TerminalEvents).await;
    ratatui::restore();
    res
}

async fn status_then_tui<B: Backend>(
    terminal: &mut Terminal<B>,
    path: &Path,
    events: &mut impl Events,
) -> Result<()> {
    match status::status_loop(terminal, path, events).await? {
        Some((ws, host)) => tui_loop(terminal, path, events, Some(ws), Some(host)).await,
        None => Ok(()),
    }
}

async fn main_loop<B: Backend>(
    terminal: &mut Terminal<B>,
    path: &Path,
    events: &mut impl Events,
) -> Result<()> {
    // Premier lancement : assistant de configuration.
    let ws = if path.exists() {
        None
    } else {
        match setup_screen(terminal, path, events).await? {
            Some(w) => Some(w),
            None => return Ok(()),
        }
    };
    tui_loop(terminal, path, events, ws, None).await
}

/// Boucle de la TUI : déverrouillage (si `ws` est vide), écran principal,
/// verrouillage. `select` place la sélection sur un hôte au départ.
async fn tui_loop<B: Backend>(
    terminal: &mut Terminal<B>,
    path: &Path,
    events: &mut impl Events,
    mut ws: Option<Workspace>,
    mut select: Option<rackline_core::model::Id>,
) -> Result<()> {
    let mut sessions: Vec<app::Tab> = Vec::new();
    // Gardés pendant le verrouillage : la passerelle, et le tunnel dont elle
    // et les sessions ouvertes ont besoin.
    let mut passerelle = None;
    let mut monture: Option<Monture> = None;
    loop {
        let w = match ws.take() {
            Some(w) => w,
            None => match unlock_screen(terminal, path, events, monture.take()).await? {
                Some(w) => w,
                None => return Ok(()),
            },
        };
        let mut app = App::new(w).await?;
        app.passerelle = passerelle.take();
        app.lancer_passerelle().await;
        if let Some(id) = select.take()
            && let Some(i) = app
                .items
                .iter()
                .position(|i| matches!(i, Item::Host { host, .. } if host.id == id))
        {
            app.selected = i;
        }
        // Les sessions ouvertes survivent au verrouillage.
        if !sessions.is_empty() {
            app.tabs.append(&mut sessions);
        }
        run_app(terminal, &mut app, events).await?;
        if app.quit {
            return Ok(());
        }
        // Verrouillé : on oublie l'espace de travail, mais on garde les
        // sessions SSH déjà ouvertes et la passerelle vers les autres sites.
        sessions = app.tabs.drain(1..).collect();
        passerelle = app.passerelle.take();
        if passerelle.is_some() || !sessions.is_empty() {
            monture = app.ws.monture();
        }
        drop(app);
    }
}

async fn unlock_screen<B: Backend>(
    terminal: &mut Terminal<B>,
    path: &Path,
    events: &mut impl Events,
    monture: Option<Monture>,
) -> Result<Option<Workspace>> {
    let mut pw = Zeroizing::new(String::new());
    let mut error: Option<String> = None;
    loop {
        terminal.draw(|f| ui::draw_lock(f, pw.chars().count(), error.as_deref()))?;
        let Some(Event::Key(k)) = events.next(FOREVER)? else {
            continue;
        };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        match normalize(k).code {
            KeyCode::Esc => return Ok(None),
            KeyCode::F(2) if pw.is_empty() => {
                error = Some("Tapez d'abord le mot de passe maître, puis F2.".into());
            }
            KeyCode::F(2) => match Config::open_local(path, &pw) {
                Ok((config, key)) => {
                    if let Some(w) =
                        tunnel_screen(terminal, path, events, config, key, &pw, &monture).await?
                    {
                        return Ok(Some(w));
                    }
                    error = None;
                }
                Err(Error::BadPassword) => error = Some("Mot de passe incorrect".into()),
                Err(e) => error = Some(e.to_string()),
            },
            KeyCode::Enter => {
                error = Some("Déverrouillage…".into());
                terminal.draw(|f| ui::draw_lock(f, pw.chars().count(), error.as_deref()))?;
                match Workspace::open_avec(path, &pw, monture.clone()).await {
                    Ok(w) => return Ok(Some(w)),
                    Err(Error::BadPassword) => error = Some("Mot de passe incorrect".into()),
                    Err(e) => error = Some(e.to_string()),
                }
                pw.clear();
            }
            KeyCode::Backspace => {
                pw.pop();
            }
            KeyCode::Char(c) => pw.push(c),
            _ => {}
        }
    }
}

/// Champs des réglages du tunnel (premier lancement, écran de
/// verrouillage, réglages).
pub(super) const TUNNEL_FIELDS: usize = 9;
/// Libellé du champ « fichier WireGuard à importer » (F3).
const WG_CONF_LABEL: &str = "Fichier .conf";

pub(super) fn tunnel_fields(t: &TunnelInput) -> Vec<Field> {
    let onoff = vec!["désactivé".to_owned(), "activé".to_owned()];
    vec![
        Field::choice(
            "Tunnel WG",
            if t.enabled { "activé" } else { "désactivé" },
            onoff,
        ),
        Field::text("Adresse WG", t.address.clone()),
        Field::text("Endpoint", t.endpoint.clone()),
        Field::text("Clé pair", t.peer_public_key.clone()),
        Field::text("AllowedIPs", t.allowed_ips.clone()),
        Field::text("Keepalive", t.keepalive.to_string()),
        Field::secret("Clé privée WG"),
        Field::secret("Clé pré-part."),
        Field::text(WG_CONF_LABEL, String::new()),
    ]
}

pub(super) fn read_tunnel(f: &[Field]) -> std::result::Result<TunnelInput, String> {
    Ok(TunnelInput {
        enabled: f[0].value == "activé",
        address: f[1].value.clone(),
        endpoint: f[2].value.clone(),
        peer_public_key: f[3].value.clone(),
        allowed_ips: f[4].value.clone(),
        keepalive: f[5]
            .value
            .trim()
            .parse()
            .map_err(|_| "keepalive invalide".to_owned())?,
        private_key: f[6].value.clone(),
        preshared_key: f[7].value.clone(),
    })
}

/// F3 : remplit les champs du tunnel depuis le fichier WireGuard indiqué
/// (`wg0.conf` donné par l'administrateur du pair). Sans effet si le
/// formulaire n'a pas de réglages du tunnel.
fn import_wg_conf(form: &mut Form) {
    let Some(i) = form.fields.iter().position(|f| f.label == WG_CONF_LABEL) else {
        return;
    };
    let at = i + 1 - TUNNEL_FIELDS;
    let path = app::expand_home(form.fields[i].value.trim());
    if path.is_empty() {
        form.focus = i;
        form.error = Some("indiquez le chemin du fichier .conf puis F3".into());
        return;
    }
    let res = std::fs::read_to_string(&path)
        .map_err(|e| format!("{path} : {e}"))
        .and_then(|text| TunnelInput::from_wg_conf(&text).map_err(|e| e.to_string()));
    match res {
        Ok(t) => {
            let mut fields = tunnel_fields(&t);
            fields[6].value = t.private_key.clone();
            fields[7].value = t.preshared_key.clone();
            fields[8].value = form.fields[i].value.clone();
            form.fields.splice(at..at + TUNNEL_FIELDS, fields);
            form.error = None;
            form.note = Some(format!(
                "Réglages lus dans {path}{} : vérifiez puis ↵.",
                if t.preshared_key.is_empty() {
                    ""
                } else {
                    ", clé pré-partagée comprise"
                }
            ));
        }
        Err(e) => form.error = Some(e),
    }
}

/// Après application des réglages : la clé générée remplace « générer »
/// dans le champ (le même essai puis la création gardent la même clé), et
/// la clé publique s'affiche.
fn tunnel_note(form: &mut Form, at: usize, config: &Config, key: &rackline_core::vault::MasterKey) {
    if form.fields[at + 6].value.trim() == "générer"
        && let Ok(k) = config.wg_private_key(key)
    {
        form.fields[at + 6].value = k.to_string();
    }
    form.note = config
        .wg_public_key(key)
        .map(|pk| format!("Clé publique à déclarer chez le pair :\n{pk}"));
}

/// Réglages du tunnel depuis l'écran de verrouillage : seul le coffre
/// local est ouvert. ↵ enregistre puis déverrouille.
async fn tunnel_screen<B: Backend>(
    terminal: &mut Terminal<B>,
    path: &Path,
    events: &mut impl Events,
    mut config: Config,
    key: rackline_core::vault::MasterKey,
    password: &str,
    monture: &Option<Monture>,
) -> Result<Option<Workspace>> {
    let mut form = Form {
        kind: FormKind::Settings,
        title: " Réglages du tunnel (coffre local, sans la base) · F3 importer un .conf ".into(),
        fields: tunnel_fields(&config.tunnel_input()),
        focus: 0,
        error: None,
        note: None,
    };
    tunnel_note(&mut form, 0, &config, &key);
    loop {
        terminal.draw(|f| ui::draw_setup(f, &form))?;
        let Some(Event::Key(k)) = events.next(FOREVER)? else {
            continue;
        };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        match form_key(&mut form, normalize(k)) {
            FormAction::Cancel => return Ok(None),
            FormAction::Stay => {}
            FormAction::Submit => {
                let res: std::result::Result<Workspace, String> = async {
                    let input = read_tunnel(&form.fields)?;
                    config
                        .apply_tunnel(&key, &input)
                        .map_err(|e| e.to_string())?;
                    tunnel_note(&mut form, 0, &config, &key);
                    config.save(path).map_err(|e| e.to_string())?;
                    Workspace::open_avec(path, password, monture.clone())
                        .await
                        .map_err(|e| format!("Réglages enregistrés, mais : {e}"))
                }
                .await;
                match res {
                    Ok(w) => return Ok(Some(w)),
                    Err(e) => form.error = Some(e),
                }
            }
        }
    }
}

/// Configuration saisie au premier lancement (base, tunnel, mot de passe
/// maître), sans l'enregistrer.
fn setup_config(
    form: &mut Form,
) -> std::result::Result<(Config, rackline_core::vault::MasterKey), String> {
    let v = |i: usize| form.fields[i].value.clone();
    let (m, c) = (5 + TUNNEL_FIELDS, 6 + TUNNEL_FIELDS);
    if v(m).is_empty() || v(m) != v(c) {
        return Err("les mots de passe maîtres sont vides ou différents".into());
    }
    let port = v(1)
        .trim()
        .parse::<u16>()
        .map_err(|_| "port invalide".to_owned())?;
    let mut config = Config::default();
    config.database.host = v(0).trim().into();
    config.database.port = port;
    config.database.user = v(2).trim().into();
    config.database.name = v(3).trim().into();
    let key = config
        .unlock_local(v(m).as_bytes())
        .map_err(|e| e.to_string())?;
    config
        .set_db_password(&key, &v(4))
        .map_err(|e| e.to_string())?;
    let input = read_tunnel(&form.fields[5..5 + TUNNEL_FIELDS])?;
    config
        .apply_tunnel(&key, &input)
        .map_err(|e| e.to_string())?;
    tunnel_note(form, 5, &config, &key);
    Ok((config, key))
}

/// Assistant du premier lancement : accès MariaDB et mot de passe maître.
async fn setup_screen<B: Backend>(
    terminal: &mut Terminal<B>,
    path: &Path,
    events: &mut impl Events,
) -> Result<Option<Workspace>> {
    let d = Config::default().database;
    let mut fields = vec![
        Field::text("Hôte MariaDB", d.host),
        Field::text("Port", d.port.to_string()),
        Field::text("Utilisateur", d.user),
        Field::text("Base", d.name),
        Field::secret("Mdp MariaDB"),
    ];
    fields.extend(tunnel_fields(&TunnelInput {
        keepalive: 25,
        ..Default::default()
    }));
    fields.push(Field::secret("Mdp maître"));
    fields.push(Field::secret("Confirmation"));
    let mut form = Form {
        kind: FormKind::Settings,
        title:
            " Premier lancement · tunnel WireGuard optionnel · F2 tester · F3 importer un .conf "
                .into(),
        fields,
        focus: 0,
        error: None,
        note: None,
    };
    loop {
        terminal.draw(|f| ui::draw_setup(f, &form))?;
        let Some(Event::Key(k)) = events.next(FOREVER)? else {
            continue;
        };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        if normalize(k).code == KeyCode::F(2) {
            form.error = None;
            form.note = Some("Essai de la connexion…".into());
            terminal.draw(|f| ui::draw_setup(f, &form))?;
            let res = match setup_config(&mut form) {
                Ok((config, key)) => rackline_core::workspace::test_connection(&config, &key)
                    .await
                    .map_err(|e| e.to_string()),
                Err(e) => Err(e),
            };
            match res {
                Ok(msg) => {
                    let pk = form.note.take().filter(|n| n.starts_with("Clé"));
                    form.note = Some(match pk {
                        Some(pk) => format!("{msg}\n{pk}"),
                        None => msg,
                    });
                }
                Err(e) => {
                    form.note = None;
                    form.error = Some(e);
                }
            }
            continue;
        }
        match form_key(&mut form, normalize(k)) {
            FormAction::Cancel => return Ok(None),
            FormAction::Stay => {}
            FormAction::Submit => {
                let res: std::result::Result<Workspace, String> = async {
                    let (config, _) = setup_config(&mut form)?;
                    let master = form.fields[5 + TUNNEL_FIELDS].value.clone();
                    config.save(path).map_err(|e| e.to_string())?;
                    Workspace::open(path, &master)
                        .await
                        .map_err(|e| e.to_string())
                }
                .await;
                match res {
                    Ok(w) => return Ok(Some(w)),
                    Err(e) => {
                        let _ = std::fs::remove_file(path);
                        form.error = Some(e);
                    }
                }
            }
        }
    }
}

async fn run_app<B: Backend>(
    terminal: &mut Terminal<B>,
    app: &mut App,
    events: &mut impl Events,
) -> Result<()> {
    let lock_after = match app.ws.config.vault.lock_after_minutes {
        0 => None,
        m => Some(Duration::from_secs(u64::from(m) * 60)),
    };
    while !app.quit && !app.locked {
        let size = terminal.size()?;
        let area = ui::term_area(
            Rect::new(0, 0, size.width, size.height),
            !app.ws.link_state().is_online(),
        );
        app.resize_terms(area.width, area.height);
        app.link_tick().await;
        app.pump_sessions();
        app.pump_batches();
        app.pump_metrics();
        app.request_metrics(false).await;
        terminal.draw(|f| ui::draw(f, app))?;
        let wait = if app.has_live_sessions() { 20 } else { 250 };
        match events.next(Duration::from_millis(wait))? {
            None => {
                if app.poste_at.elapsed() >= Duration::from_secs(2) {
                    app.refresh_poste();
                }
                if lock_after.is_some_and(|d| app.last_activity.elapsed() >= d) {
                    app.locked = true;
                }
            }
            Some(Event::Key(k)) if k.kind == KeyEventKind::Press => {
                app.last_activity = Instant::now();
                handle_key(app, k).await;
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// Traite une touche (rendu public pour les tests).
pub(crate) async fn handle_key(app: &mut App, k: KeyEvent) {
    let k = normalize(k);
    let mode = std::mem::replace(&mut app.mode, Mode::Normal);
    app.mode = match mode {
        Mode::Normal => {
            normal_key(app, k).await;
            return;
        }
        Mode::Help | Mode::Journal => Mode::Normal,
        Mode::Search => match k.code {
            KeyCode::Esc => {
                app.search.clear();
                app.rebuild();
                Mode::Normal
            }
            KeyCode::Enter => Mode::Normal,
            KeyCode::Backspace => {
                app.search.pop();
                app.rebuild();
                Mode::Search
            }
            KeyCode::Char(c) => {
                app.search.push(c);
                app.rebuild();
                app.select_first_host();
                Mode::Search
            }
            KeyCode::Down => {
                app.move_selection(1);
                Mode::Search
            }
            KeyCode::Up => {
                app.move_selection(-1);
                Mode::Search
            }
            _ => Mode::Search,
        },
        Mode::Confirm { question, action } => match k.code {
            KeyCode::Char('o') | KeyCode::Char('y') if action == Confirm::Batch => {
                if let Some(p) = app.pending_batch.take() {
                    app.launch_batch(p).await;
                }
                Mode::Normal
            }
            KeyCode::Char('o') | KeyCode::Char('y') if action == Confirm::DeleteRemote => {
                if let Some(b) = app.active_files_mut() {
                    app.status = b.delete().await.unwrap_or_else(|e| e.to_string());
                }
                Mode::Normal
            }
            KeyCode::Char('o') | KeyCode::Char('y') => {
                let back_to_vault =
                    matches!(action, Confirm::DeleteCredential(_) | Confirm::DeleteKey(_));
                let back_to_status = matches!(action, Confirm::DeleteProbe(_));
                let r = match action {
                    Confirm::DeleteHost(id) => app.ws.db.delete_host(id).await,
                    Confirm::DeleteCategory(id) => app.ws.db.delete_category(id).await,
                    Confirm::DeleteCredential(id) => app.ws.db.delete_credential(id).await,
                    Confirm::DeleteKey(id) => app.ws.db.delete_ssh_key(id).await,
                    Confirm::DeleteProbe(id) => app.ws.db.delete_probe(id).await,
                    Confirm::DeleteRemote | Confirm::Batch => Ok(()),
                };
                app.status = match r {
                    Ok(()) => "Supprimé.".into(),
                    Err(e) => e.to_string(),
                };
                let _ = app.reload().await;
                if back_to_status {
                    let _ = app.load_status_page().await;
                    pagestatut::back(app)
                } else if back_to_vault {
                    Mode::Vault { selected: 0 }
                } else {
                    Mode::Normal
                }
            }
            KeyCode::Char('n') | KeyCode::Esc if matches!(action, Confirm::DeleteProbe(_)) => {
                pagestatut::back(app)
            }
            KeyCode::Char('n') | KeyCode::Esc => Mode::Normal,
            _ => Mode::Confirm { question, action },
        },
        Mode::Sites { selected } => sites::key(app, selected, k).await,
        Mode::StatusPage { selected } => pagestatut::key(app, selected, k).await,
        Mode::Vault { selected } => {
            let n = app.vault_entries.len();
            match k.code {
                KeyCode::Esc | KeyCode::Char('q') => Mode::Normal,
                KeyCode::Down | KeyCode::Char('j') => Mode::Vault {
                    selected: (selected + 1).min(n.saturating_sub(1)),
                },
                KeyCode::Up | KeyCode::Char('k') => Mode::Vault {
                    selected: selected.saturating_sub(1),
                },
                KeyCode::Char('n') | KeyCode::Char('i') | KeyCode::Char('d') | KeyCode::Delete
                    if app.offline_block() =>
                {
                    Mode::Vault { selected }
                }
                KeyCode::Char('n') => Mode::Form(credential_form()),
                KeyCode::Char('i') => Mode::Form(key_form()),
                KeyCode::Char('d') | KeyCode::Delete => match app.vault_entries.get(selected) {
                    Some(VaultEntry::Credential { id, name, .. }) => Mode::Confirm {
                        question: format!("Supprimer l'identifiant {name} ?"),
                        action: Confirm::DeleteCredential(*id),
                    },
                    Some(VaultEntry::Key { id, name, .. }) => Mode::Confirm {
                        question: format!("Supprimer la clé {name} ?"),
                        action: Confirm::DeleteKey(*id),
                    },
                    None => Mode::Vault { selected },
                },
                _ => Mode::Vault { selected },
            }
        }
        Mode::Form(mut form) if form.kind == FormKind::Backup => {
            let action = form.fields[0].value.clone();
            match form_key(&mut form, k) {
                FormAction::Cancel => {
                    app.pending_restore = None;
                    Mode::Normal
                }
                FormAction::Stay if form.fields[0].value != action => {
                    Mode::Form(app.backup_form(form.fields[0].value == "exporter").await)
                }
                FormAction::Stay => Mode::Form(form),
                FormAction::Submit => match app.backup_submit(&mut form).await {
                    Ok(Some(msg)) => {
                        app.status = msg;
                        Mode::Normal
                    }
                    Ok(None) => Mode::Form(form),
                    Err(e) => {
                        form.error = Some(e);
                        Mode::Form(form)
                    }
                },
            }
        }
        Mode::Form(mut form) if pagestatut::is_status_form(&form.kind) => {
            match form_key(&mut form, k) {
                FormAction::Cancel => pagestatut::back(app),
                FormAction::Stay => Mode::Form(form),
                FormAction::Submit => match app.submit(&form).await {
                    Ok(msg) => {
                        app.status = msg;
                        pagestatut::back(app)
                    }
                    Err(e) => {
                        form.error = Some(e);
                        Mode::Form(form)
                    }
                },
            }
        }
        Mode::Form(mut form) => match form_key(&mut form, k) {
            FormAction::Cancel => Mode::Normal,
            FormAction::Stay => Mode::Form(form),
            FormAction::Submit if form.kind == FormKind::Batch => {
                let read = app.read_batch_form(&form);
                if let Ok(p) = &read {
                    app.last_command = p.command.clone();
                }
                match read {
                    Err(e) => {
                        form.error = Some(e);
                        Mode::Form(form)
                    }
                    Ok(p) if rackline_core::batch::needs_confirmation(&p.command) => {
                        let question = format!(
                            "Lancer « {} » sur {} machine(s) ? Cette commande peut les modifier.",
                            p.command,
                            p.hosts.len()
                        );
                        app.pending_batch = Some(p);
                        Mode::Confirm {
                            question,
                            action: Confirm::Batch,
                        }
                    }
                    Ok(p) => {
                        app.launch_batch(p).await;
                        Mode::Normal
                    }
                }
            }
            FormAction::Submit => match app.submit(&form).await {
                Ok(msg) => {
                    app.status = msg;
                    Mode::Normal
                }
                Err(e) => {
                    form.error = Some(e);
                    Mode::Form(form)
                }
            },
        },
    };
}

enum FormAction {
    Stay,
    Cancel,
    Submit,
}

fn form_key(form: &mut Form, k: KeyEvent) -> FormAction {
    form.error = None;
    let n = form.fields.len();
    let field = &mut form.fields[form.focus];
    match k.code {
        KeyCode::Esc => return FormAction::Cancel,
        KeyCode::Enter => return FormAction::Submit,
        KeyCode::F(3) => {
            import_wg_conf(form);
            return FormAction::Stay;
        }
        KeyCode::Tab | KeyCode::Down => form.focus = (form.focus + 1) % n,
        KeyCode::BackTab | KeyCode::Up => form.focus = (form.focus + n - 1) % n,
        KeyCode::Left if field.choices.is_some() => field.cycle(-1),
        KeyCode::Right | KeyCode::Char(' ') if field.choices.is_some() => field.cycle(1),
        KeyCode::Backspace if field.choices.is_none() => {
            field.value.pop();
        }
        KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => field.value.clear(),
        KeyCode::Char(_) if k.modifiers.contains(KeyModifiers::CONTROL) => {}
        KeyCode::Char(c) if field.choices.is_none() => field.value.push(c),
        _ => {}
    }
    // Import : le chemin proposé suit la source, s'il n'a pas été modifié.
    if form.kind == FormKind::Import && form.focus == 0 {
        use rackline_core::import::Source;
        let defaults = [Source::SshConfig, Source::MRemoteNg].map(Source::default_path);
        if defaults.contains(&form.fields[1].value)
            && let Ok(src) = Source::parse(&form.fields[0].value)
        {
            form.fields[1].value = src.default_path();
        }
    }
    FormAction::Stay
}

async fn normal_key(app: &mut App, k: KeyEvent) {
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    if alt && let KeyCode::Char(c @ '1'..='9') = k.code {
        let i = c as usize - '1' as usize;
        if i < app.tabs.len() {
            app.active_tab = i;
        }
        return;
    }
    // Vue divisée (Alt+S) et passage d'un cadre à l'autre (Alt+O), même
    // depuis un shell.
    if alt && k.code == KeyCode::Char('s') {
        app.split = !app.split;
        app.status = if app.split {
            "Vue divisée : Alt+O passe d'un cadre à l'autre.".into()
        } else {
            "Vue simple.".into()
        };
        return;
    }
    if alt && k.code == KeyCode::Char('o') {
        if let Some(p) = app.partner_tab() {
            app.active_tab = p;
        }
        return;
    }
    // Onglet de session ouverte : les touches vont au shell, sauf Alt+X
    // qui ferme la session.
    if let Some(term) = app.active_term().filter(|t| t.alive()) {
        if alt && k.code == KeyCode::Char('x') {
            app.tabs.remove(app.active_tab);
            app.active_tab -= 1;
            app.status = "Session fermée.".into();
        } else if let Some(bytes) = term::key_bytes(k) {
            term.send(&bytes);
        }
        return;
    }
    if app.active_files_mut().is_some() {
        files_key(app, k, alt).await;
        return;
    }
    if !alt
        && let Some(v) = app.active_batch_mut()
        && let Some(action) = v.key(k.code)
    {
        batch_action(app, action).await;
        return;
    }
    if alt {
        return;
    }
    if matches!(
        k.code,
        KeyCode::Char('a' | 'e' | 'c' | 'r' | 'd' | '[' | ']' | 'I') | KeyCode::Delete
    ) && !k.modifiers.contains(KeyModifiers::CONTROL)
        && app.offline_block()
    {
        return;
    }
    match k.code {
        KeyCode::Char('q') => app.quit = true,
        KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => app.quit = true,
        KeyCode::Char('R') => app.retry_link(),
        KeyCode::Char('J') => app.mode = Mode::Journal,
        KeyCode::Char('L') => app.locked = true,
        KeyCode::Char('v') => app.mode = Mode::Vault { selected: 0 },
        KeyCode::Char('S') => app.mode = Mode::Form(app.settings_form()),
        KeyCode::Char('N') => app.mode = sites::open(app).await,
        KeyCode::Char('P') => app.mode = pagestatut::open(app).await,
        KeyCode::Char('I') => app.mode = Mode::Form(app.import_form()),
        KeyCode::Char('B') => app.mode = Mode::Form(app.backup_form(true).await),
        KeyCode::Char('[') | KeyCode::Char(']') => {
            if let Some(Item::Category { id, .. }) = app.selected_item().cloned() {
                let delta = if k.code == KeyCode::Char('[') { -1 } else { 1 };
                if app.ws.db.shift_category(id, delta).await.is_ok() {
                    let _ = app.reload().await;
                    if let Some(i) = app
                        .items
                        .iter()
                        .position(|it| matches!(it, Item::Category { id: x, .. } if *x == id))
                    {
                        app.selected = i;
                    }
                }
            }
        }
        KeyCode::Char('?') => app.mode = Mode::Help,
        KeyCode::Char('m') => {
            app.request_metrics(true).await;
            app.status = "Relevé des métriques lancé.".into();
        }
        KeyCode::Down | KeyCode::Char('j') => app.move_selection(1),
        KeyCode::Up | KeyCode::Char('k') => app.move_selection(-1),
        KeyCode::Home | KeyCode::Char('h') => app.selected = 0,
        KeyCode::End => app.selected = app.items.len().saturating_sub(1),
        KeyCode::Char(' ') if app.selected_host().is_some() => app.toggle_mark(false),
        KeyCode::Char('*') => app.toggle_mark(true),
        KeyCode::Char('x') => match app.batch_form() {
            Some(form) => app.mode = Mode::Form(form),
            None => {
                app.status =
                    "Aucune machine : cochez des hôtes (Espace) ou choisissez une catégorie.".into()
            }
        },
        KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right => app.toggle_collapse(),
        KeyCode::Char('/') => app.mode = Mode::Search,
        KeyCode::F(5) => {
            app.status = match app.reload().await {
                Ok(()) => "Rechargé depuis la base.".into(),
                Err(e) => e.to_string(),
            }
        }
        KeyCode::Char('a') => {
            let form = app.host_form(None).await;
            app.mode = Mode::Form(form);
        }
        KeyCode::Char('e') => {
            if let Some(h) = app.selected_host().cloned() {
                let form = app.host_form(Some(&h)).await;
                app.mode = Mode::Form(form);
            }
        }
        KeyCode::Char('c') => {
            let parent = app
                .context_category()
                .and_then(|id| app.tree.path_of(id))
                .unwrap_or_else(|| "/".into());
            app.mode = Mode::Form(Form {
                kind: FormKind::AddCategory,
                title: " Nouvelle catégorie ".into(),
                fields: vec![
                    Field::text("Nom", ""),
                    Field::choice("Parent", parent, app.category_paths()),
                ],
                focus: 0,
                error: None,
                note: None,
            });
        }
        KeyCode::Char('r') => {
            if let Some(Item::Category { id, name, .. }) = app.selected_item().cloned() {
                let parent = app
                    .tree
                    .path_of(id)
                    .and_then(|p| p.rsplit_once('/').map(|(a, _)| a.to_owned()))
                    .unwrap_or_else(|| "/".into());
                let own = app.tree.path_of(id).unwrap_or_default();
                let choices: Vec<String> = app
                    .category_paths()
                    .into_iter()
                    .filter(|p| p != &own && !p.starts_with(&format!("{own}/")))
                    .collect();
                app.mode = Mode::Form(Form {
                    kind: FormKind::EditCategory(id),
                    title: " Catégorie ".into(),
                    fields: vec![
                        Field::text("Nom", name),
                        Field::choice("Parent", parent, choices),
                    ],
                    focus: 0,
                    error: None,
                    note: None,
                });
            }
        }
        KeyCode::Char('d') | KeyCode::Delete => match app.selected_item().cloned() {
            Some(Item::Host { host, .. }) => {
                app.mode = Mode::Confirm {
                    question: format!("Supprimer l'hôte {} ?", host.name),
                    action: Confirm::DeleteHost(host.id),
                }
            }
            Some(Item::Category { id, name, .. }) => {
                app.mode = Mode::Confirm {
                    question: format!("Supprimer {name} et ses sous-catégories ?"),
                    action: Confirm::DeleteCategory(id),
                }
            }
            _ => {}
        },
        KeyCode::Enter | KeyCode::Char('t') => {
            if let Some(h) = app.selected_host().cloned() {
                app.status = format!("Connexion à {}…", h.name);
                app.open_session(h).await;
            } else {
                app.toggle_collapse();
            }
        }
        KeyCode::Char('f') => {
            if let Some(h) = app.selected_host().cloned() {
                app.open_files(h).await;
            }
        }
        KeyCode::Char('w') if app.active_tab > 0 => {
            app.tabs.remove(app.active_tab);
            app.active_tab -= 1;
        }
        _ => {}
    }
}

fn credential_form() -> Form {
    Form {
        kind: FormKind::AddCredential,
        title: " Nouvel identifiant ".into(),
        fields: vec![
            Field::text("Nom", ""),
            Field::text("Utilisateur", ""),
            Field::secret("Mot de passe"),
        ],
        focus: 0,
        error: None,
        note: None,
    }
}

fn key_form() -> Form {
    Form {
        kind: FormKind::ImportKey,
        title: " Importer une clé SSH ".into(),
        fields: vec![
            Field::text("Nom", ""),
            Field::text("Clé privée", "~/.ssh/id_ed25519"),
            Field::text("Clé publique", ""),
        ],
        focus: 0,
        error: None,
        note: None,
    }
}

/// Certains terminaux envoient Ctrl+M / Ctrl+J au lieu d'Entrée.
fn normalize(k: KeyEvent) -> KeyEvent {
    match k.code {
        KeyCode::Char('m') | KeyCode::Char('j') if k.modifiers.contains(KeyModifiers::CONTROL) => {
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
        }
        _ => k,
    }
}

/// Touches de l'onglet SFTP.
/// Action demandée dans un onglet de commande groupée.
async fn batch_action(app: &mut App, action: batch::Action) {
    match action {
        batch::Action::None => {}
        batch::Action::Close => app.close_active_tab("Commande groupée fermée."),
        batch::Action::Save => {
            let dir = app.local_dir.clone();
            if let Some(v) = app.active_batch_mut() {
                app.status = match v.save(&dir) {
                    Ok(p) => format!("Sorties enregistrées dans {}.", p.display()),
                    Err(e) => format!("Enregistrement impossible : {e}"),
                };
            }
        }
        batch::Action::Rerun => {
            let Some(v) = app.active_batch_mut() else {
                return;
            };
            let ids = v.batch.failed_ids();
            let (command, parallel, timeout) =
                (v.batch.command.clone(), v.batch.parallel, v.batch.timeout);
            if ids.is_empty() {
                app.status = "Aucun échec à relancer.".into();
                return;
            }
            let hosts: Vec<_> = app
                .tree
                .rows()
                .into_iter()
                .filter_map(|r| match r {
                    rackline_core::tree::Row::Host { host, .. } if ids.contains(&host.id) => {
                        Some(host.clone())
                    }
                    _ => None,
                })
                .collect();
            app.launch_batch(app::PendingBatch {
                hosts,
                command,
                parallel,
                timeout,
            })
            .await;
        }
    }
}

async fn files_key(app: &mut App, k: KeyEvent, alt: bool) {
    if alt {
        if k.code == KeyCode::Char('x') {
            app.close_active_tab("Session SFTP fermée.");
        }
        return;
    }
    let Some(b) = app.active_files_mut() else {
        return;
    };
    let r = match k.code {
        KeyCode::Down | KeyCode::Char('j') => {
            b.move_selection(1);
            return;
        }
        KeyCode::Up | KeyCode::Char('k') => {
            b.move_selection(-1);
            return;
        }
        KeyCode::PageDown => {
            b.move_selection(10);
            return;
        }
        KeyCode::PageUp => {
            b.move_selection(-10);
            return;
        }
        KeyCode::Enter | KeyCode::Right => b.enter().await,
        KeyCode::Backspace | KeyCode::Left => b.up().await.map(|()| b.cwd.clone()),
        KeyCode::Char('d') => b.download().await,
        KeyCode::F(5) => b.refresh().await.map(|()| "Actualisé.".into()),
        KeyCode::Char('u') => {
            let start = format!("{}{}", b.local.display(), std::path::MAIN_SEPARATOR);
            app.mode = Mode::Form(app::simple_form(
                FormKind::Upload,
                " Envoyer un fichier ",
                "Fichier local",
                start,
            ));
            return;
        }
        KeyCode::Char('m') => {
            app.mode = Mode::Form(app::simple_form(
                FormKind::Mkdir,
                " Nouveau dossier ",
                "Nom",
                String::new(),
            ));
            return;
        }
        KeyCode::Char('r') => {
            if let Some(e) = b.current() {
                let name = e.name.clone();
                app.mode = Mode::Form(app::simple_form(
                    FormKind::Rename,
                    " Renommer ",
                    "Nouveau nom",
                    name,
                ));
            }
            return;
        }
        KeyCode::Char('x') | KeyCode::Delete => {
            if let Some(e) = b.current() {
                app.mode = Mode::Confirm {
                    question: format!("Supprimer {} sur l'hôte ?", e.name),
                    action: Confirm::DeleteRemote,
                };
            }
            return;
        }
        _ => return,
    };
    app.status = r.unwrap_or_else(|e| e.to_string());
}
