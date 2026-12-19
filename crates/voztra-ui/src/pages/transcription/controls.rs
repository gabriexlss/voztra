//! Top Engine & Model Control Card (Whisper local with QuantSlider + lock state,
//! or Remote API card with Live Microphone panel).

use gpui::{
    Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};
use voztra_protocol::{DeviceKind, ModelAction, ModelState};

use crate::components::quant_slider::render_quant_slider;
use crate::pages::page_card;
use crate::pages::transcription::{
    LANGUAGE_PRESETS, TranscriptionGlobal, active_remote_profile, available_models,
    is_model_any_installed, is_model_locked, is_quant_installed, model_state_key, protocol_label,
    status_pill, tr,
};
use crate::shell::VoztraApp;
use crate::state::{AppState, PageId, ToastKind};
use crate::theme::layout;

/// Renders either the local Whisper control card or the active remote API card.
pub(super) fn render_controls_card(
    state: &Entity<AppState>,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let is_local = state.read(cx).is_local_engine();
    if is_local {
        render_whisper_card(state, cx).into_any_element()
    } else {
        render_remote_card(state, cx).into_any_element()
    }
}

fn render_whisper_card(state: &Entity<AppState>, cx: &mut Context<VoztraApp>) -> impl IntoElement {
    let (
        palette,
        model_state,
        locked,
        transition_busy,
        op_busy,
        job_busy,
        selected_model,
        selected_device,
        selected_lang,
        selected_threads,
        max_threads,
        vad_enabled,
        quant_installed,
        models,
        devices,
        state_label,
        card_title,
        lock_hint,
        model_label,
        device_label,
        threads_label,
        lang_label,
        vad_label,
        not_installed_badge,
        download_cta,
        load_label,
        unload_label,
    ) = {
        let s = state.read(cx);
        let model_state = s.snapshot.model_state;
        let selected_model = s.options.model.clone();
        let selected_quant = s.selected_quantization();
        let models: Vec<_> = available_models(&s.snapshot)
            .into_iter()
            .map(|id| {
                let installed = is_model_any_installed(&s.snapshot, &id);
                (id, installed)
            })
            .collect();
        let devices = if s.snapshot.devices.is_empty() {
            vec![("cpu".to_string(), "CPU".to_string(), false)]
        } else {
            s.snapshot
                .devices
                .iter()
                .map(|d| (d.id.clone(), d.name.clone(), d.kind == DeviceKind::Gpu))
                .collect()
        };
        (
            s.palette(),
            model_state,
            is_model_locked(model_state),
            matches!(model_state, ModelState::Loading | ModelState::Unloading),
            s.snapshot.operation.is_some(),
            s.snapshot.jobs.iter().any(|j| {
                matches!(
                    j.status,
                    voztra_protocol::JobStatus::Running | voztra_protocol::JobStatus::Queued
                )
            }),
            selected_model.clone(),
            s.options.device.clone(),
            s.options.language.clone(),
            s.options.threads.clamp(1, s.snapshot.threads.max(1)),
            s.snapshot.threads.max(1),
            s.options.vad,
            is_quant_installed(&s.snapshot, &selected_model, selected_quant),
            models,
            devices,
            s.t(model_state_key(model_state)).to_string(),
            s.t("shell.engine_local").to_string(),
            tr(
                &s.i18n,
                "transcription.model_locked_hint",
                "Descarregue o modelo para alterar modelo, quantização, dispositivo ou threads.",
                "Unload the model to change model, quantization, device, or threads.",
            ),
            tr(&s.i18n, "transcription.model_label", "Modelo", "Model"),
            tr(
                &s.i18n,
                "transcription.device_label",
                "Dispositivo",
                "Device",
            ),
            s.t("settings.threads").to_string(),
            tr(
                &s.i18n,
                "transcription.language_label",
                "Idioma",
                "Language",
            ),
            s.t("settings.vad").to_string(),
            tr(
                &s.i18n,
                "transcription.quant_missing_badge",
                "Quantização não baixada",
                "Quantization not downloaded",
            ),
            tr(
                &s.i18n,
                "transcription.go_to_models",
                "Baixar em Modelos",
                "Download in Models",
            ),
            s.t("model.load").to_string(),
            s.t("model.unload").to_string(),
        )
    };

    let state_dot = match model_state {
        ModelState::Loaded => palette.success,
        ModelState::Loading | ModelState::Unloading => palette.warning,
        ModelState::Unloaded => palette.muted_fg,
    };

    let action_is_unload = model_state == ModelState::Loaded;
    let action_disabled = if action_is_unload {
        transition_busy || op_busy || job_busy
    } else {
        transition_busy || op_busy || job_busy || !quant_installed
    };

    // Model selector pills
    let mut model_pills = div().flex().flex_row().flex_wrap().gap(px(6.0)).w_full();
    for (model_id, installed) in models {
        let is_selected = model_id == selected_model;
        let state_handle = state.clone();
        let target_model = model_id.clone();
        let elem_id = ElementId::Name(SharedString::from(format!(
            "transcribe-model-{}",
            model_id.as_str()
        )));

        model_pills = model_pills.child(
            div()
                .id(elem_id)
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(if is_selected {
                    palette.primary
                } else {
                    palette.muted
                })
                .border_1()
                .border_color(if is_selected {
                    palette.primary
                } else {
                    palette.border
                })
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .text_xs()
                .font_weight(if is_selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if is_selected {
                    palette.primary_fg
                } else {
                    palette.fg
                })
                .when_locked(
                    locked,
                    |d| d.opacity(0.6),
                    |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(move |_view, _ev, _window, cx| {
                                state_handle.update(cx, |s, cx| {
                                    if !is_model_locked(s.snapshot.model_state) {
                                        s.options.model = target_model.clone();
                                        cx.notify();
                                    }
                                });
                            }))
                    },
                )
                .child(div().size(px(6.0)).rounded_full().bg(if installed {
                    if is_selected {
                        palette.primary_fg
                    } else {
                        palette.success
                    }
                } else if is_selected {
                    palette.primary_fg.opacity(0.45)
                } else {
                    palette.border
                }))
                .child(SharedString::from(model_id.as_str().to_string())),
        );
    }

    // Device pills
    let mut device_pills = div().flex().flex_row().flex_wrap().gap(px(6.0));
    for (dev_id, dev_name, is_gpu) in devices {
        let is_selected = selected_device == dev_id;
        let state_handle = state.clone();
        let target_dev = dev_id.clone();
        let elem_id = ElementId::Name(SharedString::from(format!("transcribe-device-{dev_id}")));
        let label = if is_gpu {
            format!("GPU · {dev_name}")
        } else {
            dev_name
        };

        device_pills = device_pills.child(
            div()
                .id(elem_id)
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(if is_selected {
                    palette.secondary
                } else {
                    palette.muted
                })
                .border_1()
                .border_color(if is_selected {
                    palette.primary
                } else {
                    palette.border
                })
                .text_xs()
                .font_weight(if is_selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_selected {
                    palette.secondary_fg
                } else {
                    palette.fg
                })
                .when_locked(
                    locked,
                    |d| d.opacity(0.6),
                    |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(move |_view, _ev, _window, cx| {
                                state_handle.update(cx, |s, cx| {
                                    if !is_model_locked(s.snapshot.model_state) {
                                        s.options.device = target_dev.clone();
                                        cx.notify();
                                    }
                                });
                            }))
                    },
                )
                .child(SharedString::from(label)),
        );
    }

    // Language pills (always editable even while model is loaded)
    let mut lang_pills = div().flex().flex_row().flex_wrap().gap(px(4.0));
    for (code, label) in LANGUAGE_PRESETS {
        let is_selected = selected_lang == code;
        let state_handle = state.clone();
        let elem_id = ElementId::Name(SharedString::from(format!("transcribe-lang-{code}")));
        lang_pills = lang_pills.child(
            div()
                .id(elem_id)
                .cursor_pointer()
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .bg(if is_selected {
                    palette.primary
                } else {
                    palette.muted
                })
                .border_1()
                .border_color(if is_selected {
                    palette.primary
                } else {
                    palette.border
                })
                .text_xs()
                .font_weight(if is_selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_selected {
                    palette.primary_fg
                } else {
                    palette.fg
                })
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    state_handle.update(cx, |s, cx| {
                        s.options.language = code.to_string();
                        cx.notify();
                    });
                }))
                .child(SharedString::from(label)),
        );
    }

    // QuantSlider wrapper with transparent occluding overlay when locked
    let mut slider_box = div().relative().w_full().child(render_quant_slider(
        state,
        &selected_model,
        "transcribe-quant",
        cx,
    ));
    if locked {
        slider_box = slider_box.opacity(0.72).child(
            div()
                .id("transcribe-quant-lock-overlay")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .on_click(cx.listener(|_view, _ev, _window, cx| {
                    cx.stop_propagation();
                })),
        );
    }

    let state_load = state.clone();
    let state_dec = state.clone();
    let state_inc = state.clone();
    let state_vad = state.clone();
    let state_models = state.clone();

    let header = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.fg)
                        .child(SharedString::from(card_title)),
                )
                .child(
                    div()
                        .px(px(10.0))
                        .py(px(3.0))
                        .rounded_full()
                        .bg(palette.muted)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().size(px(7.0)).rounded_full().bg(state_dot))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.fg)
                                .child(SharedString::from(state_label)),
                        ),
                ),
        )
        .child(
            div()
                .id("transcribe-model-load-btn")
                .h(px(36.0))
                .px(px(14.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(if action_is_unload {
                    palette.secondary
                } else {
                    palette.primary
                })
                .text_color(if action_is_unload {
                    palette.secondary_fg
                } else {
                    palette.primary_fg
                })
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .flex()
                .items_center()
                .justify_center()
                .when_locked(
                    action_disabled,
                    |d| d.opacity(0.5),
                    |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(move |_view, _ev, _window, cx| {
                                state_load.update(cx, |s, cx| {
                                    let res = if s.snapshot.model_state == ModelState::Loaded {
                                        s.bridge.model_action(ModelAction::Unload, None, None, None)
                                    } else {
                                        let opts = s.options.clone();
                                        let q = s.selected_quantization();
                                        s.bridge.model_action(
                                            ModelAction::Load,
                                            Some(opts.model.clone()),
                                            Some(q),
                                            Some(opts),
                                        )
                                    };
                                    if let Err(err) = res {
                                        s.error = Some(err.clone());
                                        s.push_toast(ToastKind::Error, err);
                                    }
                                    cx.notify();
                                });
                            }))
                    },
                )
                .child(SharedString::from(if action_is_unload {
                    unload_label
                } else {
                    load_label
                })),
        );

    let mut card = page_card(palette)
        .child(header)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.muted_fg)
                        .child(SharedString::from(model_label)),
                )
                .child(model_pills),
        )
        .child(slider_box);

    if !quant_installed {
        card = card.child(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.muted)
                .border_1()
                .border_color(palette.warning)
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.warning)
                        .child(SharedString::from(not_installed_badge)),
                )
                .child(
                    div()
                        .id("transcribe-go-models")
                        .cursor_pointer()
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(8.0))
                        .bg(palette.primary)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.primary_fg)
                        .on_click(cx.listener(move |_view, _ev, _window, cx| {
                            state_models.update(cx, |s, cx| {
                                s.set_page(PageId::Models);
                                cx.notify();
                            });
                        }))
                        .child(SharedString::from(download_cta)),
                ),
        );
    }

    if locked {
        card = card.child(
            div()
                .text_xs()
                .text_color(palette.warning)
                .child(SharedString::from(lock_hint)),
        );
    }

    let threads_control = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.muted_fg)
                .child(SharedString::from(threads_label)),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .id("transcribe-threads-dec")
                        .size(px(28.0))
                        .rounded(px(8.0))
                        .bg(palette.muted)
                        .border_1()
                        .border_color(palette.border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.fg)
                        .when_locked(
                            locked || selected_threads <= 1,
                            |d| d.opacity(0.45),
                            |d| {
                                d.cursor_pointer().on_click(cx.listener(
                                    move |_view, _ev, _window, cx| {
                                        state_dec.update(cx, |s, cx| {
                                            if !is_model_locked(s.snapshot.model_state)
                                                && s.options.threads > 1
                                            {
                                                s.options.threads -= 1;
                                                cx.notify();
                                            }
                                        });
                                    },
                                ))
                            },
                        )
                        .child("−"),
                )
                .child(
                    div()
                        .min_w(px(40.0))
                        .text_center()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.fg)
                        .child(SharedString::from(format!(
                            "{selected_threads}/{max_threads}"
                        ))),
                )
                .child(
                    div()
                        .id("transcribe-threads-inc")
                        .size(px(28.0))
                        .rounded(px(8.0))
                        .bg(palette.muted)
                        .border_1()
                        .border_color(palette.border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.fg)
                        .when_locked(
                            locked || selected_threads >= max_threads,
                            |d| d.opacity(0.45),
                            |d| {
                                d.cursor_pointer().on_click(cx.listener(
                                    move |_view, _ev, _window, cx| {
                                        state_inc.update(cx, |s, cx| {
                                            let cap = s.snapshot.threads.max(1);
                                            if !is_model_locked(s.snapshot.model_state)
                                                && s.options.threads < cap
                                            {
                                                s.options.threads += 1;
                                                cx.notify();
                                            }
                                        });
                                    },
                                ))
                            },
                        )
                        .child("+"),
                ),
        );

    let vad_switch = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.muted_fg)
                .child(SharedString::from(vad_label)),
        )
        .child(
            div()
                .id("transcribe-vad-toggle")
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .py(px(4.0))
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    state_vad.update(cx, |s, cx| {
                        s.options.vad = !s.options.vad;
                        cx.notify();
                    });
                }))
                .child(
                    div()
                        .w(px(36.0))
                        .h(px(20.0))
                        .rounded_full()
                        .p(px(2.0))
                        .bg(if vad_enabled {
                            palette.primary
                        } else {
                            palette.muted
                        })
                        .border_1()
                        .border_color(if vad_enabled {
                            palette.primary
                        } else {
                            palette.border
                        })
                        .flex()
                        .flex_row()
                        .when_locked(!vad_enabled, |d| d.justify_start(), |d| d.justify_end())
                        .child(div().size(px(14.0)).rounded_full().bg(if vad_enabled {
                            palette.primary_fg
                        } else {
                            palette.muted_fg
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.fg)
                        .child(if vad_enabled { "ON" } else { "OFF" }),
                ),
        );

    card.child(
        div()
            .w_full()
            .pt(px(8.0))
            .border_t_1()
            .border_color(palette.border)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_start()
            .justify_between()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.muted_fg)
                            .child(SharedString::from(device_label)),
                    )
                    .child(device_pills),
            )
            .child(threads_control)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.muted_fg)
                            .child(SharedString::from(lang_label)),
                    )
                    .child(lang_pills),
            )
            .child(vad_switch),
    )
}

