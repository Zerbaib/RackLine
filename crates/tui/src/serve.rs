//! `rl status --serve` : page de statut publique, à placer derrière un
//! reverse proxy (Caddy, nginx…).
//!
//! Le serveur n'écoute que sur l'adresse donnée (127.0.0.1:8484 par
//! défaut). Tout est en lecture seule et sans compte : aucun en-tête du
//! proxy n'est lu.
//!
//! Routes :
//! - `/` : la page ;
//! - `/api/statut.json` : rapport complet (voir
//!   [`rackline_core::statut::rapport::Report`]) ;
//! - `/api/services/{id}` : un service (`h12`, `s3`…) ;
//! - `/api/incidents.json` : les incidents de la période ;
//! - `/sante` : `ok` tant que le service tourne.

pub mod service;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use rackline_core::cache::now;
use rackline_core::statut::moteur::{Engine, Transition};
use rackline_core::statut::rapport::Report;
use rackline_core::workspace::Workspace;
use tokio::sync::RwLock;
use zeroize::Zeroizing;

/// Adresse d'écoute par défaut.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8484";
/// Nom de l'identifiant systemd qui porte le mot de passe maître.
pub const CREDENTIAL: &str = "rackline-maitre";

const PAGE: &str = include_str!("serve/page.html");
const SCRIPT: &str = include_str!("serve/statut.js");
const LOGO: &str = include_str!("../../../docs/logo/rackline.svg");

/// Dernier rapport publié (vide avant le premier tour).
pub type Shared = Arc<RwLock<Option<Report>>>;

/// Les routes du serveur.
pub fn router(state: Shared) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/statut.js", get(script))
        .route("/logo.svg", get(logo))
        .route("/api/statut.json", get(api_report))
        .route("/api/services/{id}", get(api_service))
        .route("/api/incidents.json", get(api_incidents))
        .route("/sante", get(|| async { "ok" }))
        .fallback(|| async { (StatusCode::NOT_FOUND, "introuvable") })
        .layer(axum::middleware::map_response(security_headers))
        .with_state(state)
}

/// En-têtes de sécurité communs.
async fn security_headers(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; \
             img-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'",
        ),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    r
}

fn typed(content_type: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, content_type)], body).into_response()
}

async fn page() -> Response {
    typed("text/html; charset=utf-8", PAGE)
}

async fn script() -> Response {
    typed("text/javascript; charset=utf-8", SCRIPT)
}

async fn logo() -> Response {
    typed("image/svg+xml", LOGO)
}

/// Réponse JSON de l'API : jamais en cache, lisible depuis un autre site.
fn json(status: StatusCode, value: &impl serde::Serialize) -> Response {
    let body = serde_json::to_string(value).unwrap_or_else(|_| "{}".into());
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
        ],
        body,
    )
        .into_response()
}

fn not_ready() -> Response {
    json(
        StatusCode::SERVICE_UNAVAILABLE,
        &serde_json::json!({ "erreur": "premier relevé en cours" }),
    )
}

async fn api_report(State(s): State<Shared>) -> Response {
    match &*s.read().await {
        Some(r) => json(StatusCode::OK, r),
        None => not_ready(),
    }
}

async fn api_service(State(s): State<Shared>, UrlPath(id): UrlPath<String>) -> Response {
    let id = id.trim_end_matches(".json");
    match &*s.read().await {
        None => not_ready(),
        Some(r) => match r.service(id) {
            Some(svc) => json(StatusCode::OK, svc),
            None => json(
                StatusCode::NOT_FOUND,
                &serde_json::json!({ "erreur": "service inconnu" }),
            ),
        },
    }
}

async fn api_incidents(State(s): State<Shared>) -> Response {
    match &*s.read().await {
        Some(r) => json(StatusCode::OK, &r.incidents),
        None => not_ready(),
    }
}

