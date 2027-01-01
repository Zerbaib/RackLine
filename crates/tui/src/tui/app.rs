//! État de la TUI.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use rackline_core::metrics::RemoteMetrics;
use rackline_core::poste::{Monitor, Snapshot};
use tokio::sync::mpsc;

/// Âge maximal des métriques d'un hôte avant un nouveau relevé.
pub const METRICS_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// État des métriques d'un hôte.
#[derive(Debug, Clone)]
pub enum HostMetrics {
    Loading,
    Ready(Box<RemoteMetrics>, Instant),
    Failed(String, Instant),
}

impl HostMetrics {
    fn stale(&self) -> bool {
        match self {
            Self::Loading => false,
            Self::Ready(_, at) | Self::Failed(_, at) => at.elapsed() >= METRICS_TTL,
        }
    }
}

type MetricsResult = (Id, Result<RemoteMetrics, String>);

use rackline_core::model::{Host, HostKind, Id, NewHost};
use rackline_core::tree::{Row, Tree};
use rackline_core::workspace::Workspace;

/// Ligne affichée dans l'arbre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// « Ce poste » : la machine qui fait tourner Rackline.
    Poste,
    Category {
        id: Id,
        name: String,
        depth: usize,
        collapsed: bool,
        count: usize,
    },
    Host {
        host: Host,
        depth: usize,
    },
    Header {
        label: String,
    },
}

/// Champ d'un formulaire.
#[derive(Debug, Clone)]
pub struct Field {
    pub label: &'static str,
    pub value: String,
    pub choices: Option<Vec<String>>,
    pub secret: bool,
}

impl Field {
    pub fn text(label: &'static str, value: impl Into<String>) -> Self {
        Self {
            label,
            value: value.into(),
            choices: None,
            secret: false,
        }
    }

    pub fn secret(label: &'static str) -> Self {
        Self {
            label,
            value: String::new(),
            choices: None,
            secret: true,
        }
    }

    pub fn choice(label: &'static str, value: impl Into<String>, choices: Vec<String>) -> Self {
        Self {
            label,
            value: value.into(),
            choices: Some(choices),
            secret: false,
        }
    }

    /// Passe au choix suivant (ou précédent).
    pub fn cycle(&mut self, step: isize) {
        if let Some(c) = &self.choices {
            let i = c.iter().position(|x| *x == self.value).unwrap_or(0) as isize;
            let n = c.len() as isize;
            self.value = c[((i + step).rem_euclid(n)) as usize].clone();
        }
    }
}

/// Que fait le formulaire une fois validé ?
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormKind {
    AddHost,
    EditHost(Id),
    AddCategory,
    EditCategory(Id),
    AddCredential,
    ImportKey,
    Settings,
    /// SFTP : envoyer un fichier local.
    Upload,
    /// SFTP : créer un dossier distant.
    Mkdir,
    /// SFTP : renommer l'entrée sélectionnée.
    Rename,
    /// Import d'hôtes (~/.ssh/config, mRemoteNG).
    Import,
    /// Sauvegarde chiffrée : export ou restauration.
    Backup,
    /// Commande groupée sur les machines cochées.
    Batch,
    /// Page de statut : réglages.
    StatusSettings,
    /// Page de statut : publication d'un hôte.
    PublicHost(Id),
    /// Page de statut : sondes web.
    AddProbe,
    EditProbe(Id),
}

#[derive(Debug, Clone)]
pub struct Form {
    pub kind: FormKind,
    pub title: String,
    pub fields: Vec<Field>,
    pub focus: usize,
    pub error: Option<String>,
    /// Ligne d'information sous les champs.
    pub note: Option<String>,
}

/// Mode courant de l'interface.
#[derive(Debug, Clone)]
pub enum Mode {
    Normal,
    Search,
    Form(Form),
    Confirm {
        question: String,
        action: Confirm,
    },
    Help,
    /// Coffre : identifiants et clés SSH.
    Vault {
        selected: usize,
    },
    /// Journal de la liaison avec la base.
    Journal,
    /// Sites reliés et essai du lien.
    Sites {
        selected: usize,
    },
    /// Réglages de la page de statut publique.
    StatusPage {
        selected: usize,
    },
}

