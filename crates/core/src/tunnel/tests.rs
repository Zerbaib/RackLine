use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::*;
use crate::testing::{WG_PEER_IP, echo_server, wg_peer};

#[test]
fn reseaux_cidr() {
    let n = Net::parse("10.66.0.0/24").unwrap();
    assert!(n.contains(Ipv4Addr::new(10, 66, 0, 200)));
    assert!(!n.contains(Ipv4Addr::new(10, 66, 1, 1)));
    let tout = Net::parse("0.0.0.0/0").unwrap();
    assert!(tout.contains(Ipv4Addr::new(192, 168, 1, 1)));
    let seul = Net::parse(" 10.0.0.2 ").unwrap();
    assert_eq!(seul.prefix, 32);
    assert!(seul.contains(Ipv4Addr::new(10, 0, 0, 2)));
    assert!(!seul.contains(Ipv4Addr::new(10, 0, 0, 3)));
    let l = Net::parse_list("10.0.0.0/8, 192.168.1.0/24,").unwrap();
    assert_eq!(l.len(), 2);
    for faux in ["10.0.0.0/33", "abc", "10.0.0/8", "10.0.0.0/x"] {
        assert!(Net::parse(faux).is_err(), "{faux}");
    }
    assert!(Net::parse_list("10.0.0.0/8, nope").is_err());
}

#[test]
fn cles() {
    let (privee, publique) = generate_keypair().unwrap();
    assert_eq!(public_key(&privee).unwrap(), publique);
    assert_eq!(parse_key(&publique).unwrap().len(), 32);
    assert!(parse_key("trop-court").is_err());
    assert!(parse_key(&B64.encode([0u8; 16])).is_err());
    let (autre, _) = generate_keypair().unwrap();
    assert_ne!(*autre, *privee);
}

fn config(endpoint: &str, key: &str) -> TunnelConfig {
    TunnelConfig {
        enabled: true,
        address: "10.8.0.2/32".into(),
        peer_public_key: key.into(),
        endpoint: endpoint.into(),
        allowed_ips: "10.8.0.0/24, 192.168.10.0/24".into(),
        keepalive: 25,
        mtu: crate::tunnel::DEFAULT_MTU,
        private_key: None,
        preshared_key: None,
    }
}

#[test]
fn verification() {
    let (_, publique) = generate_keypair().unwrap();
    assert!(check(&config("vpn.example.net:51820", &publique)).is_ok());
    for c in [
        config("vpn.example.net", &publique),
        config(":51820", &publique),
        config("vpn:99999", &publique),
        config("vpn:51820", "nope"),
        TunnelConfig {
            address: "x".into(),
            ..config("vpn:51820", &publique)
        },
        TunnelConfig {
            allowed_ips: "x".into(),
            ..config("vpn:51820", &publique)
        },
    ] {
        assert!(check(&c).is_err(), "{c:?}");
    }
}

#[tokio::test]
async fn reglages() {
    let (privee, publique) = generate_keypair().unwrap();
    let s = Settings::from_config(&config("127.0.0.1:51820", &publique), &privee, None)
        .await
        .unwrap();
    assert_eq!(s.endpoint.port(), 51820);
    assert_eq!(s.address, Ipv4Addr::new(10, 8, 0, 2));
    assert_eq!(s.keepalive, Some(25));
    assert!(s.routes(Ipv4Addr::new(192, 168, 10, 5)));
    assert!(!s.routes(Ipv4Addr::new(192, 168, 11, 5)));
    // La clé privée n'apparaît jamais dans le Debug.
    let dbg = format!("{s:?}");
    assert!(dbg.contains("51820") && !dbg.contains(privee.as_str()));

    let mut c = config("127.0.0.1:51820", &publique);
    c.keepalive = 0;
    assert_eq!(
        Settings::from_config(&c, &privee, None)
            .await
            .unwrap()
            .keepalive,
        None
    );
    // MTU bornée à 576..=1420.
    for (m, attendu) in [(9000, 1420), (0, 576), (1280, 1280)] {
        c.mtu = m;
        let s = Settings::from_config(&c, &privee, None).await.unwrap();
        assert_eq!(s.mtu, attendu);
    }
    assert_eq!(
        crate::config::Config::from_toml("[tunnel]\nenabled = true\n")
            .unwrap()
            .tunnel
            .mtu,
        DEFAULT_MTU
    );
    // Clé pré-partagée : jamais dans le Debug, refusée si mal formée.
    let (psk, _) = generate_keypair().unwrap();
    let s = Settings::from_config(&c, &privee, Some(&psk))
        .await
        .unwrap();
    let dbg = format!("{s:?}");
    assert!(dbg.contains("preshared_key: true") && !dbg.contains(psk.as_str()));
    assert!(matches!(
        Settings::from_config(&c, &privee, Some("courte")).await,
        Err(Error::Config(m)) if m.contains("pré-partagée")
    ));
    for c in [
        config("pas-un-endpoint", &publique),
        config("127.0.0.1:51820", "clé"),
        TunnelConfig {
            address: "nope".into(),
            ..config("127.0.0.1:51820", &publique)
        },
        TunnelConfig {
            allowed_ips: "10.0.0.0/99".into(),
            ..config("127.0.0.1:51820", &publique)
        },
    ] {
        assert!(
            Settings::from_config(&c, &privee, None).await.is_err(),
            "{c:?}"
        );
    }
    assert!(
        Settings::from_config(&config("127.0.0.1:1", &publique), "x", None)
            .await
            .is_err()
    );
}

