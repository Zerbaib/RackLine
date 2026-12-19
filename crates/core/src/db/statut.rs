//! Tables de la page de statut : réglages, hôtes publics, sondes web,
//! bilans par jour et incidents.

use sqlx::Row;
use sqlx::mysql::MySqlRow;

use super::Db;
use crate::model::Id;
use crate::statut::{DayStat, Incident, NewProbe, Probe, PublicHost, Settings};
use crate::{Error, Result};

const PROBE_COLUMNS: &str =
    "id, name, public_group, kind, target, expect_code, keyword, timeout_s, position";

fn row_to_probe(r: MySqlRow) -> Result<Probe> {
    let kind: String = r.get("kind");
    Ok(Probe {
        id: r.get("id"),
        name: r.get("name"),
        public_group: r.get("public_group"),
        kind: kind.parse()?,
        target: r.get("target"),
        expect_code: r.get("expect_code"),
        keyword: r.get("keyword"),
        timeout_s: r.get("timeout_s"),
        position: r.get("position"),
    })
}

fn row_to_incident(r: MySqlRow) -> Incident {
    Incident {
        id: r.get("id"),
        service: r.get("service"),
        name: r.get("name"),
        started_at: r.get("started_at"),
        ended_at: r.get("ended_at"),
        reason: r.get("reason"),
    }
}

const INCIDENT_COLUMNS: &str = "id, service, name, started_at, ended_at, reason";

impl Db {
    /// Réglages de la page (valeurs par défaut si jamais enregistrés).
    pub async fn status_settings(&self) -> Result<Settings> {
        let row = sqlx::query(
            "SELECT title, subtitle, interval_s, history_days, incidents, show_latency
             FROM status_settings WHERE id = 1",
        )
        .fetch_optional(self.pool())
        .await?;
        Ok(match row {
            Some(r) => Settings {
                title: r.get("title"),
                subtitle: r.get("subtitle"),
                interval_s: r.get("interval_s"),
                history_days: r.get("history_days"),
                incidents: r.get("incidents"),
                show_latency: r.get("show_latency"),
            },
            None => Settings::default(),
        })
    }

