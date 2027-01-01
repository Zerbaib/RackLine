//! Dessin de la TUI.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph, Tabs, Wrap,
};

use rackline_core::cache::{self, EventKind, LinkState};
use rackline_core::poste::{self, Snapshot};

use super::app::{App, HostMetrics, Item, Mode};

pub const ACCENT: Color = Color::Rgb(94, 200, 230);
pub const MUTED: Color = Color::Rgb(120, 130, 145);
pub const PANEL: Color = Color::Rgb(70, 80, 95);
pub const OK: Color = Color::Rgb(110, 210, 120);
pub const WARN: Color = Color::Rgb(235, 185, 80);
pub const BAD: Color = Color::Rgb(229, 96, 106);

pub(super) fn block(title: &str) -> Block<'_> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(PANEL))
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(ACCENT).bold(),
        ))
}

/// Zones principales : barre du haut, bandeau hors ligne (vide si la base
/// répond), arbre, panneau de droite, barre du bas.
fn layout(area: Rect, banner: bool) -> [Rect; 5] {
    let [top, band, body, bottom] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(u16::from(banner)),
        Constraint::Min(5),
        Constraint::Length(1),
    ])
    .areas(area);
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(34), Constraint::Percentage(66)]).areas(body);
    [top, band, left, right, bottom]
}

/// Zone d'un terminal de session, cadre exclu, pour un écran `area`.
pub fn term_area(area: Rect, banner: bool) -> Rect {
    let [_, _, _, right, _] = layout(area, banner);
    let [_, content] = Layout::vertical([Constraint::Length(1), Constraint::Min(3)]).areas(right);
    Block::default().borders(Borders::ALL).inner(content)
}

pub fn draw(f: &mut Frame, app: &App) {
    let link = app.ws.link_state();
    let [top, band, left, right, bottom] = layout(f.area(), !link.is_online());
    draw_top(f, app, top);
    draw_banner(f, app, link, band);
    draw_tree(f, app, left);
    draw_right(f, app, right);
    draw_bottom(f, app, bottom);
    draw_toast(f, app, right);

    match &app.mode {
        Mode::Form(form) => draw_form(f, form),
        Mode::Confirm { question, .. } => draw_confirm(f, question),
        Mode::Help => draw_help(f),
        Mode::Vault { selected } => draw_vault(f, app, *selected),
        Mode::Journal => draw_journal(f, app),
        Mode::Sites { selected } => super::sites::draw(f, app, *selected),
        Mode::StatusPage { selected } => super::pagestatut::draw(f, app, *selected),
        _ => {}
    }
}

/// Segment « MariaDB » de la barre du haut.
fn db_span(app: &App, link: LinkState) -> Span<'static> {
    let c = &app.ws.config.database;
    match link {
        LinkState::Online => Span::styled(
            format!("● MariaDB {}@{} ", c.name, c.host),
            Style::default().fg(OK),
        ),
        LinkState::Cached { until, .. } => Span::styled(
            format!(
                "▲ MariaDB injoignable · cache encore {} ",
                cache::duration(until - cache::now())
            ),
            Style::default().fg(WARN),
        ),
        LinkState::Expired { .. } => Span::styled(
            "✖ MariaDB hors ligne · cache expiré ".to_owned(),
            Style::default().fg(BAD),
        ),
    }
}

/// « dans 24 s » jusqu'au prochain essai.
fn next_probe_text(app: &App) -> String {
    app.ws
        .next_probe()
        .map(|t| format!("dans {}", cache::duration(t - cache::now())))
        .unwrap_or_else(|| "en cours".into())
}

/// Bandeau sous la barre du haut quand la base ne répond pas.
fn draw_banner(f: &mut Frame, app: &App, link: LinkState, area: Rect) {
    let now = cache::now();
    let (text, fg, bg) = match link {
        LinkState::Online => return,
        LinkState::Cached { since, .. } => (
            format!(
                " ▲ Base injoignable depuis {} : travail sur le cache (copie de {}), modifications bloquées · nouvel essai {} · R réessayer · J journal",
                cache::clock(since),
                cache::clock(app.ws.cache_taken()),
                next_probe_text(app)
            ),
            Color::Black,
            WARN,
        ),
        LinkState::Expired { since } => (
            format!(
                " ✖ Base hors ligne depuis {} ({}), cache expiré à {} · prochain essai {} (toutes les 5 min) · R réessayer · J journal",
                cache::clock(since),
                cache::duration(now - since),
                cache::clock(app.ws.cache_taken() + cache::CACHE_TTL),
                next_probe_text(app)
            ),
            Color::White,
            BAD,
        ),
    };
    f.render_widget(
        Paragraph::new(text).style(Style::default().fg(fg).bg(bg).bold()),
        area,
    );
}

