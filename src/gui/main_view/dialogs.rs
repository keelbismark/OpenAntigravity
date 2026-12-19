//! Modal dialogs: manual install path and release changelog.

use eframe::egui;

use crate::gui::widgets;
use crate::gui::{theme, App};
use crate::ops::Cmd;

pub fn path_dialog(app: &mut App, ctx: &egui::Context) {
    let Some(mut text) = app.path_dialog.take() else {
        return;
    };
    let mut keep_open = true;
    let mut submit = false;

    egui::Window::new("Путь к установке Antigravity")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_min_width(380.0);
            widgets::hint(
                ui,
                "Укажите папку установки Antigravity IDE или CLI. Подойдёт любая вложенная папка.",
            );
            ui.add_space(8.0);
            ui.add(
                egui::TextEdit::singleline(&mut text)
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(8, 6))
                    .hint_text("C:\\Users\\...\\Programs\\Antigravity или /home/..."),
            );
            if let Some(err) = &app.path_dialog_error {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(err).color(theme::BAD).size(12.0));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if widgets::beveled_cta(
                    ui,
                    "Добавить",
                    true,
                    egui::vec2(96.0, 30.0),
                    !text.trim().is_empty(),
                )
                .clicked()
                {
                    submit = true;
                }
                if widgets::flat_btn(ui, None, "Отмена", 12.0).clicked() {
                    keep_open = false;
                }
            });
        });

    if submit {
        let cleaned = crate::clean_input_path(&text);
        match crate::ops::resolve_manual_path(std::path::Path::new(&cleaned)) {
            Some(root) => {
                app.worker.send(Cmd::AddPath(root));
                app.path_dialog_error = None;
                keep_open = false;
            }
            None => {
                app.path_dialog_error =
                    Some("По указанному пути установка Antigravity не обнаружена.".into());
            }
        }
    }

    if keep_open {
        app.path_dialog = Some(text);
    } else {
        app.path_dialog_error = None;
    }
}

pub fn changelog_dialog(app: &mut App, ctx: &egui::Context) {
    if !app.show_changelog_modal {
        return;
    }
    let Some(rel) = app.update.clone() else {
        app.show_changelog_modal = false;
        return;
    };

    let mut keep_open = true;
    let mut trigger_update = false;
    let mut open_browser = false;

    egui::Window::new(format!("Изменения в {}", rel.display_version()))
        .collapsible(false)
        .resizable(true)
        .default_width(480.0)
        .default_height(360.0)
        .min_width(360.0)
        .min_height(240.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("Open Antigravity v{}", rel.display_version()))
                        .size(14.5)
                        .strong()
                        .color(theme::TEXT),
                );
                if let Some(date) = &rel.date {
                    ui.label(egui::RichText::new(date).size(11.5).color(theme::SUBTLE));
                }
            });

            if let Some(hash) = rel.expected_sha256() {
                let short_hash = if hash.len() > 16 {
                    format!("{}…{}", &hash[..8], &hash[hash.len() - 8..])
                } else {
                    hash.to_string()
                };
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new(format!("SHA-256: {short_hash}"))
                        .size(11.0)
                        .monospace()
                        .color(theme::SUBTLE),
                )
                .on_hover_text(format!("Контрольная сумма: {hash}"));
            }

            ui.add_space(8.0);
            widgets::full_hairline(ui, theme::LINE);
            ui.add_space(8.0);

            egui::ScrollArea::vertical()
                .max_height(230.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(notes) = &rel.notes {
                        for line in notes.lines() {
                            let trimmed = line.trim();
                            if let Some(content) = trimmed.strip_prefix("### ") {
                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new(content)
                                        .size(12.5)
                                        .strong()
                                        .color(theme::TEXT),
                                );
                                ui.add_space(2.0);
                            } else if let Some(content) = trimmed.strip_prefix("## ") {
                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new(content)
                                        .size(13.5)
                                        .strong()
                                        .color(theme::TEXT),
                                );
                                ui.add_space(3.0);
                            } else if let Some(content) = trimmed
                                .strip_prefix("- ")
                                .or_else(|| trimmed.strip_prefix("* "))
                            {
                                ui.horizontal(|ui| {
                                    ui.add_space(4.0);
                                    ui.label(egui::RichText::new("–").size(12.0).color(theme::SUBTLE));
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(content)
                                                .size(12.0)
                                                .color(theme::MUTED),
                                        )
                                        .wrap(),
                                    );
                                });
                            } else if trimmed.is_empty() {
                                ui.add_space(4.0);
                            } else {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(trimmed)
                                            .size(12.0)
                                            .color(theme::MUTED),
                                    )
                                    .wrap(),
                                );
                            }
                        }
                    } else {
                        ui.label(
                            egui::RichText::new("Описание изменений для этой версии отсутствует.")
                                .size(12.0)
                                .color(theme::SUBTLE),
                        );
                    }
                });

            ui.add_space(8.0);
            widgets::full_hairline(ui, theme::LINE);
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                if widgets::beveled_cta(ui, "Обновить", true, egui::vec2(96.0, 30.0), true)
                    .clicked()
                {
                    trigger_update = true;
                    keep_open = false;
                }
                if let Some(setup_url) = &rel.url_windows_setup {
                    if !crate::portable::enabled()
                        && widgets::flat_btn(ui, None, "Установщик .exe", 11.5).clicked()
                    {
                        crate::utils::open_url(setup_url);
                    }
                }
                if widgets::flat_btn(ui, None, "GitHub", 11.5).clicked() {
                    open_browser = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::flat_btn(ui, None, "Закрыть", 11.5).clicked() {
                        keep_open = false;
                    }
                });
            });
        });

    if !keep_open {
        app.show_changelog_modal = false;
    }
    if open_browser {
        if let Some(url) = rel.landing_url() {
            crate::utils::open_url(url);
        }
    }
    if trigger_update {
        app.start_auto_update(&rel, ctx);
    }
}
