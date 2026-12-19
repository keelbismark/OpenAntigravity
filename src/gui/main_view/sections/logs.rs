//! Logs tab: full-bleed recessed console with Ctrl+F search focus.

use eframe::egui;
use std::time::Duration;

use crate::gui::widgets::{self, Icon};
use crate::gui::{theme, App};
use crate::ops::Level;

pub(in crate::gui::main_view) fn logs_screen(app: &mut App, ui: &mut egui::Ui, avail_h: f32) {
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
                if app.focus_log_search {
                    query.request_focus();
                    app.focus_log_search = false;
                }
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
        ui.ctx()
            .copy_text(crate::gui::log_view::Filter::copy_text(&visible));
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