fn event_style(kind: EventKind) -> (&'static str, Color) {
    match kind {
        EventKind::Down => ("▲", WARN),
        EventKind::Expired => ("✖", BAD),
        EventKind::Back => ("✓", OK),
    }
}

/// Alerte de la liaison, en bas à droite, quelques secondes.
fn draw_toast(f: &mut Frame, app: &App, right: Rect) {
    let Some((e, at)) = &app.toast else { return };
    if at.elapsed() >= super::app::TOAST || right.width < 20 || right.height < 7 {
        return;
    }
    let (icon, color) = event_style(e.kind);
    let title = match e.kind {
        EventKind::Down => "Base MariaDB injoignable",
        EventKind::Expired => "Cache expiré",
        EventKind::Back => "Base MariaDB de retour",
    };
    let w = 60.min(right.width - 2);
    let area = Rect {
        x: right.x + right.width - w - 1,
        y: right.y + right.height - 6,
        width: w,
        height: 5,
    };
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                format!("{icon} {title}"),
                Style::default().fg(color).bold(),
            )),
            Line::from(Span::styled(
                format!("{} · {}", cache::clock(e.at), e.message),
                Style::default().fg(MUTED),
            )),
        ])
        .wrap(Wrap { trim: true })
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(color)),
        ),
        area,
    );
}

/// Journal de la liaison avec la base (touche J).
fn draw_journal(f: &mut Frame, app: &App) {
    let area = centered(f.area(), 110, 20);
    f.render_widget(Clear, area);
    let journal = app.ws.link_journal();
    let mut lines: Vec<Line> = journal
        .iter()
        .rev()
        .map(|e| {
            let (icon, color) = event_style(e.kind);
            Line::from(vec![
                Span::styled(
                    format!(" {}  ", cache::clock(e.at)),
                    Style::default().fg(MUTED),
                ),
                Span::styled(format!("{icon} {}", e.message), Style::default().fg(color)),
            ])
        })
        .collect();
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            " Aucune panne de la base depuis le déverrouillage.",
            Style::default().fg(MUTED),
        )));
    }
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        " Les sessions déjà ouvertes restent utilisables. R réessayer · Échap fermer",
        Style::default().fg(MUTED),
    )));
    f.render_widget(
        Paragraph::new(lines).block(block("Journal de la base")),
        area,
    );
}

/// Âge de la dernière poignée de main WireGuard.
pub(crate) fn handshake_text(d: Option<std::time::Duration>) -> String {
    match d.map(|d| d.as_secs()) {
        None => "jamais".into(),
        Some(s) if s < 60 => format!("poignée il y a {s} s"),
        Some(s) => format!("poignée il y a {} min", s / 60),
    }
}

fn draw_top(f: &mut Frame, app: &App, area: Rect) {
    let c = &app.ws.config;
    let tunnel = match app.ws.tunnel_status() {
        Some(st) if st.up() => Span::styled(
            format!(
                "● wg {} · {} ",
                c.tunnel.address,
                handshake_text(st.handshake)
            ),
            Style::default().fg(OK),
        ),
        Some(_) => Span::styled(
            format!("◌ wg {} · sans poignée de main ", c.tunnel.address),
            Style::default().fg(WARN),
        ),
        None if c.tunnel.enabled => Span::styled(
            "◌ tunnel activé au prochain déverrouillage ",
            Style::default().fg(WARN),
        ),
        None => Span::styled("○ direct (tunnel désactivé) ", Style::default().fg(MUTED)),
    };
    let mut line = vec![
        Span::styled(
            " RACKLINE ",
            Style::default().fg(Color::Black).bg(ACCENT).bold(),
        ),
        Span::raw("  "),
        tunnel,
        Span::styled("│ ", Style::default().fg(PANEL)),
        db_span(app, app.ws.link_state()),
        Span::styled("│ ", Style::default().fg(PANEL)),
    ];
    line.extend(super::sites::barre(app));
    line.extend([
        Span::styled(
            format!(
                "⌂ {} ",
                app.poste
                    .as_ref()
                    .map(Snapshot::summary)
                    .unwrap_or_default()
            ),
            Style::default().fg(OK),
        ),
        Span::styled("│ ", Style::default().fg(PANEL)),
        Span::styled("◇ coffre ouvert ", Style::default().fg(WARN)),
        Span::styled("│ ", Style::default().fg(PANEL)),
        Span::styled(
            if app.public_count > 0 {
                format!("◉ statut : {} public(s) ", app.public_count)
            } else {
                String::new()
            },
            Style::default().fg(OK),
        ),
        Span::styled(
            if app.public_count > 0 { "│ " } else { "" },
            Style::default().fg(PANEL),
        ),
        Span::styled(
            "? aide  / rechercher  h ce poste  v coffre  S réglages  N sites  B sauvegarde  L verrouiller",
            Style::default().fg(MUTED),
        ),
    ]);
    let line = Line::from(line);
    f.render_widget(
        Paragraph::new(line).style(Style::default().bg(Color::Rgb(25, 30, 38))),
        area,
    );
}

