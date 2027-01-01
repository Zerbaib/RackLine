//! Tests de la TUI : rendu sur un terminal virtuel et scénarios clavier.

use std::collections::VecDeque;
use std::path::PathBuf;

use anyhow::Result;
use rackline_core::config::Config;
use rackline_core::testing;
use rackline_core::workspace::Workspace;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::app::{App, HostMetrics, Item, Mode};
use super::*;

const MASTER: &str = "maitre-de-test";

/// Script d'événements ; une fois vide, le test échoue proprement.
struct Script(VecDeque<Event>);

impl Events for Script {
    fn next(&mut self, _timeout: Duration) -> Result<Option<Event>> {
        match self.0.pop_front() {
            Some(e) => Ok(Some(e)),
            None => anyhow::bail!("fin du script"),
        }
    }
}

fn k(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn ev(code: KeyCode) -> Event {
    Event::Key(k(code))
}

fn text(s: &str) -> Vec<Event> {
    s.chars().map(|c| ev(KeyCode::Char(c))).collect()
}

fn script(parts: Vec<Vec<Event>>) -> Script {
    Script(parts.into_iter().flatten().collect())
}

fn terminal() -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(150, 40)).unwrap()
}

/// Texte affiché sur le terminal virtuel.
fn screen(t: &Terminal<TestBackend>) -> String {
    let buf = t.backend().buffer();
    let mut s = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            s.push_str(buf[(x, y)].symbol());
        }
        s.push('\n');
    }
    s
}

async fn config() -> Option<PathBuf> {
    testing::test_config(&testing::temp_dir("tui"), MASTER).await
}

async fn app() -> Option<App> {
    let path = config().await?;
    let ws = Workspace::open(&path, MASTER).await.unwrap();
    Some(App::new(ws).await.unwrap())
}

async fn press(app: &mut App, keys: &[KeyEvent]) {
    for key in keys {
        handle_key(app, *key).await;
    }
}

async fn typ(app: &mut App, s: &str) {
    for c in s.chars() {
        handle_key(app, k(KeyCode::Char(c))).await;
    }
}

fn draw(app: &App) -> String {
    let mut t = terminal();
    t.draw(|f| ui::draw(f, app)).unwrap();
    screen(&t)
}

/// Place le champ `idx` du formulaire ouvert sur `value`.
async fn choose(app: &mut App, idx: usize, value: &str) {
    let Mode::Form(f) = &mut app.mode else {
        panic!("pas de formulaire")
    };
    f.focus = idx;
    for _ in 0..20 {
        let Mode::Form(f) = &app.mode else {
            unreachable!()
        };
        if f.fields[idx].value == value {
            return;
        }
        handle_key(app, k(KeyCode::Right)).await;
    }
    panic!("choix « {value} » absent");
}

/// Remplit une démo : 2 catégories, 2 hôtes.
async fn seed(app: &mut App) {
    press(app, &[k(KeyCode::Char('c'))]).await;
    typ(app, "Homelab").await;
    press(app, &[k(KeyCode::Enter)]).await;
    press(app, &[k(KeyCode::Char('c'))]).await;
    typ(app, "Réseau").await;
    choose(app, 1, "Homelab").await;
    press(app, &[k(KeyCode::Enter)]).await;
    let reseau = app.tree.find_path("Homelab/Réseau").unwrap().category.id;
    app.selected = app
        .items
        .iter()
        .position(|i| matches!(i, Item::Category { id, .. } if *id == reseau))
        .unwrap();
    press(app, &[k(KeyCode::Char('a'))]).await;
    typ(app, "rb5009").await;
    press(app, &[k(KeyCode::Tab)]).await;
    typ(app, "192.168.88.1").await;
    // Type : linux -> routeros
    press(
        app,
        &[
            k(KeyCode::Tab),
            k(KeyCode::Tab),
            k(KeyCode::Right),
            k(KeyCode::Enter),
        ],
    )
    .await;
    press(app, &[k(KeyCode::Char('a'))]).await;
    typ(app, "vps-alma").await;
    press(app, &[k(KeyCode::Tab)]).await;
    typ(app, "10.0.20.11").await;
    choose(app, 4, "/").await;
    press(
        app,
        &[k(KeyCode::Left), k(KeyCode::Right), k(KeyCode::Enter)],
    )
    .await;
}

#[tokio::test]
async fn seed_and_render_tree() {
    let Some(mut app) = app().await else { return };
    let empty = draw(&app);
    assert_eq!(app.items, vec![Item::Poste]);
    assert!(empty.contains("machine qui héberge Rackline"), "{empty}");
    assert!(empty.contains("Ressources") && empty.contains("Capteurs"));
    seed(&mut app).await;
    assert!(matches!(app.mode, Mode::Normal));
    let s = draw(&app);
    assert!(s.contains("Homelab"), "{s}");
    assert!(s.contains("rb5009"));
    assert!(s.contains("Sans catégorie"));
    assert!(s.contains("vps-alma"));
    let rb = app.ws.db.host_by_name("rb5009").await.unwrap();
    assert_eq!(rb.kind.as_str(), "routeros");
    assert_eq!(
        app.tree.path_of(rb.category_id.unwrap()).unwrap(),
        "Homelab/Réseau"
    );
    assert_eq!(
        app.ws
            .db
            .host_by_name("vps-alma")
            .await
            .unwrap()
            .category_id,
        None
    );
}

#[tokio::test]
async fn navigation_collapse_tabs_help() {
    let Some(mut app) = app().await else { return };
    seed(&mut app).await;
    press(&mut app, &[k(KeyCode::Char('j')), k(KeyCode::Char('h'))]).await;
    assert_eq!(app.selected_item(), Some(&Item::Poste));
    assert!(draw(&app).contains("⌂ Ce poste"));
    press(&mut app, &[k(KeyCode::Home), k(KeyCode::Down)]).await;
    assert!(matches!(app.selected_item(), Some(Item::Category { .. })));
    let s = draw(&app);
    assert!(s.contains("hôte(s) dans cette catégorie"));
    let before = app.items.len();
    press(&mut app, &[k(KeyCode::Char(' '))]).await;
    assert!(app.items.len() < before);
    assert!(draw(&app).contains("▸"));
    press(&mut app, &[k(KeyCode::Enter)]).await; // déplie
    assert_eq!(app.items.len(), before);
    press(
        &mut app,
        &[
            k(KeyCode::End),
            k(KeyCode::Char('k')),
            k(KeyCode::Char('j')),
        ],
    )
    .await;
    assert!(app.selected_host().is_some());
    press(&mut app, &[k(KeyCode::Up), k(KeyCode::Down)]).await;

    // Hôte sans identifiant : pas de session, message d'erreur.
    press(&mut app, &[k(KeyCode::Enter), k(KeyCode::Char('t'))]).await;
    assert_eq!(app.tabs.len(), 1);
    assert!(app.status.contains("aucun identifiant"), "{}", app.status);
    press(
        &mut app,
        &[KeyEvent::new(KeyCode::Char('9'), KeyModifiers::ALT)],
    )
    .await;
    assert_eq!(app.active_tab, 0);

    // Aide
    press(&mut app, &[k(KeyCode::Char('?'))]).await;
    assert!(draw(&app).contains("Raccourcis"));
    press(&mut app, &[k(KeyCode::Char('x'))]).await;
    assert!(matches!(app.mode, Mode::Normal));

    press(&mut app, &[k(KeyCode::F(5))]).await;
    assert!(app.status.contains("Rechargé"));
    press(&mut app, &[k(KeyCode::Char('z'))]).await;
    press(&mut app, &[k(KeyCode::Char('L'))]).await;
    assert!(app.locked);
    press(&mut app, &[ctrl('c')]).await;
    assert!(app.quit);
}

#[tokio::test]
async fn search_filters_tree() {
    let Some(mut app) = app().await else { return };
    seed(&mut app).await;
    press(&mut app, &[k(KeyCode::Char('/'))]).await;
    typ(&mut app, "10.0.2").await;
    assert!(draw(&app).contains("« 10.0.2 »"));
    assert_eq!(app.selected_host().unwrap().name, "vps-alma");
    assert!(
        !app.items
            .iter()
            .any(|i| matches!(i, Item::Host { host, .. } if host.name == "rb5009"))
    );
    press(
        &mut app,
        &[
            k(KeyCode::Backspace),
            k(KeyCode::Down),
            k(KeyCode::Up),
            k(KeyCode::Tab),
        ],
    )
    .await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.search, "10.0.");
    press(&mut app, &[k(KeyCode::Char('/')), k(KeyCode::Esc)]).await;
    assert!(app.search.is_empty());
}

#[tokio::test]
async fn edit_host_and_errors() {
    let Some(mut app) = app().await else { return };
    seed(&mut app).await;
    let id = app.ws.db.host_by_name("vps-alma").await.unwrap().id;
    app.selected = app
        .items
        .iter()
        .position(|i| matches!(i, Item::Host { host, .. } if host.id == id))
        .unwrap();
    press(&mut app, &[k(KeyCode::Char('e'))]).await;
    assert!(draw(&app).contains("Modifier vps-alma"));
    // Port invalide
    press(&mut app, &[k(KeyCode::Tab), k(KeyCode::Tab), ctrl('u')]).await;
    typ(&mut app, "abc").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(draw(&app).contains("port invalide"));
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, "2222").await;
    press(&mut app, &[k(KeyCode::Backspace)]).await;
    typ(&mut app, "2").await;
    // Notes
    press(&mut app, &[k(KeyCode::BackTab), k(KeyCode::Up)]).await;
    for _ in 0..7 {
        press(&mut app, &[k(KeyCode::Down)]).await;
    }
    typ(&mut app, "AlmaLinux 9").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    let h = app.ws.db.host(id).await.unwrap();
    assert_eq!((h.port, h.notes.as_str()), (2222, "AlmaLinux 9"));
    assert!(draw(&app).contains("AlmaLinux 9"));

    // Nom vide refusé, Échap annule
    press(&mut app, &[k(KeyCode::Char('a')), k(KeyCode::Enter)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.error.is_some()));
    press(&mut app, &[k(KeyCode::Esc)]).await;
    assert!(matches!(app.mode, Mode::Normal));
}

#[tokio::test]
async fn categories_edit_move_shift_delete() {
    let Some(mut app) = app().await else { return };
    seed(&mut app).await;
    press(&mut app, &[k(KeyCode::Char('c'))]).await;
    typ(&mut app, "VPS").await;
    choose(&mut app, 1, "/").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    let vps = app.tree.find_path("VPS").unwrap().category.id;
    let select = |app: &mut App, id: i64| {
        app.selected = app
            .items
            .iter()
            .position(|i| matches!(i, Item::Category { id: x, .. } if *x == id))
            .unwrap();
    };
    select(&mut app, vps);
    press(&mut app, &[k(KeyCode::Char('['))]).await;
    assert_eq!(app.tree.roots[0].category.name, "VPS");
    press(&mut app, &[k(KeyCode::Char(']'))]).await;
    assert_eq!(app.tree.roots[1].category.name, "VPS");

    // Renommer et déplacer sous Homelab
    press(&mut app, &[k(KeyCode::Char('r')), ctrl('u')]).await;
    typ(&mut app, "Clients").await;
    choose(&mut app, 1, "Homelab").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    press(
        &mut app,
        &[k(KeyCode::Tab), k(KeyCode::Right), k(KeyCode::Enter)],
    )
    .await;
    assert!(
        app.tree.find_path("Homelab/Clients").is_some(),
        "{:?}",
        app.status
    );

    // Suppression : refus puis acceptation
    let id = app.tree.find_path("Homelab/Clients").unwrap().category.id;
    select(&mut app, id);
    press(&mut app, &[k(KeyCode::Char('d'))]).await;
    assert!(draw(&app).contains("Confirmer"));
    press(&mut app, &[k(KeyCode::Char('x')), k(KeyCode::Char('n'))]).await;
    assert!(app.tree.find_path("Homelab/Clients").is_some());
    press(&mut app, &[k(KeyCode::Delete), k(KeyCode::Char('o'))]).await;
    assert!(app.tree.find_path("Homelab/Clients").is_none());

    // Supprimer un hôte
    app.select_first_host();
    let name = app.selected_host().unwrap().name.clone();
    press(&mut app, &[k(KeyCode::Char('d')), k(KeyCode::Char('y'))]).await;
    assert!(app.ws.db.host_by_name(&name).await.is_err());
}

