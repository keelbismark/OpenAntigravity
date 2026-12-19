//! Doctor screen: connected pipeline spine, latency history chart, tools, and AI request stream.

use eframe::egui::{self, Stroke};

use crate::gui::widgets::{self, Icon};
use crate::gui::{theme, App};
use crate::ops::Cmd;

pub(in crate::gui::main_view) fn doctor_section(app: &mut App, ui: &mut egui::Ui) {
    let busy = app.is_busy();
    let mut fix_to_run: Option<crate::diag::AutoFixAction> = None;

    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 18,
            right: 18,
            top: 12,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::section_header(ui, "Проверка");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let running = app.diag_running || app.proxy_test_running;
                    let label = if running { "Тестирование…" } else { "Проверить всё" };
                    let resp = widgets::btn(
                        ui,
                        Some(Icon::Refresh { spin: running }),
                        label,
                        11.0,
                        None,
                    );
                    if !busy && !running && resp.clicked() {
                        app.start_diagnostics(ui.ctx());
                        app.start_proxy_test(ui.ctx());
                    }
                });
            });

            ui.add_space(6.0);

            let status = app.status.as_ref();
            let installs = status.map(|s| s.installs.as_slice()).unwrap_or(&[]);
            let ide_found = !installs.is_empty();
            let client_patched = status.map(|s| s.client_patch.is_on()).unwrap_or(false);
            let proxy_on = status.map(|s| s.local_proxy.is_on()).unwrap_or(false);
            let port = crate::proxy::port();
            let google_ok = app.last_rtt.is_some()
                || app
                    .proxy_test_result
                    .as_ref()
                    .map(|(r, _)| r.is_ok())
                    .unwrap_or(false);

            let items: [(&str, String, String, egui::Color32, bool); 4] = [
                (
                    "Редактор Antigravity",
                    if ide_found {
                        String::new()
                    } else {
                        "Укажите путь вручную".into()
                    },
                    if ide_found {
                        format!("{} шт.", installs.len())
                    } else {
                        "не найдено".into()
                    },
                    if ide_found { theme::OK } else { theme::SUBTLE },
                    ide_found,
                ),
                (
                    "Патч Language Server",
                    if client_patched {
                        String::new()
                    } else {
                        "Нажмите «Активировать» на вкладке «Обзор»".into()
                    },
                    if client_patched {
                        "активен".into()
                    } else {
                        "ожидание".into()
                    },
                    if client_patched { theme::OK } else { theme::SUBTLE },
                    client_patched,
                ),
                (
                    "Локальный шлюз",
                    format!("127.0.0.1:{port}"),
                    if proxy_on {
                        "слушает".into()
                    } else {
                        "остановлен".into()
                    },
                    if proxy_on { theme::OK } else { theme::SUBTLE },
                    proxy_on,
                ),
                (
                    "Связь с Google AI",
                    if app.proxy_test_running || app.diag_running {
                        "Проверка…".into()
                    } else if let Some((Err(e), _)) = &app.proxy_test_result {
                        e.clone()
                    } else {
                        String::new()
                    },
                    if app.proxy_test_running || app.diag_running {
                        "замер…".into()
                    } else if let Some(rtt) = app.last_rtt {
                        format!("{rtt} мс")
                    } else if let Some((Ok((rtt, Some(loc))), _)) = &app.proxy_test_result {
                        format!("{rtt} мс · {loc}")
                    } else if let Some((Ok((rtt, None)), _)) = &app.proxy_test_result {
                        format!("{rtt} мс")
                    } else if matches!(&app.proxy_test_result, Some((Err(_), _))) {
                        "сбой".into()
                    } else {
                        "готов".into()
                    },
                    if google_ok {
                        if app.last_rtt.is_some_and(|r| r >= 250) {
                            theme::WARN
                        } else {
                            theme::OK
                        }
                    } else if matches!(&app.proxy_test_result, Some((Err(_), _))) {
                        theme::BAD
                    } else {
                        theme::SUBTLE
                    },
                    google_ok,
                ),
            ];

            let mut dot_centers = Vec::with_capacity(items.len());
            for (name, sub, val, col, active) in &items {
                ui.horizontal(|ui| {
                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                    let c = dot_rect.center();
                    dot_centers.push((c, *col, *active));
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(*name).size(12.5).color(theme::TEXT));
                        if !sub.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(sub).size(11.0).color(theme::SUBTLE),
                                )
                                .truncate(),
                            );
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(val).size(11.0).monospace().color(*col));
                    });
                });
                ui.add_space(8.0);
            }

            if dot_centers.len() >= 2 {
                let p = ui.painter();
                for w in dot_centers.windows(2) {
                    p.line_segment(
                        [
                            egui::pos2(w[0].0.x, w[0].0.y + 5.0),
                            egui::pos2(w[1].0.x, w[1].0.y - 5.0),
                        ],
                        Stroke::new(1.0, theme::LINE_STRONG),
                    );
                }
            }
            for (center, col, active) in dot_centers {
                let p = ui.painter();
                if active {
                    p.circle_filled(center, 3.0, col);
                } else {
                    p.circle_filled(center, 3.0, theme::BG);
                    p.circle_stroke(center, 3.0, Stroke::new(1.2, col));
                }
            }

            ui.add_space(4.0);
            widgets::latency_chart(ui, &app.latency_history, app.last_rtt, "Google AI");

            if let Some((_, diag_status, text)) = &app.diag_summary {
                let badge_col = match diag_status {
                    crate::diag::DiagStatus::Ok => theme::OK,
                    crate::diag::DiagStatus::Warn => theme::WARN,
                    crate::diag::DiagStatus::Fail => theme::BAD,
                    crate::diag::DiagStatus::Info => theme::TEXT,
                };
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.label(egui::RichText::new("Итог:").size(11.0).color(theme::SUBTLE));
                    ui.label(egui::RichText::new(text).size(11.0).color(badge_col));
                });
            }
        });

    if let Some(report) = &app.last_diag_report {
        let fixes: Vec<(&crate::diag::DiagItem, crate::diag::AutoFixAction)> = report
            .items
            .iter()
            .filter_map(|it| it.fix.map(|f| (it, f)))
            .collect();
        if !fixes.is_empty() {
            widgets::full_hairline(ui, theme::LINE);
            egui::Frame::new()
                .fill(theme::WARN.gamma_multiply(0.05))
                .inner_margin(egui::Margin::symmetric(18, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (item, fix_action) in fixes {
                        ui.horizontal(|ui| {
                            widgets::pulsing_dot(ui, theme::WARN, true);
                            ui.add_space(4.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("{}: {}", item.name, item.summary))
                                        .size(11.5)
                                        .color(theme::WARN),
                                )
                                .truncate(),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if widgets::btn(ui, Some(Icon::Bolt), fix_action.label(), 11.0, None)
                                    .clicked()
                                    && !busy
                                {
                                    fix_to_run = Some(fix_action);
                                }
                            });
                        });
                    }
                });
        }
    }

    widgets::full_hairline(ui, theme::ROW_LINE);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(18, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::section_header(ui, "Инструменты");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    #[cfg(windows)]
                    {
                        let nat_resp =
                            widgets::btn(ui, Some(Icon::Bolt), "Перезапуск WinNAT", 11.0, None)
                                .on_hover_text(
                                    "Перезапустить службу WinNAT для освобождения портов",
                                );
                        if !busy && nat_resp.clicked() {
                            fix_to_run = Some(crate::diag::AutoFixAction::RestartWinNat);
                        }
                    }
                    let dns_resp = widgets::btn(
                        ui,
                        Some(Icon::Refresh { spin: false }),
                        "Сброс DNS-кэша",
                        11.0,
                        None,
                    )
                    .on_hover_text("Очистить системный кэш DNS");
                    if !busy && dns_resp.clicked() {
                        fix_to_run = Some(crate::diag::AutoFixAction::FlushDns);
                    }
                });
            });
        });

    if let Some(action) = fix_to_run {
        app.worker.send(Cmd::AutoFix(action));
    }
    widgets::full_hairline(ui, theme::LINE);
}

