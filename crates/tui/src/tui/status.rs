//! `rl status` : vue en direct de toutes les machines enregistrées, à la
//! manière de `top`. Chaque hôte est relevé par SSH (sans agent), en
//! parallèle, à intervalle régulier.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Result;
use rackline_core::metrics::RemoteMetrics;
use rackline_core::model::{Host, HostKind, Id};
use rackline_core::poste::{self, Monitor, Snapshot};
use rackline_core::workspace::Workspace;
use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::Backend;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use tokio::sync::mpsc;

use super::ui::{ACCENT, MUTED, OK, PANEL, WARN};
use super::{Events, normalize};

/// Intervalle de relevé par défaut, et ses bornes (touches + et -).
pub const DEFAULT_INTERVAL: u64 = 5;
const MIN_INTERVAL: u64 = 2;
const MAX_INTERVAL: u64 = 60;
/// Relevés SSH simultanés au plus.
const MAX_IN_FLIGHT: usize = 16;

/// Ordre d'affichage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    /// Groupé par catégorie, dans l'ordre de l'arbre.
    Category,
    Cpu,
    Ram,
    Disk,
    Name,
}

/// Une machine et son dernier relevé.
pub struct Entry {
    pub host: Host,
    /// Chemin de sa catégorie (`Production/Web`), vide si aucune.
    pub group: String,
    pub last: Option<(RemoteMetrics, Instant)>,
    /// Dernière erreur, si elle est plus récente que le dernier relevé.
    pub error: Option<String>,
    pub loading: bool,
    pub asked: Option<Instant>,
}

/// État affiché pour une machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Online,
    Unreachable,
    NoCredential,
    Unsupported,
    Pending,
}

impl Entry {
    pub fn state(&self) -> State {
        if self.host.credential_id.is_none() && self.host.ssh_key_id.is_none() {
            State::NoCredential
        } else if matches!(self.host.kind, HostKind::Ios | HostKind::SwOs) {
            State::Unsupported
        } else if self.error.is_some() {
            State::Unreachable
        } else if self.last.is_some() {
            State::Online
        } else {
            State::Pending
        }
    }

    fn metrics(&self) -> Option<&RemoteMetrics> {
        self.last.as_ref().map(|(m, _)| m)
    }

    /// Clé de tri : plus grand d'abord, les machines sans valeur à la fin.
    fn key(&self, sort: Sort) -> Option<f64> {
        let m = self.metrics()?;
        match sort {
            Sort::Cpu => m.cpu.map(f64::from),
            Sort::Ram => m.mem_percent(),
            Sort::Disk => m.disk_percent(),
            Sort::Category | Sort::Name => None,
        }
    }
}

type Done = (Id, Result<RemoteMetrics, String>);

/// L'écran `rl status`.
pub struct StatusApp {
    pub ws: Workspace,
    pub entries: Vec<Entry>,
    pub sort: Sort,
    pub filter: String,
    pub filtering: bool,
    pub interval: Duration,
    /// Index (dans [`Self::visible`]) de la ligne choisie.
    pub selected: usize,
    pub monitor: Monitor,
    pub poste: Option<Snapshot>,
    poste_at: Instant,
    pub quit: bool,
    /// Hôte à ouvrir dans la TUI (touche Entrée).
    pub open: Option<Id>,
    tx: mpsc::UnboundedSender<Done>,
    rx: mpsc::UnboundedReceiver<Done>,
}

