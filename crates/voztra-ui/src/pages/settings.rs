//! Application settings page: Theme switcher, JSON i18n language selector,
//! auto-updater panel, and privacy/environment summary (owned by `ui-meta`).

use gpui::{
    Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, relative,
};
use gpui_component::switch::Switch;
use voztra_protocol::{UpdateCommand, UpdateMode, UpdateState, UpdateStatus};

use crate::components::format_bytes_gib;
use crate::pages::news::embedded_release_notes;
use crate::pages::page_card;
use crate::shell::VoztraApp;
use crate::state::{AppState, PageId, ToastKind};
use crate::theme::{ThemeMode, VoztraTheme, layout, sync_gpui_theme};

const REPO_URL: &str = "https://github.com/gabriexlss/voztra";
const DOCS_URL: &str = "https://github.com/gabriexlss/voztra#readme";
const RELEASES_URL: &str = "https://github.com/gabriexlss/voztra/releases";
const ISSUES_URL: &str = "https://github.com/gabriexlss/voztra/issues";

/// Renders the Settings page.
pub fn render_settings(
    state: &Entity<AppState>,
    _window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    let palette = s.palette();

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .w_full()
        .child(render_appearance_card(state, palette, cx))
        .child(render_language_card(state, palette, cx))
        .child(render_updates_panel(state, palette, cx))
        .child(render_privacy_card(state, palette, cx))
}

fn render_appearance_card(
    state: &Entity<AppState>,
    palette: VoztraTheme,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    let is_en = s.i18n.locale().starts_with("en");
    let current_mode = s.theme_mode;
    let title = s.t("settings.theme").to_string();
    let light_label = s.t("settings.theme_light").to_string();
    let dark_label = s.t("settings.theme_dark").to_string();
    let desc = tr(
        s.t("settings.theme_desc"),
        if is_en {
            "Choose between high-clarity light or low-glare dark appearance."
        } else {
            "Escolha entre aparência clara de alta nitidez ou escura de baixo brilho."
        },
    );
    let active_label = tr(
        s.t("settings.active"),
        if is_en { "Active" } else { "Ativo" },
    );

    let state_light = state.clone();
    let state_dark = state.clone();

    page_card(palette)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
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
                        .child(SharedString::from(desc)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(12.0))
                .w_full()
                .child(theme_option_card(
                    "settings-theme-light",
                    light_label,
                    if is_en {
                        "Crisp daylight workspace"
                    } else {
                        "Ambiente claro e nítido"
                    },
                    active_label.clone(),
                    VoztraTheme::light(),
                    current_mode == ThemeMode::Light,
                    palette,
                    cx.listener(move |_view, _ev, window, cx| {
                        state_light.update(cx, |s, cx| {
                            s.set_theme_mode(ThemeMode::Light);
                            sync_gpui_theme(ThemeMode::Light, Some(window), cx);
                            cx.notify();
                        });
                    }),
                ))
                .child(theme_option_card(
                    "settings-theme-dark",
                    dark_label,
                    if is_en {
                        "Calm low-glare contrast"
                    } else {
                        "Contraste suave para foco"
                    },
                    active_label,
                    VoztraTheme::dark(),
                    current_mode == ThemeMode::Dark,
                    palette,
                    cx.listener(move |_view, _ev, window, cx| {
                        state_dark.update(cx, |s, cx| {
                            s.set_theme_mode(ThemeMode::Dark);
                            sync_gpui_theme(ThemeMode::Dark, Some(window), cx);
                            cx.notify();
                        });
                    }),
                )),
        )
}

