//! Interactive inline editor card for creating and editing remote API engine profiles.

use gpui::{
    AppContext as _, Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use gpui_component::Disableable as _;
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::switch::Switch;
use voztra_protocol::{
    ApiProtocol, EngineProfile, EngineProvider, EngineTest, InstructionMode, RemoteModel,
};

use super::EnginesPageView;
use super::validation::{
    EditorFormInput, FieldErrors, MAX_CHUNK_SECONDS, MIN_CHUNK_SECONDS, default_instruction_mode,
    default_live_url_for, format_advanced_json, instruction_mode_description,
    instruction_mode_label, parse_and_validate_advanced_json, protocol_description, protocol_slug,
    provider_label, provider_preset, validate_editor_form,
};
use crate::theme::{VoztraTheme, layout};

/// Outcome of the most recent explicit "Testar com áudio" check.
#[derive(Debug, Clone)]
pub enum TestOutcome {
    Success(Box<EngineTest>),
    Error(String),
}

/// Interactive GPUI form state for the active engine editor card.
pub struct EngineEditorState {
    pub is_new: bool,
    pub editing_id: String,
    pub provider: EngineProvider,
    pub protocol: ApiProtocol,
    pub instruction_mode: InstructionMode,
    pub remember_key: bool,
    pub temporary: bool,
    pub has_key: bool,
    pub revision: Option<String>,
    pub name_input: Entity<InputState>,
    pub base_url_input: Entity<InputState>,
    pub live_url_input: Entity<InputState>,
    pub api_key_input: Entity<InputState>,
    pub model_input: Entity<InputState>,
    pub chunk_seconds_input: Entity<InputState>,
    pub temperature_input: Entity<InputState>,
    pub base_prompt_input: Entity<TextareaState>,
    pub instructions_input: Entity<TextareaState>,
    pub advanced_json_input: Entity<TextareaState>,
    pub field_errors: FieldErrors,
    pub advanced_live_error: Option<String>,
    pub advanced_valid: bool,
    pub test_outcome: Option<TestOutcome>,
    pub remote_models: Vec<RemoteModel>,
    pub models_error: Option<String>,
    pub _subscriptions: Vec<Subscription>,
}

impl EngineEditorState {
    /// Builds an editor populated from an existing or newly drafted [`EngineProfile`].
    pub fn from_profile(
        profile: EngineProfile,
        is_new: bool,
        secure_storage: bool,
        window: &mut Window,
        cx: &mut Context<EnginesPageView>,
    ) -> Self {
        let initial_mode = profile
            .instruction_mode
            .unwrap_or_else(|| default_instruction_mode(profile.protocol));
        let initial_temp = profile
            .temperature
            .map(|t| t.to_string())
            .unwrap_or_default();
        let initial_advanced = format_advanced_json(&profile.advanced);
        let advanced_live_error = parse_and_validate_advanced_json(&initial_advanced).err();
        let advanced_valid = advanced_live_error.is_none();
        let temporary = profile.temporary.unwrap_or(is_new);
        let has_key = profile.has_key.unwrap_or(false);
        let revision = profile.revision.clone();
        let chunk_str = profile.chunk_seconds.to_string();

        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Ex.: OpenAI Produção")
                .default_value(profile.name.clone())
        });
        let base_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://api.openai.com/v1")
                .default_value(profile.base_url.clone())
        });
        let live_url_placeholder = if profile.protocol.is_live() {
            default_live_url_for(profile.protocol)
        } else {
            "wss://..."
        };
        let live_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(live_url_placeholder)
                .default_value(profile.live_url.clone())
        });
        let api_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(if has_key {
                    "Deixe vazio para manter a chave atual"
                } else {
                    "Cole sua chave de API"
                })
                .masked(true)
        });
        let model_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Ex.: whisper-1 ou gemini-2.5-flash")
                .default_value(profile.model.clone())
        });
        let chunk_seconds_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("30")
                .default_value(chunk_str)
        });
        let temperature_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Opcional (ex.: 0)")
                .default_value(initial_temp)
        });
        let base_prompt_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder("Prompt base enviado ao provedor")
                .default_value(profile.base_prompt.clone())
        });
        let instructions_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder("Vocabulário, nomes próprios, pontuação desejada...")
                .default_value(profile.instructions.clone())
        });
        let advanced_json_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(5)
                .placeholder(r#"{ "language": "pt" }"#)
                .default_value(initial_advanced)
        });

        let adv_sub = cx.subscribe(
            &advanced_json_input,
            |view, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let raw = input.read(cx).value().to_string();
                    if let Some(editor) = view.editor.as_mut() {
                        match parse_and_validate_advanced_json(&raw) {
                            Ok(_) => {
                                editor.advanced_live_error = None;
                                editor.advanced_valid = true;
                                editor.field_errors.advanced = None;
                            }
                            Err(err) => {
                                editor.advanced_live_error = Some(err);
                                editor.advanced_valid = false;
                            }
                        }
                        cx.notify();
                    }
                }
            },
        );

        Self {
            is_new,
            editing_id: profile.id,
            provider: profile.provider,
            protocol: profile.protocol,
            instruction_mode: initial_mode,
            remember_key: secure_storage && !temporary,
            temporary,
            has_key,
            revision,
            name_input,
            base_url_input,
            live_url_input,
            api_key_input,
            model_input,
            chunk_seconds_input,
            temperature_input,
            base_prompt_input,
            instructions_input,
            advanced_json_input,
            field_errors: FieldErrors::default(),
            advanced_live_error,
            advanced_valid,
            test_outcome: None,
            remote_models: Vec::new(),
            models_error: None,
            _subscriptions: vec![adv_sub],
        }
    }

    /// Applies a provider preset (OpenAI / Gemini / Custom) to the editor inputs.
    pub fn apply_preset(
        &mut self,
        provider: EngineProvider,
        window: &mut Window,
        cx: &mut Context<EnginesPageView>,
    ) {
        let preset = provider_preset(provider);
        self.provider = provider;
        self.protocol = preset.protocol;
        self.instruction_mode = preset.instruction_mode;
        self.field_errors = FieldErrors::default();
        self.remote_models.clear();
        self.models_error = None;

        if self.is_new {
            self.name_input
                .update(cx, |inp, cx| inp.set_value(preset.name, window, cx));
        }
        self.base_url_input
            .update(cx, |inp, cx| inp.set_value(preset.base_url, window, cx));
        self.live_url_input.update(cx, |inp, cx| {
            inp.set_placeholder(
                if preset.live_url.is_empty() {
                    "wss://..."
                } else {
                    preset.live_url
                },
                window,
                cx,
            );
            inp.set_value(
                if preset.protocol.is_live() {
                    preset.live_url
                } else {
                    ""
                },
                window,
                cx,
            );
        });
        if self.is_new {
            self.model_input
                .update(cx, |inp, cx| inp.set_value(preset.model, window, cx));
        }
    }

    /// Selects a protocol and aligns default `instruction_mode` per v1.5 spec (`#4`).
    pub fn set_protocol(
        &mut self,
        protocol: ApiProtocol,
        window: &mut Window,
        cx: &mut Context<EnginesPageView>,
    ) {
        let prev_default = default_instruction_mode(self.protocol);
        let next_default = default_instruction_mode(protocol);
        self.protocol = protocol;
        if self.instruction_mode == prev_default
            || matches!(
                protocol,
                ApiProtocol::GeminiInteractions | ApiProtocol::GeminiLive
            )
        {
            self.instruction_mode = next_default;
        }
        if protocol.is_live() {
            let hint = default_live_url_for(protocol);
            if !hint.is_empty() {
                self.live_url_input
                    .update(cx, |inp, cx| inp.set_placeholder(hint, window, cx));
            }
        }
    }

    /// Adjusts `chunk_seconds` by `delta`, clamped to `5..=300`.
    pub fn step_chunk_seconds(
        &mut self,
        delta: i32,
        window: &mut Window,
        cx: &mut Context<EnginesPageView>,
    ) {
        let current = self
            .chunk_seconds_input
            .read(cx)
            .value()
            .trim()
            .parse::<i32>()
            .unwrap_or(30);
        let next = (current + delta).clamp(MIN_CHUNK_SECONDS as i32, MAX_CHUNK_SECONDS as i32);
        self.field_errors.chunk_seconds = None;
        self.chunk_seconds_input
            .update(cx, |inp, cx| inp.set_value(next.to_string(), window, cx));
    }

    /// Reads the raw string values from all GPUI input entities.
    pub fn collect_input(&self, cx: &Context<EnginesPageView>) -> EditorFormInput {
        EditorFormInput {
            id: self.editing_id.clone(),
            name: self.name_input.read(cx).value().to_string(),
            provider: self.provider,
            protocol: self.protocol,
            base_url: self.base_url_input.read(cx).value().to_string(),
            live_url: self.live_url_input.read(cx).value().to_string(),
            api_key: self.api_key_input.read(cx).value().to_string(),
            model: self.model_input.read(cx).value().to_string(),
            chunk_seconds: self.chunk_seconds_input.read(cx).value().to_string(),
            temperature: self.temperature_input.read(cx).value().to_string(),
            instruction_mode: self.instruction_mode,
            base_prompt: self.base_prompt_input.read(cx).value().to_string(),
            instructions: self.instructions_input.read(cx).value().to_string(),
            advanced_json: self.advanced_json_input.read(cx).value().to_string(),
            revision: self.revision.clone(),
            temporary: Some(self.temporary),
            has_key: Some(self.has_key),
        }
    }

    /// Validates the form against v1.5 rules and updates `self.field_errors`.
    pub fn validate(
        &mut self,
        remember_key: bool,
        secure_storage: bool,
        cx: &Context<EnginesPageView>,
    ) -> Result<(EngineProfile, Option<String>), Box<FieldErrors>> {
        let raw = self.collect_input(cx);
        match validate_editor_form(&raw, remember_key, secure_storage) {
            Ok(ok) => {
                self.field_errors = FieldErrors::default();
                self.advanced_live_error = None;
                self.advanced_valid = true;
                Ok(ok)
            }
            Err(errs) => {
                self.field_errors = (*errs).clone();
                Err(errs)
            }
        }
    }
}