#[tokio::test]
async fn vault_credentials_and_keys() {
    let Some(mut app) = app().await else { return };
    press(&mut app, &[k(KeyCode::Char('v'))]).await;
    assert!(draw(&app).contains("Coffre vide"));
    // Identifiant incomplet puis complet
    press(&mut app, &[k(KeyCode::Char('n')), k(KeyCode::Enter)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.error.is_some()));
    typ(&mut app, "admin-lan").await;
    press(&mut app, &[k(KeyCode::Tab)]).await;
    typ(&mut app, "admin").await;
    press(&mut app, &[k(KeyCode::Tab)]).await;
    typ(&mut app, "s3cr3t").await;
    assert!(draw(&app).contains("••••••"));
    press(&mut app, &[k(KeyCode::Enter)]).await;
    let c = &app.ws.db.credentials().await.unwrap()[0];
    assert_eq!(c.secret(app.ws.key()).unwrap().as_str(), "s3cr3t");

    // Import de clé : fichier absent, pas une clé, puis une vraie
    let dir = testing::temp_dir("tui-key");
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("id_test");
    std::fs::write(
        &key,
        "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----\n",
    )
    .unwrap();
    std::fs::write(dir.join("id_test.pub"), "ssh-ed25519 AAAAC3Nza test\n").unwrap();
    std::fs::write(dir.join("faux"), "bonjour").unwrap();
    press(&mut app, &[k(KeyCode::Char('v')), k(KeyCode::Char('i'))]).await;
    typ(&mut app, "cle").await;
    press(&mut app, &[k(KeyCode::Tab), ctrl('u')]).await;
    typ(&mut app, "/nulle/part").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.error.is_some()));
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, dir.join("faux").to_str().unwrap()).await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(
        matches!(&app.mode, Mode::Form(f) if f.error.as_deref().unwrap().contains("pas une clé"))
    );
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, key.to_str().unwrap()).await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(app.status.contains("ssh-ed25519"), "{}", app.status);
    let k1 = app.ws.db.ssh_key_by_name("cle").await.unwrap();
    assert!(k1.private_key(app.ws.key()).unwrap().contains("abc"));

    // Vue coffre, navigation et suppression
    press(&mut app, &[k(KeyCode::Char('v'))]).await;
    let s = draw(&app);
    assert!(s.contains("admin-lan") && s.contains("clé ssh-ed25519"));
    press(
        &mut app,
        &[
            k(KeyCode::Char('j')),
            k(KeyCode::Down),
            k(KeyCode::Char('k')),
            k(KeyCode::Up),
            k(KeyCode::Char('x')),
        ],
    )
    .await;
    press(
        &mut app,
        &[
            k(KeyCode::Char('j')),
            k(KeyCode::Char('d')),
            k(KeyCode::Char('o')),
        ],
    )
    .await;
    assert!(matches!(app.mode, Mode::Vault { .. }));
    assert!(app.ws.db.ssh_keys().await.unwrap().is_empty());
    press(&mut app, &[k(KeyCode::Char('d')), k(KeyCode::Char('o'))]).await;
    assert!(app.ws.db.credentials().await.unwrap().is_empty());
    press(&mut app, &[k(KeyCode::Char('d'))]).await;
    assert!(matches!(app.mode, Mode::Vault { .. }));
    press(&mut app, &[k(KeyCode::Esc)]).await;
    assert!(matches!(app.mode, Mode::Normal));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn host_with_credential_and_key_shows_them() {
    let Some(mut app) = app().await else { return };
    let key = app.ws.key().clone();
    app.ws
        .db
        .create_credential(&key, "admin-pve", "root", "x")
        .await
        .unwrap();
    app.ws
        .db
        .create_ssh_key(&key, "hugo", "ssh-ed25519", "ssh-ed25519 AAA", "PRIV")
        .await
        .unwrap();
    app.reload().await.unwrap();
    press(&mut app, &[k(KeyCode::Char('a'))]).await;
    typ(&mut app, "pve1").await;
    press(&mut app, &[k(KeyCode::Tab)]).await;
    typ(&mut app, "10.0.10.5").await;
    choose(&mut app, 5, "admin-pve").await;
    choose(&mut app, 6, "hugo").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    let s = draw(&app);
    assert!(s.contains("admin-pve (root)"), "{s}");
    assert!(s.contains("hugo"));
    // L'édition reprend l'identifiant et la clé
    press(&mut app, &[k(KeyCode::Char('e'))]).await;
    assert!(
        matches!(&app.mode, Mode::Form(f) if f.fields[5].value == "admin-pve" && f.fields[6].value == "hugo")
    );
}

#[tokio::test]
async fn settings_tunnel_and_lock() {
    let Some(mut app) = app().await else { return };
    press(&mut app, &[k(KeyCode::Char('S'))]).await;
    assert!(draw(&app).contains("Réglages"));
    // Activer sans clé privée : refusé
    press(&mut app, &[k(KeyCode::Right), k(KeyCode::Enter)]).await;
    assert!(
        matches!(&app.mode, Mode::Form(f) if f.error.as_deref().unwrap().contains("clé privée"))
    );
    // Keepalive invalide
    for _ in 0..5 {
        press(&mut app, &[k(KeyCode::Tab)]).await;
    }
    typ(&mut app, "x").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(
        matches!(&app.mode, Mode::Form(f) if f.error.as_deref().unwrap().contains("keepalive"))
    );
    press(&mut app, &[k(KeyCode::Backspace), k(KeyCode::Tab)]).await;
    typ(&mut app, "pas-une-cle").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(
        matches!(&app.mode, Mode::Form(f) if f.error.as_deref().unwrap().contains("clé WireGuard"))
    );
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, "générer").await;
    // Clé pré-partagée mal formée.
    press(&mut app, &[k(KeyCode::Tab)]).await;
    typ(&mut app, "courte").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(
        matches!(&app.mode, Mode::Form(f) if f.error.as_deref().unwrap().contains("pré-partagée"))
    );
    let (psk, _) = rackline_core::tunnel::generate_keypair().unwrap();
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, &psk).await;
    // Fichier .conf, puis délai de verrouillage invalide.
    press(&mut app, &[k(KeyCode::Tab), k(KeyCode::Tab), ctrl('u')]).await;
    typ(&mut app, "z").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(
        matches!(&app.mode, Mode::Form(f) if f.error.as_deref().unwrap().contains("verrouillage"))
    );
    press(&mut app, &[k(KeyCode::Backspace)]).await;
    typ(&mut app, "5").await;
    // Clé générée, mais adresse, clé du pair et endpoint manquent.
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.error.as_deref().unwrap().contains("invalide")));
    let (_, pair) = rackline_core::tunnel::generate_keypair().unwrap();
    // Remonte au champ « Adresse » (9 → 1).
    for _ in 0..8 {
        press(&mut app, &[k(KeyCode::BackTab)]).await;
    }
    typ(&mut app, "10.66.0.2/32").await;
    press(&mut app, &[k(KeyCode::Tab)]).await;
    typ(&mut app, "vpn.example.net:51820").await;
    press(&mut app, &[k(KeyCode::Tab)]).await;
    typ(&mut app, &pair).await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(app.mode, Mode::Normal), "{:?}", app.mode);
    let c = Config::load(&app.ws.config_path).unwrap();
    assert!(c.tunnel.enabled);
    assert_eq!(c.tunnel.endpoint, "vpn.example.net:51820");
    assert_eq!(c.tunnel.peer_public_key, pair);
    assert_eq!(c.vault.lock_after_minutes, 5);
    assert_eq!(
        app.ws
            .config
            .wg_preshared_key(app.ws.local_key())
            .unwrap()
            .unwrap()
            .as_str(),
        psk.as_str()
    );
    assert!(c.tunnel.preshared_key.is_some());
    let pk = app.ws.wg_public_key().unwrap();
    assert!(app.status.contains(&pk), "{}", app.status);
    // Le tunnel sera monté au prochain déverrouillage.
    assert!(draw(&app).contains("prochain déverrouillage"));
    press(&mut app, &[k(KeyCode::Char('S'))]).await;
    let screen = draw(&app);
    assert!(
        screen.contains("Clé publique") && screen.contains(&pk),
        "{screen}"
    );
    press(&mut app, &[k(KeyCode::Esc)]).await;
}

/// F3 : réglages du tunnel lus dans un fichier WireGuard standard.
#[tokio::test]
async fn settings_import_wg_conf() {
    let Some(mut app) = app().await else { return };
    let (privee, _) = rackline_core::tunnel::generate_keypair().unwrap();
    let (_, pair) = rackline_core::tunnel::generate_keypair().unwrap();
    let (psk, _) = rackline_core::tunnel::generate_keypair().unwrap();
    let dir = testing::temp_dir("tui-wgconf");
    std::fs::create_dir_all(&dir).unwrap();
    let conf = dir.join("wg0.conf");
    std::fs::write(
        &conf,
        format!(
            "[Interface]\nPrivateKey = {}\nAddress = 10.66.0.7/32\n\n[Peer]\nPublicKey = {pair}\nPresharedKey = {}\nEndpoint = vpn.exemple.fr:51820\nAllowedIPs = 10.66.0.0/24\n",
            privee.as_str(),
            psk.as_str()
        ),
    )
    .unwrap();
    std::fs::write(dir.join("vide.conf"), "[Interface]\n").unwrap();
    press(&mut app, &[k(KeyCode::Char('S'))]).await;
    // Sans chemin : le champ prend le focus.
    press(&mut app, &[k(KeyCode::F(3))]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.focus == 8 && f.error.is_some()));
    for (path, err) in [("absent.conf", "absent.conf"), ("vide.conf", "[Peer]")] {
        press(&mut app, &[ctrl('u')]).await;
        typ(&mut app, dir.join(path).to_str().unwrap()).await;
        press(&mut app, &[k(KeyCode::F(3))]).await;
        assert!(
            matches!(&app.mode, Mode::Form(f) if f.error.as_deref().unwrap().contains(err)),
            "{:?}",
            app.mode
        );
    }
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, conf.to_str().unwrap()).await;
    press(&mut app, &[k(KeyCode::F(3))]).await;
    let s = draw(&app);
    assert!(s.contains("clé pré-partagée comprise"), "{s}");
    assert!(
        s.contains("10.66.0.7/32") && !s.contains(psk.as_str()),
        "{s}"
    );
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(app.mode, Mode::Normal), "{:?}", app.mode);
    let c = &app.ws.config;
    assert!(c.tunnel.enabled);
    assert_eq!(c.tunnel.endpoint, "vpn.exemple.fr:51820");
    assert_eq!(c.tunnel.peer_public_key, pair);
    assert_eq!(
        c.wg_private_key(app.ws.local_key()).unwrap().as_str(),
        privee.as_str()
    );
    assert_eq!(
        c.wg_preshared_key(app.ws.local_key())
            .unwrap()
            .unwrap()
            .as_str(),
        psk.as_str()
    );
    // `aucune` retire la clé pré-partagée.
    press(&mut app, &[k(KeyCode::Char('S'))]).await;
    for _ in 0..7 {
        press(&mut app, &[k(KeyCode::Tab)]).await;
    }
    typ(&mut app, "aucune").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(app.ws.config.tunnel.preshared_key.is_none());
}

