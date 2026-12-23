//! The small set of controls every screen is built from.
//!
//! There are deliberately only four: a switch, a card, a primary button and a
//! link. The brief was that everything is driven by switches — so a control
//! that is not one of these is a design mistake, not a missing widget.

use eframe::egui::{self, CornerRadius, Sense, Stroke};

use super::theme;

/// Subtle elliptical radial wash anchored at top-left (18%, 0%) of a band.
/// Clamped via ray-box intersection so zero pixels bleed past `rect`.
pub fn top_wash_shape(rect: egui::Rect, color: egui::Color32, peak_alpha: f32) -> egui::Shape {
    if rect.width() <= 1.0 || rect.height() <= 1.0 || peak_alpha <= 0.001 {
        return egui::Shape::Noop;
    }

    let center = egui::pos2(rect.left() + rect.width() * 0.18, rect.top());
    let rx = (rect.width() * 0.85).max(320.0);
    let ry = (rect.height() * 1.15).max(120.0);
    let segments: usize = 36;
    let ring_fracs: [f32; 3] = [0.35, 0.70, 1.0];
    let uv = egui::epaint::WHITE_UV;

    let falloff = |t: f32| {
        let u = (1.0 - t.clamp(0.0, 1.0)).max(0.0);
        color.gamma_multiply(peak_alpha * u * u)
    };

    let mut mesh = egui::Mesh::default();
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv,
        color: falloff(0.0),
    });

    // Compute ray distance to rect boundary for each angle in 0..=PI.
    let mut max_t_by_seg = Vec::with_capacity(segments + 1);
    for s in 0..=segments {
        let angle = std::f32::consts::PI * (s as f32 / segments as f32);
        let dx = angle.cos();
        let dy = angle.sin();
        let r_ellipse = 1.0 / ((dx / rx) * (dx / rx) + (dy / ry) * (dy / ry)).sqrt();

        let mut d_box = f32::INFINITY;
        if dx > 1e-6 {
            d_box = d_box.min((rect.right() - center.x) / dx);
        } else if dx < -1e-6 {
            d_box = d_box.min((rect.left() - center.x) / dx);
        }
        if dy > 1e-6 {
            d_box = d_box.min((rect.bottom() - center.y) / dy);
        }
        let limit_t = (d_box.max(0.0) / r_ellipse).clamp(0.0, 1.0);
        max_t_by_seg.push((dx * r_ellipse, dy * r_ellipse, limit_t));
    }

    for &frac in &ring_fracs {
        for &(ex, ey, limit_t) in &max_t_by_seg {
            let t = frac * limit_t;
            let pos = egui::pos2(center.x + ex * t, center.y + ey * t);
            mesh.vertices.push(egui::epaint::Vertex {
                pos,
                uv,
                color: falloff(t),
            });
        }
    }

    let stride = (segments + 1) as u32;
    for s in 0..(segments as u32) {
        mesh.indices.extend_from_slice(&[0, 1 + s, 1 + s + 1]);
    }
    for r in 0..(ring_fracs.len() as u32 - 1) {
        let r0 = 1 + r * stride;
        let r1 = r0 + stride;
        for s in 0..(segments as u32) {
            let a = r0 + s;
            let b = r0 + s + 1;
            let c = r1 + s;
            let d = r1 + s + 1;
            mesh.indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }

    egui::Shape::mesh(mesh)
}

/// Crisp compact desktop toggle switch (34×18, flat track, no drop shadow).
pub fn switch(ui: &mut egui::Ui, on: &mut bool, enabled: bool) -> egui::Response {
    let size = egui::vec2(34.0, 18.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut resp) = ui.allocate_exact_size(size, sense);

    if enabled && resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }

    if ui.is_rect_visible(rect) {
        let rect = pressed_rect(rect, press_amount(ui.ctx(), &resp));
        let how = theme::ease(ui.ctx(), resp.id, *on, 0.14);
        let hover = theme::ease(ui.ctx(), resp.id.with("h"), resp.hovered() && enabled, 0.10);

        let track_off = theme::ELEVATED;
        let track_on = if enabled {
            theme::OK
        } else {
            theme::OK.gamma_multiply(0.45)
        };
        let track = lerp_color(track_off, track_on, how);

        let knob_off = theme::SUBTLE;
        let knob_on = if enabled {
            theme::CHROME
        } else {
            theme::MUTED
        };
        let knob = lerp_color(knob_off, knob_on, how);

        let stroke_off = lerp_color(theme::LINE_STRONG, theme::MUTED, hover);
        let stroke_color = lerp_color(stroke_off, track_on, how);

        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(9), track);
        painter.rect_stroke(
            rect,
            CornerRadius::same(9),
            Stroke::new(1.0, stroke_color),
            egui::StrokeKind::Inside,
        );

        let r = rect.height() / 2.0 - 3.0;
        let cx = egui::lerp((rect.left() + r + 3.0)..=(rect.right() - r - 3.0), how);
        painter.circle_filled(egui::pos2(cx, rect.center().y), r, knob);
    }

    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Plain flat status dot (no glowing halo) bound strictly to live state.