fn draw_tree(f: &mut Frame, app: &App, area: Rect) {
    let title = if matches!(app.ws.link_state(), LinkState::Expired { .. }) {
        "Hôtes — indisponibles : base hors ligne, cache expiré".to_owned()
    } else if app.search.is_empty() {
        "Hôtes".to_owned()
    } else {
        format!("Hôtes — « {} »", app.search)
    };
    let items: Vec<ListItem> = app
        .items
        .iter()
        .map(|it| match it {
            Item::Poste => {
                let mut spans = vec![Span::styled(
                    format!(
                        "⌂ Ce poste — {}",
                        app.poste
                            .as_ref()
                            .map(|p| p.hostname.as_str())
                            .unwrap_or("")
                    ),
                    Style::default().fg(ACCENT).bold(),
                )];
                if let Some(p) = &app.poste {
                    spans.push(Span::styled(
                        format!("  CPU {:.0} %  RAM {:.0} %", p.cpu, p.mem_percent()),
                        Style::default().fg(MUTED),
                    ));
                }
                ListItem::new(Line::from(spans))
            }
            Item::Category {
                name,
                depth,
                collapsed,
                count,
                ..
            } => ListItem::new(Line::from(vec![
                Span::raw("  ".repeat(*depth)),
                Span::styled(
                    if *collapsed { "▸ " } else { "▾ " },
                    Style::default().fg(ACCENT),
                ),
                Span::styled(name.clone(), Style::default().bold()),
                Span::styled(format!(" ({count})"), Style::default().fg(MUTED)),
            ])),
            Item::Host { host, depth } => ListItem::new(Line::from(vec![
                Span::raw("  ".repeat(*depth)),
                if app.marked.is_empty() {
                    Span::raw("")
                } else if app.marked.contains(&host.id) {
                    Span::styled("☑ ", Style::default().fg(OK))
                } else {
                    Span::styled("☐ ", Style::default().fg(MUTED))
                },
                Span::styled(
                    "● ",
                    Style::default().fg(match app.metrics.get(&host.id) {
                        Some(HostMetrics::Ready(..)) => OK,
                        Some(HostMetrics::Failed(..)) => Color::Red,
                        _ => MUTED,
                    }),
                ),
                Span::raw(host.name.clone()),
                Span::styled(format!("  {}", host.address), Style::default().fg(MUTED)),
            ])),
            Item::Header { label } if label.is_empty() => ListItem::new(Line::from(Span::styled(
                "─".repeat(area.width.saturating_sub(4) as usize),
                Style::default().fg(PANEL),
            ))),
            Item::Header { label } => ListItem::new(Line::from(Span::styled(
                label.clone(),
                Style::default().fg(MUTED).add_modifier(Modifier::ITALIC),
            ))),
        })
        .collect();
    let list = List::new(items)
        .block(block(&title))
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(40, 60, 80))
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▌");
    let mut state = ListState::default().with_selected(Some(app.selected));
    f.render_stateful_widget(list, area, &mut state);
}

/// Cadre d'un onglet de session : shell ou SFTP. Le cadre actif est
/// marqué ● et souligné en couleur quand la vue est divisée.
fn draw_tab(f: &mut Frame, app: &App, i: usize, area: Rect) {
    let tab = &app.tabs[i];
    let active = i == app.active_tab;
    let mark = if app.split && active { "● " } else { "" };
    let hint = if app.split {
        "Alt+O autre cadre"
    } else {
        "Alt+1 arbre · Alt+X fermer"
    };
    let title = match (&tab.term, &tab.files) {
        (Some(t), _) => match &t.ended {
            Some(end) => format!("{mark}{} — {end} (w ferme)", tab.title),
            None => format!("{mark}{} — {hint}", tab.title),
        },
        (None, Some(b)) => format!(
            "{mark}{} — {} élément(s) · {hint}",
            tab.title,
            b.entries.len()
        ),
        (None, None) => tab.title.clone(),
    };
    let mut bl = block(&title);
    if app.split && active {
        bl = bl.border_style(Style::default().fg(ACCENT));
    }
    let inner = bl.inner(area);
    f.render_widget(bl, area);
    if let Some(t) = &tab.term {
        super::term::render(t.parser.screen(), inner, f.buffer_mut());
    } else if let Some(b) = &tab.files {
        super::files::render(b, inner, f.buffer_mut());
    } else if let Some(b) = &tab.batch {
        super::batch::render(b, inner, f.buffer_mut());
    }
}

