//! Remote API and local Whisper engine management page (owned by `ui-engines`).

mod editor;
mod validation;

use std::collections::HashSet;

use gpui::{
    Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use voztra_protocol::{ApiProtocol, EngineProfile, EngineProvider, InstructionMode};

use crate::shell::VoztraApp;
use crate::state::{AppState, ToastKind};
use crate::theme::{VoztraTheme, layout};
use editor::{EngineEditorState, TestOutcome, render_editor_card};
use validation::{
    KeyStatus, WHISPER_ENGINE_ID, key_status, new_draft_profile, protocol_slug, provider_label,
};

/// Renders the engines configuration page.
pub fn render_engines(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let view = window.use_keyed_state("voztra-engines-page-view", cx, |window, cx| {
        EnginesPageView::new(state.clone(), window, cx)
    });
    div().w_full().child(view)
}

/// Stateful GPUI view owning the inline [`EngineEditorState`] and connection overview actions.
pub struct EnginesPageView {
    state: Entity<AppState>,
    pub editor: Option<EngineEditorState>,
    /// Tracks profile IDs known to hold a session-only key (never stores raw secret values).
    session_only_ids: HashSet<String>,
    /// Tracks temporary drafts created/applied locally when backend snapshots lag.
    _state_sub: Subscription,
}

impl EnginesPageView {
    fn new(state: Entity<AppState>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state_sub = cx.observe(&state, |_view, _state, cx| {
            cx.notify();
        });
        Self {
            state,
            editor: None,
            session_only_ids: HashSet::new(),
            _state_sub: state_sub,
        }
    }

    fn secure_storage(&self, cx: &Context<Self>) -> bool {
        self.state
            .read(cx)
            .snapshot
            .engines
            .as_ref()
            .is_some_and(|e| e.secure_storage)
    }

    pub fn open_new_draft(
        &mut self,
        provider: EngineProvider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = new_draft_profile(provider);
        let secure = self.secure_storage(cx);
        self.editor = Some(EngineEditorState::from_profile(
            draft, true, secure, window, cx,
        ));
        cx.notify();
    }

    pub fn open_edit_profile(
        &mut self,
        profile: EngineProfile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let secure = self.secure_storage(cx);
        self.editor = Some(EngineEditorState::from_profile(
            profile, false, secure, window, cx,
        ));
        cx.notify();
    }

    pub fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        cx.notify();
    }

    pub fn apply_preset(
        &mut self,
        provider: EngineProvider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.editor.as_mut() {
            editor.apply_preset(provider, window, cx);
            cx.notify();
        }
    }

    pub fn set_protocol(
        &mut self,
        protocol: ApiProtocol,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.editor.as_mut() {
            editor.set_protocol(protocol, window, cx);
            cx.notify();
        }
    }

    pub fn set_instruction_mode(&mut self, mode: InstructionMode, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.instruction_mode = mode;
            cx.notify();
        }
    }

    pub fn set_remember_key(&mut self, remember: bool, cx: &mut Context<Self>) {
        let secure = self.secure_storage(cx);
        if let Some(editor) = self.editor.as_mut() {
            editor.remember_key = remember && secure;
            editor.field_errors.api_key = None;
            cx.notify();
        }
    }

    pub fn step_chunk(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.step_chunk_seconds(delta, window, cx);
            cx.notify();
        }
    }

    pub fn select_remote_model(
        &mut self,
        model_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.editor.as_mut() {
            editor
                .model_input
                .update(cx, |inp, cx| inp.set_value(model_id, window, cx));
            cx.notify();
        }
    }

    pub fn fetch_remote_models(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self
            .editor
            .as_ref()
            .map(|e| e.editing_id.clone())
            .filter(|id| !id.is_empty())
        else {
            if let Some(editor) = self.editor.as_mut() {
                editor.models_error = Some(
                    "Aplique temporariamente ou salve a conexão antes de listar os modelos."
                        .to_string(),
                );
                cx.notify();
            }
            return;
        };

        let bridge = self.state.read(cx).bridge.clone();
        match bridge.engine_models(id) {
            Ok(models) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.models_error = if models.is_empty() {
                        Some("Nenhum modelo retornado pelo provedor.".to_string())
                    } else {
                        None
                    };
                    editor.remote_models = models;
                }
            }
            Err(err) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.models_error = Some(err);
                }
            }
        }
        cx.notify();
    }

    pub fn apply_draft(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let secure = self.secure_storage(cx);
        let validated = {
            let Some(editor) = self.editor.as_mut() else {
                return;
            };
            editor.validate(false, secure, cx)
        };

        let (mut profile, key) = match validated {
            Ok(ok) => ok,
            Err(_) => {
                cx.notify();
                return;
            }
        };

        profile.temporary = Some(true);
        let has_new_key = key.is_some();
        let bridge = self.state.read(cx).bridge.clone();
        match bridge.apply_engine(profile.clone(), key) {
            Ok(()) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.temporary = true;
                    if has_new_key {
                        editor.has_key = true;
                    }
                    editor.test_outcome = None;
                }
                if !profile.id.is_empty() && has_new_key {
                    self.session_only_ids.insert(profile.id);
                }
                self.state.update(cx, |s, cx| {
                    s.push_toast(
                        ToastKind::Info,
                        "Rascunho aplicado temporariamente (somente nesta sessão).",
                    );
                    cx.notify();
                });
            }
            Err(err) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.field_errors.general = Some(err.clone());
                }
                self.state.update(cx, |s, cx| {
                    s.push_toast(ToastKind::Error, err);
                    cx.notify();
                });
            }
        }
        cx.notify();
    }

    pub fn save_connection(&mut self, cx: &mut Context<Self>) {
        let secure = self.secure_storage(cx);
        let remember_key = self
            .editor
            .as_ref()
            .is_some_and(|e| e.remember_key && secure);
        let validated = {
            let Some(editor) = self.editor.as_mut() else {
                return;
            };
            editor.validate(remember_key, secure, cx)
        };

        let (mut profile, key) = match validated {
            Ok(ok) => ok,
            Err(_) => {
                cx.notify();
                return;
            }
        };

        profile.temporary = Some(false);
        let has_new_key = key.is_some();
        let bridge = self.state.read(cx).bridge.clone();
        match bridge.save_engine(profile, key, remember_key) {
            Ok(saved) => {
                if has_new_key {
                    if remember_key {
                        self.session_only_ids.remove(&saved.id);
                    } else if !saved.id.is_empty() {
                        self.session_only_ids.insert(saved.id.clone());
                    }
                }
                let saved_name = saved.name.clone();
                self.editor = None;
                self.state.update(cx, |s, cx| {
                    s.push_toast(
                        ToastKind::Success,
                        format!("Conexão '{saved_name}' salva."),
                    );
                    cx.notify();
                });
            }
            Err(err) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.field_errors.general = Some(err.clone());
                }
                self.state.update(cx, |s, cx| {
                    s.push_toast(ToastKind::Error, err);
                    cx.notify();
                });
            }
        }
        cx.notify();
    }

    pub fn discard_or_cancel(&mut self, cx: &mut Context<Self>) {
        let draft_to_discard = self
            .editor
            .as_ref()
            .filter(|e| e.temporary && !e.is_new && !e.editing_id.is_empty())
            .map(|e| e.editing_id.clone());

        if let Some(id) = draft_to_discard {
            let bridge = self.state.read(cx).bridge.clone();
            if let Err(err) = bridge.discard_engine_draft(id.clone()) {
                if let Some(editor) = self.editor.as_mut() {
                    editor.field_errors.general = Some(err.clone());
                }
                self.state.update(cx, |s, cx| {
                    s.push_toast(ToastKind::Error, err);
                    cx.notify();
                });
                cx.notify();
                return;
            }
            self.session_only_ids.remove(&id);
            self.state.update(cx, |s, cx| {
                s.push_toast(ToastKind::Info, "Rascunho temporário descartado.");
                cx.notify();
            });
        }
        self.editor = None;
        cx.notify();
    }

    pub fn run_test(&mut self, cx: &mut Context<Self>) {
        let id = self
            .editor
            .as_ref()
            .map(|e| e.editing_id.clone())
            .unwrap_or_default();
        if id.is_empty() {
            if let Some(editor) = self.editor.as_mut() {
                editor.test_outcome = Some(TestOutcome::Error(
                    "Aplique temporariamente ou salve a conexão antes de testar com áudio."
                        .to_string(),
                ));
            }
            cx.notify();
            return;
        }

        let bridge = self.state.read(cx).bridge.clone();
        match bridge.test_engine(id) {
            Ok(result) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.test_outcome = Some(TestOutcome::Success(Box::new(result)));
                }
                self.state.update(cx, |s, cx| {
                    s.push_toast(ToastKind::Success, "Teste de áudio concluído.");
                    cx.notify();
                });
            }
            Err(err) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.test_outcome = Some(TestOutcome::Error(err.clone()));
                }
                self.state.update(cx, |s, cx| {
                    s.push_toast(ToastKind::Error, err);
                    cx.notify();
                });
            }
        }
        cx.notify();
    }

    fn switch_to(&mut self, id: String, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.switch_engine(&id);
            cx.notify();
        });
    }

    fn delete_profile(&mut self, id: String, cx: &mut Context<Self>) {
        let active_id = self.state.read(cx).active_engine_id().to_string();
        if id == active_id {
            self.state.update(cx, |s, cx| {
                s.push_toast(
                    ToastKind::Warning,
                    "Ative outro motor antes de excluir a conexão em uso.",
                );
                cx.notify();
            });
            return;
        }

        let bridge = self.state.read(cx).bridge.clone();
        match bridge.delete_engine(id.clone()) {
            Ok(()) => {
                self.session_only_ids.remove(&id);
                if self
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.editing_id == id)
                {
                    self.editor = None;
                }
                self.state.update(cx, |s, cx| {
                    s.push_toast(ToastKind::Info, "Conexão removida.");
                    cx.notify();
                });
            }
            Err(err) => {
                self.state.update(cx, |s, cx| {
                    s.push_toast(ToastKind::Error, err);
                    cx.notify();
                });
            }
        }
        cx.notify();
    }
}

