//! Expandable header resource monitor panel showing CPU, RAM, and detected GPU(s).

use gpui::{Context, Entity, IntoElement, ParentElement, SharedString, Styled, div, px};

use crate::components::resource_bar::{ResourceBarProps, format_bytes_gib, render_resource_bar};
use crate::shell::VoztraApp;
use crate::state::AppState;
use crate::theme::layout;

/// Renders the expandable resource monitor panel beneath the shell header.
pub fn render_resource_monitor(
    state: &Entity<AppState>,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    let palette = s.palette();
    let app_label = s.t("monitor.legend_app").to_string();
    let other_label = s.t("monitor.legend_other").to_string();
    let free_label = s.t("monitor.legend_free").to_string();

    let mut body = div().flex().flex_col().gap(px(14.0)).w_full();

    if let Some(metrics) = s.metrics.clone() {
        let cpu_bar = ResourceBarProps {
            label: s.t("monitor.cpu").to_string(),
            summary: format!("{:.1}%", metrics.cpu),
            total: 100.0,
            used: metrics.cpu,
            app: Some(metrics.app_cpu),
            app_legend: app_label.clone(),
            other_legend: other_label.clone(),
            free_legend: free_label.clone(),
            note: None,
        };

        let ram_bar = ResourceBarProps {
            label: s.t("monitor.ram").to_string(),
            summary: format!(
                "{} / {}",
                format_bytes_gib(metrics.ram),
                format_bytes_gib(metrics.total_ram)
            ),
            total: metrics.total_ram as f64,
            used: metrics.ram as f64,
            app: Some(metrics.app_ram as f64),
            app_legend: app_label.clone(),
            other_legend: other_label.clone(),
            free_legend: free_label.clone(),
            note: Some(s.t_args("monitor.memory_kind", &[("kind", &metrics.memory_kind)])),
        };

        let mut grid = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .w_full()
            .child(render_resource_bar(cpu_bar, palette))
            .child(render_resource_bar(ram_bar, palette));

        if metrics.gpus.is_empty() {
            grid = grid.child(
                div()
                    .text_xs()
                    .text_color(palette.muted_fg)
                    .child(SharedString::from(s.t("monitor.no_gpu").to_string())),
            );
        } else {
            for gpu in &metrics.gpus {
                let idx_str = gpu.index.to_string();
                let title = gpu
                    .name
                    .clone()
                    .unwrap_or_else(|| s.t_args("monitor.gpu", &[("index", &idx_str)]));
                let note = if gpu.app_used.is_none() {
                    Some(s.t("monitor.gpu_process_na").to_string())
                } else {
                    None
                };
                let gpu_bar = ResourceBarProps {
                    label: format!("{title} · {}", s.t("monitor.vram")),
                    summary: format!(
                        "{} / {} ({:.0}%)",
                        format_bytes_gib(gpu.used),
                        format_bytes_gib(gpu.total),
                        gpu.usage
                    ),
                    total: gpu.total as f64,
                    used: gpu.used as f64,
                    app: gpu.app_used.map(|v| v as f64),
                    app_legend: app_label.clone(),
                    other_legend: other_label.clone(),
                    free_legend: free_label.clone(),
                    note,
                };
                grid = grid.child(render_resource_bar(gpu_bar, palette));
            }
        }

        body = body.child(grid);
    } else {
        body = body.child(
            div()
                .text_sm()
                .text_color(palette.muted_fg)
                .child(SharedString::from(s.t("monitor.no_metrics").to_string())),
        );
    }

    div()
        .w_full()
        .px(px(layout::PANEL_PADDING_PX))
        .py(px(16.0))
        .bg(palette.card)
        .border_b_1()
        .border_color(palette.border)
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(palette.fg)
                        .child(SharedString::from(s.t("monitor.title").to_string())),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.muted_fg)
                        .child(SharedString::from(s.snapshot.cpu_name.clone())),
                ),
        )
        .child(body)
}
