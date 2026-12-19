//! Overview bands: Installations and System settings.

use eframe::egui;
use std::time::Duration;

use crate::gui::widgets::{self, Icon};
use crate::gui::{theme, App};
use crate::ops::{Cap, Cmd};
use crate::utils::mask_path;

pub(in crate::gui::main_view) fn components_section(app: &mut App, ui: &mut egui::Ui) {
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

pub(in crate::gui::main_view) fn system_section(app: &mut App, ui: &mut egui::Ui) {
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
                            ui.label(egui::RichText::new(msg).size(11.5).color(theme::OK));
                        }
                        Err(e) => {
                            ui.label(egui::RichText::new(e).size(11.5).color(theme::BAD));
                        }
                    }
                }
            }
        });
}
