//! Commandes groupées : une même commande lancée par SSH sur plusieurs
//! machines, avec un nombre limité d'exécutions en parallèle.
//!
//! [`crate::workspace::Workspace::run_batch`] prépare les connexions (les
//! secrets sont déchiffrés tout de suite) puis lance les exécutions dans des
//! tâches tokio. L'interface lit les événements avec [`Batch::pump`] et
//! affiche l'état de [`Batch::hosts`].

use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::model::Id;

/// Taille maximale gardée pour la sortie d'une machine (le début est coupé).
pub const MAX_OUTPUT: usize = 512 * 1024;

/// Nombres de machines en parallèle proposés.
pub const PARALLEL_CHOICES: &[usize] = &[1, 2, 4, 8, 16];

/// Délais maximaux proposés, en secondes.
pub const TIMEOUT_CHOICES: &[u64] = &[30, 60, 300, 600, 1800];

/// Délai lisible : « 30 s », « 10 min ».
pub fn fmt_timeout(secs: u64) -> String {
    if secs < 60 {
        format!("{secs} s")
    } else {
        format!("{} min", secs / 60)
    }
}

/// Durée lisible : « 850 ms », « 58 s », « 2 min 14 ».
pub fn fmt_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s == 0 {
        format!("{} ms", d.as_millis())
    } else if s < 60 {
        format!("{s} s")
    } else {
        format!("{} min {:02}", s / 60, s % 60)
    }
}

/// Programmes qui ne font que lire : pas de confirmation pour eux.
const READ_ONLY: &[&str] = &[
    "cat",
    "date",
    "df",
    "du",
    "echo",
    "free",
    "grep",
    "head",
    "hostname",
    "id",
    "ip",
    "journalctl",
    "last",
    "ls",
    "lsblk",
    "lscpu",
    "nproc",
    "ps",
    "pveversion",
    "ss",
    "stat",
    "tail",
    "uname",
    "uptime",
    "w",
    "who",
    "whoami",
    "/system",
    "/interface",
    "/ip",
];

/// Vrai si la commande peut modifier les machines : tout ce qui n'est pas
/// une suite de programmes de lecture connus demande une confirmation.
/// `systemctl status` et `systemctl --failed` restent en lecture.
pub fn needs_confirmation(command: &str) -> bool {
    if command.contains('>') || command.contains("sudo") {
        return true;
    }
    command
        .split(['|', ';', '&'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .any(|part| {
            let mut words = part.split_whitespace();
            let first = words.next().unwrap_or_default();
            if first == "systemctl" {
                return !matches!(
                    words.next(),
                    Some("status" | "--failed" | "list-units" | "is-active" | "is-enabled")
                );
            }
            !READ_ONLY.contains(&first)
        })
}

/// État d'une machine dans une commande groupée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunState {
    /// En attente d'une place (limite de parallélisme).
    Queued,
    Running,
    /// Terminée, avec son code de sortie (absent si l'hôte n'en donne pas).
    Done(Option<u32>),
    /// Pas pu se connecter ou exécuter : injoignable, délai, identifiant…
    Failed(String),
}

impl RunState {
    pub fn finished(&self) -> bool {
        matches!(self, Self::Done(_) | Self::Failed(_))
    }

    /// Réussie : terminée avec le code 0.
    pub fn success(&self) -> bool {
        matches!(self, Self::Done(Some(0)))
    }
}

/// Une machine de la commande groupée.
#[derive(Debug, Clone)]
pub struct HostRun {
    pub id: Id,
    pub name: String,
    pub state: RunState,
    pub output: String,
    pub started: Option<Instant>,
    pub duration: Option<Duration>,
    /// Nettoyage de la sortie, d'un morceau reçu au suivant.
    pub clean: Cleaner,
}

/// Rend affichable la sortie d'un programme écrite pour un terminal : les
/// retours chariot (barres de progression d'apt, de wget…) réécrivent la
/// ligne, les séquences d'échappement (couleurs, curseur) et les autres
/// caractères de contrôle sont retirés. Une séquence ou un `\r\n` coupé
/// entre deux morceaux est traité correctement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cleaner {
    esc: Esc,
    /// `\r` vu : la ligne sera réécrite par le prochain caractère imprimable.
    cr: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Esc {
    #[default]
    None,
    /// Après ESC.
    Start,
    /// ESC [ … jusqu'à la lettre finale.
    Csi,
    /// ESC ] … jusqu'à BEL ou ESC \.
    Osc,
    OscEnd,
    /// ESC ( B et semblables : un caractère de plus à ignorer.
    Charset,
}

impl Cleaner {
    /// Ajoute `text` à `out`, nettoyé.
    pub fn push(&mut self, out: &mut String, text: &str) {
        for ch in text.chars() {
            match self.esc {
                Esc::Start => {
                    self.esc = match ch {
                        '[' => Esc::Csi,
                        ']' => Esc::Osc,
                        '(' | ')' | '*' | '+' | '#' | '%' => Esc::Charset,
                        _ => Esc::None,
                    };
                    continue;
                }
                Esc::Csi => {
                    if ('@'..='~').contains(&ch) {
                        self.esc = Esc::None;
                    }
                    continue;
                }
                Esc::Osc => {
                    match ch {
                        '\x07' => self.esc = Esc::None,
                        '\x1b' => self.esc = Esc::OscEnd,
                        _ => {}
                    }
                    continue;
                }
                Esc::OscEnd => {
                    self.esc = if ch == '\\' { Esc::None } else { Esc::Osc };
                    continue;
                }
                Esc::Charset => {
                    self.esc = Esc::None;
                    continue;
                }
                Esc::None => {}
            }
            match ch {
                '\x1b' => self.esc = Esc::Start,
                '\r' => self.cr = true,
                '\n' => {
                    self.cr = false;
                    out.push('\n');
                }
                '\x08' => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.pop();
                    }
                }
                '\t' => {
                    self.rewrite(out);
                    out.push_str("    ");
                }
                c if c.is_control() => {}
                c => {
                    self.rewrite(out);
                    out.push(c);
                }
            }
        }
    }

    /// Après un `\r` : efface la ligne en cours avant d'écrire.
    fn rewrite(&mut self, out: &mut String) {
        if self.cr {
            self.cr = false;
            let start = out.rfind('\n').map_or(0, |i| i + 1);
            out.truncate(start);
        }
    }
}

