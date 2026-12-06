//! One place for every colour, radius and spacing the GUI uses.
//!
//! Shares the website's graphite, paper and sage palette. Accent identifies
//! actions; success, warning and error colours are reserved for state.

use eframe::egui::{self, Color32, CornerRadius, Stroke};

/// Window background, shared with the project site.
pub const BG: Color32 = Color32::from_rgb(0x10, 0x14, 0x12);
/// Slightly raised surface for grouped controls.
pub const CARD: Color32 = Color32::from_rgb(0x16, 0x1C, 0x18);
pub const CARD_BORDER: Color32 = Color32::from_rgb(0x34, 0x40, 0x39);
/// A control inside a card (text field, inactive switch track, charts).
pub const SUNKEN: Color32 = Color32::from_rgb(0x1C, 0x24, 0x1F);
/// Hairline between rows and subtle borders.
pub const LINE: Color32 = Color32::from_rgb(0x34, 0x40, 0x39);

/// Warm paper text.
pub const TEXT: Color32 = Color32::from_rgb(0xF1, 0xEF, 0xE6);
/// Secondary text: descriptions, paths and hints.
pub const MUTED: Color32 = Color32::from_rgb(0xA7, 0xB0, 0xA5);
/// Very subtle text.
pub const SUBTLE: Color32 = Color32::from_rgb(0x8E, 0x9C, 0x90);

/// Sage accent for primary actions and selection.
pub const ACCENT: Color32 = Color32::from_rgb(0xB4, 0xC9, 0xA7);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xCC, 0xDC, 0xC2);
pub const ACCENT_SUBTLE: Color32 = Color32::from_rgb(0x2B, 0x38, 0x2E);

/// "On / succeeded": distinct from the action accent.
pub const OK: Color32 = Color32::from_rgb(0x78, 0xC4, 0x99);
#[allow(dead_code)]
pub const OK_SUBTLE: Color32 = Color32::from_rgb(0x05, 0x2E, 0x16);
/// "Needs attention".
pub const WARN: Color32 = Color32::from_rgb(0xE4, 0xB7, 0x70);
/// "Off / failed".
pub const BAD: Color32 = Color32::from_rgb(0xE0, 0x88, 0x7F);

pub const RADIUS: u8 = 4;
pub const RADIUS_SMALL: u8 = 3;
pub const RADIUS_PILL: u8 = 99;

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

    // A title family with proportional fallbacks, including Cyrillic and
    // symbols. Nothing is downloaded or required on the user's machine.
    let mut editorial = fonts.families[&egui::FontFamily::Proportional].clone();
    #[cfg(target_os = "windows")]
    let serif_paths = [std::path::PathBuf::from(
        std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string()),
    )
    .join("Fonts")
    .join("georgia.ttf")];
    #[cfg(not(target_os = "windows"))]
    let serif_paths = [
        std::path::PathBuf::from(
            "/usr/share/fonts/truetype/liberation2/LiberationSerif-Regular.ttf",
        ),
        std::path::PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf"),
        std::path::PathBuf::from("/usr/share/fonts/TTF/DejaVuSerif.ttf"),
    ];
    for path in serif_paths {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(
                "editorial".to_string(),
                std::sync::Arc::new(egui::FontData::from_owned(bytes)),
            );
            editorial.insert(0, "editorial".to_string());
            break;
        }
    }
    fonts
        .families
        .insert(egui::FontFamily::Name("Editorial".into()), editorial);
    ctx.set_fonts(fonts);
}

/// Display font for the application identity, never for dense control labels.
pub fn title_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("Editorial".into()))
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

    visuals.widgets.hovered.bg_fill = LINE;
    visuals.widgets.hovered.weak_bg_fill = LINE;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.hovered.corner_radius = r;

    // Pressed controls keep a distinct accent from the resting surface.
    visuals.widgets.active.bg_fill = ACCENT_HOVER;
    visuals.widgets.active.weak_bg_fill = ACCENT_HOVER;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.corner_radius = r;

    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.4);
    visuals.selection.stroke = Stroke::new(1.0, TEXT);

    // Pinned to dark rather than following the OS: every colour above was picked
    // against BG, and half a theme is worse than the wrong one.
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);

    ctx.all_styles_mut(|style| {
        use egui::{FontFamily::Proportional, FontId, TextStyle};
        style.text_styles = [
            (TextStyle::Heading, FontId::new(21.0, Proportional)),
            (TextStyle::Body, FontId::new(14.5, Proportional)),
            (TextStyle::Button, FontId::new(14.5, Proportional)),
            (TextStyle::Small, FontId::new(12.5, Proportional)),
            (
                TextStyle::Monospace,
                FontId::new(13.0, egui::FontFamily::Monospace),
            ),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 7.0);
        style.spacing.interact_size.y = 26.0;
        // Always visible and taking its own column, not floating over the
        // content: a bar that only appears on hover leaves no sign that there is
        // more below, and this window is taller than it fits.
        style.spacing.scroll.floating = false;
        style.spacing.scroll.bar_width = 8.0;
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
