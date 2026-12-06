//! Grafikkarten: AMD und Intel über `/sys/class/drm` (amdgpu: Auslastung, VRAM, Temperatur, Leistung,
//! Takt, Lüfter; Intel: Takt), NVIDIA über `nvidia-smi` (falls im Container vorhanden). Je Karte eine
//! Instanz `gpuN` der Diagramme `gpu.*`; die Stammdaten gehen als Momentaufnahme `gpu.list` raus.

use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use shared::{
    catalog::gpu::*,
    gpu::{GpuInfo, snap},
};

use super::{Collector, Tick, system::read};
use crate::{
    core::Core,
    registry::{ChartDef, ChartHandle},
    util::{Walk, round},
};

const NAN: f64 = f64::NAN;

/// Alle Werte einer Karte in einem Takt (`NAN` = unbekannt).
#[derive(Debug, Clone, Copy)]
struct Sample {
    load: [f64; 4],
    mem_used: f64,
    mem_total: f64,
    temp: [f64; 3],
    power: f64,
    limit: f64,
    clock: [f64; 2],
    fan: f64,
}

impl Default for Sample {
    fn default() -> Self {
        Self { load: [NAN; 4], mem_used: NAN, mem_total: NAN, temp: [NAN; 3], power: NAN, limit: NAN, clock: [NAN; 2], fan: NAN }
    }
}

struct DemoState {
    load: Walk,
    enc: Walk,
    mem: Walk,
    temp: Walk,
    power: Walk,
    clock: Walk,
    total: f64,
    limit: f64,
}

enum Src {
    Sysfs { card: PathBuf, device: PathBuf, hwmon: Option<PathBuf> },
    Nvidia(u32),
    Nvml(usize),
    Demo(Box<DemoState>),
}

struct Charts {
    load: Option<ChartHandle>,
    mem: Option<ChartHandle>,
    temp: Option<ChartHandle>,
    power: Option<ChartHandle>,
    clock: Option<ChartHandle>,
    fan: Option<ChartHandle>,
}

struct Dev {
    info: GpuInfo,
    src: Src,
    charts: Charts,
}

struct Gpu {
    devs: Vec<Dev>,
    infos: Vec<GpuInfo>,
    nvml: Option<super::nvml::Nvml>,
}

pub fn start(core: &Core) {
    let mut nvml = None;
    let devs = if core.cfg.demo {
        demo_devs(core)
    } else {
        super::nvml::make_nodes(core);
        nvml = super::nvml::Nvml::open(core);
        discover(core, nvml.as_ref())
    };
    if devs.is_empty() {
        return;
    }
    let infos = devs.iter().map(|d| d.info.clone()).collect();
    super::spawn(core, Gpu { devs, infos, nvml });
}

fn charts(core: &Core, id: &str, has: [bool; 6]) -> Charts {
    let mk = |on: bool, t: &shared::catalog::Tpl| on.then(|| core.chart(ChartDef::tpl(t).instance(id)));
    Charts {
        load: mk(has[0], &GPU_LOAD),
        mem: mk(has[1], &GPU_MEMORY),
        temp: mk(has[2], &GPU_TEMP),
        power: mk(has[3], &GPU_POWER),
        clock: mk(has[4], &GPU_CLOCK),
        fan: mk(has[5], &GPU_FAN),
    }
}

fn hwmon_of(device: &std::path::Path) -> Option<PathBuf> {
    let mut names = read::dir(&device.join("hwmon"));
    names.sort();
    names.into_iter().next().map(|n| device.join("hwmon").join(n))
}

