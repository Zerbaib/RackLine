use super::*;

#[test]
fn nom_du_systeme() {
    let debian = "PRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"\nNAME=\"Debian GNU/Linux\"\n";
    assert_eq!(os_name(debian).unwrap(), "Debian GNU/Linux 12 (bookworm)");
    let alma = "NAME=\"AlmaLinux\"\nVERSION=\"9.4 (Seafoam Ocelot)\"\n";
    assert_eq!(os_name(alma).unwrap(), "AlmaLinux 9.4 (Seafoam Ocelot)");
    assert_eq!(os_name("NAME='Proxmox'\n").unwrap(), "Proxmox");
    assert_eq!(os_name("# rien\nID=x\n"), None);
}

#[test]
fn disques_filtres() {
    let d =
        |m: &str, fs: &str, dev: &str, t, f| (m.to_owned(), fs.to_owned(), dev.to_owned(), t, f);
    let list = keep_disks(
        vec![
            d("/srv", "ext4", "/dev/sdb1", 2000, 1600),
            d("/", "ext4", "/dev/nvme0n1p2", 1000, 400),
            d("/run", "tmpfs", "tmpfs", 100, 100),
            d("/var/lib/docker", "ext4", "/dev/nvme0n1p2", 1000, 400),
            d("/vide", "ext4", "/dev/sdc", 0, 0),
        ]
        .into_iter(),
    );
    assert_eq!(
        list,
        vec![
            DiskUsage {
                mount: "/".into(),
                used: 600,
                total: 1000
            },
            DiskUsage {
                mount: "/srv".into(),
                used: 400,
                total: 2000
            },
        ]
    );
}

#[test]
fn reseau_filtre_et_debits() {
    let n = |name: &str, rx, tx| (name.to_owned(), rx, tx);
    let list = keep_networks(
        vec![
            n("wg0", 200, 100),
            n("lo", 9, 9),
            n("veth12", 1, 1),
            n("enp5s0", 4000, 1000),
        ]
        .into_iter(),
        2.0,
    );
    assert_eq!(
        list,
        vec![
            NetRate {
                name: "enp5s0".into(),
                rx: 2000,
                tx: 500
            },
            NetRate {
                name: "wg0".into(),
                rx: 100,
                tx: 50
            },
        ]
    );
}

#[test]
fn capteurs() {
    let t = |l: &str, v| (l.to_owned(), v);
    let amd = vec![
        t("k10temp Tctl", 48.2),
        t("nvme Composite", 41.0),
        t("amdgpu edge", 55.0),
    ];
    assert_eq!(cpu_temperature(&amd), Some(48.2));
    let s = temperature_sensors(&amd);
    assert_eq!(
        s.iter()
            .map(|s| format!("{} {}", s.label, s.value))
            .collect::<Vec<_>>(),
        ["CPU 48 °C", "NVMe 41 °C", "GPU 55 °C"]
    );
    let intel = vec![t("coretemp Core 0", 50.0), t("coretemp Package id 0", 52.0)];
    assert_eq!(cpu_temperature(&intel), Some(52.0));
    assert_eq!(cpu_temperature(&[t("acpitz", 30.0)]), None);
    assert!(temperature_sensors(&[]).is_empty());
}

/// Sous Windows, « : » est interdit dans un nom de dossier : pas de faux
/// `/sys` avec RAPL (de toute façon lu seulement sous Linux).
#[cfg(unix)]
#[test]
fn ventilateurs_et_rapl() {
    let root = crate::testing::temp_dir("sys");
    assert!(read_fans(&root).is_empty());
    assert_eq!(read_rapl(&root), None);
    let hw = root.join("class/hwmon/hwmon2");
    std::fs::create_dir_all(&hw).unwrap();
    std::fs::write(hw.join("fan1_input"), "1180\n").unwrap();
    std::fs::write(hw.join("fan2_input"), "0\n").unwrap();
    std::fs::write(hw.join("temp1_input"), "41000\n").unwrap();
    let fans = read_fans(&root);
    assert_eq!(fans.len(), 1);
    assert_eq!(fans[0].value, "1 180 tr/min");
    let rapl = root.join("class/powercap/intel-rapl:0");
    std::fs::create_dir_all(&rapl).unwrap();
    std::fs::write(rapl.join("energy_uj"), "123456789\n").unwrap();
    assert_eq!(read_rapl(&root), Some(123_456_789));
    assert_eq!(rapl_watts(0, 76_000_000, 2.0), Some(38.0));
    assert_eq!(rapl_watts(10, 5, 2.0), None);
    assert_eq!(rapl_watts(0, 5, 0.0), None);
}

