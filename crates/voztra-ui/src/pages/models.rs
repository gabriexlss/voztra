//! Reworked clean Model Download & Library page (Local Whisper) and Remote API model browser.
//!
//! When Local Whisper is active, this page strictly focuses on discovering, downloading,
//! inspecting size metadata, and deleting quantized GGML models (plus custom local models).
//! Model load/unload residency lives on the Transcription page alongside the effort slider.
//!
//! When a remote API engine is active, this page lists every model returned by the provider
//! with NO compatibility filtering (v1.5 invariant), provides search + manual model ID entry,
//! and exposes an explicit synthetic audio test button (never automatic).

use gpui::{
    AppContext as _, Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px, relative,
};
use gpui_component::input::{Input, InputState};
use voztra_protocol::{
    ApiProtocol, EngineProfile, EngineProvider, EngineTest, ModelAction, ModelEntry, ModelId,
    ModelQuantization, QuantizationStatus, RemoteModel,
};
use voztra_telemetry::requirements::{
    CpuComparison, compare_cpu, estimate as estimate_requirements, estimate_quantized_memory,
};

use crate::components::resource_bar::format_bytes_short;
use crate::pages::page_card;
use crate::shell::VoztraApp;
use crate::state::{AppState, ToastKind};
use crate::theme::{VoztraTheme, layout};

/// Static descriptor for each built-in Whisper model displayed in the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinModelMeta {
    pub display_name: &'static str,
    pub speed_label: &'static str,
    pub quality_label: &'static str,
    pub summary: &'static str,
}

/// Returns concise speed/quality metadata for a model family.
pub fn model_meta(id: &ModelId) -> BuiltinModelMeta {
    match id {
        ModelId::Tiny => BuiltinModelMeta {
            display_name: "Tiny",
            speed_label: "Ultra rápido",
            quality_label: "Básica",
            summary: "Ideal para testes rápidos, rascunhos e máquinas com pouca memória.",
        },
        ModelId::Base => BuiltinModelMeta {
            display_name: "Base",
            speed_label: "Muito rápido",
            quality_label: "Leve",
            summary: "Boa resposta para áudios limpos em português ou inglês no dia a dia.",
        },
        ModelId::Small => BuiltinModelMeta {
            display_name: "Small",
            speed_label: "Rápido",
            quality_label: "Equilibrada",
            summary: "Melhor ponto de partida para uso local com ótimo equilíbrio entre custo e precisão.",
        },
        ModelId::Medium => BuiltinModelMeta {
            display_name: "Medium",
            speed_label: "Moderado",
            quality_label: "Alta",
            summary: "Captura melhor sotaques, ruído leve e vocabulário técnico.",
        },
        ModelId::LargeV1 => BuiltinModelMeta {
            display_name: "Large v1",
            speed_label: "Mais lento",
            quality_label: "Muito alta",
            summary: "Primeira geração Large; útil para comparação ou compatibilidade legada.",
        },
        ModelId::LargeV2 => BuiltinModelMeta {
            display_name: "Large v2",
            speed_label: "Mais lento",
            quality_label: "Muito alta",
            summary: "Forte precisão em múltiplos idiomas e áudio mais desafiador.",
        },
        ModelId::LargeV3 => BuiltinModelMeta {
            display_name: "Large v3",
            speed_label: "Lento",
            quality_label: "Máxima",
            summary: "Maior fidelidade da família Whisper; recomendado com GPU Vulkan.",
        },
        ModelId::Turbo => BuiltinModelMeta {
            display_name: "Turbo",
            speed_label: "Rápido",
            quality_label: "Alta+",
            summary: "Baseado no Large v3 com decoder reduzido para entregar alta velocidade.",
        },
        ModelId::Custom(_) => BuiltinModelMeta {
            display_name: "Personalizado",
            speed_label: "Variável",
            quality_label: "Custom",
            summary: "Modelo local GGML importado manualmente pelo usuário.",
        },
    }
}

/// Computes total disk bytes occupied by local models in `models`.
///
/// Counts every installed or partial quantization file when `quantizations` is populated,
/// otherwise falls back to `entry.bytes` if the entry itself is installed or partial.
pub fn total_disk_usage_bytes(models: &[ModelEntry]) -> u64 {
    models
        .iter()
        .map(|entry| {
            if entry.quantizations.is_empty() {
                if entry.installed || entry.partial {
                    entry.bytes
                } else {
                    0
                }
            } else {
                entry
                    .quantizations
                    .iter()
                    .filter(|q| q.installed || q.partial)
                    .map(|q| q.bytes)
                    .sum()
            }
        })
        .sum()
}

/// Counts total installed quantization variants (or custom models without variant lists).
pub fn total_installed_variants(models: &[ModelEntry]) -> usize {
    models
        .iter()
        .map(|entry| {
            if entry.quantizations.is_empty() {
                usize::from(entry.installed)
            } else {
                entry.quantizations.iter().filter(|q| q.installed).count()
            }
        })
        .sum()
}

