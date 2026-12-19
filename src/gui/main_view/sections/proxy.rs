//! Proxy tab: validated upstream input, racing leaderboard, editable profiles, and terminal env.

use eframe::egui::{self, CornerRadius, Stroke};
use std::time::Duration;

use crate::gui::widgets::{self, Icon};
use crate::gui::{theme, App};
use crate::ops::{Cap, Cmd};

pub(in crate::gui::main_view) fn proxy_section(app: &mut App, ui: &mut egui::Ui) {
    let busy = app.is_busy();
    let trimmed_input = app.own_proxy_input.trim().to_string();
    let input_validation = if trimmed_input.is_empty() {
        Ok(())
    } else {
        crate::upstream::parse_multiple(&trimmed_input).map(|_| ())
    };
    let input_valid = input_validation.is_ok();

    // Top Stage band: upstream URL input with inline validation and Enter-to-save.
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
            let edit_resp = ui.add(
                egui::TextEdit::singleline(&mut app.own_proxy_input)
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(10, 7))
                    .font(egui::FontId::monospace(12.0))
                    .hint_text("логин:пароль@хост:порт или proxy1;proxy2"),
            );
            let enter_save = edit_resp.lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                && !busy
                && input_valid;

            if let Err(err) = &input_validation {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!("Проверьте формат: {err}"))
                        .size(11.0)
                        .color(theme::BAD),
                );
            }

            if let Some((at, msg)) = &app.failover_notice {
                if at.elapsed() < Duration::from_secs(20) {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(msg).size(11.0).color(theme::WARN));
                }
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Несколько адресов через ; включают Multi-Proxy Racing")
                        .size(10.5)
                        .color(theme::SUBTLE),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save_clicked = widgets::beveled_cta(
                        ui,
                        "Сохранить",
                        true,
                        egui::vec2(86.0, 28.0),
                        !busy && input_valid,
                    )
                    .clicked();
                    if save_clicked || enter_save {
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
                        && input_valid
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
                widgets::section_header(ui, "Сравнение узлов");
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

    // Saved Profiles Table with inline rename/edit and batch RTT probe
    let profiles = app
        .status
        .as_ref()
        .map(|s| s.proxy_profiles.clone())
        .unwrap_or_default();
    let mut delete_idx: Option<usize> = None;
    let mut select_idx: Option<usize> = None;
    let mut start_edit: Option<(usize, String, String)> = None;
    let mut commit_edit: Option<(usize, String, String)> = None;
    let mut cancel_edit = false;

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
                    if !profiles.is_empty() {
                        let check_all = if app.profile_tests_running {
                            "Проверка…"
                        } else {
                            "Проверить все"
                        };
                        if widgets::flat_btn(
                            ui,
                            Some(Icon::Refresh {
                                spin: app.profile_tests_running,
                            }),
                            check_all,
                            11.0,
                        )
                        .clicked()
                            && !app.profile_tests_running
                        {
                            app.start_all_profile_tests(ui.ctx());
                        }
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
                        && !app.own_proxy_input.trim().is_empty()
                        && input_valid;
                    if widgets::beveled_cta(
                        ui,
                        "Добавить",
                        true,
                        egui::vec2(84.0, 26.0),
                        !busy && can_add,
                    )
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
                    if let Some((edit_idx, edit_name, edit_addr)) = &mut app.editing_profile {
                        if *edit_idx == idx {
                            let valid = !edit_name.trim().is_empty()
                                && !edit_addr.trim().is_empty()
                                && crate::upstream::parse_multiple(edit_addr.trim()).is_ok();
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(edit_name)
                                        .desired_width(120.0)
                                        .hint_text("Имя"),
                                );
                                ui.add(
                                    egui::TextEdit::singleline(edit_addr)
                                        .desired_width((ui.available_width() - 8.0).max(140.0))
                                        .font(egui::FontId::monospace(11.5))
                                        .hint_text("socks5://хост:порт"),
                                );
                            });
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                if widgets::beveled_cta(
                                    ui,
                                    "Готово",
                                    true,
                                    egui::vec2(72.0, 24.0),
                                    !busy && valid,
                                )
                                .clicked()
                                {
                                    commit_edit = Some((idx, edit_name.clone(), edit_addr.clone()));
                                }
                                if widgets::flat_btn(ui, None, "Отмена", 11.0).clicked() {
                                    cancel_edit = true;
                                }
                            });
                            ui.add_space(4.0);
                            continue;
                        }
                    }

                    let is_selected = app.own_proxy_input.trim() == prof.address.trim();
                    let probe = app.profile_test_results.get(prof.address.trim());
                    ui.horizontal(|ui| {
                        widgets::pulsing_dot(
                            ui,
                            if is_selected { theme::ACCENT } else { theme::SUBTLE },
                            is_selected,
                        );
                        let reserve_w = if probe.is_some() { 134.0 } else { 78.0 };
                        let click_resp = ui
                            .allocate_ui_with_layout(
                                egui::vec2((ui.available_width() - reserve_w).max(100.0), 0.0),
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
                                            egui::RichText::new(crate::diag::mask_proxy_line(
                                                &prof.address,
                                            ))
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
                            if widgets::icon_btn(ui, Icon::Cross, "Удалить профиль", !busy).clicked()
                            {
                                delete_idx = Some(idx);
                            }
                            if widgets::icon_btn(ui, Icon::Edit, "Изменить профиль", !busy).clicked()
                            {
                                start_edit = Some((idx, prof.name.clone(), prof.address.clone()));
                            }
                            if let Some(res) = probe {
                                match res {
                                    Ok(ms) => {
                                        let col = if *ms < 120 {
                                            theme::OK
                                        } else if *ms < 300 {
                                            theme::WARN
                                        } else {
                                            theme::BAD
                                        };
                                        ui.label(
                                            egui::RichText::new(format!("{ms} мс"))
                                                .size(10.5)
                                                .monospace()
                                                .color(col),
                                        );
                                    }
                                    Err(err) => {
                                        ui.label(
                                            egui::RichText::new("сбой")
                                                .size(10.5)
                                                .monospace()
                                                .color(theme::BAD),
                                        )
                                        .on_hover_text(err);
                                    }
                                }
                            }
                        });
                    });
                    ui.add_space(3.0);
                }
            }
        });

    if let Some((i, name, addr)) = start_edit {
        app.editing_profile = Some((i, name, addr));
    }
    if cancel_edit {
        app.editing_profile = None;
    }
    if let Some((i, name, addr)) = commit_edit {
        let old_addr = profiles.get(i).map(|p| p.address.trim().to_string());
        if old_addr.as_deref() == Some(app.own_proxy_input.trim()) {
            app.own_proxy_input = addr.trim().to_string();
        }
        app.worker.send(Cmd::UpdateProxyProfile {
            index: i,
            name,
            address: addr,
        });
        app.editing_profile = None;
    }
    if let Some(i) = select_idx {
        if let Some(p) = profiles.get(i) {
            app.own_proxy_input = p.address.clone();
        }
        app.worker.send(Cmd::SelectProxyProfile(i));
    }
    if let Some(i) = delete_idx {
        if app.editing_profile.as_ref().is_some_and(|(ei, _, _)| *ei == i) {
            app.editing_profile = None;
        }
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
