//! « Ce poste » : métriques de la machine qui fait tourner Rackline.
//!
//! La collecte passe par `sysinfo` (Linux, Windows, macOS) ; les capteurs
//! que `sysinfo` ne lit pas (ventilateurs, consommation RAPL) sont lus
//! directement dans `/sys` sous Linux. Sous Windows, le nom du système
//! vient de `sysinfo` (pas d'`os-release`) et la charge moyenne n'existe pas. Tout ce qui manque reste `None` :
//! une machine virtuelle n'a souvent ni capteur ni RAPL.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::Serialize;
use sysinfo::{
    Components, CpuRefreshKind, Disks, MemoryRefreshKind, Networks, RefreshKind, System,
};

/// Usage d'un point de montage.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiskUsage {
    pub mount: String,
    pub used: u64,
    pub total: u64,
}

/// Débit d'une interface réseau, en octets par seconde.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NetRate {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
}

/// Capteur affiché (température en °C, ventilateur en tr/min).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sensor {
    pub label: String,
    pub value: String,
}

/// Relevé complet, prêt à afficher.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Snapshot {
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub cpu_model: String,
    pub cores: usize,
    pub threads: usize,
    pub uptime: u64,
    /// Charge moyenne 1/5/15 min (absente sous Windows).
    pub load: Option<[f64; 3]>,
    pub cpu: f32,
    pub cpu_threads: Vec<f32>,
    pub mem_used: u64,
    pub mem_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub disks: Vec<DiskUsage>,
    pub net: Vec<NetRate>,
    pub cpu_temp: Option<f32>,
    pub sensors: Vec<Sensor>,
    pub power_watts: Option<f64>,
}

impl Snapshot {
    /// Pourcentage de RAM utilisée.
    pub fn mem_percent(&self) -> f64 {
        percent(self.mem_used, self.mem_total)
    }

    /// Pourcentage d'occupation du disque le plus plein.
    pub fn disk_percent(&self) -> f64 {
        self.disks
            .iter()
            .map(|d| percent(d.used, d.total))
            .fold(0.0, f64::max)
    }

    /// Résumé d'une ligne : « mgmt-pc CPU 12 % RAM 41 % 48 °C ».
    pub fn summary(&self) -> String {
        let mut s = format!(
            "{} CPU {:.0} % RAM {:.0} %",
            self.hostname,
            self.cpu,
            self.mem_percent()
        );
        if let Some(t) = self.cpu_temp {
            s.push_str(&format!(" {t:.0} °C"));
        }
        s
    }
}

