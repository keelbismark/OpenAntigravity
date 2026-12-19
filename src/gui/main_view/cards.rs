//! Overview bands: full-bleed Signal Stage (with dual-track topology) and open Proxy band.

use eframe::egui;
use std::time::Duration;

use crate::gui::status::{self, Action, Tone};
use crate::gui::widgets::{self, Icon};
use crate::gui::{theme, App, Tab};
use crate::ops::{Cap, Cmd};

pub(super) fn facts(app: &App) -> Option<status::Facts> {
    let s = app.status.as_ref()?;
    Some(status::Facts::read(s, &app.gate, app.gate_at.elapsed()))
}

pub(super) fn hero_status_card(app: &mut App, ui: &mut egui::Ui) {
    let f_opt = facts(app);
    let (is_active, h) = if let Some(ref f) = f_opt {
        (f.bypass_on || f.patch_on, status::headline(f))
    } else {
        (
            false,
            status::Headline {
                tone: Tone::Wait,
                title: "Проверка системы…".into(),
                detail: "Определение состояния компонентов и шлюза".into(),
                action: None,
            },
        )
    };

    let status_accent = match h.tone {
        Tone::Ok => theme::OK,
        Tone::Wait => theme::ACCENT,
        Tone::Fixing => theme::WARN,
        Tone::Action => theme::BAD,
        Tone::Off => theme::SUBTLE,
    };

    if let Some(ref f) = f_opt {
        if f.refusal.is_some() || f.answer.is_some() || f.verify.is_some() {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
    }

    let busy = app.is_busy();
    let mut pressed_action: Option<Action> = None;
    let mut flip_off = false;

    let wash_alpha = match h.tone {
        Tone::Ok | Tone::Action => 0.10,
        Tone::Wait | Tone::Fixing => 0.09,
        Tone::Off => 0.05,
    };
    let stage_bg_idx = ui.painter().add(egui::Shape::Noop);
    let stage_wash_idx = ui.painter().add(egui::Shape::Noop);

    let stage_resp = egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 18,
            right: 18,
            top: 16,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            ui.horizontal(|ui| {
                let cta_reserve = 128.0;
                let text_w = (ui.available_width() - cta_reserve).max(160.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(text_w, 0.0),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.set_max_width(text_w);
                        ui.label(
                            egui::RichText::new(&h.title)
                                .size(16.5)
                                .strong()
                                .color(theme::TEXT),
                        );
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&h.detail)
                                    .size(12.0)
                                    .color(theme::MUTED),
                            )
                            .truncate(),
                        );
                    },
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(action) = h.action {
                        if widgets::beveled_cta(
                            ui,
                            action.label(),
                            true,
                            egui::vec2(108.0, 32.0),
                            !busy,
                        )
                        .clicked()
                        {
                            pressed_action = Some(action);
                        }
                    } else if is_active {
                        if widgets::beveled_cta(
                            ui,
                            "Отключить",
                            false,
                            egui::vec2(108.0, 32.0),
                            !busy,
                        )
                        .clicked()
                        {
                            flip_off = true;
                        }
                    } else if widgets::beveled_cta(
                        ui,
                        "Активировать",
                        true,
                        egui::vec2(108.0, 32.0),
                        !busy,
                    )
                    .clicked()
                    {
                        pressed_action = Some(Action::EnableAll);
                    }
                });
            });

            ui.add_space(14.0);

            let own_on = app
                .status
                .as_ref()
                .map(|s| s.get(Cap::OwnProxy).is_on())
                .unwrap_or(true);
            let active_profile_name = app.status.as_ref().and_then(|s| {
                let addr = app.own_proxy_input.trim();
                s.proxy_profiles
                    .iter()
                    .find(|p| p.address.trim() == addr)
                    .map(|p| p.name.clone())
            });
            let proxy_label = if !own_on {
                "Напрямую".to_string()
            } else if let Some(name) = active_profile_name {
                name
            } else {
                "Прокси".to_string()
            };

            widgets::route_strip(
                ui,
                is_active,
                crate::proxy::port(),
                &proxy_label,
                status_accent,
            );

            if let Some((at, msg)) = &app.failover_notice {
                if at.elapsed() < Duration::from_secs(20) {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(msg)
                            .size(11.0)
                            .color(theme::WARN),
                    );
                }
            }
        });

    let stage_rect = stage_resp.response.rect;
    ui.painter().set(
        stage_bg_idx,
        egui::Shape::rect_filled(stage_rect, egui::CornerRadius::ZERO, theme::STAGE),
    );
    ui.painter().set(
        stage_wash_idx,
        widgets::top_wash_shape(stage_rect, status_accent, wash_alpha),
    );

    widgets::full_hairline(ui, theme::LINE);

    if flip_off {
        app.worker.send(Cmd::DisableAll);
    } else if let Some(action) = pressed_action {
        match action {
            Action::EnableAll => app.worker.send(Cmd::EnableAll),
            Action::Repair => app.worker.send(Cmd::Repair),
            Action::KillHolder => app.worker.send(Cmd::KillHolder),
            Action::Elevate => app.request_elevation(),
            Action::Verify => {
                if let Some(f) = f_opt {
                    if let Some((_, url)) = &f.verify {
                        crate::utils::open_url_as_user(url);
                    }
                }
            }
        }
    }
}