impl Render for EnginesPageView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            palette,
            active_id,
            can_switch,
            secure_storage,
            profiles,
            busy_hint,
            local_label,
            edit_label,
            delete_label,
            save_label,
            cancel_label,
            apply_label,
            discard_label,
            test_label,
        ) = {
            let s = self.state.read(cx);
            let engines = s.snapshot.engines.as_ref();
            (
                s.palette(),
                s.active_engine_id().to_string(),
                s.can_switch_engine(),
                engines.is_some_and(|e| e.secure_storage),
                engines
                    .map(|e| {
                        e.profiles
                            .iter()
                            .filter(|p| p.id != WHISPER_ENGINE_ID)
                            .cloned()
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
                s.t("shell.engine_busy_hint").to_string(),
                s.t("shell.engine_local").to_string(),
                s.t("common.edit").to_string(),
                s.t("common.delete").to_string(),
                s.t("common.save").to_string(),
                s.t("common.cancel").to_string(),
                s.t("common.apply").to_string(),
                s.t("common.discard").to_string(),
                s.t("common.test").to_string(),
            )
        };

        let mut root = div().w_full().flex().flex_col().gap(px(16.0));

        if !can_switch {
            root = root.child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(layout::RADIUS_PX))
                    .bg(palette.card)
                    .border_1()
                    .border_color(palette.warning)
                    .text_xs()
                    .text_color(palette.warning)
                    .child(SharedString::from(busy_hint)),
            );
        }

        // 1. Local Whisper Card
        let whisper_active = active_id == WHISPER_ENGINE_ID;
        root = root.child(render_local_whisper_card(
            local_label,
            whisper_active,
            can_switch,
            palette,
            cx,
        ));

        // 2. Configured API Connections Header
        root = root.child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .pt(px(4.0))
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
                                .child("Conexões de API configuradas"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted_fg)
                                .child(if secure_storage {
                                    "Chaves salvas usam o cofre seguro do sistema operacional."
                                } else {
                                    "Cofre seguro do SO indisponível — apenas chaves de sessão são permitidas."
                                }),
                        ),
                )
                .child(
                    div()
                        .id("engine-new-connection")
                        .cursor_pointer()
                        .h(px(36.0))
                        .px(px(14.0))
                        .rounded(px(layout::RADIUS_PX))
                        .bg(palette.primary)
                        .text_color(palette.primary_fg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_click(cx.listener(|view, _ev, window, cx| {
                            view.open_new_draft(EngineProvider::Openai, window, cx);
                        }))
                        .child("+ Nova conexão"),
                ),
        );

        // 3. Inline Editor Card (when open)
        if let Some(editor) = &self.editor {
            root = root.child(render_editor_card(
                editor,
                palette,
                secure_storage,
                !can_switch,
                save_label,
                cancel_label,
                apply_label,
                discard_label,
                test_label,
                cx,
            ));
        }

        // 4. API Connections List
        if profiles.is_empty() {
            root = root.child(
                div()
                    .w_full()
                    .p(px(layout::PANEL_PADDING_PX))
                    .rounded(px(layout::RADIUS_XL_PX))
                    .bg(palette.card)
                    .border_1()
                    .border_color(palette.border)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.fg)
                            .child("Nenhuma conexão de API configurada ainda."),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted_fg)
                            .child("Clique em \"+ Nova conexão\" para adicionar OpenAI, Gemini ou um endpoint compatível."),
                    ),
            );
        } else {
            let mut list = div().w_full().flex().flex_col().gap(px(12.0));
            for profile in profiles {
                let is_active = profile.id == active_id;
                let session_only = self.session_only_ids.contains(&profile.id);
                list = list.child(render_profile_card(
                    profile,
                    is_active,
                    can_switch,
                    session_only,
                    edit_label.clone(),
                    delete_label.clone(),
                    palette,
                    cx,
                ));
            }
            root = root.child(list);
        }

        root
    }
}

