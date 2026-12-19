//! Hardware, Vulkan Compute GPUs, and Local Benchmark page.
//!
//! Replaces the obsolete v1.5 Windows CUDA 1.24 GiB DLL installer with native Vulkan
//! Compute acceleration via `whisper.cpp`, covering NVIDIA, AMD, and Intel GPUs using
//! the standard video driver.

use gpui::{
    Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};
use voztra_protocol::{Device, DeviceKind, GpuMetrics, ModelAction, ModelState, Observation};
use voztra_telemetry::requirements::{REFERENCE_DATE, cpu_source, detect_cpu};

use crate::components::resource_bar::{
    ResourceBarProps, format_bytes_gib, format_bytes_short, render_resource_bar,
};
use crate::pages::page_card;
use crate::shell::VoztraApp;
use crate::state::{AppState, PageId, ToastKind};
use crate::theme::{VoztraTheme, layout};

/// Returns all detected Vulkan/GPU compute devices from `devices`.
pub fn detected_gpu_devices(devices: &[Device]) -> Vec<&Device> {
    devices
        .iter()
        .filter(|d| {
            d.kind == DeviceKind::Gpu
                || d.id.starts_with("vulkan:")
                || d.backend
                    .as_deref()
                    .is_some_and(|b| b.eq_ignore_ascii_case("vulkan"))
        })
        .collect()
}

/// Attempts to parse the trailing numeric adapter index from an ID like `"vulkan:0"`.
pub fn parse_vulkan_index(device_id: &str) -> Option<u32> {
    device_id
        .strip_prefix("vulkan:")
        .and_then(|raw| raw.parse::<u32>().ok())
}

/// Formats benchmark speed relative to realtime (e.g. `"4.25×"`).
pub fn format_speed_multiplier(speed: f64) -> String {
    if !speed.is_finite() || speed <= 0.0 {
        "—".to_string()
    } else {
        format!("{speed:.2}×")
    }
}

/// Formats elapsed benchmark seconds cleanly (e.g. `"12.40s"`).
pub fn format_elapsed_seconds(elapsed: f64) -> String {
    if !elapsed.is_finite() || elapsed < 0.0 {
        "—".to_string()
    } else {
        format!("{elapsed:.2}s")
    }
}