pub fn pulsing_dot(ui: &mut egui::Ui, color: egui::Color32, active: bool) {
    let size = egui::vec2(10.0, 12.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let center = rect.center();
        if active {
            painter.circle_filled(center, 3.0, color);
        } else {
            painter.circle_stroke(center, 2.6, Stroke::new(1.2, color));
        }
    }
}

/// Draws a crisp 1px horizontal hairline across the exact available width.
pub fn full_hairline(ui: &mut egui::Ui, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().line_segment(
            [rect.left_center(), rect.right_center()],
            Stroke::new(1.0, color),
        );
    }
}

/// Quiet sentence-case Russian section title (no shouting uppercase eyebrows).
pub fn section_header(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .size(11.5)
            .strong()
            .color(theme::SUBTLE),
    );
}

/// Compact app toolbar: system UI font, version and install mode on one line.
#[cfg(test)]
pub fn identity_header(ui: &mut egui::Ui, version: &str, mode: &str, tooltip: &str) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Open Antigravity").size(15.0).strong().color(theme::TEXT));
        ui.label(egui::RichText::new(version).size(11.0).monospace().color(theme::SUBTLE));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new(mode).size(11.0).color(theme::SUBTLE))
                .on_hover_text(tooltip);
        });
    });
}

/// Loads the bundled 64x64 RGBA logo once per egui Context for the header mark.
pub fn app_logo(ui: &mut egui::Ui, size: f32) {
    let tex_id = egui::Id::new("oag_header_logo");
    let texture = ui.ctx().data(|d| d.get_temp::<egui::TextureHandle>(tex_id));
    let handle = match texture {
        Some(h) => Some(h),
        None => crate::gui::icon::window_icon().map(|ico| {
            let img = egui::ColorImage::from_rgba_unmultiplied(
                [ico.width as usize, ico.height as usize],
                &ico.rgba,
            );
            let h = ui.ctx().load_texture("oag_logo", img, egui::TextureOptions::LINEAR);
            ui.ctx().data_mut(|d| d.insert_temp(tex_id, h.clone()));
            h
        }),
    };
    if let Some(h) = handle {
        ui.add(egui::Image::new(&h).fit_to_exact_size(egui::vec2(size, size)).corner_radius(CornerRadius::same(4)));
    }
}

/// Unified vector icons — renders consistently across OSes without emojis or tofu squares.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Icon {
    Refresh { spin: bool },
    Export,
    Folder,
    Desktop,
    Copy,
    Trash,
    Update,
    Cross,
    Bolt,
    Check,
    Play,
    Edit,
}

