//! Métriques sans agent des hôtes distants, lues par SSH.
//!
//! - **Linux** (Debian, Ubuntu, AlmaLinux… et Proxmox) : un seul script
//!   POSIX qui lit `/etc/os-release`, `/proc` et `df`. Rien à installer
//!   sur l'hôte, et la même commande marche sur toutes les distributions.
//! - **RouterOS** : `/system resource print` et `/system health print`.
//! - Cisco IOS et SwOS : pas encore pris en charge.
//!
//! Les fonctions d'analyse sont pures (texte → valeurs) pour être testées
//! sans réseau.

use serde::Serialize;

use crate::error::{Error, Result};
use crate::model::HostKind;
use crate::ssh::{self, HostKey, Target};

/// Ce qu'on sait d'un hôte. Tout est optionnel : un hôte peut ne pas
/// exposer une valeur (température sur une VM, disque sur un switch…).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RemoteMetrics {
    /// Matériel ou plateforme : « RB5009UG+S+ », « Proxmox VE », « KVM »…
    pub model: Option<String>,
    /// Système et version : « Debian GNU/Linux 12 (bookworm) », « RouterOS 7.16.1 ».
    pub version: Option<String>,
    pub uptime: Option<u64>,
    /// Usage CPU en %.
    pub cpu: Option<f32>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub disk_used: Option<u64>,
    pub disk_total: Option<u64>,
    /// Température la plus haute, en °C.
    pub temp: Option<f32>,
    /// Interfaces réseau (hors boucle locale).
    pub interfaces: Vec<String>,
    /// Nombre de cœurs (threads) visibles.
    pub cpus: Option<u32>,
    /// Charge moyenne sur 1 minute.
    pub load: Option<f32>,
    pub swap_used: Option<u64>,
    pub swap_total: Option<u64>,
    /// Débits réseau en octets par seconde (interfaces physiques).
    pub net_rx: Option<u64>,
    pub net_tx: Option<u64>,
}

impl RemoteMetrics {
    pub fn mem_percent(&self) -> Option<f64> {
        pct(self.mem_used?, self.mem_total?)
    }

    pub fn disk_percent(&self) -> Option<f64> {
        pct(self.disk_used?, self.disk_total?)
    }
}

fn pct(used: u64, total: u64) -> Option<f64> {
    (total > 0).then_some(used as f64 * 100.0 / total as f64)
}

/// Script Linux : sections `#nom` lues par [`parse_linux`]. Deux relevés
/// de `/proc/stat` à une seconde d'écart donnent l'usage CPU.
pub const LINUX_SCRIPT: &str = "LC_ALL=C; export LC_ALL; \
echo '#os'; cat /etc/os-release 2>/dev/null; \
echo '#kernel'; uname -r; \
echo '#uptime'; cat /proc/uptime; \
echo '#cpus'; nproc 2>/dev/null; \
echo '#load'; cat /proc/loadavg; \
echo '#netdev'; cat /proc/net/dev; \
echo '#stat'; head -n1 /proc/stat; sleep 1; head -n1 /proc/stat; \
echo '#netdev2'; cat /proc/net/dev; \
echo '#mem'; cat /proc/meminfo; \
echo '#df'; df -P -k / 2>/dev/null; \
echo '#temp'; cat /sys/class/thermal/thermal_zone*/temp 2>/dev/null; \
echo '#model'; cat /sys/devices/virtual/dmi/id/product_name 2>/dev/null; \
echo '#pve'; pveversion 2>/dev/null; \
echo '#net'; ls /sys/class/net 2>/dev/null; \
echo '#fin'";

/// Commandes RouterOS (une connexion, deux commandes).
pub const ROUTEROS_SCRIPT: &str = "/system resource print; /system health print";

/// Découpe la sortie du script en sections.
fn sections(out: &str) -> std::collections::HashMap<&str, Vec<&str>> {
    let mut map = std::collections::HashMap::new();
    let mut current = "";
    for line in out.lines() {
        if let Some(name) = line.strip_prefix('#') {
            current = name.trim();
            map.entry(current).or_insert_with(Vec::new);
        } else if !current.is_empty() {
            map.entry(current).or_insert_with(Vec::new).push(line);
        }
    }
    map
}