/// Collecteur : garde l'état entre deux relevés pour calculer les débits
/// et l'usage CPU.
pub struct Monitor {
    sys: Option<System>,
    disks: Option<Disks>,
    networks: Option<Networks>,
    components: Option<Components>,
    last: Instant,
    rapl: Option<(u64, Instant)>,
    sys_root: PathBuf,
    os_release: PathBuf,
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Monitor {
    pub fn new() -> Self {
        Self::with_paths("/sys", "/etc/os-release")
    }

    /// Collecteur qui lit `/sys` et `os-release` ailleurs (tests).
    pub fn with_paths(sys_root: impl Into<PathBuf>, os_release: impl Into<PathBuf>) -> Self {
        let sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::everything())
                .with_memory(MemoryRefreshKind::everything()),
        )
        .ok();
        let sys_root = sys_root.into();
        let rapl = read_rapl(&sys_root).map(|e| (e, Instant::now()));
        Self {
            sys,
            disks: Disks::new_with_refreshed_list().ok(),
            networks: Networks::new_with_refreshed_list().ok(),
            components: Components::new_with_refreshed_list().ok(),
            last: Instant::now(),
            rapl,
            sys_root,
            os_release: os_release.into(),
        }
    }

    /// Nouveau relevé. Les débits et l'usage CPU portent sur l'intervalle
    /// depuis le relevé précédent.
    pub fn refresh(&mut self) -> Snapshot {
        if let Some(s) = &mut self.sys {
            s.refresh_cpu_all();
            s.refresh_memory();
        }
        if let Some(d) = &mut self.disks {
            d.refresh(true);
        }
        if let Some(n) = &mut self.networks {
            n.refresh(true);
        }
        if let Some(c) = &mut self.components {
            c.refresh(true);
        }
        let now = Instant::now();
        let secs = now.duration_since(self.last).as_secs_f64().max(0.001);
        self.last = now;

        let power_watts = match (read_rapl(&self.sys_root), self.rapl) {
            (Some(e), Some((prev, at))) => {
                self.rapl = Some((e, now));
                rapl_watts(prev, e, now.duration_since(at).as_secs_f64())
            }
            (e, _) => {
                self.rapl = e.map(|e| (e, now));
                None
            }
        };

        let cpus = self.sys.as_ref().map(|s| s.cpus()).unwrap_or_default();
        let temps: Vec<(String, f32)> = self
            .components
            .iter()
            .flat_map(|c| c.iter())
            .filter_map(|c| Some((c.label().to_owned(), c.temperature()?)))
            .collect();
        let load = System::load_average()
            .ok()
            .filter(|_| !cfg!(windows))
            .map(|l| [l.one, l.five, l.fifteen]);
        let mem = |f: fn(&System) -> u64| self.sys.as_ref().map(f).unwrap_or(0);
        let mut sensors = temperature_sensors(&temps);
        sensors.extend(read_fans(&self.sys_root));

        Snapshot {
            hostname: System::host_name().unwrap_or_else(|_| "ce poste".into()),
            os: std::fs::read_to_string(&self.os_release)
                .ok()
                .and_then(|t| os_name(&t))
                .or_else(|| System::long_os_version().ok())
                .unwrap_or_else(|| std::env::consts::OS.into()),
            kernel: System::kernel_version().unwrap_or_default(),
            cpu_model: cpus
                .first()
                .map(|c| c.brand().trim().to_owned())
                .unwrap_or_default(),
            cores: System::physical_core_count().unwrap_or(cpus.len()),
            threads: cpus.len(),
            uptime: System::uptime().unwrap_or(0),
            load,
            cpu: self
                .sys
                .as_ref()
                .map(|s| s.global_cpu_usage())
                .unwrap_or(0.0),
            cpu_threads: cpus.iter().map(|c| c.usage()).collect(),
            mem_used: mem(System::used_memory),
            mem_total: mem(System::total_memory),
            swap_used: mem(System::used_swap),
            swap_total: mem(System::total_swap),
            disks: keep_disks(self.disks.iter().flat_map(|d| d.iter()).map(|d| {
                (
                    d.mount_point().to_string_lossy().into_owned(),
                    d.file_system().to_string_lossy().into_owned(),
                    d.name().to_string_lossy().into_owned(),
                    d.total_space(),
                    d.available_space(),
                )
            })),
            net: keep_networks(
                self.networks.iter().flat_map(|n| n.iter()).map(|(n, d)| {
                    (
                        n.to_string_lossy().into_owned(),
                        d.received(),
                        d.transmitted(),
                    )
                }),
                secs,
            ),
            cpu_temp: cpu_temperature(&temps),
            sensors,
            power_watts,
        }
    }
}

/// Nom lisible de la distribution, depuis `/etc/os-release`.
pub fn os_name(os_release: &str) -> Option<String> {
    let mut name = None;
    let mut version = None;
    for line in os_release.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = v.trim().trim_matches('"').trim_matches('\'').to_owned();
        match k.trim() {
            "PRETTY_NAME" if !v.is_empty() => return Some(v),
            "NAME" => name = Some(v),
            "VERSION" | "VERSION_ID" if version.is_none() => version = Some(v),
            _ => {}
        }
    }
    match (name, version) {
        (Some(n), Some(v)) => Some(format!("{n} {v}")),
        (n, _) => n,
    }
}

/// Systèmes de fichiers sans intérêt pour l'occupation disque.
const PSEUDO_FS: &[&str] = &[
    "tmpfs",
    "devtmpfs",
    "overlay",
    "squashfs",
    "proc",
    "sysfs",
    "devfs",
    "efivarfs",
    "ramfs",
    "autofs",
    "nsfs",
    "fuse.lxcfs",
];

/// Garde les vrais disques : (montage, fs, périphérique, total, libre).
/// Un même périphérique n'apparaît qu'une fois (montage le plus court).
pub fn keep_disks(
    disks: impl Iterator<Item = (String, String, String, u64, u64)>,
) -> Vec<DiskUsage> {
    let mut list: Vec<_> = disks
        .filter(|(_, fs, _, total, _)| *total > 0 && !PSEUDO_FS.contains(&fs.as_str()))
        .collect();
    list.sort_by_key(|(mount, ..)| (mount.len(), mount.clone()));
    let mut seen = HashSet::new();
    list.into_iter()
        .filter(|(_, _, dev, ..)| seen.insert(dev.clone()))
        .map(|(mount, _, _, total, free)| DiskUsage {
            mount,
            used: total.saturating_sub(free),
            total,
        })
        .collect()
}

