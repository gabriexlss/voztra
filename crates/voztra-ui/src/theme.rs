//! Voztra 2.0 brand tokens, Light/Dark palettes, and `gpui-component` theme synchronization.

use gpui::{App, Hsla, Window, px, rgb};
use gpui_component::theme::{Theme, ThemeMode as GpuiThemeMode};

/// Exact layout dimensions ported from Voztra v1.5.
pub mod layout {
    pub const RADIUS_PX: f32 = 10.0;
    pub const RADIUS_XL_PX: f32 = 12.0;
    pub const FONT_SIZE_PX: f32 = 14.0;
    pub const SIDEBAR_WIDTH_PX: f32 = 208.0;
    pub const SIDEBAR_COMPACT_WIDTH_PX: f32 = 180.0;
    pub const NARROW_BREAKPOINT_PX: f32 = 1020.0;
    pub const HEADER_HEIGHT_PX: f32 = 64.0;
    pub const CONTENT_MAX_WIDTH_PX: f32 = 1440.0;
    pub const CONTENT_PADDING_PX: f32 = 28.0;
    pub const CONTENT_PADDING_NARROW_X_PX: f32 = 20.0;
    pub const CONTENT_PADDING_NARROW_Y_PX: f32 = 24.0;
    pub const NAV_ITEM_HEIGHT_PX: f32 = 40.0;
    pub const PANEL_PADDING_PX: f32 = 20.0;
    pub const RESOURCE_BAR_HEIGHT_PX: f32 = 8.0;
}

/// Active color scheme mode for the Voztra UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    Light,
    #[default]
    Dark,
}

impl ThemeMode {
    /// Parses a persisted preference string (`"light"` / `"dark"`).
    pub fn parse(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("light") {
            Self::Light
        } else {
            Self::Dark
        }
    }

    /// Stable serialized key (`"light"` or `"dark"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    /// Returns the opposite theme mode.
    pub const fn toggled(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }

    /// Converts to `gpui-component`'s theme mode.
    pub const fn to_gpui(self) -> GpuiThemeMode {
        match self {
            Self::Light => GpuiThemeMode::Light,
            Self::Dark => GpuiThemeMode::Dark,
        }
    }

    /// Resolves the exact Voztra token palette for this mode.
    pub fn palette(self) -> VoztraTheme {
        match self {
            Self::Light => VoztraTheme::light(),
            Self::Dark => VoztraTheme::dark(),
        }
    }
}

/// Authoritative Voztra brand color palette (Light or Dark).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoztraTheme {
    pub mode: ThemeMode,
    pub bg: Hsla,
    pub fg: Hsla,
    pub card: Hsla,
    pub popover: Hsla,
    pub primary: Hsla,
    pub primary_fg: Hsla,
    pub secondary: Hsla,
    pub secondary_fg: Hsla,
    pub muted: Hsla,
    pub muted_fg: Hsla,
    pub accent: Hsla,
    pub accent_fg: Hsla,
    pub destructive: Hsla,
    pub destructive_fg: Hsla,
    pub border: Hsla,
    pub input: Hsla,
    pub ring: Hsla,
    pub other_usage: Hsla,
    pub free_usage: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
}

#[inline]
fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

impl VoztraTheme {
    /// Light palette matching the v1.5 design tokens exactly.
    pub fn light() -> Self {
        Self {
            mode: ThemeMode::Light,
            bg: hex(0xf7f8fa),
            fg: hex(0x20252b),
            card: hex(0xffffff),
            popover: hex(0xffffff),
            primary: hex(0x256f61),
            primary_fg: hex(0xffffff),
            secondary: hex(0xedf2f0),
            secondary_fg: hex(0x245e52),
            muted: hex(0xf0f2f4),
            muted_fg: hex(0x646d78),
            accent: hex(0xeaf2ef),
            accent_fg: hex(0x205e51),
            destructive: hex(0xbd3d43),
            destructive_fg: hex(0xffffff),
            border: hex(0xdfe3e7),
            input: hex(0xd5dbe1),
            ring: hex(0x408f7f),
            other_usage: hex(0xa4b5c5),
            free_usage: hex(0xe7ebef),
            success: hex(0x256f61),
            warning: hex(0xb7791f),
        }
    }