/// Usage CPU entre deux lignes `cpu  user nice system idle iowait …`.
pub fn cpu_usage(first: &str, second: &str) -> Option<f32> {
    let parse = |l: &str| -> Option<(u64, u64)> {
        let v: Vec<u64> = l
            .split_whitespace()
            .skip(1)
            .map(|x| x.parse().ok())
            .collect::<Option<_>>()?;
        let idle = v.get(3)? + v.get(4).copied().unwrap_or(0);
        Some((v.iter().sum(), idle))
    };
    let (t1, i1) = parse(first)?;
    let (t2, i2) = parse(second)?;
    let total = t2.checked_sub(t1)?;
    let idle = i2.checked_sub(i1)?;
    (total > 0).then(|| (total - idle) as f32 * 100.0 / total as f32)
}

/// Compteurs `(rx, tx)` en octets de `/proc/net/dev`, additionnés sur les
/// interfaces physiques : pas de boucle locale ni d'interface virtuelle
/// (conteneurs, ponts, VM), dont le trafic passe déjà par une carte.
pub fn net_counters(lines: &[&str]) -> Option<(u64, u64)> {
    const VIRTUAL: &[&str] = &[
        "lo", "veth", "docker", "br-", "virbr", "vmbr", "tap", "fw", "vnet", "tun", "wg",
    ];
    let mut total: Option<(u64, u64)> = None;
    for line in lines {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if VIRTUAL.iter().any(|p| name.starts_with(p)) {
            continue;
        }
        let v: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|x| x.parse().ok())
            .collect();
        if let (Some(rx), Some(tx)) = (v.first(), v.get(8)) {
            let (r, t) = total.unwrap_or((0, 0));
            total = Some((r + rx, t + tx));
        }
    }
    total
}