/// Merges all 8 built-in models with any matching catalog entries from `snapshot_models`.
pub fn merged_builtin_models(snapshot_models: &[ModelEntry]) -> Vec<ModelEntry> {
    ModelId::BUILTIN
        .iter()
        .map(|id| {
            if let Some(existing) = snapshot_models.iter().find(|m| &m.id == id) {
                existing.clone()
            } else {
                let meta = model_meta(id);
                let base_est = estimate_quantized_memory(id, ModelQuantization::F16).model_bytes;
                let default_est =
                    estimate_quantized_memory(id, ModelQuantization::Q8_0).model_bytes;
                ModelEntry {
                    name: meta.display_name.to_string(),
                    id: id.clone(),
                    bytes: base_est,
                    installed: false,
                    partial: false,
                    download_bytes: default_est,
                    estimated: true,
                    custom: false,
                    quantizations: Vec::new(),
                    error: None,
                }
            }
        })
        .collect()
}

/// Returns custom/imported local models present in `snapshot_models`.
pub fn custom_models(snapshot_models: &[ModelEntry]) -> Vec<ModelEntry> {
    snapshot_models
        .iter()
        .filter(|m| m.custom || m.id.is_custom())
        .cloned()
        .collect()
}

/// Visual status classification for a single quantization tier inside a model card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TierStatus {
    Installed { bytes: u64 },
    Partial { bytes: u64, expected_bytes: u64 },
    Downloading,
    Available { expected_bytes: u64 },
}

/// Resolves the display state for `(model, quantization)`.
pub fn resolve_tier_status(
    entry: &ModelEntry,
    quant: ModelQuantization,
    is_downloading_this_tier: bool,
) -> TierStatus {
    if is_downloading_this_tier {
        return TierStatus::Downloading;
    }

    let est_bytes = estimate_quantized_memory(&entry.id, quant).model_bytes;
    let status: Option<&QuantizationStatus> = entry
        .quantizations
        .iter()
        .find(|q| q.quantization == quant);

    if let Some(st) = status {
        if st.installed {
            return TierStatus::Installed {
                bytes: if st.bytes > 0 { st.bytes } else { est_bytes },
            };
        }
        if st.partial {
            return TierStatus::Partial {
                bytes: st.bytes,
                expected_bytes: if st.download_bytes > 0 {
                    st.download_bytes
                } else {
                    est_bytes
                },
            };
        }
        return TierStatus::Available {
            expected_bytes: if st.download_bytes > 0 {
                st.download_bytes
            } else {
                est_bytes
            },
        };
    }

    TierStatus::Available {
        expected_bytes: est_bytes,
    }
}

/// Filters `models` by a case-insensitive substring query against id, name, or description.
///
/// Never applies any compatibility filtering (v1.5 invariant).
pub fn filter_remote_models<'a>(models: &'a [RemoteModel], query: &str) -> Vec<&'a RemoteModel> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return models.iter().collect();
    }
    models
        .iter()
        .filter(|m| {
            m.id.to_ascii_lowercase().contains(&needle)
                || m.name.to_ascii_lowercase().contains(&needle)
                || m.description
                    .as_deref()
                    .is_some_and(|d| d.to_ascii_lowercase().contains(&needle))
        })
        .collect()
}

/// Human-friendly label for an [`EngineProvider`].
pub const fn provider_label(provider: EngineProvider) -> &'static str {
    match provider {
        EngineProvider::Openai => "OpenAI",
        EngineProvider::Gemini => "Gemini",
        EngineProvider::Custom => "Custom",
    }
}

/// Human-friendly label for an [`ApiProtocol`].
pub const fn protocol_label(protocol: ApiProtocol) -> &'static str {
    match protocol {
        ApiProtocol::OpenaiTranscription => "openai-transcription",
        ApiProtocol::OpenaiChat => "openai-chat",
        ApiProtocol::GeminiContent => "gemini-content",
        ApiProtocol::GeminiInteractions => "gemini-interactions",
        ApiProtocol::OpenaiLive => "openai-live",
        ApiProtocol::GeminiLive => "gemini-live",
    }
}

/// Local keyed state tracking which `(model, quant)` download was most recently initiated.
struct LocalDownloadTracker {
    active_model: Option<String>,
    active_quant: Option<ModelQuantization>,
}

/// Local keyed state for the Remote API model browser and synthetic test panel.
struct RemoteModelsUiState {
    profile_id: String,
    models: Vec<RemoteModel>,
    has_queried: bool,
    models_error: Option<String>,
    test_result: Option<EngineTest>,
    test_error: Option<String>,
    search_input: Entity<InputState>,
    manual_input: Entity<InputState>,
}

impl RemoteModelsUiState {
    fn new(profile_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filtrar modelos por ID, nome ou descrição...")
        });
        let manual_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Ou digite manualmente o ID do modelo...")
        });
        Self {
            profile_id,
            models: Vec::new(),
            has_queried: false,
            models_error: None,
            test_result: None,
            test_error: None,
            search_input,
            manual_input,
        }
    }

    fn reset_for_profile(&mut self, next_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.profile_id == next_id {
            return;
        }
        self.profile_id = next_id;
        self.models.clear();
        self.has_queried = false;
        self.models_error = None;
        self.test_result = None;
        self.test_error = None;
        self.search_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        self.manual_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
    }
}