impl HostRun {
    /// Dernière ligne non vide de la sortie (ou l'erreur).
    pub fn last_line(&self) -> String {
        if let RunState::Failed(e) = &self.state {
            return e.clone();
        }
        self.output
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or_default()
            .trim()
            .to_owned()
    }

    /// Durée écoulée, terminée ou en cours.
    pub fn elapsed(&self) -> Option<Duration> {
        self.duration.or_else(|| self.started.map(|s| s.elapsed()))
    }
}

/// Événement envoyé par une exécution.
#[derive(Debug)]
pub enum Event {
    /// L'instant est pris côté tâche : la durée ne dépend pas du rythme
    /// auquel l'interface relève les événements.
    Started(Id, Instant),
    Output(Id, String),
    Finished(Id, Result<Option<u32>, String>, Instant),
}

/// Bilan d'une commande groupée.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub ok: usize,
    /// Terminées avec un code différent de 0.
    pub failed: usize,
    /// Pas pu s'exécuter (connexion, délai…).
    pub unreachable: usize,
    pub running: usize,
    pub queued: usize,
}

/// Une commande lancée sur plusieurs machines.
pub struct Batch {
    pub command: String,
    pub parallel: usize,
    pub timeout: Duration,
    pub started: Instant,
    pub hosts: Vec<HostRun>,
    events: mpsc::UnboundedReceiver<Event>,
    task: Option<JoinHandle<()>>,
}

impl Drop for Batch {
    /// Fermer l'onglet arrête les exécutions en cours.
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

impl Batch {
    pub(crate) fn new(
        command: String,
        parallel: usize,
        timeout: Duration,
        hosts: Vec<HostRun>,
        events: mpsc::UnboundedReceiver<Event>,
        task: Option<JoinHandle<()>>,
    ) -> Self {
        Self {
            command,
            parallel,
            timeout,
            started: Instant::now(),
            hosts,
            events,
            task,
        }
    }

    /// Range les événements reçus. Vrai si quelque chose a changé.
    pub fn pump(&mut self) -> bool {
        let mut changed = false;
        while let Ok(ev) = self.events.try_recv() {
            changed = true;
            self.apply(ev);
        }
        changed
    }

    fn apply(&mut self, ev: Event) {
        let id = match &ev {
            Event::Started(id, _) | Event::Output(id, _) | Event::Finished(id, _, _) => *id,
        };
        let Some(h) = self.hosts.iter_mut().find(|h| h.id == id) else {
            return;
        };
        match ev {
            Event::Started(_, at) => {
                h.state = RunState::Running;
                h.started = Some(at);
            }
            Event::Output(_, text) => {
                h.clean.push(&mut h.output, &text);
                if h.output.len() > MAX_OUTPUT {
                    let mut cut = h.output.len() - MAX_OUTPUT;
                    while !h.output.is_char_boundary(cut) {
                        cut += 1;
                    }
                    h.output.drain(..cut);
                }
            }
            Event::Finished(_, res, at) => {
                h.duration = h.started.map(|s| at.saturating_duration_since(s));
                h.state = match res {
                    Ok(code) => RunState::Done(code),
                    Err(e) => RunState::Failed(e),
                };
            }
        }
    }

    pub fn summary(&self) -> Summary {
        let mut s = Summary::default();
        for h in &self.hosts {
            match &h.state {
                RunState::Queued => s.queued += 1,
                RunState::Running => s.running += 1,
                RunState::Done(Some(0)) => s.ok += 1,
                RunState::Done(_) => s.failed += 1,
                RunState::Failed(_) => s.unreachable += 1,
            }
        }
        s
    }

    pub fn finished(&self) -> bool {
        self.hosts.iter().all(|h| h.state.finished())
    }

    /// Machines à relancer : échecs et injoignables.
    pub fn failed_ids(&self) -> Vec<Id> {
        self.hosts
            .iter()
            .filter(|h| h.state.finished() && !h.state.success())
            .map(|h| h.id)
            .collect()
    }

    /// Rapport texte de toutes les sorties, pour l'enregistrer.
    pub fn report(&self) -> String {
        let s = self.summary();
        let mut out = format!(
            "# Rackline : commande groupée\n# Commande : {}\n# {} machines : {} réussies, {} échecs, {} injoignables\n",
            self.command,
            self.hosts.len(),
            s.ok,
            s.failed,
            s.unreachable
        );
        for h in &self.hosts {
            let state = match &h.state {
                RunState::Queued => "en attente".to_owned(),
                RunState::Running => "en cours".to_owned(),
                RunState::Done(Some(c)) => format!("code {c}"),
                RunState::Done(None) => "terminé sans code".to_owned(),
                RunState::Failed(e) => format!("injoignable : {e}"),
            };
            out.push_str(&format!("\n===== {} ({state}) =====\n", h.name));
            out.push_str(&h.output);
            if !h.output.is_empty() && !h.output.ends_with('\n') {
                out.push('\n');
            }
        }
        out
    }
}

#[cfg(test)]
mod tests;