impl StatusApp {
    pub async fn new(ws: Workspace) -> Result<Self> {
        let tree = ws.tree().await?;
        let mut entries = Vec::new();
        for row in tree.rows() {
            if let rackline_core::tree::Row::Host { host, .. } = row {
                let group = host
                    .category_id
                    .and_then(|id| tree.path_of(id))
                    .unwrap_or_default();
                entries.push(Entry {
                    host: host.clone(),
                    group,
                    last: None,
                    error: None,
                    loading: false,
                    asked: None,
                });
            }
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let mut app = Self {
            ws,
            entries,
            sort: Sort::Category,
            filter: String::new(),
            filtering: false,
            interval: Duration::from_secs(DEFAULT_INTERVAL),
            selected: 0,
            monitor: Monitor::new(),
            poste: None,
            poste_at: Instant::now(),
            quit: false,
            open: None,
            tx,
            rx,
        };
        app.poste = Some(app.monitor.refresh());
        Ok(app)
    }

    /// Lance les relevés dus (au plus [`MAX_IN_FLIGHT`] à la fois) et
    /// relit ce poste quand l'intervalle est passé.
    pub async fn schedule(&mut self) {
        let mut in_flight = self.entries.iter().filter(|e| e.loading).count();
        for i in 0..self.entries.len() {
            if in_flight >= MAX_IN_FLIGHT {
                break;
            }
            let e = &self.entries[i];
            let due = e.asked.is_none_or(|t| t.elapsed() >= self.interval);
            if e.loading || !due || matches!(e.state(), State::NoCredential | State::Unsupported) {
                continue;
            }
            let host = e.host.clone();
            let job = self.ws.metrics_job(&host).await;
            let e = &mut self.entries[i];
            e.asked = Some(Instant::now());
            match job {
                Ok(job) => {
                    e.loading = true;
                    in_flight += 1;
                    let tx = self.tx.clone();
                    tokio::spawn(async move {
                        let _ = tx.send((host.id, job.await.map_err(|e| e.to_string())));
                    });
                }
                Err(err) => e.error = Some(err.to_string()),
            }
        }
        if self.poste_at.elapsed() >= self.interval {
            self.poste = Some(self.monitor.refresh());
            self.poste_at = Instant::now();
        }
    }

    /// Range les relevés terminés. Vrai si quelque chose a changé.
    pub fn pump(&mut self) -> bool {
        let mut changed = false;
        while let Ok((id, res)) = self.rx.try_recv() {
            if let Some(e) = self.entries.iter_mut().find(|e| e.host.id == id) {
                e.loading = false;
                match res {
                    Ok(m) => {
                        e.last = Some((m, Instant::now()));
                        e.error = None;
                    }
                    Err(err) => e.error = Some(err),
                }
                changed = true;
            }
        }
        changed
    }

    /// Lignes affichées, après filtre et tri (index dans `entries`).
    pub fn visible(&self) -> Vec<usize> {
        let q = self.filter.to_lowercase();
        let mut v: Vec<usize> = (0..self.entries.len())
            .filter(|&i| {
                let e = &self.entries[i];
                q.is_empty()
                    || [&e.host.name, &e.host.address, &e.group]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&q))
            })
            .collect();
        match self.sort {
            Sort::Category => {}
            Sort::Name => v.sort_by_key(|&i| self.entries[i].host.name.to_lowercase()),
            s => v.sort_by(|&a, &b| {
                let (ka, kb) = (self.entries[a].key(s), self.entries[b].key(s));
                kb.unwrap_or(-1.0).total_cmp(&ka.unwrap_or(-1.0))
            }),
        }
        v
    }

    fn selected_entry(&self) -> Option<&Entry> {
        self.visible().get(self.selected).map(|&i| &self.entries[i])
    }

    pub fn key(&mut self, k: KeyEvent) {
        if self.filtering {
            match k.code {
                KeyCode::Esc => {
                    self.filter.clear();
                    self.filtering = false;
                }
                KeyCode::Enter => self.filtering = false,
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Char(c) => self.filter.push(c),
                _ => {}
            }
            self.selected = 0;
            return;
        }
        let count = self.visible().len();
        match k.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => self.quit = true,
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1).min(count.saturating_sub(1));
            }
            KeyCode::Char('c') => self.sort = Sort::Cpu,
            KeyCode::Char('m') => self.sort = Sort::Ram,
            KeyCode::Char('d') => self.sort = Sort::Disk,
            KeyCode::Char('n') => self.sort = Sort::Name,
            KeyCode::Char('g') => self.sort = Sort::Category,
            KeyCode::Char('/') => self.filtering = true,
            KeyCode::Char('+') => {
                self.interval =
                    Duration::from_secs((self.interval.as_secs() + 1).min(MAX_INTERVAL));
            }
            KeyCode::Char('-') => {
                self.interval = Duration::from_secs(
                    self.interval.as_secs().saturating_sub(1).max(MIN_INTERVAL),
                );
            }
            KeyCode::Char('r') => {
                for e in &mut self.entries {
                    e.asked = None;
                }
            }
            KeyCode::Enter => self.open = self.selected_entry().map(|e| e.host.id),
            _ => {}
        }
    }
}

/// Boucle de l'écran : relevés, dessin, clavier.
pub async fn run_app<B: Backend>(
    terminal: &mut Terminal<B>,
    app: &mut StatusApp,
    events: &mut impl Events,
) -> Result<()> {
    while !app.quit && app.open.is_none() {
        app.schedule().await;
        app.pump();
        terminal.draw(|f| draw(f, app))?;
        if let Some(Event::Key(k)) = events.next(Duration::from_millis(250))?
            && k.kind == KeyEventKind::Press
        {
            app.key(normalize(k));
        }
    }
    Ok(())
}