/// Renders either the Local Whisper Model Library or the Remote API Model Browser.
pub fn render_models(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let is_local = state.read(cx).is_local_engine();
    if is_local {
        render_local_models(state, window, cx).into_any_element()
    } else {
        render_remote_models(state, window, cx).into_any_element()
    }
}

fn render_local_models(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let tracker = window.use_keyed_state("models-download-tracker", cx, |_w, _cx| {
        LocalDownloadTracker {
            active_model: None,
            active_quant: None,
        }
    });

    let s = state.read(cx);
    let palette = s.palette();
    let busy = s.is_busy();
    let op = s.snapshot.operation.clone();
    let op_model = s.snapshot.operation_model.clone();
    let cpu_name = s.snapshot.cpu_name.clone();
    let selected_quant = s.selected_quantization();
    let total_bytes = total_disk_usage_bytes(&s.snapshot.models);
    let installed_variants = total_installed_variants(&s.snapshot.models);
    let builtins = merged_builtin_models(&s.snapshot.models);
    let customs = custom_models(&s.snapshot.models);

    let (tracked_model, tracked_quant) = {
        let t = tracker.read(cx);
        (t.active_model.clone(), t.active_quant)
    };

    let disk_label = format_bytes_short(total_bytes);
    let variants_label = if installed_variants == 1 {
        "1 variante instalada".to_string()
    } else {
        format!("{installed_variants} variantes instaladas")
    };
    let catalog_label = {
        let raw = s.t("common.refresh");
        if raw == "common.refresh" || raw == "Atualizar" {
            "Atualizar catálogo".to_string()
        } else {
            raw.to_string()
        }
    };
    let import_label = "Importar modelo local (.bin/.gguf)".to_string();

    let state_catalog = state.clone();
    let state_import = state.clone();

    let toolbar = page_card(palette).child(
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
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.fg)
                                    .child(SharedString::from(format!(
                                        "Espaço ocupado em disco: {disk_label}"
                                    ))),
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
                                    .child(SharedString::from(variants_label)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted_fg)
                            .child("Baixe ou remova quantizações GGML aqui. Para carregar um modelo em memória, use a página Transcrição."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(action_button(
                        "models-refresh-catalog",
                        catalog_label,
                        palette,
                        false,
                        busy,
                        cx.listener(move |_view, _ev, _window, cx| {
                            if state_catalog.read(cx).is_busy() {
                                return;
                            }
                            state_catalog.update(cx, |s, cx| {
                                match s.bridge.model_action(ModelAction::Catalog, None, None, None) {
                                    Ok(()) => {
                                        s.push_toast(ToastKind::Info, "Catálogo de modelos atualizado.");
                                    }
                                    Err(err) => {
                                        s.error = Some(err.clone());
                                        s.push_toast(ToastKind::Error, err);
                                    }
                                }
                                cx.notify();
                            });
                        }),
                    ))
                    .child(action_button(
                        "models-import-local",
                        import_label,
                        palette,
                        true,
                        busy,
                        cx.listener(move |_view, _ev, _window, cx| {
                            state_import.update(cx, |s, cx| {
                                s.push_toast(
                                    ToastKind::Info,
                                    "Importação de modelos locais (.bin/.gguf) será conectada na Stage B.",
                                );
                                cx.notify();
                            });
                        }),
                    )),
            ),
    );

    let mut content = div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .w_full()
        .child(toolbar);

    if let Some(active_op) = op.as_deref() {
        let target = op_model.as_deref().unwrap_or("catálogo");
        content = content.child(
            div()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.secondary)
                .border_1()
                .border_color(palette.primary)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.secondary_fg)
                        .child(SharedString::from(format!(
                            "Operação em andamento: {active_op} ({target}). Ações de alteração estão temporariamente bloqueadas."
                        ))),
                )
                .child(indeterminate_progress_bar(px(120.0), palette)),
        );
    }

    let mut builtin_list = div().flex().flex_col().gap(px(12.0)).w_full();
    for entry in builtins {
        let is_downloading_model = op.as_deref() == Some("download")
            && op_model.as_deref() == Some(entry.id.as_str());
        let active_quant = if is_downloading_model && tracked_model.as_deref() == Some(entry.id.as_str()) {
            tracked_quant
        } else {
            None
        };
        builtin_list = builtin_list.child(render_model_card(
            &entry,
            &cpu_name,
            selected_quant,
            busy,
            is_downloading_model,
            active_quant,
            palette,
            state,
            &tracker,
            cx,
        ));
    }

    content = content
        .child(section_header(
            "Biblioteca Whisper local (8 modelos)",
            "Escolha a quantização ideal para cada modelo: Q4_0 mais leve até F16 máxima precisão.",
            palette,
        ))
        .child(builtin_list);

    if !customs.is_empty() {
        let mut custom_list = div().flex().flex_col().gap(px(12.0)).w_full();
        for entry in customs {
            let is_downloading_model = op.as_deref() == Some("download")
                && op_model.as_deref() == Some(entry.id.as_str());
            let active_quant =
                if is_downloading_model && tracked_model.as_deref() == Some(entry.id.as_str()) {
                    tracked_quant
                } else {
                    None
                };
            custom_list = custom_list.child(render_model_card(
                &entry,
                &cpu_name,
                selected_quant,
                busy,
                is_downloading_model,
                active_quant,
                palette,
                state,
                &tracker,
                cx,
            ));
        }

        content = content
            .child(section_header(
                "Modelos personalizados",
                "Arquivos GGML importados manualmente para a biblioteca local.",
                palette,
            ))
            .child(custom_list);
    }

    content
}

