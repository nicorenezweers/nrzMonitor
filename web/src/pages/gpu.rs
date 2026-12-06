//! Grafikkarten: je Karte Kennzahlen (Auslastung, Speicher, Temperatur, Leistung, Takt, Lüfter) und Verläufe.

use dioxus::prelude::*;
use shared::{
    catalog::gpu::*,
    gpu::{GpuInfo, snap},
    model::Unit,
};

use super::system::common::{Charts, GroupTitle, KpiRow, dim, use_dims};
use crate::{
    components::{
        ui::app_shell::{EmptyState, LoadingState, PageContainer, PageHeader, PageWidth},
        widgets::{Meter, StatTile, show},
    },
    live::use_snap,
};

#[component]
pub fn Gpu() -> Element {
    let list = use_snap::<Vec<GpuInfo>>(snap::LIST);
    let description = "Auslastung, Grafikspeicher, Temperatur, Leistung, Takt und Lüfter";
    rsx! {
        PageContainer { width: PageWidth::Full,
            PageHeader { title: "Grafikkarten", description }
            match list() {
                None => rsx! { LoadingState {} },
                Some(l) if l.is_empty() => rsx! {
                    EmptyState {
                        title: "Keine Grafikkarte gefunden",
                        description: "Unterstützt: AMD und Intel über /sys/class/drm, NVIDIA über nvidia-smi.",
                        icon: rsx! { icons::Cpu {} },
                    }
                },
                Some(l) => rsx! {
                    div { class: "grid gap-10",
                        for g in l {
                            GpuSection { key: "{g.id}", info: g }
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn GpuSection(info: GpuInfo) -> Element {
    let id = info.id.clone();
    let load = use_dims(&GPU_LOAD.chart_id(Some(&id)));
    let mem = use_dims(&GPU_MEMORY.chart_id(Some(&id)));
    let temp = use_dims(&GPU_TEMP.chart_id(Some(&id)));
    let power = use_dims(&GPU_POWER.chart_id(Some(&id)));
    let clock = use_dims(&GPU_CLOCK.chart_id(Some(&id)));
    let fan = use_dims(&GPU_FAN.chart_id(Some(&id)));

    let (l, m, t, p, c, f) = (load.read(), mem.read(), temp.read(), power.read(), clock.read(), fan.read());
    let used = dim(&m, "used");
    let free = dim(&m, "free");
    let total = match (used, free) {
        (Some(u), Some(fr)) => Some(u + fr),
        _ => (info.vram_total > 0).then_some(info.vram_total as f64),
    };
    let mem_pct = used.zip(total).filter(|(_, t)| *t > 0.0).map(|(u, t)| u / t * 100.0);
    let core = dim(&l, "core");
    let draw = dim(&p, "draw");
    let limit = dim(&p, "limit").or(info.power_limit);
    let pw_pct = draw.zip(limit).filter(|(_, l)| *l > 0.0).map(|(d, l)| d / l * 100.0);
    let sub = [info.vendor.as_str(), info.driver.as_str(), info.pci.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · ");
    let ids = |tpls: &[&shared::catalog::Tpl]| tpls.iter().map(|t| t.chart_id(Some(&id))).collect::<Vec<_>>();

    rsx! {
        div { class: "grid gap-6",
            div { class: "flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1",
                h2 { class: "text-lg font-semibold", "{info.name}" }
                span { class: "text-sm text-muted-foreground", "{sub}" }
            }
            KpiRow {
                StatTile { label: "Auslastung", value: show(Unit::Percent, core), hint: "GPU",
                    Meter { value: core.unwrap_or(0.0) }
                }
                StatTile {
                    label: "Grafikspeicher",
                    value: show(Unit::Percent, mem_pct),
                    hint: format!("{} von {}", show(Unit::Bytes, used), show(Unit::Bytes, total)),
                    Meter { value: mem_pct.unwrap_or(0.0) }
                }
                StatTile {
                    label: "Temperatur",
                    value: show(Unit::Celsius, dim(&t, "edge")),
                    hint: format!("Hotspot {} · Speicher {}", show(Unit::Celsius, dim(&t, "hotspot")), show(Unit::Celsius, dim(&t, "mem"))),
                }
                StatTile {
                    label: "Leistung",
                    value: show(Unit::Watts, draw),
                    hint: format!("Limit {}", show(Unit::Watts, limit)),
                    Meter { value: pw_pct.unwrap_or(0.0) }
                }
                StatTile {
                    label: "Takt",
                    value: show(Unit::Mhz, dim(&c, "core")),
                    hint: format!("Speicher {}", show(Unit::Mhz, dim(&c, "mem"))),
                }
                StatTile {
                    label: "Lüfter",
                    value: show(Unit::Percent, dim(&f, "fan")),
                    hint: format!("Encoder {} · Decoder {}", show(Unit::Percent, dim(&l, "enc")), show(Unit::Percent, dim(&l, "dec"))),
                }
            }
            div { class: "grid gap-3",
                GroupTitle { title: "Verläufe" }
                Charts { ids: ids(&[&GPU_LOAD, &GPU_MEMORY, &GPU_TEMP, &GPU_POWER, &GPU_CLOCK, &GPU_FAN]) }
            }
        }
    }
}