#[allow(clippy::too_many_arguments)]
fn theme_option_card(
    id: &'static str,
    label: String,
    subtitle: &'static str,
    active_badge: String,
    preview: VoztraTheme,
    is_active: bool,
    palette: VoztraTheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .cursor_pointer()
        .flex_1()
        .min_w(px(220.0))
        .p(px(14.0))
        .rounded(px(layout::RADIUS_XL_PX))
        .bg(if is_active {
            palette.accent
        } else {
            palette.muted
        })
        .border_2()
        .border_color(if is_active {
            palette.primary
        } else {
            palette.border
        })
        .hover(|st| st.border_color(palette.primary))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .on_click(on_click)
        .child(theme_preview_swatch(preview))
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
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if is_active {
                                    palette.accent_fg
                                } else {
                                    palette.fg
                                })
                                .child(SharedString::from(label)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted_fg)
                                .child(SharedString::from(subtitle)),
                        ),
                )
                .child(if is_active {
                    div()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(palette.primary)
                        .text_color(palette.primary_fg)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(SharedString::from(active_badge))
                } else {
                    div()
                }),
        )
}

fn theme_preview_swatch(preview: VoztraTheme) -> impl IntoElement {
    div()
        .w_full()
        .h(px(66.0))
        .rounded(px(8.0))
        .overflow_hidden()
        .bg(preview.bg)
        .border_1()
        .border_color(preview.border)
        .flex()
        .flex_row()
        .child(
            // Mini sidebar
            div()
                .w(px(46.0))
                .h_full()
                .bg(preview.card)
                .border_r_1()
                .border_color(preview.border)
                .p(px(7.0))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .h(px(6.0))
                        .w(relative(0.85))
                        .rounded_full()
                        .bg(preview.primary),
                )
                .child(
                    div()
                        .h(px(5.0))
                        .w(relative(0.7))
                        .rounded_full()
                        .bg(preview.muted_fg),
                )
                .child(
                    div()
                        .h(px(5.0))
                        .w(relative(0.6))
                        .rounded_full()
                        .bg(preview.border),
                ),
        )
        .child(
            // Mini main content pane
            div()
                .flex_1()
                .h_full()
                .p(px(8.0))
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .w_full()
                        .p(px(6.0))
                        .rounded(px(5.0))
                        .bg(preview.card)
                        .border_1()
                        .border_color(preview.border)
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .h(px(5.0))
                                .w(relative(0.55))
                                .rounded_full()
                                .bg(preview.fg),
                        )
                        .child(
                            div()
                                .h(px(4.0))
                                .w(relative(0.8))
                                .rounded_full()
                                .bg(preview.muted_fg),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(5.0))
                        .child(
                            div()
                                .h(px(7.0))
                                .w(px(28.0))
                                .rounded_full()
                                .bg(preview.primary),
                        )
                        .child(
                            div()
                                .h(px(7.0))
                                .w(px(22.0))
                                .rounded_full()
                                .bg(preview.secondary),
                        ),
                ),
        )
}

