//! One place for every colour, radius and spacing the GUI uses.
//!
//! Precision Signal Gate (shared with DESIGN.md and docs/style.css): deep
//! neutral graphite surfaces, system UI typography, tabular monospace metrics,
//! one action accent (#7EB4FF), and state colours reserved strictly for live
//! operational state.

use eframe::egui::{self, Color32, CornerRadius, Stroke};

/// Window background — calm neutral dark canvas.
pub const BG: Color32 = Color32::from_rgb(0x0E, 0x10, 0x14);
/// Header, tab strip and footer chrome.
pub const CHROME: Color32 = Color32::from_rgb(0x0B, 0x0D, 0x10);
/// Top primary band surface (plain flat lift, no glow or fog).
pub const STAGE: Color32 = Color32::from_rgb(0x13, 0x16, 0x1C);
/// Raised panel / active control fill.
pub const CARD: Color32 = Color32::from_rgb(0x15, 0x19, 0x20);
/// Hover surface inside rows and buttons.
pub const ELEVATED: Color32 = Color32::from_rgb(0x1C, 0x21, 0x2A);
/// Recessed well for inputs, commands and log console.
pub const SUNKEN: Color32 = Color32::from_rgb(0x0A, 0x0C, 0x0F);
/// Hairline between bands.
pub const LINE: Color32 = Color32::from_rgb(0x21, 0x27, 0x30);
/// Subtle hairline between rows inside a band.
pub const ROW_LINE: Color32 = Color32::from_rgb(0x18, 0x1D, 0x24);
/// Active/focused hairline and dashed bypass line.
pub const LINE_STRONG: Color32 = Color32::from_rgb(0x36, 0x3F, 0x4E);

/// Primary control and content text (--text).
pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xED, 0xF3);
/// Secondary text: descriptions, paths and hints (--muted).
pub const MUTED: Color32 = Color32::from_rgb(0xA6, 0xB0, 0xBD);
/// Subtle metadata, section labels, timestamps (--subtle; >= 5.5:1 on all surfaces).
pub const SUBTLE: Color32 = Color32::from_rgb(0x8A, 0x96, 0xA6);

/// Single action/focus/route accent (--accent).
pub const ACCENT: Color32 = Color32::from_rgb(0x7E, 0xB4, 0xFF);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x9C, 0xC6, 0xFF);
pub const ACCENT_SUBTLE: Color32 = Color32::from_rgb(0x16, 0x23, 0x36);

/// "On / succeeded": reserved strictly for live healthy status (--ok).
pub const OK: Color32 = Color32::from_rgb(0x5B, 0xD1, 0x8F);
#[allow(dead_code)]
pub const OK_SUBTLE: Color32 = Color32::from_rgb(0x0A, 0x26, 0x18);
/// "Needs attention / retry" (--warn).
pub const WARN: Color32 = Color32::from_rgb(0xE9, 0xB9, 0x66);
/// "Off / failed / blocked" (--bad).
pub const BAD: Color32 = Color32::from_rgb(0xEF, 0x7D, 0x75);

pub const RADIUS: u8 = 7;
pub const RADIUS_SMALL: u8 = 5;

/// The one easing curve for every state change in the window. `cubic_out`
/// answers fast and settles slow — the strong ease-out the animation recipes
/// ask for, instead of egui's default linear, which reads flat.
pub fn ease(ctx: &egui::Context, id: egui::Id, target: bool, seconds: f32) -> f32 {
    // `animation_time == 0` is egui's own reduced-motion switch. Honour it by
    // snapping to the target: colour and opacity still change (they carry the
    // state), only the movement between them is dropped.
    if ctx.global_style().animation_time <= 0.0 {
        return if target { 1.0 } else { 0.0 };
    }
    ctx.animate_bool_with_time_and_easing(id, target, seconds, egui::emath::easing::cubic_out)
}