#[tokio::test]
async fn unlock_screen_then_quit() {
    let Some(path) = config().await else { return };
    let mut t = terminal();
    let mut events = script(vec![
        vec![ev(KeyCode::F(1)), Event::FocusGained],
        text("faux"),
        vec![ev(KeyCode::Enter)],
        text("x"),
        vec![ev(KeyCode::Backspace)],
        text(MASTER),
        vec![Event::Key(ctrl('m'))],
        vec![Event::FocusLost, ev(KeyCode::Char('q'))],
    ]);
    main_loop(&mut t, &path, &mut events).await.unwrap();
    assert!(events.0.is_empty());
}

#[tokio::test]
async fn unlock_screen_escape_and_lock_cycle() {
    let Some(path) = config().await else { return };
    let mut t = terminal();
    let mut events = script(vec![vec![ev(KeyCode::Esc)]]);
    main_loop(&mut t, &path, &mut events).await.unwrap();

    // Déverrouille, verrouille (L), puis quitte depuis l'écran verrouillé.
    let mut events = script(vec![
        text(MASTER),
        vec![ev(KeyCode::Enter), ev(KeyCode::Char('L'))],
    ]);
    let err = main_loop(&mut t, &path, &mut events).await.unwrap_err();
    assert!(err.to_string().contains("fin du script"));
    assert!(screen(&t).contains("Coffre verrouillé"));
}

#[tokio::test]
async fn first_run_setup() {
    let Some(base) = testing::server_url() else {
        return;
    };
    let parts = testing::parse_server_url(&base).unwrap();
    let name = testing::create_database().await.unwrap();
    let dir = testing::temp_dir("tui-setup");
    let path = dir.join("config.toml");
    let mut t = terminal();
    let field = |v: &str| {
        let mut e = vec![Event::Key(ctrl('u'))];
        e.extend(text(v));
        e.push(ev(KeyCode::Tab));
        e
    };
    let mut events = script(vec![
        field(&parts.host),
        field("pas-un-port"),
        field(&parts.user),
        field(&name),
        field(&parts.password),
        vec![ev(KeyCode::Tab); 9], // tunnel WireGuard laissé désactivé
        field("m1"),
        field("m2"),
        vec![ev(KeyCode::Enter)], // mots de passe différents
        vec![ev(KeyCode::BackTab), Event::Key(ctrl('u'))],
        text("m1"),
        vec![ev(KeyCode::Enter)], // port invalide
        vec![ev(KeyCode::Tab), ev(KeyCode::Tab), Event::Key(ctrl('u'))],
        text(&parts.port.to_string()),
        vec![ev(KeyCode::Tab), ev(KeyCode::Tab), Event::Key(ctrl('u'))],
        text("base_inexistante"), // base absente : erreur MariaDB
        vec![ev(KeyCode::Enter), Event::Key(ctrl('u'))],
        text(&name),
        vec![
            Event::Key(ctrl('j')),
            Event::Resize(150, 40),
            ev(KeyCode::Char('q')),
        ],
    ]);
    main_loop(&mut t, &path, &mut events).await.unwrap();
    assert!(path.exists());
    // Le coffre de la base existe et s'ouvre avec le mot de passe maître.
    Workspace::open(&path, "m1").await.unwrap();

    let other = testing::temp_dir("tui-setup2").join("config.toml");
    let mut events = script(vec![vec![ev(KeyCode::Esc)]]);
    main_loop(&mut t, &other, &mut events).await.unwrap();
    assert!(!other.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn gauges_and_lock_rendering() {
    for (p, w) in [
        (Some(10.0), 80),
        (Some(70.0), 80),
        (Some(95.0), 20),
        (None, 80),
    ] {
        let l = ui::gauge_line("CPU", p, w);
        assert!(l.to_string().starts_with("CPU"));
    }
    let mut t = terminal();
    t.draw(|f| ui::draw_lock(f, 3, Some("Mot de passe incorrect")))
        .unwrap();
    let s = screen(&t);
    assert!(s.contains("•••") && s.contains("incorrect"));
}

#[test]
fn normalize_enter() {
    assert_eq!(normalize(ctrl('m')).code, KeyCode::Enter);
    assert_eq!(normalize(ctrl('j')).code, KeyCode::Enter);
    assert_eq!(normalize(k(KeyCode::Char('m'))).code, KeyCode::Char('m'));
    let _ = KeyEventKind::Press;
}

#[tokio::test]
async fn poste_panel_and_refresh() {
    let Some(mut app) = app().await else { return };
    // Relevé sans poste : message d'attente.
    app.poste = None;
    app.selected = 0;
    assert!(draw(&app).contains("Relevé en cours"));
    for _ in 0..32 {
        app.refresh_poste();
    }
    assert_eq!(app.rx_history.len(), 30);
    let p = app.poste.as_mut().unwrap();
    p.load = None;
    p.sensors.clear();
    p.power_watts = None;
    assert!(draw(&app).contains("Aucun capteur lisible"));
    let p = app.poste.as_mut().unwrap();
    p.load = Some([0.42, 0.38, 0.35]);
    p.power_watts = Some(38.0);
    p.sensors = vec![rackline_core::poste::Sensor {
        label: "CPU".into(),
        value: "48 °C".into(),
    }];
    p.disks = vec![rackline_core::poste::DiskUsage {
        mount: "/srv".into(),
        used: 1 << 30,
        total: 4 << 30,
    }];
    p.net = vec![rackline_core::poste::NetRate {
        name: "enp5s0".into(),
        rx: 1_258_291,
        tx: 184_320,
    }];
    let s = draw(&app);
    for txt in [
        "0,42  0,38  0,35",
        "38 W (RAPL)",
        "48 °C",
        "/srv",
        "1,2 Mo/s",
        "180 Ko/s",
    ] {
        assert!(s.contains(txt), "{txt} absent :\n{s}");
    }
}

#[test]
fn spark_bars() {
    assert_eq!(ui::spark([0.0, 50.0, 100.0, 200.0], 100.0), "▁▅██");
    assert_eq!(ui::spark([3.0], 0.0), "▁");
    assert_eq!(ui::short_label("/opt/client-code", 8), "/opt/cl…");
    assert_eq!(ui::short_label("/srv", 8), "/srv");
}

/// Hôte joignable sur le serveur SSH de test, avec identifiant.
async fn ssh_host(app: &mut App, srv: &testing::TestSsh) -> rackline_core::model::Host {
    let key = app.ws.key().clone();
    let cred = app
        .ws
        .db
        .create_credential(&key, "test", testing::SSH_USER, testing::SSH_PASSWORD)
        .await
        .unwrap();
    let h = app
        .ws
        .db
        .create_host(&rackline_core::model::NewHost {
            name: "srv-test".into(),
            address: "127.0.0.1".into(),
            port: srv.port,
            credential_id: Some(cred),
            ..Default::default()
        })
        .await
        .unwrap();
    app.reload().await.unwrap();
    app.selected = app
        .items
        .iter()
        .position(|i| matches!(i, Item::Host { host, .. } if host.id == h.id))
        .unwrap();
    h
}

/// Attend que l'écran de la session active contienne `needle`.
async fn screen_shows(app: &mut App, needle: &str) {
    for _ in 0..250 {
        app.pump_sessions();
        if app
            .active_term()
            .is_some_and(|t| t.parser.screen().contents().contains(needle))
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("« {needle} » absent de l'écran");
}

#[tokio::test]
async fn ssh_session_in_tab() {
    let Some(mut app) = app().await else { return };
    let srv = testing::ssh_server().await;
    ssh_host(&mut app, &srv).await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert_eq!(app.tabs.len(), 2);
    assert!(
        app.status.contains("empreinte enregistrée"),
        "{}",
        app.status
    );
    screen_shows(&mut app, "bienvenue").await;
    // Les touches partent vers le shell, y compris q et les flèches.
    press(
        &mut app,
        &[
            k(KeyCode::Char('q')),
            ctrl('c'),
            k(KeyCode::Up),
            KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT),
        ],
    )
    .await;
    assert!(!app.quit);
    screen_shows(&mut app, "q").await;
    let s = draw(&app);
    assert!(s.contains("srv-test — Alt+1 arbre"), "{s}");
    assert!(s.contains("bienvenue sur test"));
    app.resize_terms(100, 30);
    screen_shows(&mut app, "taille 100x30").await;
    // Retour à l'arbre puis à la session.
    press(
        &mut app,
        &[KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT)],
    )
    .await;
    assert_eq!(app.active_tab, 0);
    assert!(app.has_live_sessions());
    press(
        &mut app,
        &[KeyEvent::new(KeyCode::Char('2'), KeyModifiers::ALT)],
    )
    .await;
    // exit : la session se termine, w ferme l'onglet.
    // (le serveur de test attend « exit » d'un bloc)
    app.active_term().unwrap().send(b"exit\r");
    for _ in 0..250 {
        app.pump_sessions();
        if !app.has_live_sessions() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!app.has_live_sessions());
    assert!(
        app.status.contains("session terminée (code 0)"),
        "{}",
        app.status
    );
    assert!(draw(&app).contains("(w ferme)"));
    press(&mut app, &[k(KeyCode::Char('w'))]).await;
    assert_eq!(app.tabs.len(), 1);

    // Deuxième connexion : empreinte connue ; Alt+X ferme la session.
    press(&mut app, &[k(KeyCode::Char('t'))]).await;
    assert!(
        app.status.starts_with("Connecté à srv-test"),
        "{}",
        app.status
    );
    press(
        &mut app,
        &[KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT)],
    )
    .await;
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.status, "Session fermée.");
}

#[tokio::test]
async fn ssh_empreinte_changee() {
    let Some(mut app) = app().await else { return };
    let srv = testing::ssh_server().await;
    let h = ssh_host(&mut app, &srv).await;
    app.ws
        .db
        .trust_host_key(h.id, "ssh-ed25519", "SHA256:ancienne")
        .await
        .unwrap();
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert_eq!(app.tabs.len(), 1);
    assert!(
        app.status.contains("empreinte SSH changée"),
        "{}",
        app.status
    );
}

#[test]
fn touches_vers_le_shell() {
    let b = |code, m| term::key_bytes(KeyEvent::new(code, m)).unwrap();
    let none = KeyModifiers::NONE;
    assert_eq!(b(KeyCode::Char('a'), none), b"a");
    assert_eq!(b(KeyCode::Char('c'), KeyModifiers::CONTROL), [3]);
    assert_eq!(b(KeyCode::Char(' '), KeyModifiers::CONTROL), [0]);
    assert_eq!(b(KeyCode::Char('['), KeyModifiers::CONTROL), [0x1b]);
    assert_eq!(b(KeyCode::Char('\\'), KeyModifiers::CONTROL), [0x1c]);
    assert_eq!(b(KeyCode::Char(']'), KeyModifiers::CONTROL), [0x1d]);
    assert!(term::key_bytes(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::CONTROL)).is_none());
    assert_eq!(b(KeyCode::Char('f'), KeyModifiers::ALT), b"\x1bf");
    for (code, seq) in [
        (KeyCode::Enter, &b"\r"[..]),
        (KeyCode::Backspace, &[0x7f]),
        (KeyCode::Tab, b"\t"),
        (KeyCode::BackTab, b"\x1b[Z"),
        (KeyCode::Esc, &[0x1b]),
        (KeyCode::Down, b"\x1b[B"),
        (KeyCode::Right, b"\x1b[C"),
        (KeyCode::Left, b"\x1b[D"),
        (KeyCode::Home, b"\x1b[H"),
        (KeyCode::End, b"\x1b[F"),
        (KeyCode::PageUp, b"\x1b[5~"),
        (KeyCode::PageDown, b"\x1b[6~"),
        (KeyCode::Delete, b"\x1b[3~"),
        (KeyCode::Insert, b"\x1b[2~"),
        (KeyCode::F(1), b"\x1bOP"),
        (KeyCode::F(4), b"\x1bOS"),
        (KeyCode::F(5), b"\x1b[15~"),
        (KeyCode::F(12), b"\x1b[24~"),
    ] {
        assert_eq!(b(code, none), seq, "{code:?}");
    }
    assert!(term::key_bytes(KeyEvent::new(KeyCode::F(13), none)).is_none());
}