// --- Dessin -------------------------------------------------------------------

const BAR: usize = 10;

fn color(p: f64) -> Color {
    if p > 85.0 {
        Color::Red
    } else if p > 60.0 {
        WARN
    } else {
        OK
    }
}

/// Barre `████░░░░░░  42 %`, ou des tirets sans valeur.
fn bar(p: Option<f64>, width: usize) -> Vec<Span<'static>> {
    match p {
        Some(p) => {
            let n = ((p / 100.0) * width as f64)
                .round()
                .clamp(0.0, width as f64) as usize;
            vec![
                Span::styled("█".repeat(n), Style::default().fg(color(p))),
                Span::styled("░".repeat(width - n), Style::default().fg(PANEL)),
                Span::styled(format!(" {p:>3.0} % "), Style::default().fg(color(p))),
            ]
        }
        None => vec![Span::styled(
            format!("{}{:>6} ", "░".repeat(width), "—"),
            Style::default().fg(PANEL),
        )],
    }
}

/// Système en court : « debian 12 », « pve 8.3.2 », « routeros 7.16.1 ».
pub fn short_os(m: &RemoteMetrics) -> String {
    if let Some(v) = m
        .model
        .as_deref()
        .and_then(|m| m.strip_prefix("Proxmox VE "))
    {
        return format!("pve {v}");
    }
    let Some(v) = m.version.as_deref() else {
        return "—".into();
    };
    let v = v.split(" · ").next().unwrap_or(v).replace("GNU/Linux ", "");
    let mut words = v.split_whitespace();
    let name = words.next().unwrap_or_default().to_lowercase();
    match words.find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit())) {
        Some(num) => format!("{name} {num}"),
        None => name,
    }
}

/// Uptime court : « 41 j », « 5 h », « 12 min ».
pub fn short_uptime(secs: u64) -> String {
    match (secs / 86_400, secs / 3600) {
        (0, 0) => format!("{} min", secs / 60),
        (0, h) => format!("{h} h"),
        (d, _) => format!("{d} j"),
    }
}

fn age(t: Instant) -> String {
    let s = t.elapsed().as_secs();
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{} min", s / 60)
    }
}