pub(in crate::gui::main_view) fn activity_inspector_section(app: &mut App, ui: &mut egui::Ui) {
    let summary = app.activity_summary.clone().unwrap_or_default();
    let profiles = app
        .status
        .as_ref()
        .map(|s| s.proxy_profiles.clone())
        .unwrap_or_default();
    let current_addr = app.own_proxy_input.trim().to_string();
    let mut switch_next_profile: Option<usize> = None;

    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 18,
            right: 18,
            top: 12,
            bottom: 8,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::section_header(ui, "Запросы к ИИ");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let meta = if summary.blocked_turns > 0 {
                        format!(
                            "Успешно: {}, отказ: {}",
                            summary.success_turns, summary.blocked_turns
                        )
                    } else {
                        format!("Всего: {}", summary.total_turns)
                    };
                    ui.label(egui::RichText::new(meta).size(11.0).color(theme::SUBTLE));
                });
            });
        });

    if summary.recent_events.is_empty() {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(18, 12))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new("Запросов пока нет.")
                        .size(11.5)
                        .color(theme::SUBTLE),
                );
            });
        return;
    }

    for (idx, ev) in summary.recent_events.iter().take(6).enumerate() {
        widgets::full_hairline(ui, theme::ROW_LINE);
        let is_problem = !matches!(ev.status, crate::core::ls_log::TurnStatus::Ok200);
        let (code, col) = match ev.status {
            crate::core::ls_log::TurnStatus::Ok200 => ("200", theme::OK),
            crate::core::ls_log::TurnStatus::Refusal400 => ("400", theme::BAD),
            crate::core::ls_log::TurnStatus::Error => ("ERR", theme::WARN),
        };
        let is_expanded = is_problem && app.expanded_turn_idx == Some(idx);

        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 18,
                right: 18,
                top: 7,
                bottom: 7,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let row_resp = ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(34.0, 16.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.label(
                                egui::RichText::new(code)
                                    .size(11.0)
                                    .monospace()
                                    .strong()
                                    .color(col),
                            );
                        },
                    );
                    ui.allocate_ui_with_layout(
                        egui::vec2(148.0, 16.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&ev.model)
                                        .size(12.0)
                                        .color(theme::TEXT),
                                )
                                .truncate(),
                            );
                        },
                    );
                    if let Some(ref resp_id) = ev.response_id {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(resp_id)
                                    .size(10.5)
                                    .monospace()
                                    .color(theme::SUBTLE),
                            )
                            .truncate(),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let time_str = if let Some(ago) = ev.ago_secs {
                            if ago < 60 {
                                format!("{ago} с назад")
                            } else {
                                format!("{} мин назад", ago / 60)
                            }
                        } else {
                            ev.time_hms.clone()
                        };
                        ui.label(
                            egui::RichText::new(time_str).size(11.0).color(if is_problem {
                                theme::BAD
                            } else {
                                theme::MUTED
                            }),
                        );
                    });
                });

                if is_problem {
                    let hit = ui.interact(
                        row_resp.response.rect,
                        ui.id().with(("turn_row", idx)),
                        egui::Sense::click(),
                    );
                    if hit.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if hit.clicked() {
                        app.expanded_turn_idx = if is_expanded { None } else { Some(idx) };
                    }
                }

                if is_expanded {
                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(theme::SUNKEN)
                        .inner_margin(egui::Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let reason = ev
                                .detail
                                .as_deref()
                                .unwrap_or("Детали ответа не найдены в журнале Language Server.");
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(reason)
                                        .size(10.5)
                                        .monospace()
                                        .color(theme::MUTED),
                                )
                                .wrap(),
                            );
                            if ev.verify_url.is_some() || profiles.len() > 1 {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    if let Some(url) = &ev.verify_url {
                                        if widgets::flat_btn(
                                            ui,
                                            None,
                                            "Открыть проверку Google",
                                            11.0,
                                        )
                                        .clicked()
                                        {
                                            crate::utils::open_url_as_user(url);
                                        }
                                    }
                                    if profiles.len() > 1 {
                                        if widgets::flat_btn(
                                            ui,
                                            None,
                                            "Следующий профиль",
                                            11.0,
                                        )
                                        .clicked()
                                        {
                                            let cur = profiles
                                                .iter()
                                                .position(|p| p.address.trim() == current_addr)
                                                .unwrap_or(0);
                                            switch_next_profile = Some((cur + 1) % profiles.len());
                                        }
                                    }
                                });
                            }
                        });
                }
            });
    }

    if let Some(next_idx) = switch_next_profile {
        if let Some(p) = profiles.get(next_idx) {
            app.own_proxy_input = p.address.clone();
        }
        app.worker.send(Cmd::SelectProxyProfile(next_idx));
    }
}