#[test]
fn rendu_vt100() {
    let mut p = vt100::Parser::new(3, 20, 0);
    p.process(
        "\x1b[1;31mrouge\x1b[0m \x1b[44;3;4mbleu\x1b[0m \x1b[7minv\x1b[0m \x1b[38;2;1;2;3mrgb 字"
            .as_bytes(),
    );
    let area = ratatui::layout::Rect::new(0, 0, 20, 3);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    term::render(p.screen(), area, &mut buf);
    assert_eq!(buf[(0, 0)].symbol(), "r");
    assert_eq!(buf[(0, 0)].fg, ratatui::style::Color::Indexed(1));
    assert!(
        buf[(0, 0)]
            .modifier
            .contains(ratatui::style::Modifier::BOLD)
    );
    assert_eq!(buf[(6, 0)].bg, ratatui::style::Color::Indexed(4));
    assert!(
        buf[(11, 0)]
            .modifier
            .contains(ratatui::style::Modifier::REVERSED)
    );
    assert_eq!(buf[(15, 0)].fg, ratatui::style::Color::Rgb(1, 2, 3));
    // Curseur visible : case inversée.
    let (r, c) = p.screen().cursor_position();
    assert!(
        buf[(c, r)]
            .modifier
            .contains(ratatui::style::Modifier::REVERSED)
    );
}

#[tokio::test]
async fn metriques_d_un_hote() {
    let Some(mut app) = app().await else { return };
    let srv = testing::ssh_server().await;
    let h = ssh_host(&mut app, &srv).await;
    assert!(draw(&app).contains("Relevé sans agent en cours"));
    app.request_metrics(false).await;
    assert!(matches!(app.metrics.get(&h.id), Some(HostMetrics::Loading)));
    // Déjà en cours : pas de second relevé.
    app.request_metrics(true).await;
    for _ in 0..250 {
        if app.pump_metrics() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let s = draw(&app);
    for txt in [
        "Proxmox VE 8.3.2",
        "Debian GNU/Linux 12",
        "12 j 4 h",
        "48 °C",
        "relevé il y a",
    ] {
        assert!(s.contains(txt), "{txt} absent :\n{s}");
    }
    // Récent : pas de nouveau relevé ; m force.
    app.request_metrics(false).await;
    assert!(matches!(
        app.metrics.get(&h.id),
        Some(HostMetrics::Ready(..))
    ));
    press(&mut app, &[k(KeyCode::Char('m'))]).await;
    assert!(matches!(app.metrics.get(&h.id), Some(HostMetrics::Loading)));

    // Hôte sans identifiant : échec immédiat, affiché en rouge.
    let bare = app
        .ws
        .db
        .create_host(&rackline_core::model::NewHost {
            name: "nu".into(),
            address: "127.0.0.1".into(),
            port: 22,
            ..Default::default()
        })
        .await
        .unwrap();
    app.reload().await.unwrap();
    app.selected = app
        .items
        .iter()
        .position(|i| matches!(i, Item::Host { host, .. } if host.id == bare.id))
        .unwrap();
    app.request_metrics(false).await;
    assert!(draw(&app).contains("Relevé impossible"));
}

#[tokio::test]
async fn tunnel_dans_la_barre() {
    let Some(path) = config().await else { return };
    let peer = testing::wg_peer().await;
    testing::route_db_through(&path, MASTER, &peer);
    let ws = Workspace::open(&path, MASTER).await.unwrap();
    let app = App::new(ws).await.unwrap();
    let screen = draw(&app);
    assert!(
        screen.contains("● wg 10.66.0.2/32 · poignée il y a"),
        "{screen}"
    );
    assert!(screen.contains("MariaDB"));
}

#[test]
fn age_de_la_poignee() {
    use std::time::Duration;
    assert_eq!(ui::handshake_text(None), "jamais");
    assert_eq!(
        ui::handshake_text(Some(Duration::from_secs(5))),
        "poignée il y a 5 s"
    );
    assert_eq!(
        ui::handshake_text(Some(Duration::from_secs(150))),
        "poignée il y a 2 min"
    );
}

fn alt(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT)
}

fn status_has(app: &App, needle: &str) {
    assert!(app.status.contains(needle), "{} ≠ {needle}", app.status);
}

#[tokio::test]
async fn sftp_dans_un_onglet() {
    if testing::sftp_server_bin().is_none() {
        return;
    }
    let Some(mut app) = app().await else { return };
    let srv = testing::ssh_server().await;
    std::fs::create_dir(srv.sftp_root.join("etc")).unwrap();
    std::fs::write(srv.sftp_root.join("etc/motd"), "salut").unwrap();
    std::fs::write(srv.sftp_root.join("notes.txt"), "bonjour").unwrap();
    let local = testing::temp_dir("tui-sftp");
    std::fs::create_dir_all(&local).unwrap();
    app.local_dir = local.clone();
    ssh_host(&mut app, &srv).await;

    press(&mut app, &[k(KeyCode::Char('f'))]).await;
    assert_eq!(app.tabs.len(), 2);
    status_has(&app, "empreinte enregistrée");
    let screen = draw(&app);
    assert!(
        screen.contains("⇅ srv-test") && screen.contains("etc/"),
        "{screen}"
    );
    assert!(
        screen.contains("notes.txt") && screen.contains("7 o"),
        "{screen}"
    );

    // Entrer dans etc/, récupérer motd, remonter.
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(app.active_files().unwrap().cwd.ends_with("/etc"));
    press(&mut app, &[k(KeyCode::Enter)]).await;
    status_has(&app, "récupéré");
    assert_eq!(
        std::fs::read_to_string(local.join("motd")).unwrap(),
        "salut"
    );
    press(&mut app, &[k(KeyCode::Backspace)]).await;
    assert_eq!(app.active_files().unwrap().current().unwrap().name, "etc");
    // d sur un dossier : refusé.
    press(&mut app, &[k(KeyCode::Char('d'))]).await;
    status_has(&app, "sélectionnez un fichier");
    press(&mut app, &[k(KeyCode::Down), k(KeyCode::Char('d'))]).await;
    assert!(local.join("notes.txt").exists());

    // Envoyer un fichier local.
    std::fs::write(local.join("envoi.txt"), "depuis rackline").unwrap();
    press(&mut app, &[k(KeyCode::Char('u'))]).await;
    typ(&mut app, "envoi.txt").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    status_has(&app, "envoyé");
    assert_eq!(
        std::fs::read_to_string(srv.sftp_root.join("envoi.txt")).unwrap(),
        "depuis rackline"
    );
    assert_eq!(
        app.active_files().unwrap().current().unwrap().name,
        "envoi.txt"
    );

    // Nouveau dossier, renommage, suppression avec confirmation.
    press(&mut app, &[k(KeyCode::Char('m'))]).await;
    typ(&mut app, "neuf").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(srv.sftp_root.join("neuf").is_dir());
    let b = app.active_files_mut().unwrap();
    b.selected = b
        .entries
        .iter()
        .position(|e| e.name == "envoi.txt")
        .unwrap();
    press(&mut app, &[k(KeyCode::Char('r')), ctrl('u')]).await;
    typ(&mut app, "renomme.txt").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(srv.sftp_root.join("renomme.txt").exists());
    press(&mut app, &[k(KeyCode::Char('x'))]).await;
    assert!(matches!(app.mode, Mode::Confirm { .. }));
    press(&mut app, &[k(KeyCode::Char('n'))]).await;
    assert!(srv.sftp_root.join("renomme.txt").exists());
    press(&mut app, &[k(KeyCode::Delete), k(KeyCode::Char('o'))]).await;
    status_has(&app, "supprimé");
    assert!(!srv.sftp_root.join("renomme.txt").exists());

    // Valeur vide refusée, fichier local absent signalé.
    press(&mut app, &[k(KeyCode::Char('m')), k(KeyCode::Enter)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.error.as_deref() == Some("valeur vide")));
    press(&mut app, &[k(KeyCode::Esc), k(KeyCode::Char('u'))]).await;
    typ(&mut app, "absent.bin").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.error.is_some()));
    press(&mut app, &[k(KeyCode::Esc)]).await;

    // Navigation, actualisation, Alt+1 puis retour, fermeture.
    press(
        &mut app,
        &[
            k(KeyCode::PageDown),
            k(KeyCode::PageUp),
            k(KeyCode::Char('j')),
            k(KeyCode::Char('k')),
            k(KeyCode::F(5)),
        ],
    )
    .await;
    status_has(&app, "Actualisé");
    press(&mut app, &[alt('1')]).await;
    assert_eq!(app.active_tab, 0);
    press(&mut app, &[alt('2'), alt('z')]).await;
    assert_eq!(app.tabs.len(), 2);
    press(&mut app, &[alt('x')]).await;
    assert_eq!(app.tabs.len(), 1);
    status_has(&app, "SFTP fermée");
    std::fs::remove_dir_all(local).unwrap();
}