pub fn draw(f: &mut Frame, app: &StatusApp) {
    let [top, poste_area, _, head, body, detail, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .areas(f.area());

    // Résumé.
    let count = |s: State| app.entries.iter().filter(|e| e.state() == s).count();
    let mut summary = vec![
        Span::styled(
            " RackLine status ",
            Style::default().fg(Color::Black).bg(ACCENT).bold(),
        ),
        Span::raw(format!("  {} hôtes · ", app.entries.len())),
        Span::styled(
            format!("● {} en ligne", count(State::Online)),
            Style::default().fg(OK),
        ),
    ];
    for (s, text, c) in [
        (State::Unreachable, "injoignable", Color::Red),
        (State::Pending, "en attente", MUTED),
        (State::NoCredential, "sans identifiant", MUTED),
        (State::Unsupported, "non pris en charge", MUTED),
    ] {
        let n = count(s);
        if n > 0 {
            let mark = if s == State::Unreachable {
                "●"
            } else {
                "○"
            };
            summary.push(Span::raw(" · "));
            summary.push(Span::styled(
                format!("{mark} {n} {text}"),
                Style::default().fg(c),
            ));
        }
    }
    summary.push(Span::styled(
        format!("   rafraîchi toutes les {} s", app.interval.as_secs()),
        Style::default().fg(MUTED),
    ));
    f.render_widget(Paragraph::new(Line::from(summary)), top);

    // Ce poste et tunnel.
    let mut line = vec![Span::styled(" Ce poste ", Style::default().fg(MUTED))];
    if let Some(p) = &app.poste {
        line.push(Span::raw(format!("{}  CPU ", p.hostname)));
        line.extend(bar(Some(f64::from(p.cpu)), 6));
        line.push(Span::raw(" RAM "));
        line.extend(bar(Some(p.mem_percent()), 6));
    }
    line.push(Span::styled(" │ ", Style::default().fg(PANEL)));
    line.push(match app.ws.tunnel_status() {
        Some(st) if st.up() => Span::styled(
            format!(
                "tunnel WireGuard actif ({})",
                super::ui::handshake_text(st.handshake)
            ),
            Style::default().fg(OK),
        ),
        Some(_) => Span::styled(
            "tunnel WireGuard sans poignée de main",
            Style::default().fg(WARN),
        ),
        None => Span::styled("connexion directe", Style::default().fg(MUTED)),
    });
    f.render_widget(Paragraph::new(Line::from(line)), poste_area);

    // En-tête du tableau.
    let arrow = |s: Sort, t: &str| {
        if app.sort == s {
            format!("{t} ▼")
        } else {
            t.to_owned()
        }
    };
    let header = format!(
        "     {:<16}{:<10}{:<16}{:<17}{:<17}{:<17}{:>6}{:>8}   {}",
        arrow(Sort::Name, "HÔTE"),
        "TYPE",
        "SYSTÈME",
        arrow(Sort::Cpu, "CPU"),
        arrow(Sort::Ram, "RAM"),
        arrow(Sort::Disk, "DISQUE"),
        "CHARGE",
        "UPTIME",
        "RÉSEAU ↓ / ↑ (par s)",
    );
    f.render_widget(
        Paragraph::new(header).style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::Rgb(200, 210, 225))
                .bold(),
        ),
        head,
    );

    // Lignes.
    let visible = app.visible();
    let mut lines: Vec<Line> = Vec::new();
    let mut sel_line = 0;
    let mut group: Option<&str> = None;
    for (pos, &i) in visible.iter().enumerate() {
        let e = &app.entries[i];
        if app.sort == Sort::Category && group != Some(e.group.as_str()) {
            group = Some(&e.group);
            let name = if e.group.is_empty() {
                "Sans catégorie"
            } else {
                &e.group
            };
            lines.push(Line::from(Span::styled(
                format!(" ▾ {}", name.replace('/', " / ")),
                Style::default().fg(ACCENT).bold(),
            )));
        }
        if pos == app.selected {
            sel_line = lines.len();
        }
        lines.push(host_line(e, pos == app.selected));
    }
    if visible.is_empty() {
        lines.push(Line::from(Span::styled(
            if app.entries.is_empty() {
                "  Aucun hôte enregistré : ajoutez-en dans la TUI (rackline)."
            } else {
                "  Aucun hôte ne correspond au filtre."
            },
            Style::default().fg(MUTED),
        )));
    }
    let height = body.height as usize;
    let scroll = sel_line.saturating_sub(height.saturating_sub(1));
    f.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), body);

    // Détail de la machine choisie.
    let detail_line = match app.selected_entry() {
        Some(e) => detail_text(e),
        None => Line::raw(""),
    };
    f.render_widget(Paragraph::new(vec![Line::raw(""), detail_line]), detail);

    // Touches.
    let k = |key: &str, text: &str| {
        vec![
            Span::styled(
                format!(" {key} "),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Rgb(200, 210, 225)),
            ),
            Span::raw(format!(" {text}  ")),
        ]
    };
    let keys_line = if app.filtering {
        Line::from(vec![
            Span::styled(" Filtre : ", Style::default().fg(ACCENT)),
            Span::raw(format!("{}▏", app.filter)),
            Span::styled("   ↵ valider  Échap effacer", Style::default().fg(MUTED)),
        ])
    } else {
        let mut v = Vec::new();
        if !app.filter.is_empty() {
            v.push(Span::styled(
                format!(" filtre « {} » ", app.filter),
                Style::default().fg(WARN),
            ));
        }
        for (key, text) in [
            ("q", "quitter"),
            ("↑↓", "choisir"),
            ("c m d n", "trier CPU/RAM/disque/nom"),
            ("g", "grouper"),
            ("/", "filtrer"),
            ("+ -", "intervalle"),
            ("r", "relever"),
            ("↵", "ouvrir dans la TUI"),
        ] {
            v.extend(k(key, text));
        }
        Line::from(v)
    };
    f.render_widget(Paragraph::new(keys_line), keys);
}

