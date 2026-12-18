//! Onglet « commande groupée » : état, code, durée et sortie de chaque
//! machine.

use std::path::{Path, PathBuf};

use rackline_core::batch::{self, Batch, RunState};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use super::ui::{ACCENT, MUTED, OK, PANEL, WARN};

/// Vue d'une commande groupée dans un onglet.
pub struct BatchView {
    pub batch: Batch,
    pub selected: usize,
    /// Sortie en plein cadre (Entrée).
    pub full: bool,
}

/// Ce que demande une touche de l'onglet.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    None,
    /// Relancer la commande sur les échecs.
    Rerun,
    /// Enregistrer les sorties.
    Save,
    Close,
}

impl BatchView {
    pub fn new(batch: Batch) -> Self {
        Self {
            batch,
            selected: 0,
            full: false,
        }
    }

    /// Touche pour l'onglet ; `None` si elle ne le concerne pas (elle va
    /// alors à l'arbre : q, ?, L…).
    pub fn key(&mut self, code: ratatui::crossterm::event::KeyCode) -> Option<Action> {
        use ratatui::crossterm::event::KeyCode;
        let n = self.batch.hosts.len();
        match code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1).min(n.saturating_sub(1));
            }
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Enter => self.full = !self.full,
            KeyCode::Char('r') => return Some(Action::Rerun),
            KeyCode::Char('s') => return Some(Action::Save),
            KeyCode::Esc if self.full => self.full = false,
            KeyCode::Esc | KeyCode::Char('w') => return Some(Action::Close),
            _ => return None,
        }
        Some(Action::None)
    }

    /// Écrit le rapport dans `dir` ; rend le chemin du fichier.
    pub fn save(&self, dir: &Path) -> std::io::Result<PathBuf> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = dir.join(format!("rackline-commande-{stamp}.log"));
        std::fs::write(&path, self.batch.report())?;
        Ok(path)
    }
}

/// Titre court de l'onglet : « » apt update — 6 machines ».
pub fn tab_title(command: &str, count: usize) -> String {
    let short: String = command.chars().take(24).collect();
    let short = if short.len() < command.len() {
        format!("{short}…")
    } else {
        short
    };
    let plural = if count > 1 { "s" } else { "" };
    format!("» {short} — {count} machine{plural}")
}

fn state_span(s: &RunState) -> Span<'static> {
    match s {
        RunState::Queued => Span::styled(
            format!("{:<15}", "◌ en attente"),
            Style::default().fg(MUTED),
        ),
        RunState::Running => {
            Span::styled(format!("{:<15}", "⏳ en cours"), Style::default().fg(WARN))
        }
        RunState::Done(Some(0)) => {
            Span::styled(format!("{:<15}", "✓ terminé"), Style::default().fg(OK))
        }
        RunState::Done(_) => Span::styled(
            format!("{:<15}", "✗ échec"),
            Style::default().fg(Color::Red),
        ),
        RunState::Failed(_) => Span::styled(
            format!("{:<15}", "⊘ injoignable"),
            Style::default().fg(Color::Red),
        ),
    }
}

