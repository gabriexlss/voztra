//! Reusable GPUI component kit shared across the shell and Wave 3 pages.

pub mod confirmation_host;
pub mod engine_switcher;
pub mod quant_slider;
pub mod resource_bar;
pub mod resource_monitor;
pub mod toasts;

pub use confirmation_host::render_confirmation_host;
pub use engine_switcher::render_engine_switcher;
pub use quant_slider::{
    QUANT_TIERS, QuantSliderItem, quant_tier_meta, render_quant_slider,
};
pub use resource_bar::{ResourceBarProps, format_bytes_gib, format_bytes_short, render_resource_bar};
pub use resource_monitor::render_resource_monitor;
pub use toasts::render_toasts;
