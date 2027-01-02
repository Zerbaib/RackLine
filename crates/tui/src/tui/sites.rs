//! Écran « Sites reliés » : instances annoncées dans la base, état de la
//! passerelle de ce poste et essai du lien.

use rackline_core::cache;
use rackline_core::model::{Id, Instance, Site};
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::prelude::*;
use ratatui::widgets::{Clear, List, ListItem, ListState, Paragraph};

use super::app::{App, Mode};
use super::ui::{ACCENT, MUTED, OK, WARN, block, centered};

/// Choix « pas de site » de la fiche d'un hôte.
pub const SANS_SITE: &str = "-";

fn nom_du_site(sites: &[Site], id: Id) -> String {
    sites
        .iter()
        .find(|s| s.id == id)
        .map_or_else(|| "?".into(), |s| s.name.clone())
}

impl App {
    /// (Re)lance la passerelle de ce poste avec les réglages courants.
    pub async fn lancer_passerelle(&mut self) {
        if let Some(p) = self.passerelle.take() {
            p.arreter().await;
        }
        self.passerelle_erreur = None;
        match self.ws.passerelle().await {
            Ok(p) => self.passerelle = p,
            Err(e) => {
                self.status = e.to_string();
                self.passerelle_erreur = Some(e.to_string());
            }
        }
    }

    /// Problème de la passerelle à montrer, s'il y en a un.
    fn alerte_passerelle(&self) -> Option<String> {
        self.passerelle_erreur
            .clone()
            .or_else(|| self.passerelle.as_ref().and_then(|p| p.etat().erreur))
    }

    /// Relit les instances et garde la sélection dans la liste.
    async fn relire_sites(&mut self) {
        if let (Ok(s), Ok(i)) = (self.ws.sites().await, self.ws.instances().await) {
            (self.sites, self.instances) = (s, i);
        }
    }

    /// Nom du site d'un hôte et état de son lien, pour sa fiche.
    pub fn site_de(&self, site_id: Option<Id>) -> String {
        let Some(id) = site_id else {
            return "—".into();
        };
        let (_, instances) = self.ws.sites_connus();
        let nom = nom_du_site(&self.sites, id);
        let moi = &self.ws.config.site.uid;
        let du_site: Vec<_> = instances.iter().filter(|i| i.site_id == id).collect();
        if !self.ws.config.site.name.is_empty() && du_site.iter().any(|i| &i.uid == moi) {
            return format!("{nom} (ici)");
        }
        match du_site.iter().find(|i| i.online()) {
            Some(i) => format!("{nom} · par {} ●", i.name),
            None => format!("{nom} · aucune instance en ligne"),
        }
    }
}

/// Segment de la barre du haut (vide sans lien entre sites).
pub fn barre(app: &App) -> Vec<Span<'static>> {
    let nom = &app.ws.config.site.name;
    let (_, instances) = app.ws.sites_connus();
    let autres = instances
        .iter()
        .filter(|i| i.online() && i.uid != app.ws.config.site.uid)
        .count();
    if nom.is_empty() && autres == 0 {
        return Vec::new();
    }
    let (texte, couleur) = if app.alerte_passerelle().is_some() {
        (format!("⇄ {nom} : voir N "), WARN)
    } else {
        let ici = if nom.is_empty() { "sites" } else { nom };
        (format!("⇄ {ici} · {autres} relié(s) "), OK)
    };
    vec![
        Span::styled(texte, Style::default().fg(couleur)),
        Span::styled("│ ", Style::default().fg(super::ui::PANEL)),
    ]
}

pub async fn open(app: &mut App) -> Mode {
    app.relire_sites().await;
    app.lien_essai = None;
    Mode::Sites { selected: 0 }
}

