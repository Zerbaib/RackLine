//! Onglet SFTP : navigateur de fichiers distant.

use std::path::{Path, PathBuf};

use rackline_core::sftp::{self, Entry, Sftp};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

/// Navigateur SFTP d'un hôte.
pub struct Browser {
    pub sftp: Sftp,
    pub cwd: String,
    pub entries: Vec<Entry>,
    pub selected: usize,
    /// Dossier local des téléchargements.
    pub local: PathBuf,
}

/// Dossier local par défaut : Téléchargements, sinon le dossier personnel.
pub fn default_local_dir() -> PathBuf {
    dirs::download_dir()
        .filter(|d| d.is_dir())
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

impl Browser {
    pub async fn new(sftp: Sftp, local: PathBuf) -> rackline_core::Result<Self> {
        let cwd = sftp.home.clone();
        let entries = sftp.list(&cwd).await?;
        Ok(Self {
            sftp,
            cwd,
            entries,
            selected: 0,
            local,
        })
    }

    pub fn current(&self) -> Option<&Entry> {
        self.entries.get(self.selected)
    }

    fn path_of(&self, e: &Entry) -> String {
        sftp::join(&self.cwd, &e.name)
    }

    pub fn move_selection(&mut self, delta: isize) {
        let n = self.entries.len();
        if n > 0 {
            self.selected = self.selected.saturating_add_signed(delta).min(n - 1);
        }
    }

    pub async fn refresh(&mut self) -> rackline_core::Result<()> {
        self.entries = self.sftp.list(&self.cwd).await?;
        self.selected = self.selected.min(self.entries.len().saturating_sub(1));
        Ok(())
    }

    /// Actualise puis sélectionne `name` (après un envoi, un renommage…).
    async fn refresh_on(&mut self, name: &str) -> rackline_core::Result<()> {
        self.refresh().await?;
        if let Some(i) = self.entries.iter().position(|e| e.name == name) {
            self.selected = i;
        }
        Ok(())
    }

    async fn cd(&mut self, path: String) -> rackline_core::Result<()> {
        let entries = self.sftp.list(&path).await?;
        let from = std::mem::replace(&mut self.cwd, path);
        self.entries = entries;
        // En remontant, on resélectionne le dossier d'où l'on vient.
        self.selected = self
            .entries
            .iter()
            .position(|e| sftp::join(&self.cwd, &e.name) == from)
            .unwrap_or(0);
        Ok(())
    }

    /// Entrée : ouvre un dossier, télécharge un fichier.
    pub async fn enter(&mut self) -> rackline_core::Result<String> {
        let Some(e) = self.current().cloned() else {
            return Ok(String::new());
        };
        let path = self.path_of(&e);
        if e.is_dir || (e.is_link && self.sftp.is_dir(&path).await?) {
            self.cd(path).await?;
            Ok(self.cwd.clone())
        } else {
            self.download().await
        }
    }

    pub async fn up(&mut self) -> rackline_core::Result<()> {
        self.cd(sftp::parent(&self.cwd)).await
    }

    /// Télécharge le fichier sélectionné dans le dossier local.
    pub async fn download(&self) -> rackline_core::Result<String> {
        let Some(e) = self.current().filter(|e| !e.is_dir) else {
            return Err(rackline_core::Error::Invalid(
                "sélectionnez un fichier".into(),
            ));
        };
        let local = self.local.join(&e.name);
        let n = self.sftp.download(&self.path_of(e), &local).await?;
        Ok(format!("{} récupéré ({}).", local.display(), size(n)))
    }

    /// Envoie un fichier local dans le dossier courant.
    pub async fn upload(&mut self, local: &Path) -> rackline_core::Result<String> {
        let name = local
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| rackline_core::Error::Invalid("chemin local invalide".into()))?;
        let remote = sftp::join(&self.cwd, name);
        let n = self.sftp.upload(local, &remote).await?;
        self.refresh_on(name).await?;
        Ok(format!("{remote} envoyé ({}).", size(n)))
    }

    pub async fn mkdir(&mut self, name: &str) -> rackline_core::Result<String> {
        let path = sftp::join(&self.cwd, name);
        self.sftp.mkdir(&path).await?;
        self.refresh_on(name).await?;
        Ok(format!("Dossier {path} créé."))
    }

    pub async fn rename(&mut self, to: &str) -> rackline_core::Result<String> {
        let Some(e) = self.current().cloned() else {
            return Ok(String::new());
        };
        self.sftp
            .rename(&self.path_of(&e), &sftp::join(&self.cwd, to))
            .await?;
        self.refresh_on(to).await?;
        Ok(format!("{} renommé en {to}.", e.name))
    }

    pub async fn delete(&mut self) -> rackline_core::Result<String> {
        let Some(e) = self.current().cloned() else {
            return Ok(String::new());
        };
        self.sftp.remove(&self.path_of(&e), e.is_dir).await?;
        self.refresh().await?;
        Ok(format!("{} supprimé.", e.name))
    }
}

/// Taille lisible.
pub fn size(n: u64) -> String {
    rackline_core::poste::fmt_bytes(n)
}

const ACCENT: Color = Color::Rgb(90, 200, 230);
const MUTED: Color = Color::Rgb(120, 130, 145);
const SEL: Color = Color::Rgb(38, 52, 68);

/// Rend la liste du dossier courant.
pub fn render(b: &Browser, area: Rect, buf: &mut Buffer) {
    let mut lines = vec![
        Line::from(vec![
            Span::styled(" ⇅ ", Style::default().fg(ACCENT)),
            Span::styled(b.cwd.clone(), Style::default().bold()),
            Span::styled(
                format!("   → local : {}", b.local.display()),
                Style::default().fg(MUTED),
            ),
        ]),
        Line::raw(""),
    ];
    let height = area.height.saturating_sub(4) as usize;
    let start = b.selected.saturating_sub(height.saturating_sub(1));
    if b.entries.is_empty() {
        lines.push(Line::styled(
            "   (dossier vide)",
            Style::default().fg(MUTED),
        ));
    }
    for (i, e) in b.entries.iter().enumerate().skip(start).take(height) {
        let icon = if e.is_dir {
            "▸ "
        } else if e.is_link {
            "↪ "
        } else {
            "  "
        };
        let name = if e.is_dir {
            format!("{}/", e.name)
        } else {
            e.name.clone()
        };
        let mut style = if e.is_dir {
            Style::default().fg(ACCENT).bold()
        } else {
            Style::default()
        };
        if i == b.selected {
            style = style.bg(SEL);
        }
        let size = if e.is_dir {
            String::new()
        } else {
            size(e.size)
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {icon}{name:<40.40}"), style),
            Span::styled(format!(" {size:>10}  "), Style::default().fg(MUTED)),
            Span::styled(e.mode_text(), Style::default().fg(MUTED)),
        ]));
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        " ↵ ouvrir/récupérer  ⌫ parent  u envoyer  m dossier  r renommer  x supprimer  F5 actualiser",
        Style::default().fg(MUTED),
    ));
    Paragraph::new(lines).render(area, buf);
}