pub fn render(v: &BatchView, area: Rect, buf: &mut Buffer) {
    let b = &v.batch;
    let s = b.summary();
    let muted = |t: String| Span::styled(t, Style::default().fg(MUTED));
    let mut lines = vec![
        Line::from(vec![
            muted("Commande : ".into()),
            Span::styled(b.command.clone(), Style::default().bold()),
            muted(format!(
                "   utilisateur de chaque fiche · {} en parallèle · délai {}",
                b.parallel,
                batch::fmt_timeout(b.timeout.as_secs())
            )),
        ]),
        Line::from(vec![
            muted(format!(
                "Lancée il y a {}   ",
                batch::fmt_duration(b.started.elapsed())
            )),
            Span::styled(format!("✓ {} réussie(s)  ", s.ok), Style::default().fg(OK)),
            Span::styled(
                format!("✗ {} échec(s)  ", s.failed),
                Style::default().fg(Color::Red),
            ),
            Span::styled(
                format!("⊘ {} injoignable(s)  ", s.unreachable),
                Style::default().fg(Color::Red),
            ),
            Span::styled(
                if s.running + s.queued > 0 {
                    format!("⏳ {} en cours, {} en attente", s.running, s.queued)
                } else {
                    "terminée".into()
                },
                Style::default().fg(if s.running + s.queued > 0 {
                    WARN
                } else {
                    MUTED
                }),
            ),
        ]),
        Line::raw(""),
    ];
    let height = area.height as usize;
    let selected = b.hosts.get(v.selected);
    if !v.full {
        lines.push(Line::from(Span::styled(
            format!(
                "  {:<16}{:<15}{:<7}{:<10}{}",
                "Machine", "État", "Code", "Durée", "Dernière ligne"
            ),
            Style::default().fg(ACCENT).bold(),
        )));
        // Au plus la moitié de la hauteur pour la liste, défilée sur la
        // machine choisie.
        let room = (height / 2).saturating_sub(lines.len()).max(3);
        let start = v.selected.saturating_sub(room.saturating_sub(1));
        for (i, h) in b.hosts.iter().enumerate().skip(start).take(room) {
            let sel = i == v.selected;
            let code = match &h.state {
                RunState::Done(Some(c)) => c.to_string(),
                _ => "—".into(),
            };
            let dur = h
                .elapsed()
                .map(batch::fmt_duration)
                .unwrap_or_else(|| "—".into());
            let last_style = match &h.state {
                RunState::Failed(_) | RunState::Done(Some(1..)) => Style::default().fg(Color::Red),
                _ if sel => Style::default(),
                _ => Style::default().fg(MUTED),
            };
            let mut line = Line::from(vec![
                Span::styled(if sel { "▶ " } else { "  " }, Style::default().fg(ACCENT)),
                Span::raw(format!("{:<16}", super::ui::short_label(&h.name, 15))),
                state_span(&h.state),
                Span::raw(format!("{code:<7}{dur:<10}")),
                Span::styled(h.last_line(), last_style),
            ]);
            if sel {
                line = line.style(Style::default().bg(Color::Rgb(40, 60, 80)).bold());
            }
            lines.push(line);
        }
        lines.push(Line::raw(""));
    }
    if let Some(h) = selected {
        lines.push(Line::from(Span::styled(
            format!("─ Sortie de {} ", h.name) + &"─".repeat(60),
            Style::default().fg(PANEL),
        )));
        let room = height.saturating_sub(lines.len() + 1);
        let mut out: Vec<Line> = h
            .output
            .lines()
            .map(|l| Line::from(Span::styled(l.to_owned(), Style::default().fg(MUTED))))
            .collect();
        match &h.state {
            RunState::Done(Some(0)) => out.push(Line::from(Span::styled(
                "✓ code de sortie 0",
                Style::default().fg(OK),
            ))),
            RunState::Done(Some(c)) => out.push(Line::from(Span::styled(
                format!("✗ code de sortie {c}"),
                Style::default().fg(Color::Red),
            ))),
            RunState::Failed(e) => out.push(Line::from(Span::styled(
                format!("⊘ {e}"),
                Style::default().fg(Color::Red),
            ))),
            _ => {}
        }
        let skip = out.len().saturating_sub(room);
        lines.extend(out.into_iter().skip(skip));
    }
    while lines.len() + 1 < height {
        lines.push(Line::raw(""));
    }
    lines.truncate(height.saturating_sub(1));
    lines.push(Line::from(muted(
        if v.full {
            "↑↓ machine · ↵ ou Échap revenir à la liste · r relancer les échecs · s enregistrer les sorties"
        } else {
            "↑↓ machine · ↵ sortie complète · r relancer les échecs · s enregistrer les sorties · Échap fermer"
        }
        .into(),
    )));
    Paragraph::new(lines).render(area, buf);
}
