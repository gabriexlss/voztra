//! Reworked discrete Effort / Quantization slider (Claude Code / Codex Thinking Effort style).
//!
//! Renders 5 clickable stops left-to-right:
//! `Q4_0` (Ultraleve) → `Q5_0` (Leve) → `Q5_1` (Equilibrado) → `Q8_0` (INT8 · Alta) → `F16` (Máxima)
//! with visual track fill, local download availability markers, and live RAM/VRAM estimates
//! computed from `voztra_telemetry::estimate_quantized_memory` and `check_vram_fit`.

use gpui::{
    Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px, relative,
};
use voztra_protocol::{ModelId, ModelQuantization, QuantizationStatus};
use voztra_telemetry::{MemoryEstimate, MemoryFit, check_vram_fit, estimate_quantized_memory};

use crate::components::resource_bar::{format_bytes_gib, format_bytes_short};
use crate::shell::VoztraApp;
use crate::state::AppState;
use crate::theme::layout;

/// Authoritative ordered quantization stops displayed left-to-right on the slider.
pub const QUANT_TIERS: [ModelQuantization; 5] = ModelQuantization::ALL;

/// Metadata for a single discrete stop on [`render_quant_slider`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuantSliderItem {
    pub quantization: ModelQuantization,
    pub short_label: &'static str,
    pub label_key: &'static str,
    pub description_key: &'static str,
    pub installed: bool,
    pub partial: bool,
    pub estimate: MemoryEstimate,
    pub vram_fit: MemoryFit,
}

/// Returns the static ordered descriptor for a quantization tier.
pub fn quant_tier_meta(quant: ModelQuantization) -> (&'static str, &'static str, &'static str) {
    (quant.label(), quant.label_key(), quant.description_key())
}

/// Builds the 5 slider items for `(model, installed_statuses, free_vram_bytes)`.
pub fn build_quant_items(
    model: &ModelId,
    statuses: &[QuantizationStatus],
    free_vram_bytes: Option<u64>,
) -> Vec<QuantSliderItem> {
    QUANT_TIERS
        .into_iter()
        .map(|quantization| {
            let status = statuses.iter().find(|s| s.quantization == quantization);
            let installed = status.is_some_and(|s| s.installed);
            let partial = status.is_some_and(|s| s.partial);
            let estimate = estimate_quantized_memory(model, quantization);
            let vram_fit = check_vram_fit(model, quantization, free_vram_bytes);
            let (short_label, label_key, description_key) = quant_tier_meta(quantization);
            QuantSliderItem {
                quantization,
                short_label,
                label_key,
                description_key,
                installed,
                partial,
                estimate,
                vram_fit,
            }
        })
        .collect()
}