#[allow(clippy::too_many_arguments)]
fn render_model_card(
    entry: &ModelEntry,
    cpu_name: &str,
    selected_quant: ModelQuantization,
    busy: bool,
    is_downloading_model: bool,
    active_download_quant: Option<ModelQuantization>,
    palette: VoztraTheme,
    state: &Entity<AppState>,
    tracker: &Entity<LocalDownloadTracker>,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let meta = model_meta(&entry.id);
    let title = if entry.custom || entry.id.is_custom() {
        entry.name.clone()
    } else {
        meta.display_name.to_string()
    };

    let req = estimate_requirements(&entry.id, false, "int8");
    let cpu_cmp = compare_cpu(cpu_name, req.minimum, req.recommended);
    let (cpu_badge_bg, cpu_badge_fg) = match cpu_cmp {
        CpuComparison::AboveRecommended | CpuComparison::MeetsRecommended => {
            (palette.accent, palette.accent_fg)
        }
        CpuComparison::MeetsMinimum => (palette.secondary, palette.warning),
        CpuComparison::BelowMinimum => (palette.muted, palette.destructive),
        CpuComparison::Unknown => (palette.muted, palette.muted_fg),
    };

    let ram_est = estimate_quantized_memory(&entry.id, selected_quant);
    let ram_summary = format!(
        "RAM est. ({}) {}–{}",
        selected_quant.label(),
        format_bytes_short(ram_est.ram_min_bytes),
        format_bytes_short(ram_est.ram_recommended_bytes)
    );

    let mut header_badges = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(pill_badge(meta.speed_label, palette.muted, palette.fg))
        .child(pill_badge(
            meta.quality_label,
            palette.secondary,
            palette.secondary_fg,
        ))
        .child(pill_badge(cpu_cmp.as_pt_br(), cpu_badge_bg, cpu_badge_fg))
        .child(pill_badge(ram_summary, palette.muted, palette.muted_fg));

    if is_downloading_model {
        header_badges = header_badges.child(pill_badge(
            "Baixando...",
            palette.primary,
            palette.primary_fg,
        ));
    }

    let mut tier_rows = div().flex().flex_col().gap(px(6.0)).w_full();
    for quant in ModelQuantization::ALL {
        let is_downloading_this =
            is_downloading_model && active_download_quant == Some(quant);
        let tier_status = resolve_tier_status(entry, quant, is_downloading_this);
        tier_rows = tier_rows.child(render_quant_tier_row(
            &entry.id,
            quant,
            tier_status,
            busy,
            palette,
            state,
            tracker,
            cx,
        ));
    }

    let mut card = page_card(palette)
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_start()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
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
                                        .child(SharedString::from(title)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(palette.muted_fg)
                                        .child(SharedString::from(entry.id.as_str().to_string())),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted_fg)
                                .child(meta.summary),
                        ),
                )
                .child(header_badges),
        )
        .child(div().h(px(1.0)).w_full().bg(palette.border))
        .child(tier_rows);

    if is_downloading_model && active_download_quant.is_none() {
        card = card.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.primary)
                        .child("Download em andamento para este modelo..."),
                )
                .child(indeterminate_progress_bar(px(160.0), palette)),
        );
    }

    if let Some(err) = entry.error.as_deref() {
        card = card.child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(palette.muted)
                .border_1()
                .border_color(palette.destructive)
                .text_xs()
                .text_color(palette.destructive)
                .child(SharedString::from(err.to_string())),
        );
    }

    card
}