async fn client(peer: &crate::testing::WgPeer) -> Tunnel {
    let s = Settings::from_config(
        &peer.client,
        &peer.client_private_key,
        Some(&peer.preshared_key),
    )
    .await
    .unwrap();
    Tunnel::start(s).await.unwrap()
}

async fn read_exact(s: &mut TcpStream, n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n];
    tokio::time::timeout(Duration::from_secs(10), s.read_exact(&mut out))
        .await
        .expect("délai")
        .expect("lecture");
    out
}

#[tokio::test]
async fn echo_a_travers_le_tunnel() {
    let peer = wg_peer().await;
    peer.tunnel.listen(7, echo_server().await);
    let t = client(&peer).await;
    assert!(format!("{t:?}").contains("10.66.0.2"));
    // La poignée de main part dès le montage, sans connexion.
    let st = t.wait_handshake(Duration::from_secs(10)).await;
    assert!(st.up() && st.datagrams_rx >= 1, "{st:?}");
    assert!(t.routes(WG_PEER_IP));
    assert!(!t.routes(Ipv4Addr::new(192, 168, 1, 1)));

    let remote = SocketAddr::from((WG_PEER_IP, 7));
    let port = t.forward(remote).await.unwrap();
    assert_eq!(t.forward(remote).await.unwrap(), port, "port réutilisé");
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(b"bonjour").await.unwrap();
    assert_eq!(read_exact(&mut s, 7).await, b"bonjour");

    // Gros volume : contrôle de flux de la pile virtuelle.
    let gros: Vec<u8> = (0..600_000u32).map(|i| (i % 251) as u8).collect();
    let (mut r, mut w) = s.into_split();
    let envoi = gros.clone();
    let writer = tokio::spawn(async move {
        w.write_all(&envoi).await.unwrap();
        w
    });
    let mut recu = vec![0u8; gros.len()];
    tokio::time::timeout(Duration::from_secs(30), r.read_exact(&mut recu))
        .await
        .expect("délai")
        .unwrap();
    assert!(recu == gros);

    // Fermeture : l'écho ferme à son tour, la lecture finit.
    let mut w = writer.await.unwrap();
    w.shutdown().await.unwrap();
    let mut reste = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), r.read_to_end(&mut reste))
        .await
        .expect("fin de flux")
        .unwrap();
    assert!(reste.is_empty());

    let st = t.status();
    assert!(
        st.up() && st.tx_bytes > 600_000 && st.rx_bytes > 600_000,
        "{st:?}"
    );
    assert!(peer.tunnel.status().up());
}

#[tokio::test]
async fn port_ferme_et_ipv6() {
    let peer = wg_peer().await;
    let t = client(&peer).await;
    // Rien n'écoute sur le port 9 du pair : connexion refusée, le flux local
    // est fermé.
    let port = t.forward(SocketAddr::from((WG_PEER_IP, 9))).await.unwrap();
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut buf = Vec::new();
    let n = tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut buf))
        .await
        .expect("délai");
    assert!(n.is_err() || buf.is_empty());

    // IPv6 : refusé tout de suite.
    let port = t.forward("[fd00::1]:22".parse().unwrap()).await.unwrap();
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let n = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut buf))
        .await
        .expect("délai");
    assert!(n.is_err() || buf.is_empty());
}

