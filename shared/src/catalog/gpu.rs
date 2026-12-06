//! Vorlagen der Grafikkarten (je Karte eine Instanz `gpu0`, `gpu1` …).

use super::{Tpl, d};
use crate::model::{ChartKind::*, Unit::*};

pub const GPU_LOAD: Tpl = Tpl::new(
    "gpu.load", "gpu", "Auslastung", Percent, Line,
    &[d("core", "GPU"), d("mem", "Speichercontroller"), d("enc", "Encoder"), d("dec", "Decoder")], 100,
).per("gpu");
pub const GPU_MEMORY: Tpl = Tpl::new(
    "gpu.memory", "gpu", "Grafikspeicher", Bytes, Stacked,
    &[d("used", "Belegt"), d("free", "Frei")], 110,
).per("gpu");
pub const GPU_TEMP: Tpl = Tpl::new(
    "gpu.temp", "gpu", "Temperatur", Celsius, Line,
    &[d("edge", "GPU"), d("hotspot", "Hotspot"), d("mem", "Speicher")], 120,
).per("gpu").every(2);
pub const GPU_POWER: Tpl = Tpl::new(
    "gpu.power", "gpu", "Leistungsaufnahme", Watts, Line,
    &[d("draw", "Leistung"), d("limit", "Limit")], 130,
).per("gpu").every(2);
pub const GPU_CLOCK: Tpl = Tpl::new(
    "gpu.clock", "gpu", "Takt", Mhz, Line,
    &[d("core", "GPU"), d("mem", "Speicher")], 140,
).per("gpu");
pub const GPU_FAN: Tpl = Tpl::new(
    "gpu.fan", "gpu", "Lüfter", Percent, Line, &[d("fan", "Lüfter")], 150,
).per("gpu").every(2);

pub const ALL: &[Tpl] = &[GPU_LOAD, GPU_MEMORY, GPU_TEMP, GPU_POWER, GPU_CLOCK, GPU_FAN];