#[allow(clippy::too_many_arguments)]
fn render_quant_tier_row(
    model_id: &ModelId,
    quant: ModelQuantization,
    status: TierStatus,
    busy: bool,
    palette: VoztraTheme,
    state: &Entity<AppState>,
    tracker: &Entity<LocalDownloadTracker>,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let row_bg = match status {
        TierStatus::Installed { .. } => palette.accent,
        TierStatus::Downloading => palette.secondary,
        TierStatus::Partial { .. } | TierStatus::Available { .. } => palette.muted,
    };

    let (status_text, status_fg) = match status {
        TierStatus::Installed { bytes } => (
            format!("Instalado · {}", format_bytes_short(bytes)),
            palette.accent_fg,
        ),
        TierStatus::Partial {
            bytes,
            expected_bytes,
        } => (
            format!(
                "Parcial · {} / {}",
                format_bytes_short(bytes),
                format_bytes_short(expected_bytes)
            ),
            palette.warning,
        ),
        TierStatus::Downloading => ("Baixando...".to_string(), palette.primary),
        TierStatus::Available { expected_bytes } => (
            format!("Disponível · ~{}", format_bytes_short(expected_bytes)),
            palette.muted_fg,
        ),
    };

    let mut left = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(54.0))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.fg)
                .child(SharedString::from(quant.label())),
        )
        .child(
            div()
                .text_xs()
                .text_color(status_fg)
                .child(SharedString::from(status_text)),
        );

    if matches!(status, TierStatus::Downloading) {
        left = left.child(indeterminate_progress_bar(px(96.0), palette));
    }

    let id_base = format!("model-{}-{}", model_id.as_str(), quant.as_str());
    let mut actions = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0));

    // Metadata size check action
    {
        let state_meta = state.clone();
        let m = model_id.clone();
        actions = actions.child(small_action_button(
            format!("{id_base}-meta"),
            "Consultar tamanho",
            palette.card,
            palette.fg,
            palette.border,
            busy,
            cx.listener(move |_view, _ev, _window, cx| {
                if state_meta.read(cx).is_busy() {
                    return;
                }
                let model = m.clone();
                state_meta.update(cx, |s, cx| {
                    if let Err(err) = s.bridge.model_action(
                        ModelAction::Metadata,
                        Some(model),
                        Some(quant),
                        None,
                    ) {
                        s.error = Some(err.clone());
                        s.push_toast(ToastKind::Error, err);
                    }
                    cx.notify();
                });
            }),
        ));
    }

    match status {
        TierStatus::Installed { .. } => {
            let state_del = state.clone();
            let m = model_id.clone();
            actions = actions.child(small_action_button(
                format!("{id_base}-delete"),
                "Excluir",
                palette.card,
                palette.destructive,
                palette.destructive,
                busy,
                cx.listener(move |_view, _ev, _window, cx| {
                    if state_del.read(cx).is_busy() {
                        return;
                    }
                    let model = m.clone();
                    state_del.update(cx, |s, cx| {
                        match s.bridge.model_action(
                            ModelAction::Delete,
                            Some(model.clone()),
                            Some(quant),
                            None,
                        ) {
                            Ok(()) => {
                                s.push_toast(
                                    ToastKind::Info,
                                    format!("Modelo {} ({}) removido.", model, quant.label()),
                                );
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
        }
        TierStatus::Partial { .. } => {
            let state_dl = state.clone();
            let tracker_dl = tracker.clone();
            let m_dl = model_id.clone();
            actions = actions.child(small_action_button(
                format!("{id_base}-download"),
                "Baixar",
                palette.primary,
                palette.primary_fg,
                palette.primary,
                busy,
                cx.listener(move |_view, _ev, _window, cx| {
                    if state_dl.read(cx).is_busy() {
                        return;
                    }
                    let model = m_dl.clone();
                    tracker_dl.update(cx, |t, _cx| {
                        t.active_model = Some(model.as_str().to_string());
                        t.active_quant = Some(quant);
                    });
                    state_dl.update(cx, |s, cx| {
                        if let Err(err) = s.bridge.model_action(
                            ModelAction::Download,
                            Some(model),
                            Some(quant),
                            None,
                        ) {
                            s.error = Some(err.clone());
                            s.push_toast(ToastKind::Error, err);
                        }
                        cx.notify();
                    });
                }),
            ));

            let state_del = state.clone();
            let m_del = model_id.clone();
            actions = actions.child(small_action_button(
                format!("{id_base}-delete"),
                "Excluir",
                palette.card,
                palette.destructive,
                palette.destructive,
                busy,
                cx.listener(move |_view, _ev, _window, cx| {
                    if state_del.read(cx).is_busy() {
                        return;
                    }
                    let model = m_del.clone();
                    state_del.update(cx, |s, cx| {
                        if let Err(err) = s.bridge.model_action(
                            ModelAction::Delete,
                            Some(model),
                            Some(quant),
                            None,
                        ) {
                            s.error = Some(err.clone());
                            s.push_toast(ToastKind::Error, err);
                        }
                        cx.notify();
                    });
                }),
            ));
        }
        TierStatus::Available { .. } => {
            let state_dl = state.clone();
            let tracker_dl = tracker.clone();
            let m = model_id.clone();
            actions = actions.child(small_action_button(
                format!("{id_base}-download"),
                "Baixar",
                palette.primary,
                palette.primary_fg,
                palette.primary,
                busy,
                cx.listener(move |_view, _ev, _window, cx| {
                    if state_dl.read(cx).is_busy() {
                        return;
                    }
                    let model = m.clone();
                    tracker_dl.update(cx, |t, _cx| {
                        t.active_model = Some(model.as_str().to_string());
                        t.active_quant = Some(quant);
                    });
                    state_dl.update(cx, |s, cx| {
                        if let Err(err) = s.bridge.model_action(
                            ModelAction::Download,
                            Some(model),
                            Some(quant),
                            None,
                        ) {
                            s.error = Some(err.clone());
                            s.push_toast(ToastKind::Error, err);
                        }
                        cx.notify();
                    });
                }),
            ));
        }
        TierStatus::Downloading => {}
    }

    div()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .bg(row_bg)
        .border_1()
        .border_color(palette.border)
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(left)
        .child(actions)
}

fn render_remote_models(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let active_profile: Option<EngineProfile> = {
        let s = state.read(cx);
        let active_id = s.active_engine_id();
        s.snapshot
            .engines
            .as_ref()
            .and_then(|e| e.profiles.iter().find(|p| p.id == active_id).cloned())
    };
    let palette = state.read(cx).palette();
    let busy = state.read(cx).is_busy();

    let Some(profile) = active_profile else {
        return page_card(palette)
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.fg)
                    .child("Nenhum perfil de API ativo encontrado"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted_fg)
                    .child("Configure ou selecione um motor na página Motores."),
            )
            .into_any_element();
    };

    let ui = window.use_keyed_state("remote-models-ui-state", cx, |window, cx| {
        RemoteModelsUiState::new(profile.id.clone(), window, cx)
    });
    ui.update(cx, |st, cx| {
        st.reset_for_profile(profile.id.clone(), window, cx);
    });

    let (
        search_input,
        manual_input,
        search_query,
        manual_value,
        models,
        has_queried,
        models_error,
        test_result,
        test_error,
    ) = {
        let st = ui.read(cx);
        let q = st.search_input.read(cx).value().to_string();
        let m = st.manual_input.read(cx).value().to_string();
        (
            st.search_input.clone(),
            st.manual_input.clone(),
            q,
            m,
            st.models.clone(),
            st.has_queried,
            st.models_error.clone(),
            st.test_result.clone(),
            st.test_error.clone(),
        )
    };

    let filtered = filter_remote_models(&models, &search_query);
    let current_model_display = if profile.model.trim().is_empty() {
        "Nenhum modelo selecionado".to_string()
    } else {
        profile.model.clone()
    };

    // Active connection header card
    let state_fetch = state.clone();
    let ui_fetch = ui.clone();
    let profile_id_fetch = profile.id.clone();

    let state_test = state.clone();
    let ui_test = ui.clone();
    let profile_id_test = profile.id.clone();

    let header_card = page_card(palette)
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_start()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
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
                                        .text_base()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.fg)
                                        .child(SharedString::from(profile.name.clone())),
                                )
                                .child(pill_badge(
                                    provider_label(profile.provider),
                                    palette.secondary,
                                    palette.secondary_fg,
                                ))
                                .child(pill_badge(
                                    protocol_label(profile.protocol),
                                    palette.muted,
                                    palette.muted_fg,
                                )),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted_fg)
                                .child(SharedString::from(format!(
                                    "Endpoint: {} · Modelo atual: {}",
                                    profile.base_url, current_model_display
                                ))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(action_button(
                            "remote-fetch-models",
                            "Consultar modelos",
                            palette,
                            true,
                            false,
                            cx.listener(move |_view, _ev, _window, cx| {
                                let bridge = state_fetch.read(cx).bridge.clone();
                                let res = bridge.engine_models(profile_id_fetch.clone());
                                ui_fetch.update(cx, |st, cx| {
                                    st.has_queried = true;
                                    match res {
                                        Ok(list) => {
                                            st.models = list;
                                            st.models_error = None;
                                        }
                                        Err(err) => {
                                            st.models_error = Some(err);
                                        }
                                    }
                                    cx.notify();
                                });
                            }),
                        ))
                        .child(action_button(
                            "remote-test-engine",
                            "Testar com áudio sintético",
                            palette,
                            false,
                            busy,
                            cx.listener(move |_view, _ev, _window, cx| {
                                if state_test.read(cx).is_busy() {
                                    return;
                                }
                                let bridge = state_test.read(cx).bridge.clone();
                                let res = bridge.test_engine(profile_id_test.clone());
                                ui_test.update(cx, |st, cx| {
                                    match res {
                                        Ok(result) => {
                                            st.test_result = Some(result);
                                            st.test_error = None;
                                        }
                                        Err(err) => {
                                            st.test_result = None;
                                            st.test_error = Some(err);
                                        }
                                    }
                                    cx.notify();
                                });
                            }),
                        )),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.warning)
                .child("Aviso: o teste com áudio sintético nunca é executado automaticamente e pode gerar cobrança no provedor configurado."),
        );

    // Test result / error banner
    let mut root = div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .w_full()
        .child(header_card);

    if let Some(res) = test_result {
        let usage_text = res.usage.as_ref().map(|u| {
            let mut parts = Vec::new();
            if let Some(inp) = u.input_tokens {
                parts.push(format!("in: {inp} tok"));
            }
            if let Some(out) = u.output_tokens {
                parts.push(format!("out: {out} tok"));
            }
            if let Some(total) = u.total_tokens {
                parts.push(format!("total: {total} tok"));
            }
            if let Some(secs) = u.audio_seconds {
                parts.push(format!("áudio: {secs:.1}s"));
            }
            if let Some(cost) = u.estimated_cost_usd {
                parts.push(format!("est.: US$ {cost:.6}"));
            }
            if parts.is_empty() {
                "Uso reportado pelo provedor.".to_string()
            } else {
                parts.join(" · ")
            }
        });

        let mut card = page_card(palette)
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
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.success)
                            .child("Resultado do teste com áudio sintético"),
                    )
                    .child(pill_badge(
                        format!("{} · {:.2}s", res.model, res.elapsed),
                        palette.accent,
                        palette.accent_fg,
                    )),
            )
            .child(
                div()
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(palette.muted)
                    .text_sm()
                    .text_color(palette.fg)
                    .child(SharedString::from(res.text)),
            );

        if let Some(usage) = usage_text {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(palette.muted_fg)
                    .child(SharedString::from(usage)),
            );
        }

        root = root.child(card);
    }

    if let Some(err) = test_error {
        root = root.child(
            page_card(palette)
                .border_color(palette.destructive)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.destructive)
                        .child("Falha no teste com áudio sintético"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.fg)
                        .child(SharedString::from(err)),
                ),
        );
    }

    // Manual model ID + Search filter + Returned list
    let state_manual = state.clone();
    let profile_manual = profile.clone();
    let manual_trimmed = manual_value.trim().to_string();
    let manual_disabled = busy || manual_trimmed.is_empty();

    let mut browser_card = page_card(palette)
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
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.fg)
                        .child("Modelos disponíveis no provedor"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.muted_fg)
                        .child("Todos os modelos retornados são exibidos sem filtro de compatibilidade."),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(220.0))
                        .child(Input::new(&search_input)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(220.0))
                        .child(Input::new(&manual_input)),
                )
                .child(action_button(
                    "remote-use-manual-model",
                    "Usar modelo",
                    palette,
                    true,
                    manual_disabled,
                    cx.listener(move |_view, _ev, _window, cx| {
                        let chosen = manual_trimmed.clone();
                        if chosen.is_empty() || state_manual.read(cx).is_busy() {
                            return;
                        }
                        apply_remote_model_selection(&state_manual, &profile_manual, &chosen, cx);
                    }),
                )),
        );

    if let Some(err) = models_error {
        browser_card = browser_card.child(
            div()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(palette.muted)
                .border_1()
                .border_color(palette.destructive)
                .text_xs()
                .text_color(palette.destructive)
                .child(SharedString::from(err)),
        );
    }

    if !has_queried && models.is_empty() {
        browser_card = browser_card.child(
            div()
                .py(px(16.0))
                .text_xs()
                .text_color(palette.muted_fg)
                .child("Clique em \"Consultar modelos\" para listar os modelos disponíveis neste provedor ou informe o ID manualmente acima."),
        );
    } else if filtered.is_empty() {
        browser_card = browser_card.child(
            div()
                .py(px(16.0))
                .text_xs()
                .text_color(palette.muted_fg)
                .child(if models.is_empty() {
                    "O provedor não retornou modelos."
                } else {
                    "Nenhum modelo corresponde ao filtro atual."
                }),
        );
    } else {
        let mut list = div().flex().flex_col().gap(px(6.0)).w_full();
        for (idx, model) in filtered.into_iter().enumerate() {
            let is_selected = profile.model == model.id;
            let state_pick = state.clone();
            let profile_pick = profile.clone();
            let model_id_pick = model.id.clone();

            list = list.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!(
                        "remote-model-{idx}-{}",
                        model.id
                    ))))
                    .cursor_pointer()
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(8.0))
                    .bg(if is_selected {
                        palette.accent
                    } else {
                        palette.muted
                    })
                    .border_1()
                    .border_color(if is_selected {
                        palette.primary
                    } else {
                        palette.border
                    })
                    .hover(|st| st.bg(palette.secondary))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .on_click(cx.listener(move |_view, _ev, _window, cx| {
                        if state_pick.read(cx).is_busy() {
                            return;
                        }
                        apply_remote_model_selection(
                            &state_pick,
                            &profile_pick,
                            &model_id_pick,
                            cx,
                        );
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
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
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(palette.fg)
                                            .child(SharedString::from(model.id.clone())),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.muted_fg)
                                            .child(SharedString::from(model.name.clone())),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.muted_fg)
                                    .child(SharedString::from(
                                        model.description.clone().unwrap_or_default(),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if is_selected {
                                palette.primary
                            } else {
                                palette.muted_fg
                            })
                            .child(if is_selected {
                                "Selecionado"
                            } else {
                                "Usar"
                            }),
                    ),
            );
        }
        browser_card = browser_card.child(list);
    }

    root.child(browser_card).into_any_element()
}