/// Renders the discrete 5-stop quantization effort slider bound to `state`.
pub fn render_quant_slider(
    state: &Entity<AppState>,
    model: &ModelId,
    id_prefix: impl Into<SharedString>,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let id_prefix = id_prefix.into();
    let s = state.read(cx);
    let palette = s.palette();
    let selected = s.selected_quantization();
    let statuses: Vec<QuantizationStatus> = s
        .snapshot
        .models
        .iter()
        .find(|m| &m.id == model)
        .map(|m| m.quantizations.clone())
        .unwrap_or_default();
    let free_vram = s.available_gpu_vram();
    let items = build_quant_items(model, &statuses, free_vram);
    let active_item = items
        .iter()
        .find(|i| i.quantization == selected)
        .unwrap_or(&items[3]);

    let rank = selected.weight_rank() as f32;
    let fill_ratio = (rank / 4.0).clamp(0.0, 1.0);

    let title_label = s.t("model.quant.label").to_string();
    let active_label = s.t(active_item.label_key).to_string();
    let active_desc = s.t(active_item.description_key).to_string();
    let installed_badge_text = if active_item.installed {
        s.t("model.quant.downloaded").to_string()
    } else if active_item.partial {
        s.t("model.partial").to_string()
    } else {
        s.t("model.quant.not_downloaded").to_string()
    };

    let disk_text = s.t_args(
        "model.quant.est_disk",
        &[(
            "size",
            &format_bytes_short(active_item.estimate.model_bytes),
        )],
    );
    let ram_text = s.t_args(
        "model.quant.est_ram",
        &[
            ("min", &format_bytes_gib(active_item.estimate.ram_min_bytes)),
            (
                "rec",
                &format_bytes_gib(active_item.estimate.ram_recommended_bytes),
            ),
        ],
    );
    let vram_text = s.t_args(
        "model.quant.est_vram",
        &[
            (
                "min",
                &format_bytes_gib(active_item.estimate.vram_min_bytes),
            ),
            (
                "rec",
                &format_bytes_gib(active_item.estimate.vram_recommended_bytes),
            ),
        ],
    );

    let vram_fit_pill = match active_item.vram_fit {
        MemoryFit::Recommended => Some((
            s.t("model.quant.fit_recommended").to_string(),
            palette.accent,
            palette.accent_fg,
        )),
        MemoryFit::Minimum => Some((
            s.t("model.quant.fit_minimum").to_string(),
            palette.secondary,
            palette.warning,
        )),
        MemoryFit::Insufficient => Some((
            s.t("model.quant.fit_insufficient").to_string(),
            palette.muted,
            palette.destructive,
        )),
        MemoryFit::Unknown => None,
    };

    let mut stops_row = div()
        .flex()
        .flex_row()
        .items_start()
        .justify_between()
        .w_full()
        .gap(px(4.0));
    for item in &items {
        let q = item.quantization;
        let is_active = q == selected;
        let is_filled = q.weight_rank() <= selected.weight_rank();
        let state_handle = state.clone();
        let stop_id = ElementId::Name(SharedString::from(format!("{id_prefix}-{}", q.as_str())));
        let short = item.short_label;
        let tier_label = s.t(item.label_key).to_string();
        let installed = item.installed;

        stops_row = stops_row.child(
            div()
                .id(stop_id)
                .cursor_pointer()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .py(px(4.0))
                .rounded(px(layout::RADIUS_PX))
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    state_handle.update(cx, |s, cx| {
                        s.set_quantization(q);
                        cx.notify();
                    });
                }))
                .child(
                    // Outer focus/selection ring + discrete dot
                    div()
                        .size(px(if is_active { 18.0 } else { 14.0 }))
                        .rounded_full()
                        .bg(if is_active || is_filled {
                            palette.primary
                        } else {
                            palette.muted
                        })
                        .border_2()
                        .border_color(if is_active {
                            palette.fg
                        } else if installed {
                            palette.primary
                        } else {
                            palette.border
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_active {
                            palette.fg
                        } else {
                            palette.muted_fg
                        })
                        .child(SharedString::from(short)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().size(px(6.0)).rounded_full().bg(if installed {
                            palette.success
                        } else {
                            palette.border
                        }))
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted_fg)
                                .child(SharedString::from(
                                    tier_label
                                        .split('(')
                                        .nth(1)
                                        .map(|p| p.trim_end_matches(')').to_string())
                                        .unwrap_or_else(|| tier_label.clone()),
                                )),
                        ),
                ),
        );
    }

    let mut telemetry_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .text_xs()
        .text_color(palette.muted_fg)
        .child(SharedString::from(disk_text))
        .child(SharedString::from("·"))
        .child(SharedString::from(ram_text))
        .child(SharedString::from("·"))
        .child(SharedString::from(vram_text));

    if let Some((text, bg, fg)) = vram_fit_pill {
        telemetry_row = telemetry_row.child(
            div()
                .px(px(8.0))
                .py(px(2.0))
                .rounded_full()
                .bg(bg)
                .text_color(fg)
                .font_weight(FontWeight::MEDIUM)
                .child(SharedString::from(text)),
        );
    }

    div()
        .w_full()
        .p(px(layout::PANEL_PADDING_PX))
        .rounded(px(layout::RADIUS_XL_PX))
        .bg(palette.card)
        .border_1()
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
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.fg)
                                .child(SharedString::from(title_label)),
                        )
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(palette.secondary)
                                .text_color(palette.secondary_fg)
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .child(SharedString::from(active_label)),
                        ),
                )
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(if active_item.installed {
                            palette.accent
                        } else {
                            palette.muted
                        })
                        .text_color(if active_item.installed {
                            palette.accent_fg
                        } else {
                            palette.muted_fg
                        })
                        .text_xs()
                        .child(SharedString::from(installed_badge_text)),
                ),
        )
        .child(
            // Continuous background track with active fill overlay
            div()
                .w_full()
                .h(px(6.0))
                .rounded_full()
                .bg(palette.free_usage)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(fill_ratio))
                        .rounded_full()
                        .bg(palette.primary),
                ),
        )
        .child(stops_row)
        .child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(SharedString::from(active_desc)),
        )
        .child(telemetry_row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quant_slider_has_exact_five_ordered_tiers() {
        assert_eq!(
            QUANT_TIERS,
            [
                ModelQuantization::Q4_0,
                ModelQuantization::Q5_0,
                ModelQuantization::Q5_1,
                ModelQuantization::Q8_0,
                ModelQuantization::F16,
            ]
        );
        let items = build_quant_items(&ModelId::Small, &[], Some(4 * 1024 * 1024 * 1024));
        assert_eq!(items.len(), 5);
        for pair in items.windows(2) {
            assert!(pair[0].quantization.weight_rank() < pair[1].quantization.weight_rank());
            assert!(pair[0].estimate.model_bytes < pair[1].estimate.model_bytes);
            assert!(pair[0].estimate.ram_min_bytes < pair[1].estimate.ram_min_bytes);
            assert!(pair[0].estimate.vram_min_bytes < pair[1].estimate.vram_min_bytes);
        }
    }

    #[test]
    fn quant_slider_marks_downloaded_tiers() {
        let statuses = vec![QuantizationStatus {
            quantization: ModelQuantization::Q5_1,
            installed: true,
            partial: false,
            bytes: 180,
            download_bytes: 180,
            path: None,
        }];
        let items = build_quant_items(&ModelId::Small, &statuses, None);
        assert!(!items[0].installed);
        assert!(!items[1].installed);
        assert!(items[2].installed);
        assert!(!items[3].installed);
        assert!(!items[4].installed);
        assert_eq!(items[2].vram_fit, MemoryFit::Unknown);
    }

    #[test]
    fn quant_slider_labels_match_locale_keys() {
        let i18n_pt = voztra_i18n::I18n::new();
        assert_eq!(
            i18n_pt.t(ModelQuantization::Q4_0.label_key()),
            "Q4_0 (Ultraleve)"
        );
        assert_eq!(
            i18n_pt.t(ModelQuantization::Q5_0.label_key()),
            "Q5_0 (Leve)"
        );
        assert_eq!(
            i18n_pt.t(ModelQuantization::Q5_1.label_key()),
            "Q5_1 (Equilibrado)"
        );
        assert_eq!(
            i18n_pt.t(ModelQuantization::Q8_0.label_key()),
            "Q8_0 (INT8 · Alta)"
        );
        assert_eq!(
            i18n_pt.t(ModelQuantization::F16.label_key()),
            "F16 (Máxima)"
        );
    }
}