fn discover(core: &Core, nvml: Option<&super::nvml::Nvml>) -> Vec<Dev> {
    let mut devs = Vec::new();
    let mut nvidia_smi = if nvml.is_some() { Vec::new() } else { nvidia_list() };
    let has_smi = !nvidia_smi.is_empty() || nvml.is_some();
    let drm = core.cfg.sys.join("class/drm");
    let mut cards: Vec<String> =
        read::dir(&drm).into_iter().filter(|n| n.starts_with("card") && n[4..].chars().all(|c| c.is_ascii_digit())).collect();
    cards.sort_by(|a, b| read::natural(a, b));
    for c in cards {
        let card = drm.join(&c);
        let device = card.join("device");
        let vendor_id = read::text(device.join("vendor")).unwrap_or_default();
        let vendor = match vendor_id.as_str() {
            "0x10de" => "NVIDIA",
            "0x1002" => "AMD",
            "0x8086" => "Intel",
            _ => "GPU",
        };
        if vendor == "NVIDIA" && has_smi {
            continue; // kommt über nvidia-smi
        }
        let hwmon = hwmon_of(&device);
        let pci = read::text(device.join("uevent"))
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("PCI_SLOT_NAME=").map(str::to_string)))
            .unwrap_or_default();
        let dev_id = read::text(device.join("device")).unwrap_or_default();
        let nv_model = (vendor == "NVIDIA")
            .then(|| read::text(core.cfg.proc.join("driver/nvidia/gpus").join(pci.to_lowercase()).join("information")))
            .flatten()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("Model:").map(|m| m.trim().to_string())));
        let name = nv_model.or_else(|| read::text(device.join("product_name"))
            .filter(|n| !n.is_empty()))
            .unwrap_or_else(|| format!("{vendor} Grafik {dev_id}").trim().to_string());
        let driver = read::link_name(&device.join("driver")).unwrap_or_default();
        let vram_total = read::int(device.join("mem_info_vram_total")).unwrap_or(0).max(0) as u64;
        let hw = |f: &str| hwmon.as_ref().is_some_and(|h| h.join(f).exists());
        let intel_clock = card.join("gt_cur_freq_mhz").exists();
        let has = [
            device.join("gpu_busy_percent").exists(),
            vram_total > 0,
            hw("temp1_input"),
            hw("power1_average") || hw("power1_input"),
            hw("freq1_input") || intel_clock,
            hw("pwm1") || hw("fan1_input"),
        ];
        if !has.iter().any(|h| *h) && vendor == "GPU" {
            continue; // kein brauchbarer Wert (z. B. virtuelle Grafik)
        }
        let id = format!("gpu{}", devs.len());
        let limit = hwmon.as_ref().and_then(|h| read::int(h.join("power1_cap"))).map(|v| v as f64 / 1e6);
        devs.push(Dev {
            info: GpuInfo { id: id.clone(), name, vendor: vendor.into(), driver, pci, vram_total, power_limit: limit },
            charts: charts(core, &id, has),
            src: Src::Sysfs { card, device, hwmon },
        });
    }
    if let Some(nv) = nvml {
        for i in 0..nv.len() {
            let c = nv.card(i);
            let id = format!("gpu{}", devs.len());
            devs.push(Dev {
                charts: charts(core, &id, [true; 6]),
                info: GpuInfo { id, name: c.name, vendor: "NVIDIA".into(), driver: format!("nvidia {}", nv.driver), pci: c.pci, vram_total: c.vram_total, power_limit: c.power_limit },
                src: Src::Nvml(i),
            });
        }
    }
    for n in nvidia_smi.drain(..) {
        let id = format!("gpu{}", devs.len());
        devs.push(Dev { charts: charts(core, &id, [true; 6]), info: GpuInfo { id, ..n.1 }, src: Src::Nvidia(n.0) });
    }
    devs
}

