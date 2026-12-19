//! Réglages de la page de statut publique (touche P) : titre, intervalle,
//! historique, hôtes publiés et sondes web. Tout vit dans la base : le
//! service `rl status --serve` les relit à chaque tour.

use rackline_core::model::Id;
use rackline_core::statut::{NewProbe, Probe, ProbeKind, Settings};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, List, ListItem, ListState, Paragraph};

use super::app::{App, Confirm, Field, Form, FormKind, Mode};
use super::ui::{ACCENT, MUTED, OK, block, centered};

/// Ligne de l'écran « Page de statut ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusEntry {
    /// Réglages de la page.
    Settings,
    Host {
        id: Id,
        name: String,
        /// Nom et groupe publics, si l'hôte est publié.
        public: Option<(String, String)>,
    },
    Probe(Probe),
}

const SHOWN: [&str; 2] = ["affichée", "masquée"];
const YES_NO: [&str; 2] = ["non", "oui"];

fn choices(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

impl App {
    /// Recharge l'écran : réglages, hôtes, sondes.
    pub async fn load_status_page(&mut self) -> Result<(), String> {
        let db = &self.ws.db;
        let settings = db.status_settings().await.map_err(|e| e.to_string())?;
        let public = db.public_hosts().await.map_err(|e| e.to_string())?;
        let probes = db.probes().await.map_err(|e| e.to_string())?;
        let mut hosts = self.ws.hosts().await.map_err(|e| e.to_string())?;
        hosts.sort_by_key(|h| h.name.to_lowercase());
        let mut entries = vec![StatusEntry::Settings];
        entries.extend(hosts.into_iter().map(|h| {
            StatusEntry::Host {
                id: h.id,
                public: public
                    .iter()
                    .find(|p| p.host_id == h.id)
                    .map(|p| (p.public_name.clone(), p.public_group.clone())),
                name: h.name,
            }
        }));
        entries.extend(probes.into_iter().map(StatusEntry::Probe));
        self.public_count = public.len();
        self.status_settings = settings;
        self.status_entries = entries;
        Ok(())
    }

    /// Formulaire des réglages de la page.
    pub fn status_settings_form(&self) -> Form {
        let s = &self.status_settings;
        Form {
            kind: FormKind::StatusSettings,
            title: " Page de statut ".into(),
            fields: vec![
                Field::text("Titre", s.title.clone()),
                Field::text("Sous-titre", s.subtitle.clone()),
                Field::text("Relevé (s)", s.interval_s.to_string()),
                Field::text("Historique (j)", s.history_days.to_string()),
                Field::text("Incidents", s.incidents.to_string()),
                Field::choice(
                    "Latence",
                    if s.show_latency { SHOWN[0] } else { SHOWN[1] },
                    choices(&SHOWN),
                ),
            ],
            focus: 0,
            error: None,
            note: Some(
                "Le service rl status --serve relit ces réglages sans redémarrer.\n\
                 Les adresses ne sont jamais publiées."
                    .into(),
            ),
        }
    }

    /// Les trois champs « public » du formulaire d'hôte.
    pub fn public_fields(public: Option<&(String, String)>, default_name: &str) -> Vec<Field> {
        vec![
            Field::choice(
                "Page publique",
                if public.is_some() {
                    YES_NO[1]
                } else {
                    YES_NO[0]
                },
                choices(&YES_NO),
            ),
            Field::text(
                "Nom public",
                public.map_or(default_name.to_owned(), |p| p.0.clone()),
            ),
            Field::text(
                "Groupe public",
                public.map(|p| p.1.clone()).unwrap_or_default(),
            ),
        ]
    }

    /// Formulaire « public » d'un hôte.
    pub fn public_host_form(&self, id: Id, name: &str, public: Option<&(String, String)>) -> Form {
        Form {
            kind: FormKind::PublicHost(id),
            title: format!(" {name} sur la page de statut "),
            fields: Self::public_fields(public, name),
            focus: 0,
            error: None,
            note: Some("Seuls le nom et le groupe publics sont affichés.".into()),
        }
    }

    /// Formulaire d'une sonde web.
    pub fn probe_form(existing: Option<&Probe>) -> Form {
        let kinds = ProbeKind::ALL.iter().map(|k| k.to_string()).collect();
        Form {
            kind: match existing {
                Some(p) => FormKind::EditProbe(p.id),
                None => FormKind::AddProbe,
            },
            title: match existing {
                Some(p) => format!(" Sonde {} ", p.name),
                None => " Nouvelle sonde web ".into(),
            },
            fields: vec![
                Field::text(
                    "Nom public",
                    existing.map(|p| p.name.clone()).unwrap_or_default(),
                ),
                Field::text(
                    "Groupe public",
                    existing.map_or("Sites web".into(), |p| p.public_group.clone()),
                ),
                Field::choice(
                    "Type",
                    existing.map_or(ProbeKind::Https, |p| p.kind).to_string(),
                    kinds,
                ),
                Field::text(
                    "Cible",
                    existing.map(|p| p.target.clone()).unwrap_or_default(),
                ),
                Field::text(
                    "Code attendu",
                    existing
                        .and_then(|p| p.expect_code)
                        .map(|c| c.to_string())
                        .unwrap_or_default(),
                ),
                Field::text(
                    "Mot-clé",
                    existing.map(|p| p.keyword.clone()).unwrap_or_default(),
                ),
                Field::text(
                    "Délai max (s)",
                    existing.map_or(10, |p| p.timeout_s).to_string(),
                ),
            ],
            focus: 0,
            error: None,
            note: Some(
                "Cible : https://…, hôte:port (tcp) ou hôte (ping).\n\
                 Code vide : tout 2xx ou 3xx convient."
                    .into(),
            ),
        }
    }

    /// Enregistre les champs « public » d'un hôte (à partir de `first`).
    pub async fn save_public(&self, id: Id, fields: &[Field]) -> Result<(), String> {
        let public = fields[0].value == YES_NO[1];
        let (name, group) = (fields[1].value.trim(), fields[2].value.trim());
        self.ws
            .db
            .set_public_host(id, public.then_some((name, group)))
            .await
            .map_err(|e| e.to_string())
    }

    /// Bascule la publication d'un hôte (nom public : son nom).
    pub async fn toggle_public(&mut self, selected: usize) -> String {
        let Some(StatusEntry::Host { id, name, public }) =
            self.status_entries.get(selected).cloned()
        else {
            return "Choisissez un hôte.".into();
        };
        let r = match &public {
            Some(_) => self.ws.db.set_public_host(id, None).await,
            None => self.ws.db.set_public_host(id, Some((&name, ""))).await,
        };
        let msg = match (r, public) {
            (Err(e), _) => e.to_string(),
            (Ok(()), Some(_)) => format!("{name} retiré de la page de statut."),
            (Ok(()), None) => {
                format!("{name} publié sous son nom (↵ pour choisir un nom public).")
            }
        };
        let _ = self.load_status_page().await;
        msg
    }

    /// Enregistre un formulaire de la page de statut.
    pub async fn submit_status(&mut self, form: &Form) -> Result<String, String> {
        let v = |i: usize| form.fields[i].value.trim().to_owned();
        let num = |i: usize, what: &str| -> Result<u32, String> {
            v(i).parse().map_err(|_| format!("{what} invalide"))
        };
        let msg = match form.kind {
            FormKind::StatusSettings => {
                let s = Settings {
                    title: v(0),
                    subtitle: v(1),
                    interval_s: num(2, "intervalle")?,
                    history_days: num(3, "historique")?,
                    incidents: num(4, "nombre d'incidents")?,
                    show_latency: v(5) == SHOWN[0],
                };
                self.ws
                    .db
                    .save_status_settings(&s)
                    .await
                    .map_err(|e| e.to_string())?;
                "Réglages de la page de statut enregistrés.".to_owned()
            }
            FormKind::PublicHost(id) => {
                self.save_public(id, &form.fields).await?;
                "Page de statut mise à jour.".to_owned()
            }
            FormKind::AddProbe | FormKind::EditProbe(_) => {
                let p = NewProbe {
                    name: v(0),
                    public_group: v(1),
                    kind: v(2)
                        .parse()
                        .map_err(|e: rackline_core::Error| e.to_string())?,
                    target: v(3),
                    expect_code: if v(4).is_empty() {
                        None
                    } else {
                        Some(v(4).parse().map_err(|_| "code HTTP invalide".to_owned())?)
                    },
                    keyword: form.fields[5].value.clone(),
                    timeout_s: num(6, "délai")?,
                };
                let db = &self.ws.db;
                let r = match form.kind {
                    FormKind::EditProbe(id) => db.update_probe(id, &p).await,
                    _ => db.create_probe(&p).await,
                };
                format!("Sonde {} enregistrée.", r.map_err(|e| e.to_string())?.name)
            }
            _ => return Err("formulaire inattendu".into()),
        };
        self.load_status_page().await?;
        Ok(msg)
    }
}

/// Formulaires qui reviennent à l'écran « Page de statut ».
pub fn is_status_form(kind: &FormKind) -> bool {
    matches!(
        kind,
        FormKind::StatusSettings
            | FormKind::PublicHost(_)
            | FormKind::AddProbe
            | FormKind::EditProbe(_)
    )
}

/// Retour à l'écran, sur la ligne d'avant.
pub fn back(app: &App) -> Mode {
    Mode::StatusPage {
        selected: app
            .status_selected
            .min(app.status_entries.len().saturating_sub(1)),
    }
}

/// Ouvre l'écran.
pub async fn open(app: &mut App) -> Mode {
    match app.load_status_page().await {
        Ok(()) => Mode::StatusPage { selected: 0 },
        Err(e) => {
            app.status = format!("Page de statut : {e}");
            Mode::Normal
        }
    }
}

/// Touches de l'écran.
pub async fn key(app: &mut App, selected: usize, k: KeyEvent) -> Mode {
    let n = app.status_entries.len();
    let stay = Mode::StatusPage { selected };
    let writes = matches!(
        k.code,
        KeyCode::Char('a' | 'p' | 'd' | ' ') | KeyCode::Delete
    );
    if writes && app.offline_block() {
        return stay;
    }
    let entry = app.status_entries.get(selected).cloned();
    app.status_selected = selected;
    match k.code {
        KeyCode::Esc | KeyCode::Char('q') => Mode::Normal,
        KeyCode::Down | KeyCode::Char('j') => Mode::StatusPage {
            selected: (selected + 1).min(n.saturating_sub(1)),
        },
        KeyCode::Up | KeyCode::Char('k') => Mode::StatusPage {
            selected: selected.saturating_sub(1),
        },
        KeyCode::Char('a') => Mode::Form(App::probe_form(None)),
        KeyCode::Char('p') | KeyCode::Char(' ') => {
            app.status = app.toggle_public(selected).await;
            stay
        }
        KeyCode::Enter | KeyCode::Char('e') => match entry {
            Some(StatusEntry::Settings) => Mode::Form(app.status_settings_form()),
            Some(StatusEntry::Host { id, name, public }) => {
                Mode::Form(app.public_host_form(id, &name, public.as_ref()))
            }
            Some(StatusEntry::Probe(p)) => Mode::Form(App::probe_form(Some(&p))),
            None => stay,
        },
        KeyCode::Char('d') | KeyCode::Delete => match entry {
            Some(StatusEntry::Probe(p)) => Mode::Confirm {
                question: format!("Supprimer la sonde {} et son historique ?", p.name),
                action: Confirm::DeleteProbe(p.id),
            },
            _ => stay,
        },
        _ => stay,
    }
}

/// Dessin de l'écran.
pub fn draw(f: &mut Frame, app: &App, selected: usize) {
    let area = centered(f.area(), 90, 30);
    f.render_widget(Clear, area);
    let title = "Page de statut";
    let [list_area, help] = Layout::vertical([Constraint::Min(3), Constraint::Length(1)])
        .areas(block(title).inner(area));
    f.render_widget(block(title), area);
    let s = &app.status_settings;
    let muted = Style::default().fg(MUTED);
    let items: Vec<ListItem> = app
        .status_entries
        .iter()
        .map(|e| match e {
            StatusEntry::Settings => ListItem::new(Line::from(vec![
                Span::styled("⚙ ", Style::default().fg(ACCENT)),
                Span::raw(format!("{:<24}", s.title)),
                Span::styled(
                    format!(
                        "relevé {} s · {} jours · {} incidents · latence {}",
                        s.interval_s,
                        s.history_days,
                        s.incidents,
                        if s.show_latency { SHOWN[0] } else { SHOWN[1] }
                    ),
                    muted,
                ),
            ])),
            StatusEntry::Host { name, public, .. } => match public {
                Some((pn, g)) => ListItem::new(Line::from(vec![
                    Span::styled("✓ ", Style::default().fg(OK)),
                    Span::raw(format!("{name:<16}")),
                    Span::raw(format!("→ {pn:<24}")),
                    Span::styled(if g.is_empty() { "Services" } else { g }.to_owned(), muted),
                ])),
                None => ListItem::new(Line::from(vec![
                    Span::styled("✗ ", muted),
                    Span::styled(format!("{name:<16}"), muted),
                    Span::styled("(privé)", muted),
                ])),
            },
            StatusEntry::Probe(p) => ListItem::new(Line::from(vec![
                Span::styled("● ", Style::default().fg(ACCENT)),
                Span::raw(format!("{:<22}", p.name)),
                Span::styled(format!("{:<10} ", p.label()), muted),
                Span::styled(p.target.clone(), muted),
            ])),
        })
        .collect();
    let mut state = ListState::default().with_selected(Some(selected));
    f.render_stateful_widget(
        List::new(items).highlight_style(Style::default().bg(Color::Rgb(40, 60, 80))),
        list_area,
        &mut state,
    );
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                format!("{} public(s) · ", app.public_count),
                Style::default().fg(ACCENT).bold(),
            ),
            Span::styled(
                "↵ modifier  p public/privé  a ajouter une sonde  d supprimer  Échap fermer",
                muted,
            ),
        ])),
        help,
    );
}