#[tokio::test]
async fn sftp_hote_injoignable() {
    let Some(mut app) = app().await else { return };
    let srv = testing::ssh_server().await;
    let h = ssh_host(&mut app, &srv).await;
    app.ws
        .db
        .update_host(
            h.id,
            &rackline_core::model::NewHost {
                name: h.name.clone(),
                address: h.address.clone(),
                port: 1,
                credential_id: h.credential_id,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    app.reload().await.unwrap();
    press(&mut app, &[k(KeyCode::Char('f'))]).await;
    assert_eq!(app.tabs.len(), 1);
    assert!(app.status.starts_with("srv-test :"), "{}", app.status);
}

#[tokio::test]
async fn importer_des_hotes() {
    let Some(mut app) = app().await else { return };
    let dir = testing::temp_dir("tui-import");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config"),
        "Host pve9\n HostName 10.0.10.9\n User root\nHost rb9\n HostName 192.168.88.9\n",
    )
    .unwrap();
    std::fs::write(dir.join("vide"), "Host *\n User x\n").unwrap();
    std::fs::write(
        dir.join("cons.xml"),
        r#"<Connections><Node Name="Labo" Type="Container"><Node Name="sw9" Type="Connection" Hostname="10.1.1.9" Protocol="SSH2"/></Node></Connections>"#,
    )
    .unwrap();

    press(&mut app, &[k(KeyCode::Char('I'))]).await;
    let screen = draw(&app);
    assert!(
        screen.contains("Importer des hôtes") && screen.contains("~/.ssh/config"),
        "{screen}"
    );
    // Changer de source change le chemin proposé.
    press(&mut app, &[k(KeyCode::Right)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.fields[1].value == "~/confCons.xml"));
    press(&mut app, &[k(KeyCode::Left)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.fields[1].value == "~/.ssh/config"));

    // Fichier absent, puis fichier sans hôte.
    press(&mut app, &[k(KeyCode::Tab), ctrl('u')]).await;
    typ(&mut app, &dir.join("absent").display().to_string()).await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.error.as_deref().unwrap().contains("absent")));
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, &dir.join("vide").display().to_string()).await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(
        matches!(&app.mode, Mode::Form(f) if f.error.as_deref().unwrap().contains("aucun hôte"))
    );

    // Import réel.
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, &dir.join("config").display().to_string()).await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(app.mode, Mode::Normal), "{:?}", app.mode);
    status_has(&app, "2 hôte(s) importé(s)");
    status_has(&app, "identifiant à associer : pve9");
    assert!(draw(&app).contains("rb9"));

    // mRemoteNG, dans une catégorie choisie.
    app.ws.db.create_category(None, "Sites").await.unwrap();
    app.reload().await.unwrap();
    app.selected = 0;
    press(
        &mut app,
        &[
            k(KeyCode::Char('I')),
            k(KeyCode::Right),
            k(KeyCode::Tab),
            ctrl('u'),
        ],
    )
    .await;
    typ(&mut app, &dir.join("cons.xml").display().to_string()).await;
    press(
        &mut app,
        &[k(KeyCode::Tab), k(KeyCode::Right), k(KeyCode::Enter)],
    )
    .await;
    status_has(&app, "1 hôte(s) importé(s)");
    status_has(&app, "1 catégorie(s)");
    let sw = app.ws.db.host_by_name("sw9").await.unwrap();
    let cats = app.ws.db.categories().await.unwrap();
    let labo = cats.iter().find(|c| Some(c.id) == sw.category_id).unwrap();
    assert_eq!(labo.name, "Labo");
    let parent = cats.iter().find(|c| Some(c.id) == labo.parent_id).unwrap();
    assert_eq!(parent.name, "Sites");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn vue_divisee() {
    let Some(mut app) = app().await else { return };
    let srv = testing::ssh_server().await;
    ssh_host(&mut app, &srv).await;
    // Sans deux sessions, Alt+O ne fait rien.
    press(&mut app, &[alt('s'), alt('o')]).await;
    assert!(app.split && app.active_tab == 0);
    assert_eq!(app.partner_tab(), None);
    press(&mut app, &[alt('s')]).await;
    status_has(&app, "Vue simple");

    app.resize_terms(100, 30);
    assert_eq!(app.term_size, (100, 30));
    press(&mut app, &[k(KeyCode::Enter)]).await;
    screen_shows(&mut app, "bienvenue").await;
    press(&mut app, &[alt('1'), k(KeyCode::Char('t'))]).await;
    screen_shows(&mut app, "bienvenue").await;
    assert_eq!((app.tabs.len(), app.active_tab), (3, 2));

    // Alt+S depuis un shell : deux cadres, terminaux à mi-largeur.
    press(&mut app, &[alt('s')]).await;
    status_has(&app, "Vue divisée");
    app.resize_terms(100, 30);
    assert_eq!(app.term_size, (49, 30));
    assert_eq!(app.partner_tab(), Some(1));
    let screen = draw(&app);
    assert!(screen.contains("● srv-test"), "{screen}");
    assert!(screen.contains("Alt+O autre cadre"), "{screen}");
    assert_eq!(screen.matches("srv-test —").count(), 2, "{screen}");

    // Alt+O : le focus passe à l'autre cadre, et les touches y vont.
    press(&mut app, &[alt('o')]).await;
    assert_eq!(app.active_tab, 1);
    assert_eq!(app.partner_tab(), Some(2));
    typ(&mut app, "gauche").await;
    screen_shows(&mut app, "gauche").await;
    press(&mut app, &[alt('o')]).await;
    assert_eq!(app.active_tab, 2);

    // Un onglet SFTP peut aussi être en vis-à-vis.
    if testing::sftp_server_bin().is_some() {
        press(&mut app, &[alt('1'), k(KeyCode::Char('f'))]).await;
        assert_eq!(app.active_tab, 3);
        assert_eq!(app.partner_tab(), Some(1));
        assert!(draw(&app).contains("⇅ srv-test"));
    }
    press(&mut app, &[alt('s')]).await;
    app.resize_terms(100, 30);
    assert_eq!(app.term_size, (100, 30));
    assert_eq!(app.partner_tab(), None);
}

// --- rl status -----------------------------------------------------------------