fn draw_right(f: &mut Frame, app: &App, area: Rect) {
    let [tabs_area, content] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(3)]).areas(area);
    let titles: Vec<Line> = app
        .tabs
        .iter()
        .enumerate()
        .map(|(i, t)| Line::from(format!(" {} {} ", i + 1, t.title)))
        .collect();
    f.render_widget(
        Tabs::new(titles)
            .select(app.active_tab)
            .style(Style::default().fg(MUTED))
            .highlight_style(Style::default().fg(Color::Black).bg(ACCENT))
            .divider(""),
        tabs_area,
    );

    if app.active_tab > 0 {
        match app.partner_tab() {
            Some(p) => {
                let [a, b] = Layout::horizontal([Constraint::Percentage(50); 2]).areas(content);
                // L'onglet actif garde sa place (à gauche s'il précède).
                let (l, r) = if app.active_tab < p {
                    (app.active_tab, p)
                } else {
                    (p, app.active_tab)
                };
                draw_tab(f, app, l, a);
                draw_tab(f, app, r, b);
            }
            None => draw_tab(f, app, app.active_tab, content),
        }
        return;
    }
    match app.selected_item() {
        Some(Item::Poste) => match &app.poste {
            Some(p) => draw_poste(f, app, p, content),
            None => f.render_widget(
                Paragraph::new("Relevé en cours…").block(block("Ce poste")),
                content,
            ),
        },
        Some(Item::Host { host, .. }) => {
            let [card, stats] =
                Layout::vertical([Constraint::Length(11), Constraint::Min(4)]).areas(content);
            let cat = host
                .category_id
                .and_then(|id| app.tree.path_of(id))
                .unwrap_or_else(|| "—".into());
            let cred = host
                .credential_id
                .and_then(|id| app.creds.get(&id))
                .map(|(n, u)| format!("{n} ({u})"))
                .unwrap_or_else(|| "—".into());
            let key = host
                .ssh_key_id
                .and_then(|id| app.keys.get(&id).cloned())
                .unwrap_or_else(|| "—".into());
            let row = |k: &str, v: String| {
                Line::from(vec![
                    Span::styled(format!("{k:<12}"), Style::default().fg(MUTED)),
                    Span::raw(v),
                ])
            };
            let lines = vec![
                row("Adresse", format!("{}:{}", host.address, host.port)),
                row("Type", host.kind.to_string()),
                row("Catégorie", cat),
                row("Site", app.site_de(host.site_id)),
                row("Identifiant", cred),
                row("Clé SSH", key),
                row(
                    "Notes",
                    if host.notes.is_empty() {
                        "—".into()
                    } else {
                        host.notes.clone()
                    },
                ),
                Line::raw(""),
                Line::from(Span::styled(
                    "↵ connecter   e éditer   d supprimer   t nouvel onglet",
                    Style::default().fg(MUTED),
                )),
            ];
            f.render_widget(
                Paragraph::new(lines)
                    .block(block(&host.name))
                    .wrap(Wrap { trim: true }),
                card,
            );
            let stats_lines = metrics_lines(app.metrics.get(&host.id), stats.width);
            f.render_widget(
                Paragraph::new(stats_lines)
                    .block(block("Métriques"))
                    .wrap(Wrap { trim: true }),
                stats,
            );
        }
        Some(Item::Category { name, count, .. }) => {
            let lines = vec![
                Line::raw(format!(
                    "{count} hôte(s) dans cette catégorie et ses sous-catégories."
                )),
                Line::raw(""),
                Line::from(Span::styled(
                    "a ajouter un hôte ici   c sous-catégorie   r renommer   d supprimer   espace replier",
                    Style::default().fg(MUTED),
                )),
            ];
            f.render_widget(
                Paragraph::new(lines)
                    .block(block(name))
                    .wrap(Wrap { trim: true }),
                content,
            );
        }
        _ => {
            let lines = vec![
                Line::raw("Aucun hôte pour l'instant."),
                Line::raw(""),
                Line::raw("a  ajouter un hôte"),
                Line::raw("c  créer une catégorie"),
            ];
            f.render_widget(Paragraph::new(lines).block(block("Bienvenue")), content);
        }
    }
}

