//! Primary Control Center shell: full-bleed chrome bands, Signal Stage, and status footer.

mod cards;
mod dialogs;
mod sections;

pub use dialogs::{changelog_dialog, path_dialog};

use eframe::egui;
use std::time::Duration;

use super::status::{self, Tone};
use super::widgets::{self, Icon};
use super::{theme, App, Tab, DOCS_URL, GITHUB_URL};

pub fn view(app: &mut App, ui: &mut egui::Ui) {
    ui.spacing_mut().item_spacing.y = 0.0;

    header(app, ui);

    let footer_h = 35.0;
    let avail_h = (ui.available_height() - footer_h).max(120.0);

    if app.current_tab == Tab::Logs {
        sections::logs_screen(app, ui, avail_h);
    } else {
        egui::ScrollArea::vertical()
            .id_salt("main_scroll")
            .auto_shrink([false, false])
            .max_height(avail_h)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                match app.current_tab {
                    Tab::Main => main_screen(app, ui),
                    Tab::Proxy => proxy_screen(app, ui),
                    Tab::Doctor => doctor_screen(app, ui),
                    Tab::Logs => unreachable!(),
                }
            });
    }

    footer(app, ui);
}

// ---------------------------------------------------------------------------
// Full-bleed Header & Underlined Tabs
// ---------------------------------------------------------------------------

fn header(app: &mut App, ui: &mut egui::Ui) {
    if app.update.is_some() {
        egui::Frame::new()
            .fill(theme::CHROME)
            .inner_margin(egui::Margin::symmetric(16, 8))
            .show(ui, |ui| {
                app.update_banner(ui);
            });
        widgets::full_hairline(ui, theme::LINE);
    }

    let mode_tooltip = if crate::portable::enabled() {
        "Портативный режим: настройки и данные хранятся в папке data/ рядом с программой"
    } else {
        "Установленная версия: настройки и данные хранятся в системном каталоге OpenAntigravity"
    };
    let ver = format!("v{}", crate::update::current_version());

    egui::Frame::new()
        .fill(theme::CHROME)
        .inner_margin(egui::Margin::symmetric(18, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::app_logo(ui, 18.0);
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new("Open Antigravity")
                        .size(13.5)
                        .strong()
                        .color(theme::TEXT),
                );
                ui.label(
                    egui::RichText::new(ver)
                        .size(11.5)
                        .color(theme::SUBTLE),
                )
                .on_hover_text(mode_tooltip);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(what) = &app.busy {
                        ui.label(egui::RichText::new(what).size(11.5).color(theme::MUTED));
                        ui.add(egui::Spinner::new().size(11.0));
                    } else if app.current_tab != Tab::Main {
                        // On Overview the verdict sits right below; avoid saying it twice (U14).
                        if let Some(f) = cards::facts(app) {
                            let h = status::headline(&f);
                            let (accent, label) = match h.tone {
                                Tone::Ok => (theme::OK, "Подключено"),
                                Tone::Wait => (theme::ACCENT, "Готов"),
                                Tone::Fixing => (theme::WARN, "Настройка"),
                                Tone::Action => (theme::BAD, "Внимание"),
                                Tone::Off => (theme::SUBTLE, "Выключено"),
                            };
                            ui.label(egui::RichText::new(label).size(11.5).color(theme::MUTED));
                            widgets::pulsing_dot(ui, accent, h.tone != Tone::Off);
                        }
                    }
                });
            });
        });

    widgets::full_hairline(ui, theme::ROW_LINE);

    egui::Frame::new()
        .fill(theme::CHROME)
        .inner_margin(egui::Margin::symmetric(6, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let logs_label = format!("Журнал ({})", app.log.len());
            let options = [
                (Tab::Main, "Обзор"),
                (Tab::Proxy, "Прокси"),
                (Tab::Doctor, "Диагностика"),
                (Tab::Logs, &logs_label),
            ];
            widgets::navigation_tabs(ui, &mut app.current_tab, &options);
        });

    widgets::full_hairline(ui, theme::LINE);
}

// ---------------------------------------------------------------------------
// Screens
// ---------------------------------------------------------------------------

fn main_screen(app: &mut App, ui: &mut egui::Ui) {
    cards::hero_status_card(app, ui);
    cards::quick_proxy_card(app, ui);
    sections::components_section(app, ui);
    sections::system_section(app, ui);
}