fn render_local_whisper_card(
    title: String,
    is_active: bool,
    can_switch: bool,
    palette: VoztraTheme,
    cx: &mut Context<EnginesPageView>,
) -> impl IntoElement {
    let activate_disabled = is_active || !can_switch;
    div()
        .id("engine-card-whisper")
        .w_full()
        .p(px(layout::PANEL_PADDING_PX))
        .rounded(px(layout::RADIUS_XL_PX))
        .bg(palette.card)
        .border_1()
        .border_color(if is_active {
            palette.primary
        } else {
            palette.border
        })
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
                        .child(if is_active {
                            badge("Ativo", palette.primary, palette).into_any_element()
                        } else {
                            div().into_any_element()
                        })
                        .child(badge("Offline", palette.success, palette)),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.muted_fg)
                        .child("Processamento local · Whisper (CPU + Vulkan)"),
                ),
        )
        .child(
            div()
                .id("engine-activate-whisper")
                .cursor_pointer()
                .h(px(36.0))
                .px(px(14.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(if is_active {
                    palette.secondary
                } else {
                    palette.primary
                })
                .text_color(if is_active {
                    palette.secondary_fg
                } else {
                    palette.primary_fg
                })
                .opacity(if activate_disabled { 0.6 } else { 1.0 })
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .on_click(cx.listener(move |view, _ev, _window, cx| {
                    if !activate_disabled {
                        view.switch_to(WHISPER_ENGINE_ID.to_string(), cx);
                    }
                }))
                .child(if is_active { "Ativo" } else { "Ativar" }),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_profile_card(
    profile: EngineProfile,
    is_active: bool,
    can_switch: bool,
    session_only: bool,
    edit_label: String,
    delete_label: String,
    palette: VoztraTheme,
    cx: &mut Context<EnginesPageView>,
) -> impl IntoElement {
    let profile_id = profile.id.clone();
    let profile_for_edit = profile.clone();
    let profile_for_switch = profile.id.clone();
    let profile_for_delete = profile.id.clone();

    let key_badge = key_status(&profile, session_only);
    let key_color = match key_badge {
        KeyStatus::Saved => palette.success,
        KeyStatus::SessionOnly => palette.warning,
        KeyStatus::Missing => palette.muted_fg,
    };

    let proto = protocol_slug(profile.protocol);
    let prov = provider_label(profile.provider);
    let is_temp = profile.temporary.unwrap_or(false);
    let model_text = if profile.model.trim().is_empty() {
        "Modelo não definido".to_string()
    } else {
        profile.model.clone()
    };
    let activate_disabled = is_active || !can_switch;
    let delete_disabled = is_active;

    div()
        .id(ElementId::Name(SharedString::from(format!(
            "engine-card-{profile_id}"
        ))))
        .w_full()
        .p(px(layout::PANEL_PADDING_PX))
        .rounded(px(layout::RADIUS_XL_PX))
        .bg(palette.card)
        .border_1()
        .border_color(if is_active {
            palette.primary
        } else {
            palette.border
        })
        .flex()
        .flex_col()
        .gap(px(12.0))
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
                        .min_w(px(220.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.fg)
                                        .child(SharedString::from(profile.name)),
                                )
                                .child(if is_active {
                                    badge("Ativo", palette.primary, palette).into_any_element()
                                } else {
                                    div().into_any_element()
                                })
                                .child(badge(prov, palette.secondary_fg, palette))
                                .child(badge(proto, palette.fg, palette))
                                .child(badge(key_badge.label(), key_color, palette))
                                .child(if is_temp {
                                    badge("Rascunho temporário", palette.warning, palette)
                                        .into_any_element()
                                } else {
                                    div().into_any_element()
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .gap(px(12.0))
                                .text_xs()
                                .text_color(palette.muted_fg)
                                .child(SharedString::from(format!("URL: {}", profile.base_url)))
                                .child(SharedString::from(format!("Modelo: {model_text}")))
                                .child(SharedString::from(format!(
                                    "Bloco: {}s",
                                    profile.chunk_seconds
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
                        .child(
                            div()
                                .id(ElementId::Name(SharedString::from(format!(
                                    "engine-activate-{profile_id}"
                                ))))
                                .cursor_pointer()
                                .h(px(34.0))
                                .px(px(12.0))
                                .rounded(px(8.0))
                                .bg(if is_active {
                                    palette.secondary
                                } else {
                                    palette.primary
                                })
                                .text_color(if is_active {
                                    palette.secondary_fg
                                } else {
                                    palette.primary_fg
                                })
                                .opacity(if activate_disabled { 0.6 } else { 1.0 })
                                .flex()
                                .items_center()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .on_click(cx.listener(move |view, _ev, _window, cx| {
                                    if !activate_disabled {
                                        view.switch_to(profile_for_switch.clone(), cx);
                                    }
                                }))
                                .child(if is_active { "Ativo" } else { "Ativar" }),
                        )
                        .child(
                            div()
                                .id(ElementId::Name(SharedString::from(format!(
                                    "engine-edit-{profile_id}"
                                ))))
                                .cursor_pointer()
                                .h(px(34.0))
                                .px(px(12.0))
                                .rounded(px(8.0))
                                .bg(palette.muted)
                                .border_1()
                                .border_color(palette.border)
                                .hover(|st| st.bg(palette.accent))
                                .flex()
                                .items_center()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.fg)
                                .on_click(cx.listener(move |view, _ev, window, cx| {
                                    view.open_edit_profile(profile_for_edit.clone(), window, cx);
                                }))
                                .child(SharedString::from(edit_label)),
                        )
                        .child(
                            div()
                                .id(ElementId::Name(SharedString::from(format!(
                                    "engine-delete-{profile_id}"
                                ))))
                                .cursor_pointer()
                                .h(px(34.0))
                                .px(px(12.0))
                                .rounded(px(8.0))
                                .bg(palette.muted)
                                .border_1()
                                .border_color(if delete_disabled {
                                    palette.border
                                } else {
                                    palette.destructive
                                })
                                .opacity(if delete_disabled { 0.45 } else { 1.0 })
                                .flex()
                                .items_center()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if delete_disabled {
                                    palette.muted_fg
                                } else {
                                    palette.destructive
                                })
                                .on_click(cx.listener(move |view, _ev, _window, cx| {
                                    if !delete_disabled {
                                        view.delete_profile(profile_for_delete.clone(), cx);
                                    }
                                }))
                                .child(SharedString::from(delete_label)),
                        ),
                ),
        )
}

fn badge(text: impl Into<SharedString>, color: gpui::Hsla, palette: VoztraTheme) -> gpui::Div {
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