fn render_language_card(
    state: &Entity<AppState>,
    palette: VoztraTheme,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    let is_en = s.i18n.locale().starts_with("en");
    let active_locale = s.i18n.locale().to_string();
    let locales = s.i18n.available_locales();
    let title = s.t("settings.language").to_string();
    let desc = tr(
        s.t("settings.language_desc"),
        if is_en {
            "Switch the entire interface immediately without restarting."
        } else {
            "Altere todo o idioma da interface imediatamente, sem reiniciar."
        },
    );
    let locales_dir = locales_folder_path(&s.updates.data_path);
    let locales_hint = s.t_args("settings.locales_hint", &[("path", &locales_dir)]);
    let custom_badge = tr(
        s.t("settings.locale_custom"),
        if is_en {
            "Custom JSON"
        } else {
            "JSON personalizado"
        },
    );
    let how_to_title = tr(
        s.t("settings.locales_howto_title"),
        if is_en {
            "Translate Voztra with a single JSON file"
        } else {
            "Traduza o Voztra com um único arquivo JSON"
        },
    );
    let how_to_body = tr(
        s.t("settings.locales_howto_body"),
        if is_en {
            "Copy pt-BR.json or en-US.json, translate the values, save as <lang>.json in the locales/ folder above, and restart Voztra. Any missing key automatically falls back to en-US / pt-BR."
        } else {
            "Copie pt-BR.json ou en-US.json, traduza os textos, salve como <idioma>.json na pasta locales/ acima e reinicie o Voztra. Qualquer chave ausente usa automaticamente en-US / pt-BR como fallback."
        },
    );

    let mut locale_grid = div().flex().flex_row().flex_wrap().gap(px(10.0)).w_full();

    for locale in locales {
        let code = locale.code.clone();
        let is_active = code == active_locale;
        let state_pick = state.clone();
        let btn_id = ElementId::Name(SharedString::from(format!("settings-locale-{code}")));
        let display_name = locale.name.clone();
        let code_for_click = code.clone();

        let mut right_meta = div().flex().flex_row().items_center().gap(px(6.0));
        if locale.external {
            right_meta = right_meta.child(
                div()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(palette.secondary)
                    .text_color(palette.secondary_fg)
                    .text_xs()
                    .child(SharedString::from(custom_badge.clone())),
            );
        }
        if is_active {
            right_meta = right_meta.child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(palette.primary)
                    .child("✓"),
            );
        }

        locale_grid = locale_grid.child(
            div()
                .id(btn_id)
                .cursor_pointer()
                .min_w(px(195.0))
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(if is_active {
                    palette.accent
                } else {
                    palette.muted
                })
                .border_1()
                .border_color(if is_active {
                    palette.primary
                } else {
                    palette.border
                })
                .hover(|st| st.bg(palette.accent))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    state_pick.update(cx, |s, cx| {
                        if s.set_locale(&code_for_click) {
                            let msg = if code_for_click.starts_with("en") {
                                format!("Language changed to {display_name}")
                            } else {
                                format!("Idioma alterado para {display_name}")
                            };
                            s.push_toast(ToastKind::Success, msg);
                        }
                        cx.notify();
                    });
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(if is_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if is_active {
                                    palette.accent_fg
                                } else {
                                    palette.fg
                                })
                                .child(SharedString::from(locale.name)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted_fg)
                                .child(SharedString::from(code)),
                        ),
                )
                .child(right_meta),
        );
    }

    let info_box = div()
        .w_full()
        .p(px(14.0))
        .rounded(px(layout::RADIUS_PX))
        .bg(palette.muted)
        .border_1()
        .border_color(palette.border)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.fg)
                .child(SharedString::from(how_to_title)),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(SharedString::from(locales_hint)),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(SharedString::from(how_to_body)),
        )
        .child(
            div()
                .mt(px(4.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(6.0))
                .bg(palette.card)
                .border_1()
                .border_color(palette.border)
                .text_xs()
                .text_color(palette.fg)
                .child(SharedString::from(
                    r#"{ "_meta": { "code": "es-ES", "name": "Español" }, "nav.transcription": "Transcripción" }"#,
                )),
        );

    page_card(palette)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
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
                        .child(SharedString::from(desc)),
                ),
        )
        .child(locale_grid)
        .child(info_box)
}