/// Lignes du bloc « Métriques » d'un hôte.
pub fn metrics_lines(state: Option<&HostMetrics>, width: u16) -> Vec<Line<'static>> {
    let row = |k: &str, v: String| {
        Line::from(vec![
            Span::styled(format!("{k:<8}"), Style::default().fg(MUTED)),
            Span::raw(v),
        ])
    };
    let size = |u: Option<u64>, t: Option<u64>| match (u, t) {
        (Some(u), Some(t)) => Some(format!(
            " {} / {}",
            poste::fmt_bytes(u),
            poste::fmt_bytes(t)
        )),
        _ => None,
    };
    match state {
        Some(HostMetrics::Ready(m, at)) => {
            let dash = || "—".to_owned();
            vec![
                row("Modèle", m.model.clone().unwrap_or_else(dash)),
                row("Système", m.version.clone().unwrap_or_else(dash)),
                row(
                    "Uptime",
                    m.uptime.map(poste::fmt_uptime).unwrap_or_else(dash),
                ),
                gauge_line("CPU", m.cpu.map(f64::from), width),
                gauge_text("RAM", m.mem_percent(), width, size(m.mem_used, m.mem_total)),
                gauge_text(
                    "Disque",
                    m.disk_percent(),
                    width,
                    size(m.disk_used, m.disk_total),
                ),
                row(
                    "Temp.",
                    m.temp.map(|t| format!("{t:.0} °C")).unwrap_or_else(dash),
                ),
                Line::from(Span::styled(
                    format!(
                        "relevé il y a {} s · m pour rafraîchir",
                        at.elapsed().as_secs()
                    ),
                    Style::default().fg(MUTED),
                )),
            ]
        }
        Some(HostMetrics::Failed(e, _)) => vec![
            Line::from(Span::styled(
                format!("Relevé impossible : {e}"),
                Style::default().fg(Color::Red),
            )),
            Line::from(Span::styled("m pour réessayer", Style::default().fg(MUTED))),
        ],
        _ => vec![
            gauge_line("CPU", None, width),
            gauge_line("RAM", None, width),
            gauge_line("Disque", None, width),
            Line::from(Span::styled(
                "Relevé sans agent en cours (SSH)…",
                Style::default().fg(MUTED),
            )),
        ],
    }
}

/// Jauge texte `CPU  ████████░░░░  42 %`.
pub fn gauge_line(label: &str, pct: Option<f64>, width: u16) -> Line<'static> {
    gauge_text(label, pct, width, pct.map(|p| format!(" {p:>5.1} %")))
}

/// Jauge avec un texte libre à droite (`13,1 / 32 Go`).
pub fn gauge_text(
    label: &str,
    pct: Option<f64>,
    width: u16,
    text: Option<String>,
) -> Line<'static> {
    let bar_w = (width as usize).saturating_sub(24).clamp(10, 50);
    let label = short_label(label, 8);
    match pct {
        Some(p) => {
            let filled = ((p / 100.0) * bar_w as f64).round() as usize;
            let color = if p > 85.0 {
                Color::Red
            } else if p > 60.0 {
                WARN
            } else {
                OK
            };
            Line::from(vec![
                Span::styled(format!("{label:<8}"), Style::default().fg(MUTED)),
                Span::styled("█".repeat(filled.min(bar_w)), Style::default().fg(color)),
                Span::styled(
                    "░".repeat(bar_w - filled.min(bar_w)),
                    Style::default().fg(PANEL),
                ),
                Span::raw(text.unwrap_or_default()),
            ])
        }
        None => Line::from(vec![
            Span::styled(format!("{label:<8}"), Style::default().fg(MUTED)),
            Span::styled("░".repeat(bar_w), Style::default().fg(PANEL)),
            Span::styled("     —", Style::default().fg(MUTED)),
        ]),
    }
}

/// Libellé coupé à `max` caractères (`/opt/clau…`), pour garder les
/// jauges alignées.
pub fn short_label(label: &str, max: usize) -> String {
    if label.chars().count() <= max {
        label.to_owned()
    } else {
        let mut s: String = label.chars().take(max - 1).collect();
        s.push('…');
        s
    }
}

/// Barres verticales d'une ligne : `▁▃█▂`, chaque valeur sur `max`.
pub fn spark(values: impl IntoIterator<Item = f64>, max: f64) -> String {
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    values
        .into_iter()
        .map(|v| {
            let r = if max > 0.0 {
                (v / max).clamp(0.0, 1.0)
            } else {
                0.0
            };
            BARS[(r * 7.0).round() as usize]
        })
        .collect()
}

