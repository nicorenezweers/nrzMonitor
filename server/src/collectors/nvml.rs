//! NVIDIA ohne `nvidia-smi`: die Treiberbibliothek NVML (`libnvidia-ml.so.1`) wird zur Laufzeit aus dem
//! Host-Dateisystem geladen (`/host/root/usr/lib/…`). Im Container fehlen dafür nur die Geräte-
//! knoten `/dev/nvidia*`; [`make_nodes`] legt sie an (Rechte dafür stehen in `docker-compose.yml`).

use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_ulonglong, c_void},
    path::{Path, PathBuf},
};

use crate::core::Core;

type Handle = *mut c_void;

#[repr(C)]
#[derive(Default)]
struct Pci {
    legacy: [u8; 16],
    domain: c_uint,
    bus: c_uint,
    device: c_uint,
    pci_device_id: c_uint,
    sub: c_uint,
    bus_id: [u8; 32],
}
#[repr(C)]
#[derive(Default)]
struct Util {
    gpu: c_uint,
    memory: c_uint,
}
#[repr(C)]
#[derive(Default)]
struct Mem {
    total: c_ulonglong,
    free: c_ulonglong,
    used: c_ulonglong,
}

type FnInit = unsafe extern "C" fn() -> c_int;
type FnCount = unsafe extern "C" fn(*mut c_uint) -> c_int;
type FnByIndex = unsafe extern "C" fn(c_uint, *mut Handle) -> c_int;
type FnStr = unsafe extern "C" fn(Handle, *mut c_char, c_uint) -> c_int;
type FnSys = unsafe extern "C" fn(*mut c_char, c_uint) -> c_int;
type FnU32 = unsafe extern "C" fn(Handle, *mut c_uint) -> c_int;
type FnTemp = unsafe extern "C" fn(Handle, c_uint, *mut c_uint) -> c_int;
type FnClock = unsafe extern "C" fn(Handle, c_uint, *mut c_uint) -> c_int;
type FnPair = unsafe extern "C" fn(Handle, *mut c_uint, *mut c_uint) -> c_int;
type FnPci = unsafe extern "C" fn(Handle, *mut Pci) -> c_int;
type FnUtil = unsafe extern "C" fn(Handle, *mut Util) -> c_int;
type FnMem = unsafe extern "C" fn(Handle, *mut Mem) -> c_int;

/// Geladene Bibliothek mit den benötigten Funktionen und den Karten.
pub struct Nvml {
    name: FnStr,
    pci: FnPci,
    util: FnUtil,
    mem: FnMem,
    temp: FnTemp,
    power: FnU32,
    limit: FnU32,
    clock: FnClock,
    fan: FnU32,
    enc: FnPair,
    dec: FnPair,
    pub driver: String,
    handles: Vec<Handle>,
}

// Die Zeiger gehören dem Treiber und werden nur vom Sammler-Thread benutzt.
unsafe impl Send for Nvml {}

/// Stammdaten einer Karte.
pub struct Card {
    pub name: String,
    pub pci: String,
    pub vram_total: u64,
    pub power_limit: Option<f64>,
}

/// Messwerte (`NaN` = nicht unterstützt).
pub struct Reading {
    pub load: [f64; 4],
    pub mem_used: f64,
    pub mem_total: f64,
    pub temp: f64,
    pub power: f64,
    pub limit: f64,
    pub clock: [f64; 2],
    pub fan: f64,
}

fn find_lib(root: &Path) -> Option<PathBuf> {
    let dirs = [
        "usr/lib/x86_64-linux-gnu", "usr/lib/aarch64-linux-gnu", "usr/lib64", "usr/lib", "lib/x86_64-linux-gnu", "lib64",
        "usr/lib/wsl/lib", "run/nvidia/driver/usr/lib/x86_64-linux-gnu",
    ];
    for d in dirs {
        let dir = root.join(d);
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut names: Vec<String> =
            rd.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.starts_with("libnvidia-ml.so.")).collect();
        names.sort_by_key(|n| std::cmp::Reverse(n.len())); // `….so.570.86.16` vor `….so.1`
        if let Some(n) = names.into_iter().next() {
            return Some(dir.join(n));
        }
    }
    None
}