fn render_remote_card(state: &Entity<AppState>, cx: &mut Context<VoztraApp>) -> impl IntoElement {
    let (palette, profile, is_live, manage_label, api_hint, mic_recording, mic_starting) = {
        let s = state.read(cx);
        let profile = active_remote_profile(s).cloned();
        let is_live = profile.as_ref().is_some_and(|p| p.protocol.is_live());
        (
            s.palette(),
            profile,
            is_live,
            s.t("shell.manage_engines").to_string(),
            s.t("shell.privacy_api").to_string(),
            s.mic_recording,
            s.mic_starting,
        )
    };

    if is_live && !cx.global::<TranscriptionGlobal>().mic_loaded {
        let res = state.read(cx).bridge.list_microphones();
        let g = cx.global_mut::<TranscriptionGlobal>();
        g.mic_loaded = true;
        match res {
            Ok(devices) => {
                g.selected_mic_id = devices
                    .iter()
                    .find(|d| d.is_default)
                    .or_else(|| devices.first())
                    .map(|d| d.id.clone());
                g.mic_devices = devices;
                g.mic_error = None;
            }
            Err(err) => {
                g.mic_devices.clear();
                g.mic_error = Some(err);
            }
        }
    }

    let state_engines = state.clone();
    let conn_name = profile
        .as_ref()
        .map(|p| p.name.clone())
        .unwrap_or_else(|| state.read(cx).active_engine_label());
    let proto = profile
        .as_ref()
        .map(|p| protocol_label(p.protocol))
        .unwrap_or("API");
    let model_id = profile
        .as_ref()
        .map(|p| p.model.trim())
        .filter(|m| !m.is_empty())
        .unwrap_or("default")
        .to_string();

    let mut card = page_card(palette)
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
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
                                .child(SharedString::from(conn_name)),
                        )
                        .child(status_pill(proto, palette.secondary, palette.secondary_fg))
                        .child(status_pill(model_id, palette.muted, palette.fg)),
                )
                .child(
                    div()
                        .id("transcribe-manage-engines")
                        .cursor_pointer()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(layout::RADIUS_PX))
                        .bg(palette.muted)
                        .border_1()
                        .border_color(palette.border)
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.fg)
                        .on_click(cx.listener(move |_view, _ev, _window, cx| {
                            state_engines.update(cx, |s, cx| {
                                s.set_page(PageId::Engines);
                                cx.notify();
                            });
                        }))
                        .child(SharedString::from(manage_label)),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(SharedString::from(api_hint)),
        );

    if is_live {
        card = card.child(render_live_mic_panel(
            state,
            mic_recording,
            mic_starting,
            cx,
        ));
    }

    card
}