    /// Enregistre les réglages.
    pub async fn save_status_settings(&self, s: &Settings) -> Result<()> {
        s.validate()?;
        sqlx::query(
            "INSERT INTO status_settings (id, title, subtitle, interval_s, history_days, incidents, show_latency)
             VALUES (1, ?, ?, ?, ?, ?, ?)
             ON DUPLICATE KEY UPDATE title = VALUES(title), subtitle = VALUES(subtitle),
             interval_s = VALUES(interval_s), history_days = VALUES(history_days),
             incidents = VALUES(incidents), show_latency = VALUES(show_latency)",
        )
        .bind(s.title.trim())
        .bind(s.subtitle.trim())
        .bind(s.interval_s)
        .bind(s.history_days)
        .bind(s.incidents)
        .bind(s.show_latency)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Hôtes publiés.
    pub async fn public_hosts(&self) -> Result<Vec<PublicHost>> {
        Ok(sqlx::query(
            "SELECT host_id, public_name, public_group FROM status_hosts ORDER BY public_group, public_name",
        )
        .fetch_all(self.pool())
        .await?
        .into_iter()
        .map(|r| PublicHost {
            host_id: r.get("host_id"),
            public_name: r.get("public_name"),
            public_group: r.get("public_group"),
        })
        .collect())
    }

    /// Publie un hôte (nom et groupe publics) ou le retire de la page.
    pub async fn set_public_host(&self, host_id: Id, public: Option<(&str, &str)>) -> Result<()> {
        match public {
            Some((name, group)) => {
                if name.trim().is_empty() {
                    return Err(Error::Invalid("nom public vide".into()));
                }
                sqlx::query(
                    "INSERT INTO status_hosts (host_id, public_name, public_group) VALUES (?, ?, ?)
                     ON DUPLICATE KEY UPDATE public_name = VALUES(public_name), public_group = VALUES(public_group)",
                )
                .bind(host_id)
                .bind(name.trim())
                .bind(group.trim())
                .execute(self.pool())
                .await?;
            }
            None => {
                sqlx::query("DELETE FROM status_hosts WHERE host_id = ?")
                    .bind(host_id)
                    .execute(self.pool())
                    .await?;
            }
        }
        Ok(())
    }

    /// Sondes web, dans l'ordre d'affichage.
    pub async fn probes(&self) -> Result<Vec<Probe>> {
        sqlx::query(&format!(
            "SELECT {PROBE_COLUMNS} FROM status_probes ORDER BY position, name"
        ))
        .fetch_all(self.pool())
        .await?
        .into_iter()
        .map(row_to_probe)
        .collect()
    }

    /// Une sonde.
    pub async fn probe(&self, id: Id) -> Result<Probe> {
        sqlx::query(&format!(
            "SELECT {PROBE_COLUMNS} FROM status_probes WHERE id = ?"
        ))
        .bind(id)
        .fetch_optional(self.pool())
        .await?
        .map(row_to_probe)
        .transpose()?
        .ok_or_else(|| Error::NotFound(format!("sonde {id}")))
    }

    /// Crée une sonde, placée en dernier.
    pub async fn create_probe(&self, p: &NewProbe) -> Result<Probe> {
        p.validate()?;
        let id = sqlx::query(
            "INSERT INTO status_probes (name, public_group, kind, target, expect_code, keyword, timeout_s, position)
             SELECT ?, ?, ?, ?, ?, ?, ?, COALESCE(MAX(position), 0) + 1 FROM status_probes",
        )
        .bind(p.name.trim())
        .bind(p.public_group.trim())
        .bind(p.kind.as_str())
        .bind(p.target.trim())
        .bind(p.expect_code)
        .bind(&p.keyword)
        .bind(p.timeout_s)
        .execute(self.pool())
        .await?
        .last_insert_id() as Id;
        self.probe(id).await
    }

    /// Modifie une sonde.
    pub async fn update_probe(&self, id: Id, p: &NewProbe) -> Result<Probe> {
        p.validate()?;
        sqlx::query(
            "UPDATE status_probes SET name = ?, public_group = ?, kind = ?, target = ?,
             expect_code = ?, keyword = ?, timeout_s = ? WHERE id = ?",
        )
        .bind(p.name.trim())
        .bind(p.public_group.trim())
        .bind(p.kind.as_str())
        .bind(p.target.trim())
        .bind(p.expect_code)
        .bind(&p.keyword)
        .bind(p.timeout_s)
        .bind(id)
        .execute(self.pool())
        .await?;
        self.probe(id).await
    }

    /// Supprime une sonde et son historique.
    pub async fn delete_probe(&self, id: Id) -> Result<()> {
        let n = sqlx::query("DELETE FROM status_probes WHERE id = ?")
            .bind(id)
            .execute(self.pool())
            .await?
            .rows_affected();
        if n == 0 {
            return Err(Error::NotFound(format!("sonde {id}")));
        }
        let service = format!("s{id}");
        sqlx::query("DELETE FROM status_days WHERE service = ?")
            .bind(&service)
            .execute(self.pool())
            .await?;
        sqlx::query("DELETE FROM status_incidents WHERE service = ?")
            .bind(&service)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Compte une vérification dans le bilan du jour.
    pub async fn record_check(
        &self,
        service: &str,
        day: i64,
        ok: bool,
        latency_ms: Option<u32>,
    ) -> Result<()> {
        let latency = if ok {
            latency_ms.unwrap_or(0) as u64
        } else {
            0
        };
        sqlx::query(
            "INSERT INTO status_days (service, day, checks, ok, latency_ms) VALUES (?, ?, 1, ?, ?)
             ON DUPLICATE KEY UPDATE checks = checks + 1, ok = ok + VALUES(ok),
             latency_ms = latency_ms + VALUES(latency_ms)",
        )
        .bind(service)
        .bind(day)
        .bind(u32::from(ok))
        .bind(latency)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Bilans à partir du jour `from` (inclus).
    pub async fn status_days(&self, from: i64) -> Result<Vec<DayStat>> {
        Ok(sqlx::query(
            "SELECT service, day, checks, ok, latency_ms FROM status_days WHERE day >= ? ORDER BY service, day",
        )
        .bind(from)
        .fetch_all(self.pool())
        .await?
        .into_iter()
        .map(|r| DayStat {
            service: r.get("service"),
            day: r.get::<i32, _>("day") as i64,
            checks: r.get("checks"),
            ok: r.get("ok"),
            latency_ms: r.get("latency_ms"),
        })
        .collect())
    }

    /// Ouvre un incident.
    pub async fn open_incident(
        &self,
        service: &str,
        name: &str,
        started_at: i64,
        reason: &str,
    ) -> Result<Id> {
        Ok(sqlx::query(
            "INSERT INTO status_incidents (service, name, started_at, ended_at, reason) VALUES (?, ?, ?, NULL, ?)",
        )
        .bind(service)
        .bind(name)
        .bind(started_at)
        .bind(reason)
        .execute(self.pool())
        .await?
        .last_insert_id() as Id)
    }

    /// Referme un incident.
    pub async fn close_incident(&self, id: Id, ended_at: i64) -> Result<()> {
        sqlx::query("UPDATE status_incidents SET ended_at = ? WHERE id = ?")
            .bind(ended_at)
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Incidents en cours.
    pub async fn open_incidents(&self) -> Result<Vec<Incident>> {
        Ok(sqlx::query(&format!(
            "SELECT {INCIDENT_COLUMNS} FROM status_incidents WHERE ended_at IS NULL ORDER BY started_at"
        ))
        .fetch_all(self.pool())
        .await?
        .into_iter()
        .map(row_to_incident)
        .collect())
    }

    /// Incidents commencés depuis `since` ou encore ouverts, du plus récent
    /// au plus ancien.
    pub async fn incidents(&self, since: i64, limit: u32) -> Result<Vec<Incident>> {
        Ok(sqlx::query(&format!(
            "SELECT {INCIDENT_COLUMNS} FROM status_incidents
             WHERE started_at >= ? OR ended_at IS NULL ORDER BY started_at DESC, id DESC LIMIT ?"
        ))
        .bind(since)
        .bind(limit)
        .fetch_all(self.pool())
        .await?
        .into_iter()
        .map(row_to_incident)
        .collect())
    }

    /// Oublie les bilans avant le jour `before_day` et les incidents
    /// terminés avant `before_ts`.
    pub async fn purge_status(&self, before_day: i64, before_ts: i64) -> Result<()> {
        sqlx::query("DELETE FROM status_days WHERE day < ?")
            .bind(before_day)
            .execute(self.pool())
            .await?;
        sqlx::query("DELETE FROM status_incidents WHERE ended_at IS NOT NULL AND ended_at < ?")
            .bind(before_ts)
            .execute(self.pool())
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::model::NewHost;
    use crate::statut::{NewProbe, ProbeKind, Settings};
    use crate::testing::test_db;

    #[tokio::test]
    async fn settings_and_public_hosts() {
        let Some(db) = test_db().await else { return };
        assert_eq!(db.status_settings().await.unwrap(), Settings::default());
        let s = Settings {
            title: "Statut zerbaib.fr".into(),
            subtitle: "Infra".into(),
            interval_s: 30,
            history_days: 30,
            incidents: 5,
            show_latency: false,
        };
        db.save_status_settings(&s).await.unwrap();
        db.save_status_settings(&s).await.unwrap();
        assert_eq!(db.status_settings().await.unwrap(), s);
        let bad = Settings {
            interval_s: 1,
            ..s.clone()
        };
        assert!(db.save_status_settings(&bad).await.is_err());

        let h = db
            .create_host(&NewHost {
                name: "pve2".into(),
                address: "10.0.10.6".into(),
                port: 22,
                ..Default::default()
            })
            .await
            .unwrap();
        db.set_public_host(h.id, Some(("Proxmox 2", "Infrastructure")))
            .await
            .unwrap();
        db.set_public_host(h.id, Some(("Proxmox 2 ", "Infra")))
            .await
            .unwrap();
        let p = db.public_hosts().await.unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].public_name, "Proxmox 2");
        assert_eq!(p[0].public_group, "Infra");
        assert!(db.set_public_host(h.id, Some((" ", "x"))).await.is_err());
        db.set_public_host(h.id, None).await.unwrap();
        assert!(db.public_hosts().await.unwrap().is_empty());
        db.set_public_host(h.id, Some(("P", ""))).await.unwrap();
        db.delete_host(h.id).await.unwrap();
        assert!(db.public_hosts().await.unwrap().is_empty(), "cascade");
    }

    #[tokio::test]
    async fn probes_days_incidents() {
        let Some(db) = test_db().await else { return };
        let new = NewProbe {
            name: "zerbaib.fr".into(),
            public_group: "Sites web".into(),
            kind: ProbeKind::Https,
            target: "https://zerbaib.fr".into(),
            expect_code: Some(200),
            keyword: "RackLine".into(),
            timeout_s: 10,
        };
        let a = db.create_probe(&new).await.unwrap();
        let b = db
            .create_probe(&NewProbe {
                name: "SMTP".into(),
                kind: ProbeKind::Tcp,
                target: "mail.zerbaib.fr:587".into(),
                expect_code: None,
                ..new.clone()
            })
            .await
            .unwrap();
        assert!(b.position > a.position);
        assert_eq!(db.probes().await.unwrap().len(), 2);
        let mut upd = new.clone();
        upd.name = "Site".into();
        assert_eq!(db.update_probe(a.id, &upd).await.unwrap().name, "Site");
        assert!(
            db.create_probe(&NewProbe {
                target: "ftp://x".into(),
                ..new.clone()
            })
            .await
            .is_err()
        );
        assert!(db.probe(999_999).await.is_err());

        let svc = a.service();
        db.record_check(&svc, 100, true, Some(20)).await.unwrap();
        db.record_check(&svc, 100, true, Some(40)).await.unwrap();
        db.record_check(&svc, 100, false, Some(999)).await.unwrap();
        db.record_check(&svc, 99, true, None).await.unwrap();
        let days = db.status_days(100).await.unwrap();
        assert_eq!(days.len(), 1);
        assert_eq!((days[0].checks, days[0].ok, days[0].latency_ms), (3, 2, 60));
        assert_eq!(db.status_days(0).await.unwrap().len(), 2);

        let i1 = db
            .open_incident(&svc, "Site", 1000, "HTTP 502")
            .await
            .unwrap();
        let i2 = db
            .open_incident(&svc, "Site", 5000, "délai dépassé")
            .await
            .unwrap();
        db.close_incident(i1, 2000).await.unwrap();
        let open = db.open_incidents().await.unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, i2);
        let all = db.incidents(0, 10).await.unwrap();
        assert_eq!(all[0].id, i2, "plus récent d'abord");
        assert_eq!(all[1].ended_at, Some(2000));
        assert_eq!(db.incidents(3000, 10).await.unwrap().len(), 1);

        db.purge_status(100, 3000).await.unwrap();
        assert_eq!(db.status_days(0).await.unwrap().len(), 1);
        assert_eq!(db.incidents(0, 10).await.unwrap().len(), 1, "ouvert gardé");

        db.delete_probe(a.id).await.unwrap();
        assert!(db.status_days(0).await.unwrap().is_empty());
        assert!(db.incidents(0, 10).await.unwrap().is_empty());
        assert!(db.delete_probe(a.id).await.is_err());
    }
}