/// Ligne de la vue « Coffre ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultEntry {
    Credential {
        id: Id,
        name: String,
        username: String,
    },
    Key {
        id: Id,
        name: String,
        key_type: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub enum Confirm {
    DeleteHost(Id),
    DeleteCategory(Id),
    DeleteCredential(Id),
    DeleteKey(Id),
    /// SFTP : supprimer l'entrée sélectionnée.
    DeleteRemote,
    /// Commande groupée qui modifie les machines (voir `pending_batch`).
    Batch,
    /// Sonde web de la page de statut.
    DeleteProbe(Id),
}

/// Commande groupée en attente de confirmation.
#[derive(Debug, Clone)]
pub struct PendingBatch {
    pub hosts: Vec<Host>,
    pub command: String,
    pub parallel: usize,
    pub timeout: Duration,
}

/// Onglet : l'accueil (sans session) ou une session SSH.
pub struct Tab {
    pub title: String,
    pub term: Option<super::term::Term>,
    pub files: Option<super::files::Browser>,
    pub batch: Option<super::batch::BatchView>,
}

/// Formulaire d'un seul champ texte.
pub fn simple_form(kind: FormKind, title: &str, label: &'static str, value: String) -> Form {
    Form {
        kind,
        title: title.into(),
        fields: vec![Field::text(label, value)],
        focus: 0,
        error: None,
        note: None,
    }
}

pub struct App {
    pub ws: Workspace,
    pub tree: Tree,
    pub items: Vec<Item>,
    pub selected: usize,
    pub collapsed: HashSet<Id>,
    pub search: String,
    pub mode: Mode,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub status: String,
    pub last_activity: Instant,
    pub quit: bool,
    pub locked: bool,
    /// Identifiants par id : (nom, utilisateur).
    pub creds: HashMap<Id, (String, String)>,
    /// Clés SSH par id : nom.
    pub keys: HashMap<Id, String>,
    /// Entrées de la vue « Coffre ».
    pub vault_entries: Vec<VaultEntry>,
    /// Métriques de ce poste.
    pub monitor: Monitor,
    pub poste: Option<Snapshot>,
    pub poste_at: Instant,
    /// Débit descendant total des 30 derniers relevés (sparkline).
    pub rx_history: VecDeque<u64>,
    /// Taille de la zone de terminal (colonnes, lignes).
    pub term_size: (u16, u16),
    /// Dossier local des téléchargements SFTP.
    pub local_dir: std::path::PathBuf,
    /// Vue divisée : deux onglets de session côte à côte.
    pub split: bool,
    /// Métriques des hôtes, relevées en fond.
    pub metrics: HashMap<Id, HostMetrics>,
    metrics_tx: mpsc::UnboundedSender<MetricsResult>,
    metrics_rx: mpsc::UnboundedReceiver<MetricsResult>,
    /// Sauvegarde ouverte, en attente de confirmation (second ↵).
    pub pending_restore: Option<super::backup::PendingRestore>,
    /// Hôtes cochés pour une commande groupée.
    pub marked: HashSet<Id>,
    /// Commande groupée en attente de confirmation.
    pub pending_batch: Option<PendingBatch>,
    /// Dernière commande groupée (proposée au prochain lancement).
    pub last_command: String,
    /// Essai de la base en cours, en fond.
    probe: Option<tokio::task::JoinHandle<rackline_core::Result<rackline_core::cache::Snapshot>>>,
    /// Passerelle de ce poste vers les autres sites.
    pub passerelle: Option<rackline_core::lien::Passerelle>,
    /// Pourquoi elle n'a pas pu démarrer.
    pub passerelle_erreur: Option<String>,
    pub sites: Vec<rackline_core::model::Site>,
    /// Instances de l'écran « Sites reliés ».
    pub instances: Vec<rackline_core::model::Instance>,
    /// Résultat du dernier essai du lien.
    pub lien_essai: Option<Result<String, String>>,
    /// Dernière alerte de la liaison, affichée quelques secondes.
    pub toast: Option<(rackline_core::cache::LinkEvent, Instant)>,
    /// Écran « Page de statut » : lignes, réglages, hôtes publiés.
    pub status_entries: Vec<super::pagestatut::StatusEntry>,
    pub status_settings: rackline_core::statut::Settings,
    pub public_count: usize,
    /// Ligne choisie avant d'ouvrir un formulaire de l'écran.
    pub status_selected: usize,
}

/// Durée d'affichage d'une alerte.
pub const TOAST: std::time::Duration = std::time::Duration::from_secs(10);

impl App {
    pub async fn new(ws: Workspace) -> anyhow::Result<Self> {
        let tree = ws.tree().await?;
        let (metrics_tx, metrics_rx) = mpsc::unbounded_channel();
        let mut app = Self {
            ws,
            tree,
            items: Vec::new(),
            selected: 0,
            collapsed: HashSet::new(),
            search: String::new(),
            mode: Mode::Normal,
            tabs: vec![Tab {
                files: None,
                title: "Accueil".into(),
                term: None,
                batch: None,
            }],
            term_size: (80, 24),
            metrics: HashMap::new(),
            metrics_tx,
            metrics_rx,
            pending_restore: None,
            marked: HashSet::new(),
            pending_batch: None,
            last_command: String::new(),
            probe: None,
            passerelle: None,
            passerelle_erreur: None,
            sites: Vec::new(),
            instances: Vec::new(),
            lien_essai: None,
            toast: None,
            status_entries: Vec::new(),
            status_settings: Default::default(),
            public_count: 0,
            status_selected: 0,
            active_tab: 0,
            status: "Prêt. ? pour l'aide.".into(),
            last_activity: Instant::now(),
            quit: false,
            locked: false,
            creds: HashMap::new(),
            keys: HashMap::new(),
            vault_entries: Vec::new(),
            monitor: Monitor::new(),
            poste: None,
            poste_at: Instant::now(),
            rx_history: VecDeque::new(),
            local_dir: super::files::default_local_dir(),
            split: false,
        };
        app.refresh_poste();
        app.reload().await?;
        app.select_first_host();
        Ok(app)
    }

    /// Ouvre une session SSH sur l'hôte dans un nouvel onglet.
    pub async fn open_session(&mut self, host: Host) {
        let (cols, rows) = self.term_size;
        match self.ws.open_shell(&host, cols, rows).await {
            Ok((shell, new_key)) => {
                self.tabs.push(Tab {
                    title: host.name.clone(),
                    term: Some(super::term::Term::new(shell, cols, rows)),
                    files: None,
                    batch: None,
                });
                self.active_tab = self.tabs.len() - 1;
                self.status = match new_key {
                    Some(k) => format!(
                        "{} : première connexion, empreinte enregistrée ({} {}).",
                        host.name, k.key_type, k.fingerprint
                    ),
                    None => format!("Connecté à {}. Alt+1 : retour à l'arbre.", host.name),
                };
            }
            Err(e) => self.status = format!("{} : {e}", host.name),
        }
    }

    /// Ouvre un onglet SFTP sur l'hôte.
    pub async fn open_files(&mut self, host: Host) {
        let opened = match self.ws.open_sftp(&host).await {
            Ok((sftp, key)) => super::files::Browser::new(sftp, self.local_dir.clone())
                .await
                .map(|b| (b, key)),
            Err(e) => Err(e),
        };
        match opened {
            Ok((browser, new_key)) => {
                self.tabs.push(Tab {
                    title: format!("⇅ {}", host.name),
                    term: None,
                    files: Some(browser),
                    batch: None,
                });
                self.active_tab = self.tabs.len() - 1;
                self.status = match new_key {
                    Some(k) => format!(
                        "{} : première connexion, empreinte enregistrée ({} {}).",
                        host.name, k.key_type, k.fingerprint
                    ),
                    None => format!("SFTP sur {}. Alt+X : fermer.", host.name),
                };
            }
            Err(e) => self.status = format!("{} : {e}", host.name),
        }
    }

    /// Navigateur SFTP de l'onglet actif.
    pub fn active_files_mut(&mut self) -> Option<&mut super::files::Browser> {
        self.tabs
            .get_mut(self.active_tab)
            .and_then(|t| t.files.as_mut())
    }

    #[cfg(test)]
    pub fn active_files(&self) -> Option<&super::files::Browser> {
        self.tabs
            .get(self.active_tab)
            .and_then(|t| t.files.as_ref())
    }

    /// Ferme l'onglet actif (jamais l'accueil).
    pub fn close_active_tab(&mut self, msg: &str) {
        if self.active_tab > 0 {
            self.tabs.remove(self.active_tab);
            self.active_tab -= 1;
            self.status = msg.into();
        }
    }

    /// Lance un relevé des métriques de l'hôte sélectionné s'il n'en a
    /// pas, ou s'il est trop vieux (`force` : dans tous les cas).
    pub async fn request_metrics(&mut self, force: bool) {
        let Some(host) = self.selected_host().cloned() else {
            return;
        };
        let due = match self.metrics.get(&host.id) {
            None => true,
            Some(HostMetrics::Loading) => false,
            Some(m) => force || m.stale(),
        };
        if !due {
            return;
        }
        match self.ws.metrics_job(&host).await {
            Ok(job) => {
                self.metrics.insert(host.id, HostMetrics::Loading);
                let tx = self.metrics_tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send((host.id, job.await.map_err(|e| e.to_string())));
                });
            }
            Err(e) => {
                self.metrics
                    .insert(host.id, HostMetrics::Failed(e.to_string(), Instant::now()));
            }
        }
    }

    /// Range les relevés terminés. Rend `true` s'il y en avait.
    pub fn pump_metrics(&mut self) -> bool {
        let mut any = false;
        while let Ok((id, res)) = self.metrics_rx.try_recv() {
            let now = Instant::now();
            self.metrics.insert(
                id,
                match res {
                    Ok(m) => HostMetrics::Ready(Box::new(m), now),
                    Err(e) => HostMetrics::Failed(e, now),
                },
            );
            any = true;
        }
        any
    }

    /// Lit la sortie des sessions. Rend `true` si un écran a changé.
    pub fn pump_sessions(&mut self) -> bool {
        let mut changed = false;
        for t in &mut self.tabs {
            if let Some(term) = &mut t.term {
                let was_alive = term.alive();
                changed |= term.pump();
                if was_alive && !term.alive() {
                    self.status = format!(
                        "{} : {}. w ferme l'onglet.",
                        t.title,
                        term.ended.as_deref().unwrap_or("")
                    );
                }
            }
        }
        changed
    }

    pub fn has_live_sessions(&self) -> bool {
        self.tabs
            .iter()
            .any(|t| t.term.as_ref().is_some_and(|t| t.alive()))
    }

    /// Adapte toutes les sessions à la taille de la zone de terminal.
    pub fn resize_terms(&mut self, cols: u16, rows: u16) {
        // Vue divisée : deux cadres côte à côte dans la même zone.
        let cols = if self.split {
            ((cols + 2) / 2).saturating_sub(2)
        } else {
            cols
        };
        self.term_size = (cols.max(1), rows.max(1));
        for t in &mut self.tabs {
            if let Some(term) = &mut t.term {
                term.resize(cols, rows);
            }
        }
    }

    /// Onglet affiché à côté de l'onglet actif en vue divisée : l'onglet
    /// de session suivant (en boucle, sans l'accueil).
    pub fn partner_tab(&self) -> Option<usize> {
        if !self.split || self.active_tab == 0 || self.tabs.len() < 3 {
            return None;
        }
        Some(if self.active_tab + 1 < self.tabs.len() {
            self.active_tab + 1
        } else {
            1
        })
    }

    /// Session de l'onglet actif, si elle est ouverte.
    pub fn active_term(&self) -> Option<&super::term::Term> {
        self.tabs.get(self.active_tab).and_then(|t| t.term.as_ref())
    }

    /// Nouveau relevé des métriques de ce poste.
    pub fn refresh_poste(&mut self) {
        let snap = self.monitor.refresh();
        if self.rx_history.len() >= 30 {
            self.rx_history.pop_front();
        }
        self.rx_history
            .push_back(snap.net.iter().map(|n| n.rx).sum());
        self.poste = Some(snap);
        self.poste_at = Instant::now();
    }

    /// Recharge l'arbre depuis la base.
    /// Suivi de la base : lance l'essai dû en fond, récupère son
    /// résultat, traite les alertes.
    pub async fn link_tick(&mut self) {
        if self.probe.as_ref().is_some_and(|h| h.is_finished())
            && let Some(h) = self.probe.take()
        {
            let r = h
                .await
                .unwrap_or_else(|e| Err(rackline_core::Error::Offline(e.to_string())));
            self.ws.probe_done(r);
        }
        if self.probe.is_none()
            && let Some(job) = self.ws.probe_if_due()
        {
            self.probe = Some(tokio::spawn(job));
        }
        self.handle_alerts().await;
    }

    /// Reteste la base tout de suite (touche R).
    pub fn retry_link(&mut self) {
        if self.probe.is_none() {
            self.probe = Some(tokio::spawn(self.ws.probe_job()));
        }
        self.status = "Nouvel essai de connexion à la base…".into();
    }

    /// Alertes de la liaison : message, alerte affichée, arbre rechargé
    /// au retour ou vidé quand le cache expire.
    pub async fn handle_alerts(&mut self) {
        use rackline_core::cache::{EventKind, LinkState};
        for e in self.ws.take_alerts() {
            match e.kind {
                EventKind::Back => {
                    let _ = self.reload().await;
                }
                _ if matches!(self.ws.link_state(), LinkState::Expired { .. }) => {
                    self.tree = Tree::default();
                    self.rebuild();
                }
                _ => {}
            }
            self.status = e.message.clone();
            self.toast = Some((e, Instant::now()));
        }
    }

    /// Vrai (avec un message) si la base est hors ligne : les
    /// modifications sont alors refusées.
    pub fn offline_block(&mut self) -> bool {
        if self.ws.writable().is_ok() {
            return false;
        }
        self.status = "Modification impossible : base hors ligne (R réessayer).".into();
        true
    }

    pub async fn reload(&mut self) -> anyhow::Result<()> {
        self.tree = self.ws.tree().await?;
        self.sites = self.ws.sites().await?;
        self.instances = self.ws.instances().await?;
        self.creds = self
            .ws
            .credentials()
            .await?
            .into_iter()
            .map(|c| (c.id, (c.name, c.username)))
            .collect();
        let keys = self.ws.ssh_keys().await?;
        let mut entries: Vec<VaultEntry> = self
            .creds
            .iter()
            .map(|(id, (name, username))| VaultEntry::Credential {
                id: *id,
                name: name.clone(),
                username: username.clone(),
            })
            .collect();
        entries.sort_by_key(|e| match e {
            VaultEntry::Credential { name, .. } | VaultEntry::Key { name, .. } => {
                name.to_lowercase()
            }
        });
        entries.extend(keys.iter().map(|k| VaultEntry::Key {
            id: k.id,
            name: k.name.clone(),
            key_type: k.key_type.clone(),
        }));
        self.vault_entries = entries;
        self.keys = keys.into_iter().map(|k| (k.id, k.name)).collect();
        if let Ok(p) = self.ws.db.public_hosts().await {
            self.public_count = p.len();
        }
        self.rebuild();
        Ok(())
    }

    /// Recalcule les lignes affichées (filtre + replis).
    pub fn rebuild(&mut self) {
        let tree = self.tree.filter(&self.search);
        let searching = !self.search.trim().is_empty();
        let mut items = vec![Item::Poste];
        let mut hidden_below: Option<usize> = None;
        let rows = tree.rows();
        let mut header_done = false;
        for row in rows {
            match row {
                Row::Category { category, depth } => {
                    if let Some(d) = hidden_below {
                        if depth > d {
                            continue;
                        }
                        hidden_below = None;
                    }
                    let collapsed = !searching && self.collapsed.contains(&category.id);
                    let count = tree
                        .find_path(&tree.path_of(category.id).unwrap_or_default())
                        .map(|n| Tree::all_hosts(n).len())
                        .unwrap_or(0);
                    items.push(Item::Category {
                        id: category.id,
                        name: category.name.clone(),
                        depth,
                        collapsed,
                        count,
                    });
                    if collapsed {
                        hidden_below = Some(depth);
                    }
                }
                Row::Host { host, depth } => {
                    if let Some(d) = hidden_below {
                        if depth > d {
                            continue;
                        }
                        hidden_below = None;
                    }
                    if depth == 0 && !header_done {
                        header_done = true;
                        items.push(Item::Header {
                            label: "Sans catégorie".into(),
                        });
                    }
                    items.push(Item::Host {
                        host: host.clone(),
                        depth,
                    });
                }
            }
        }
        if items.len() > 1 {
            items.insert(
                1,
                Item::Header {
                    label: String::new(),
                },
            );
        }
        self.items = items;
        if self.selected >= self.items.len() {
            self.selected = self.items.len().saturating_sub(1);
        }
        if matches!(self.items.get(self.selected), Some(Item::Header { .. })) {
            self.move_selection(1);
        }
    }

    pub fn select_first_host(&mut self) {
        if let Some(i) = self
            .items
            .iter()
            .position(|i| matches!(i, Item::Host { .. }))
        {
            self.selected = i;
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.items.is_empty() {
            return;
        }
        let n = self.items.len() as isize;
        let mut i = self.selected as isize;
        for _ in 0..n {
            i = (i + delta).clamp(0, n - 1);
            if !matches!(self.items[i as usize], Item::Header { .. }) {
                break;
            }
            if i == 0 || i == n - 1 {
                break;
            }
        }
        self.selected = i as usize;
    }

    pub fn selected_item(&self) -> Option<&Item> {
        self.items.get(self.selected)
    }

    pub fn selected_host(&self) -> Option<&Host> {
        match self.selected_item() {
            Some(Item::Host { host, .. }) => Some(host),
            _ => None,
        }
    }

    /// Catégorie du contexte : la catégorie sélectionnée ou celle de
    /// l'hôte sélectionné.
    pub fn context_category(&self) -> Option<Id> {
        match self.selected_item() {
            Some(Item::Category { id, .. }) => Some(*id),
            Some(Item::Host { host, .. }) => host.category_id,
            _ => None,
        }
    }

    /// Coche ou décoche l'hôte sélectionné. Sur une catégorie (ou avec
    /// `all`), coche toute la catégorie, ou la décoche si elle l'était déjà.
    pub fn toggle_mark(&mut self, all: bool) {
        let ids: Vec<Id> = match self.selected_item() {
            Some(Item::Host { host, .. }) if !all => vec![host.id],
            _ => self.context_hosts().iter().map(|h| h.id).collect(),
        };
        if ids.is_empty() {
            return;
        }
        if ids.iter().all(|id| self.marked.contains(id)) {
            for id in &ids {
                self.marked.remove(id);
            }
        } else {
            self.marked.extend(ids);
        }
        self.status = format!("{} machine(s) cochée(s).", self.marked.len());
    }

    /// Hôtes de la catégorie du contexte (sous-catégories comprises).
    fn context_hosts(&self) -> Vec<Host> {
        self.context_category()
            .and_then(|id| self.tree.path_of(id))
            .and_then(|p| self.tree.find_path(&p))
            .map(|n| Tree::all_hosts(n).into_iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Cibles d'une commande groupée : les hôtes cochés, sinon l'hôte
    /// sélectionné, sinon ceux de la catégorie sélectionnée.
    pub fn batch_targets(&self) -> Vec<Host> {
        if !self.marked.is_empty() {
            return self
                .tree
                .rows()
                .into_iter()
                .filter_map(|r| match r {
                    Row::Host { host, .. } if self.marked.contains(&host.id) => Some(host.clone()),
                    _ => None,
                })
                .collect();
        }
        match self.selected_item() {
            Some(Item::Host { host, .. }) => vec![host.clone()],
            _ => self.context_hosts(),
        }
    }

    /// Formulaire de lancement d'une commande groupée.
    pub fn batch_form(&self) -> Option<Form> {
        use rackline_core::batch::{PARALLEL_CHOICES, TIMEOUT_CHOICES, fmt_timeout};
        let targets = self.batch_targets();
        if targets.is_empty() {
            return None;
        }
        let mut names: Vec<&str> = targets.iter().take(4).map(|h| h.name.as_str()).collect();
        if targets.len() > 4 {
            names.push("…");
        }
        Some(Form {
            kind: FormKind::Batch,
            title: format!(" » Lancer une commande sur {} machine(s) ", targets.len()),
            fields: vec![
                Field::text("Commande", self.last_command.clone()),
                Field::choice(
                    "Parallèle",
                    "4",
                    PARALLEL_CHOICES.iter().map(|n| n.to_string()).collect(),
                ),
                Field::choice(
                    "Délai max",
                    "10 min",
                    TIMEOUT_CHOICES.iter().map(|s| fmt_timeout(*s)).collect(),
                ),
            ],
            focus: 0,
            error: None,
            note: Some(format!(
                "Cibles : {} · utilisateur de chaque fiche",
                names.join(", ")
            )),
        })
    }

    /// Lit le formulaire de commande groupée.
    pub fn read_batch_form(&self, form: &Form) -> Result<PendingBatch, String> {
        use rackline_core::batch::{TIMEOUT_CHOICES, fmt_timeout};
        let command = form.fields[0].value.trim().to_owned();
        if command.is_empty() {
            return Err("commande vide".into());
        }
        let parallel = form.fields[1].value.parse().unwrap_or(4);
        let timeout = TIMEOUT_CHOICES
            .iter()
            .find(|s| fmt_timeout(**s) == form.fields[2].value)
            .copied()
            .unwrap_or(600);
        Ok(PendingBatch {
            hosts: self.batch_targets(),
            command,
            parallel,
            timeout: Duration::from_secs(timeout),
        })
    }

    /// Lance la commande groupée dans un nouvel onglet.
    pub async fn launch_batch(&mut self, p: PendingBatch) {
        let batch = self
            .ws
            .run_batch(&p.hosts, &p.command, p.parallel, p.timeout)
            .await;
        self.last_command = p.command.clone();
        self.tabs.push(Tab {
            title: super::batch::tab_title(&p.command, p.hosts.len()),
            term: None,
            files: None,
            batch: Some(super::batch::BatchView::new(batch)),
        });
        self.active_tab = self.tabs.len() - 1;
        self.status = format!("Commande lancée sur {} machine(s).", p.hosts.len());
    }

    /// Range les événements des commandes groupées. Vrai si quelque chose
    /// a changé.
    pub fn pump_batches(&mut self) -> bool {
        let mut changed = false;
        for t in &mut self.tabs {
            if let Some(v) = &mut t.batch {
                changed |= v.batch.pump();
            }
        }
        changed
    }

    pub fn active_batch_mut(&mut self) -> Option<&mut super::batch::BatchView> {
        self.tabs.get_mut(self.active_tab)?.batch.as_mut()
    }

    pub fn toggle_collapse(&mut self) {
        if let Some(Item::Category { id, .. }) = self.selected_item() {
            let id = *id;
            if !self.collapsed.remove(&id) {
                self.collapsed.insert(id);
            }
            self.rebuild();
        }
    }

    /// Formulaire des réglages (tunnel WireGuard optionnel, verrouillage).
    pub fn settings_form(&self) -> Form {
        let c = &self.ws.config;
        let mut fields = super::tunnel_fields(&c.tunnel_input());
        fields.push(Field::text(
            "Verrou (min)",
            c.vault.lock_after_minutes.to_string(),
        ));
        fields.push(Field::text("Site", c.site.name.clone()));
        fields.push(Field::text("Port du lien", c.site.port.to_string()));
        Form {
            kind: FormKind::Settings,
            title: " Réglages · F3 importer un .conf ".into(),
            fields,
            focus: 0,
            error: None,
            note: self
                .ws
                .wg_public_key()
                .map(|pk| format!("Clé publique (à déclarer chez le pair) :\n{pk}")),
        }
    }

    /// Formulaire d'import d'hôtes.
    pub fn import_form(&self) -> Form {
        use rackline_core::import::Source;
        Form {
            kind: FormKind::Import,
            title: " Importer des hôtes ".into(),
            fields: vec![
                Field::choice(
                    "Source",
                    Source::ALL[0],
                    Source::ALL.iter().map(|s| (*s).to_owned()).collect(),
                ),
                Field::text("Fichier", Source::SshConfig.default_path()),
                Field::choice("Catégorie", "/", self.category_paths()),
            ],
            focus: 0,
            error: None,
            note: Some(
                "Mots de passe non importés. mRemoteNG : confCons.xml\n\
                 (Fichier > Exporter, sans chiffrement complet)."
                    .into(),
            ),
        }
    }

    pub fn category_paths(&self) -> Vec<String> {
        let mut v = vec!["/".to_owned()];
        fn walk(n: &rackline_core::tree::CategoryNode, prefix: &str, v: &mut Vec<String>) {
            let p = if prefix.is_empty() {
                n.category.name.clone()
            } else {
                format!("{prefix}/{}", n.category.name)
            };
            v.push(p.clone());
            for c in &n.children {
                walk(c, &p, v);
            }
        }
        for r in &self.tree.roots {
            walk(r, "", &mut v);
        }
        v
    }

    pub async fn credential_names(&self) -> Vec<String> {
        let mut v = vec!["-".to_owned()];
        if let Ok(c) = self.ws.credentials().await {
            v.extend(c.into_iter().map(|c| c.name));
        }
        v
    }

    pub async fn key_names(&self) -> Vec<String> {
        let mut v = vec!["-".to_owned()];
        if let Ok(k) = self.ws.ssh_keys().await {
            v.extend(k.into_iter().map(|k| k.name));
        }
        v
    }

    pub async fn host_form(&self, existing: Option<&Host>) -> Form {
        let kinds: Vec<String> = HostKind::ALL
            .iter()
            .map(|k| k.as_str().to_owned())
            .collect();
        let cat_path = existing
            .and_then(|h| h.category_id)
            .or(if existing.is_none() {
                self.context_category()
            } else {
                None
            })
            .and_then(|id| self.tree.path_of(id))
            .unwrap_or_else(|| "/".into());
        let creds = self.credential_names().await;
        let keys = self.key_names().await;
        let cred = match existing.and_then(|h| h.credential_id) {
            Some(id) => self
                .ws
                .db
                .credential(id)
                .await
                .map(|c| c.name)
                .unwrap_or("-".into()),
            None => "-".into(),
        };
        let public = match existing {
            Some(h) => self
                .ws
                .db
                .public_hosts()
                .await
                .unwrap_or_default()
                .into_iter()
                .find(|p| p.host_id == h.id)
                .map(|p| (p.public_name, p.public_group)),
            None => None,
        };
        let key = match existing.and_then(|h| h.ssh_key_id) {
            Some(id) => self
                .ws
                .db
                .ssh_key(id)
                .await
                .map(|k| k.name)
                .unwrap_or("-".into()),
            None => "-".into(),
        };
        // Un nouvel hôte est proposé sur le site de ce poste.
        let site = match existing {
            Some(h) => self.sites.iter().find(|s| Some(s.id) == h.site_id),
            None => self
                .sites
                .iter()
                .find(|s| s.name.to_lowercase() == self.ws.config.site.name.to_lowercase()),
        }
        .map_or(super::sites::SANS_SITE, |s| s.name.as_str());
        let sites = std::iter::once(super::sites::SANS_SITE.to_owned())
            .chain(self.sites.iter().map(|s| s.name.clone()))
            .collect();
        Form {
            kind: match existing {
                Some(h) => FormKind::EditHost(h.id),
                None => FormKind::AddHost,
            },
            title: match existing {
                Some(h) => format!(" Modifier {} ", h.name),
                None => " Nouvel hôte ".into(),
            },
            fields: vec![
                Field::text("Nom", existing.map(|h| h.name.clone()).unwrap_or_default()),
                Field::text(
                    "Adresse",
                    existing.map(|h| h.address.clone()).unwrap_or_default(),
                ),
                Field::text("Port", existing.map(|h| h.port).unwrap_or(22).to_string()),
                Field::choice(
                    "Type",
                    existing.map(|h| h.kind.as_str()).unwrap_or("linux"),
                    kinds,
                ),
                Field::choice("Catégorie", cat_path, self.category_paths()),
                Field::choice("Identifiant", cred, creds),
                Field::choice("Clé SSH", key, keys),
                Field::text(
                    "Notes",
                    existing.map(|h| h.notes.clone()).unwrap_or_default(),
                ),
            ]
            .into_iter()
            .chain(Self::public_fields(
                public.as_ref(),
                existing.map(|h| h.name.as_str()).unwrap_or_default(),
            ))
            .chain([Field::choice("Site", site, sites)])
            .collect(),
            focus: 0,
            error: None,
            note: None,
        }
    }

    /// Enregistre le formulaire ; rend un message d'erreur sinon.
    pub async fn submit(&mut self, form: &Form) -> Result<String, String> {
        let v = |i: usize| form.fields[i].value.trim().to_owned();
        match &form.kind {
            // Traitée à part : elle peut demander une confirmation.
            FormKind::Batch => Err("commande groupée : formulaire traité à part".into()),
            FormKind::AddHost | FormKind::EditHost(_) => {
                let port: u16 = v(2).parse().map_err(|_| "port invalide".to_owned())?;
                let kind: HostKind = v(3)
                    .parse()
                    .map_err(|e: rackline_core::Error| e.to_string())?;
                let category_id = if v(4) == "/" {
                    None
                } else {
                    self.tree.find_path(&v(4)).map(|n| n.category.id)
                };
                let creds = self.ws.credentials().await.map_err(|e| e.to_string())?;
                let credential_id = creds.iter().find(|c| c.name == v(5)).map(|c| c.id);
                let keys = self.ws.ssh_keys().await.map_err(|e| e.to_string())?;
                let ssh_key_id = keys.iter().find(|k| k.name == v(6)).map(|k| k.id);
                let new = NewHost {
                    category_id,
                    name: v(0),
                    address: v(1),
                    port,
                    kind,
                    credential_id,
                    ssh_key_id,
                    wg_profile_id: None,
                    notes: form.fields[7].value.clone(),
                    site_id: form
                        .fields
                        .iter()
                        .find(|f| f.label == "Site")
                        .and_then(|f| self.sites.iter().find(|s| s.name == f.value))
                        .map(|s| s.id),
                };
                let h = match form.kind {
                    FormKind::EditHost(id) => self.ws.db.update_host(id, &new).await,
                    _ => self.ws.db.create_host(&new).await,
                }
                .map_err(|e| e.to_string())?;
                if form.fields.len() > 10 {
                    let mut public = form.fields[8..11].to_vec();
                    if public[1].value.trim().is_empty() {
                        public[1].value = h.name.clone();
                    }
                    self.save_public(h.id, &public).await?;
                }
                self.reload().await.map_err(|e| e.to_string())?;
                if let Some(i) = self
                    .items
                    .iter()
                    .position(|it| matches!(it, Item::Host { host, .. } if host.id == h.id))
                {
                    self.selected = i;
                }
                Ok(format!("Hôte {} enregistré.", h.name))
            }
            FormKind::Import => {
                use rackline_core::import::{Source, expand_home, read};
                let source = Source::parse(&v(0)).map_err(|e| e.to_string())?;
                let hosts =
                    read(source, &expand_home(&v(1))).map_err(|e| format!("{} : {e}", v(1)))?;
                if hosts.is_empty() {
                    return Err("aucun hôte SSH trouvé dans ce fichier".into());
                }
                let target = if v(2) == "/" {
                    None
                } else {
                    self.tree.find_path(&v(2)).map(|n| n.category.id)
                };
                let report = self
                    .ws
                    .import_hosts(&hosts, target)
                    .await
                    .map_err(|e| e.to_string())?;
                self.reload().await.map_err(|e| e.to_string())?;
                Ok(report.summary())
            }
            FormKind::AddCategory => {
                let parent = if v(1) == "/" {
                    None
                } else {
                    self.tree.find_path(&v(1)).map(|n| n.category.id)
                };
                let c = self
                    .ws
                    .db
                    .create_category(parent, &v(0))
                    .await
                    .map_err(|e| e.to_string())?;
                self.reload().await.map_err(|e| e.to_string())?;
                Ok(format!("Catégorie {} créée.", c.name))
            }
            FormKind::EditCategory(id) => {
                let db = &self.ws.db;
                db.rename_category(*id, &v(0))
                    .await
                    .map_err(|e| e.to_string())?;
                let parent = if v(1) == "/" {
                    None
                } else {
                    self.tree.find_path(&v(1)).map(|n| n.category.id)
                };
                let current = db.category(*id).await.map_err(|e| e.to_string())?.parent_id;
                if parent != current {
                    db.move_category(*id, parent)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                self.reload().await.map_err(|e| e.to_string())?;
                Ok("Catégorie enregistrée.".into())
            }
            FormKind::AddCredential => {
                if v(0).is_empty() || v(1).is_empty() {
                    return Err("nom et utilisateur obligatoires".into());
                }
                self.ws
                    .db
                    .create_credential(self.ws.key(), &v(0), &v(1), &form.fields[2].value)
                    .await
                    .map_err(|e| e.to_string())?;
                self.reload().await.map_err(|e| e.to_string())?;
                Ok(format!(
                    "Identifiant {} enregistré (mot de passe chiffré).",
                    v(0)
                ))
            }
            FormKind::ImportKey => {
                let path = expand_home(&v(1));
                let private = zeroize::Zeroizing::new(
                    std::fs::read_to_string(&path).map_err(|e| format!("{path} : {e}"))?,
                );
                if !private.contains("PRIVATE KEY") {
                    return Err(format!("{path} n'est pas une clé privée"));
                }
                let pub_path = if v(2).is_empty() {
                    format!("{path}.pub")
                } else {
                    expand_home(&v(2))
                };
                let public =
                    std::fs::read_to_string(&pub_path).map_err(|e| format!("{pub_path} : {e}"))?;
                let public = public.trim();
                let key_type = public
                    .split_whitespace()
                    .next()
                    .unwrap_or("inconnu")
                    .to_owned();
                self.ws
                    .db
                    .create_ssh_key(self.ws.key(), &v(0), &key_type, public, &private)
                    .await
                    .map_err(|e| e.to_string())?;
                self.reload().await.map_err(|e| e.to_string())?;
                Ok(format!(
                    "Clé {} ({key_type}) importée, partie privée chiffrée.",
                    v(0)
                ))
            }
            FormKind::Upload | FormKind::Mkdir | FormKind::Rename => {
                let value = v(0);
                if value.is_empty() {
                    return Err("valeur vide".into());
                }
                let b = self
                    .active_files_mut()
                    .ok_or_else(|| "aucune session SFTP active".to_owned())?;
                let r = match form.kind {
                    FormKind::Upload => b.upload(std::path::Path::new(&value)).await,
                    FormKind::Mkdir => b.mkdir(&value).await,
                    _ => b.rename(&value).await,
                };
                r.map_err(|e| e.to_string())
            }
            FormKind::Backup => Err("formulaire traité à part".into()),
            FormKind::StatusSettings
            | FormKind::PublicHost(_)
            | FormKind::AddProbe
            | FormKind::EditProbe(_) => self.submit_status(form).await,
            FormKind::Settings => {
                let lock: u32 = v(super::TUNNEL_FIELDS)
                    .parse()
                    .map_err(|_| "délai de verrouillage invalide".to_owned())?;
                let input = super::read_tunnel(&form.fields[..super::TUNNEL_FIELDS])?;
                let port: u16 = v(super::TUNNEL_FIELDS + 2)
                    .parse()
                    .map_err(|_| "port du lien invalide".to_owned())?;
                let site = v(super::TUNNEL_FIELDS + 1);
                self.ws.apply_tunnel(&input).map_err(|e| e.to_string())?;
                self.ws.config.vault.lock_after_minutes = lock;
                self.ws.save_config().map_err(|e| e.to_string())?;
                let lien = &self.ws.config.site;
                if lien.name != site || lien.port != port {
                    if let Some(p) = self.passerelle.take() {
                        p.arreter().await;
                    }
                    let regle = self.ws.regler_site(&site, port).await;
                    self.lancer_passerelle().await;
                    regle.map_err(|e| e.to_string())?;
                    if let Some(e) = &self.passerelle_erreur {
                        return Err(e.clone());
                    }
                }
                Ok(match self.ws.wg_public_key() {
                    Some(pk) => format!(
                        "Réglages enregistrés. Clé publique WireGuard : {pk} (tunnel appliqué au prochain déverrouillage)."
                    ),
                    None => {
                        "Réglages enregistrés (le tunnel s'applique au prochain déverrouillage)."
                            .into()
                    }
                })
            }
        }
    }
}

/// Remplace `~` par le dossier personnel.
pub(super) fn expand_home(p: &str) -> String {
    match (p.strip_prefix("~/"), dirs_home()) {
        (Some(rest), Some(home)) => format!("{home}/{rest}"),
        _ => p.to_owned(),
    }
}

fn dirs_home() -> Option<String> {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()
}