#[test]
fn formats() {
    assert_eq!(fmt_bytes(512), "512 o");
    assert_eq!(
        fmt_bytes(13 * 1024 * 1024 * 1024 + 100 * 1024 * 1024),
        "13,1 Go"
    );
    assert_eq!(fmt_bytes(476 * 1024 * 1024 * 1024), "476 Go");
    assert_eq!(fmt_bytes(1_979_120_929_996), "1,8 To");
    assert_eq!(fmt_rate(180 * 1024), "180 Ko/s");
    assert_eq!(fmt_uptime(12 * 86_400 + 4 * 3600 + 59), "12 j 4 h");
    assert_eq!(fmt_uptime(3 * 3600 + 12 * 60), "3 h 12 min");
    assert_eq!(fmt_uptime(300), "5 min");
    assert_eq!(fmt_load([0.42, 0.375, 1.0]), "0,42  0,38  1,00");
    assert_eq!(group_digits(1234567), "1 234 567");
    assert_eq!(percent(1, 0), 0.0);
}

#[test]
fn releve_windows_ou_sans_sys() {
    let root = crate::testing::temp_dir("sys-vide");
    let mut m = Monitor::with_paths(&root, root.join("absent"));
    let s = m.refresh();
    assert!(!s.os.is_empty());
    assert_eq!(s.power_watts, None);
    assert!(s.threads >= 1 && s.mem_total > 0);
    assert_eq!(rapl_watts(0, 76_000_000, 2.0), Some(38.0));
}

#[cfg(unix)]
#[test]
fn releve_reel() {
    let root = crate::testing::temp_dir("sys-reel");
    let rapl = root.join("class/powercap/intel-rapl:0");
    std::fs::create_dir_all(&rapl).unwrap();
    std::fs::write(rapl.join("energy_uj"), "1000000").unwrap();
    let osr = root.join("os-release");
    std::fs::write(&osr, "PRETTY_NAME=\"Debian 12\"\n").unwrap();
    let mut m = Monitor::with_paths(&root, &osr);
    std::thread::sleep(std::time::Duration::from_millis(120));
    std::fs::write(rapl.join("energy_uj"), "5000000").unwrap();
    let s = m.refresh();
    assert_eq!(s.os, "Debian 12");
    assert!(s.threads >= 1 && s.cpu_threads.len() == s.threads);
    assert!(s.mem_total > 0 && s.mem_used <= s.mem_total);
    assert!(s.power_watts.unwrap() > 0.0);
    assert!(s.summary().starts_with(&s.hostname));
    assert!(s.disk_percent() >= 0.0 && s.mem_percent() > 0.0);
    // RAPL disparu : plus de puissance, puis il revient.
    std::fs::remove_file(rapl.join("energy_uj")).unwrap();
    assert_eq!(m.refresh().power_watts, None);
    std::fs::write(rapl.join("energy_uj"), "1").unwrap();
    assert_eq!(m.refresh().power_watts, None);
    // Sans os-release : nom donné par le système.
    let mut m = Monitor::with_paths(&root, root.join("absent"));
    assert!(!m.refresh().os.is_empty());
    let mut s = Monitor::new().refresh();
    s.cpu_temp = Some(48.0);
    assert!(s.summary().ends_with("48 °C"));
}