impl Nvml {
    /// Bibliothek laden und Karten zählen; `None`, wenn es keine gibt.
    pub fn open(core: &Core) -> Option<Self> {
        let path = find_lib(&core.cfg.root)?;
        let c = CString::new(path.to_str()?).ok()?;
        // SAFETY: dlopen/dlsym auf eine Treiberbibliothek; Typen entsprechen der NVML-Schnittstelle.
        unsafe {
            let lib = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if lib.is_null() {
                tracing::warn!("NVML: {} nicht ladbar: {}", path.display(), dl_error());
                return None;
            }
            macro_rules! sym {
                ($t:ty, $($n:literal),+) => {{
                    let mut p = std::ptr::null_mut();
                    for n in [$($n),+] {
                        let n = CString::new(n).ok()?;
                        p = libc::dlsym(lib, n.as_ptr());
                        if !p.is_null() { break; }
                    }
                    if p.is_null() { return None; }
                    std::mem::transmute::<*mut c_void, $t>(p)
                }};
            }
            let init: FnInit = sym!(FnInit, "nvmlInit_v2", "nvmlInit");
            let count: FnCount = sym!(FnCount, "nvmlDeviceGetCount_v2", "nvmlDeviceGetCount");
            let by_index: FnByIndex = sym!(FnByIndex, "nvmlDeviceGetHandleByIndex_v2", "nvmlDeviceGetHandleByIndex");
            let sys_driver: FnSys = sym!(FnSys, "nvmlSystemGetDriverVersion");
            let mut n = Self {
                name: sym!(FnStr, "nvmlDeviceGetName"),
                pci: sym!(FnPci, "nvmlDeviceGetPciInfo_v3", "nvmlDeviceGetPciInfo_v2", "nvmlDeviceGetPciInfo"),
                util: sym!(FnUtil, "nvmlDeviceGetUtilizationRates"),
                mem: sym!(FnMem, "nvmlDeviceGetMemoryInfo"),
                temp: sym!(FnTemp, "nvmlDeviceGetTemperature"),
                power: sym!(FnU32, "nvmlDeviceGetPowerUsage"),
                limit: sym!(FnU32, "nvmlDeviceGetPowerManagementLimit"),
                clock: sym!(FnClock, "nvmlDeviceGetClockInfo"),
                fan: sym!(FnU32, "nvmlDeviceGetFanSpeed"),
                enc: sym!(FnPair, "nvmlDeviceGetEncoderUtilization"),
                dec: sym!(FnPair, "nvmlDeviceGetDecoderUtilization"),
                driver: String::new(),
                handles: Vec::new(),
            };
            let rc = init();
            if rc != 0 {
                tracing::warn!("NVML: nvmlInit fehlgeschlagen (Code {rc}) – fehlen /dev/nvidia*?");
                return None;
            }
            let mut buf = [0 as c_char; 96];
            if sys_driver(buf.as_mut_ptr(), 96) == 0 {
                n.driver = CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned();
            }
            let mut cnt = 0;
            if count(&mut cnt) != 0 {
                return None;
            }
            for i in 0..cnt {
                let mut h = std::ptr::null_mut();
                if by_index(i, &mut h) == 0 {
                    n.handles.push(h);
                }
            }
            if n.handles.is_empty() { None } else { Some(n) }
        }
    }

    pub fn len(&self) -> usize {
        self.handles.len()
    }