/// Parc de démonstration pour `rl status` : un serveur SSH joignable (dans
/// une catégorie), un hôte fermé, un hôte sans identifiant et un switch IOS.
async fn parc_status(app: &mut App, srv: &testing::TestSsh) {
    use rackline_core::model::{HostKind, NewHost};
    let cat = app.ws.db.create_category(None, "Production").await.unwrap();
    let h = ssh_host(app, srv).await;
    app.ws
        .db
        .update_host(
            h.id,
            &NewHost {
                category_id: Some(cat.id),
                name: h.name.clone(),
                address: h.address.clone(),
                port: h.port,
                credential_id: h.credential_id,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    for (name, port, kind, cred) in [
        ("ferme", 1, HostKind::Linux, h.credential_id),
        ("nu", 22, HostKind::Linux, None),
        ("switch-ios", 22, HostKind::Ios, h.credential_id),
    ] {
        app.ws
            .db
            .create_host(&NewHost {
                name: name.into(),
                address: "127.0.0.1".into(),
                port,
                kind,
                credential_id: cred,
                ..Default::default()
            })
            .await
            .unwrap();
    }
}

fn draw_status(app: &status::StatusApp) -> String {
    let mut t = terminal();
    t.draw(|f| status::draw(f, app)).unwrap();
    screen(&t)
}

#[tokio::test]
async fn rl_status_vue_et_touches() {
    use status::{Sort, State};
    let Some(mut app) = app().await else { return };
    let srv = testing::ssh_server().await;
    parc_status(&mut app, &srv).await;
    let mut st = status::StatusApp::new(app.ws).await.unwrap();
    assert_eq!(st.entries.len(), 4);
    assert!(draw_status(&st).contains("relevé en cours"));

    // Relevés en parallèle jusqu'à ce que tout soit rangé.
    st.schedule().await;
    for _ in 0..250 {
        st.pump();
        if st.entries.iter().all(|e| !e.loading) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let states = status::by_name(&st);
    assert_eq!(states["srv-test"], State::Online);
    assert_eq!(states["ferme"], State::Unreachable);
    assert_eq!(states["nu"], State::NoCredential);
    assert_eq!(states["switch-ios"], State::Unsupported);
    // Rien n'est relancé avant l'intervalle.
    st.schedule().await;
    assert!(st.entries.iter().all(|e| !e.loading));

    let s = draw_status(&st);
    for txt in [
        "4 hôtes",
        "● 1 en ligne",
        "● 1 injoignable",
        "○ 1 sans identifiant",
        "○ 1 non pris en charge",
        "toutes les 5 s",
        "connexion directe",
        "▾ Production",
        "▾ Sans catégorie",
        "pve 8.3.2",
        "40 %",
        "50 %",
        "2.15",
        "12 j",
        "2,0 Mo / 512 Ko",
        "pas encore disponibles pour ios",
        "sans identifiant : associez-en",
    ] {
        assert!(s.contains(txt), "{txt} absent :\n{s}");
    }

    // Détail de la ligne choisie : srv-test est le premier (catégorie).
    assert_eq!(st.entries[st.visible()[0]].host.name, "srv-test");
    let s = draw_status(&st);
    for txt in [
        "Détail srv-test",
        "Proxmox VE 8.3.2",
        "CPU 16 cœurs",
        "swap 1,0 Go / 4,0 Go",
        "48 °C",
        "relevé il y a",
    ] {
        assert!(s.contains(txt), "{txt} absent :\n{s}");
    }
    st.key(k(KeyCode::Down));
    assert!(draw_status(&st).contains("injoignable : "));
    st.key(k(KeyCode::Down));
    st.key(k(KeyCode::Down));
    st.key(k(KeyCode::Down));
    assert_eq!(st.selected, 3);
    assert!(draw_status(&st).contains("Détail switch-ios : 127.0.0.1:22"));
    st.key(k(KeyCode::Up));
    assert_eq!(st.selected, 2);

    // Tris : CPU met la machine relevée en tête, nom trie alphabétiquement.
    for (key, sort, header) in [
        ('c', Sort::Cpu, "CPU ▼"),
        ('m', Sort::Ram, "RAM ▼"),
        ('d', Sort::Disk, "DISQUE ▼"),
    ] {
        st.key(k(KeyCode::Char(key)));
        assert_eq!(st.sort, sort);
        assert_eq!(st.entries[st.visible()[0]].host.name, "srv-test");
        let s = draw_status(&st);
        assert!(s.contains(header) && !s.contains("▾ Production"), "{s}");
    }
    st.key(k(KeyCode::Char('n')));
    let names: Vec<_> = st
        .visible()
        .iter()
        .map(|&i| st.entries[i].host.name.clone())
        .collect();
    assert_eq!(names, ["ferme", "nu", "srv-test", "switch-ios"]);
    st.key(k(KeyCode::Char('g')));
    assert_eq!(st.sort, Sort::Category);

    // Filtre : par nom, adresse ou catégorie.
    st.key(k(KeyCode::Char('/')));
    for c in "prodx".chars() {
        st.key(k(KeyCode::Char(c)));
    }
    assert!(draw_status(&st).contains("Filtre : prodx"));
    assert!(draw_status(&st).contains("Aucun hôte ne correspond"));
    st.key(k(KeyCode::Backspace));
    st.key(k(KeyCode::Tab));
    st.key(k(KeyCode::Enter));
    assert_eq!(st.visible().len(), 1);
    assert!(draw_status(&st).contains("filtre « prod »"));
    st.key(k(KeyCode::Char('/')));
    st.key(k(KeyCode::Esc));
    assert_eq!(st.visible().len(), 4);

    // Intervalle borné entre 2 et 60 s.
    for _ in 0..10 {
        st.key(k(KeyCode::Char('-')));
    }
    assert_eq!(st.interval, Duration::from_secs(2));
    for _ in 0..70 {
        st.key(k(KeyCode::Char('+')));
    }
    assert_eq!(st.interval, Duration::from_secs(60));
    st.key(k(KeyCode::Char('x')));

    // r : nouveau relevé tout de suite.
    st.key(k(KeyCode::Char('r')));
    st.schedule().await;
    assert!(st.entries.iter().any(|e| e.loading));

    // Entrée ouvre la machine choisie ; q et Ctrl+C quittent.
    st.key(k(KeyCode::Enter));
    assert!(st.open.is_some());
    st.key(k(KeyCode::Char('q')));
    assert!(st.quit);
    st.quit = false;
    st.key(ctrl('c'));
    assert!(st.quit);
}

#[tokio::test]
async fn rl_status_parc_vide_et_boucle() {
    let Some(path) = config().await else { return };
    let mut t = terminal();
    // Échap sur l'écran de verrouillage : rien n'est lancé.
    let mut events = script(vec![vec![ev(KeyCode::Esc)]]);
    status_then_tui(&mut t, &path, &mut events).await.unwrap();

    // Déverrouille, parc vide, quitte.
    let mut events = script(vec![
        text(MASTER),
        vec![ev(KeyCode::Enter), ev(KeyCode::Char('q'))],
    ]);
    status_then_tui(&mut t, &path, &mut events).await.unwrap();
    assert!(screen(&t).contains("Aucun hôte enregistré"));

    // Avec un hôte : Entrée l'ouvre dans la TUI, sélectionné, puis q.
    let ws = Workspace::open(&path, MASTER).await.unwrap();
    let h = ws
        .db
        .create_host(&rackline_core::model::NewHost {
            name: "web-01".into(),
            address: "127.0.0.1".into(),
            port: 22,
            ..Default::default()
        })
        .await
        .unwrap();
    drop(ws);
    let mut events = script(vec![
        text(MASTER),
        vec![
            ev(KeyCode::Enter),
            ev(KeyCode::Enter),
            ev(KeyCode::Char('q')),
        ],
    ]);
    status_then_tui(&mut t, &path, &mut events).await.unwrap();
    assert!(events.0.is_empty());
    let s = screen(&t);
    assert!(s.contains("web-01") && s.contains("RACKLINE"), "{s}");
    let _ = h;

    // Premier lancement sans configuration : l'assistant s'ouvre.
    let neuf = testing::temp_dir("status").join("absent.toml");
    let mut events = script(vec![vec![ev(KeyCode::Esc)]]);
    status_then_tui(&mut t, &neuf, &mut events).await.unwrap();
}

#[test]
fn rl_status_formats() {
    use rackline_core::metrics::RemoteMetrics;
    let m = |model: Option<&str>, version: Option<&str>| RemoteMetrics {
        model: model.map(Into::into),
        version: version.map(Into::into),
        ..Default::default()
    };
    assert_eq!(
        status::short_os(&m(Some("Proxmox VE 8.3.2"), None)),
        "pve 8.3.2"
    );
    assert_eq!(
        status::short_os(&m(
            Some("KVM"),
            Some("Debian GNU/Linux 12 (bookworm) · noyau 6.1")
        )),
        "debian 12"
    );
    assert_eq!(
        status::short_os(&m(None, Some("RouterOS 7.16.1 (stable)"))),
        "routeros 7.16.1"
    );
    assert_eq!(status::short_os(&m(None, Some("Arch Linux"))), "arch");
    assert_eq!(status::short_os(&m(None, None)), "—");
    assert_eq!(status::short_uptime(42 * 86_400 + 5), "42 j");
    assert_eq!(status::short_uptime(5 * 3600), "5 h");
    assert_eq!(status::short_uptime(720), "12 min");
}

// --- Commandes groupées ----------------------------------------------------------

async fn batch_done(app: &mut App) {
    for _ in 0..250 {
        app.pump_batches();
        if app.active_batch_mut().is_some_and(|v| v.batch.finished()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("commande groupée pas finie");
}

#[tokio::test]
async fn commande_groupee() {
    let Some(mut app) = app().await else { return };
    let srv = testing::ssh_server().await;
    let h = ssh_host(&mut app, &srv).await;
    let ferme = app
        .ws
        .db
        .create_host(&rackline_core::model::NewHost {
            name: "ferme".into(),
            address: "127.0.0.1".into(),
            port: 1,
            credential_id: h.credential_id,
            ..Default::default()
        })
        .await
        .unwrap();
    app.reload().await.unwrap();
    let select = |app: &mut App, id| {
        app.selected = app
            .items
            .iter()
            .position(|i| matches!(i, Item::Host { host, .. } if host.id == id))
            .unwrap();
    };

    // Rien de coché : la cible est l'hôte sélectionné.
    select(&mut app, h.id);
    press(&mut app, &[k(KeyCode::Char('x'))]).await;
    let Mode::Form(f) = &app.mode else {
        panic!("pas de formulaire")
    };
    assert!(f.title.contains("1 machine"), "{}", f.title);
    assert!(draw(&app).contains("Cibles : srv-test"));
    // Commande vide refusée.
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(draw(&app).contains("commande vide"));
    press(&mut app, &[k(KeyCode::Esc)]).await;

    // Espace coche les hôtes ; deux machines.
    press(&mut app, &[k(KeyCode::Char(' '))]).await;
    select(&mut app, ferme.id);
    press(&mut app, &[k(KeyCode::Char(' '))]).await;
    assert_eq!(app.marked.len(), 2);
    assert!(draw(&app).contains("☑ "));
    press(&mut app, &[k(KeyCode::Char('x'))]).await;
    typ(&mut app, "echo bonjour").await;
    // Lecture seule : pas de confirmation.
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.tabs.len(), 2);
    assert!(app.tabs[1].title.contains("echo bonjour — 2 machines"));
    batch_done(&mut app).await;
    let s = draw(&app);
    for txt in [
        "Commande : echo bonjour",
        "4 en parallèle",
        "✓ 1 réussie(s)",
        "⊘ 1 injoignable(s)",
        "terminée",
        "✓ terminé",
        "⊘ injoignable",
        "Sortie de ferme",
        "bonjour",
    ] {
        assert!(s.contains(txt), "{txt} absent :\n{s}");
    }
    // Machine suivante, sortie complète, retour.
    press(&mut app, &[k(KeyCode::Down)]).await;
    let s = draw(&app);
    assert!(
        s.contains("Sortie de srv-test") && s.contains("✓ code de sortie 0"),
        "{s}"
    );
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(draw(&app).contains("↵ ou Échap revenir"));
    press(&mut app, &[k(KeyCode::Esc)]).await;
    press(&mut app, &[k(KeyCode::Up)]).await;
    assert!(draw(&app).contains("Sortie de ferme"));

    // Enregistrer les sorties.
    let dir = testing::temp_dir("tui-batch");
    std::fs::create_dir_all(&dir).unwrap();
    app.local_dir = dir.clone();
    press(&mut app, &[k(KeyCode::Char('s'))]).await;
    assert!(
        app.status.contains("Sorties enregistrées"),
        "{}",
        app.status
    );
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(
        std::fs::read_to_string(file)
            .unwrap()
            .contains("===== srv-test (code 0)")
    );
    app.local_dir = dir.join("absent");
    press(&mut app, &[k(KeyCode::Char('s'))]).await;
    assert!(app.status.contains("Enregistrement impossible"));

    // Relancer les échecs : un nouvel onglet avec la seule machine fermée.
    press(&mut app, &[k(KeyCode::Char('r'))]).await;
    assert_eq!(app.tabs.len(), 3);
    assert!(app.tabs[2].title.contains("1 machine"));
    batch_done(&mut app).await;
    // Une touche inconnue de l'onglet va à l'arbre ; w ferme l'onglet.
    press(&mut app, &[k(KeyCode::Char('?'))]).await;
    assert!(matches!(app.mode, Mode::Help));
    press(&mut app, &[k(KeyCode::Esc)]).await;
    press(&mut app, &[k(KeyCode::Char('w'))]).await;
    assert_eq!(app.tabs.len(), 2);

    // Commande qui modifie : confirmation ; n annule, o lance.
    app.active_tab = 0;
    press(&mut app, &[k(KeyCode::Char('x'))]).await;
    let Mode::Form(f) = &app.mode else {
        panic!("pas de formulaire")
    };
    assert_eq!(f.fields[0].value, "echo bonjour");
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, "fail now").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(
        matches!(&app.mode, Mode::Confirm { question, .. } if question.contains("peut les modifier"))
    );
    assert!(draw(&app).contains("fail now"));
    press(&mut app, &[k(KeyCode::Char('n'))]).await;
    assert_eq!(app.tabs.len(), 2);
    app.marked.remove(&ferme.id);
    press(&mut app, &[k(KeyCode::Char('x'))]).await;
    press(&mut app, &[k(KeyCode::Enter), k(KeyCode::Char('o'))]).await;
    assert_eq!(app.tabs.len(), 3);
    batch_done(&mut app).await;
    let s = draw(&app);
    assert!(
        s.contains("✗ échec") && s.contains("✗ code de sortie 3"),
        "{s}"
    );
    // Relancer : l'échec (code 3) repart.
    press(&mut app, &[k(KeyCode::Char('r'))]).await;
    assert_eq!(app.tabs.len(), 4);
    batch_done(&mut app).await;
    app.active_tab = 1;
    press(&mut app, &[k(KeyCode::Char('r'))]).await;
    assert_eq!(app.tabs.len(), 5);
    press(&mut app, &[k(KeyCode::Esc)]).await;
    assert_eq!(app.tabs.len(), 4);

    // * coche puis décoche toute la catégorie (ici : sans catégorie, rien).
    app.marked.clear();
    app.active_tab = 0;
    press(&mut app, &[k(KeyCode::Char('*'))]).await;
    assert!(app.marked.is_empty());
    // Sur « Ce poste » : aucune machine.
    app.selected = 0;
    press(&mut app, &[k(KeyCode::Char('x'))]).await;
    assert!(app.status.contains("Aucune machine"));
}

#[tokio::test]
async fn commande_groupee_categorie() {
    let Some(mut app) = app().await else { return };
    seed(&mut app).await;
    // Catégorie Homelab : tous ses hôtes, sous-catégories comprises.
    let homelab = app.tree.find_path("Homelab").unwrap().category.id;
    app.selected = app
        .items
        .iter()
        .position(|i| matches!(i, Item::Category { id, .. } if *id == homelab))
        .unwrap();
    let n = app.batch_targets().len();
    assert!(n >= 1);
    press(&mut app, &[k(KeyCode::Char('*'))]).await;
    assert_eq!(app.marked.len(), n);
    assert!(app.status.contains("cochée"));
    press(&mut app, &[k(KeyCode::Char('*'))]).await;
    assert!(app.marked.is_empty());
    // Espace sur une catégorie replie toujours.
    press(&mut app, &[k(KeyCode::Char(' '))]).await;
    assert!(app.collapsed.contains(&homelab));
    // Plus de 4 cibles : liste coupée.
    for i in 0..5 {
        app.ws
            .db
            .create_host(&rackline_core::model::NewHost {
                name: format!("srv-{i}"),
                address: "10.0.0.1".into(),
                port: 22,
                category_id: Some(homelab),
                ..Default::default()
            })
            .await
            .unwrap();
    }
    app.reload().await.unwrap();
    press(&mut app, &[k(KeyCode::Char('x'))]).await;
    assert!(draw(&app).contains("…"));
}

fn form_note(app: &App) -> String {
    match &app.mode {
        Mode::Form(f) => f.note.clone().unwrap_or_default(),
        _ => String::new(),
    }
}

fn form_error(app: &App) -> String {
    match &app.mode {
        Mode::Form(f) => f.error.clone().unwrap_or_default(),
        other => panic!("pas de formulaire : {other:?}"),
    }
}

/// Remplace le champ `idx` par `value` (texte ou secret).
async fn fill(app: &mut App, idx: usize, value: &str) {
    if let Mode::Form(f) = &mut app.mode {
        f.focus = idx;
    }
    press(app, &[ctrl('u')]).await;
    typ(app, value).await;
}

#[tokio::test]
async fn sauvegarde_export_et_restauration() {
    let Some(mut app) = app().await else { return };
    app.ws
        .db
        .create_host(&rackline_core::model::NewHost {
            name: "sauve1".into(),
            address: "10.9.9.9".into(),
            port: 22,
            ..Default::default()
        })
        .await
        .unwrap();
    app.reload().await.unwrap();
    let dir = testing::temp_dir("tui-rlbak");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("s.rlbak").display().to_string();

    // Export : formulaire, erreurs, puis fichier écrit.
    press(&mut app, &[k(KeyCode::Char('B'))]).await;
    let screen = draw(&app);
    assert!(
        screen.contains("Exporter une sauvegarde") && screen.contains("hôtes et catégories"),
        "{screen}"
    );
    fill(&mut app, 1, "").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(form_error(&app).contains("à choisir"));
    fill(&mut app, 1, &file).await;
    fill(&mut app, 7, "sauvegarde-ok").await;
    fill(&mut app, 8, "autre").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(form_error(&app).contains("diffèrent"));
    fill(&mut app, 7, "court").await;
    fill(&mut app, 8, "court").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(form_error(&app).contains("trop court"));
    // Tout décoché : rien à sauvegarder.
    for i in 2..=6 {
        if let Mode::Form(f) = &mut app.mode {
            f.focus = i;
        }
        press(&mut app, &[k(KeyCode::Char(' '))]).await;
    }
    assert!(matches!(&app.mode, Mode::Form(f) if f.fields[2].value == "☐ non"));
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(form_error(&app).contains("rien à sauvegarder"));
    // Hôtes seulement.
    if let Mode::Form(f) = &mut app.mode {
        f.focus = 2;
    }
    press(&mut app, &[k(KeyCode::Left)]).await;
    fill(&mut app, 7, "sauvegarde-ok").await;
    fill(&mut app, 8, "sauvegarde-ok").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(app.mode, Mode::Normal), "{:?}", app.mode);
    status_has(&app, "Sauvegarde enregistrée");
    assert!(std::path::Path::new(&file).exists());

    // Restauration : la bascule Action change de formulaire.
    press(
        &mut app,
        &[
            k(KeyCode::Char('B')),
            k(KeyCode::BackTab),
            k(KeyCode::Right),
        ],
    )
    .await;
    assert!(draw(&app).contains("Restaurer une sauvegarde"));
    fill(&mut app, 1, "").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(form_error(&app).contains("à choisir"));
    fill(&mut app, 1, &file).await;
    fill(&mut app, 2, "mauvais-mdp").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(
        form_error(&app).contains("incorrect"),
        "{}",
        form_error(&app)
    );
    fill(&mut app, 2, "sauvegarde-ok").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    let note = form_note(&app);
    assert!(
        note.contains("✓ sauvegarde du") && note.contains("déjà présent"),
        "{note}"
    );
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(app.mode, Mode::Normal));
    status_has(&app, "Restauration terminée");

    // Remplacer tout : l'hôte supprimé entre-temps revient.
    let h = app.ws.db.host_by_name("sauve1").await.unwrap();
    app.ws.db.delete_host(h.id).await.unwrap();
    press(
        &mut app,
        &[
            k(KeyCode::Char('B')),
            k(KeyCode::BackTab),
            k(KeyCode::Right),
        ],
    )
    .await;
    fill(&mut app, 1, &file).await;
    fill(&mut app, 2, "sauvegarde-ok").await;
    if let Mode::Form(f) = &mut app.mode {
        f.focus = 3;
    }
    press(&mut app, &[k(KeyCode::Right), k(KeyCode::Enter)]).await;
    assert!(form_note(&app).contains("+ "), "{}", form_note(&app));
    // Échap abandonne l'aperçu.
    press(&mut app, &[k(KeyCode::Esc)]).await;
    assert!(app.pending_restore.is_none());
    press(
        &mut app,
        &[
            k(KeyCode::Char('B')),
            k(KeyCode::BackTab),
            k(KeyCode::Right),
        ],
    )
    .await;
    fill(&mut app, 1, &file).await;
    fill(&mut app, 2, "sauvegarde-ok").await;
    if let Mode::Form(f) = &mut app.mode {
        f.focus = 3;
    }
    press(
        &mut app,
        &[k(KeyCode::Right), k(KeyCode::Enter), k(KeyCode::Enter)],
    )
    .await;
    status_has(&app, "Restauration terminée");
    assert!(app.ws.db.host_by_name("sauve1").await.is_ok());

    // Retour à l'export depuis la restauration.
    press(
        &mut app,
        &[
            k(KeyCode::Char('B')),
            k(KeyCode::BackTab),
            k(KeyCode::Right),
        ],
    )
    .await;
    press(&mut app, &[k(KeyCode::BackTab), k(KeyCode::Right)]).await;
    assert!(draw(&app).contains("Exporter une sauvegarde"));
    let _ = std::fs::remove_dir_all(dir);
}

/// RouterOS interroge le terminal à la connexion : sans réponse, il coupe
/// les couleurs. Les réponses tiennent compte de ce qui précède la requête.
#[test]
fn reponses_aux_requetes_du_terminal() {
    let mut p = vt100::Parser::new(24, 80, 0);
    let r = term::process(
        &mut p,
        b"abc\x1b[6n\x1b[5n\x1b[c\x1b[0c\x1b[>c\x1bZ\x1b[31mrouge",
    );
    assert_eq!(
        r,
        b"\x1b[1;4R\x1b[0n\x1b[?62;22c\x1b[?62;22c\x1b[>0;10;1c\x1b[?62;22c".to_vec()
    );
    // Le texte et les couleurs sont bien passés à l'émulateur.
    assert!(p.screen().contents().starts_with("abcrouge"));
    assert_eq!(
        p.screen().cell(0, 3).unwrap().fgcolor(),
        vt100::Color::Idx(1)
    );
    // Rien à répondre.
    assert!(term::process(&mut p, b"\r\nligne\x1b[0m").is_empty());
    // Position après un saut de ligne et une sonde de taille (RouterOS).
    let r = term::process(&mut p, b"\x1b[9999B\x1b[9999C\x1b[6n");
    assert_eq!(r, b"\x1b[24;80R".to_vec());
}

/// Mode hors ligne : bandeau, alerte, modifications bloquées, journal,
/// cache expiré, retour de la base.
#[tokio::test]
async fn mode_hors_ligne() {
    use rackline_core::cache::{CACHE_TTL, Link, now};
    let Some(mut app) = app().await else { return };
    let mut t = terminal();
    // Base en ligne : pas de bandeau, journal vide.
    app.link_tick().await;
    t.draw(|f| ui::draw(f, &app)).unwrap();
    assert!(screen(&t).contains("● MariaDB"));
    press(&mut app, &[k(KeyCode::Char('J'))]).await;
    t.draw(|f| ui::draw(f, &app)).unwrap();
    assert!(screen(&t).contains("Aucune panne"));
    press(&mut app, &[k(KeyCode::Esc)]).await;

    // La base tombe.
    app.ws.db.close().await;
    app.reload().await.unwrap();
    app.link_tick().await;
    assert!(app.toast.is_some());
    t.draw(|f| ui::draw(f, &app)).unwrap();
    let s = screen(&t);
    assert!(s.contains("MariaDB injoignable · cache encore"), "{s}");
    assert!(s.contains("travail sur le cache"));
    assert!(s.contains("Base MariaDB injoignable"));
    for key in ['a', 'e', 'c', 'r', 'd', '[', 'I'] {
        app.status.clear();
        press(&mut app, &[k(KeyCode::Char(key))]).await;
        assert!(app.status.contains("hors ligne"), "{key}");
        assert!(matches!(app.mode, Mode::Normal));
    }
    press(&mut app, &[k(KeyCode::Char('v')), k(KeyCode::Char('n'))]).await;
    assert!(matches!(app.mode, Mode::Vault { .. }));
    press(&mut app, &[k(KeyCode::Esc), k(KeyCode::Char('J'))]).await;
    t.draw(|f| ui::draw(f, &app)).unwrap();
    assert!(screen(&t).contains("Journal de la base"));
    press(&mut app, &[k(KeyCode::Esc)]).await;
    // Nouvel essai : toujours en panne, sans nouvelle alerte.
    app.toast = None;
    press(&mut app, &[k(KeyCode::Char('R'))]).await;
    assert!(app.status.contains("essai"));
    for _ in 0..100 {
        app.link_tick().await;
        if app.toast.is_none() && !app.ws.link_state().is_online() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    assert!(app.toast.is_none());

    // Cache expiré : liste vidée, bandeau rouge.
    let n = now();
    app.ws.set_link(Link::offline(n, n - CACHE_TTL + 1, "x"));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    app.ws.take_alerts();
    app.link_tick().await;
    t.draw(|f| ui::draw(f, &app)).unwrap();
    let s = screen(&t);
    assert!(s.contains("cache expiré"), "{s}");
    assert!(s.contains("indisponibles"));
    assert!(s.contains("Cache expiré"));
}

/// Retour de la base : alerte verte et liste rechargée.
#[tokio::test]
async fn retour_de_la_base() {
    use rackline_core::cache::{Link, now};
    let Some(mut app) = app().await else { return };
    app.ws.set_link(Link::offline(now(), now(), "x"));
    app.ws.take_alerts();
    app.retry_link();
    for _ in 0..200 {
        app.link_tick().await;
        if app.ws.link_state().is_online() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(app.ws.link_state().is_online());
    let mut t = terminal();
    t.draw(|f| ui::draw(f, &app)).unwrap();
    assert!(screen(&t).contains("Base MariaDB de retour"));
}

/// Premier lancement avec un tunnel : clé générée, essai (F2) puis
/// création ; la base reste en direct (hors AllowedIPs).
#[tokio::test]
async fn premier_lancement_avec_tunnel() {
    let Some(base) = testing::server_url() else {
        return;
    };
    let parts = testing::parse_server_url(&base).unwrap();
    let name = testing::create_database().await.unwrap();
    let path = testing::temp_dir("tui-setup-wg").join("config.toml");
    let (_, peer) = rackline_core::tunnel::generate_keypair().unwrap();
    let (psk, _) = rackline_core::tunnel::generate_keypair().unwrap();
    let mut t = terminal();
    let field = |v: &str| {
        let mut e = vec![Event::Key(ctrl('u'))];
        e.extend(text(v));
        e.push(ev(KeyCode::Tab));
        e
    };
    let mut events = script(vec![
        field(&parts.host),
        field(&parts.port.to_string()),
        field(&parts.user),
        field(&name),
        field(&parts.password),
        vec![ev(KeyCode::Right), ev(KeyCode::Tab)], // tunnel activé
        field("10.66.0.3"),
        field("127.0.0.1:9"),
        field("pas-une-cle"),
        field("10.66.0.9/32"),
        field("x"),
        field("générer"),
        field(&psk),
        field(""),
        field("m1"),
        field("m1"),
        vec![ev(KeyCode::F(2))], // keepalive invalide
        vec![ev(KeyCode::Up); 6],
        vec![Event::Key(ctrl('u'))],
        text("25"),
        vec![ev(KeyCode::F(2))], // clé du pair invalide
        vec![ev(KeyCode::Up), ev(KeyCode::Up), Event::Key(ctrl('u'))],
        text(&peer),
        vec![ev(KeyCode::F(2))], // essai réussi
        vec![ev(KeyCode::Enter), ev(KeyCode::Char('q'))],
    ]);
    let r = main_loop(&mut t, &path, &mut events).await;
    assert!(r.is_ok(), "{}", screen(&t));
    let c = Config::load(&path).unwrap();
    assert!(c.tunnel.enabled && c.tunnel.private_key.is_some());
    assert_eq!(c.tunnel.peer_public_key, peer);
    assert_eq!(c.tunnel.keepalive, 25);
    let key = c.vault.local.as_ref().unwrap().unlock(b"m1").unwrap();
    assert_eq!(
        c.wg_preshared_key(&key).unwrap().unwrap().as_str(),
        psk.as_str()
    );
}

/// Écran de verrouillage : F2 ouvre les réglages du tunnel avec le seul
/// coffre local, ↵ enregistre puis déverrouille.
#[tokio::test]
async fn reglages_du_tunnel_au_verrouillage() {
    let Some(path) = config().await else { return };
    let mut t = terminal();
    let mut events = script(vec![
        vec![ev(KeyCode::F(2))], // mot de passe vide
        text("faux"),
        vec![ev(KeyCode::F(2))], // mot de passe incorrect
        vec![ev(KeyCode::Backspace); 4],
        text(MASTER),
        vec![ev(KeyCode::F(2)), ev(KeyCode::Esc)], // retour à l'écran
        vec![ev(KeyCode::F(2)), ev(KeyCode::Right), ev(KeyCode::Enter)], // activé sans clé
        vec![
            ev(KeyCode::Left),
            ev(KeyCode::Enter),
            ev(KeyCode::Char('q')),
        ],
    ]);
    tui_loop(&mut t, &path, &mut events, None, None)
        .await
        .unwrap();
    assert!(!Config::load(&path).unwrap().tunnel.enabled);
}

/// Écran « Page de statut » (P) : réglages, publication, sondes.
#[tokio::test]
async fn status_page_settings_hosts_probes() {
    let Some(mut app) = app().await else { return };
    seed(&mut app).await;
    press(&mut app, &[k(KeyCode::Char('P'))]).await;
    assert!(matches!(app.mode, Mode::StatusPage { selected: 0 }));
    let s = draw(&app);
    assert!(s.contains("Page de statut"), "{s}");
    assert!(s.contains("relevé 60 s"));
    assert!(s.contains("(privé)"));

    // Réglages : valeur invalide puis correcte.
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.title.contains("Page de statut")));
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, "Statut zerbaib.fr").await;
    press(&mut app, &[k(KeyCode::Tab), k(KeyCode::Tab), ctrl('u')]).await;
    typ(&mut app, "abc").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(
        matches!(&app.mode, Mode::Form(f) if f.error.as_deref() == Some("intervalle invalide"))
    );
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, "30").await;
    choose(&mut app, 5, "masquée").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(app.mode, Mode::StatusPage { .. }));
    let st = app.ws.db.status_settings().await.unwrap();
    assert_eq!(st.title, "Statut zerbaib.fr");
    assert_eq!(st.interval_s, 30);
    assert!(!st.show_latency);

    // p : publie le premier hôte sous son nom, puis le retire.
    press(&mut app, &[k(KeyCode::Down), k(KeyCode::Char('p'))]).await;
    assert!(app.status.contains("publié"), "{}", app.status);
    assert_eq!(app.public_count, 1);
    assert!(draw(&app).contains("1 public(s)"));
    press(&mut app, &[k(KeyCode::Char(' '))]).await;
    assert!(app.status.contains("retiré"));
    assert_eq!(app.public_count, 0);
    // p sur la ligne des réglages : rien.
    press(&mut app, &[k(KeyCode::Up), k(KeyCode::Char('p'))]).await;
    assert_eq!(app.status, "Choisissez un hôte.");

    // ↵ sur un hôte : nom et groupe publics.
    press(&mut app, &[k(KeyCode::Down), k(KeyCode::Enter)]).await;
    choose(&mut app, 0, "oui").await;
    press(&mut app, &[k(KeyCode::Tab), ctrl('u')]).await;
    typ(&mut app, "Routeur principal").await;
    press(&mut app, &[k(KeyCode::Tab)]).await;
    typ(&mut app, "Réseau").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    let p = app.ws.db.public_hosts().await.unwrap();
    assert_eq!(p[0].public_name, "Routeur principal");
    assert_eq!(p[0].public_group, "Réseau");
    assert!(draw(&app).contains("→ Routeur principal"));
    // Nom public vide : refusé.
    press(
        &mut app,
        &[
            k(KeyCode::Char('e')),
            k(KeyCode::Tab),
            ctrl('u'),
            k(KeyCode::Enter),
        ],
    )
    .await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.error.is_some()));
    press(&mut app, &[k(KeyCode::Esc)]).await;
    assert!(matches!(app.mode, Mode::StatusPage { .. }));

    // a : sonde invalide puis valide.
    press(&mut app, &[k(KeyCode::Char('a'))]).await;
    typ(&mut app, "zerbaib.fr").await;
    press(
        &mut app,
        &[k(KeyCode::Tab), k(KeyCode::Tab), k(KeyCode::Tab)],
    )
    .await;
    typ(&mut app, "ftp://x").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.error.is_some()));
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, "https://zerbaib.fr").await;
    press(&mut app, &[k(KeyCode::Tab)]).await;
    typ(&mut app, "abc").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.error.as_deref() == Some("code HTTP invalide")));
    press(&mut app, &[ctrl('u')]).await;
    typ(&mut app, "200").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(
        app.status.contains("Sonde zerbaib.fr enregistrée"),
        "{}",
        app.status
    );
    let probes = app.ws.db.probes().await.unwrap();
    assert_eq!(probes[0].expect_code, Some(200));
    assert_eq!(probes[0].public_group, "Sites web");
    assert!(draw(&app).contains("https://zerbaib.fr"));

    // ↵ sur la sonde (dernière ligne) : modification.
    let last = app.status_entries.len() - 1;
    app.mode = Mode::StatusPage { selected: last };
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(&app.mode, Mode::Form(f) if f.title.contains("Sonde zerbaib.fr")));
    choose(&mut app, 2, "tcp").await;
    press(&mut app, &[k(KeyCode::Tab), ctrl('u')]).await;
    typ(&mut app, "zerbaib.fr:443").await;
    press(&mut app, &[k(KeyCode::Tab), ctrl('u'), k(KeyCode::Enter)]).await;
    assert_eq!(app.ws.db.probes().await.unwrap()[0].label(), "tcp 443");

    // d : confirmation refusée puis acceptée.
    app.mode = Mode::StatusPage { selected: last };
    press(&mut app, &[k(KeyCode::Char('d')), k(KeyCode::Char('n'))]).await;
    assert!(matches!(app.mode, Mode::StatusPage { .. }));
    app.mode = Mode::StatusPage { selected: last };
    press(&mut app, &[k(KeyCode::Char('d')), k(KeyCode::Char('o'))]).await;
    assert!(matches!(app.mode, Mode::StatusPage { .. }));
    assert!(app.ws.db.probes().await.unwrap().is_empty());
    // d sur un hôte : rien.
    press(&mut app, &[k(KeyCode::Down), k(KeyCode::Char('d'))]).await;
    assert!(matches!(app.mode, Mode::StatusPage { .. }));
    press(&mut app, &[k(KeyCode::Char('x')), k(KeyCode::Esc)]).await;
    assert!(matches!(app.mode, Mode::Normal));
    // Terminal large : la barre du haut dépend du nom de la machine.
    let mut t = Terminal::new(TestBackend::new(400, 40)).unwrap();
    t.draw(|f| ui::draw(f, &app)).unwrap();
    let top = screen(&t);
    assert!(
        top.contains("◉ statut : 1 public"),
        "{}",
        top.lines().next().unwrap()
    );

    // Ligne absente.
    app.mode = Mode::StatusPage { selected: 99 };
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(app.mode, Mode::StatusPage { selected: 99 }));
}

