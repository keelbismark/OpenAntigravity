//! Open full-bleed Control Center sections: Proxy, Diagnostics, AI Stream, Installations, System, and Log Console.

use eframe::egui::{self, CornerRadius, Stroke};
use std::time::Duration;

use crate::gui::widgets::{self, Icon};
use crate::gui::{theme, App};
use crate::ops::{Cap, Cmd, Level};
use crate::utils::mask_path;

// ---------------------------------------------------------------------------
// Doctor: Connected Pipeline Spine + Conditional Fix + Tools
// ---------------------------------------------------------------------------

pub(super) fn doctor_section(app: &mut App, ui: &mut egui::Ui) {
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
                let row_resp = ui.horizontal(|ui| {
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
                let _ = row_resp;
                ui.add_space(8.0);
            }

            // Connect the 4 pipeline dots with a crisp vertical spine underneath them.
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

            if let Some((_, diag_status, text)) = &app.diag_summary {
                let badge_col = match diag_status {
                    crate::diag::DiagStatus::Ok => theme::OK,
                    crate::diag::DiagStatus::Warn => theme::WARN,
                    crate::diag::DiagStatus::Fail => theme::BAD,
                    crate::diag::DiagStatus::Info => theme::TEXT,
                };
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
                            // Align dot exactly with the pipeline spine column (18 + 7 = 25px)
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

// ---------------------------------------------------------------------------
// Doctor: Slipstream Live AI Request Stream (tabular aligned columns)
// ---------------------------------------------------------------------------

pub(super) fn activity_inspector_section(app: &mut App, ui: &mut egui::Ui) {
    let summary = app.activity_summary.clone().unwrap_or_default();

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
                    ui.label(
                        egui::RichText::new(meta)
                            .size(11.0)
                            .color(theme::SUBTLE),
                    );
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

    for ev in summary.recent_events.iter().take(6) {
        widgets::full_hairline(ui, theme::ROW_LINE);
        let (code, col) = match ev.status {
            crate::core::ls_log::TurnStatus::Ok200 => ("200", theme::OK),
            crate::core::ls_log::TurnStatus::Refusal400 => ("400", theme::BAD),
            crate::core::ls_log::TurnStatus::Error => ("ERR", theme::WARN),
        };
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 18,
                right: 18,
                top: 7,
                bottom: 7,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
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
                            egui::RichText::new(time_str)
                                .size(11.0)
                                .color(if matches!(ev.status, crate::core::ls_log::TurnStatus::Refusal400) {
                                    theme::BAD
                                } else {
                                    theme::MUTED
                                }),
                        );
                    });
                });
            });
    }
}

// ---------------------------------------------------------------------------
// Proxy Tab: Signal Stage Input + Racing Bars + Profiles Table + Terminal Env
// ---------------------------------------------------------------------------