fn host_line(e: &Entry, selected: bool) -> Line<'static> {
    let state = e.state();
    let (mark, mark_color) = match state {
        State::Online => ("●", OK),
        State::Unreachable => ("●", Color::Red),
        State::Pending => ("◌", WARN),
        State::NoCredential | State::Unsupported => ("○", MUTED),
    };
    let name_style = if selected {
        Style::default().bold().fg(Color::White)
    } else {
        Style::default()
    };
    let mut spans = vec![
        Span::styled(
            if selected { " ▶ " } else { "   " },
            Style::default().fg(ACCENT),
        ),
        Span::styled(format!("{mark} "), Style::default().fg(mark_color)),
        Span::styled(
            format!("{:<16}", super::ui::short_label(&e.host.name, 15)),
            name_style,
        ),
        Span::raw(format!("{:<10}", e.host.kind.to_string())),
    ];
    let muted = |s: String| Span::styled(s, Style::default().fg(MUTED));
    match (state, e.metrics()) {
        (State::NoCredential, _) => spans.push(muted(
            "sans identifiant : associez-en un dans la TUI".into(),
        )),
        (State::Unsupported, _) => spans.push(muted(format!(
            "métriques pas encore disponibles pour {}",
            e.host.kind
        ))),
        (State::Unreachable, None) => {
            spans.push(Span::styled("injoignable", Style::default().fg(Color::Red)))
        }
        (State::Pending, _) => spans.push(muted("relevé en cours…".into())),
        (_, Some(m)) => {
            spans.push(muted(format!(
                "{:<16}",
                super::ui::short_label(&short_os(m), 15)
            )));
            spans.extend(bar(m.cpu.map(f64::from), BAR));
            spans.extend(bar(m.mem_percent(), BAR));
            spans.extend(bar(m.disk_percent(), BAR));
            spans.push(Span::raw(format!(
                "{:>6}{:>8}   ",
                m.load
                    .map(|l| format!("{l:.2}"))
                    .unwrap_or_else(|| "—".into()),
                m.uptime.map(short_uptime).unwrap_or_else(|| "—".into()),
            )));
            spans.push(Span::raw(match (m.net_rx, m.net_tx) {
                (Some(rx), Some(tx)) => {
                    format!("{} / {}", poste::fmt_bytes(rx), poste::fmt_bytes(tx))
                }
                _ => "—".into(),
            }));
            if state == State::Unreachable {
                spans.push(Span::styled(
                    "  injoignable",
                    Style::default().fg(Color::Red),
                ));
            }
        }
        (State::Online, None) => {}
    }
    Line::from(spans)
}

fn detail_text(e: &Entry) -> Line<'static> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(err) = &e.error {
        parts.push(format!("injoignable : {err}"));
    }
    match e.metrics() {
        Some(m) => {
            if let Some(model) = &m.model {
                parts.push(model.clone());
            }
            if let Some(n) = m.cpus {
                parts.push(format!("CPU {n} cœurs"));
            }
            let pair = |u: Option<u64>, t: Option<u64>, label: &str| {
                Some(format!(
                    "{label} {} / {}",
                    poste::fmt_bytes(u?),
                    poste::fmt_bytes(t?)
                ))
            };
            parts.extend(pair(m.mem_used, m.mem_total, "RAM"));
            if m.swap_total.unwrap_or(0) > 0 {
                parts.extend(pair(m.swap_used, m.swap_total, "swap"));
            }
            parts.extend(pair(m.disk_used, m.disk_total, "disque /"));
            if let Some(t) = m.temp {
                parts.push(format!("{t:.0} °C"));
            }
            if let Some((_, at)) = &e.last {
                parts.push(format!("relevé il y a {}", age(*at)));
            }
        }
        None if e.error.is_none() => parts.push(format!("{}:{}", e.host.address, e.host.port)),
        None => {}
    }
    Line::from(vec![
        Span::styled(
            format!(" Détail {} : ", e.host.name),
            Style::default().fg(MUTED),
        ),
        Span::raw(parts.join(" · ")),
    ])
}

/// Lance `rl status` : déverrouillage, puis la vue. Rend l'hôte à ouvrir
/// dans la TUI si l'utilisateur a appuyé sur Entrée.
pub async fn status_loop<B: Backend>(
    terminal: &mut Terminal<B>,
    path: &Path,
    events: &mut impl Events,
) -> Result<Option<(Workspace, Id)>> {
    let ws = if path.exists() {
        super::unlock_screen(terminal, path, events, None).await?
    } else {
        super::setup_screen(terminal, path, events).await?
    };
    let Some(ws) = ws else { return Ok(None) };
    let mut app = StatusApp::new(ws).await?;
    run_app(terminal, &mut app, events).await?;
    Ok(app.open.map(|id| (app.ws, id)))
}

/// Pour les tests : métriques par hôte.
#[cfg(test)]
pub fn by_name(app: &StatusApp) -> std::collections::HashMap<String, State> {
    app.entries
        .iter()
        .map(|e| (e.host.name.clone(), e.state()))
        .collect()
}