fn proxy_screen(app: &mut App, ui: &mut egui::Ui) {
    sections::proxy_section(app, ui);
}

fn doctor_screen(app: &mut App, ui: &mut egui::Ui) {
    sections::doctor_section(app, ui);
    sections::activity_inspector_section(app, ui);
}

// ---------------------------------------------------------------------------
// Full-bleed Status Bar Footer
// ---------------------------------------------------------------------------

const FOOTER_TEXT: f32 = 11.0;
const REPORT_SHOWN_FOR: Duration = Duration::from_secs(30);

fn footer(app: &mut App, ui: &mut egui::Ui) {
    let mut copy_report = false;
    let mut reveal_report: Option<std::path::PathBuf> = None;

    widgets::full_hairline(ui, theme::LINE);
    egui::Frame::new()
        .fill(theme::CHROME)
        .inner_margin(egui::Margin::symmetric(14, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 20.0;
            ui.spacing_mut().item_spacing.y = 0.0;

            ui.horizontal(|ui| {
                let busy = app.is_busy();
                let saved = app
                    .report_saved
                    .clone()
                    .filter(|(at, _)| at.elapsed() < REPORT_SHOWN_FOR);
                let copied = app
                    .report_clipboard_at
                    .filter(|at| at.elapsed() < REPORT_SHOWN_FOR);

                if let Some((_, path)) = &saved {
                    let resp =
                        widgets::flat_btn(ui, Some(Icon::Folder), "Показать отчёт", FOOTER_TEXT)
                            .on_hover_text(format!(
                                "Файл: {}\nОтчёт также скопирован в буфер обмена.",
                                path.display()
                            ));
                    if resp.clicked() {
                        reveal_report = Some(path.clone());
                    }
                } else if copied.is_some() {
                    let _ = widgets::flat_btn(ui, Some(Icon::Export), "Отчёт в буфере", FOOTER_TEXT)
                        .on_hover_text(
                            "Записать файл не удалось. Отчёт скопирован в буфер обмена — \
                             вставьте его клавишами Ctrl+V.",
                        );
                } else {
                    let resp = widgets::flat_btn(ui, Some(Icon::Export), "Экспорт отчёта", FOOTER_TEXT)
                        .on_hover_text("Сохранить диагностический отчёт и скопировать в буфер обмена");
                    if !busy && resp.clicked() {
                        copy_report = true;
                    }
                }

                let (update_label, update_tooltip) = if app.manual_running {
                    ("Проверка…", Some("Проверка наличия обновлений на сервере…".to_string()))
                } else if let Some((label, tip, _)) = &app.manual_result {
                    (label.as_str(), Some(tip.clone()))
                } else {
                    ("Обновления", Some("Проверить наличие новой версии программы".to_string()))
                };

                let mut update_resp =
                    widgets::flat_btn(ui, Some(Icon::Update), update_label, FOOTER_TEXT);
                if let Some(tip) = update_tooltip {
                    update_resp = update_resp.on_hover_text(tip);
                }
                if !app.manual_running && update_resp.clicked() {
                    app.check_update_manually(ui.ctx());
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.hyperlink_to(
                        egui::RichText::new("GitHub").size(FOOTER_TEXT).color(theme::MUTED),
                        GITHUB_URL,
                    );
                    ui.hyperlink_to(
                        egui::RichText::new("Сайт").size(FOOTER_TEXT).color(theme::MUTED),
                        DOCS_URL,
                    );
                    let mode_tag = if crate::portable::enabled() {
                        "Портативная"
                    } else {
                        "Установленная"
                    };
                    ui.label(
                        egui::RichText::new(mode_tag)
                            .size(11.0)
                            .color(theme::SUBTLE),
                    );
                });
            });
        });

    if copy_report {
        let text = super::report::build(app.status.as_ref(), &app.gate);
        ui.ctx().copy_text(text.clone());
        let now = std::time::Instant::now();
        match crate::utils::report_dir()
            .and_then(|dir| crate::utils::save_text_file(&dir, crate::utils::REPORT_FILE, &text))
        {
            Some(path) => {
                app.report_saved = Some((now, path));
                app.report_clipboard_at = None;
            }
            None => {
                app.report_saved = None;
                app.report_clipboard_at = Some(now);
            }
        }
    }

    if let Some(path) = reveal_report {
        crate::utils::reveal_in_explorer(&path);
    }
}
