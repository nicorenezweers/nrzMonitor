//! Grafikkarten: Stammdaten als Momentaufnahme `gpu.list` (Werte stehen in den Diagrammen `gpu.*`).

use serde::{Deserialize, Serialize};

pub mod snap {
    pub const LIST: &str = "gpu.list";
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuInfo {
    /// Instanz der Diagramme (`gpu0` …).
    pub id: String,
    pub name: String,
    /// `NVIDIA`, `AMD`, `Intel` …
    pub vendor: String,
    pub driver: String,
    /// PCI-Adresse.
    pub pci: String,
    /// Grafikspeicher in Bytes (0 = unbekannt).
    pub vram_total: u64,
    /// Leistungsgrenze in Watt.
    pub power_limit: Option<f64>,
}