/// Formulaire d'hôte : champs publics.
#[tokio::test]
async fn host_form_public_fields() {
    let Some(mut app) = app().await else { return };
    seed(&mut app).await;
    let host = app.ws.hosts().await.unwrap().remove(0);
    let form = app.host_form(Some(&host)).await;
    assert_eq!(form.fields.len(), 12);
    assert_eq!(form.fields[8].value, "non");
    app.mode = Mode::Form(form);
    choose(&mut app, 8, "oui").await;
    if let Mode::Form(f) = &mut app.mode {
        f.fields[9].value.clear();
        f.fields[10].value = "Infra".into();
    }
    press(&mut app, &[k(KeyCode::Enter)]).await;
    let p = app.ws.db.public_hosts().await.unwrap();
    assert_eq!(p[0].public_name, host.name, "nom vide : nom de l'hôte");
    let form = app.host_form(Some(&host)).await;
    assert_eq!(form.fields[8].value, "oui");
    assert_eq!(form.fields[10].value, "Infra");
}

/// Page de statut hors ligne : ouverture impossible, modifications
/// bloquées.
#[tokio::test]
async fn status_page_offline() {
    let Some(mut app) = app().await else { return };
    press(&mut app, &[k(KeyCode::Char('P'))]).await;
    app.ws.set_link(rackline_core::cache::Link::offline(
        rackline_core::cache::now(),
        rackline_core::cache::now(),
        "test",
    ));
    press(&mut app, &[k(KeyCode::Char('a'))]).await;
    assert!(matches!(app.mode, Mode::StatusPage { .. }));
    assert!(app.status.contains("hors ligne"));
    press(&mut app, &[k(KeyCode::Esc)]).await;
    app.ws.db.close().await;
    press(&mut app, &[k(KeyCode::Char('P'))]).await;
    assert!(matches!(app.mode, Mode::Normal));
    assert!(app.status.starts_with("Page de statut :"), "{}", app.status);
}