pub(super) fn proxy_section(app: &mut App, ui: &mut egui::Ui) {
    let busy = app.is_busy();

    // Top Stage band: upstream URL input with generous horizontal padding
    egui::Frame::new()
        .fill(theme::STAGE)
        .inner_margin(egui::Margin {
            left: 18,
            right: 18,
            top: 14,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::section_header(ui, "Адрес прокси (HTTP / SOCKS5)");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some((res, _)) = &app.proxy_test_result {
                        match res {
                            Ok((rtt, loc)) => {
                                let t = match loc {
                                    Some(l) => format!("{rtt} мс, {l}"),
                                    None => format!("{rtt} мс"),
                                };
                                ui.label(
                                    egui::RichText::new(t)
                                        .size(11.0)
                                        .monospace()
                                        .color(theme::OK),
                                );
                            }
                            Err(e) => {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(format!("сбой: {e}"))
                                            .size(11.0)
                                            .color(theme::BAD),
                                    )
                                    .truncate(),
                                );
                            }
                        }
                    } else if app.proxy_test_running {
                        ui.label(
                            egui::RichText::new("замер…")
                                .size(11.0)
                                .monospace()
                                .color(theme::MUTED),
                        );
                    }
                });
            });

            ui.add_space(6.0);
            ui.add(
                egui::TextEdit::singleline(&mut app.own_proxy_input)
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(10, 7))
                    .font(egui::FontId::monospace(12.0))
                    .hint_text("логин:пароль@хост:порт или proxy1;proxy2"),
            );

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Несколько адресов через ; включают Multi-Proxy Racing")
                        .size(10.5)
                        .color(theme::SUBTLE),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::beveled_cta(
                        ui,
                        "Сохранить",
                        true,
                        egui::vec2(86.0, 28.0),
                        !busy,
                    )
                    .clicked()
                    {
                        let text = app.own_proxy_input.trim().to_string();
                        app.worker.send(Cmd::SetOwnProxy(text));
                    }
                    let has_input = !app.own_proxy_input.trim().is_empty();
                    let check_label = if app.proxy_test_running { "Замер…" } else { "Тест" };
                    if widgets::btn(
                        ui,
                        Some(Icon::Refresh {
                            spin: app.proxy_test_running,
                        }),
                        check_label,
                        11.5,
                        None,
                    )
                    .clicked()
                        && !app.proxy_test_running
                        && has_input
                    {
                        app.start_proxy_test(ui.ctx());
                    }
                });
            });
        });

    widgets::full_hairline(ui, theme::LINE);

    // Multi-Proxy Racing Leaderboard
    let ranked = crate::upstream::get_ranked_upstreams();
    if ranked.len() > 1 {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(18, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    widgets::section_header(ui, "Сравнение узлов");
                });
                ui.add_space(6.0);
                let max_rtt = ranked
                    .iter()
                    .filter_map(|up| crate::upstream::get_upstream_score(up)?.rtt_ms)
                    .max()
                    .unwrap_or(100)
                    .max(100) as f32;
                for (idx, up) in ranked.iter().take(4).enumerate() {
                    let score = crate::upstream::get_upstream_score(up);
                    let (rtt_opt, has_err) = match score {
                        Some(s) => (s.rtt_ms, s.err.is_some()),
                        None => (None, false),
                    };
                    let dot_col = if has_err {
                        theme::BAD
                    } else if idx == 0 && rtt_opt.is_some() {
                        theme::OK
                    } else {
                        theme::ACCENT
                    };
                    ui.horizontal(|ui| {
                        widgets::pulsing_dot(ui, dot_col, idx == 0 && rtt_opt.is_some());
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(up.display())
                                    .size(11.5)
                                    .monospace()
                                    .color(if has_err { theme::MUTED } else { theme::TEXT }),
                            )
                            .truncate(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let rtt_text = match (rtt_opt, has_err) {
                                (Some(ms), _) => format!("{ms} мс"),
                                (None, true) => "сбой".to_string(),
                                (None, false) => "—".to_string(),
                            };
                            ui.label(
                                egui::RichText::new(rtt_text)
                                    .size(11.0)
                                    .monospace()
                                    .color(dot_col),
                            );
                            let (bar_rect, _) =
                                ui.allocate_exact_size(egui::vec2(72.0, 4.0), egui::Sense::hover());
                            if ui.is_rect_visible(bar_rect) {
                                ui.painter().rect_filled(
                                    bar_rect,
                                    CornerRadius::same(2),
                                    theme::ELEVATED,
                                );
                                let frac = match (rtt_opt, has_err) {
                                    (Some(ms), _) => (ms as f32 / max_rtt).clamp(0.10, 1.0),
                                    (None, true) => 0.14,
                                    (None, false) => 0.0,
                                };
                                if frac > 0.0 {
                                    let fill_rect = egui::Rect::from_min_size(
                                        bar_rect.min,
                                        egui::vec2(bar_rect.width() * frac, bar_rect.height()),
                                    );
                                    ui.painter().rect_filled(
                                        fill_rect,
                                        CornerRadius::same(2),
                                        dot_col,
                                    );
                                }
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            });
        widgets::full_hairline(ui, theme::LINE);
    }

    // Saved Profiles Table (clean rows instead of wrapping pill soup)
    let profiles = app
        .status
        .as_ref()
        .map(|s| s.proxy_profiles.clone())
        .unwrap_or_default();
    let mut delete_idx: Option<usize> = None;
    let mut select_idx: Option<usize> = None;

    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 18,
            right: 18,
            top: 10,
            bottom: 8,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::section_header(ui, "Профили");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let add_label = if app.show_add_profile {
                        "Скрыть"
                    } else {
                        "Сохранить текущий"
                    };
                    if widgets::flat_btn(ui, None, add_label, 11.0).clicked() && !busy {
                        app.show_add_profile = !app.show_add_profile;
                    }
                });
            });

            if app.show_add_profile {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.new_profile_name)
                            .desired_width(180.0)
                            .hint_text("Название профиля (напр. FI-01)"),
                    );
                    let can_add = !app.new_profile_name.trim().is_empty()
                        && !app.own_proxy_input.trim().is_empty();
                    if widgets::beveled_cta(ui, "Добавить", true, egui::vec2(84.0, 26.0), !busy && can_add)
                        .clicked()
                    {
                        let name = app.new_profile_name.trim().to_string();
                        let address = app.own_proxy_input.trim().to_string();
                        app.worker.send(Cmd::SaveProxyProfile { name, address });
                        app.new_profile_name.clear();
                        app.show_add_profile = false;
                    }
                });
            }

            if profiles.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("Сохранённых профилей нет.")
                        .size(11.5)
                        .color(theme::SUBTLE),
                );
            } else {
                ui.add_space(4.0);
                for (idx, prof) in profiles.iter().enumerate() {
                    if idx > 0 {
                        widgets::full_hairline(ui, theme::ROW_LINE);
                    }
                    let is_selected = app.own_proxy_input.trim() == prof.address.trim();
                    ui.horizontal(|ui| {
                        ui.add_space(0.0);
                        widgets::pulsing_dot(
                            ui,
                            if is_selected { theme::ACCENT } else { theme::SUBTLE },
                            is_selected,
                        );
                        let click_resp = ui
                            .allocate_ui_with_layout(
                                egui::vec2((ui.available_width() - 56.0).max(120.0), 0.0),
                                egui::Layout::top_down(egui::Align::LEFT),
                                |ui| {
                                    let a = ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&prof.name)
                                                .size(12.5)
                                                .color(theme::TEXT),
                                        )
                                        .sense(egui::Sense::click()),
                                    );
                                    let b = ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(crate::diag::mask_proxy_line(&prof.address))
                                                .size(10.5)
                                                .monospace()
                                                .color(theme::SUBTLE),
                                        )
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                    );
                                    a.union(b)
                                },
                            )
                            .inner;
                        if click_resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if click_resp.clicked() && !busy {
                            select_idx = Some(idx);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if widgets::icon_btn(ui, Icon::Cross, "Удалить профиль", !busy).clicked() {
                                delete_idx = Some(idx);
                            }
                        });
                    });
                    ui.add_space(3.0);
                }
            }
        });

    if let Some(i) = select_idx {
        if let Some(p) = profiles.get(i) {
            app.own_proxy_input = p.address.clone();
        }
        app.worker.send(Cmd::SelectProxyProfile(i));
    }
    if let Some(i) = delete_idx {
        app.worker.send(Cmd::DeleteProxyProfile(i));
    }

    widgets::full_hairline(ui, theme::ROW_LINE);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(18, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut own_proxy = app
                .status
                .as_ref()
                .map(|s| s.get(Cap::OwnProxy).is_on())
                .unwrap_or(true);
            if widgets::switch_row(ui, &mut own_proxy, !busy, |ui| {
                ui.label(
                    egui::RichText::new("Использовать этот прокси")
                        .size(12.5)
                        .color(theme::TEXT),
                );
            }) {
                if let Some(st) = &mut app.status {
                    st.own_proxy = if own_proxy {
                        crate::core::ops::State::On
                    } else {
                        crate::core::ops::State::Off
                    };
                }
                app.worker.send(Cmd::Set(Cap::OwnProxy, own_proxy));
            }
        });

    widgets::full_hairline(ui, theme::LINE);

    // Terminal Env Block with live command preview
    let port = crate::proxy::port();
    let shell_id = ui.id().with("term_shell_idx");
    let mut shell_idx = ui.ctx().data(|d| d.get_temp::<usize>(shell_id)).unwrap_or(0);

    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 18,
            right: 18,
            top: 10,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::section_header(ui, "Терминал");
            ui.add_space(6.0);

            egui::Frame::new()
                .fill(theme::SUNKEN)
                .stroke(Stroke::new(1.0, theme::LINE))
                .corner_radius(CornerRadius::same(theme::RADIUS))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::Frame::new()
                        .fill(theme::CHROME)
                        .inner_margin(egui::Margin::symmetric(6, 4))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                for (idx, name) in
                                    [(0, "PowerShell"), (1, "CMD"), (2, "Bash / Zsh")]
                                {
                                    if widgets::profile_pill(ui, name, shell_idx == idx, true)
                                        .clicked()
                                    {
                                        shell_idx = idx;
                                        ui.ctx().data_mut(|d| d.insert_temp(shell_id, shell_idx));
                                    }
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if widgets::flat_btn(ui, Some(Icon::Desktop), "Открыть", 11.0)
                                            .clicked()
                                        {
                                            let _ = crate::utils::launch_terminal_with_proxy(port);
                                        }
                                        if widgets::flat_btn(ui, Some(Icon::Copy), "Копировать", 11.0)
                                            .clicked()
                                        {
                                            let (name, cmd) = match shell_idx {
                                                0 => ("PowerShell", crate::utils::proxy_env_powershell(port)),
                                                1 => ("CMD", crate::utils::proxy_env_cmd(port)),
                                                _ => ("Bash/Zsh", crate::utils::proxy_env_bash(port)),
                                            };
                                            ui.ctx().copy_text(cmd);
                                            app.terminal_env_copied =
                                                Some((name.to_string(), std::time::Instant::now()));
                                        }
                                    },
                                );
                            });
                        });
                    widgets::full_hairline(ui, theme::LINE);
                    let preview_cmd = match shell_idx {
                        0 => crate::utils::proxy_env_powershell(port),
                        1 => crate::utils::proxy_env_cmd(port),
                        _ => crate::utils::proxy_env_bash(port),
                    };
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(10, 9))
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(preview_cmd)
                                        .size(11.0)
                                        .monospace()
                                        .color(theme::MUTED),
                                )
                                .wrap(),
                            );
                        });
                });

            if let Some((shell, at)) = &app.terminal_env_copied {
                if at.elapsed() < Duration::from_secs(4) {
                    ui.add_space(5.0);
                    ui.label(
                        egui::RichText::new(format!("Команда для {shell} скопирована"))
                            .color(theme::OK)
                            .size(11.0),
                    );
                }
            }
        });
}

