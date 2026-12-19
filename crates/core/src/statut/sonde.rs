//! Vérifications : connexion TCP, requête HTTP(S), ping.
//!
//! Chaque vérification rend un [`Outcome`] dont la raison d'échec est
//! générique : elle finit sur une page publique, elle ne doit donc citer
//! ni adresse ni message système.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Résultat d'une vérification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub ok: bool,
    /// Latence de la vérification réussie (ms).
    pub latency_ms: Option<u32>,
    /// Raison publiable de l'échec.
    pub reason: Option<String>,
}

impl Outcome {
    pub fn up(latency_ms: u32) -> Self {
        Self {
            ok: true,
            latency_ms: Some(latency_ms),
            reason: None,
        }
    }

    pub fn down(reason: impl Into<String>) -> Self {
        Self {
            ok: false,
            latency_ms: None,
            reason: Some(reason.into()),
        }
    }
}

/// Une vérification à faire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// Hôte : connexion au port SSH et lecture de la bannière `SSH-…`
    /// (marche aussi à travers le tunnel, dont le relais local accepte
    /// toujours la connexion).
    Ssh {
        host: String,
        port: u16,
        timeout: Duration,
    },
    Tcp {
        host: String,
        port: u16,
        timeout: Duration,
    },
    Http {
        url: String,
        expect: Option<u16>,
        keyword: String,
        timeout: Duration,
    },
    Ping {
        host: String,
        timeout: Duration,
    },
}

/// Client HTTP des sondes : redirections limitées, pas de cookies.
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(format!("RackLine/{} (page de statut)", crate::VERSION))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .expect("client HTTP")
}

/// Lance la vérification.
pub async fn run(check: &Check, http_client: &reqwest::Client) -> Outcome {
    match check {
        Check::Ssh {
            host,
            port,
            timeout,
        } => ssh(host, *port, *timeout).await,
        Check::Tcp {
            host,
            port,
            timeout,
        } => tcp(host, *port, *timeout).await,
        Check::Http {
            url,
            expect,
            keyword,
            timeout,
        } => http(http_client, url, *expect, keyword, *timeout).await,
        Check::Ping { host, timeout } => ping(host, *timeout).await,
    }
}

fn elapsed_ms(start: Instant) -> u32 {
    start.elapsed().as_millis().min(u32::MAX as u128) as u32
}

/// Connexion TCP.
pub async fn tcp(host: &str, port: u16, timeout: Duration) -> Outcome {
    let start = Instant::now();
    match tokio::time::timeout(timeout, tokio::net::TcpStream::connect((host, port))).await {
        Err(_) => Outcome::down("délai dépassé"),
        Ok(Err(e)) => Outcome::down(io_reason(&e)),
        Ok(Ok(_)) => Outcome::up(elapsed_ms(start)),
    }
}

/// Connexion SSH jusqu'à la bannière du serveur.
pub async fn ssh(host: &str, port: u16, timeout: Duration) -> Outcome {
    use tokio::io::AsyncReadExt;
    let start = Instant::now();
    let attempt = async {
        let mut s = tokio::net::TcpStream::connect((host, port))
            .await
            .map_err(|e| io_reason(&e))?;
        let mut buf = [0u8; 64];
        let n = s.read(&mut buf).await.map_err(|e| io_reason(&e))?;
        if buf[..n].starts_with(b"SSH-") {
            Ok(())
        } else {
            Err("SSH ne répond pas")
        }
    };
    match tokio::time::timeout(timeout, attempt).await {
        Err(_) => Outcome::down("délai dépassé"),
        Ok(Err(r)) => Outcome::down(r),
        Ok(Ok(())) => Outcome::up(elapsed_ms(start)),
    }
}

/// Raison générique d'une erreur réseau.
pub fn io_reason(e: &std::io::Error) -> &'static str {
    use std::io::ErrorKind::*;
    match e.kind() {
        ConnectionRefused => "connexion refusée",
        TimedOut => "délai dépassé",
        ConnectionReset | ConnectionAborted => "connexion coupée",
        _ => "injoignable",
    }
}