    /// Dark palette matching the v1.5 design tokens exactly.
    pub fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            bg: hex(0x15181c),
            fg: hex(0xe5e8eb),
            card: hex(0x1c2025),
            popover: hex(0x252a30),
            primary: hex(0x88ceba),
            primary_fg: hex(0x153c32),
            secondary: hex(0x2a3733),
            secondary_fg: hex(0xb6dfd2),
            muted: hex(0x262b31),
            muted_fg: hex(0xa1aab5),
            accent: hex(0x2c3834),
            accent_fg: hex(0xc0e6d9),
            destructive: hex(0xf18b90),
            destructive_fg: hex(0x3a1216),
            border: hex(0x333941),
            input: hex(0x414952),
            ring: hex(0x83bfae),
            other_usage: hex(0x64788e),
            free_usage: hex(0x30373f),
            success: hex(0x88ceba),
            warning: hex(0xe6b96c),
        }
    }
}

/// Applies Voztra's exact colors, radius (`10px`), and font size (`14px`) to `gpui-component`'s global [`Theme`].
pub fn sync_gpui_theme(mode: ThemeMode, window: Option<&mut Window>, cx: &mut App) {
    Theme::change(mode.to_gpui(), window, cx);
    let palette = mode.palette();

    Theme::update(cx, |theme| {
        theme.mode = mode.to_gpui();
        theme.font_size = px(layout::FONT_SIZE_PX);
        theme.radius = px(layout::RADIUS_PX);
        theme.radius_lg = px(layout::RADIUS_XL_PX);

        let c = &mut theme.colors;
        c.background = palette.bg;
        c.foreground = palette.fg;
        c.popover = palette.popover;
        c.popover_foreground = palette.fg;
        c.primary = palette.primary;
        c.primary_foreground = palette.primary_fg;
        c.primary_hover = palette.primary;
        c.primary_active = palette.primary;
        c.secondary = palette.secondary;
        c.secondary_foreground = palette.secondary_fg;
        c.secondary_hover = palette.accent;
        c.secondary_active = palette.accent;
        c.muted = palette.muted;
        c.muted_foreground = palette.muted_fg;
        c.accent = palette.accent;
        c.accent_foreground = palette.accent_fg;
        c.danger = palette.destructive;
        c.danger_foreground = palette.destructive_fg;
        c.danger_hover = palette.destructive;
        c.danger_active = palette.destructive;
        c.border = palette.border;
        c.input = palette.input;
        c.ring = palette.ring;
        c.progress_bar = palette.primary;
        c.slider_bar = palette.primary;
        c.slider_thumb = palette.card;
        c.sidebar = palette.card;
        c.sidebar_foreground = palette.fg;
        c.sidebar_border = palette.border;
        c.sidebar_accent = palette.accent;
        c.sidebar_accent_foreground = palette.accent_fg;
        c.sidebar_primary = palette.primary;
        c.sidebar_primary_foreground = palette.primary_fg;
        c.title_bar = palette.card;
        c.title_bar_border = palette.border;
        c.list = palette.card;
        c.list_hover = palette.accent;
        c.list_active = palette.secondary;
        c.list_active_border = palette.primary;
        c.success = palette.success;
        c.success_foreground = palette.primary_fg;
        c.warning = palette.warning;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_mode_toggle_and_parse() {
        assert_eq!(ThemeMode::parse("light"), ThemeMode::Light);
        assert_eq!(ThemeMode::parse("LIGHT"), ThemeMode::Light);
        assert_eq!(ThemeMode::parse("dark"), ThemeMode::Dark);
        assert_eq!(ThemeMode::parse("unknown"), ThemeMode::Dark);
        assert_eq!(ThemeMode::Light.toggled(), ThemeMode::Dark);
        assert_eq!(ThemeMode::Dark.toggled(), ThemeMode::Light);
    }

    #[test]
    fn palettes_match_brand_hex_tokens() {
        let light = VoztraTheme::light();
        let dark = VoztraTheme::dark();
        assert_eq!(light.bg, Hsla::from(rgb(0xf7f8fa)));
        assert_eq!(light.primary, Hsla::from(rgb(0x256f61)));
        assert_eq!(light.other_usage, Hsla::from(rgb(0xa4b5c5)));
        assert_eq!(light.free_usage, Hsla::from(rgb(0xe7ebef)));

        assert_eq!(dark.bg, Hsla::from(rgb(0x15181c)));
        assert_eq!(dark.card, Hsla::from(rgb(0x1c2025)));
        assert_eq!(dark.popover, Hsla::from(rgb(0x252a30)));
        assert_eq!(dark.primary, Hsla::from(rgb(0x88ceba)));
        assert_eq!(dark.other_usage, Hsla::from(rgb(0x64788e)));
        assert_eq!(dark.free_usage, Hsla::from(rgb(0x30373f)));
    }
}