/// Renders the Hardware, Vulkan Compute GPUs & Benchmark page.
pub fn render_gpu(
    state: &Entity<AppState>,
    _window: &mut gpui::Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement + use<> {
    let s = state.read(cx);
    let palette = s.palette();
    let cpu_name = if s.snapshot.cpu_name.trim().is_empty() {
        "CPU não identificada".to_string()
    } else {
        s.snapshot.cpu_name.clone()
    };
    let logical_cores = s.snapshot.threads;
    let total_ram = s.snapshot.total_ram;
    let cpu_ref = detect_cpu(&cpu_name);
    let gpu_devices: Vec<Device> = detected_gpu_devices(&s.snapshot.devices)
        .into_iter()
        .cloned()
        .collect();
    let gpu_metrics: Vec<GpuMetrics> = s
        .metrics
        .as_ref()
        .map(|m| m.gpus.clone())
        .unwrap_or_default();
    let observations: Vec<Observation> = s.snapshot.observations.clone();
    let model_loaded = s.snapshot.model_state == ModelState::Loaded;
    let is_local = s.is_local_engine();
    let busy = s.is_busy();
    let bench_running = s.snapshot.operation.as_deref() == Some("benchmark");
    let loaded_label = s
        .snapshot
        .loaded
        .as_ref()
        .map(|o| {
            format!(
                "{} · {} · {}",
                o.model.as_str(),
                o.device,
                o.compute_type.to_uppercase()
            )
        });

    let info_banner = div()
        .w_full()
        .p(px(16.0))
        .rounded(px(layout::RADIUS_XL_PX))
        .bg(palette.accent)
        .border_1()
        .border_color(palette.primary)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.accent_fg)
                        .child("Aceleração nativa via Vulkan Compute"),
                )
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(palette.primary)
                        .text_color(palette.primary_fg)
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child("whisper.cpp"),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.fg)
                .child("O Voztra 2.0 usa Vulkan Compute para acelerar GPUs NVIDIA, AMD e Intel diretamente com o driver padrão de vídeo — sem download de pacotes CUDA de 1,24 GiB e sem exigir ROCm."),
        );

    let cpu_card = render_cpu_card(
        &cpu_name,
        logical_cores,
        total_ram,
        cpu_ref,
        palette,
        state,
        cx,
    );

    let mut gpu_section = div().flex().flex_col().gap(px(12.0)).w_full();
    if gpu_devices.is_empty() {
        gpu_section = gpu_section.child(
            page_card(palette)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.fg)
                        .child("Nenhuma GPU Vulkan detectada"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.muted_fg)
                        .child("A transcrição local continuará funcionando automaticamente pela CPU. Se você possui uma GPU NVIDIA, AMD ou Intel, verifique se o driver gráfico com suporte a Vulkan está atualizado."),
                ),
        );
    } else {
        for dev in &gpu_devices {
            let matching_metrics = parse_vulkan_index(&dev.id)
                .and_then(|idx| gpu_metrics.iter().find(|m| m.index == idx));
            gpu_section = gpu_section.child(render_gpu_device_card(dev, matching_metrics, palette));
        }
    }

    let benchmark_card = render_benchmark_card(
        model_loaded,
        is_local,
        busy,
        bench_running,
        loaded_label,
        &observations,
        palette,
        state,
        cx,
    );

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .w_full()
        .child(info_banner)
        .child(section_title(
            "Dispositivos detectados",
            "CPU principal e adaptadores gráficos Vulkan disponíveis para inferência local.",
            palette,
        ))
        .child(cpu_card)
        .child(gpu_section)
        .child(section_title(
            "Benchmark local & observações",
            "Meça velocidade real (x tempo real) e pico de memória RAM com o modelo carregado.",
            palette,
        ))
        .child(benchmark_card)
}

fn render_cpu_card(
    cpu_name: &str,
    logical_cores: u32,
    total_ram: u64,
    cpu_ref: Option<&'static voztra_telemetry::requirements::CpuReference>,
    palette: VoztraTheme,
    state: &Entity<AppState>,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement + use<> {
    let ref_url = cpu_ref
        .map(|r| r.source_url())
        .unwrap_or_else(|| cpu_source(cpu_name));
    let state_link = state.clone();

    let ref_row = match cpu_ref {
        Some(matched) => div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .text_xs()
                    .text_color(palette.fg)
                    .child(SharedString::from(format!(
                        "Referência Geekbench ({REFERENCE_DATE}): {} · Score multi-core {}",
                        matched.name, matched.score
                    ))),
            )
            .child(source_link_button(
                "gpu-cpu-ref-link",
                "Ver fonte Geekbench ↗",
                palette,
                cx.listener(move |_view, _ev, _window, cx| {
                    let url = ref_url.clone();
                    state_link.update(cx, |s, cx| {
                        if let Err(err) = s.bridge.open_reference(url) {
                            s.push_toast(ToastKind::Error, err);
                        }
                        cx.notify();
                    });
                }),
            )),
        None => div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted_fg)
                    .child(SharedString::from(format!(
                        "CPU não listada na base de referência de 13 CPUs Geekbench ({REFERENCE_DATE})."
                    ))),
            )
            .child(source_link_button(
                "gpu-cpu-ref-link",
                "Abrir base Geekbench ↗",
                palette,
                cx.listener(move |_view, _ev, _window, cx| {
                    let url = ref_url.clone();
                    state_link.update(cx, |s, cx| {
                        if let Err(err) = s.bridge.open_reference(url) {
                            s.push_toast(ToastKind::Error, err);
                        }
                        cx.notify();
                    });
                }),
            )),
    };

    page_card(palette)
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.fg)
                                .child(SharedString::from(cpu_name.to_string())),
                        )
                        .child(badge("CPU", palette.secondary, palette.secondary_fg)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(badge(
                            format!("{logical_cores} threads lógicas"),
                            palette.muted,
                            palette.fg,
                        ))
                        .child(badge(
                            format!("RAM total {}", format_bytes_gib(total_ram)),
                            palette.muted,
                            palette.fg,
                        )),
                ),
        )
        .child(div().h(px(1.0)).w_full().bg(palette.border))
        .child(ref_row)
}