/// Renders the inline Engine Editor card.
#[allow(clippy::too_many_arguments)]
pub fn render_editor_card(
    editor: &EngineEditorState,
    palette: VoztraTheme,
    secure_storage: bool,
    busy: bool,
    save_label: String,
    cancel_label: String,
    apply_label: String,
    discard_label: String,
    test_label: String,
    cx: &mut Context<EnginesPageView>,
) -> impl IntoElement {
    let title = if editor.is_new {
        "Nova conexão de API".to_string()
    } else {
        "Editar conexão".to_string()
    };
    let subtitle = if editor.temporary {
        "Rascunho temporário — salve permanentemente para manter entre sessões."
    } else {
        "Configure provedor, protocolo, chave de API e parâmetros de transcrição."
    };

    let mut card = div()
        .id("engine-editor-card")
        .w_full()
        .p(px(layout::PANEL_PADDING_PX))
        .rounded(px(layout::RADIUS_XL_PX))
        .bg(palette.card)
        .border_1()
        .border_color(palette.primary)
        .flex()
        .flex_col()
        .gap(px(16.0));

    // Header
    card = card.child(
        div()
            .flex()
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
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
                            .child(if editor.temporary {
                                status_pill("Rascunho temporário", palette.warning, palette)
                                    .into_any_element()
                            } else {
                                div().into_any_element()
                            }),
                    )
                    .child(div().text_xs().text_color(palette.muted_fg).child(subtitle)),
            )
            .child(
                div()
                    .id("engine-editor-close")
                    .cursor_pointer()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .bg(palette.muted)
                    .hover(|st| st.bg(palette.accent))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.fg)
                    .on_click(cx.listener(|view, _ev, _window, cx| {
                        view.close_editor(cx);
                    }))
                    .child("Fechar"),
            ),
    );

    if let Some(err) = &editor.field_errors.general {
        card = card.child(error_banner(err.clone(), palette));
    }

    // Provider preset switcher
    let mut presets_row = div().flex().flex_row().flex_wrap().gap(px(8.0));
    for provider in [
        EngineProvider::Openai,
        EngineProvider::Gemini,
        EngineProvider::Custom,
    ] {
        let selected = editor.provider == provider;
        let label = provider_label(provider);
        presets_row = presets_row.child(
            div()
                .id(ElementId::Name(SharedString::from(format!(
                    "engine-preset-{label}"
                ))))
                .cursor_pointer()
                .px(px(14.0))
                .py(px(8.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(if selected {
                    palette.secondary
                } else {
                    palette.muted
                })
                .border_1()
                .border_color(if selected {
                    palette.primary
                } else {
                    palette.border
                })
                .hover(|st| st.bg(palette.accent))
                .text_sm()
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if selected {
                    palette.secondary_fg
                } else {
                    palette.fg
                })
                .on_click(cx.listener(move |view, _ev, window, cx| {
                    view.apply_preset(provider, window, cx);
                }))
                .child(label),
        );
    }

    card = card.child(
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(field_label("Provedor (preset)", palette))
            .child(presets_row),
    );

    // 6-Protocol selector grid
    let mut proto_grid = div().flex().flex_row().flex_wrap().gap(px(8.0)).w_full();
    for proto in ApiProtocol::ALL {
        let selected = editor.protocol == proto;
        let slug = protocol_slug(proto);
        let desc = protocol_description(proto);
        proto_grid = proto_grid.child(
            div()
                .id(ElementId::Name(SharedString::from(format!(
                    "engine-proto-{slug}"
                ))))
                .cursor_pointer()
                .w(px(280.0))
                .p(px(10.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(if selected {
                    palette.secondary
                } else {
                    palette.bg
                })
                .border_1()
                .border_color(if selected {
                    palette.primary
                } else {
                    palette.border
                })
                .hover(|st| st.bg(palette.accent))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .on_click(cx.listener(move |view, _ev, window, cx| {
                    view.set_protocol(proto, window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if selected {
                                    palette.secondary_fg
                                } else {
                                    palette.fg
                                })
                                .child(slug),
                        )
                        .child(if proto.is_live() {
                            status_pill("WebSocket", palette.primary, palette).into_any_element()
                        } else {
                            status_pill("HTTP", palette.muted_fg, palette).into_any_element()
                        }),
                )
                .child(div().text_xs().text_color(palette.muted_fg).child(desc)),
        );
    }

    card = card.child(
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(field_label(
                "Protocolo de API (6 formatos suportados)",
                palette,
            ))
            .child(proto_grid),
    );

    // Name + Base URL row
    card = card.child(
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(12.0))
            .w_full()
            .child(div().flex_1().min_w(px(220.0)).child(labeled_field(
                "Nome da conexão",
                Input::new(&editor.name_input).cleanable(true),
                editor.field_errors.name.as_deref(),
                None,
                palette,
            )))
            .child(div().flex_1().min_w(px(260.0)).child(labeled_field(
                "Base URL (http/https)",
                Input::new(&editor.base_url_input).cleanable(true),
                editor.field_errors.base_url.as_deref(),
                Some("Sem usuário, senha, query (?...) ou fragmento (#...)."),
                palette,
            ))),
    );

    // Live WebSocket URL (shown for Live protocols)
    if editor.protocol.is_live() {
        card = card.child(labeled_field(
            "URL WebSocket Live (ws/wss)",
            Input::new(&editor.live_url_input).cleanable(true),
            editor.field_errors.live_url.as_deref(),
            Some("Não inclua chaves, tokens ou segredos na query string da URL."),
            palette,
        ));
    }

    // API Key (masked) + Remember in OS vault switch
    let remember_checked = secure_storage && editor.remember_key;
    let key_hint = if editor.has_key {
        "Há uma chave configurada. Deixe em branco para mantê-la."
    } else {
        "A chave nunca é exibida nos cartões ou em logs."
    };

    card = card.child(
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(12.0))
            .rounded(px(layout::RADIUS_PX))
            .bg(palette.bg)
            .border_1()
            .border_color(palette.border)
            .child(labeled_field(
                "Chave de API",
                Input::new(&editor.api_key_input).mask_toggle(),
                editor.field_errors.api_key.as_deref(),
                Some(key_hint),
                palette,
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        Switch::new("engine-remember-key")
                            .checked(remember_checked)
                            .disabled(!secure_storage)
                            .label("Lembrar chave no cofre do SO")
                            .on_change(cx.listener(|view, checked: &bool, _window, cx| {
                                view.set_remember_key(*checked, cx);
                            })),
                    )
                    .child(if !secure_storage {
                        div()
                            .text_xs()
                            .text_color(palette.warning)
                            .child(
                                "Armazenamento seguro indisponível neste Linux — somente sessão.",
                            )
                            .into_any_element()
                    } else {
                        div()
                            .text_xs()
                            .text_color(palette.muted_fg)
                            .child("Criptografado pelo cofre do sistema operacional.")
                            .into_any_element()
                    }),
            ),
    );

    if !secure_storage {
        card = card.child(warning_banner(
            "Cofre seguro do SO indisponível (backend em texto puro é recusado por segurança). Você ainda pode informar uma chave para uso apenas nesta sessão.",
            palette,
        ));
    }

    // Model ID + optional remote models list
    let list_models_enabled = !editor.editing_id.is_empty();
    let mut model_section = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(field_label("Modelo", palette))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(&editor.model_input).cleanable(true)),
                )
                .child(
                    div()
                        .id("engine-list-models")
                        .cursor_pointer()
                        .h(px(36.0))
                        .px(px(12.0))
                        .rounded(px(layout::RADIUS_PX))
                        .bg(palette.secondary)
                        .border_1()
                        .border_color(palette.border)
                        .hover(|st| st.bg(palette.accent))
                        .opacity(if list_models_enabled { 1.0 } else { 0.55 })
                        .flex()
                        .items_center()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.secondary_fg)
                        .on_click(cx.listener(|view, _ev, window, cx| {
                            view.fetch_remote_models(window, cx);
                        }))
                        .child("Listar modelos"),
                ),
        );

    if let Some(err) = &editor.models_error {
        model_section = model_section.child(
            div()
                .text_xs()
                .text_color(palette.destructive)
                .child(SharedString::from(err.clone())),
        );
    }

    if !editor.remote_models.is_empty() {
        let mut chips = div().flex().flex_row().flex_wrap().gap(px(6.0)).pt(px(4.0));
        for rm in editor.remote_models.iter().take(18) {
            let model_id = rm.id.clone();
            let chip_label = if rm.name.is_empty() || rm.name == rm.id {
                rm.id.clone()
            } else {
                format!("{} ({})", rm.name, rm.id)
            };
            chips = chips.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!(
                        "remote-model-{}",
                        rm.id
                    ))))
                    .cursor_pointer()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(palette.muted)
                    .border_1()
                    .border_color(palette.border)
                    .hover(|st| st.bg(palette.accent))
                    .text_xs()
                    .text_color(palette.fg)
                    .on_click(cx.listener(move |view, _ev, window, cx| {
                        view.select_remote_model(model_id.clone(), window, cx);
                    }))
                    .child(SharedString::from(chip_label)),
            );
        }
        model_section = model_section.child(chips);
    }

    card = card.child(model_section);

    // Chunk seconds + Temperature row
    card =
        card.child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(12.0))
                .w_full()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(220.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(field_label("Duração do bloco (5–300 s)", palette))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(stepper_btn("chunk-dec", "-5", palette).on_click(
                                    cx.listener(|view, _ev, window, cx| {
                                        view.step_chunk(-5, window, cx);
                                    }),
                                ))
                                .child(
                                    div()
                                        .w(px(100.0))
                                        .child(Input::new(&editor.chunk_seconds_input)),
                                )
                                .child(stepper_btn("chunk-inc", "+5", palette).on_click(
                                    cx.listener(|view, _ev, window, cx| {
                                        view.step_chunk(5, window, cx);
                                    }),
                                )),
                        )
                        .child(if let Some(err) = &editor.field_errors.chunk_seconds {
                            div()
                                .text_xs()
                                .text_color(palette.destructive)
                                .child(SharedString::from(err.clone()))
                                .into_any_element()
                        } else {
                            div().into_any_element()
                        }),
                )
                .child(div().flex_1().min_w(px(220.0)).child(labeled_field(
                    "Temperatura (opcional)",
                    Input::new(&editor.temperature_input).cleanable(true),
                    editor.field_errors.temperature.as_deref(),
                    Some("Vazio usa o padrão do provedor; informe número >= 0."),
                    palette,
                ))),
        );

    // Instruction Mode selector
    let mut mode_row = div().flex().flex_row().flex_wrap().gap(px(8.0));
    for mode in [
        InstructionMode::User,
        InstructionMode::System,
        InstructionMode::None,
    ] {
        let selected = editor.instruction_mode == mode;
        let label = instruction_mode_label(mode);
        mode_row = mode_row.child(
            div()
                .id(ElementId::Name(SharedString::from(format!(
                    "engine-instr-mode-{label}"
                ))))
                .cursor_pointer()
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(if selected {
                    palette.secondary
                } else {
                    palette.muted
                })
                .border_1()
                .border_color(if selected {
                    palette.primary
                } else {
                    palette.border
                })
                .hover(|st| st.bg(palette.accent))
                .text_xs()
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if selected {
                    palette.secondary_fg
                } else {
                    palette.fg
                })
                .on_click(cx.listener(move |view, _ev, _window, cx| {
                    view.set_instruction_mode(mode, cx);
                }))
                .child(label),
        );
    }

    let mode_hint = if matches!(
        editor.protocol,
        ApiProtocol::GeminiInteractions | ApiProtocol::GeminiLive
    ) {
        format!(
            "{} (padrão recomendado para {}: none)",
            instruction_mode_description(editor.instruction_mode),
            protocol_slug(editor.protocol)
        )
    } else {
        instruction_mode_description(editor.instruction_mode).to_string()
    };

    card = card.child(
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(field_label("Modo de instruções", palette))
            .child(mode_row)
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted_fg)
                    .child(SharedString::from(mode_hint)),
            ),
    );

    // Base Prompt + Custom Instructions
    card = card.child(
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(12.0))
            .w_full()
            .child(div().flex_1().min_w(px(260.0)).child(labeled_field(
                "Prompt base",
                Textarea::new(&editor.base_prompt_input).h(px(86.0)),
                None,
                None,
                palette,
            )))
            .child(div().flex_1().min_w(px(260.0)).child(labeled_field(
                "Instruções personalizadas",
                Textarea::new(&editor.instructions_input).h(px(86.0)),
                None,
                None,
                palette,
            ))),
    );

    // Advanced JSON parameters with live validation + security notice
    let adv_err = editor
        .field_errors
        .advanced
        .as_deref()
        .or(editor.advanced_live_error.as_deref());
    card = card.child(
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(field_label("Parâmetros avançados (JSON)", palette))
                    .child(if editor.advanced_valid && adv_err.is_none() {
                        status_pill("JSON válido", palette.success, palette).into_any_element()
                    } else {
                        status_pill("JSON inválido", palette.destructive, palette)
                            .into_any_element()
                    }),
            )
            .child(Textarea::new(&editor.advanced_json_input).h(px(110.0)))
            .child(if let Some(err) = adv_err {
                div()
                    .text_xs()
                    .text_color(palette.destructive)
                    .child(SharedString::from(err.to_string()))
                    .into_any_element()
            } else {
                div().into_any_element()
            })
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted_fg)
                    .child("Aviso de segurança: chaves de autenticação/URL/protocolo (api_key, authorization, headers, url, base_url, model, stream, __proto__, etc.) são rejeitadas automaticamente. Limite: 64 KB."),
            ),
    );

    // Test outcome banner
    if let Some(outcome) = &editor.test_outcome {
        card = card.child(match outcome {
            TestOutcome::Success(res) => div()
                .w_full()
                .p(px(12.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.accent)
                .border_1()
                .border_color(palette.success)
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.accent_fg)
                        .child(SharedString::from(format!(
                            "Teste concluído em {:.2}s · Modelo: {}",
                            res.elapsed, res.model
                        ))),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.fg)
                        .child(SharedString::from(format!("Retorno: {}", res.text))),
                )
                .into_any_element(),
            TestOutcome::Error(msg) => {
                error_banner(format!("Falha no teste: {msg}"), palette).into_any_element()
            }
        });
    }

    // Action bar
    let discard_or_cancel_label = if editor.temporary && !editor.is_new {
        format!("{discard_label} rascunho")
    } else {
        cancel_label
    };

    card = card.child(
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .pt(px(8.0))
            .border_t_1()
            .border_color(palette.border)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        action_btn(
                            "engine-btn-apply",
                            format!("{apply_label} temporariamente"),
                            palette.secondary,
                            palette.secondary_fg,
                            palette.border,
                            busy,
                        )
                        .on_click(cx.listener(|view, _ev, window, cx| {
                            view.apply_draft(window, cx);
                        })),
                    )
                    .child(
                        action_btn(
                            "engine-btn-test",
                            format!("{test_label} com áudio"),
                            palette.muted,
                            palette.fg,
                            palette.border,
                            busy,
                        )
                        .on_click(cx.listener(|view, _ev, _window, cx| {
                            view.run_test(cx);
                        })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        action_btn(
                            "engine-btn-discard",
                            discard_or_cancel_label,
                            palette.muted,
                            palette.fg,
                            palette.border,
                            false,
                        )
                        .on_click(cx.listener(|view, _ev, _window, cx| {
                            view.discard_or_cancel(cx);
                        })),
                    )
                    .child(
                        action_btn(
                            "engine-btn-save",
                            format!("{save_label} conexão"),
                            palette.primary,
                            palette.primary_fg,
                            palette.primary,
                            false,
                        )
                        .on_click(cx.listener(|view, _ev, _window, cx| {
                            view.save_connection(cx);
                        })),
                    ),
            ),
    );

    card
}