/// Interfaces affichées : pas de boucle locale ni d'interface virtuelle
/// de conteneur ; débits en octets par seconde.
pub fn keep_networks(nets: impl Iterator<Item = (String, u64, u64)>, secs: f64) -> Vec<NetRate> {
    let mut list: Vec<NetRate> = nets
        .filter(|(n, ..)| {
            n != "lo"
                && !["veth", "docker", "br-", "virbr"]
                    .iter()
                    .any(|p| n.starts_with(p))
        })
        .map(|(name, rx, tx)| NetRate {
            name,
            rx: (rx as f64 / secs) as u64,
            tx: (tx as f64 / secs) as u64,
        })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

/// Température du processeur : capteur AMD (k10temp, Tctl) ou Intel
/// (coretemp, Package).
pub fn cpu_temperature(temps: &[(String, f32)]) -> Option<f32> {
    const KEYS: &[&str] = &["tctl", "tdie", "package", "k10temp", "coretemp", "cpu"];
    KEYS.iter().find_map(|k| {
        temps
            .iter()
            .find(|(l, _)| l.to_lowercase().contains(k))
            .map(|(_, t)| *t)
    })
}

/// Températures à afficher : processeur, puis NVMe et GPU s'il y en a.
pub fn temperature_sensors(temps: &[(String, f32)]) -> Vec<Sensor> {
    let mut out = Vec::new();
    if let Some(t) = cpu_temperature(temps) {
        out.push(Sensor {
            label: "CPU".into(),
            value: format!("{t:.0} °C"),
        });
    }
    for (key, label) in [
        ("nvme", "NVMe"),
        ("amdgpu", "GPU"),
        ("nouveau", "GPU"),
        ("gpu", "GPU"),
    ] {
        if out.iter().any(|s| s.label == label) {
            continue;
        }
        if let Some((_, t)) = temps.iter().find(|(l, _)| l.to_lowercase().contains(key)) {
            out.push(Sensor {
                label: label.into(),
                value: format!("{t:.0} °C"),
            });
        }
    }
    out
}

/// Ventilateurs lus dans `<sys>/class/hwmon/*/fan*_input`.
pub fn read_fans(sys_root: &Path) -> Vec<Sensor> {
    let Ok(dirs) = std::fs::read_dir(sys_root.join("class/hwmon")) else {
        return Vec::new();
    };
    let mut rpm: Vec<u64> = dirs
        .flatten()
        .flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten())
        .filter(|f| {
            let n = f.file_name().to_string_lossy().into_owned();
            n.starts_with("fan") && n.ends_with("_input")
        })
        .filter_map(|f| std::fs::read_to_string(f.path()).ok()?.trim().parse().ok())
        .filter(|r| *r > 0)
        .collect();
    rpm.sort_unstable();
    rpm.into_iter()
        .map(|r| Sensor {
            label: "Ventilo".into(),
            value: format!("{} tr/min", group_digits(r)),
        })
        .collect()
}

/// Compteur d'énergie RAPL du paquet processeur (µJ), si lisible.
pub fn read_rapl(sys_root: &Path) -> Option<u64> {
    std::fs::read_to_string(sys_root.join("class/powercap/intel-rapl:0/energy_uj"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Puissance moyenne entre deux relevés RAPL (le compteur peut repartir
/// de zéro : on ignore alors l'intervalle).
pub fn rapl_watts(prev_uj: u64, now_uj: u64, secs: f64) -> Option<f64> {
    (now_uj >= prev_uj && secs > 0.05).then(|| (now_uj - prev_uj) as f64 / 1e6 / secs)
}

pub fn percent(used: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        used as f64 * 100.0 / total as f64
    }
}

/// Taille lisible en français : « 13,1 Go », « 1,8 To », « 512 Mo ».
pub fn fmt_bytes(b: u64) -> String {
    const UNITS: &[&str] = &["o", "Ko", "Mo", "Go", "To", "Po"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 || v >= 100.0 {
        format!("{v:.0} {}", UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i]).replace('.', ",")
    }
}

/// Débit lisible : « 1,2 Mo/s ».
pub fn fmt_rate(b: u64) -> String {
    format!("{}/s", fmt_bytes(b))
}

/// Durée de fonctionnement : « 12 j 4 h », « 3 h 12 min », « 5 min ».
pub fn fmt_uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    match (d, h) {
        (0, 0) => format!("{m} min"),
        (0, _) => format!("{h} h {m} min"),
        _ => format!("{d} j {h} h"),
    }
}

/// Charge moyenne : « 0,42  0,38  0,35 ».
pub fn fmt_load(load: [f64; 3]) -> String {
    load.iter()
        .map(|l| format!("{l:.2}").replace('.', ","))
        .collect::<Vec<_>>()
        .join("  ")
}

fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests;
