//! Release notes / changelog timeline page (owned by `ui-meta`).
//!
//! Reads the embedded `assets/releases.json` offline with a lightweight zero-dependency
//! JSON parser so `voztra-ui` does not need direct `serde`/`serde_json` dependencies.

use gpui::{
    Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};

use crate::pages::page_card;
use crate::shell::VoztraApp;
use crate::state::{AppState, PageId, ToastKind};
use crate::theme::layout;

const EMBEDDED_RELEASES_JSON: &str = include_str!("../../../../assets/releases.json");
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_URL: &str = "https://github.com/gabriexlss/voztra/releases";

/// Parsed entry from `assets/releases.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNote {
    pub version: String,
    pub title: String,
    pub changes: Vec<String>,
}

/// Returns the embedded release notes parsed from `assets/releases.json`.
pub fn embedded_release_notes() -> Vec<ReleaseNote> {
    parse_release_notes(EMBEDDED_RELEASES_JSON).unwrap_or_default()
}

/// Returns `true` when `notes` already contains an entry matching `version`.
pub fn has_release_version(notes: &[ReleaseNote], version: &str) -> bool {
    notes.iter().any(|note| note.version == version)
}

/// Renders the Release Notes / Novidades page.
pub fn render_news(
    state: &Entity<AppState>,
    _window: &mut gpui::Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    let palette = s.palette();
    let is_en = s.i18n.locale().starts_with("en");
    let current_badge = tr(s.t("news.current_badge"), if is_en { "Current" } else { "Atual" });
    let preview_badge = tr(
        s.t("news.release_notes_label"),
        if is_en { "Release notes" } else { "Notas de versão" },
    );
    let open_releases_label = tr(
        s.t("news.open_github_releases"),
        if is_en { "Open GitHub Releases" } else { "Ver releases no GitHub" },
    );
    let check_updates_label = tr(
        s.t("updates.check"),
        if is_en { "Check for updates" } else { "Verificar atualizações" },
    );
    let offline_hint = tr(
        s.t("news.offline_hint"),
        if is_en {
            "Embedded release history available offline."
        } else {
            "Histórico de versões embutido e disponível offline."
        },
    );
    let v2_title = tr(
        s.t("news.v2_highlight_title"),
        if is_en {
            "Native Rust + GPUI desktop rebuild"
        } else {
            "Reconstrução nativa em Rust + GPUI"
        },
    );
    let v2_subtitle = tr(
        s.t("news.v2_highlight_desc"),
        if is_en {
            "Voztra 2.0 replaces Electron and Python with a native Rust architecture featuring direct Vulkan/CPU Whisper inference, SQLite FTS5 history, and JSON-based localization."
        } else {
            "O Voztra 2.0 substitui Electron e Python por uma arquitetura nativa em Rust com inferência Whisper direta via Vulkan/CPU, histórico SQLite FTS5 e localização em JSON."
        },
    );
    let v2_points: Vec<&str> = if is_en {
        vec![
            "Native GPUI interface with persistent sidebar, Light/Dark themes, and zero webview overhead.",
            "Bundled SQLite FTS5 searchable transcription history with inline rename and TXT/SRT/VTT/JSON export.",
            "Community-friendly JSON i18n: drop any <lang>.json file into the locales/ folder to translate the entire app.",
            "Decoupled local Whisper and remote API workers with live resource telemetry.",
        ]
    } else {
        vec![
            "Interface nativa em GPUI com barra lateral persistente, temas Claro/Escuro e sem webview.",
            "Histórico pesquisável com SQLite FTS5, renomeação inline e exportação TXT/SRT/VTT/JSON.",
            "Internacionalização simples em JSON: adicione qualquer <idioma>.json na pasta locales/ para traduzir o app.",
            "Motores Whisper local e APIs remotas isolados com telemetria de recursos em tempo real.",
        ]
    };

    let notes = embedded_release_notes();
    let has_current_in_json = has_release_version(&notes, CURRENT_VERSION);

    let state_updates = state.clone();
    let state_releases = state.clone();

    let header_bar = page_card(palette)
        .child(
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
                                        .text_base()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.fg)
                                        .child(SharedString::from(preview_badge)),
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
                                        .child(SharedString::from(format!("v{CURRENT_VERSION}"))),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted_fg)
                                .child(SharedString::from(offline_hint)),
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
                                .id("news-open-settings-updates")
                                .cursor_pointer()
                                .h(px(34.0))
                                .px(px(12.0))
                                .rounded(px(layout::RADIUS_PX))
                                .bg(palette.secondary)
                                .text_color(palette.secondary_fg)
                                .hover(|st| st.bg(palette.accent))
                                .flex()
                                .items_center()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                                    state_updates.update(cx, |s, cx| {
                                        s.set_page(PageId::Settings);
                                        cx.notify();
                                    });
                                }))
                                .child(SharedString::from(check_updates_label)),
                        )
                        .child(
                            div()
                                .id("news-open-github-releases")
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
                                    state_releases.update(cx, |s, cx| {
                                        if let Err(err) =
                                            s.bridge.open_reference(RELEASES_URL.to_string())
                                        {
                                            s.push_toast(ToastKind::Error, err);
                                        }
                                        cx.notify();
                                    });
                                }))
                                .child(SharedString::from(open_releases_label)),
                        ),
                ),
        );

    let mut timeline = div().flex().flex_col().gap(px(0.0)).w_full();

    // Show a graceful Voztra 2.0.0 highlight card whenever releases.json doesn't yet list 2.0.0.
    if !has_current_in_json {
        let mut points_list = div().flex().flex_col().gap(px(6.0)).w_full();
        for point in v2_points {
            points_list = points_list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(8.0))
                    .child(
                        div()
                            .mt(px(6.0))
                            .size(px(6.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(palette.primary),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(palette.fg)
                            .child(SharedString::from(point)),
                    ),
            );
        }

        let highlight_card = div()
            .id("news-card-2.0.0-highlight")
            .flex_1()
            .p(px(layout::PANEL_PADDING_PX))
            .rounded(px(layout::RADIUS_XL_PX))
            .bg(palette.card)
            .border_1()
            .border_color(palette.primary)
            .flex()
            .flex_col()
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
                            .px(px(9.0))
                            .py(px(3.0))
                            .rounded_full()
                            .bg(palette.primary)
                            .text_color(palette.primary_fg)
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .child(SharedString::from(format!("v{CURRENT_VERSION}"))),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded_full()
                            .bg(palette.accent)
                            .text_color(palette.accent_fg)
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::from(current_badge.clone())),
                    ),
            )
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.fg)
                    .child(SharedString::from(v2_title)),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(palette.muted_fg)
                    .child(SharedString::from(v2_subtitle)),
            )
            .child(points_list);

        timeline = timeline.child(timeline_row(
            true,
            !notes.is_empty(),
            palette,
            highlight_card,
        ));
    }

    let total = notes.len();
    for (idx, note) in notes.into_iter().enumerate() {
        let is_current = note.version == CURRENT_VERSION;
        let is_latest_in_file = !has_current_in_json && idx == 0;
        let show_connector = idx + 1 < total;
        let card_id = ElementId::Name(SharedString::from(format!("news-release-{}", note.version)));

        let mut changes_list = div().flex().flex_col().gap(px(6.0)).w_full();
        for change in note.changes {
            changes_list = changes_list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(8.0))
                    .child(
                        div()
                            .mt(px(6.0))
                            .size(px(5.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(if is_current {
                                palette.primary
                            } else {
                                palette.muted_fg
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(palette.fg)
                            .child(SharedString::from(change)),
                    ),
            );
        }

        let mut badges = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .px(px(9.0))
                    .py(px(3.0))
                    .rounded_full()
                    .bg(if is_current {
                        palette.primary
                    } else {
                        palette.secondary
                    })
                    .text_color(if is_current {
                        palette.primary_fg
                    } else {
                        palette.secondary_fg
                    })
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .child(SharedString::from(format!("v{}", note.version))),
            );

        if is_current {
            badges = badges.child(
                div()
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(palette.accent)
                    .text_color(palette.accent_fg)
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(SharedString::from(current_badge.clone())),
            );
        } else if is_latest_in_file {
            badges = badges.child(
                div()
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(palette.muted)
                    .text_color(palette.muted_fg)
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(SharedString::from(if is_en {
                        "Previous series"
                    } else {
                        "Série anterior"
                    })),
            );
        }

        let card = div()
            .id(card_id)
            .flex_1()
            .p(px(layout::PANEL_PADDING_PX))
            .rounded(px(layout::RADIUS_XL_PX))
            .bg(palette.card)
            .border_1()
            .border_color(if is_current {
                palette.primary
            } else {
                palette.border
            })
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(badges)
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.fg)
                    .child(SharedString::from(note.title)),
            )
            .child(changes_list);

        timeline = timeline.child(timeline_row(is_current, show_connector, palette, card));
    }

    if total == 0 {
        timeline = timeline.child(
            page_card(palette).child(
                div()
                    .text_sm()
                    .text_color(palette.muted_fg)
                    .child(SharedString::from(if is_en {
                        "No release notes found."
                    } else {
                        "Nenhuma nota de versão encontrada."
                    })),
            ),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .w_full()
        .child(header_bar)
        .child(timeline)
}

fn timeline_row(
    is_current: bool,
    has_next: bool,
    palette: crate::theme::VoztraTheme,
    card: impl IntoElement,
) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_row()
        .items_stretch()
        .gap(px(14.0))
        .child(
            div()
                .w(px(18.0))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .mt(px(22.0))
                        .size(px(if is_current { 12.0 } else { 10.0 }))
                        .rounded_full()
                        .bg(if is_current {
                            palette.primary
                        } else {
                            palette.muted
                        })
                        .border_2()
                        .border_color(if is_current {
                            palette.primary
                        } else {
                            palette.border
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .w(px(2.0))
                        .mt(px(6.0))
                        .bg(if has_next {
                            palette.border
                        } else {
                            palette.bg
                        }),
                ),
        )
        .child(div().flex_1().min_w_0().pb(px(14.0)).child(card))
}

fn tr(translated: &str, fallback: &str) -> String {
    if translated.is_empty() || translated.contains('.') && !translated.contains(' ') {
        fallback.to_string()
    } else {
        translated.to_string()
    }
}

/// Parses a JSON array of `{ "version", "title", "changes": [...] }` release notes.
///
/// Unknown object fields are skipped so future schema additions in `releases.json`
/// remain forward-compatible.
pub fn parse_release_notes(input: &str) -> Result<Vec<ReleaseNote>, String> {
    let mut parser = JsonParser::new(input);
    parser.skip_ws();
    parser.expect_byte(b'[')?;
    let mut notes = Vec::new();
    parser.skip_ws();
    if parser.peek_byte() == Some(b']') {
        let _ = parser.expect_byte(b']');
        return Ok(notes);
    }

    loop {
        parser.skip_ws();
        let note = parser.parse_release_note()?;
        notes.push(note);
        parser.skip_ws();
        match parser.peek_byte() {
            Some(b',') => parser.pos += 1,
            Some(b']') => {
                let _ = parser.expect_byte(b']');
                break;
            }
            Some(b) => {
                return Err(format!(
                    "expected ',' or ']' at byte {}, found '{}'",
                    parser.pos, b as char
                ));
            }
            None => return Err("unexpected EOF inside releases array".to_string()),
        }
    }
    Ok(notes)
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek_byte(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), String> {
        match self.peek_byte() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            Some(b) => Err(format!(
                "expected '{}' at byte {}, found '{}'",
                expected as char, self.pos, b as char
            )),
            None => Err(format!(
                "expected '{}' at EOF (byte {})",
                expected as char, self.pos
            )),
        }
    }

    fn parse_release_note(&mut self) -> Result<ReleaseNote, String> {
        self.expect_byte(b'{')?;
        let mut version = String::new();
        let mut title = String::new();
        let mut changes = Vec::new();

        self.skip_ws();
        if self.peek_byte() == Some(b'}') {
            self.pos += 1;
            return Ok(ReleaseNote {
                version,
                title,
                changes,
            });
        }

        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_byte(b':')?;
            self.skip_ws();
            match key.as_str() {
                "version" => version = self.parse_string()?,
                "title" => title = self.parse_string()?,
                "changes" => changes = self.parse_string_array()?,
                _ => self.skip_value()?,
            }
            self.skip_ws();
            match self.peek_byte() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(b) => {
                    return Err(format!(
                        "expected ',' or '}}' at byte {}, found '{}'",
                        self.pos, b as char
                    ));
                }
                None => return Err("unexpected EOF inside release object".to_string()),
            }
        }

        Ok(ReleaseNote {
            version,
            title,
            changes,
        })
    }

    fn parse_string_array(&mut self) -> Result<Vec<String>, String> {
        self.expect_byte(b'[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek_byte() == Some(b']') {
            self.pos += 1;
            return Ok(items);
        }
        loop {
            self.skip_ws();
            items.push(self.parse_string()?);
            self.skip_ws();
            match self.peek_byte() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                Some(b) => {
                    return Err(format!(
                        "expected ',' or ']' at byte {}, found '{}'",
                        self.pos, b as char
                    ));
                }
                None => return Err("unexpected EOF inside changes array".to_string()),
            }
        }
        Ok(items)
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect_byte(b'"')?;
        let start = self.pos;
        let mut out = String::new();
        let mut slice_start = start;

        while let Some(&b) = self.bytes.get(self.pos) {
            if b == b'"' {
                if slice_start < self.pos {
                    let chunk = std::str::from_utf8(&self.bytes[slice_start..self.pos])
                        .map_err(|e| format!("invalid UTF-8 in string: {e}"))?;
                    out.push_str(chunk);
                }
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                if slice_start < self.pos {
                    let chunk = std::str::from_utf8(&self.bytes[slice_start..self.pos])
                        .map_err(|e| format!("invalid UTF-8 in string: {e}"))?;
                    out.push_str(chunk);
                }
                self.pos += 1;
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| "unexpected EOF in string escape".to_string())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex_u16()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.bytes.get(self.pos) == Some(&b'\\')
                                && self.bytes.get(self.pos + 1) == Some(&b'u')
                            {
                                self.pos += 2;
                                let low = self.parse_hex_u16()?;
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let combined = 0x10000
                                        + (((code as u32 - 0xD800) << 10)
                                            | (low as u32 - 0xDC00));
                                    if let Some(ch) = char::from_u32(combined) {
                                        out.push(ch);
                                    }
                                }
                            }
                        } else if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        }
                    }
                    other => {
                        return Err(format!("invalid escape '\\{}' at byte {}", other as char, self.pos));
                    }
                }
                slice_start = self.pos;
            } else {
                self.pos += 1;
            }
        }
        Err("unterminated JSON string".to_string())
    }

    fn parse_hex_u16(&mut self) -> Result<u16, String> {
        if self.pos + 4 > self.bytes.len() {
            return Err("unexpected EOF in \\uXXXX escape".to_string());
        }
        let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
            .map_err(|_| "invalid UTF-8 in \\uXXXX escape".to_string())?;
        self.pos += 4;
        u16::from_str_radix(hex, 16)
            .map_err(|_| format!("invalid hex digits '{hex}' in \\uXXXX escape"))
    }

    fn skip_value(&mut self) -> Result<(), String> {
        self.skip_ws();
        match self.peek_byte() {
            Some(b'"') => {
                let _ = self.parse_string()?;
                Ok(())
            }
            Some(b'{') => {
                self.pos += 1;
                self.skip_ws();
                if self.peek_byte() == Some(b'}') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_ws();
                    let _ = self.parse_string()?;
                    self.skip_ws();
                    self.expect_byte(b':')?;
                    self.skip_value()?;
                    self.skip_ws();
                    match self.peek_byte() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err("malformed skipped object".to_string()),
                    }
                }
            }
            Some(b'[') => {
                self.pos += 1;
                self.skip_ws();
                if self.peek_byte() == Some(b']') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_value()?;
                    self.skip_ws();
                    match self.peek_byte() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err("malformed skipped array".to_string()),
                    }
                }
            }
            Some(b't') => self.expect_literal(b"true"),
            Some(b'f') => self.expect_literal(b"false"),
            Some(b'n') => self.expect_literal(b"null"),
            Some(b) if b == b'-' || b.is_ascii_digit() => {
                while let Some(&c) = self.bytes.get(self.pos) {
                    if c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E') {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                Ok(())
            }
            Some(b) => Err(format!("unexpected byte '{}' at {}", b as char, self.pos)),
            None => Err("unexpected EOF while skipping JSON value".to_string()),
        }
    }

    fn expect_literal(&mut self, literal: &[u8]) -> Result<(), String> {
        if self.bytes.get(self.pos..self.pos + literal.len()) == Some(literal) {
            self.pos += literal.len();
            Ok(())
        } else {
            Err(format!(
                "expected literal '{}' at byte {}",
                std::str::from_utf8(literal).unwrap_or("?"),
                self.pos
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_embedded_releases_json() {
        let notes = parse_release_notes(EMBEDDED_RELEASES_JSON)
            .expect("embedded assets/releases.json must parse cleanly");
        assert!(!notes.is_empty());
        assert_eq!(notes[0].version, "1.5.0");
        assert!(!notes[0].title.is_empty());
        assert!(!notes[0].changes.is_empty());
        assert!(notes.iter().any(|n| n.version == "1.0.0"));
        assert!(notes.iter().any(|n| n.title.contains("Olá, Voztra")));
    }

    #[test]
    fn parses_unicode_escapes_and_skips_unknown_fields() {
        let raw = r#"[
            {
                "version": "2.0.0",
                "title": "Nativo \u2014 Rust + GPUI",
                "date": "2026-12-19",
                "meta": { "prerelease": false, "assets": [1, 2, 3] },
                "changes": ["Linha 1\ncom quebra", "Aspas \"internas\" e barra \\"]
            }
        ]"#;
        let notes = parse_release_notes(raw).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].version, "2.0.0");
        assert_eq!(notes[0].title, "Nativo — Rust + GPUI");
        assert_eq!(notes[0].changes[0], "Linha 1\ncom quebra");
        assert_eq!(notes[0].changes[1], "Aspas \"internas\" e barra \\");
        assert!(has_release_version(&notes, "2.0.0"));
        assert!(!has_release_version(&notes, "2.1.0"));
    }

    #[test]
    fn rejects_invalid_json() {
        assert!(parse_release_notes("{}").is_err());
        assert!(parse_release_notes(r#"[{"version": "1.0.0""#).is_err());
    }
}