pub(super) fn quick_proxy_card(app: &mut App, ui: &mut egui::Ui) {
    let busy = app.is_busy();
    let own_on = app
        .status
        .as_ref()
        .map(|s| s.get(Cap::OwnProxy).is_on())
        .unwrap_or(true);
    let proxy_addr = app.own_proxy_input.trim().to_string();
    let profiles = app
        .status
        .as_ref()
        .map(|s| s.proxy_profiles.clone())
        .unwrap_or_default();
    let selected_profile = profiles.iter().find(|p| p.address.trim() == proxy_addr);

    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 18,
            right: 18,
            top: 10,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::section_header(ui, "Прокси");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::flat_btn(ui, None, "Настроить", 11.5).clicked() {
                        app.current_tab = Tab::Proxy;
                    }
                });
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                widgets::pulsing_dot(ui, if own_on { theme::OK } else { theme::SUBTLE }, own_on);
                let display_addr = if !own_on {
                    "Прямое соединение".to_string()
                } else if proxy_addr.is_empty() {
                    "Встроенный прокси".to_string()
                } else if let Some(prof) = selected_profile {
                    format!("{}: {}", prof.name, crate::diag::mask_proxy_line(&proxy_addr))
                } else {
                    crate::diag::mask_proxy_line(&proxy_addr)
                };
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(display_addr)
                            .size(12.0)
                            .monospace()
                            .color(if own_on { theme::TEXT } else { theme::MUTED }),
                    )
                    .truncate(),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (ping_icon, ping_label) = if app.proxy_test_running {
                        (Icon::Refresh { spin: true }, "замер…".to_string())
                    } else if let Some(rtt) = app.last_rtt {
                        (Icon::Bolt, format!("{rtt} мс"))
                    } else {
                        (Icon::Bolt, "пинг".to_string())
                    };
                    if widgets::flat_btn(ui, Some(ping_icon), &ping_label, 11.5)
                        .on_hover_text("Проверить задержку к Google API")
                        .clicked()
                        && !app.proxy_test_running
                    {
                        app.start_proxy_test(ui.ctx());
                    }
                });
            });

            if !profiles.is_empty() {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                    let mut select_idx: Option<usize> = None;
                    for (idx, prof) in profiles.iter().enumerate() {
                        let is_selected = proxy_addr == prof.address.trim();
                        if widgets::profile_pill(ui, &prof.name, is_selected, !busy)
                            .on_hover_text(&prof.address)
                            .clicked()
                        {
                            select_idx = Some(idx);
                        }
                    }
                    if let Some(i) = select_idx {
                        if let Some(p) = profiles.get(i) {
                            app.own_proxy_input = p.address.clone();
                        }
                        app.worker.send(Cmd::SelectProxyProfile(i));
                    }
                });
            }
        });

    widgets::full_hairline(ui, theme::LINE);
}