// ---------------------------------------------------------------------------
// Overview: Installations Band & System Band (compact, fits 520x720 cleanly)
// ---------------------------------------------------------------------------

pub(super) fn components_section(app: &mut App, ui: &mut egui::Ui) {
    let busy = app.is_busy();

    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 18,
            right: 18,
            top: 10,
            bottom: 8,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::section_header(ui, "Установки");
            ui.add_space(4.0);

            if let Some(st) = &app.status {
                for (idx, row) in st.installs.iter().enumerate() {
                    if idx > 0 {
                        widgets::full_hairline(ui, theme::ROW_LINE);
                        ui.add_space(4.0);
                    }
                    ui.horizontal(|ui| {
                        let has_path = row.path.is_some();
                        widgets::pulsing_dot(
                            ui,
                            if has_path { theme::OK } else { theme::SUBTLE },
                            has_path,
                        );
                        let reserved_w = if has_path { 72.0 } else { 42.0 };
                        let text_w = (ui.available_width() - reserved_w).max(120.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(text_w, 0.0),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                ui.set_max_width(text_w);
                                ui.label(
                                    egui::RichText::new(row.label)
                                        .size(12.5)
                                        .color(theme::TEXT),
                                );
                                let path_str = match &row.path {
                                    Some(p) => mask_path(&p.display().to_string()),
                                    None => "Не обнаружено".to_string(),
                                };
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(path_str)
                                            .size(10.5)
                                            .monospace()
                                            .color(if has_path {
                                                theme::MUTED
                                            } else {
                                                theme::SUBTLE
                                            }),
                                    )
                                    .truncate(),
                                );
                            },
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            if widgets::icon_btn(ui, Icon::Folder, "Указать путь вручную", true)
                                .clicked()
                            {
                                app.path_dialog = Some(String::new());
                            }
                            if let Some(p) = &row.path {
                                if widgets::icon_btn(ui, Icon::Play, "Запустить", true).clicked() {
                                    let res = crate::platform::launcher::launch_install(p);
                                    app.shortcut_status = Some((std::time::Instant::now(), res));
                                }
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            }

            widgets::full_hairline(ui, theme::ROW_LINE);
            ui.add_space(6.0);

            let mut watchdog = app
                .status
                .as_ref()
                .map(|s| s.get(Cap::Watchdog).is_on())
                .unwrap_or(true);
            if widgets::switch_row(ui, &mut watchdog, !busy, |ui| {
                ui.label(
                    egui::RichText::new("Автопатч при обновлениях")
                        .size(12.5)
                        .color(theme::TEXT),
                );
                ui.label(
                    egui::RichText::new("Watchdog возвращает патч после апдейта IDE")
                        .size(11.0)
                        .color(theme::SUBTLE),
                );
            }) {
                if let Some(st) = &mut app.status {
                    st.watchdog = if watchdog {
                        crate::core::ops::State::On
                    } else {
                        crate::core::ops::State::Off
                    };
                }
                app.worker.send(Cmd::Set(Cap::Watchdog, watchdog));
            }
        });

    widgets::full_hairline(ui, theme::LINE);
}

