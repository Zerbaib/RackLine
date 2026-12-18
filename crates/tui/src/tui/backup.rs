//! Sauvegarde chiffrée : formulaires d'export et de restauration (touche B).

use rackline_core::backup::{Backup, Contents, Mode as RestoreMode, default_file_name};
use zeroize::Zeroizing;

use super::app::{App, Field, Form, FormKind};

const YES: &str = "☑";
const NO: &str = "☐ non";
const EXPORT: &str = "exporter";
const RESTORE: &str = "restaurer";
const MERGE: &str = "fusionner (ajouter ce qui manque)";
const REPLACE: &str = "remplacer tout";

/// Sauvegarde ouverte et aperçu calculé, en attente d'un second ↵.
pub struct PendingRestore {
    key: (String, Zeroizing<String>, RestoreMode),
    backup: Backup,
}

fn check(label: &'static str, what: String) -> Field {
    let on = format!("{YES} {what}");
    Field::choice(label, on.clone(), vec![on, NO.to_owned()])
}

fn checked(f: &Field) -> bool {
    f.value.starts_with(YES)
}

/// Le chemin par défaut : le dossier local (téléchargements) de l'appli.
fn default_path(app: &App) -> String {
    app.local_dir
        .join(default_file_name())
        .display()
        .to_string()
}

impl App {
    /// Formulaire d'export (`B`) ; `Action` bascule vers la restauration.
    pub async fn backup_form(&mut self, export: bool) -> Form {
        self.pending_restore = None;
        let actions = vec![EXPORT.to_owned(), RESTORE.to_owned()];
        if !export {
            return Form {
                kind: FormKind::Backup,
                title: " ⇩ Restaurer une sauvegarde ".into(),
                fields: vec![
                    Field::choice("Action", RESTORE, actions),
                    Field::text("Fichier", String::new()),
                    Field::secret("Mot de passe"),
                    Field::choice("Mode", MERGE, vec![MERGE.to_owned(), REPLACE.to_owned()]),
                ],
                focus: 1,
                error: None,
                note: Some(
                    "↵ affiche le contenu et l'aperçu, ↵ à nouveau restaure.\n\
                     Fusionner garde l'existant ; remplacer tout efface d'abord."
                        .into(),
                ),
            };
        }
        let n = self.ws.backup_counts().await.unwrap_or_default();
        Form {
            kind: FormKind::Backup,
            title: " ⇪ Exporter une sauvegarde ".into(),
            fields: vec![
                Field::choice("Action", EXPORT, actions),
                Field::text("Fichier", default_path(self)),
                check(
                    "Hôtes",
                    format!("hôtes et catégories ({} / {})", n.hosts, n.categories),
                ),
                check("Identifiants", format!("identifiants ({})", n.credentials)),
                check("Clés SSH", format!("clés SSH ({})", n.ssh_keys)),
                check("Empreintes", format!("empreintes ({})", n.known_hosts)),
                check("WireGuard", format!("profils WireGuard ({})", n.wg_profiles)),
                Field::secret("Mot de passe"),
                Field::secret("Confirmer"),
            ],
            focus: 1,
            error: None,
            note: Some(
                "Tout le fichier est chiffré avec ce mot de passe (Argon2id + XChaCha20-Poly1305).\n\
                 Il ne dépend ni de la base ni du mot de passe maître : il se restaure partout."
                    .into(),
            ),
        }
    }

    /// ↵ dans le formulaire : `Ok(Some(message))` quand c'est fini,
    /// `Ok(None)` quand l'aperçu vient d'être affiché.
    pub async fn backup_submit(&mut self, form: &mut Form) -> Result<Option<String>, String> {
        let v = |i: usize| form.fields[i].value.trim().to_owned();
        if v(0) == EXPORT {
            return self.backup_export(form).await.map(Some);
        }
        let path = super::app::expand_home(&v(1));
        if path.is_empty() {
            return Err("fichier de sauvegarde à choisir".into());
        }
        let password = Zeroizing::new(form.fields[2].value.clone());
        let mode = if v(3) == REPLACE {
            RestoreMode::Replace
        } else {
            RestoreMode::Merge
        };
        let key = (path.clone(), password, mode);
        if let Some(p) = self.pending_restore.take_if(|p| p.key == key) {
            let done = self
                .ws
                .restore_backup(&p.backup, mode)
                .await
                .map_err(|e| e.to_string())?;
            self.reload().await.map_err(|e| e.to_string())?;
            return Ok(Some(format!("Restauration terminée : {}.", done.summary())));
        }
        let backup = Backup::read(std::path::Path::new(&path), &key.1)
            .map_err(|e| format!("{path} : {e}"))?;
        let preview = self
            .ws
            .restore_preview(&backup, mode)
            .await
            .map_err(|e| e.to_string())?;
        form.note = Some(format!(
            "✓ sauvegarde du {}, faite sur {}\nContenu : {}\nAperçu : {}\n↵ pour restaurer, Échap pour annuler.",
            backup.created_at(),
            backup.origin(),
            backup.counts().summary(),
            preview.summary(),
        ));
        self.pending_restore = Some(PendingRestore { key, backup });
        Ok(None)
    }

    async fn backup_export(&mut self, form: &Form) -> Result<String, String> {
        let f = &form.fields;
        let path = super::app::expand_home(f[1].value.trim());
        if path.is_empty() {
            return Err("fichier de sauvegarde à choisir".into());
        }
        if f[7].value != f[8].value {
            return Err("les deux mots de passe diffèrent".into());
        }
        let contents = Contents {
            hosts: checked(&f[2]),
            credentials: checked(&f[3]),
            ssh_keys: checked(&f[4]),
            known_hosts: checked(&f[5]),
            wg_profiles: checked(&f[6]),
        };
        let backup = self
            .ws
            .export_backup(contents)
            .await
            .map_err(|e| e.to_string())?;
        backup
            .write(std::path::Path::new(&path), &f[7].value)
            .map_err(|e| e.to_string())?;
        Ok(format!(
            "Sauvegarde enregistrée : {path} ({}).",
            backup.counts().summary()
        ))
    }
}