fn render_updates_panel(
    state: &Entity<AppState>,
    palette: VoztraTheme,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    let is_en = s.i18n.locale().starts_with("en");
    let updates = s.updates.clone();
    let version = if updates.version.is_empty() {
        env!("CARGO_PKG_VERSION").to_string()
    } else {
        updates.version.clone()
    };

    let title = tr(
        s.t("updates.panel_title"),
        if is_en { "Updates" } else { "Atualizações" },
    );
    let version_label = s.t_args("updates.current_version", &[("version", &version)]);
    let mode_label = format_update_mode(updates.mode, is_en);
    let auto_label = s.t("updates.automatic").to_string();
    let check_label = s.t("updates.check").to_string();
    let download_label = s.t("updates.download").to_string();
    let install_label = s.t("updates.install").to_string();
    let open_news_label = s.t("nav.updates").to_string();
    let open_release_label = tr(
        s.t("updates.open_release"),
        if is_en { "Release page" } else { "Ver release" },
    );

    let (status_text, status_color) = format_update_status(&updates, s, is_en);
    let progress_pct = updates.percent.map(|p| p.clamp(0.0, 100.0)).unwrap_or(0.0);
    let is_checking = updates.status == UpdateStatus::Checking;
    let is_downloading = updates.status == UpdateStatus::Downloading;
    let can_download = updates.status == UpdateStatus::Available;
    let can_install = updates.status == UpdateStatus::Downloaded;

    let release_preview = if matches!(
        updates.status,
        UpdateStatus::Available | UpdateStatus::Downloaded
    ) {
        let target_ver = updates.available_version.as_deref();
        let matched_note = target_ver.and_then(|v| {
            embedded_release_notes()
                .into_iter()
                .find(|note| note.version == v)
        });
        matched_note.map(|n| (n.title, n.changes)).or_else(|| {
            updates
                .message
                .clone()
                .filter(|m| !m.trim().is_empty())
                .map(|m| {
                    (
                        format!(
                            "v{}",
                            updates.available_version.as_deref().unwrap_or(&version)
                        ),
                        vec![m],
                    )
                })
        })
    } else {
        None
    };

    let state_auto = state.clone();
    let state_check = state.clone();
    let state_download = state.clone();
    let state_install = state.clone();
    let state_release = state.clone();
    let state_news = state.clone();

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
                                .child(SharedString::from(title)),
                        )
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(palette.secondary)
                                .text_color(palette.secondary_fg)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(SharedString::from(version_label)),
                        )
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(palette.muted)
                                .text_color(palette.muted_fg)
                                .text_xs()
                                .child(SharedString::from(mode_label)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.fg)
                                .child(SharedString::from(auto_label)),
                        )
                        .child(
                            Switch::new("settings-auto-updates-switch")
                                .checked(updates.automatic)
                                .on_click(move |checked, _window, cx| {
                                    let enabled = *checked;
                                    state_auto.update(cx, |s, cx| {
                                        match s.bridge.set_automatic_updates(enabled) {
                                            Ok(()) => {
                                                s.updates.automatic = enabled;
                                            }
                                            Err(err) => {
                                                s.push_toast(ToastKind::Error, err);
                                            }
                                        }
                                        cx.notify();
                                    });
                                }),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.muted)
                .border_1()
                .border_color(palette.border)
                .flex()
                .flex_col()
                .gap(px(6.0))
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
                                .child(div().size(px(8.0)).rounded_full().bg(status_color))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(palette.fg)
                                        .child(SharedString::from(status_text)),
                                ),
                        )
                        .child(if let Some(checked_at) = &updates.checked_at {
                            div()
                                .text_xs()
                                .text_color(palette.muted_fg)
                                .child(SharedString::from(format!(
                                    "{}: {}",
                                    if is_en { "Checked" } else { "Verificado" },
                                    format_short_ts(checked_at)
                                )))
                        } else {
                            div()
                        }),
                )
                .child(if is_downloading {
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .w_full()
                                .h(px(8.0))
                                .rounded_full()
                                .overflow_hidden()
                                .bg(palette.free_usage)
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative((progress_pct as f32) / 100.0))
                                        .rounded_full()
                                        .bg(palette.primary),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted_fg)
                                .child(SharedString::from(format!("{progress_pct:.0}%"))),
                        )
                } else {
                    div()
                }),
        );

    if let Some((preview_title, preview_lines)) = release_preview {
        let mut list = div().flex().flex_col().gap(px(4.0));
        for line in preview_lines.into_iter().take(5) {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(palette.muted_fg)
                    .child(SharedString::from(format!("• {line}"))),
            );
        }
        card = card.child(
            div()
                .w_full()
                .p(px(12.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.card)
                .border_1()
                .border_color(palette.primary)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.fg)
                        .child(SharedString::from(preview_title)),
                )
                .child(list),
        );
    }

    let mut actions = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .id("settings-update-check")
                .cursor_pointer()
                .h(px(34.0))
                .px(px(14.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(if can_download || can_install {
                    palette.secondary
                } else {
                    palette.primary
                })
                .text_color(if can_download || can_install {
                    palette.secondary_fg
                } else {
                    palette.primary_fg
                })
                .opacity(if is_checking || is_downloading {
                    0.65
                } else {
                    1.0
                })
                .flex()
                .items_center()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    state_check.update(cx, |s, cx| {
                        if let Err(err) = s.bridge.update_command(UpdateCommand::Check) {
                            s.push_toast(ToastKind::Error, err);
                        }
                        cx.notify();
                    });
                }))
                .child(SharedString::from(check_label)),
        );

    if can_download {
        actions = actions.child(
            div()
                .id("settings-update-download")
                .cursor_pointer()
                .h(px(34.0))
                .px(px(14.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.primary)
                .text_color(palette.primary_fg)
                .flex()
                .items_center()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    state_download.update(cx, |s, cx| {
                        if let Err(err) = s.bridge.update_command(UpdateCommand::Download) {
                            s.push_toast(ToastKind::Error, err);
                        }
                        cx.notify();
                    });
                }))
                .child(SharedString::from(download_label)),
        );
    }

    if can_install {
        actions = actions.child(
            div()
                .id("settings-update-install")
                .cursor_pointer()
                .h(px(34.0))
                .px(px(14.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.primary)
                .text_color(palette.primary_fg)
                .flex()
                .items_center()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    state_install.update(cx, |s, cx| {
                        if let Err(err) = s.bridge.update_command(UpdateCommand::Install) {
                            s.push_toast(ToastKind::Error, err);
                        }
                        cx.notify();
                    });
                }))
                .child(SharedString::from(install_label)),
        );
    }

    if can_download || can_install {
        actions = actions.child(
            div()
                .id("settings-update-open-release")
                .cursor_pointer()
                .h(px(34.0))
                .px(px(12.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.muted)
                .border_1()
                .border_color(palette.border)
                .text_color(palette.fg)
                .hover(|st| st.bg(palette.accent))
                .flex()
                .items_center()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    state_release.update(cx, |s, cx| {
                        if let Err(err) = s.bridge.update_command(UpdateCommand::Release)
                            && let Err(open_err) = s.bridge.open_reference(RELEASES_URL.to_string())
                        {
                            s.push_toast(ToastKind::Error, format!("{err}; {open_err}"));
                        }
                        cx.notify();
                    });
                }))
                .child(SharedString::from(open_release_label)),
        );
    }

    actions = actions.child(
        div()
            .id("settings-go-news")
            .cursor_pointer()
            .h(px(34.0))
            .px(px(12.0))
            .rounded(px(layout::RADIUS_PX))
            .bg(palette.muted)
            .border_1()
            .border_color(palette.border)
            .text_color(palette.fg)
            .hover(|st| st.bg(palette.accent))
            .flex()
            .items_center()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .on_click(cx.listener(move |_view, _ev, _window, cx| {
                state_news.update(cx, |s, cx| {
                    s.set_page(PageId::News);
                    cx.notify();
                });
            }))
            .child(SharedString::from(open_news_label)),
    );

    card.child(actions)
}