/// Panneau « Ce poste » : système, ressources, réseau et capteurs.
fn draw_poste(f: &mut Frame, app: &App, p: &Snapshot, area: Rect) {
    let res_h = 2 + 4 + p.disks.len() as u16;
    let [info, res, bottom] = Layout::vertical([
        Constraint::Length(6),
        Constraint::Length(res_h),
        Constraint::Min(4),
    ])
    .areas(area);
    let row = |k: &str, v: String| {
        Line::from(vec![
            Span::styled(format!("{k:<10}"), Style::default().fg(MUTED)),
            Span::raw(v),
        ])
    };
    let info_lines = vec![
        row("Système", format!("{} · noyau {}", p.os, p.kernel)),
        row(
            "CPU",
            format!(
                "{} · {} cœurs / {} threads",
                p.cpu_model, p.cores, p.threads
            ),
        ),
        row("Uptime", poste::fmt_uptime(p.uptime)),
        row(
            "Charge",
            p.load
                .map(|l| format!("{}  (1, 5, 15 min)", poste::fmt_load(l)))
                .unwrap_or_else(|| "—".into()),
        ),
    ];
    f.render_widget(
        Paragraph::new(info_lines).block(block(&format!(
            "⌂ {} — machine qui héberge Rackline",
            p.hostname
        ))),
        info,
    );

    let w = res.width;
    let mut lines = vec![
        gauge_line("CPU", Some(f64::from(p.cpu)), w),
        Line::from(vec![
            Span::raw(" ".repeat(8)),
            Span::styled(
                spark(p.cpu_threads.iter().map(|c| f64::from(*c)), 100.0),
                Style::default().fg(ACCENT),
            ),
            Span::styled("  par thread", Style::default().fg(MUTED)),
        ]),
        gauge_text(
            "RAM",
            Some(p.mem_percent()),
            w,
            Some(format!(
                " {} / {}",
                poste::fmt_bytes(p.mem_used),
                poste::fmt_bytes(p.mem_total)
            )),
        ),
        gauge_text(
            "Swap",
            Some(poste::percent(p.swap_used, p.swap_total)),
            w,
            Some(format!(
                " {} / {}",
                poste::fmt_bytes(p.swap_used),
                poste::fmt_bytes(p.swap_total)
            )),
        ),
    ];
    for d in &p.disks {
        lines.push(gauge_text(
            &d.mount,
            Some(poste::percent(d.used, d.total)),
            w,
            Some(format!(
                " {} / {}",
                poste::fmt_bytes(d.used),
                poste::fmt_bytes(d.total)
            )),
        ));
    }
    f.render_widget(Paragraph::new(lines).block(block("Ressources")), res);

    let [net, sensors] =
        Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(bottom);
    let mut net_lines: Vec<Line> = p
        .net
        .iter()
        .map(|n| {
            Line::from(vec![
                Span::raw(format!("{:<10}", n.name)),
                Span::styled(
                    format!("↓ {:<12}", poste::fmt_rate(n.rx)),
                    Style::default().fg(OK),
                ),
                Span::styled(
                    format!("↑ {}", poste::fmt_rate(n.tx)),
                    Style::default().fg(ACCENT),
                ),
            ])
        })
        .collect();
    let max = app.rx_history.iter().copied().max().unwrap_or(0) as f64;
    net_lines.push(Line::raw(""));
    net_lines.push(Line::from(vec![
        Span::styled("↓ ", Style::default().fg(MUTED)),
        Span::styled(
            spark(app.rx_history.iter().map(|v| *v as f64), max),
            Style::default().fg(OK),
        ),
        Span::styled("  60 s", Style::default().fg(MUTED)),
    ]));
    f.render_widget(Paragraph::new(net_lines).block(block("Réseau")), net);

    let mut s_lines: Vec<Line> = p
        .sensors
        .iter()
        .map(|s| row(&s.label, s.value.clone()))
        .collect();
    if let Some(wt) = p.power_watts {
        s_lines.push(row("Conso", format!("{wt:.0} W (RAPL)")));
    }
    if s_lines.is_empty() {
        s_lines.push(Line::from(Span::styled(
            "Aucun capteur lisible (machine virtuelle ?)",
            Style::default().fg(MUTED),
        )));
    }
    f.render_widget(Paragraph::new(s_lines).block(block("Capteurs")), sensors);
}