#[tokio::test]
async fn site_du_poste_et_des_hotes() {
    let Some(mut app) = app().await else { return };
    // Sans site : rien dans la barre, écran vide qui explique quoi faire.
    assert!(!draw(&app).contains('⇄'));
    press(&mut app, &[k(KeyCode::Char('N'))]).await;
    assert!(draw(&app).contains("Aucun site relié"));
    press(&mut app, &[k(KeyCode::Enter), k(KeyCode::Esc)]).await;

    // Réglages : port invalide, puis un site.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    press(&mut app, &[k(KeyCode::Char('S'))]).await;
    let Mode::Form(f) = &mut app.mode else {
        panic!()
    };
    f.fields[TUNNEL_FIELDS + 1].value = "Maison".into();
    f.fields[TUNNEL_FIELDS + 2].value = "abc".into();
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(draw(&app).contains("port du lien invalide"));
    let Mode::Form(f) = &mut app.mode else {
        panic!()
    };
    f.fields[TUNNEL_FIELDS + 2].value = port.to_string();
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(matches!(app.mode, Mode::Normal), "{}", app.status);
    for _ in 0..100 {
        if app.passerelle.as_ref().unwrap().etat().site.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    app.ws.retry().await;
    app.reload().await.unwrap();
    assert!(draw(&app).contains("⇄ Maison · 0 relié(s)"));

    // Une autre instance, en ligne mais injoignable, puis éteinte.
    let bureau = app
        .ws
        .db
        .announce_instance("b", "Bureau", "rpi", &["127.0.0.1:1".into()])
        .await
        .unwrap();
    app.ws.retry().await;
    press(&mut app, &[k(KeyCode::F(5))]).await;
    assert!(draw(&app).contains("· 1 relié(s)"));
    press(&mut app, &[k(KeyCode::Char('N'))]).await;
    let i = app.instances.iter().position(|i| i.uid == "b").unwrap();
    let moi = 1 - i;
    app.mode = Mode::Sites { selected: moi };
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(draw(&app).contains("C'est ce poste."));
    app.mode = Mode::Sites { selected: i };
    press(&mut app, &[k(KeyCode::Enter)]).await;
    let s = draw(&app);
    assert!(
        s.contains("✗ rpi") && s.contains("connexion refusée"),
        "{s}"
    );
    assert!(s.contains("Passerelle de ce poste active"), "{s}");
    press(&mut app, &[k(KeyCode::Char('d'))]).await;
    assert!(draw(&app).contains("est en ligne"));
    press(
        &mut app,
        &[
            k(KeyCode::Up),
            k(KeyCode::Down),
            k(KeyCode::Down),
            k(KeyCode::Esc),
        ],
    )
    .await;

    // Nouvel hôte : proposé ici, réglé sur l'autre site.
    press(&mut app, &[k(KeyCode::Char('a'))]).await;
    typ(&mut app, "pve2").await;
    press(&mut app, &[k(KeyCode::Tab)]).await;
    typ(&mut app, "192.168.50.10").await;
    let Mode::Form(f) = &app.mode else { panic!() };
    let site = f.fields.iter().position(|f| f.label == "Site").unwrap();
    assert_eq!(f.fields[site].value, "Maison");
    choose(&mut app, site, "Bureau").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert_eq!(app.selected_host().unwrap().site_id, Some(bureau.id));
    assert!(draw(&app).contains("Bureau · par rpi ●"));
    press(&mut app, &[k(KeyCode::Char('e'))]).await;
    let Mode::Form(f) = &app.mode else { panic!() };
    assert_eq!(f.fields[site].value, "Bureau");
    choose(&mut app, site, "Maison").await;
    press(&mut app, &[k(KeyCode::Enter)]).await;
    assert!(draw(&app).contains("Maison (ici)"));

    // Éteinte depuis longtemps : elle se retire de la liste.
    app.ws.db.vieillir_instance("b", 3600).await.unwrap();
    press(&mut app, &[k(KeyCode::Char('N'))]).await;
    assert!(draw(&app).contains("vu il y a"));
    let i = app.instances.iter().position(|i| i.uid == "b").unwrap();
    app.mode = Mode::Sites { selected: i };
    press(&mut app, &[k(KeyCode::Delete)]).await;
    assert!(draw(&app).contains("rpi retiré."));
    press(&mut app, &[k(KeyCode::Esc)]).await;

    // Port occupé : l'erreur reste affichée dans le formulaire.
    let pris = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    press(&mut app, &[k(KeyCode::Char('S'))]).await;
    let Mode::Form(f) = &mut app.mode else {
        panic!()
    };
    f.fields[TUNNEL_FIELDS + 2].value = pris.local_addr().unwrap().port().to_string();
    press(&mut app, &[k(KeyCode::Enter)]).await;
    let s = draw(&app);
    assert!(s.contains("indisponible") && s.contains("voir N"), "{s}");
}

#[tokio::test]
async fn passerelle_active_pendant_le_verrouillage() {
    let Some(path) = config().await else { return };
    testing::regler_poste(&path, MASTER, "Maison", None);
    let mut t = terminal();
    // Déverrouiller, verrouiller, déverrouiller, quitter.
    let mut ev = script(vec![
        text(MASTER),
        vec![ev(KeyCode::Enter), ev(KeyCode::Char('L'))],
        text(MASTER),
        vec![ev(KeyCode::Enter), ev(KeyCode::Char('q'))],
    ]);
    tui_loop(&mut t, &path, &mut ev, None, None).await.unwrap();
    assert!(screen(&t).contains("Maison"));
}