fn render_privacy_card(
    state: &Entity<AppState>,
    palette: VoztraTheme,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    let is_en = s.i18n.locale().starts_with("en");
    let data_path = if s.updates.data_path.trim().is_empty() {
        "~/.local/share/voztra".to_string()
    } else {
        s.updates.data_path.clone()
    };
    let cpu_summary = if s.snapshot.cpu_name.trim().is_empty() {
        format!("{} threads", s.snapshot.threads)
    } else {
        format!("{} · {} threads", s.snapshot.cpu_name, s.snapshot.threads)
    };
    let ram_summary = if s.snapshot.total_ram > 0 {
        format_bytes_gib(s.snapshot.total_ram)
    } else {
        "—".to_string()
    };
    let processing_summary = if s.is_local_engine() {
        s.t("shell.privacy_local").to_string()
    } else {
        s.t("shell.privacy_api").to_string()
    };

    let title = tr(
        s.t("settings.privacy_title"),
        if is_en {
            "Privacy & Environment"
        } else {
            "Privacidade e Ambiente"
        },
    );
    let data_label = s.t("settings.data_path").to_string();

    let state_repo = state.clone();
    let state_docs = state.clone();
    let state_issues = state.clone();

    page_card(palette)
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.fg)
                .child(SharedString::from(title)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(info_row(data_label, data_path, palette))
                .child(info_row(
                    if is_en {
                        "Local storage"
                    } else {
                        "Armazenamento local"
                    }
                    .to_string(),
                    if is_en {
                        "SQLite FTS5 history, GGML models, and preferences stay on this computer."
                    } else {
                        "Histórico SQLite FTS5, modelos GGML e preferências ficam neste computador."
                    }
                    .to_string(),
                    palette,
                ))
                .child(info_row(
                    if is_en {
                        "Single instance"
                    } else {
                        "Instância única"
                    }
                    .to_string(),
                    if is_en {
                        "Protected by a native lock file to prevent concurrent database or GPU conflicts."
                    } else {
                        "Protegida por lock nativo para evitar conflitos no banco de dados e na GPU."
                    }
                    .to_string(),
                    palette,
                ))
                .child(info_row(
                    if is_en {
                        "Active processing"
                    } else {
                        "Processamento atual"
                    }
                    .to_string(),
                    processing_summary,
                    palette,
                ))
                .child(info_row(
                    "Hardware".to_string(),
                    format!("{cpu_summary} · RAM {ram_summary}"),
                    palette,
                )),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .pt(px(4.0))
                .child(external_link_btn(
                    "settings-link-github",
                    if is_en { "GitHub Repository" } else { "Repositório GitHub" },
                    palette,
                    cx.listener(move |_view, _ev, _window, cx| {
                        state_repo.update(cx, |s, cx| {
                            if let Err(err) = s.bridge.open_reference(REPO_URL.to_string()) {
                                s.push_toast(ToastKind::Error, err);
                            }
                            cx.notify();
                        });
                    }),
                ))
                .child(external_link_btn(
                    "settings-link-docs",
                    if is_en { "Documentation" } else { "Documentação" },
                    palette,
                    cx.listener(move |_view, _ev, _window, cx| {
                        state_docs.update(cx, |s, cx| {
                            if let Err(err) = s.bridge.open_reference(DOCS_URL.to_string()) {
                                s.push_toast(ToastKind::Error, err);
                            }
                            cx.notify();
                        });
                    }),
                ))
                .child(external_link_btn(
                    "settings-link-issues",
                    if is_en { "Report an issue" } else { "Reportar problema" },
                    palette,
                    cx.listener(move |_view, _ev, _window, cx| {
                        state_issues.update(cx, |s, cx| {
                            if let Err(err) = s.bridge.open_reference(ISSUES_URL.to_string()) {
                                s.push_toast(ToastKind::Error, err);
                            }
                            cx.notify();
                        });
                    }),
                )),
        )
}