/// Requête HTTP(S) : code attendu (ou 2xx/3xx) et mot-clé éventuel.
pub async fn http(
    client: &reqwest::Client,
    url: &str,
    expect: Option<u16>,
    keyword: &str,
    timeout: Duration,
) -> Outcome {
    let start = Instant::now();
    let resp = match client.get(url).timeout(timeout).send().await {
        Ok(r) => r,
        Err(e) => return Outcome::down(http_reason(&e)),
    };
    let latency = elapsed_ms(start);
    let code = resp.status().as_u16();
    let good = match expect {
        Some(c) => code == c,
        None => (200..400).contains(&code),
    };
    if !good {
        return Outcome::down(format!("HTTP {code}"));
    }
    if !keyword.is_empty() {
        match resp.text().await {
            Ok(body) if body.contains(keyword) => {}
            Ok(_) => return Outcome::down("mot-clé absent"),
            Err(e) => return Outcome::down(http_reason(&e)),
        }
    }
    Outcome::up(latency)
}

fn http_reason(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "délai dépassé"
    } else if e.is_connect() {
        "connexion impossible"
    } else if e.is_redirect() {
        "trop de redirections"
    } else {
        "réponse invalide"
    }
}

/// Ping par la commande système (pas besoin de droits pour ICMP).
pub async fn ping(host: &str, timeout: Duration) -> Outcome {
    let secs = timeout.as_secs().max(1);
    let mut cmd = tokio::process::Command::new("ping");
    if cfg!(windows) {
        cmd.args(["-n", "1", "-w", &(secs * 1000).to_string(), host]);
    } else {
        cmd.args(["-c", "1", "-W", &secs.to_string(), host]);
    }
    cmd.kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let start = Instant::now();
    let out = match tokio::time::timeout(timeout + Duration::from_secs(1), cmd.output()).await {
        Err(_) => return Outcome::down("délai dépassé"),
        Ok(Err(_)) => return Outcome::down("ping indisponible sur ce poste"),
        Ok(Ok(o)) => o,
    };
    if !out.status.success() {
        return Outcome::down("pas de réponse au ping");
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Outcome::up(parse_ping_ms(&text).unwrap_or_else(|| elapsed_ms(start)))
}

/// Latence lue dans la sortie de `ping` : `time=12.3 ms`, `temps=12 ms`,
/// `time<1ms`.
pub fn parse_ping_ms(out: &str) -> Option<u32> {
    let lower = out.to_lowercase();
    for key in ["time=", "temps=", "time<", "temps<", "zeit=", "tiempo="] {
        if let Some(i) = lower.find(key) {
            let num: String = lower[i + key.len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
                .collect();
            if let Ok(v) = num.replace(',', ".").parse::<f64>() {
                return Some(v.round() as u32);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_output() {
        assert_eq!(
            parse_ping_ms("64 bytes from 1.1.1.1: icmp_seq=1 ttl=57 time=12.6 ms"),
            Some(13)
        );
        assert_eq!(
            parse_ping_ms("Réponse de 1.1.1.1 : octets=32 temps=8 ms TTL=57"),
            Some(8)
        );
        assert_eq!(
            parse_ping_ms("Reply from 127.0.0.1: bytes=32 time<1ms TTL=128"),
            Some(1)
        );
        assert_eq!(parse_ping_ms("64 Bytes von x: zeit=3,4 ms"), Some(3));
        assert_eq!(parse_ping_ms("rien"), None);
        assert_eq!(parse_ping_ms("time=abc"), None);
    }

    #[test]
    fn reasons() {
        use std::io::{Error, ErrorKind};
        assert_eq!(
            io_reason(&Error::from(ErrorKind::ConnectionRefused)),
            "connexion refusée"
        );
        assert_eq!(
            io_reason(&Error::from(ErrorKind::TimedOut)),
            "délai dépassé"
        );
        assert_eq!(
            io_reason(&Error::from(ErrorKind::ConnectionReset)),
            "connexion coupée"
        );
        assert_eq!(io_reason(&Error::other("x")), "injoignable");
        assert!(Outcome::up(3).ok);
        assert_eq!(Outcome::down("x").reason.as_deref(), Some("x"));
    }

    /// Serveur TCP qui écrit `banner` puis ferme.
    async fn banner(banner: &'static [u8]) -> u16 {
        use tokio::io::AsyncWriteExt;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let _ = s.write_all(banner).await;
                if banner.is_empty() {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        });
        port
    }

    #[tokio::test]
    async fn ssh_checks() {
        let t = Duration::from_secs(2);
        let p = banner(b"SSH-2.0-OpenSSH_9.6\r\n").await;
        assert!(ssh("127.0.0.1", p, t).await.ok);
        let p = banner(b"HTTP/1.1 400\r\n").await;
        assert_eq!(
            ssh("127.0.0.1", p, t).await.reason.as_deref(),
            Some("SSH ne répond pas")
        );
        let p = banner(b"").await;
        let o = ssh("127.0.0.1", p, Duration::from_millis(200)).await;
        assert_eq!(o.reason.as_deref(), Some("délai dépassé"));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let p = l.local_addr().unwrap().port();
        drop(l);
        // Windows réessaie le SYN pendant ~2 s avant de dire « refusé ».
        let o = ssh("127.0.0.1", p, Duration::from_secs(10)).await;
        assert_eq!(o.reason.as_deref(), Some("connexion refusée"));
        let p = banner(b"SSH-2.0-x\r\n").await;
        let c = client();
        let check = Check::Ssh {
            host: "127.0.0.1".into(),
            port: p,
            timeout: t,
        };
        assert!(run(&check, &c).await.ok);
    }

    #[tokio::test]
    async fn tcp_checks() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let o = tcp("127.0.0.1", port, Duration::from_secs(2)).await;
        assert!(o.ok, "{o:?}");
        drop(l);
        let o = tcp("127.0.0.1", port, Duration::from_secs(2)).await;
        assert!(!o.ok);
        // Adresse non routable : délai dépassé.
        let o = tcp("10.255.255.1", 9, Duration::from_millis(50)).await;
        assert!(!o.ok);
    }

    /// Petit serveur HTTP : rend `status` et `body` à chaque requête.
    async fn serve(status: u16, body: &'static str, delay: Duration) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = s.read(&mut buf).await;
                    tokio::time::sleep(delay).await;
                    let r = format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(r.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}/")
    }

    #[tokio::test]
    async fn http_checks() {
        let c = client();
        let t = Duration::from_secs(3);
        let url = serve(200, "Suite: stable", Duration::ZERO).await;
        assert!(http(&c, &url, None, "", t).await.ok);
        assert!(http(&c, &url, Some(200), "stable", t).await.ok);
        let o = http(&c, &url, None, "absent", t).await;
        assert_eq!(o.reason.as_deref(), Some("mot-clé absent"));
        let o = http(&c, &url, Some(204), "", t).await;
        assert_eq!(o.reason.as_deref(), Some("HTTP 200"));

        let bad = serve(502, "", Duration::ZERO).await;
        let o = http(&c, &bad, None, "", t).await;
        assert_eq!(o.reason.as_deref(), Some("HTTP 502"));

        let slow = serve(200, "", Duration::from_secs(2)).await;
        let o = http(&c, &slow, None, "", Duration::from_millis(200)).await;
        assert_eq!(o.reason.as_deref(), Some("délai dépassé"));

        let o = http(&c, "http://127.0.0.1:1/", None, "", Duration::from_secs(10)).await;
        assert_eq!(o.reason.as_deref(), Some("connexion impossible"));
        let o = http(&c, "http://[::zz]/", None, "", t).await;
        assert_eq!(o.reason.as_deref(), Some("réponse invalide"));

        let check = Check::Http {
            url,
            expect: None,
            keyword: String::new(),
            timeout: t,
        };
        assert!(run(&check, &c).await.ok);
    }

    #[tokio::test]
    async fn ping_and_run() {
        let c = client();
        let t = Duration::from_secs(2);
        // `ping` peut manquer ou être interdit dans un conteneur : on ne
        // vérifie que la forme du résultat.
        let o = run(
            &Check::Ping {
                host: "127.0.0.1".into(),
                timeout: t,
            },
            &c,
        )
        .await;
        assert!(o.ok || o.reason.is_some());
        let o = ping("rackline-nexiste-pas.invalid", t).await;
        assert!(!o.ok);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let o = run(
            &Check::Tcp {
                host: "127.0.0.1".into(),
                port,
                timeout: t,
            },
            &c,
        )
        .await;
        assert!(o.ok);
    }
}