/// Paints a crisp vector icon inside a target rect.
pub fn paint_icon(
    painter: &egui::Painter,
    rect: egui::Rect,
    icon: Icon,
    color: egui::Color32,
    time: f64,
) {
    let cx = rect.center().x;
    let cy = rect.center().y;
    let left = rect.left();
    let right = rect.right();
    let top = rect.top();
    let bottom = rect.bottom();
    let stroke = Stroke::new(1.2, color);

    match icon {
        Icon::Refresh { spin } => {
            let center = rect.center();
            let radius = (rect.width().min(rect.height()) / 2.0 - 1.2).max(2.5);
            let rot = if spin { (time * 8.0) as f32 } else { 0.0 };
            let sweep = std::f32::consts::PI * 1.65;
            let n = 12;
            let mut pts = Vec::with_capacity(n);
            for i in 0..n {
                let frac = i as f32 / (n - 1) as f32;
                let a = rot + frac * sweep;
                pts.push(egui::pos2(center.x + radius * a.cos(), center.y + radius * a.sin()));
            }
            for w in pts.windows(2) {
                painter.line_segment([w[0], w[1]], stroke);
            }
            if let Some(&tip) = pts.last() {
                let end_a = rot + sweep;
                let tang = end_a + std::f32::consts::FRAC_PI_2;
                let alen = 3.0;
                let p1 = egui::pos2(tip.x - alen * (tang - 0.55).cos(), tip.y - alen * (tang - 0.55).sin());
                let p2 = egui::pos2(tip.x - alen * (tang + 0.55).cos(), tip.y - alen * (tang + 0.55).sin());
                painter.line_segment([p1, tip], stroke);
                painter.line_segment([p2, tip], stroke);
            }
        }
        Icon::Export => {
            painter.line_segment([egui::pos2(cx, top + 1.0), egui::pos2(cx, cy + 2.0)], stroke);
            painter.line_segment([egui::pos2(cx - 3.0, cy - 1.0), egui::pos2(cx, cy + 2.0)], stroke);
            painter.line_segment([egui::pos2(cx + 3.0, cy - 1.0), egui::pos2(cx, cy + 2.0)], stroke);

            painter.line_segment([egui::pos2(left + 1.5, cy + 1.5), egui::pos2(left + 1.5, bottom - 1.0)], stroke);
            painter.line_segment([egui::pos2(left + 1.5, bottom - 1.0), egui::pos2(right - 1.5, bottom - 1.0)], stroke);
            painter.line_segment([egui::pos2(right - 1.5, bottom - 1.0), egui::pos2(right - 1.5, cy + 1.5)], stroke);
        }
        Icon::Folder => {
            let f_top = top + 2.5;
            let f_bottom = bottom - 1.5;
            let f_left = left + 1.0;
            let f_right = right - 1.0;
            painter.line_segment([egui::pos2(f_left, f_top), egui::pos2(f_left + 3.5, f_top)], stroke);
            painter.line_segment([egui::pos2(f_left + 3.5, f_top), egui::pos2(f_left + 5.0, f_top + 1.5)], stroke);
            painter.line_segment([egui::pos2(f_left + 5.0, f_top + 1.5), egui::pos2(f_right, f_top + 1.5)], stroke);

            painter.line_segment([egui::pos2(f_left, f_top), egui::pos2(f_left, f_bottom)], stroke);
            painter.line_segment([egui::pos2(f_left, f_bottom), egui::pos2(f_right, f_bottom)], stroke);
            painter.line_segment([egui::pos2(f_right, f_bottom), egui::pos2(f_right, f_top + 1.5)], stroke);
        }
        Icon::Desktop => {
            let m_bottom = bottom - 4.0;
            painter.rect_stroke(
                egui::Rect::from_min_max(egui::pos2(left + 1.0, top + 1.5), egui::pos2(right - 1.0, m_bottom)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.line_segment([egui::pos2(cx, m_bottom), egui::pos2(cx, bottom - 1.0)], stroke);
            painter.line_segment([egui::pos2(cx - 3.5, bottom - 1.0), egui::pos2(cx + 3.5, bottom - 1.0)], stroke);
        }
        Icon::Copy => {
            painter.line_segment([egui::pos2(left + 3.5, top + 1.0), egui::pos2(right - 1.0, top + 1.0)], stroke);
            painter.line_segment([egui::pos2(right - 1.0, top + 1.0), egui::pos2(right - 1.0, bottom - 3.5)], stroke);

            painter.rect_stroke(
                egui::Rect::from_min_max(egui::pos2(left + 1.0, top + 3.5), egui::pos2(right - 3.5, bottom - 1.0)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        Icon::Trash => {
            painter.line_segment([egui::pos2(left + 2.5, top + 3.5), egui::pos2(left + 3.5, bottom - 1.0)], stroke);
            painter.line_segment([egui::pos2(left + 3.5, bottom - 1.0), egui::pos2(right - 3.5, bottom - 1.0)], stroke);
            painter.line_segment([egui::pos2(right - 3.5, bottom - 1.0), egui::pos2(right - 2.5, top + 3.5)], stroke);

            painter.line_segment([egui::pos2(left + 1.0, top + 3.5), egui::pos2(right - 1.0, top + 3.5)], stroke);
            painter.line_segment([egui::pos2(cx - 2.0, top + 3.5), egui::pos2(cx - 2.0, top + 1.5)], stroke);
            painter.line_segment([egui::pos2(cx - 2.0, top + 1.5), egui::pos2(cx + 2.0, top + 1.5)], stroke);
            painter.line_segment([egui::pos2(cx + 2.0, top + 1.5), egui::pos2(cx + 2.0, top + 3.5)], stroke);
        }
        Icon::Update => {
            painter.line_segment([egui::pos2(cx, bottom - 3.0), egui::pos2(cx, top + 1.0)], stroke);
            painter.line_segment([egui::pos2(cx - 3.0, top + 4.0), egui::pos2(cx, top + 1.0)], stroke);
            painter.line_segment([egui::pos2(cx + 3.0, top + 4.0), egui::pos2(cx, top + 1.0)], stroke);
            painter.line_segment([egui::pos2(left + 2.0, bottom - 1.0), egui::pos2(right - 2.0, bottom - 1.0)], stroke);
        }
        Icon::Cross => {
            painter.line_segment([egui::pos2(cx - 3.0, cy - 3.0), egui::pos2(cx + 3.0, cy + 3.0)], stroke);
            painter.line_segment([egui::pos2(cx - 3.0, cy + 3.0), egui::pos2(cx + 3.0, cy - 3.0)], stroke);
        }
        Icon::Bolt => {
            let pts = [
                egui::pos2(cx + 0.5, top + 1.0),
                egui::pos2(cx - 2.5, cy + 0.5),
                egui::pos2(cx - 0.5, cy + 0.5),
                egui::pos2(cx - 1.5, bottom - 1.0),
                egui::pos2(cx + 2.5, cy - 0.5),
                egui::pos2(cx + 0.5, cy - 0.5),
            ];
            for i in 0..pts.len() {
                painter.line_segment([pts[i], pts[(i + 1) % pts.len()]], stroke);
            }
        }
        Icon::Check => {
            painter.line_segment([egui::pos2(left + 2.0, cy + 0.5), egui::pos2(cx - 0.5, bottom - 2.0)], stroke);
            painter.line_segment([egui::pos2(cx - 0.5, bottom - 2.0), egui::pos2(right - 1.5, top + 2.0)], stroke);
        }
        Icon::Play => {
            let pts = vec![
                egui::pos2(left + 3.0, top + 2.0),
                egui::pos2(right - 2.0, cy),
                egui::pos2(left + 3.0, bottom - 2.0),
            ];
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Edit => {
            painter.line_segment(
                [egui::pos2(left + 2.0, bottom - 2.0), egui::pos2(right - 2.5, top + 2.5)],
                stroke,
            );
            painter.line_segment(
                [egui::pos2(right - 4.0, top + 1.5), egui::pos2(right - 1.5, top + 4.0)],
                stroke,
            );
            painter.line_segment(
                [egui::pos2(left + 1.5, bottom - 1.5), egui::pos2(left + 4.0, bottom - 2.0)],
                stroke,
            );
        }
    }
}

/// Borderless button with soft hover fill — removes wireframe clutter on secondary actions.
pub fn flat_btn(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    text: &str,
    text_size: f32,
) -> egui::Response {
    let font_id = egui::FontId::proportional(text_size);
    let galley_meas = ui.painter().layout_no_wrap(text.to_string(), font_id.clone(), theme::MUTED);
    let icon_w = if icon.is_some() { 12.0 + 5.0 } else { 0.0 };
    let pad_x = 7.0;
    let pad_y = 4.0;
    let desired = egui::vec2(
        galley_meas.size().x + icon_w + pad_x * 2.0,
        galley_meas.size().y + pad_y * 2.0,
    );
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if ui.is_rect_visible(rect) {
        let rect = pressed_rect(rect, press_amount(ui.ctx(), &resp));
        let hover_t = theme::ease(ui.ctx(), resp.id.with("fbtn_h"), resp.hovered(), 0.12);
        if hover_t > 0.01 {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(theme::RADIUS_SMALL),
                theme::ELEVATED.gamma_multiply(hover_t),
            );
        }
        let col = lerp_color(theme::MUTED, theme::TEXT, hover_t);
        let start_x = rect.left() + pad_x;
        if let Some(ic) = icon {
            if let Icon::Refresh { spin: true } = ic {
                ui.ctx().request_repaint();
            }
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(start_x + 6.0, rect.center().y),
                egui::vec2(12.0, 12.0),
            );
            paint_icon(ui.painter(), icon_rect, ic, col, ui.input(|i| i.time));
        }
        let galley = ui.painter().layout_no_wrap(text.to_string(), font_id, col);
        let text_pos = egui::pos2(start_x + icon_w, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(text_pos, galley, col);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Compact square icon action button (keeps list rows uncluttered and gives paths width).
pub fn icon_btn(ui: &mut egui::Ui, icon: Icon, tooltip: &str, enabled: bool) -> egui::Response {
    let size = egui::vec2(26.0, 26.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    if ui.is_rect_visible(rect) {
        let rect = pressed_rect(rect, press_amount(ui.ctx(), &resp));
        let hover_t = theme::ease(ui.ctx(), resp.id.with("ibtn_h"), resp.hovered() && enabled, 0.12);
        let fill = lerp_color(egui::Color32::TRANSPARENT, theme::ELEVATED, hover_t);
        ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS_SMALL), fill);
        let base_col = if enabled { theme::MUTED } else { theme::LINE_STRONG };
        let col = lerp_color(base_col, theme::TEXT, hover_t);
        let icon_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(13.0, 13.0));
        paint_icon(ui.painter(), icon_rect, icon, col, ui.input(|i| i.time));
    }
    let resp = resp.on_hover_text(tooltip);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Quiet bordered button for deliberate secondary controls inside forms.
pub fn btn(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    text: &str,
    text_size: f32,
    min_size: Option<egui::Vec2>,
) -> egui::Response {
    let font_id = egui::FontId::proportional(text_size);
    let galley_meas = ui.painter().layout_no_wrap(text.to_string(), font_id.clone(), theme::TEXT);
    let icon_w = if icon.is_some() { 12.0 + 6.0 } else { 0.0 };
    let pad_x = 10.0;
    let pad_y = 5.0;
    let mut desired = egui::vec2(
        galley_meas.size().x + icon_w + pad_x * 2.0,
        galley_meas.size().y + pad_y * 2.0,
    );
    if let Some(m) = min_size {
        desired.x = desired.x.max(m.x);
        desired.y = desired.y.max(m.y);
    }

    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if ui.is_rect_visible(rect) {
        let rect = pressed_rect(rect, press_amount(ui.ctx(), &resp));
        let painter = ui.painter();
        let hover_t = theme::ease(ui.ctx(), resp.id.with("btn_h"), resp.hovered(), 0.12);
        let fill = lerp_color(theme::SUNKEN, theme::ELEVATED, hover_t);
        let stroke_color = lerp_color(theme::LINE_STRONG, theme::LINE_STRONG.gamma_multiply(1.35), hover_t);

        painter.rect(
            rect,
            CornerRadius::same(theme::RADIUS_SMALL),
            fill,
            Stroke::new(1.0, stroke_color),
            egui::StrokeKind::Inside,
        );

        let content_width = galley_meas.size().x + icon_w;
        let start_x = rect.center().x - content_width / 2.0;
        let icon_col = lerp_color(theme::MUTED, theme::TEXT, hover_t);
        let text_col = lerp_color(theme::TEXT, egui::Color32::WHITE, hover_t);

        if let Some(ic) = icon {
            if let Icon::Refresh { spin: true } = ic {
                ui.ctx().request_repaint();
            }
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(start_x + 6.0, rect.center().y),
                egui::vec2(12.0, 12.0),
            );
            paint_icon(painter, icon_rect, ic, icon_col, ui.input(|i| i.time));
        }

        let galley = painter.layout_no_wrap(text.to_string(), font_id, text_col);
        let text_pos = egui::pos2(start_x + icon_w, rect.center().y - galley.size().y / 2.0);
        painter.galley(text_pos, galley, text_col);
    }

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Helper to render an icon directly into a Ui.
pub fn show_icon(ui: &mut egui::Ui, icon: Icon, color: egui::Color32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    if ui.is_rect_visible(rect) {
        if let Icon::Refresh { spin: true } = icon {
            ui.ctx().request_repaint();
        }
        paint_icon(ui.painter(), rect, icon, color, ui.input(|i| i.time));
    }
}

/// Calm profile chip: subtle tinted fill + accent hairline when selected (no blinding slab).
pub fn profile_pill(
    ui: &mut egui::Ui,
    name: &str,
    is_selected: bool,
    enabled: bool,
) -> egui::Response {
    let font_id = egui::FontId::proportional(11.5);
    let galley_meas = ui.painter().layout_no_wrap(name.to_string(), font_id.clone(), theme::MUTED);
    let pad_x = 9.0;
    let pad_y = 4.0;
    let size = egui::vec2(galley_meas.size().x + pad_x * 2.0, galley_meas.size().y + pad_y * 2.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });

    if ui.is_rect_visible(rect) {
        let rect = pressed_rect(rect, press_amount(ui.ctx(), &resp));
        let hover_t = theme::ease(ui.ctx(), resp.id.with("pill_h"), resp.hovered() && enabled, 0.12);
        let active_t = theme::ease(ui.ctx(), resp.id.with("pill_a"), is_selected, 0.15);

        let unselected_fill = lerp_color(theme::SUNKEN, theme::ELEVATED, hover_t);
        let fill = lerp_color(unselected_fill, theme::ACCENT_SUBTLE, active_t);

        let unselected_stroke = lerp_color(theme::LINE, theme::LINE_STRONG, hover_t);
        let stroke_col = lerp_color(unselected_stroke, theme::ACCENT, active_t);

        let unselected_text = lerp_color(theme::MUTED, theme::TEXT, hover_t);
        let text_col = lerp_color(unselected_text, theme::ACCENT, active_t);

        ui.painter().rect(
            rect,
            CornerRadius::same(theme::RADIUS_SMALL),
            fill,
            Stroke::new(1.0, stroke_col),
            egui::StrokeKind::Inside,
        );

        let galley = ui.painter().layout_no_wrap(name.to_string(), font_id, text_col);
        let text_pos = egui::pos2(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(text_pos, galley, text_col);
    }

    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Flat native action button (no fake-glass rim highlights or glow).
pub fn beveled_cta(
    ui: &mut egui::Ui,
    text: &str,
    is_primary: bool,
    min_size: egui::Vec2,
    enabled: bool,
) -> egui::Response {
    let font_id = egui::FontId::proportional(12.5);
    let galley_meas = ui.painter().layout_no_wrap(text.to_string(), font_id.clone(), theme::TEXT);
    let desired = egui::vec2(
        (galley_meas.size().x + 24.0).max(min_size.x),
        min_size.y,
    );
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    if ui.is_rect_visible(rect) {
        let rect = pressed_rect(rect, press_amount(ui.ctx(), &resp));
        let hover_t = theme::ease(ui.ctx(), resp.id.with("bcta_h"), resp.hovered() && enabled, 0.12);
        let painter = ui.painter();

        let (fill, stroke_col, text_col) = if !enabled {
            (theme::ELEVATED, theme::LINE, theme::SUBTLE)
        } else if is_primary {
            let f = lerp_color(theme::ACCENT, theme::ACCENT_HOVER, hover_t);
            (f, f, theme::CHROME)
        } else {
            let f = lerp_color(theme::CARD, theme::ELEVATED, hover_t);
            let s = lerp_color(theme::LINE_STRONG, theme::MUTED, hover_t);
            (f, s, theme::TEXT)
        };

        painter.rect(
            rect,
            CornerRadius::same(theme::RADIUS_SMALL),
            fill,
            Stroke::new(1.0, stroke_col),
            egui::StrokeKind::Inside,
        );
        let galley = painter.layout_no_wrap(text.to_string(), font_id, text_col);
        let pos = egui::pos2(rect.center().x - galley.size().x / 2.0, rect.center().y - galley.size().y / 2.0);
        painter.galley(pos, galley, text_col);
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Full-bleed bottom-underlined tabs (Linear / Vercel style) backed by native egui buttons.
pub fn navigation_tabs<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    current: &mut T,
    options: &[(T, &str)],
) -> bool {
    let mut changed = false;
    let count = options.len().max(1) as f32;
    let width = (ui.available_width() / count).max(1.0);
    let mut active_rect = None;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (value, label) in options {
            let selected = *current == *value;
            let button = egui::Button::new(
                egui::RichText::new(*label).size(12.5).color(if selected {
                    theme::TEXT
                } else {
                    theme::SUBTLE
                }),
            )
            .selected(selected)
            .truncate()
            .fill(egui::Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::ZERO);
            let resp = ui.add_sized(egui::vec2(width, 34.0), button).on_hover_text(*label);
            if selected {
                active_rect = Some(resp.rect);
            }
            if resp.clicked() && !selected {
                *current = *value;
                changed = true;
            }
        }
    });

    if let Some(r) = active_rect {
        let inset = 14.0_f32.min(r.width() * 0.18);
        let y = r.bottom() - 1.0;
        ui.painter().line_segment(
            [egui::pos2(r.left() + inset, y), egui::pos2(r.right() - inset, y)],
            Stroke::new(2.0, theme::ACCENT),
        );
    }
    changed
}

/// Borderless two-track route diagram straight on the panel surface.
/// Plain Russian labels, no nested card box, no glow halos, no duplicate metadata.
pub fn route_strip(
    ui: &mut egui::Ui,
    active: bool,
    port: u16,
    proxy_label: &str,
    state_color: egui::Color32,
) {
    let height = 56.0;
    let width = ui.available_width().max(220.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }

    let painter = ui.painter();
    let act_t = theme::ease(ui.ctx(), ui.id().with("route_topo_act"), active, 0.18);
    let line_col = lerp_color(theme::LINE_STRONG, state_color, act_t);
    let node_col = lerp_color(theme::SUBTLE, state_color, act_t);

    let pad_x = 24.0;
    let x0 = rect.left() + pad_x;
    let x3 = rect.right() - pad_x;
    let step = (x3 - x0) / 3.0;
    let xs = [x0, x0 + step, x0 + step * 2.0, x3];
    let y_ai = rect.top() + 8.0;

    painter.line_segment(
        [egui::pos2(xs[0], y_ai), egui::pos2(xs[3], y_ai)],
        Stroke::new(1.2, line_col),
    );

    let port_text = format!(":{port}");
    let labels = ["IDE и CLI", port_text.as_str(), proxy_label, "Google"];
    let label_font = egui::FontId::proportional(11.0);
    let mono_font = egui::FontId::monospace(10.5);
    for (i, &x) in xs.iter().enumerate() {
        let center = egui::pos2(x, y_ai);
        if active {
            painter.circle_filled(center, 3.2, node_col);
        } else {
            painter.circle_filled(center, 3.2, theme::STAGE);
            painter.circle_stroke(center, 3.2, Stroke::new(1.2, node_col));
        }
        let font = if i == 1 { mono_font.clone() } else { label_font.clone() };
        painter.text(
            egui::pos2(x, y_ai + 15.0),
            egui::Align2::CENTER_CENTER,
            labels[i],
            font,
            if active && i == 2 {
                theme::TEXT
            } else {
                theme::MUTED
            },
        );
    }

    // Direct bypass dashed line
    let y_sys = rect.bottom() - 15.0;
    let mut dx = x0;
    while dx < x3 - 4.0 {
        let seg_end = (dx + 4.0).min(x3 - 4.0);
        painter.line_segment(
            [egui::pos2(dx, y_sys), egui::pos2(seg_end, y_sys)],
            Stroke::new(1.0, theme::LINE_STRONG),
        );
        dx += 8.0;
    }
    let sys_font = egui::FontId::proportional(10.5);
    painter.text(
        egui::pos2(x0, rect.bottom() - 3.0),
        egui::Align2::LEFT_CENTER,
        "Остальной трафик",
        sys_font.clone(),
        theme::SUBTLE,
    );
    painter.text(
        egui::pos2(x3, rect.bottom() - 3.0),
        egui::Align2::RIGHT_CENTER,
        "напрямую",
        sys_font,
        theme::SUBTLE,
    );
}

/// How far a pressed control has been compressed, 0.0..=1.0. The same eased
/// animation runs on release, so letting go is as snappy as pressing down.
fn press_amount(ctx: &egui::Context, resp: &egui::Response) -> f32 {
    theme::ease(ctx, resp.id.with("press"), resp.is_pointer_button_down_on(), 0.09)
}

/// Shrinks only the painted rect — never the hit area. A control whose bounds
/// move under the cursor would make a fast second click miss; a still hit area
/// with a 3% smaller drawing gives the eye the feedback without that risk.
fn pressed_rect(rect: egui::Rect, press: f32) -> egui::Rect {
    let scale = 1.0 - 0.03 * press.clamp(0.0, 1.0);
    egui::Rect::from_center_size(rect.center(), rect.size() * scale)
}

/// Smoothly interpolates between two Color32 colors (t from 0.0 to 1.0).
pub fn lerp_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    egui::Color32::from_rgba_premultiplied(
        egui::lerp((a.r() as f32)..=(b.r() as f32), t).round() as u8,
        egui::lerp((a.g() as f32)..=(b.g() as f32), t).round() as u8,
        egui::lerp((a.b() as f32)..=(b.b() as f32), t).round() as u8,
        egui::lerp((a.a() as f32)..=(b.a() as f32), t).round() as u8,
    )
}

/// Room reserved on the right of a row for its switch: the 42 px control plus
/// the gap that keeps it off the card's edge.
pub const SWITCH_COLUMN: f32 = 62.0;

/// A row of text with a switch pinned to its right.
pub fn switch_row(
    ui: &mut egui::Ui,
    on: &mut bool,
    enabled: bool,
    text: impl FnOnce(&mut egui::Ui),
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let text_w = (ui.available_width() - SWITCH_COLUMN).max(120.0);
        ui.allocate_ui_with_layout(
            egui::vec2(text_w, 0.0),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                ui.set_max_width(text_w);
                text(ui);
            },
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            changed = switch(ui, on, enabled).changed();
        });
    });
    changed
}

/// Renders a calm latency history chart with accurate min/avg/max readouts.
pub fn latency_chart(
    ui: &mut egui::Ui,
    samples: &[u32],
    active_rtt: Option<u32>,
    label: &str,
) {
    let height = 52.0;
    let width = ui.available_width().max(160.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();

        painter.rect(
            rect,
            CornerRadius::same(theme::RADIUS_SMALL),
            theme::SUNKEN,
            Stroke::new(1.0, theme::LINE),
            egui::StrokeKind::Inside,
        );

        if samples.is_empty() {
            let msg = if let Some(rtt) = active_rtt {
                format!("{label}: {rtt} мс")
            } else {
                format!("{label}: ожидание замеров…")
            };
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                msg,
                egui::FontId::proportional(11.5),
                theme::SUBTLE,
            );
            return;
        }

        let display_max = samples.iter().copied().max().unwrap_or(0);
        let scale_max = display_max.max(80) as f32;
        let min_val = samples.iter().copied().min().unwrap_or(0);
        let avg_val = (samples.iter().map(|&v| v as u64).sum::<u64>() as f32 / samples.len() as f32)
            .round() as u32;

        let padding_x = 8.0;
        let padding_y = 6.0;
        let graph_rect = egui::Rect::from_min_max(
            egui::pos2(rect.left() + padding_x, rect.top() + 20.0),
            egui::pos2(rect.right() - padding_x, rect.bottom() - padding_y),
        );

        let n = samples.len();
        let step_x = if n > 1 {
            graph_rect.width() / (n - 1) as f32
        } else {
            graph_rect.width()
        };

        let points: Vec<egui::Pos2> = samples
            .iter()
            .enumerate()
            .map(|(i, &val)| {
                let x = graph_rect.left() + i as f32 * step_x;
                let norm = (val as f32 / scale_max).clamp(0.06, 0.94);
                let y = graph_rect.bottom() - norm * graph_rect.height();
                egui::pos2(x, y)
            })
            .collect();

        let current = samples.last().copied().or(active_rtt).unwrap_or(0);
        let color = if current < 120 {
            theme::OK
        } else if current < 300 {
            theme::WARN
        } else {
            theme::BAD
        };

        if points.len() >= 2 {
            let mut mesh = egui::Mesh::default();
            let fill_color_top = color.gamma_multiply(0.18);
            let fill_color_bot = color.gamma_multiply(0.0);

            for i in 0..(points.len() - 1) {
                let p1 = points[i];
                let p2 = points[i + 1];
                let b1 = egui::pos2(p1.x, graph_rect.bottom());
                let b2 = egui::pos2(p2.x, graph_rect.bottom());

                let idx = mesh.vertices.len() as u32;
                mesh.vertices.push(egui::epaint::Vertex { pos: p1, uv: egui::epaint::WHITE_UV, color: fill_color_top });
                mesh.vertices.push(egui::epaint::Vertex { pos: p2, uv: egui::epaint::WHITE_UV, color: fill_color_top });
                mesh.vertices.push(egui::epaint::Vertex { pos: b2, uv: egui::epaint::WHITE_UV, color: fill_color_bot });
                mesh.vertices.push(egui::epaint::Vertex { pos: b1, uv: egui::epaint::WHITE_UV, color: fill_color_bot });

                mesh.indices.extend_from_slice(&[idx, idx + 1, idx + 2, idx, idx + 2, idx + 3]);
            }
            painter.add(egui::Shape::mesh(mesh));

            for i in 0..(points.len() - 1) {
                painter.line_segment([points[i], points[i + 1]], Stroke::new(1.5, color));
            }
        }

        if let Some(&last_pt) = points.last() {
            painter.circle_filled(last_pt, 3.0, color);
        }

        let stats_text = format!(
            "{label}: {current} мс · сред {avg_val} · мин {min_val} · макс {display_max}"
        );
        painter.text(
            egui::pos2(rect.left() + 8.0, rect.top() + 4.0),
            egui::Align2::LEFT_TOP,
            stats_text,
            egui::FontId::monospace(10.5),
            theme::MUTED,
        );
    }
}