pub(super) fn system_section(app: &mut App, ui: &mut egui::Ui) {
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 18,
            right: 18,
            top: 10,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::section_header(ui, "Система");
            ui.add_space(6.0);

            if widgets::switch_row(ui, &mut app.autostart_enabled, true, |ui| {
                ui.label(
                    egui::RichText::new("Запуск вместе с системой")
                        .size(12.5)
                        .color(theme::TEXT),
                );
            }) {
                let res = crate::platform::autostart::set_enabled_with_admin(
                    app.autostart_enabled,
                    app.autostart_as_admin,
                )
                .map(|_| {
                    if app.autostart_enabled {
                        if app.autostart_as_admin {
                            "Автозапуск от администратора включён".to_string()
                        } else {
                            "Автозапуск включён".to_string()
                        }
                    } else {
                        "Автозапуск выключен".to_string()
                    }
                });
                app.autostart_enabled = crate::platform::autostart::is_enabled();
                app.autostart_as_admin = crate::platform::autostart::is_admin_enabled();
                app.shortcut_status = Some((std::time::Instant::now(), res));
            }

            if app.autostart_enabled {
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    let mut as_admin = app.autostart_as_admin;
                    let chk = ui.checkbox(
                        &mut as_admin,
                        egui::RichText::new("От имени администратора (без UAC)")
                            .size(11.5)
                            .color(theme::MUTED),
                    );
                    if chk.changed() {
                        let res = crate::platform::autostart::set_enabled_with_admin(true, as_admin)
                            .map(|_| {
                                if as_admin {
                                    "Автозапуск от администратора включён".to_string()
                                } else {
                                    "Автозапуск в обычном режиме включён".to_string()
                                }
                            });
                        app.autostart_enabled = crate::platform::autostart::is_enabled();
                        app.autostart_as_admin = crate::platform::autostart::is_admin_enabled();
                        app.shortcut_status = Some((std::time::Instant::now(), res));

                        let mut s = crate::settings::Settings::load();
                        s.autostart_as_admin = app.autostart_as_admin;
                        s.save();
                    }
                });
            }

            ui.add_space(6.0);
            widgets::full_hairline(ui, theme::ROW_LINE);
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("При старте открывать")
                        .size(12.5)
                        .color(theme::TEXT),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut changed = false;
                    let current = app.auto_launch_target;
                    egui::ComboBox::from_id_salt("auto_launch_combo")
                        .selected_text(current.label())
                        .show_ui(ui, |ui| {
                            for target in crate::platform::launcher::AutoLaunchTarget::all() {
                                if ui
                                    .selectable_value(
                                        &mut app.auto_launch_target,
                                        *target,
                                        target.label(),
                                    )
                                    .clicked()
                                {
                                    changed = true;
                                }
                            }
                        });
                    if changed {
                        let mut s = crate::settings::Settings::load();
                        s.auto_launch = app.auto_launch_target;
                        s.save();
                        let msg =
                            format!("Действие при старте: {}", app.auto_launch_target.label());
                        app.shortcut_status = Some((std::time::Instant::now(), Ok(msg)));
                    }
                });
            });

            ui.add_space(6.0);
            widgets::full_hairline(ui, theme::ROW_LINE);
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new("Ярлыки")
                            .size(12.5)
                            .color(theme::TEXT),
                    );
                    ui.label(
                        egui::RichText::new("Рабочий стол и меню «Пуск»")
                            .size(11.0)
                            .color(theme::SUBTLE),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::btn(ui, Some(Icon::Desktop), "Создать", 11.5, None).clicked() {
                        let res = crate::platform::shortcut::create_shortcuts();
                        app.shortcut_status = Some((std::time::Instant::now(), res));
                    }
                });
            });

            if let Some((at, res)) = &app.shortcut_status {
                if at.elapsed() < Duration::from_secs(8) {
                    ui.add_space(5.0);
                    match res {
                        Ok(msg) => {
                            ui.label(
                                egui::RichText::new(msg).size(11.5).color(theme::OK),
                            );
                        }
                        Err(e) => {
                            ui.label(
                                egui::RichText::new(e).size(11.5).color(theme::BAD),
                            );
                        }
                    }
                }
            }
        });
}