fn field_label(text: impl Into<SharedString>, palette: VoztraTheme) -> impl IntoElement {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.fg)
        .child(text.into())
}

fn labeled_field(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    error: Option<&str>,
    hint: Option<&str>,
    palette: VoztraTheme,
) -> impl IntoElement {
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(field_label(label, palette))
        .child(control);
    if let Some(err) = error {
        col = col.child(
            div()
                .text_xs()
                .text_color(palette.destructive)
                .child(SharedString::from(err.to_string())),
        );
    } else if let Some(h) = hint {
        col = col.child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(SharedString::from(h.to_string())),
        );
    }
    col
}

fn stepper_btn(
    id: &'static str,
    label: &'static str,
    palette: VoztraTheme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .cursor_pointer()
        .h(px(36.0))
        .px(px(12.0))
        .rounded(px(layout::RADIUS_PX))
        .bg(palette.muted)
        .border_1()
        .border_color(palette.border)
        .hover(|st| st.bg(palette.accent))
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.fg)
        .child(label)
}

fn status_pill(
    text: impl Into<SharedString>,
    color: gpui::Hsla,
    palette: VoztraTheme,
) -> gpui::Div {
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .bg(palette.muted)
        .border_1()
        .border_color(color)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(text.into())
}

fn error_banner(msg: String, palette: VoztraTheme) -> gpui::Div {
    div()
        .w_full()
        .p(px(10.0))
        .rounded(px(layout::RADIUS_PX))
        .bg(palette.bg)
        .border_1()
        .border_color(palette.destructive)
        .text_xs()
        .text_color(palette.destructive)
        .child(SharedString::from(msg))
}

fn warning_banner(msg: impl Into<SharedString>, palette: VoztraTheme) -> gpui::Div {
    div()
        .w_full()
        .p(px(10.0))
        .rounded(px(layout::RADIUS_PX))
        .bg(palette.bg)
        .border_1()
        .border_color(palette.warning)
        .text_xs()
        .text_color(palette.warning)
        .child(msg.into())
}

fn action_btn(
    id: &'static str,
    label: String,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    border: gpui::Hsla,
    disabled: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .cursor_pointer()
        .h(px(36.0))
        .px(px(14.0))
        .rounded(px(layout::RADIUS_PX))
        .bg(bg)
        .border_1()
        .border_color(border)
        .opacity(if disabled { 0.55 } else { 1.0 })
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(SharedString::from(label))
}