/// Analyse la sortie de [`LINUX_SCRIPT`].
pub fn parse_linux(out: &str) -> RemoteMetrics {
    let s = sections(out);
    let get = |k: &str| s.get(k).cloned().unwrap_or_default();
    let mut m = RemoteMetrics {
        version: crate::poste::os_name(&get("os").join("\n")),
        ..Default::default()
    };
    if let Some(k) = get("kernel").first().filter(|k| !k.is_empty()) {
        m.version = Some(match m.version.take() {
            Some(v) => format!("{v} · noyau {k}"),
            None => format!("Linux {k}"),
        });
    }
    m.uptime = get("uptime")
        .first()
        .and_then(|l| l.split_whitespace().next()?.parse::<f64>().ok())
        .map(|u| u as u64);
    if let [a, b, ..] = get("stat")[..] {
        m.cpu = cpu_usage(a, b);
    }
    let kb = |name: &str| -> Option<u64> {
        get("mem").iter().find_map(|l| {
            let rest = l.strip_prefix(name)?.strip_prefix(':')?;
            Some(rest.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
        })
    };
    if let (Some(total), Some(avail)) = (kb("MemTotal"), kb("MemAvailable").or(kb("MemFree"))) {
        m.mem_total = Some(total);
        m.mem_used = Some(total.saturating_sub(avail));
    }
    if let (Some(total), Some(free)) = (kb("SwapTotal"), kb("SwapFree")) {
        m.swap_total = Some(total);
        m.swap_used = Some(total.saturating_sub(free));
    }
    m.cpus = get("cpus").first().and_then(|l| l.trim().parse().ok());
    m.load = get("load")
        .first()
        .and_then(|l| l.split_whitespace().next()?.parse().ok());
    // Deux relevés à une seconde d'écart : la différence est un débit.
    if let (Some((r1, t1)), Some((r2, t2))) =
        (net_counters(&get("netdev")), net_counters(&get("netdev2")))
    {
        m.net_rx = r2.checked_sub(r1);
        m.net_tx = t2.checked_sub(t1);
    }
    // df -P -k : « /dev/sda1 1K-blocks Used Available Capacity Mounted on »
    if let Some(l) = get("df").iter().skip(1).find(|l| l.ends_with(" /")) {
        let f: Vec<&str> = l.split_whitespace().collect();
        if let (Some(t), Some(u)) = (f.get(1), f.get(2)) {
            m.disk_total = t.parse::<u64>().ok().map(|v| v * 1024);
            m.disk_used = u.parse::<u64>().ok().map(|v| v * 1024);
        }
    }
    m.temp = get("temp")
        .iter()
        .filter_map(|t| t.trim().parse::<f32>().ok())
        .map(|t| t / 1000.0)
        .filter(|t| *t > 0.0 && *t < 150.0)
        .reduce(f32::max);
    let pve = get("pve")
        .first()
        .and_then(|l| l.strip_prefix("pve-manager/"))
        .map(|v| format!("Proxmox VE {}", v.split('/').next().unwrap_or(v)));
    m.model = pve.or_else(|| {
        get("model")
            .first()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
    });
    m.interfaces = get("net")
        .iter()
        .flat_map(|l| l.split_whitespace())
        .filter(|n| *n != "lo")
        .map(str::to_owned)
        .collect();
    m
}

/// Durée RouterOS : « 2w3d4h5m6s ».
pub fn routeros_duration(s: &str) -> Option<u64> {
    let mut total = 0u64;
    let mut num = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num.parse().ok()?;
        num.clear();
        total += n * match c {
            'w' => 604_800,
            'd' => 86_400,
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
    }
    num.is_empty().then_some(total)
}

/// Taille RouterOS : « 900.5MiB », « 1024KiB », « 15.9GiB ».
pub fn routeros_size(s: &str) -> Option<u64> {
    let s = s.trim();
    let split = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let (n, unit) = s.split_at(split);
    let n: f64 = n.parse().ok()?;
    let mult = match unit {
        "" | "B" => 1.0,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((n * mult) as u64)
}

/// Analyse `/system resource print` (+ `/system health print`).
pub fn parse_routeros(out: &str) -> RemoteMetrics {
    let mut kv = std::collections::HashMap::new();
    let mut temps = Vec::new();
    for line in out.lines() {
        // RouterOS 7 : « name: value » ; health en tableau « 0 temperature 45 C ».
        if let Some((k, v)) = line.split_once(':') {
            kv.insert(k.trim().to_owned(), v.trim().to_owned());
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        if let Some(i) = words.iter().position(|w| w.contains("temperature"))
            && let Some(v) = words.get(i + 1)
            && let Ok(t) = v.trim_end_matches('C').parse::<f32>()
        {
            temps.push(t);
        }
    }
    if let Some(t) = kv
        .get("temperature")
        .and_then(|v| v.trim_end_matches('C').parse().ok())
    {
        temps.push(t);
    }
    let get = |k: &str| kv.get(k).cloned();
    let (free_m, total_m) = (get("free-memory"), get("total-memory"));
    let (free_d, total_d) = (get("free-hdd-space"), get("total-hdd-space"));
    let used = |free: Option<String>, total: Option<String>| -> (Option<u64>, Option<u64>) {
        match (
            free.as_deref().and_then(routeros_size),
            total.as_deref().and_then(routeros_size),
        ) {
            (Some(f), Some(t)) => (Some(t.saturating_sub(f)), Some(t)),
            _ => (None, None),
        }
    };
    let (mem_used, mem_total) = used(free_m, total_m);
    let (disk_used, disk_total) = used(free_d, total_d);
    RemoteMetrics {
        model: get("board-name"),
        version: get("version").map(|v| format!("RouterOS {v}")),
        uptime: get("uptime").as_deref().and_then(routeros_duration),
        cpu: get("cpu-load").and_then(|v| v.trim_end_matches('%').parse().ok()),
        cpus: get("cpu-count").and_then(|v| v.parse().ok()),
        mem_used,
        mem_total,
        disk_used,
        disk_total,
        temp: temps.into_iter().reduce(f32::max),
        ..Default::default()
    }
}

/// Lit les métriques d'un hôte par SSH. Rend aussi la clé présentée.
pub async fn collect(
    target: &Target,
    known: &[HostKey],
    kind: HostKind,
) -> Result<(RemoteMetrics, HostKey)> {
    let (script, parse): (&str, fn(&str) -> RemoteMetrics) = match kind {
        HostKind::Linux | HostKind::Proxmox => (LINUX_SCRIPT, parse_linux),
        HostKind::RouterOs => (ROUTEROS_SCRIPT, parse_routeros),
        HostKind::Ios | HostKind::SwOs => {
            return Err(Error::Invalid(format!(
                "métriques pas encore disponibles pour le type {kind}"
            )));
        }
    };
    let (out, key) = ssh::exec(target, known, script).await?;
    Ok((parse(&out), key))
}

#[cfg(test)]
mod tests;