pub async fn key(app: &mut App, selected: usize, k: KeyEvent) -> Mode {
    let n = app.instances.len();
    let selected = selected.min(n.saturating_sub(1));
    match k.code {
        KeyCode::Esc | KeyCode::Char('q' | 'N') => return Mode::Normal,
        KeyCode::Down | KeyCode::Char('j') => {
            return Mode::Sites {
                selected: (selected + 1).min(n.saturating_sub(1)),
            };
        }
        KeyCode::Up | KeyCode::Char('k') => {
            return Mode::Sites {
                selected: selected.saturating_sub(1),
            };
        }
        KeyCode::F(5) => app.relire_sites().await,
        KeyCode::Enter => {
            if let Some(i) = app.instances.get(selected).cloned() {
                app.lien_essai = Some(if i.uid == app.ws.config.site.uid {
                    Ok("C'est ce poste.".into())
                } else {
                    match app.ws.essayer_instance(&i).await {
                        Ok(d) => Ok(format!("✓ {} répond en {} ms.", i.name, d.as_millis())),
                        Err(e) => Err(format!("✗ {} : {e}", i.name)),
                    }
                });
            }
        }
        KeyCode::Char('d') | KeyCode::Delete if !app.offline_block() => {
            if let Some(i) = app.instances.get(selected).cloned() {
                app.lien_essai = Some(if i.online() {
                    Err(format!(
                        "{} est en ligne : videz son site dans ses réglages.",
                        i.name
                    ))
                } else {
                    match app.ws.db.delete_instance(&i.uid).await {
                        Ok(()) => Ok(format!("{} retiré.", i.name)),
                        Err(e) => Err(e.to_string()),
                    }
                });
                app.relire_sites().await;
            }
        }
        _ => {}
    }
    Mode::Sites { selected }
}

fn ligne(app: &App, i: &Instance) -> ListItem<'static> {
    let ici = i.uid == app.ws.config.site.uid;
    let (point, couleur) = if i.online() {
        ("●", OK)
    } else {
        ("○", MUTED)
    };
    let vu = if ici {
        "ce poste".into()
    } else if i.online() {
        "en ligne".into()
    } else {
        format!("vu il y a {}", cache::duration(i.age))
    };
    ListItem::new(Line::from(vec![
        Span::styled(format!("{point} "), Style::default().fg(couleur)),
        Span::styled(
            format!("{:<20}", nom_du_site(&app.sites, i.site_id)),
            Style::default().bold(),
        ),
        Span::raw(format!("{:<20}", i.name)),
        Span::styled(
            format!("{:<28}{vu}", i.addresses.join(" ")),
            Style::default().fg(MUTED),
        ),
    ]))
}

pub fn draw(f: &mut Frame, app: &App, selected: usize) {
    let area = centered(f.area(), 104, 18);
    f.render_widget(Clear, area);
    let cadre = block("Sites reliés");
    let [liste, infos] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(7)]).areas(cadre.inner(area));
    f.render_widget(cadre, area);
    if app.instances.is_empty() {
        f.render_widget(
            Paragraph::new(
                "Aucun site relié. Donnez un nom de site à ce poste dans les réglages (S),\n\
                 puis faites de même sur le poste de l'autre site.",
            )
            .style(Style::default().fg(MUTED)),
            liste,
        );
    } else {
        let mut state = ListState::default().with_selected(Some(selected));
        f.render_stateful_widget(
            List::new(app.instances.iter().map(|i| ligne(app, i)))
                .highlight_style(Style::default().bg(Color::Rgb(40, 60, 80))),
            liste,
            &mut state,
        );
    }
    let passerelle = match (app.alerte_passerelle(), &app.passerelle) {
        (Some(e), _) => Span::styled(format!("⚠ {e}"), Style::default().fg(WARN)),
        (None, Some(p)) => Span::styled(
            format!(
                "Passerelle de ce poste active, {} connexion(s) relayée(s). Elle continue quand le coffre est verrouillé.",
                p.etat().relais
            ),
            Style::default().fg(OK),
        ),
        (None, None) => Span::styled(
            "Ce poste n'a pas de site : il ne relaie rien pour les autres.",
            Style::default().fg(MUTED),
        ),
    };
    let essai = match &app.lien_essai {
        Some(Ok(m)) => Span::styled(m.clone(), Style::default().fg(OK)),
        Some(Err(m)) => Span::styled(m.clone(), Style::default().fg(Color::Red)),
        None => Span::raw(""),
    };
    let (h, port) = app.ws.config.relais();
    let relais = match &app.passerelle {
        Some(p) if p.etat().par_relais => Span::styled(
            format!("● Connectée au service relais ({h}:{port})."),
            Style::default().fg(OK),
        ),
        Some(_) => Span::styled(
            format!(
                "○ Pas de service relais sur {h}:{port} : liaison directe entre postes seulement."
            ),
            Style::default().fg(WARN),
        ),
        None => Span::raw(""),
    };
    f.render_widget(
        Paragraph::new(vec![
            Line::from(passerelle),
            Line::from(relais),
            Line::from(essai),
            Line::from(Span::styled(
                "↵ essayer le lien   F5 actualiser   d retirer un poste éteint   Échap fermer",
                Style::default().fg(ACCENT),
            )),
        ])
        .wrap(ratatui::widgets::Wrap { trim: true }),
        infos,
    );
}