fn render_gpu_device_card(
    device: &Device,
    live_metrics: Option<&GpuMetrics>,
    palette: VoztraTheme,
) -> impl IntoElement {
    let vram_total = live_metrics
        .map(|m| m.total)
        .filter(|&t| t > 0)
        .or(device.vram_total);
    let vram_free = live_metrics
        .filter(|m| m.total > 0)
        .map(|m| m.total.saturating_sub(m.used))
        .or(device.vram_free);

    let mut quants_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child("Quantizações suportadas:"),
        );
    if device.compute_types.is_empty() {
        quants_row = quants_row.child(badge("Padrão do backend", palette.muted, palette.muted_fg));
    } else {
        for qt in &device.compute_types {
            quants_row = quants_row.child(badge(
                qt.to_uppercase(),
                palette.muted,
                palette.fg,
            ));
        }
    }

    let mut card = page_card(palette).child(
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.fg)
                            .child(SharedString::from(device.name.clone())),
                    )
                    .child(badge(
                        device.id.clone(),
                        palette.muted,
                        palette.muted_fg,
                    ))
                    .child(badge(
                        "Vulkan Compute",
                        palette.accent,
                        palette.accent_fg,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(badge(
                        match (vram_free, vram_total) {
                            (Some(free), Some(total)) => format!(
                                "VRAM {} livre / {}",
                                format_bytes_gib(free),
                                format_bytes_gib(total)
                            ),
                            (None, Some(total)) => {
                                format!("VRAM total {}", format_bytes_gib(total))
                            }
                            (Some(free), None) => {
                                format!("VRAM livre {}", format_bytes_gib(free))
                            }
                            (None, None) => "VRAM não reportada".to_string(),
                        },
                        palette.secondary,
                        palette.secondary_fg,
                    )),
            ),
    );

    if let Some(m) = live_metrics
        && m.total > 0
    {
        card = card.child(render_resource_bar(
            ResourceBarProps {
                label: "Uso de VRAM".to_string(),
                summary: format!(
                    "{} / {} · GPU {:.0}%",
                    format_bytes_gib(m.used),
                    format_bytes_gib(m.total),
                    m.usage
                ),
                total: m.total as f64,
                used: m.used as f64,
                app: m.app_used.map(|v| v as f64),
                app_legend: "Voztra".to_string(),
                other_legend: "Sistema / outros".to_string(),
                free_legend: "Livre".to_string(),
                note: if m.app_used.is_none() {
                    Some("Uso de VRAM por processo indisponível neste driver.".to_string())
                } else {
                    None
                },
            },
            palette,
        ));
    }

    card.child(div().h(px(1.0)).w_full().bg(palette.border))
        .child(quants_row)
}