#[tokio::test]
async fn cible_injoignable_cote_pair() {
    let peer = wg_peer().await;
    // Le pair relaie vers un port local fermé.
    let ferme = {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap()
    };
    peer.tunnel.listen(23, ferme);
    let t = client(&peer).await;
    let port = t.forward(SocketAddr::from((WG_PEER_IP, 23))).await.unwrap();
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut buf = Vec::new();
    let n = tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut buf))
        .await
        .expect("délai");
    assert!(n.is_err() || buf.is_empty());
}

#[tokio::test]
async fn connexions_survivent_au_tunnel() {
    let peer = wg_peer().await;
    peer.tunnel.listen(7, echo_server().await);
    let t = client(&peer).await;
    let port = t.forward(SocketAddr::from((WG_PEER_IP, 7))).await.unwrap();
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(b"un").await.unwrap();
    assert_eq!(read_exact(&mut s, 2).await, b"un");

    // Le tunnel est libéré (verrouillage) : le port local ferme, mais la
    // connexion ouverte continue.
    drop(t);
    tokio::time::sleep(Duration::from_millis(100)).await;
    s.write_all(b"deux").await.unwrap();
    assert_eq!(read_exact(&mut s, 4).await, b"deux");
    let ferme = TcpStream::connect(("127.0.0.1", port)).await;
    if let Ok(mut c) = ferme {
        let mut b = [0u8; 1];
        let n = tokio::time::timeout(Duration::from_secs(5), c.read(&mut b)).await;
        assert!(matches!(n, Ok(Ok(0)) | Ok(Err(_))));
    }
}

#[test]
fn etat() {
    let mut s = Status::default();
    assert!(!s.up());
    s.handshake = Some(Duration::from_secs(10));
    assert!(s.up());
    s.handshake = Some(Duration::from_secs(600));
    assert!(!s.up());
}

#[tokio::test]
async fn nouveau_client_apres_redemarrage() {
    // Un premier client garde une connexion ouverte (comme un processus
    // coupé net), puis un second client avec les mêmes clés se connecte :
    // ses connexions ne doivent pas entrer en collision avec les anciennes.
    let peer = wg_peer().await;
    peer.tunnel.listen(7, echo_server().await);
    let remote = SocketAddr::from((WG_PEER_IP, 7));
    let ancien = client(&peer).await;
    let port = ancien.forward(remote).await.unwrap();
    let mut s1 = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s1.write_all(b"a").await.unwrap();
    assert_eq!(read_exact(&mut s1, 1).await, b"a");

    let nouveau = client(&peer).await;
    let port = nouveau.forward(remote).await.unwrap();
    let mut s2 = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s2.write_all(b"b").await.unwrap();
    assert_eq!(read_exact(&mut s2, 1).await, b"b");
}

/// Sans la bonne clé pré-partagée, la poignée de main n'aboutit pas.
#[tokio::test]
async fn cle_pre_partagee_differente() {
    let peer = wg_peer().await;
    peer.tunnel.listen(7, echo_server().await);
    for psk in [None, Some(generate_keypair().unwrap().0)] {
        let s = Settings::from_config(
            &peer.client,
            &peer.client_private_key,
            psk.as_deref().map(String::as_str),
        )
        .await
        .unwrap();
        let t = Tunnel::start(s).await.unwrap();
        let port = t.forward(SocketAddr::from((WG_PEER_IP, 7))).await.unwrap();
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let _ = s.write_all(b"bonjour").await;
        let mut b = [0u8; 7];
        let lu = tokio::time::timeout(Duration::from_secs(2), s.read_exact(&mut b)).await;
        assert!(!matches!(lu, Ok(Ok(_))), "écho reçu sans la bonne clé");
        let st = t.wait_handshake(Duration::from_millis(200)).await;
        assert!(!st.up());
        // Le pair répond quand même : c'est ce qui distingue une clé
        // pré-partagée fausse d'un pair muet.
        assert!(st.datagrams_rx >= 1, "{st:?}");
    }
}

/// Avec AllowedIPs = 0.0.0.0/0, le poste lui-même reste en direct.
#[tokio::test]
async fn boucle_locale_jamais_dans_le_tunnel() {
    let peer = wg_peer().await;
    let mut c = peer.client.clone();
    c.allowed_ips = "0.0.0.0/0".into();
    let s = Settings::from_config(&c, &peer.client_private_key, Some(&peer.preshared_key))
        .await
        .unwrap();
    let t = Tunnel::start(s).await.unwrap();
    assert!(t.routes(Ipv4Addr::new(192, 168, 1, 1)));
    assert!(!t.routes(Ipv4Addr::LOCALHOST));
    assert!(!t.routes(Ipv4Addr::new(127, 0, 1, 1)));
}