fn render_live_mic_panel(
    state: &Entity<AppState>,
    mic_recording: bool,
    mic_starting: bool,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    let palette = s.palette();
    let title = tr(
        &s.i18n,
        "transcription.mic_panel_title",
        "Microfone ao vivo",
        "Live microphone",
    );
    let refresh_label = s.t("common.refresh").to_string();
    let start_label = s.t("shell.start_mic").to_string();
    let finish_label = tr(
        &s.i18n,
        "transcription.finish_mic",
        "Finalizar gravação",
        "Finish recording",
    );
    let cancel_label = s.t("common.cancel").to_string();
    let live_label = tr(&s.i18n, "transcription.live_badge", "AO VIVO", "LIVE");
    let no_mics = tr(
        &s.i18n,
        "transcription.no_microphones",
        "Nenhum microfone encontrado.",
        "No microphones found.",
    );
    let default_tag = tr(&s.i18n, "transcription.mic_default", "Padrão", "Default");
    let busy = s.is_busy() && !mic_recording;

    let (devices, selected_id, mic_error) = {
        let g = cx.global::<TranscriptionGlobal>();
        (
            g.mic_devices.clone(),
            g.selected_mic_id.clone(),
            g.mic_error.clone(),
        )
    };

    let mut device_row = div().flex().flex_row().flex_wrap().gap(px(6.0));
    if devices.is_empty() {
        device_row = device_row.child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(SharedString::from(mic_error.unwrap_or(no_mics))),
        );
    } else {
        for dev in devices {
            let is_selected = selected_id.as_deref() == Some(dev.id.as_str());
            let dev_id = dev.id.clone();
            let elem_id = ElementId::Name(SharedString::from(format!("transcribe-mic-{}", dev.id)));
            let label = if dev.is_default {
                format!("{} ({default_tag})", dev.name)
            } else {
                dev.name
            };
            device_row = device_row.child(
                div()
                    .id(elem_id)
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(layout::RADIUS_PX))
                    .bg(if is_selected {
                        palette.secondary
                    } else {
                        palette.muted
                    })
                    .border_1()
                    .border_color(if is_selected {
                        palette.primary
                    } else {
                        palette.border
                    })
                    .text_xs()
                    .text_color(if is_selected {
                        palette.secondary_fg
                    } else {
                        palette.fg
                    })
                    .when_locked(
                        mic_recording || mic_starting,
                        |d| d.opacity(0.6),
                        |d| {
                            d.cursor_pointer().on_click(cx.listener(
                                move |_view, _ev, _window, cx| {
                                    cx.global_mut::<TranscriptionGlobal>().selected_mic_id =
                                        Some(dev_id.clone());
                                    cx.notify();
                                },
                            ))
                        },
                    )
                    .child(SharedString::from(label)),
            );
        }
    }

    let state_refresh = state.clone();
    let state_start = state.clone();
    let state_finish = state.clone();
    let state_cancel = state.clone();

    let mut actions = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0));
    if mic_recording {
        actions = actions
            .child(
                div()
                    .id("transcribe-mic-finish")
                    .cursor_pointer()
                    .h(px(34.0))
                    .px(px(14.0))
                    .rounded(px(layout::RADIUS_PX))
                    .bg(palette.primary)
                    .text_color(palette.primary_fg)
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex()
                    .items_center()
                    .on_click(cx.listener(move |_view, _ev, _window, cx| {
                        let job_id = cx
                            .global::<TranscriptionGlobal>()
                            .active_mic_job_id
                            .clone()
                            .unwrap_or_default();
                        let res = state_finish.read(cx).bridge.finish_microphone(job_id);
                        state_finish.update(cx, |s, cx| {
                            s.mic_recording = false;
                            s.mic_starting = false;
                            if let Err(err) = res {
                                s.error = Some(err.clone());
                                s.push_toast(ToastKind::Error, err);
                            }
                            cx.notify();
                        });
                        cx.global_mut::<TranscriptionGlobal>().active_mic_job_id = None;
                    }))
                    .child(SharedString::from(finish_label)),
            )
            .child(
                div()
                    .id("transcribe-mic-cancel")
                    .cursor_pointer()
                    .h(px(34.0))
                    .px(px(14.0))
                    .rounded(px(layout::RADIUS_PX))
                    .bg(palette.muted)
                    .border_1()
                    .border_color(palette.destructive)
                    .text_color(palette.destructive)
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .flex()
                    .items_center()
                    .on_click(cx.listener(move |_view, _ev, _window, cx| {
                        let res = state_cancel.read(cx).bridge.cancel();
                        state_cancel.update(cx, |s, cx| {
                            s.mic_recording = false;
                            s.mic_starting = false;
                            if let Err(err) = res {
                                s.error = Some(err.clone());
                                s.push_toast(ToastKind::Error, err);
                            }
                            cx.notify();
                        });
                        cx.global_mut::<TranscriptionGlobal>().active_mic_job_id = None;
                    }))
                    .child(SharedString::from(cancel_label)),
            );
    } else {
        actions = actions.child(
            div()
                .id("transcribe-mic-start")
                .h(px(34.0))
                .px(px(14.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.primary)
                .text_color(palette.primary_fg)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .flex()
                .items_center()
                .when_locked(
                    busy || mic_starting,
                    |d| d.opacity(0.5),
                    |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(move |_view, _ev, _window, cx| {
                                let dev =
                                    cx.global::<TranscriptionGlobal>().selected_mic_id.clone();
                                state_start.update(cx, |s, cx| {
                                    s.mic_starting = true;
                                    cx.notify();
                                });
                                let res = state_start.read(cx).bridge.start_microphone(dev);
                                match res {
                                    Ok(job_id) => {
                                        cx.global_mut::<TranscriptionGlobal>().active_mic_job_id =
                                            Some(job_id.clone());
                                        state_start.update(cx, |s, cx| {
                                            s.mic_starting = false;
                                            s.mic_recording = true;
                                            s.selected_job_id = Some(job_id);
                                            cx.notify();
                                        });
                                    }
                                    Err(err) => {
                                        state_start.update(cx, |s, cx| {
                                            s.mic_starting = false;
                                            s.mic_recording = false;
                                            s.error = Some(err.clone());
                                            s.push_toast(ToastKind::Error, err);
                                            cx.notify();
                                        });
                                    }
                                }
                            }))
                    },
                )
                .child(SharedString::from(start_label)),
        );
    }

    div()
        .w_full()
        .p(px(12.0))
        .rounded(px(layout::RADIUS_PX))
        .bg(palette.muted)
        .border_1()
        .border_color(if mic_recording {
            palette.destructive
        } else {
            palette.border
        })
        .flex()
        .flex_col()
        .gap(px(10.0))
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
                                .child(SharedString::from(title)),
                        )
                        .when_locked(
                            !mic_recording,
                            |d| d,
                            |d| {
                                d.child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded_full()
                                        .bg(palette.destructive)
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(palette.destructive_fg)
                                        .child(SharedString::from(live_label)),
                                )
                            },
                        ),
                )
                .child(
                    div()
                        .id("transcribe-mic-refresh")
                        .cursor_pointer()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(palette.card)
                        .border_1()
                        .border_color(palette.border)
                        .text_xs()
                        .text_color(palette.fg)
                        .on_click(cx.listener(move |_view, _ev, _window, cx| {
                            let res = state_refresh.read(cx).bridge.list_microphones();
                            let g = cx.global_mut::<TranscriptionGlobal>();
                            g.mic_loaded = true;
                            match res {
                                Ok(devs) => {
                                    if g.selected_mic_id.is_none()
                                        || !devs
                                            .iter()
                                            .any(|d| Some(&d.id) == g.selected_mic_id.as_ref())
                                    {
                                        g.selected_mic_id = devs
                                            .iter()
                                            .find(|d| d.is_default)
                                            .or_else(|| devs.first())
                                            .map(|d| d.id.clone());
                                    }
                                    g.mic_devices = devs;
                                    g.mic_error = None;
                                }
                                Err(err) => {
                                    g.mic_devices.clear();
                                    g.mic_error = Some(err);
                                }
                            }
                            cx.notify();
                        }))
                        .child(SharedString::from(refresh_label)),
                ),
        )
        .child(device_row)
        .child(actions)
}

/// Tiny conditional styling helper matching `engine_switcher.rs` style.
trait BranchExt: Sized {
    fn when_locked(
        self,
        cond: bool,
        then_fn: impl FnOnce(Self) -> Self,
        else_fn: impl FnOnce(Self) -> Self,
    ) -> Self {
        if cond { then_fn(self) } else { else_fn(self) }
    }
}

impl<T> BranchExt for T {}
