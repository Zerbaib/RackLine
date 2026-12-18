use super::*;
use crate::testing::{self, LINUX_OUTPUT, ROUTEROS_OUTPUT};

#[test]
fn linux_debian_proxmox() {
    let m = parse_linux(LINUX_OUTPUT);
    assert_eq!(
        m.version.as_deref(),
        Some("Debian GNU/Linux 12 (bookworm) · noyau 6.8.12-5-pve")
    );
    assert_eq!(m.model.as_deref(), Some("Proxmox VE 8.3.2"));
    assert_eq!(m.uptime, Some(1_051_200));
    // 500 tics en tout, dont 350 au repos : 30 %.
    let cpu = m.cpu.unwrap();
    assert!((cpu - 30.0).abs() < 0.1, "{cpu}");
    assert_eq!(m.mem_total, Some(32_768_000 * 1024));
    assert_eq!(m.mem_used, Some((32_768_000 - 19_660_800) * 1024));
    assert!((m.mem_percent().unwrap() - 40.0).abs() < 0.1);
    assert_eq!(m.disk_total, Some(98_304_000 * 1024));
    assert_eq!(m.disk_percent(), Some(50.0));
    assert_eq!(m.temp, Some(48.0));
    assert_eq!(m.interfaces, vec!["eno1", "vmbr0"]);
    assert_eq!(m.cpus, Some(16));
    assert_eq!(m.load, Some(2.15));
    assert_eq!(m.swap_total, Some(4 * 1024 * 1024 * 1024));
    assert_eq!(m.swap_used, Some(1024 * 1024 * 1024));
    // Seule eno1 compte : lo et le pont vmbr0 sont ignorés.
    assert_eq!(m.net_rx, Some(2 * 1024 * 1024));
    assert_eq!(m.net_tx, Some(512 * 1024));
}

#[test]
fn linux_minimal_alma_sans_capteurs() {
    let out = "#os\nNAME=\"AlmaLinux\"\nVERSION=\"9.4\"\n#kernel\n\n#uptime\n#stat\n#mem\nMemTotal: 1000 kB\nMemFree: 250 kB\n#df\nFilesystem x\n#temp\n#model\nKVM\n#pve\n#net\n#fin\n";
    let m = parse_linux(out);
    assert_eq!(m.version.as_deref(), Some("AlmaLinux 9.4"));
    assert_eq!(m.model.as_deref(), Some("KVM"));
    assert_eq!(m.mem_used, Some(750 * 1024));
    assert_eq!(
        (m.uptime, m.cpu, m.temp, m.disk_total),
        (None, None, None, None)
    );
    assert_eq!(m.disk_percent(), None);
    // Sans os-release : « Linux <noyau> ».
    let m = parse_linux("#kernel\n5.15.0\n");
    assert_eq!(m.version.as_deref(), Some("Linux 5.15.0"));
    assert_eq!(parse_linux(""), RemoteMetrics::default());
}

#[test]
fn compteurs_reseau() {
    let lines = [
        "Inter-|   Receive |  Transmit",
        "  eth0:100 1 0 0 0 0 0 0 200 2 0 0 0 0 0 0",
        "  eth1: 10 1 0 0 0 0 0 0 20 2 0 0 0 0 0 0",
        "  wg0: 999 1 0 0 0 0 0 0 999 2 0 0 0 0 0 0",
        "  tap100i0: 999 1 0 0 0 0 0 0 999 2 0 0 0 0 0 0",
        "  court: 5 1",
    ];
    assert_eq!(net_counters(&lines), Some((110, 220)));
    assert_eq!(net_counters(&["    lo: 1 1 0 0 0 0 0 0 1 1"]), None);
    // Compteur remis à zéro entre deux relevés : pas de débit.
    let out = "#netdev\n eth0: 500 0 0 0 0 0 0 0 500 0\n#netdev2\n eth0: 100 0 0 0 0 0 0 0 900 0\n";
    let m = parse_linux(out);
    assert_eq!((m.net_rx, m.net_tx), (None, Some(400)));
}

#[test]
fn usage_cpu() {
    assert_eq!(cpu_usage("cpu 10 0 10 80", "cpu 20 0 20 160"), Some(20.0));
    assert_eq!(cpu_usage("cpu 1 1 1 1", "cpu 1 1 1 1"), None);
    assert_eq!(cpu_usage("cpu x", "cpu 1 1 1 1"), None);
    assert_eq!(cpu_usage("cpu 5 5 5 5", "cpu 1 1 1 1"), None);
}

#[test]
fn routeros() {
    let m = parse_routeros(ROUTEROS_OUTPUT);
    assert_eq!(m.model.as_deref(), Some("RB5009UG+S+"));
    assert_eq!(m.version.as_deref(), Some("RouterOS 7.16.1 (stable)"));
    assert_eq!(
        m.uptime,
        Some(2 * 604_800 + 3 * 86_400 + 4 * 3600 + 5 * 60 + 6)
    );
    assert_eq!(m.cpu, Some(3.0));
    assert_eq!(m.mem_total, Some(1024 * 1024 * 1024));
    assert_eq!(m.mem_used, Some(128 * 1024 * 1024));
    assert!(m.disk_used.is_some());
    assert_eq!(m.temp, Some(45.0));
    assert_eq!(m.cpus, Some(4));
    assert_eq!(m.net_rx, None);
    // RouterOS 6 : « temperature: 41C ».
    let m = parse_routeros("temperature: 41C\nfree-memory: x\ntotal-memory: 1KiB\n");
    assert_eq!(m.temp, Some(41.0));
    assert_eq!(m.mem_total, None);
}

#[test]
fn unites_routeros() {
    assert_eq!(routeros_duration("1d2s"), Some(86_402));
    assert_eq!(routeros_duration("5m"), Some(300));
    assert_eq!(routeros_duration("3"), None);
    assert_eq!(routeros_duration("3x"), None);
    assert_eq!(routeros_duration("d"), None);
    assert_eq!(routeros_size("512"), Some(512));
    assert_eq!(routeros_size("2KiB"), Some(2048));
    assert_eq!(routeros_size("1.5GiB"), Some(1_610_612_736));
    assert_eq!(routeros_size("3TB"), None);
    assert_eq!(routeros_size("abc"), None);
}

#[tokio::test]
async fn collecte_par_ssh() {
    let srv = testing::ssh_server().await;
    let target = Target {
        address: "127.0.0.1".into(),
        port: srv.port,
        user: testing::SSH_USER.into(),
        auth: vec![ssh::Auth::Password(zeroize::Zeroizing::new(
            testing::SSH_PASSWORD.into(),
        ))],
    };
    let (m, key) = collect(&target, &[], HostKind::Proxmox).await.unwrap();
    assert_eq!(key, srv.host_key);
    assert_eq!(m.model.as_deref(), Some("Proxmox VE 8.3.2"));
    let (m, _) = collect(&target, std::slice::from_ref(&key), HostKind::RouterOs)
        .await
        .unwrap();
    assert_eq!(m.model.as_deref(), Some("RB5009UG+S+"));
    assert!(matches!(
        collect(&target, &[], HostKind::Ios).await,
        Err(Error::Invalid(_))
    ));
    let (out, _) = ssh::exec(&target, &[], "autre").await.unwrap();
    assert_eq!(out, "commande inconnue\n");
}