    pub fn card(&self, i: usize) -> Card {
        let h = self.handles[i];
        // SAFETY: gültiges Handle, Puffer ausreichend gross.
        unsafe {
            let mut buf = [0 as c_char; 96];
            let name = if (self.name)(h, buf.as_mut_ptr(), 96) == 0 {
                CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
            } else {
                "NVIDIA GPU".into()
            };
            let mut p = Pci::default();
            let pci = if (self.pci)(h, &mut p) == 0 {
                let end = p.bus_id.iter().position(|b| *b == 0).unwrap_or(p.bus_id.len());
                String::from_utf8_lossy(&p.bus_id[..end]).to_lowercase()
            } else {
                String::new()
            };
            let mut m = Mem::default();
            let vram_total = if (self.mem)(h, &mut m) == 0 { m.total } else { 0 };
            let mut l = 0;
            let power_limit = ((self.limit)(h, &mut l) == 0).then(|| f64::from(l) / 1000.0);
            Card { name, pci, vram_total, power_limit }
        }
    }

    pub fn read(&self, i: usize) -> Reading {
        let h = self.handles[i];
        let nan = f64::NAN;
        // SAFETY: gültiges Handle, Zielwerte sind lokale Variablen.
        unsafe {
            let (mut u, mut m, mut v, mut per) = (Util::default(), Mem::default(), 0u32, 0u32);
            let ok_u = (self.util)(h, &mut u) == 0;
            let ok_m = (self.mem)(h, &mut m) == 0;
            let mut get = |f: &dyn Fn(&mut c_uint) -> c_int| {
                v = 0;
                if f(&mut v) == 0 { f64::from(v) } else { nan }
            };
            let temp = get(&|x| (self.temp)(h, 0, x));
            let power = get(&|x| (self.power)(h, x)) / 1000.0;
            let limit = get(&|x| (self.limit)(h, x)) / 1000.0;
            let core = get(&|x| (self.clock)(h, 0, x));
            let mem_clock = get(&|x| (self.clock)(h, 2, x));
            let fan = get(&|x| (self.fan)(h, x));
            let enc = if (self.enc)(h, &mut v, &mut per) == 0 { f64::from(v) } else { nan };
            let dec = if (self.dec)(h, &mut v, &mut per) == 0 { f64::from(v) } else { nan };
            Reading {
                load: [if ok_u { f64::from(u.gpu) } else { nan }, if ok_u { f64::from(u.memory) } else { nan }, enc, dec],
                mem_used: if ok_m { m.used as f64 } else { nan },
                mem_total: if ok_m { m.total as f64 } else { nan },
                temp,
                power,
                limit,
                clock: [core, mem_clock],
                fan,
            }
        }
    }
}

unsafe fn dl_error() -> String {
    // SAFETY: dlerror liefert einen C-Text oder null.
    unsafe {
        let e = libc::dlerror();
        if e.is_null() { String::new() } else { CStr::from_ptr(e).to_string_lossy().into_owned() }
    }
}

/// Fehlende Gerätedateien `/dev/nvidiactl` und `/dev/nvidiaN` anlegen (Major 195), wenn der Host eine
/// NVIDIA-Karte hat (`<proc>/driver/nvidia/gpus`). Braucht `CAP_MKNOD`; Fehler sind harmlos.
pub fn make_nodes(core: &Core) {
    let gpus = core.cfg.proc.join("driver/nvidia/gpus");
    let Ok(rd) = std::fs::read_dir(&gpus) else { return };
    let mut nodes = vec![("/dev/nvidiactl".to_string(), 255u32)];
    for e in rd.flatten() {
        let info = std::fs::read_to_string(e.path().join("information")).unwrap_or_default();
        let minor = info.lines().find_map(|l| l.strip_prefix("Device Minor:")).and_then(|v| v.trim().parse::<u32>().ok());
        if let Some(m) = minor {
            nodes.push((format!("/dev/nvidia{m}"), m));
        }
    }
    for (path, minor) in nodes {
        if Path::new(&path).exists() {
            continue;
        }
        let Ok(c) = CString::new(path.as_str()) else { continue };
        // SAFETY: mknod mit gültigem Pfad.
        let rc = unsafe { libc::mknod(c.as_ptr(), libc::S_IFCHR | 0o666, libc::makedev(195, minor as _)) };
        if rc != 0 {
            tracing::warn!("NVIDIA: {path} nicht anlegbar: {}", std::io::Error::last_os_error());
        }
    }
}