/// `nvidia-smi` mit Zeitlimit; Ausgabe ohne Kopfzeile.
fn smi(query: &str) -> Option<String> {
    let mut child = Command::new("nvidia-smi")
        .args([&format!("--query-gpu={query}"), "--format=csv,noheader,nounits"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait().ok()? {
            Some(s) if s.success() => break,
            Some(_) => return None,
            None if start.elapsed() > Duration::from_secs(4) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    Some(out)
}

fn num(s: &str) -> f64 {
    s.trim().parse().unwrap_or(NAN)
}

fn nvidia_list() -> Vec<(u32, GpuInfo)> {
    let Some(out) = smi("index,name,driver_version,pci.bus_id,memory.total,power.limit") else { return Vec::new() };
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').map(str::trim).collect();
            if f.len() < 6 {
                return None;
            }
            let mib = num(f[4]);
            Some((
                f[0].parse().ok()?,
                GpuInfo {
                    id: String::new(),
                    name: f[1].into(),
                    vendor: "NVIDIA".into(),
                    driver: format!("nvidia {}", f[2]),
                    pci: f[3].to_lowercase(),
                    vram_total: if mib.is_finite() { (mib * 1048576.0) as u64 } else { 0 },
                    power_limit: Some(num(f[5])).filter(|v| v.is_finite()),
                },
            ))
        })
        .collect()
}

fn nvidia_samples() -> Vec<(u32, Sample)> {
    let q = "index,utilization.gpu,utilization.memory,utilization.encoder,utilization.decoder,memory.used,memory.total,temperature.gpu,temperature.memory,power.draw,power.limit,clocks.sm,clocks.mem,fan.speed";
    let Some(out) = smi(q) else { return Vec::new() };
    out.lines()
        .filter_map(|l| {
            let f: Vec<f64> = l.split(',').map(num).collect();
            if f.len() < 14 {
                return None;
            }
            let mib = 1048576.0;
            Some((
                f[0] as u32,
                Sample {
                    load: [f[1], f[2], f[3], f[4]],
                    mem_used: f[5] * mib,
                    mem_total: f[6] * mib,
                    temp: [f[7], NAN, f[8]],
                    power: f[9],
                    limit: f[10],
                    clock: [f[11], f[12]],
                    fan: f[13],
                },
            ))
        })
        .collect()
}

fn sysfs_sample(card: &std::path::Path, device: &std::path::Path, hwmon: Option<&PathBuf>) -> Sample {
    let mut s = Sample::default();
    let f = |p: PathBuf, div: f64| read::int(p).map_or(NAN, |v| v as f64 / div);
    s.load[0] = f(device.join("gpu_busy_percent"), 1.0);
    s.mem_used = f(device.join("mem_info_vram_used"), 1.0);
    s.mem_total = f(device.join("mem_info_vram_total"), 1.0);
    if let Some(h) = hwmon {
        s.temp = [f(h.join("temp1_input"), 1000.0), f(h.join("temp2_input"), 1000.0), f(h.join("temp3_input"), 1000.0)];
        let p = f(h.join("power1_average"), 1e6);
        s.power = if p.is_finite() { p } else { f(h.join("power1_input"), 1e6) };
        s.limit = f(h.join("power1_cap"), 1e6);
        s.clock = [f(h.join("freq1_input"), 1e6), f(h.join("freq2_input"), 1e6)];
        let pwm = f(h.join("pwm1"), 1.0);
        let max = f(h.join("pwm1_max"), 1.0);
        s.fan = if pwm.is_finite() { pwm / if max.is_finite() && max > 0.0 { max } else { 255.0 } * 100.0 } else { NAN };
    }
    if !s.clock[0].is_finite() {
        s.clock[0] = f(card.join("gt_cur_freq_mhz"), 1.0);
    }
    s
}

fn demo_devs(core: &Core) -> Vec<Dev> {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let defs = [
        ("NVIDIA GeForce RTX 3060", "NVIDIA", "nvidia 560.35", "0000:01:00.0", 12.0, 170.0),
        ("AMD Radeon RX 6600", "AMD", "amdgpu", "0000:03:00.0", 8.0, 132.0),
    ];
    defs.iter()
        .enumerate()
        .map(|(i, (name, vendor, driver, pci, gib, limit))| {
            let id = format!("gpu{i}");
            Dev {
                charts: charts(core, &id, [true; 6]),
                info: GpuInfo {
                    id,
                    name: (*name).into(),
                    vendor: (*vendor).into(),
                    driver: (*driver).into(),
                    pci: (*pci).into(),
                    vram_total: (gib * GIB) as u64,
                    power_limit: Some(*limit),
                },
                src: Src::Demo(Box::new(DemoState {
                    load: Walk::new(35.0, 0.0, 100.0, 9.0),
                    enc: Walk::new(5.0, 0.0, 60.0, 4.0),
                    mem: Walk::new(gib * GIB * 0.4, gib * GIB * 0.1, gib * GIB * 0.9, 0.05 * GIB),
                    temp: Walk::new(58.0, 35.0, 85.0, 0.8),
                    power: Walk::new(limit * 0.5, 15.0, *limit, 6.0),
                    clock: Walk::new(1500.0, 300.0, 1900.0, 80.0),
                    total: gib * GIB,
                    limit: *limit,
                })),
            }
        })
        .collect()
}

impl Collector for Gpu {
    fn name(&self) -> &'static str {
        "gpu"
    }

    fn collect(&mut self, t: &mut Tick<'_>) -> anyhow::Result<()> {
        if t.due(10) {
            t.core.snapshot(snap::LIST, &self.infos);
        }
        if !t.due(2) {
            return Ok(());
        }
        let smi_samples = if self.devs.iter().any(|d| matches!(d.src, Src::Nvidia(_))) { nvidia_samples() } else { Vec::new() };
        for dev in &mut self.devs {
            let s = match &mut dev.src {
                Src::Sysfs { card, device, hwmon } => sysfs_sample(card, device, hwmon.as_ref()),
                Src::Nvml(i) => match &self.nvml {
                    Some(nv) => {
                        let r = nv.read(*i);
                        Sample { load: r.load, mem_used: r.mem_used, mem_total: r.mem_total, temp: [r.temp, NAN, NAN], power: r.power, limit: r.limit, clock: r.clock, fan: r.fan }
                    }
                    None => Sample::default(),
                },
                Src::Nvidia(i) => smi_samples.iter().find(|(n, _)| n == i).map(|x| x.1).unwrap_or_default(),
                Src::Demo(d) => {
                    let used = d.mem.next();
                    let load = d.load.next();
                    let p = d.power.next();
                    Sample {
                        load: [load, (load * 0.6).min(100.0), d.enc.next(), 0.0],
                        mem_used: used,
                        mem_total: d.total,
                        temp: [d.temp.next(), d.temp.next() + 9.0, d.temp.next() + 4.0],
                        power: p,
                        limit: d.limit,
                        clock: [d.clock.next(), 7000.0],
                        fan: (load * 0.7 + 20.0).min(100.0),
                    }
                }
            };
            let c = &dev.charts;
            let r = |v: f64, n: u32| if v.is_finite() { round(v, n) } else { NAN };
            if let Some(h) = &c.load {
                t.put(h, &[r(s.load[0], 2), r(s.load[1], 2), r(s.load[2], 2), r(s.load[3], 2)]);
            }
            if let Some(h) = &c.mem {
                let free = if s.mem_total.is_finite() && s.mem_used.is_finite() { (s.mem_total - s.mem_used).max(0.0) } else { NAN };
                t.put(h, &[r(s.mem_used, 0), r(free, 0)]);
            }
            if let Some(h) = &c.temp {
                t.put(h, &[r(s.temp[0], 1), r(s.temp[1], 1), r(s.temp[2], 1)]);
            }
            if let Some(h) = &c.power {
                t.put(h, &[r(s.power, 1), r(s.limit, 1)]);
            }
            if let Some(h) = &c.clock {
                t.put(h, &[r(s.clock[0], 0), r(s.clock[1], 0)]);
            }
            if let Some(h) = &c.fan {
                t.put(h, &[r(s.fan, 0)]);
            }
        }
        Ok(())
    }
}