fn info_row(label: String, value: String, palette: VoztraTheme) -> impl IntoElement {
    div()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .bg(palette.muted)
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.muted_fg)
                .child(SharedString::from(label)),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.fg)
                .child(SharedString::from(value)),
        )
}

fn external_link_btn(
    id: &'static str,
    label: &'static str,
    palette: VoztraTheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .cursor_pointer()
        .h(px(32.0))
        .px(px(12.0))
        .rounded(px(layout::RADIUS_PX))
        .bg(palette.secondary)
        .text_color(palette.secondary_fg)
        .hover(|st| st.bg(palette.accent))
        .flex()
        .items_center()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .on_click(on_click)
        .child(SharedString::from(format!("{label} ↗")))
}

/// Computes the `<data_path>/locales` display path.
pub fn locales_folder_path(data_path: &str) -> String {
    let trimmed = data_path.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        "~/.local/share/voztra/locales".to_string()
    } else {
        let sep = if trimmed.contains('\\') && !trimmed.contains('/') {
            '\\'
        } else {
            '/'
        };
        format!("{trimmed}{sep}locales")
    }
}

/// Formats an [`UpdateMode`] badge label.
pub fn format_update_mode(mode: UpdateMode, is_en: bool) -> String {
    match mode {
        UpdateMode::Installed => if is_en { "Installed" } else { "Instalado" }.to_string(),
        UpdateMode::Portable => if is_en { "Portable" } else { "Portátil" }.to_string(),
        UpdateMode::Manual => "Manual".to_string(),
        UpdateMode::Development => if is_en {
            "Development"
        } else {
            "Desenvolvimento"
        }
        .to_string(),
    }
}