fn draw_bottom(f: &mut Frame, app: &App, area: Rect) {
    let line = match &app.mode {
        Mode::Search => Line::from(vec![
            Span::styled(" / ", Style::default().fg(Color::Black).bg(ACCENT)),
            Span::raw(format!(" {}▏", app.search)),
            Span::styled("   ↵ valider  Échap effacer", Style::default().fg(MUTED)),
        ]),
        _ => Line::from(vec![
            Span::styled(
                format!(" {} ", app.status),
                Style::default().fg(Color::White),
            ),
            Span::styled(
                format!(
                    "│ {} hôte(s) │ {} session(s) │ ⌂ {} │ ↵ connecter  t onglet  f fichiers  x commande  / chercher  a ajouter  c catégorie  e éditer  L verrouiller  q quitter",
                    app.tree
                        .roots
                        .iter()
                        .map(|r| rackline_core::tree::Tree::all_hosts(r).len())
                        .sum::<usize>()
                        + app.tree.uncategorized.len(),
                    app.tabs.len() - 1,
                    app.poste
                        .as_ref()
                        .map(|p| format!("CPU {:.0} % RAM {:.0} %", p.cpu, p.mem_percent()))
                        .unwrap_or_default()
                ),
                Style::default().fg(MUTED),
            ),
        ]),
    };
    f.render_widget(
        Paragraph::new(line).style(Style::default().bg(Color::Rgb(25, 30, 38))),
        area,
    );
}

pub(super) fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.saturating_sub(2));
    let h = h.min(area.height.saturating_sub(2));
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

/// Assistant du premier lancement, sur fond vide.
pub fn draw_setup(f: &mut Frame, form: &super::app::Form) {
    f.render_widget(
        Block::default().style(Style::default().bg(Color::Rgb(18, 22, 28))),
        f.area(),
    );
    draw_form(f, form);
}

fn draw_vault(f: &mut Frame, app: &App, selected: usize) {
    use super::app::VaultEntry;
    let area = centered(f.area(), 70, 18);
    f.render_widget(Clear, area);
    let [list_area, help] = Layout::vertical([Constraint::Min(3), Constraint::Length(1)])
        .areas(block("Coffre").inner(area));
    f.render_widget(block("Coffre"), area);
    let items: Vec<ListItem> = if app.vault_entries.is_empty() {
        vec![ListItem::new(Span::styled(
            "Coffre vide.",
            Style::default().fg(MUTED),
        ))]
    } else {
        app.vault_entries
            .iter()
            .map(|e| match e {
                VaultEntry::Credential { name, username, .. } => ListItem::new(Line::from(vec![
                    Span::styled("◆ ", Style::default().fg(WARN)),
                    Span::raw(format!("{name:<24}")),
                    Span::styled(
                        format!("utilisateur {username}   mot de passe ••••••"),
                        Style::default().fg(MUTED),
                    ),
                ])),
                VaultEntry::Key { name, key_type, .. } => ListItem::new(Line::from(vec![
                    Span::styled("🗝  ", Style::default().fg(ACCENT)),
                    Span::raw(format!("{name:<24}")),
                    Span::styled(format!("clé {key_type}"), Style::default().fg(MUTED)),
                ])),
            })
            .collect()
    };
    let mut state = ListState::default().with_selected(Some(selected));
    f.render_stateful_widget(
        List::new(items).highlight_style(Style::default().bg(Color::Rgb(40, 60, 80))),
        list_area,
        &mut state,
    );
    f.render_widget(
        Paragraph::new(Span::styled(
            "n nouvel identifiant   i importer une clé   d supprimer   Échap fermer",
            Style::default().fg(MUTED),
        )),
        help,
    );
}

fn draw_form(f: &mut Frame, form: &super::app::Form) {
    let note_lines = form
        .note
        .as_ref()
        .map_or(0, |n| n.lines().count() as u16 + 1);
    let h = form.fields.len() as u16 + 6 + note_lines;
    let mut lines = Vec::new();
    for (i, field) in form.fields.iter().enumerate() {
        let focused = i == form.focus;
        let value = if field.secret {
            "•".repeat(field.value.chars().count())
        } else {
            field.value.clone()
        };
        let value = if field.choices.is_some() {
            format!("◂ {value} ▸")
        } else {
            value
        };
        lines.push(Line::from(vec![
            Span::styled(
                format!("{} {:<14}", if focused { "›" } else { " " }, field.label),
                Style::default().fg(if focused { ACCENT } else { MUTED }),
            ),
            Span::styled(
                format!(
                    "{value}{}",
                    if focused && field.choices.is_none() {
                        "▏"
                    } else {
                        ""
                    }
                ),
                if focused {
                    Style::default().bold()
                } else {
                    Style::default()
                },
            ),
        ]));
    }
    if let Some(note) = &form.note {
        lines.push(Line::raw(""));
        for l in note.lines() {
            lines.push(Line::from(Span::styled(
                l.to_owned(),
                Style::default().fg(OK),
            )));
        }
    }
    lines.push(Line::raw(""));
    if let Some(e) = &form.error {
        lines.push(Line::from(Span::styled(
            e.clone(),
            Style::default().fg(Color::Red),
        )));
    } else {
        let hint = match form.kind {
            super::app::FormKind::Backup => {
                "Tab champ suivant  ←/→ espace choix  ↵ valider  Échap annuler"
            }
            _ => "Tab champ suivant  ←/→ choix  ↵ enregistrer  Échap annuler",
        };
        lines.push(Line::from(Span::styled(hint, Style::default().fg(MUTED))));
    }
    // Assez large pour la plus longue ligne (notes de la sauvegarde…).
    let w = lines
        .iter()
        .map(|l| l.width() as u16 + 4)
        .max()
        .unwrap_or(0);
    let w = w.clamp(64, f.area().width.saturating_sub(4).max(64));
    let area = centered(f.area(), w, h);
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(lines).block(block(form.title.trim())), area);
}

