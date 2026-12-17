//! Dessin de la TUI.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph, Tabs, Wrap,
};

use super::app::{App, Item, Mode};

pub const ACCENT: Color = Color::Rgb(94, 200, 230);
const MUTED: Color = Color::Rgb(120, 130, 145);
const PANEL: Color = Color::Rgb(70, 80, 95);
const OK: Color = Color::Rgb(110, 210, 120);
const WARN: Color = Color::Rgb(235, 185, 80);

fn block(title: &str) -> Block<'_> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(PANEL))
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(ACCENT).bold(),
        ))
}

pub fn draw(f: &mut Frame, app: &App) {
    let [top, body, bottom] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(5),
        Constraint::Length(1),
    ])
    .areas(f.area());
    draw_top(f, app, top);
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(34), Constraint::Percentage(66)]).areas(body);
    draw_tree(f, app, left);
    draw_right(f, app, right);
    draw_bottom(f, app, bottom);

    match &app.mode {
        Mode::Form(form) => draw_form(f, form),
        Mode::Confirm { question, .. } => draw_confirm(f, question),
        Mode::Help => draw_help(f),
        Mode::Vault { selected } => draw_vault(f, app, *selected),
        _ => {}
    }
}

fn draw_top(f: &mut Frame, app: &App, area: Rect) {
    let c = &app.ws.config;
    let tunnel = if c.tunnel.enabled {
        Span::styled(
            format!("● wg {} ", c.tunnel.address),
            Style::default().fg(OK),
        )
    } else {
        Span::styled("○ tunnel désactivé ", Style::default().fg(MUTED))
    };
    let line = Line::from(vec![
        Span::styled(
            " RACKLINE ",
            Style::default().fg(Color::Black).bg(ACCENT).bold(),
        ),
        Span::raw("  "),
        tunnel,
        Span::styled("│ ", Style::default().fg(PANEL)),
        Span::styled(
            format!("● MariaDB {}@{} ", c.database.name, c.database.host),
            Style::default().fg(OK),
        ),
        Span::styled("│ ", Style::default().fg(PANEL)),
        Span::styled("🔓 coffre ouvert ", Style::default().fg(WARN)),
        Span::styled("│ ", Style::default().fg(PANEL)),
        Span::styled(
            "? aide  / rechercher  v coffre  S réglages  L verrouiller",
            Style::default().fg(MUTED),
        ),
    ]);
    f.render_widget(
        Paragraph::new(line).style(Style::default().bg(Color::Rgb(25, 30, 38))),
        area,
    );
}

fn draw_tree(f: &mut Frame, app: &App, area: Rect) {
    let title = if app.search.is_empty() {
        "Hôtes".to_owned()
    } else {
        format!("Hôtes — « {} »", app.search)
    };
    let items: Vec<ListItem> = app
        .items
        .iter()
        .map(|it| match it {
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
                Span::styled("● ", Style::default().fg(MUTED)),
                Span::raw(host.name.clone()),
                Span::styled(format!("  {}", host.address), Style::default().fg(MUTED)),
            ])),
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

    match app.selected_item() {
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
            let stats_lines = vec![
                gauge_line("CPU", None, stats.width),
                gauge_line("RAM", None, stats.width),
                gauge_line("Disque", None, stats.width),
                Line::from(Span::styled(
                    "Métriques sans agent : en attente de la collecte.",
                    Style::default().fg(MUTED),
                )),
            ];
            f.render_widget(Paragraph::new(stats_lines).block(block("Métriques")), stats);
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

/// Jauge texte `CPU  ████████░░░░  42 %`.
pub fn gauge_line(label: &str, pct: Option<f64>, width: u16) -> Line<'static> {
    let bar_w = (width as usize).saturating_sub(24).clamp(10, 50);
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
                Span::raw(format!(" {p:>5.1} %")),
            ])
        }
        None => Line::from(vec![
            Span::styled(format!("{label:<8}"), Style::default().fg(MUTED)),
            Span::styled("░".repeat(bar_w), Style::default().fg(PANEL)),
            Span::styled("     —", Style::default().fg(MUTED)),
        ]),
    }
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
                    "│ {} hôte(s) │ {} session(s) │ ↵ connecter  t onglet  / chercher  a ajouter  c catégorie  e éditer  L verrouiller  q quitter",
                    app.tree
                        .roots
                        .iter()
                        .map(|r| rackline_core::tree::Tree::all_hosts(r).len())
                        .sum::<usize>()
                        + app.tree.uncategorized.len(),
                    app.tabs.len() - 1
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

fn centered(area: Rect, w: u16, h: u16) -> Rect {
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
                    Span::styled("🔑 ", Style::default().fg(WARN)),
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
    let h = form.fields.len() as u16 + 6;
    let area = centered(f.area(), 64, h);
    f.render_widget(Clear, area);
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
    lines.push(Line::raw(""));
    if let Some(e) = &form.error {
        lines.push(Line::from(Span::styled(
            e.clone(),
            Style::default().fg(Color::Red),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "Tab champ suivant  ←/→ choix  ↵ enregistrer  Échap annuler",
            Style::default().fg(MUTED),
        )));
    }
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
    let area = centered(f.area(), 58, 23);
    f.render_widget(Clear, area);
    let keys = [
        ("↑/↓ j/k", "se déplacer"),
        ("↵", "connecter (onglet SSH)"),
        ("t", "nouvel onglet"),
        ("Alt+1..9", "aller à l'onglet"),
        ("espace", "replier / déplier une catégorie"),
        ("/", "chercher (nom, IP, type, notes)"),
        ("a", "ajouter un hôte"),
        ("c", "créer une catégorie"),
        ("e", "éditer l'hôte"),
        ("r", "renommer / déplacer la catégorie"),
        ("d", "supprimer"),
        ("[ / ]", "monter / descendre la catégorie"),
        ("v", "coffre : identifiants et clés SSH"),
        ("S", "réglages : tunnel WireGuard, verrouillage"),
        ("F5", "recharger depuis la base"),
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
    let area = centered(f.area(), 50, 9);
    f.render_widget(Clear, area);
    let mut lines = vec![
        Line::raw(""),
        Line::from(Span::styled(
            "🔒 Coffre verrouillé",
            Style::default().bold(),
        )),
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
            "↵ déverrouiller   Échap quitter",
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