fn format_update_status(
    updates: &UpdateState,
    state: &AppState,
    is_en: bool,
) -> (String, gpui::Hsla) {
    let palette = state.palette();
    match updates.status {
        UpdateStatus::Idle => (
            if is_en {
                "Ready to check for updates."
            } else {
                "Pronto para verificar atualizações."
            }
            .to_string(),
            palette.muted_fg,
        ),
        UpdateStatus::Checking => (
            if is_en {
                "Checking GitHub for updates..."
            } else {
                "Verificando atualizações no GitHub..."
            }
            .to_string(),
            palette.primary,
        ),
        UpdateStatus::Available => {
            let ver = updates.available_version.as_deref().unwrap_or("?");
            (
                state.t_args("updates.available", &[("version", ver)]),
                palette.primary,
            )
        }
        UpdateStatus::Current => (state.t("updates.up_to_date").to_string(), palette.success),
        UpdateStatus::Downloading => {
            let pct = updates.percent.unwrap_or(0.0).clamp(0.0, 100.0);
            (
                if is_en {
                    format!("Downloading update... {pct:.0}%")
                } else {
                    format!("Baixando atualização... {pct:.0}%")
                },
                palette.primary,
            )
        }
        UpdateStatus::Downloaded => {
            let ver = updates.available_version.as_deref().unwrap_or("?");
            (
                if is_en {
                    format!("Update v{ver} downloaded and ready to install.")
                } else {
                    format!("Atualização v{ver} baixada e pronta para instalar.")
                },
                palette.success,
            )
        }
        UpdateStatus::Installing => (
            if is_en {
                "Installing update and restarting..."
            } else {
                "Instalando atualização e reiniciando..."
            }
            .to_string(),
            palette.warning,
        ),
        UpdateStatus::Error => {
            let msg = updates.message.as_deref().unwrap_or("unknown");
            (
                state.t_args("updates.error", &[("message", msg)]),
                palette.destructive,
            )
        }
    }
}

fn format_short_ts(raw: &str) -> String {
    if raw.len() >= 16 && raw.is_char_boundary(16) && raw.contains('T') {
        raw[..16].replace('T', " ")
    } else {
        raw.to_string()
    }
}

fn tr(translated: &str, fallback: &str) -> String {
    if translated.is_empty() || translated.contains('.') && !translated.contains(' ') {
        fallback.to_string()
    } else {
        translated.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_locales_folder_path() {
        assert_eq!(
            locales_folder_path("/home/user/.local/share/voztra/"),
            "/home/user/.local/share/voztra/locales"
        );
        assert_eq!(
            locales_folder_path("C:\\Users\\Ada\\AppData\\Local\\Voztra\\"),
            "C:\\Users\\Ada\\AppData\\Local\\Voztra\\locales"
        );
        assert_eq!(locales_folder_path(""), "~/.local/share/voztra/locales");
    }

    #[test]
    fn formats_update_modes_for_pt_and_en() {
        assert_eq!(
            format_update_mode(UpdateMode::Installed, false),
            "Instalado"
        );
        assert_eq!(format_update_mode(UpdateMode::Portable, false), "Portátil");
        assert_eq!(
            format_update_mode(UpdateMode::Development, true),
            "Development"
        );
        assert_eq!(format_update_mode(UpdateMode::Manual, true), "Manual");
    }

    #[test]
    fn formats_short_iso_timestamp() {
        assert_eq!(format_short_ts("2026-12-19T14:35:00Z"), "2026-12-19 14:35");
        assert_eq!(format_short_ts("agora"), "agora");
    }
}