fn draw_confirm(f: &mut Frame, q: &str) {
    let area = centered(f.area(), 56, 5);
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(vec![
            Line::raw(q.to_owned()),
            Line::from(Span::styled("o oui   n non", Style::default().fg(MUTED))),
        ])
        .alignment(Alignment::Center)
        .block(block("Confirmer")),
        area,
    );
}

fn draw_help(f: &mut Frame) {
    let area = centered(f.area(), 58, 29);
    f.render_widget(Clear, area);
    let keys = [
        ("↑/↓ j/k", "se déplacer"),
        ("↵", "connecter (onglet SSH)"),
        ("t", "nouvel onglet"),
        ("f", "fichiers (SFTP) de l'hôte"),
        ("Alt+S", "vue divisée : deux sessions côte à côte"),
        ("Alt+O", "vue divisée : passer à l'autre cadre"),
        ("Alt+1..9", "aller à l'onglet"),
        ("espace", "cocher l'hôte / replier la catégorie"),
        ("*", "cocher toute la catégorie"),
        ("x", "commande groupée sur les machines cochées"),
        ("/", "chercher (nom, IP, type, notes)"),
        ("a", "ajouter un hôte"),
        ("c", "créer une catégorie"),
        ("e", "éditer l'hôte"),
        ("r", "renommer / déplacer la catégorie"),
        ("d", "supprimer"),
        ("[ / ]", "monter / descendre la catégorie"),
        ("v", "coffre : identifiants et clés SSH"),
        ("P", "page de statut publique : hôtes publiés, sondes web"),
        ("S", "réglages : tunnel WireGuard, verrouillage, site"),
        ("N", "sites reliés : état, essai du lien"),
        ("B", "sauvegarde chiffrée : exporter, restaurer"),
        ("I", "importer des hôtes (~/.ssh/config, mRemoteNG)"),
        ("F5", "recharger depuis la base"),
        ("m", "relever les métriques de l'hôte"),
        ("R / J", "base hors ligne : réessayer / journal"),
        ("L", "verrouiller le coffre"),
        ("q", "quitter"),
    ];
    let lines: Vec<Line> = keys
        .iter()
        .map(|(k, v)| {
            Line::from(vec![
                Span::styled(format!("  {k:<12}"), Style::default().fg(ACCENT).bold()),
                Span::raw(*v),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines).block(block("Raccourcis")), area);
}

/// Écran de verrouillage : saisie du mot de passe maître.
pub fn draw_lock(f: &mut Frame, typed: usize, error: Option<&str>) {
    f.render_widget(
        Block::default().style(Style::default().bg(Color::Rgb(18, 22, 28))),
        f.area(),
    );
    let area = centered(f.area(), 62, 9);
    f.render_widget(Clear, area);
    let mut lines = vec![
        Line::raw(""),
        Line::from(Span::styled("■ Coffre verrouillé", Style::default().bold())),
        Line::raw(""),
        Line::from(vec![
            Span::styled("Mot de passe maître : ", Style::default().fg(MUTED)),
            Span::raw(format!("{}▏", "•".repeat(typed))),
        ]),
        Line::raw(""),
    ];
    lines.push(match error {
        Some(e) => Line::from(Span::styled(e.to_owned(), Style::default().fg(Color::Red))),
        None => Line::from(Span::styled(
            "↵ déverrouiller   F2 réglages du tunnel   Échap quitter",
            Style::default().fg(MUTED),
        )),
    });
    f.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .block(block("Rackline")),
        area,
    );
}