/// Small grey explanatory text — the line under a switch that says what it does.
pub fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).color(theme::MUTED).size(12.5));
}

/// A coloured status dot, for install rows and provider rows.
#[allow(dead_code)]
pub fn dot(ui: &mut egui::Ui, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().circle_filled(rect.center(), 4.0, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_and_navigation_fit_and_every_tab_can_be_selected() {
        for width in [480.0, 520.0] {
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let options = [
                (0, "Обзор"),
                (1, "Прокси"),
                (2, "Диагностика"),
                (3, "Журнал (400)"),
            ];
            let mut current = 0;
            let mut nav_rect = egui::Rect::NOTHING;
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 560.0));
            let draw = |ui: &mut egui::Ui, current: &mut i32, nav_rect: &mut egui::Rect| {
                let frame = egui::Frame::new().inner_margin(16);
                frame.show(ui, |ui| check_header_and_tabs_width(ui, width, current, &options, nav_rect));
            };
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| draw(ui, &mut current, &mut nav_rect),
            )
            .drop_without_applying_deltas();
            let tab_width = (nav_rect.width() - 12.0) / 4.0;
            for expected in 0..4 {
                let pos = egui::pos2(
                    nav_rect.left() + expected as f32 * (tab_width + 4.0) + tab_width / 2.0,
                    nav_rect.top() + 16.0,
                );
                for pressed in [true, false] {
                    ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(screen),
                            events: vec![
                                egui::Event::PointerMoved(pos),
                                egui::Event::PointerButton {
                                    pos,
                                    button: egui::PointerButton::Primary,
                                    pressed,
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ],
                            ..Default::default()
                        },
                        |ui| draw(ui, &mut current, &mut nav_rect),
                    )
                    .drop_without_applying_deltas();
                }
                assert_eq!(
                    current, expected,
                    "tab {expected} is unreachable at {width}"
                );
            }
        }
    }

    /// The press feedback is a 3% squeeze of the drawing only. The hit area is
    /// the caller's rect and stays put — otherwise a fast second click misses.
    #[test]
    fn a_pressed_control_shrinks_only_its_drawing() {
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(100.0, 40.0));
        let rest = pressed_rect(rect, 0.0);
        let down = pressed_rect(rect, 1.0);
        assert_eq!(rest, rect, "at rest nothing moves");
        assert!((down.width() - 97.0).abs() < 0.01, "{down:?}");
        assert!((down.height() - 38.8).abs() < 0.01, "{down:?}");
        assert_eq!(down.center(), rect.center(), "squeeze is centered");
        assert_eq!(pressed_rect(rect, 2.0), down, "press is clamped to 1");
    }

    #[test]
    fn top_wash_stays_inside_its_band_and_handles_degenerate_rects() {
        let empty = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(0.0, 120.0));
        assert!(matches!(top_wash_shape(empty, theme::OK, 0.10), egui::Shape::Noop));

        let normal = egui::Rect::from_min_size(egui::pos2(0.0, 80.0), egui::vec2(520.0, 134.0));
        assert!(matches!(top_wash_shape(normal, theme::OK, 0.0), egui::Shape::Noop));

        let shape = top_wash_shape(normal, theme::OK, 0.10);
        let egui::Shape::Mesh(mesh) = shape else {
            panic!("expected a radial gradient mesh");
        };
        assert!(!mesh.vertices.is_empty());
        assert!(!mesh.indices.is_empty());
        assert!(mesh.vertices[0].color.a() > 0, "center vertex carries tint");
        for v in &mesh.vertices {
            assert!(
                v.pos.x >= normal.left() - 0.01
                    && v.pos.x <= normal.right() + 0.01
                    && v.pos.y >= normal.top() - 0.01
                    && v.pos.y <= normal.bottom() + 0.01,
                "vertex escaped band rect: {:?} outside {:?}",
                v.pos,
                normal
            );
        }
        assert!(
            mesh.vertices.iter().all(|v| v.color.a() <= mesh.vertices[0].color.a()),
            "alpha must decay monotonically from center"
        );
    }

    fn check_header_and_tabs_width(
        ui: &mut egui::Ui,
        width: f32,
        current: &mut i32,
        options: &[(i32, &str)],
        nav_rect: &mut egui::Rect,
    ) {
        let available = ui.available_width();
        let header = ui
            .scope(|ui| {
                identity_header(ui, "v1.7.1", "Установленная", "Режим приложения");
            })
            .response
            .rect;
        assert!(header.height() <= 30.0, "app identity must stay a compact toolbar");
        ui.add_space(10.0);
        *nav_rect = ui
            .scope(|ui| {
                navigation_tabs(ui, current, options);
            })
            .response
            .rect;
        assert!(
            ui.min_rect().width() <= available + 1.0,
            "header or tabs overflow at {width}: {:?}",
            ui.min_rect(),
        );
    }
}