#[allow(clippy::too_many_arguments)]
fn render_benchmark_card(
    model_loaded: bool,
    is_local: bool,
    busy: bool,
    bench_running: bool,
    loaded_label: Option<String>,
    observations: &[Observation],
    palette: VoztraTheme,
    state: &Entity<AppState>,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement + use<> {
    let can_benchmark = is_local && model_loaded && !busy;
    let state_bench = state.clone();
    let state_nav = state.clone();

    let mut header_actions = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0));

    if !model_loaded || !is_local {
        header_actions = header_actions.child(button_div(
            "gpu-go-transcription",
            "Ir para Transcrição",
            palette.secondary,
            palette.secondary_fg,
            palette.border,
            false,
            cx.listener(move |_view, _ev, _window, cx| {
                state_nav.update(cx, |s, cx| {
                    s.set_page(PageId::Transcription);
                    cx.notify();
                });
            }),
        ));
    }

    header_actions = header_actions.child(button_div(
        "gpu-run-benchmark",
        if bench_running {
            "Executando benchmark..."
        } else {
            "Executar benchmark local"
        },
        palette.primary,
        palette.primary_fg,
        palette.primary,
        !can_benchmark,
        cx.listener(move |_view, _ev, _window, cx| {
            let s = state_bench.read(cx);
            if !s.is_local_engine() || s.snapshot.model_state != ModelState::Loaded || s.is_busy() {
                return;
            }
            state_bench.update(cx, |s, cx| {
                match s
                    .bridge
                    .model_action(ModelAction::Benchmark, None, None, None)
                {
                    Ok(()) => {
                        s.push_toast(ToastKind::Info, "Benchmark local iniciado.");
                    }
                    Err(err) => {
                        s.error = Some(err.clone());
                        s.push_toast(ToastKind::Error, err);
                    }
                }
                cx.notify();
            });
        }),
    ));

    let subtitle = if !is_local {
        "Mude para o motor Whisper local para executar o benchmark de hardware.".to_string()
    } else if bench_running {
        "Benchmark em execução usando o clipe de referência em português...".to_string()
    } else if let Some(label) = loaded_label.filter(|_| model_loaded) {
        format!("Modelo carregado pronto para benchmark: {label}")
    } else {
        "Carregue um modelo Whisper na página Transcrição antes de executar o benchmark local."
            .to_string()
    };

    let mut card = page_card(palette).child(
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.fg)
                            .child("Histórico de observações e benchmarks"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted_fg)
                            .child(SharedString::from(subtitle)),
                    ),
            )
            .child(header_actions),
    );

    if observations.is_empty() {
        card = card.child(
            div()
                .p(px(14.0))
                .rounded(px(8.0))
                .bg(palette.muted)
                .text_xs()
                .text_color(palette.muted_fg)
                .child("Nenhuma observação registrada ainda. Execute uma transcrição ou benchmark local para registrar pico de RAM e velocidade."),
        );
    } else {
        let mut table = div()
            .w_full()
            .flex()
            .flex_col()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.border)
            .overflow_hidden()
            .child(
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .bg(palette.muted)
                    .border_b_1()
                    .border_color(palette.border)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.muted_fg)
                    .child(div().w(px(110.0)).child("Modelo"))
                    .child(div().w(px(100.0)).child("Dispositivo"))
                    .child(div().w(px(86.0)).child("Quant."))
                    .child(div().w(px(96.0)).child("Pico RAM"))
                    .child(div().w(px(96.0)).child("Últ. RAM"))
                    .child(div().w(px(92.0)).child("Velocidade"))
                    .child(div().w(px(86.0)).child("Tempo"))
                    .child(div().flex_1().child("Data")),
            );

        for (idx, obs) in observations.iter().enumerate() {
            let (speed_str, elapsed_str) = match &obs.benchmark {
                Some(b) => (
                    format_speed_multiplier(b.speed),
                    format_elapsed_seconds(b.elapsed),
                ),
                None => ("—".to_string(), "—".to_string()),
            };
            let row_bg = if idx % 2 == 0 {
                palette.card
            } else {
                palette.bg
            };
            let date_short = obs
                .date
                .split('T')
                .next()
                .unwrap_or(obs.date.as_str())
                .to_string();

            table = table.child(
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .bg(row_bg)
                    .border_t_1()
                    .border_color(palette.border)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .text_xs()
                    .text_color(palette.fg)
                    .child(
                        div()
                            .w(px(110.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child(SharedString::from(obs.model.as_str().to_string())),
                    )
                    .child(
                        div()
                            .w(px(100.0))
                            .text_color(palette.muted_fg)
                            .child(SharedString::from(obs.device.clone())),
                    )
                    .child(
                        div()
                            .w(px(86.0))
                            .child(SharedString::from(obs.compute_type.to_uppercase())),
                    )
                    .child(
                        div()
                            .w(px(96.0))
                            .child(SharedString::from(format_bytes_short(obs.peak_ram))),
                    )
                    .child(
                        div()
                            .w(px(96.0))
                            .text_color(palette.muted_fg)
                            .child(SharedString::from(format_bytes_short(obs.last_ram))),
                    )
                    .child(
                        div()
                            .w(px(92.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.primary)
                            .child(SharedString::from(speed_str)),
                    )
                    .child(
                        div()
                            .w(px(86.0))
                            .text_color(palette.muted_fg)
                            .child(SharedString::from(elapsed_str)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_color(palette.muted_fg)
                            .child(SharedString::from(date_short)),
                    ),
            );
        }

        card = card.child(table);
    }

    card
}

fn section_title(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    palette: VoztraTheme,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.fg)
                .child(title.into()),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(subtitle.into()),
        )
}