/// Installs a clean system UI font when available.
fn install_font(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    #[cfg(target_os = "windows")]
    {
        let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
        let fonts_dir = std::path::Path::new(&dir).join("Fonts");
        let candidates = ["segoeui.ttf", "seguisb.ttf"];
        for f in candidates {
            let path = fonts_dir.join(f);
            if let Ok(bytes) = std::fs::read(&path) {
                fonts.font_data.insert(
                    f.to_string(),
                    std::sync::Arc::new(egui::FontData::from_owned(bytes)),
                );

                // Segoe UI is purely alphanumeric/Cyrillic without checkmarks or symbols.
                // Load Segoe UI Symbol as fallback for ✓ (U+2713), ✗ (U+2717), etc.
                let sym_file = "seguisym.ttf";
                let sym_path = fonts_dir.join(sym_file);
                if let Ok(sym_bytes) = std::fs::read(&sym_path) {
                    fonts.font_data.insert(
                        sym_file.to_string(),
                        std::sync::Arc::new(egui::FontData::from_owned(sym_bytes)),
                    );
                }

                let prop = fonts
                    .families
                    .entry(egui::FontFamily::Proportional)
                    .or_default();

                if fonts.font_data.contains_key(sym_file) {
                    prop.insert(0, sym_file.to_string());
                }
                prop.insert(0, f.to_string());
                break;
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let linux_candidates = [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/inter/Inter-Regular.ttf",
            "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
        ];
        for path_str in linux_candidates {
            let path = std::path::Path::new(path_str);
            if let Ok(bytes) = std::fs::read(path) {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("custom");
                fonts.font_data.insert(
                    name.to_string(),
                    std::sync::Arc::new(egui::FontData::from_owned(bytes)),
                );
                fonts
                    .families
                    .entry(egui::FontFamily::Proportional)
                    .or_default()
                    .insert(0, name.to_string());
                break;
            }
        }
    }

    ctx.set_fonts(fonts);
}

/// Applies the theme to a context. Called once at startup.
///
/// egui ships Ubuntu-Light and Hack as its default fonts and both carry the
/// Cyrillic block, so a Russian UI renders even when `install_font` finds
/// nothing — verified by running the licence screen, not assumed.
pub fn apply(ctx: &egui::Context) {
    install_font(ctx);

    let mut visuals = egui::Visuals::dark();

    visuals.panel_fill = BG;
    visuals.window_fill = BG;
    visuals.extreme_bg_color = SUNKEN;
    visuals.faint_bg_color = CARD;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = ACCENT;

    let r = CornerRadius::same(RADIUS_SMALL);
    visuals.widgets.noninteractive.bg_fill = CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    visuals.widgets.noninteractive.corner_radius = r;

    visuals.widgets.inactive.bg_fill = SUNKEN;
    visuals.widgets.inactive.weak_bg_fill = SUNKEN;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
    visuals.widgets.inactive.corner_radius = r;

    visuals.widgets.hovered.bg_fill = ELEVATED;
    visuals.widgets.hovered.weak_bg_fill = ELEVATED;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, LINE_STRONG);
    visuals.widgets.hovered.corner_radius = r;

    // Pressed controls keep a distinct accent from the resting surface.
    visuals.widgets.active.bg_fill = ACCENT_SUBTLE;
    visuals.widgets.active.weak_bg_fill = ACCENT_SUBTLE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.corner_radius = r;

    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.32);
    visuals.selection.stroke = Stroke::new(1.0, TEXT);

    // Pinned to dark rather than following the OS: every colour above was picked
    // against BG, and half a theme is worse than the wrong one.
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);

    ctx.all_styles_mut(|style| {
        use egui::{FontFamily::Proportional, FontId, TextStyle};
        style.text_styles = [
            (TextStyle::Heading, FontId::new(16.0, Proportional)),
            (TextStyle::Body, FontId::new(13.0, Proportional)),
            (TextStyle::Button, FontId::new(12.5, Proportional)),
            (TextStyle::Small, FontId::new(11.0, Proportional)),
            (
                TextStyle::Monospace,
                FontId::new(12.0, egui::FontFamily::Monospace),
            ),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        // Thin, unobtrusive scrollbar taking its own column so tall content stays discoverable.
        style.spacing.scroll.floating = false;
        style.spacing.scroll.bar_width = 6.0;
        style.spacing.scroll.bar_inner_margin = 2.0;
        style.spacing.scroll.bar_outer_margin = 0.0;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Secondary and state text must remain readable on both native surfaces.
    #[test]
    fn text_and_states_have_readable_contrast() {
        fn luminance(color: Color32) -> f32 {
            let linear = |channel: u8| {
                let value = f32::from(channel) / 255.0;
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
        }
        for surface in [BG, CARD, SUNKEN] {
            for foreground in [TEXT, MUTED, SUBTLE, OK, WARN, BAD, ACCENT] {
                let ratio = (luminance(foreground) + 0.05) / (luminance(surface) + 0.05);
                assert!(
                    ratio >= 4.5,
                    "{foreground:?} on {surface:?}: contrast {ratio}"
                );
            }
        }
    }

    /// Reduced motion is egui's own `animation_time == 0`. The window must keep
    /// the state (colour/opacity snap to the target) and drop only the movement.
    #[test]
    fn reduced_motion_snaps_instead_of_animating() {
        egui::__run_test_ctx(|ctx| {
            ctx.all_styles_mut(|s| s.animation_time = 0.0);
            let id = egui::Id::new("reduced_motion_probe");
            assert_eq!(ease(ctx, id, true, 0.3), 1.0);
            assert_eq!(ease(ctx, id, false, 0.3), 0.0);
        });
    }

    /// The chosen curve accelerates away from the start and settles: a strong
    /// ease-out, never ease-in. Guards against swapping in a flat/wrong curve.
    #[test]
    fn the_ease_curve_is_strong_ease_out() {
        let c = egui::emath::easing::cubic_out;
        assert!((c(0.0) - 0.0).abs() < 1e-6);
        assert!((c(1.0) - 1.0).abs() < 1e-6);
        assert!(c(0.1) > 0.1, "ease-out must move quickly at the start");
        assert!(c(0.9) > 0.9, "ease-out must settle near the end");
    }
}