/// Lit le mot de passe maître : fichier donné, sinon identifiant systemd
/// (`$CREDENTIALS_DIRECTORY/rackline-maitre`). Rien si aucun des deux.
pub fn password_from(
    file: Option<&Path>,
    credentials_dir: Option<PathBuf>,
) -> Result<Option<Zeroizing<String>>> {
    let path = match (file, credentials_dir) {
        (Some(f), _) => f.to_owned(),
        (None, Some(dir)) if dir.join(CREDENTIAL).exists() => dir.join(CREDENTIAL),
        _ => return Ok(None),
    };
    let text = Zeroizing::new(
        std::fs::read_to_string(&path)
            .with_context(|| format!("lecture du mot de passe maître ({})", path.display()))?,
    );
    let pw = Zeroizing::new(text.trim_end_matches(['\r', '\n']).to_owned());
    anyhow::ensure!(
        !pw.is_empty(),
        "mot de passe maître vide ({})",
        path.display()
    );
    Ok(Some(pw))
}

/// Ligne de journal horodatée.
pub(crate) fn log(msg: impl std::fmt::Display) {
    let t = chrono::Local::now().format("%H:%M:%S");
    println!("{t} {msg}");
}

/// Texte d'un changement d'état.
pub fn describe(name: &str, t: &Transition) -> String {
    match t {
        Transition::Down { reason, .. } => format!("▼ {name} hors ligne : {reason}"),
        Transition::Up => format!("▲ {name} de retour"),
    }
}

/// Un tour : relire la configuration, vérifier, publier le rapport.
/// Une base injoignable n'arrête pas le service : le tour suivant
/// réessaie, la page garde le dernier rapport.
pub async fn tick(engine: &mut Engine, ws: &Workspace, shared: &Shared, first: &mut bool) {
    if let Err(e) = engine.load(ws).await {
        log(format!("configuration non relue : {e}"));
    }
    let db = match ws.db.directe() {
        Ok(db) => db,
        Err(e) => {
            log(e);
            return;
        }
    };
    if *first {
        match engine.resume(db, now()).await {
            Ok(()) => *first = false,
            Err(e) => log(format!("incidents ouverts non repris : {e}")),
        }
    }
    match engine.round(db, now()).await {
        Ok(changes) => {
            for (name, t) in &changes {
                log(describe(name, t));
            }
        }
        Err(e) => log(format!("relevé non enregistré : {e}")),
    }
    match engine.report(db, now()).await {
        Ok(r) => *shared.write().await = Some(r),
        Err(e) => log(format!("rapport non mis à jour : {e}")),
    }
}

/// Sert la page et relève les services jusqu'à `stop`.
pub async fn serve(
    ws: Workspace,
    listener: tokio::net::TcpListener,
    stop: impl std::future::Future<Output = ()>,
) -> Result<()> {
    let shared: Shared = Arc::new(RwLock::new(None));
    let local = listener.local_addr()?;
    let mut engine = Engine::new();
    if let Err(e) = engine.load(&ws).await {
        log(format!("configuration non lue : {e}"));
    }
    let probes = engine
        .services
        .iter()
        .filter(|s| s.key.starts_with('s'))
        .count();
    log(format!(
        "{} hôte(s) public(s), {probes} sonde(s) web, relevé toutes les {} s",
        engine.services.len() - probes,
        engine.settings.interval_s
    ));
    log(format!(
        "page de statut : http://{local}  (JSON : /api/statut.json)"
    ));
    let app = router(shared.clone());
    let (tx, rx) = tokio::sync::watch::channel(false);
    let server = tokio::spawn(async move {
        let mut rx = rx;
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = rx.wait_for(|v| *v).await;
            })
            .await
    });
    let mut first = true;
    tokio::pin!(stop);
    loop {
        tick(&mut engine, &ws, &shared, &mut first).await;
        let wait = Duration::from_secs(engine.settings.interval_s.max(1) as u64);
        tokio::select! {
            _ = &mut stop => break,
            _ = tokio::time::sleep(wait) => {}
        }
    }
    log("arrêt de la page de statut");
    let _ = tx.send(true);
    server.await??;
    Ok(())
}

#[cfg(test)]
mod tests;
