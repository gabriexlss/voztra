//! 8px segmented resource usage bar (`app` / `other` / `free`) powered by `voztra_telemetry::split_usage`.

use gpui::{IntoElement, ParentElement, SharedString, Styled, div, px, relative};
use voztra_telemetry::{UsageSplit, split_usage};

use crate::theme::{VoztraTheme, layout};

/// Formatting helper turning bytes into a compact `X.Y GiB` string.
pub fn format_bytes_gib(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    format!("{:.1} GiB", bytes as f64 / GIB)
}

/// Formatting helper turning bytes into `X MiB` or `X.Y GiB`.
pub fn format_bytes_short(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * MIB;
    if bytes as f64 >= GIB {
        format!("{:.2} GiB", bytes as f64 / GIB)
    } else {
        format!("{} MiB", (bytes as f64 / MIB).round() as u64)
    }
}

/// Input specification for [`render_resource_bar`].
#[derive(Debug, Clone)]
pub struct ResourceBarProps {
    pub label: String,
    pub summary: String,
    pub total: f64,
    pub used: f64,
    pub app: Option<f64>,
    pub app_legend: String,
    pub other_legend: String,
    pub free_legend: String,
    pub note: Option<String>,
}

impl ResourceBarProps {
    /// Computes the non-overlapping `app` / `other` / `free` percentage breakdown.
    pub fn split(&self) -> UsageSplit {
        split_usage(self.total, self.used, self.app)
    }
}

/// Renders an 8px segmented horizontal usage bar with an accessible text legend.
pub fn render_resource_bar(props: ResourceBarProps, palette: VoztraTheme) -> impl IntoElement {
    let split = props.split();
    let app_w = (split.app_pct as f32).clamp(0.0, 100.0) / 100.0;
    let other_w = (split.other_pct as f32).clamp(0.0, 100.0) / 100.0;
    let free_w = (1.0 - app_w - other_w).max(0.0);

    let bar = div()
        .w_full()
        .h(px(layout::RESOURCE_BAR_HEIGHT_PX))
        .rounded_full()
        .overflow_hidden()
        .bg(palette.free_usage)
        .flex()
        .flex_row()
        .child(
            div()
                .h_full()
                .w(relative(app_w))
                .bg(palette.primary),
        )
        .child(
            div()
                .h_full()
                .w(relative(other_w))
                .bg(palette.other_usage),
        )
        .child(
            div()
                .h_full()
                .w(relative(free_w))
                .bg(palette.free_usage),
        );

    let legend = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(12.0))
        .text_xs()
        .text_color(palette.muted_fg)
        .child(legend_chip(
            palette.primary,
            format!("{} {:.1}%", props.app_legend, split.app_pct),
        ))
        .child(legend_chip(
            palette.other_usage,
            format!("{} {:.1}%", props.other_legend, split.other_pct),
        ))
        .child(legend_chip(
            palette.free_usage,
            format!("{} {:.1}%", props.free_legend, split.free_pct),
        ));

    let mut container = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .w_full()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(palette.fg)
                        .child(SharedString::from(props.label)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.muted_fg)
                        .child(SharedString::from(props.summary)),
                ),
        )
        .child(bar)
        .child(legend);

    if let Some(note) = props.note {
        container = container.child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(SharedString::from(note)),
        );
    }

    container
}

fn legend_chip(color: gpui::Hsla, label: String) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(div().size(px(8.0)).rounded_full().bg(color))
        .child(SharedString::from(label))
}