// ---------------------------------------------------------------------------
// Logs Tab: Full-bleed Recessed Console
// ---------------------------------------------------------------------------

pub(super) fn logs_screen(app: &mut App, ui: &mut egui::Ui, avail_h: f32) {
    let mut clear = false;
    let mut copy = false;
    let shown = app.log_filter.visible(&app.log).len();

    egui::Frame::new()
        .fill(theme::BG)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let right_reserve = 206.0;
                let search_w = (ui.available_width() - right_reserve).max(110.0);
                let query = ui.add_sized(
                    egui::vec2(search_w, 26.0),
                    egui::TextEdit::singleline(&mut app.log_filter.query)
                        .hint_text("Поиск по журналу…")
                        .margin(egui::Margin::symmetric(8, 5))
                        .char_limit(256),
                );
                if query.changed() {
                    app.logs_copied_at = None;
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    clear = widgets::icon_btn(
                        ui,
                        Icon::Trash,
                        "Очистить журнал",
                        !app.log.is_empty(),
                    )
                    .clicked();
                    let copied = app
                        .logs_copied_at
                        .map(|t| t.elapsed() < Duration::from_secs(3))
                        .unwrap_or(false);
                    copy = widgets::icon_btn(
                        ui,
                        if copied { Icon::Check } else { Icon::Copy },
                        "Скопировать показанные строки",
                        shown > 0,
                    )
                    .clicked();

                    ui.add_space(4.0);
                    if widgets::profile_pill(ui, "Авто", app.log_filter.follow, true)
                        .on_hover_text("Автопрокрутка к новым событиям")
                        .clicked()
                    {
                        app.log_filter.follow = !app.log_filter.follow;
                    }
                    if widgets::profile_pill(ui, "Проблемы", app.log_filter.problems_only, true)
                        .on_hover_text("Только предупреждения и ошибки")
                        .clicked()
                    {
                        app.log_filter.problems_only = !app.log_filter.problems_only;
                        app.logs_copied_at = None;
                    }
                });
            });
        });

    widgets::full_hairline(ui, theme::LINE);

    if clear {
        app.log.clear();
        app.logs_copied_at = None;
    }
    let visible = app.log_filter.visible(&app.log);
    if copy {
        ui.ctx().copy_text(crate::gui::log_view::Filter::copy_text(&visible));
        app.logs_copied_at = Some(std::time::Instant::now());
    }

    let console_h = (avail_h - 44.0).max(120.0);
    egui::Frame::new()
        .fill(theme::SUNKEN)
        .inner_margin(egui::Margin::symmetric(0, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("logs_console_scroll")
                .auto_shrink([false, false])
                .max_height((console_h - 12.0).max(100.0))
                .stick_to_bottom(app.log_filter.follow)
                .show(ui, |ui| {
                    if visible.is_empty() {
                        ui.add_space(48.0);
                        ui.vertical_centered(|ui| {
                            let message = if app.log.is_empty() {
                                "Журнал пуст"
                            } else {
                                "По текущему фильтру ничего не найдено"
                            };
                            ui.label(egui::RichText::new(message).size(12.5).color(theme::MUTED));
                            if !app.log.is_empty()
                                && (!app.log_filter.query.is_empty()
                                    || app.log_filter.problems_only)
                            {
                                ui.add_space(8.0);
                                if widgets::btn(ui, None, "Сбросить фильтр", 11.5, None).clicked() {
                                    app.log_filter.query.clear();
                                    app.log_filter.problems_only = false;
                                }
                            }
                        });
                        ui.add_space(48.0);
                        return;
                    }
                    for (lvl, line) in visible {
                        let (tag, tag_col, text_color) = match lvl {
                            Level::Ok => ("OK  ", theme::OK, theme::TEXT),
                            Level::Err => ("ERR ", theme::BAD, theme::BAD),
                            Level::Warn => ("WARN", theme::WARN, theme::WARN),
                            Level::Step => ("STEP", theme::ACCENT, theme::TEXT),
                            _ => ("INFO", theme::SUBTLE, theme::MUTED),
                        };
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: 12,
                                right: 12,
                                top: 2,
                                bottom: 2,
                            })
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(tag)
                                            .size(10.5)
                                            .monospace()
                                            .color(tag_col),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(line)
                                                .size(11.0)
                                                .monospace()
                                                .color(text_color),
                                        )
                                        .wrap(),
                                    );
                                });
                            });
                    }
                });
        });
}