/// Applies the selected remote model ID via `apply_engine` so saved OS keyring secrets are never wiped.
fn apply_remote_model_selection(
    state: &Entity<AppState>,
    base_profile: &EngineProfile,
    model_id: &str,
    cx: &mut Context<VoztraApp>,
) {
    let mut updated = base_profile.clone();
    updated.model = model_id.to_string();
    state.update(cx, |s, cx| {
        match s.bridge.apply_engine(updated, None) {
            Ok(()) => {
                s.push_toast(
                    ToastKind::Success,
                    format!("Modelo remoto aplicado: {model_id}"),
                );
            }
            Err(err) => {
                s.error = Some(err.clone());
                s.push_toast(ToastKind::Error, err);
            }
        }
        cx.notify();
    });
}

fn section_header(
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

fn pill_badge(
    text: impl Into<SharedString>,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
) -> impl IntoElement {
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

fn indeterminate_progress_bar(width: gpui::Pixels, palette: VoztraTheme) -> impl IntoElement {
    div()
        .w(width)
        .h(px(6.0))
        .rounded_full()
        .bg(palette.free_usage)
        .overflow_hidden()
        .flex()
        .flex_row()
        .child(div().w(relative(0.28)).h_full().bg(palette.free_usage))
        .child(
            div()
                .w(relative(0.42))
                .h_full()
                .rounded_full()
                .bg(palette.primary),
        )
}

fn action_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    palette: VoztraTheme,
    primary: bool,
    disabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let (bg, fg, border) = if primary {
        (palette.primary, palette.primary_fg, palette.primary)
    } else {
        (palette.secondary, palette.secondary_fg, palette.border)
    };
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

fn small_action_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    border: gpui::Hsla,
    disabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let mut btn = div()
        .id(ElementId::Name(id.into()))
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(6.0))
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
        btn = btn.opacity(0.45);
    } else {
        btn = btn.cursor_pointer().on_click(on_click);
    }
    btn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_builtin_models_always_contains_all_eight_models() {
        let partial_catalog = vec![ModelEntry {
            name: "Small".to_string(),
            id: ModelId::Small,
            bytes: 488 * 1024 * 1024,
            installed: true,
            partial: false,
            download_bytes: 264 * 1024 * 1024,
            estimated: false,
            custom: false,
            quantizations: vec![QuantizationStatus {
                quantization: ModelQuantization::Q8_0,
                installed: true,
                partial: false,
                bytes: 264 * 1024 * 1024,
                download_bytes: 264 * 1024 * 1024,
                path: None,
            }],
            error: None,
        }];

        let merged = merged_builtin_models(&partial_catalog);
        assert_eq!(merged.len(), 8);
        assert_eq!(
            merged.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec![
                "tiny",
                "base",
                "small",
                "medium",
                "large-v1",
                "large-v2",
                "large-v3",
                "turbo"
            ]
        );
        let small = merged.iter().find(|m| m.id == ModelId::Small).unwrap();
        assert!(small.installed);
        assert_eq!(small.quantizations.len(), 1);
    }

    #[test]
    fn disk_usage_counts_installed_and_partial_quantizations_only() {
        let models = vec![
            ModelEntry {
                name: "Small".to_string(),
                id: ModelId::Small,
                bytes: 488,
                installed: true,
                partial: false,
                download_bytes: 488,
                estimated: false,
                custom: false,
                quantizations: vec![
                    QuantizationStatus {
                        quantization: ModelQuantization::Q5_1,
                        installed: true,
                        partial: false,
                        bytes: 100,
                        download_bytes: 100,
                        path: None,
                    },
                    QuantizationStatus {
                        quantization: ModelQuantization::Q8_0,
                        installed: false,
                        partial: true,
                        bytes: 40,
                        download_bytes: 200,
                        path: None,
                    },
                    QuantizationStatus {
                        quantization: ModelQuantization::F16,
                        installed: false,
                        partial: false,
                        bytes: 0,
                        download_bytes: 488,
                        path: None,
                    },
                ],
                error: None,
            },
            ModelEntry {
                name: "Custom GGML".to_string(),
                id: ModelId::Custom("my-model".to_string()),
                bytes: 250,
                installed: true,
                partial: false,
                download_bytes: 250,
                estimated: false,
                custom: true,
                quantizations: Vec::new(),
                error: None,
            },
        ];

        assert_eq!(total_disk_usage_bytes(&models), 390);
        assert_eq!(total_installed_variants(&models), 2);
        assert_eq!(custom_models(&models).len(), 1);
    }

    #[test]
    fn resolve_tier_status_prioritizes_downloading_and_handles_missing_metadata() {
        let entry = ModelEntry {
            name: "Base".to_string(),
            id: ModelId::Base,
            bytes: 148 * 1024 * 1024,
            installed: false,
            partial: false,
            download_bytes: 148 * 1024 * 1024,
            estimated: true,
            custom: false,
            quantizations: vec![QuantizationStatus {
                quantization: ModelQuantization::Q5_0,
                installed: false,
                partial: true,
                bytes: 12,
                download_bytes: 50,
                path: None,
            }],
            error: None,
        };

        assert_eq!(
            resolve_tier_status(&entry, ModelQuantization::Q5_0, true),
            TierStatus::Downloading
        );
        assert_eq!(
            resolve_tier_status(&entry, ModelQuantization::Q5_0, false),
            TierStatus::Partial {
                bytes: 12,
                expected_bytes: 50
            }
        );
        let expected_f16 = estimate_quantized_memory(&ModelId::Base, ModelQuantization::F16).model_bytes;
        assert_eq!(
            resolve_tier_status(&entry, ModelQuantization::F16, false),
            TierStatus::Available {
                expected_bytes: expected_f16
            }
        );
    }

    #[test]
    fn remote_model_filter_never_excludes_by_compatibility() {
        let models = vec![
            RemoteModel {
                id: "gpt-4o-transcribe".to_string(),
                name: "GPT-4o Transcribe".to_string(),
                description: Some("Audio model".to_string()),
            },
            RemoteModel {
                id: "dall-e-3".to_string(),
                name: "DALL-E 3".to_string(),
                description: Some("Image generation".to_string()),
            },
            RemoteModel {
                id: "gemini-2.5-flash".to_string(),
                name: "Gemini 2.5 Flash".to_string(),
                description: None,
            },
        ];

        assert_eq!(filter_remote_models(&models, "").len(), 3);
        assert_eq!(filter_remote_models(&models, "dall-e").len(), 1);
        assert_eq!(filter_remote_models(&models, "audio").len(), 1);
        assert_eq!(filter_remote_models(&models, "FLASH").len(), 1);
    }
}