fn badge(text: impl Into<SharedString>, bg: gpui::Hsla, fg: gpui::Hsla) -> impl IntoElement {
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .child(text.into())
}

fn source_link_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    palette: VoztraTheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(ElementId::Name(id.into()))
        .cursor_pointer()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(palette.muted)
        .border_1()
        .border_color(palette.border)
        .hover(|st| st.bg(palette.accent))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.primary)
        .on_click(on_click)
        .child(label.into())
}

fn button_div(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    border: gpui::Hsla,
    disabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let mut btn = div()
        .id(ElementId::Name(id.into()))
        .h(px(34.0))
        .px(px(12.0))
        .rounded(px(layout::RADIUS_PX))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .flex()
        .items_center()
        .justify_center()
        .child(label.into());

    if disabled {
        btn = btn.opacity(0.5);
    } else {
        btn = btn.cursor_pointer().on_click(on_click);
    }
    btn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detected_gpu_devices_filters_vulkan_and_gpu_kinds() {
        let devices = vec![
            Device {
                id: "cpu".to_string(),
                name: "CPU".to_string(),
                compute_types: vec!["q8_0".into()],
                kind: DeviceKind::Cpu,
                backend: Some("cpu".into()),
                vram_total: None,
                vram_free: None,
            },
            Device {
                id: "vulkan:0".to_string(),
                name: "AMD Radeon RX 7800 XT".to_string(),
                compute_types: vec!["q5_1".into(), "q8_0".into()],
                kind: DeviceKind::Gpu,
                backend: Some("vulkan".into()),
                vram_total: Some(16 * 1024 * 1024 * 1024),
                vram_free: Some(14 * 1024 * 1024 * 1024),
            },
            Device {
                id: "vulkan:1".to_string(),
                name: "Intel Arc A770".to_string(),
                compute_types: vec!["q8_0".into()],
                kind: DeviceKind::Other,
                backend: None,
                vram_total: Some(16 * 1024 * 1024 * 1024),
                vram_free: None,
            },
        ];

        let gpus = detected_gpu_devices(&devices);
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus[0].id, "vulkan:0");
        assert_eq!(gpus[1].id, "vulkan:1");
        assert_eq!(parse_vulkan_index("vulkan:0"), Some(0));
        assert_eq!(parse_vulkan_index("vulkan:12"), Some(12));
        assert_eq!(parse_vulkan_index("cpu"), None);
    }

    #[test]
    fn benchmark_formatters_handle_invalid_and_valid_values() {
        assert_eq!(format_speed_multiplier(4.256), "4.26×");
        assert_eq!(format_speed_multiplier(0.0), "—");
        assert_eq!(format_speed_multiplier(f64::NAN), "—");
        assert_eq!(format_elapsed_seconds(12.345), "12.35s");
        assert_eq!(format_elapsed_seconds(-1.0), "—");
    }
}
