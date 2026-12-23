//! The desktop GUI.
//!
//! Replaces the numbered console menu. Two screens: a licence gate, then one
//! window of switches. Nothing here blocks — everything that touches the system
//! goes to the `ops` worker and comes back as status snapshots and log lines.

mod icon;
mod log_view;
mod main_view;
pub(crate) mod renderer;
pub(crate) mod report;
pub(crate) mod status;
mod theme;
mod tray;
mod widgets;

use eframe::egui;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use crate::gate;
use crate::ops::{self, Cmd, Event, Level, Status, Worker};
use crate::settings::Settings;
use crate::update::{self, UpdateInfo};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Main,
    Proxy,
    Doctor,
    Logs,
}

pub const DOCS_URL: &str = "https://keelbismark.github.io/OpenAntigravity";
pub const GITHUB_URL: &str = "https://github.com/keelbismark/OpenAntigravity";
pub const GITHUB_RELEASES_URL: &str = "https://github.com/keelbismark/OpenAntigravity/releases";

const WIN_W: f32 = 520.0;
const WIN_H: f32 = 720.0;

/// How many log lines are kept. The window can stay open for days; an unbounded
/// Vec of every line a re-patch loop produced is a slow leak.
const LOG_LIMIT: usize = 400;

pub type ProxyTestOutcome = Result<(u128, Option<String>), String>;
pub type ProxyTestRecord = (ProxyTestOutcome, std::time::Instant);

pub struct App {
    /// Raised once the feed reports a newer version and never lowered — the
    /// banner has to survive across screens and updates.
    update: Option<UpdateInfo>,
    update_rx: Receiver<UpdateInfo>,

    /// The «Проверить обновления» button: its sender goes to the one-shot
    /// thread, the receiver drains here, and the result is shown in the
    /// footer until it expires.
    manual_tx: std::sync::mpsc::Sender<Result<Option<UpdateInfo>, String>>,
    manual_rx: Receiver<Result<Option<UpdateInfo>, String>>,
    manual_running: bool,
    pub(crate) manual_result: Option<(String, String, std::time::Instant)>,

    worker: Worker,
    events: Receiver<Event>,
    status: Option<Status>,

    /// What the gate watcher last found: the client's own region-400s, and the
    /// relay's record of what it did about them.
    gate: gate::View,
    /// When that arrived. The watcher sends an age measured at its own tick and
    /// then stays quiet while nothing changes (waking the UI three times a
    /// minute to redraw the same line is not worth it), so the window ages its
    /// copy itself from here.
    gate_at: std::time::Instant,
    gate_rx: Receiver<gate::Signal>,
    log: Vec<(Level, String)>,
    busy: Option<String>,

    own_proxy_input: String,
    /// The provider list as the window is drawing it right now.
    ///
    /// Kept beside the worker's snapshot so a drag can reorder it on the spot.
    /// Waiting for the round trip — save, re-read, push a new status — makes the
    /// row snap back under the pointer and the drag feel broken, which is
    /// exactly what it looked like.
    providers_local: Vec<crate::ops::ProviderRow>,
    /// True between picking a row up and the worker acknowledging the new order.
    providers_reordering: bool,
    path_dialog: Option<String>,
    path_dialog_error: Option<String>,
    /// The report file the button last wrote, and when — for as long as the
    /// card keeps telling the user where it is. Longer than a toast on purpose:
    /// this is an instruction to go and attach a file, not an acknowledgement.
    report_saved: Option<(std::time::Instant, std::path::PathBuf)>,
    /// Set instead when there was nowhere to write it and the text went to the
    /// clipboard alone.
    report_clipboard_at: Option<std::time::Instant>,
    shortcut_status: Option<ShortcutStatus>,
    diag_tx: std::sync::mpsc::Sender<crate::diag::DiagReport>,
    diag_rx: Receiver<crate::diag::DiagReport>,
    diag_running: bool,
    diag_summary: Option<(std::time::Instant, crate::diag::DiagStatus, String)>,
    proxy_test_tx: std::sync::mpsc::Sender<ProxyTestOutcome>,
    proxy_test_rx: Receiver<ProxyTestOutcome>,
    pub proxy_test_running: bool,
    pub proxy_test_result: Option<ProxyTestRecord>,
    /// The system-tray icon.  Dropping the value removes the icon from the OS
    /// notification area, so this field lives as long as the window.
    _tray_icon: Option<tray_icon::TrayIcon>,
    /// Menu items whose IDs are matched in `drain_tray_events`.
    tray_items: Option<tray::TrayItems>,
    /// True while the window is hidden (minimised to tray).
    tray_hidden: bool,
    /// Whether autostart with system is enabled.
    pub autostart_enabled: bool,
    /// Whether autostart with system should be elevated (Administrator via Task Scheduler).
    pub autostart_as_admin: bool,
    /// Selected auto-launch target when Open Antigravity starts.
    pub auto_launch_target: crate::platform::launcher::AutoLaunchTarget,
    /// Flag indicating whether startup auto-launch has already fired this run.
    pub auto_launch_done: bool,
    auto_update_tx: std::sync::mpsc::Sender<crate::update::UpdateProgress>,
    auto_update_rx: Receiver<crate::update::UpdateProgress>,
    pub auto_update_progress: Option<crate::update::UpdateProgress>,
    /// History of proxy ping / latency samples (ms) for the GUI sparkline chart.
    pub latency_history: Vec<u32>,
    /// Last measured RTT (ms).
    pub last_rtt: Option<u32>,
    /// Active tab in the UI.
    pub current_tab: Tab,
    /// Last received diagnostic report for Doctor view.
    pub last_diag_report: Option<crate::diag::DiagReport>,
    /// Buffer for creating a new proxy profile name.
    pub new_profile_name: String,
    /// UI toggle for adding a new profile.
    pub show_add_profile: bool,
    /// Inline proxy profile editor state: (index, name, address).
    pub editing_profile: Option<(usize, String, String)>,
    /// Expanded row index inside Diagnostics AI request stream.
    pub expanded_turn_idx: Option<usize>,
    /// One-shot flag to focus the log search input after Ctrl+F.
    pub focus_log_search: bool,
    /// Background batch test for all saved proxy profiles.
    profile_test_tx: std::sync::mpsc::Sender<ProfileTestUpdate>,
    profile_test_rx: Receiver<ProfileTestUpdate>,
    pub profile_tests_running: bool,
    pub profile_test_results: std::collections::BTreeMap<String, Result<u64, String>>,
    /// Tracks last winning upstream in Multi-Proxy Racing to alert on failover.
    last_winning_upstream: Option<String>,
    /// Transient failover notice shown in the UI when a racing node drops out.
    pub failover_notice: Option<(std::time::Instant, String)>,
    /// Last time an automatic background ping check ran.
    pub last_ping_time: Option<std::time::Instant>,
    /// Notification text for copied terminal proxy environment and timestamp.
    pub terminal_env_copied: Option<(String, std::time::Instant)>,
    /// Activity summary from language server logs (Live Inspector).
    pub activity_summary: Option<crate::core::ls_log::ActivitySummary>,
    /// Last time activity logs were polled.
    pub last_activity_poll: Option<std::time::Instant>,
    /// Last time logs were copied to clipboard (for button feedback).
    pub logs_copied_at: Option<std::time::Instant>,
    pub log_filter: log_view::Filter,
    /// Whether the "What's new" changelog modal is open.
    pub show_changelog_modal: bool,
    /// Optional Antigravity region-400 egress rotation command buffer.
    pub rotate_cmd_input: String,
    pub rotate_cmd_saved_at: Option<std::time::Instant>,
    live_check_tx: std::sync::mpsc::Sender<crate::core::live_check::LiveCheckReport>,
    live_check_rx: Receiver<crate::core::live_check::LiveCheckReport>,
    pub live_check_running: bool,
    pub live_check_result: Option<crate::core::live_check::LiveCheckReport>,
    wsl_proxy_tx: std::sync::mpsc::Sender<Result<String, String>>,
    wsl_proxy_rx: Receiver<Result<String, String>>,
    pub wsl_proxy_running: bool,
    pub wsl_proxy_result: Option<Result<String, String>>,
    frames: u8,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);

        let (up_tx, update_rx) = channel();
        let up_ctx = cc.egui_ctx.clone();
        update::spawn_watch(up_tx, Box::new(move || up_ctx.request_repaint()));

        let (manual_tx, manual_rx) = channel();
        let (diag_tx, diag_rx) = channel();
        let (proxy_test_tx, proxy_test_rx) = channel();
        let (profile_test_tx, profile_test_rx) = channel();
        let (live_check_tx, live_check_rx) = channel();
        let (wsl_proxy_tx, wsl_proxy_rx) = channel();

        // The worker wakes the UI itself: egui sleeps until something asks it to
        // repaint, so an event that only lands in a channel is an event the user
        // never sees.
        let (ev_tx, events) = channel();
        let ctx = cc.egui_ctx.clone();
        let worker = ops::spawn(ev_tx, Box::new(move || ctx.request_repaint()));

        // Its own thread and its own channel rather than a command on the
        // worker's queue: the worker can be minutes deep in a patch run, and
        // "is Antigravity hitting the gate right now" is exactly the question
        // that must still answer while it is.
        let (gate_tx, gate_rx) = channel();
        let gate_ctx = cc.egui_ctx.clone();
        gate::spawn_watch(gate_tx, Box::new(move || gate_ctx.request_repaint()));

        // Read once, only to pre-fill the two fields. The worker owns the file
        // from here on — two writers each saving the whole thing meant whichever
        // saved last silently reverted the other.
        let settings = Settings::load();
        worker.send(Cmd::Unlocked);

        // System tray: best-effort.  If the OS has no notification daemon or
        // D-Bus is down (headless server, Wayland-only without SNI host), the
        // app works normally — just without the tray icon.
        let (tray_icon, tray_items) = match tray::build() {
            Some((icon, items)) => (Some(icon), Some(items)),
            None => (None, None),
        };

        let start_hidden = std::env::args().any(|a| a == "--minimized" || a == "-m" || a == "--tray");
        let autostart_enabled = crate::platform::autostart::is_enabled();
        let autostart_as_admin = crate::platform::autostart::is_admin_enabled() || settings.autostart_as_admin;
        let auto_launch_target = settings.auto_launch;
        let (auto_update_tx, auto_update_rx) = channel();

        Self {
            update: None,
            update_rx,
            manual_tx,
            manual_rx,
            manual_running: false,
            manual_result: None,
            worker,
            events,
            status: None,
            gate: gate::View::default(),
            gate_at: std::time::Instant::now(),
            gate_rx,
            log: Vec::new(),
            busy: None,
            own_proxy_input: settings.own_proxy.clone(),
            providers_local: Vec::new(),
            providers_reordering: false,
            path_dialog: None,
            path_dialog_error: None,
            report_saved: None,
            report_clipboard_at: None,
            shortcut_status: None,
            diag_tx,
            diag_rx,
            diag_running: false,
            diag_summary: None,
            proxy_test_tx,
            proxy_test_rx,
            proxy_test_running: false,
            proxy_test_result: None,
            _tray_icon: tray_icon,
            tray_items,
            tray_hidden: start_hidden,
            autostart_enabled,
            autostart_as_admin,
            auto_launch_target,
            auto_launch_done: false,
            auto_update_tx,
            auto_update_rx,
            auto_update_progress: None,
            latency_history: Vec::new(),
            last_rtt: None,
            current_tab: Tab::Main,
            last_diag_report: None,
            new_profile_name: String::new(),
            show_add_profile: false,
            editing_profile: None,
            expanded_turn_idx: None,
            focus_log_search: false,
            profile_test_tx,
            profile_test_rx,
            profile_tests_running: false,
            profile_test_results: std::collections::BTreeMap::new(),
            last_winning_upstream: None,
            failover_notice: None,
            last_ping_time: None,
            terminal_env_copied: None,
            activity_summary: None,
            last_activity_poll: None,
            logs_copied_at: None,
            log_filter: log_view::Filter::default(),
            show_changelog_modal: false,
            rotate_cmd_input: settings.relay_rotate_cmd.clone(),
            rotate_cmd_saved_at: None,
            live_check_tx,
            live_check_rx,
            live_check_running: false,
            live_check_result: None,
            wsl_proxy_tx,
            wsl_proxy_rx,
            wsl_proxy_running: false,
            wsl_proxy_result: None,
            frames: 0,
        }
    }

    fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    /// Runs the manual update check on its own thread. The result lands in
    /// the footer; an update found also raises the banner, which is where the
    /// link lives.
    pub fn check_update_manually(&mut self, ctx: &egui::Context) {
        if self.manual_running {
            return;
        }
        self.manual_running = true;
        let tx = self.manual_tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("update-manual".to_string())
            .spawn(move || {
                let _ = tx.send(update::manual_check());
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn start_live_check(&mut self, ctx: &egui::Context) {
        if self.live_check_running {
            return;
        }
        self.live_check_running = true;
        let tx = self.live_check_tx.clone();
        let ctx = ctx.clone();
        let proxy_url = crate::proxy::proxy_url();
        std::thread::Builder::new()
            .name("gui-live-check".to_string())
            .spawn(move || {
                let report = crate::core::live_check::probe_agy_models(&proxy_url);
                let _ = tx.send(report);
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn start_wsl_proxy_action(&mut self, ctx: &egui::Context, action: &'static str) {
        if self.wsl_proxy_running {
            return;
        }
        self.wsl_proxy_running = true;
        let tx = self.wsl_proxy_tx.clone();
        let ctx = ctx.clone();
        let proxy_url = crate::proxy::proxy_url();
        std::thread::Builder::new()
            .name("gui-wsl-proxy".to_string())
            .spawn(move || {
                let outcome = crate::platform::wsl_proxy::run_action(action, &proxy_url).map(|rows| {
                    rows.into_iter()
                        .map(|(d, m)| format!("{d}: {m}"))
                        .collect::<Vec<_>>()
                        .join("; ")
                });
                let _ = tx.send(outcome);
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn start_diagnostics(&mut self, ctx: &egui::Context) {
        if self.diag_running {
            return;
        }
        self.diag_running = true;
        self.diag_summary = None;
        let tx = self.diag_tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("gui-diag".to_string())
            .spawn(move || {
                let report = crate::diag::run_diagnostics();
                let _ = tx.send(report);
                ctx.request_repaint();
            })
            .ok();
    }

    /// Probes every saved proxy profile (capped at 16, chunks of 4 threads)
    /// and streams each `(address, result, is_last)` back to the GUI.
    pub fn start_all_profile_tests(&mut self, ctx: &egui::Context) {
        if self.profile_tests_running {
            return;
        }
        let Some(st) = &self.status else { return };
        let addrs: Vec<String> = st
            .proxy_profiles
            .iter()
            .take(16)
            .map(|p| p.address.trim().to_string())
            .filter(|a| !a.is_empty())
            .collect();
        if addrs.is_empty() {
            return;
        }
        self.profile_tests_running = true;
        self.profile_test_results.clear();
        let tx = self.profile_test_tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("profile-tests".to_string())
            .spawn(move || run_profile_batch(addrs, tx, ctx))
            .ok();
    }

    fn check_racing_failover(&mut self) {
        let ranked = crate::upstream::get_ranked_upstreams();
        if ranked.len() <= 1 {
            self.last_winning_upstream = ranked.first().map(|u| u.display());
            return;
        }
        let Some(winner) = ranked.first() else { return };
        let Some(winner_score) = crate::upstream::get_upstream_score(winner) else {
            return;
        };
        if winner_score.err.is_some() {
            return;
        }
        let winner_name = winner.display();
        let prev_failed = self.last_winning_upstream.as_deref().is_some_and(|prev| {
            prev != winner_name
                && ranked.iter().any(|u| {
                    u.display() == prev
                        && crate::upstream::get_upstream_score(u).is_some_and(|s| s.err.is_some())
                })
        });
        if prev_failed {
            let msg = format!(
                "Узел {prev} недоступен — трафик переключён на {winner_name}",
                prev = self.last_winning_upstream.as_deref().unwrap_or("")
            );
            if self.log.len() >= LOG_LIMIT {
                self.log.remove(0);
            }
            self.log.push((Level::Warn, msg.clone()));
            self.failover_notice = Some((std::time::Instant::now(), msg.clone()));
            if self.tray_hidden {
                crate::platform::notify::send("Open Antigravity", &msg);
            }
        }
        self.last_winning_upstream = Some(winner_name);
    }

    pub fn start_proxy_test(&mut self, ctx: &egui::Context) {
        if self.proxy_test_running {
            return;
        }
        let input = self.own_proxy_input.trim().to_string();
        if input.is_empty() {
            return;
        }
        self.proxy_test_running = true;
        self.proxy_test_result = None;
        let tx = self.proxy_test_tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("proxy-test".to_string())
            .spawn(move || {
                let _ = tx.send(run_proxy_test(&input));
                ctx.request_repaint();
            })
            .ok();
    }

    fn start_auto_update(&mut self, info: &crate::update::UpdateInfo, ctx: &egui::Context) {
        self.auto_update_progress = Some(crate::update::UpdateProgress::Downloading {
            percent: 0,
            text: "Подготовка…".to_string(),
        });
        let info_clone = info.clone();
        let tx = self.auto_update_tx.clone();
        let ctx_clone = ctx.clone();
        let wake = Arc::new(move || {
            ctx_clone.request_repaint();
        });
        std::thread::Builder::new()
            .name("auto-updater".to_string())
            .spawn(move || {
                crate::update::perform_auto_update(&info_clone, tx, wake);
            })
            .ok();
    }

    /// Flat full-bleed update strip integrated into the top chrome band.
    fn update_banner(&mut self, ui: &mut egui::Ui) {
        let Some(rel) = self.update.clone() else { return };
        let ctx = ui.ctx().clone();

        if let Some(progress) = self.auto_update_progress.clone() {
            match progress {
                crate::update::UpdateProgress::Downloading { percent, text } => {
                    ui.horizontal(|ui| {
                        widgets::show_icon(ui, widgets::Icon::Refresh { spin: true }, theme::ACCENT, 13.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "Загрузка v{}: {text}",
                                rel.display_version()
                            ))
                            .color(theme::TEXT)
                            .size(12.0),
                        );
                    });
                    ui.add_space(5.0);
                    let fraction = (percent as f32 / 100.0).clamp(0.0, 1.0);
                    ui.add(egui::ProgressBar::new(fraction).desired_height(6.0).show_percentage());
                }
                crate::update::UpdateProgress::Verifying => {
                    ui.horizontal(|ui| {
                        widgets::show_icon(ui, widgets::Icon::Refresh { spin: true }, theme::ACCENT, 13.0);
                        ui.label(
                            egui::RichText::new("Проверка SHA-256…")
                                .color(theme::TEXT)
                                .size(12.0),
                        );
                    });
                }
                crate::update::UpdateProgress::Extracting => {
                    ui.horizontal(|ui| {
                        widgets::show_icon(ui, widgets::Icon::Refresh { spin: true }, theme::ACCENT, 13.0);
                        ui.label(
                            egui::RichText::new("Распаковка обновления…")
                                .color(theme::TEXT)
                                .size(12.0),
                        );
                    });
                }
                crate::update::UpdateProgress::Restarting => {
                    ui.horizontal(|ui| {
                        widgets::show_icon(ui, widgets::Icon::Check, theme::OK, 13.0);
                        ui.label(
                            egui::RichText::new("Обновление установлено, перезапуск…")
                                .color(theme::OK)
                                .size(12.0),
                        );
                    });
                }
                crate::update::UpdateProgress::Failed(err) => {
                    self.render_update_failed_bar(ui, &rel, &err);
                }
            }
            return;
        }

        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("Доступна версия {}", rel.display_version()))
                    .color(theme::TEXT)
                    .size(12.0),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::beveled_cta(ui, "Обновить", true, egui::vec2(82.0, 26.0), true)
                    .clicked()
                {
                    self.start_auto_update(&rel, &ctx);
                }
                if widgets::flat_btn(ui, None, "Изменения", 11.5).clicked() {
                    self.show_changelog_modal = true;
                }
            });
        });
    }

    /// Re-launches this exe elevated and closes the current window.
    ///
    /// The privileged half cannot be acquired in place — elevation is per
    /// process on Windows and eframe owns the message loop — so the only honest
    /// button is one that starts again. If the user dismisses the UAC prompt
    /// nothing happens and the window stays as it was.
    fn request_elevation(&self) {
        #[cfg(target_os = "windows")]
        {
            if crate::utils::relaunch_elevated() {
                std::process::exit(0);
            }
        }
    }

    fn drain_events(&mut self) {
        while let Ok(prog) = self.auto_update_rx.try_recv() {
            self.auto_update_progress = Some(prog);
        }
        while let Ok(rel) = self.update_rx.try_recv() {
            if self.tray_hidden {
                crate::platform::notify::send(
                    "Open Antigravity",
                    &format!("Доступна новая версия: v{}", rel.display_version()),
                );
            }
            self.update = Some(rel);
        }
        while let Ok(res) = self.manual_rx.try_recv() {
            self.manual_running = false;
            let (label, tooltip) = match res {
                Ok(Some(rel)) => {
                    let ver = rel.display_version().to_string();
                    self.update = Some(rel.clone());
                    (
                        format!("Доступна v{ver}"),
                        format!("Доступно обновление v{ver}. Ссылка и кнопка установки доступны в баннере сверху"),
                    )
                }
                Ok(None) => (
                    "Обновлений нет".to_string(),
                    format!("У вас установлена последняя версия (v{})", update::current_version()),
                ),
                Err(e) => (
                    "Ошибка проверки".to_string(),
                    format!("Проверка обновлений не удалась: {e}"),
                ),
            };
            self.manual_result = Some((label, tooltip, std::time::Instant::now()));
        }
        while let Ok(report) = self.live_check_rx.try_recv() {
            self.live_check_running = false;
            self.live_check_result = Some(report);
        }
        while let Ok(outcome) = self.wsl_proxy_rx.try_recv() {
            self.wsl_proxy_running = false;
            self.wsl_proxy_result = Some(outcome);
        }
        while let Ok(report) = self.diag_rx.try_recv() {
            self.diag_running = false;
            let status = report.overall_status();
            for item in &report.items {
                let level = match item.status {
                    crate::diag::DiagStatus::Ok => Level::Ok,
                    crate::diag::DiagStatus::Warn => Level::Warn,
                    crate::diag::DiagStatus::Fail => Level::Err,
                    crate::diag::DiagStatus::Info => Level::Info,
                };
                if self.log.len() >= LOG_LIMIT {
                    self.log.remove(0);
                }
                self.log.push((level, format!("{}: {}", item.name, item.summary)));
            }
            let verdict = match status {
                crate::diag::DiagStatus::Ok => "Тест сети: все проверки пройдены успешно (см. Журнал)",
                crate::diag::DiagStatus::Warn => "Тест сети: есть замечания — см. Журнал",
                crate::diag::DiagStatus::Fail => "Тест сети: обнаружены сбои — см. Журнал",
                crate::diag::DiagStatus::Info => "Тест сети завершён (см. Журнал)",
            };
            if let Some(ms) = report.latency_ms {
                self.last_rtt = Some(ms);
                self.latency_history.push(ms);
                if self.latency_history.len() > 30 {
                    self.latency_history.remove(0);
                }
            }
            if self.tray_hidden {
                crate::platform::notify::send("Open Antigravity: Тест сети", verdict);
            }
            self.diag_summary = Some((std::time::Instant::now(), status, verdict.to_string()));
            self.last_diag_report = Some(report);
        }
        // The footer message is a receipt, not a fixture: it clears itself.
        if let Some((_, _, at)) = &self.manual_result {
            if at.elapsed() > std::time::Duration::from_secs(15) {
                self.manual_result = None;
            }
        }
        while let Ok((addr, res, is_done)) = self.profile_test_rx.try_recv() {
            if !addr.is_empty() {
                if self.profile_test_results.len() >= 32 {
                    self.profile_test_results.clear();
                }
                self.profile_test_results.insert(addr, res);
            }
            if is_done {
                self.profile_tests_running = false;
            }
        }
        while let Ok(res) = self.proxy_test_rx.try_recv() {
            self.proxy_test_running = false;
            if let Ok((rtt, _)) = &res {
                let ms = *rtt as u32;
                self.last_rtt = Some(ms);
                self.latency_history.push(ms);
                if self.latency_history.len() > 30 {
                    self.latency_history.remove(0);
                }
            }
            self.proxy_test_result = Some((res, std::time::Instant::now()));
            self.check_racing_failover();
        }
        if let Some((at, _)) = &self.failover_notice {
            if at.elapsed() > std::time::Duration::from_secs(20) {
                self.failover_notice = None;
            }
        }
        if let Some((_, at)) = &self.proxy_test_result {
            if at.elapsed() > std::time::Duration::from_secs(30) {
                self.proxy_test_result = None;
            }
        }
        while let Ok(signal) = self.gate_rx.try_recv() {
            match signal {
                gate::Signal::Gate(view) => {
                    self.gate = *view;
                    self.gate_at = std::time::Instant::now();
                    self.record_gate_latency();
                }
                // The watcher decides *when* it is worth re-measuring; the
                // worker is the only thing that may take the measurement, so the
                // request passes through here rather than going around it.
                gate::Signal::MeasureVpn => self.worker.send(Cmd::RemeasureVpn),
            }
        }
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                Event::Log(level, line) => {
                    if self.log.len() >= LOG_LIMIT {
                        self.log.remove(0);
                    }
                    if self.tray_hidden
                        && level == Level::Ok
                        && (line.contains("пропатчен")
                            || line.contains("обновлен")
                            || line.contains("восстановлен"))
                    {
                        crate::platform::notify::send("Open Antigravity", &line);
                    }
                    self.log.push((level, line));
                }
                Event::Status(status) => {
                    // The field is only refilled when the user is not mid-typing,
                    // otherwise a status push landing between keystrokes would
                    // overwrite what they are entering.
                    if self.own_proxy_input.is_empty() && !status.own_proxy_text.is_empty() {
                        self.own_proxy_input = status.own_proxy_text.clone();
                    }
                    // A snapshot that arrives mid-drag must not overwrite the
                    // order under the pointer; the worker's copy is adopted
                    // again as soon as the drag is over.
                    if !self.providers_reordering {
                        self.providers_local = status.providers.clone();
                    }
                    self.status = Some(*status);
                }
                Event::Busy(what) => self.busy = what,
            }
        }

        // Keep the tray menu's status label, toggle action, and profiles in sync.
        if let Some(items) = &mut self.tray_items {
            let (label, active) = if let Some(st) = &self.status {
                let on = st.client_patch.is_on() || st.local_proxy.is_on();
                if st.client_patch.is_on() {
                    ("Статус: разблокировано", on)
                } else {
                    ("Статус: обход выключен", on)
                }
            } else {
                ("Статус: ожидание…", false)
            };
            tray::update_controls(items, label, active);
            if let Some(st) = &self.status {
                tray::sync_profiles(items, &st.proxy_profiles, &self.own_proxy_input);
            }
        }
    }

    /// Process clicks on the tray icon and its context menu.
    fn drain_tray_events(&mut self, ctx: &egui::Context) {
        let items = match &self.tray_items {
            Some(i) => i,
            None => return,
        };
        match tray::drain(items) {
            tray::TrayAction::None => {}
            tray::TrayAction::Show => {
                self.tray_hidden = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            tray::TrayAction::ToggleGate => {
                let active = self
                    .status
                    .as_ref()
                    .is_some_and(|st| st.client_patch.is_on() || st.local_proxy.is_on());
                if active {
                    self.worker.send(Cmd::DisableAll);
                } else {
                    self.worker.send(Cmd::EnableAll);
                }
            }
            tray::TrayAction::SelectProfile(idx) => {
                if let Some(p) = self
                    .status
                    .as_ref()
                    .and_then(|st| st.proxy_profiles.get(idx))
                {
                    self.own_proxy_input = p.address.clone();
                }
                self.worker.send(Cmd::SelectProxyProfile(idx));
            }
            tray::TrayAction::Quit => {
                // Real exit — do not intercept this close.
                self.tray_hidden = false;
                self.tray_items = None; // disarm the close-intercept
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            tray::TrayAction::RunDiag => {
                self.start_diagnostics(ctx);
            }
            tray::TrayAction::LaunchTerminal => {
                let _ = crate::utils::launch_terminal_with_proxy(crate::proxy::port());
            }
            tray::TrayAction::LaunchAntigravity => {
                let manual_paths = crate::settings::Settings::load().manual_paths;
                let _ = crate::platform::launcher::launch_target(
                    crate::platform::launcher::AutoLaunchTarget::Any,
                    &manual_paths,
                );
            }
            tray::TrayAction::RestartLanguageServer => {
                crate::patch_binary::kill_platform_processes();
                crate::platform::notify::send("Open Antigravity", "Language Server перезапущен");
            }
        }
    }

    fn apply_shortcuts(&mut self, ctx: &egui::Context) {
        let action = ctx.input(|i| {
            if i.key_pressed(egui::Key::Escape) {
                return Some(Shortcut::Escape);
            }
            let ctrl = i.modifiers.ctrl || i.modifiers.command;
            let pressed = [
                (egui::Key::Num1, Shortcut::Tab(Tab::Main)),
                (egui::Key::Num2, Shortcut::Tab(Tab::Proxy)),
                (egui::Key::Num3, Shortcut::Tab(Tab::Doctor)),
                (egui::Key::Num4, Shortcut::Tab(Tab::Logs)),
                (egui::Key::F, Shortcut::FocusLogSearch),
            ];
            for (k, act) in pressed {
                if i.key_pressed(k) {
                    return map_shortcut(ctrl, act);
                }
            }
            None
        });
        match action {
            Some(Shortcut::Tab(tab)) => self.current_tab = tab,
            Some(Shortcut::FocusLogSearch) => {
                self.current_tab = Tab::Logs;
                self.focus_log_search = true;
            }
            Some(Shortcut::Escape) => {
                if self.show_changelog_modal {
                    self.show_changelog_modal = false;
                } else if self.path_dialog.is_some() {
                    self.path_dialog = None;
                    self.path_dialog_error = None;
                } else if self.editing_profile.is_some() {
                    self.editing_profile = None;
                }
            }
            None => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shortcut {
    Tab(Tab),
    FocusLogSearch,
    Escape,
}

fn map_shortcut(ctrl: bool, target: Shortcut) -> Option<Shortcut> {
    if ctrl { Some(target) } else { None }
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    #[test]
    fn shortcuts_require_ctrl_for_tabs_and_search() {
        assert_eq!(map_shortcut(false, Shortcut::Tab(Tab::Main)), None);
        assert_eq!(
            map_shortcut(true, Shortcut::Tab(Tab::Proxy)),
            Some(Shortcut::Tab(Tab::Proxy))
        );
        assert_eq!(
            map_shortcut(true, Shortcut::FocusLogSearch),
            Some(Shortcut::FocusLogSearch)
        );
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();

        // Automatic startup launch of selected Antigravity component
        if !self.auto_launch_done {
            self.auto_launch_done = true;
            if self.auto_launch_target != crate::platform::launcher::AutoLaunchTarget::None {
                let target = self.auto_launch_target;
                let manual_paths = crate::settings::Settings::load().manual_paths;
                std::thread::Builder::new()
                    .name("startup-auto-launch".to_string())
                    .spawn(move || {
                        // Settle delay so local proxy/forwarder has time to bind
                        std::thread::sleep(std::time::Duration::from_millis(600));
                        let _ = crate::platform::launcher::launch_target(target, &manual_paths);
                    })
                    .ok();
            }
        }

        // --- System tray: hide on [_], restore from a click on the icon ---
        //
        // The icon click and the menu clicks are read out of the tray-icon
        // channel here, so this has to run while the window is hidden. eframe
        // keeps calling `logic` for an invisible viewport, but on Linux nothing
        // ever wakes it once the window is gone - hence the heartbeat below.
        self.drain_tray_events(ctx);

        // While in the tray the window has no mouse and no redraw to ride on,
        // so nothing would ask for a frame: the click that brings it back could
        // sit unread until some unrelated repaint came along. A scheduled
        // repaint costs nothing when it finds no event - the loop is asleep
        // between the beats, not spinning.
        if self.tray_hidden {
            ctx.request_repaint_after(tray::HIDDEN_TICK);
        }

        // When the user clicks the window's [X], let it close cleanly and exit,
        // unless an auto-update is actively downloading or extracting.
        if ctx.input(|i| i.viewport().close_requested()) {
            let updating = matches!(
                self.auto_update_progress,
                Some(
                    crate::update::UpdateProgress::Downloading { .. }
                        | crate::update::UpdateProgress::Verifying
                        | crate::update::UpdateProgress::Extracting
                )
            );
            if updating {
                // Cancel the close request and notify that update is in progress
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                crate::platform::notify::send(
                    "Open Antigravity",
                    "Идёт установка обновления. Пожалуйста, подождите завершения…",
                );
            } else {
                self.tray_items = None;
            }
        }

        // When the user clicks minimize [_], hide to the system tray if there
        // is one to hide into. Not a close: the app keeps running, and the tray
        // icon is the way back in.
        if self.tray_items.is_some()
            && !self.tray_hidden
            && ctx.input(|i| i.viewport().minimized == Some(true))
        {
            self.tray_hidden = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }

        // Live proxy ping check: runs automatically every 25 seconds if proxy is configured and enabled
        let proxy_on = self.status.as_ref().map(|s| s.get(crate::core::ops::Cap::OwnProxy).is_on()).unwrap_or(true);
        let need_ping = match self.last_ping_time {
            Some(t) => t.elapsed() > std::time::Duration::from_secs(25),
            None => true,
        };
        if need_ping && proxy_on && !self.proxy_test_running && !self.own_proxy_input.trim().is_empty() {
            self.last_ping_time = Some(std::time::Instant::now());
            self.start_proxy_test(ctx);
        }

        // Live IDE activity inspector polling: runs every 3 seconds when window is visible
        let need_activity = !self.tray_hidden && match self.last_activity_poll {
            Some(t) => t.elapsed() > std::time::Duration::from_secs(3),
            None => true,
        };
        if need_activity {
            self.last_activity_poll = Some(std::time::Instant::now());
            let logs = crate::core::ls_log::candidate_logs();
            if !logs.is_empty() {
                self.activity_summary = Some(crate::core::ls_log::inspect_recent_activity(&logs, 8));
            }
        }

        // Auto-expire terminal env copied banner after 4 seconds
        if let Some((_, at)) = &self.terminal_env_copied {
            if at.elapsed() > std::time::Duration::from_secs(4) {
                self.terminal_env_copied = None;
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // By the third pass two frames have been presented, which is where a
        // renderer that was going to fail at the swap chain has failed. egui
        // would otherwise sleep after the first one, so it is asked for more.
        if self.frames < 3 {
            if self.frames == 1 {
                renderer::dev_break_frame();
            }
            self.frames += 1;
            ui.ctx().request_repaint();
        } else if self.frames == 3 {
            self.frames += 1;
            renderer::confirm();
        }

        // The root `Ui` eframe hands over carries no margin and no background of
        // its own; `central_panel` is what puts the window colour behind it.
        //
        // `set_min_size` is not cosmetic padding: a frame sized to its contents
        // paints only as far down as the contents reach, and the rest of the
        // window shows eframe's clear colour instead — a visible seam across the
        // window wherever the screen is shorter than it is.
        self.apply_shortcuts(ui.ctx());

        let avail = ui.available_size();
        let frame = egui::Frame::central_panel(&ui.style().clone())
            .fill(theme::BG)
            .inner_margin(egui::Margin::ZERO);
        frame.show(ui, |ui| {
            ui.set_min_size(avail);
            main_view::view(self, ui);
        });

        let ctx = ui.ctx().clone();
        main_view::path_dialog(self, &ctx);
        main_view::changelog_dialog(self, &ctx);
    }
}

/// Opens the window. Returns only when the user closes it.
///
/// Renderers are tried down `renderer::CHAIN` — on Windows DirectX 12, then
/// DirectX 12 on the software rasteriser, then OpenGL — starting from whatever
/// the last start on this machine learned (`renderer::first`). An error moves
/// to the next one in this process; a panic or a crash inside a driver moves to
/// it on the next start (see `renderer`). Falling back costs nothing at runtime
/// and is the difference between "it starts on other PCs" and a support thread.
pub fn run() -> Result<(), String> {
    fn options(kind: renderer::Kind) -> eframe::NativeOptions {
        let start_hidden = std::env::args().any(|a| a == "--minimized" || a == "-m" || a == "--tray");
        eframe::NativeOptions {
            viewport: {
                let mut vp = egui::ViewportBuilder::default()
                    .with_inner_size([WIN_W, WIN_H])
                    .with_min_inner_size([480.0, 560.0])
                    .with_visible(!start_hidden)
                    .with_title(title());
                // The exe resource covers Explorer and the taskbar; this is what
                // puts the same picture in the title bar and Alt-Tab.
                if let Some(ico) = icon::window_icon() {
                    vp = vp.with_icon(ico);
                }
                vp
            },
            renderer: kind.renderer(),
            wgpu_options: kind.wgpu_options(),
            ..Default::default()
        }
    }

    renderer::install();
    let mut failures: Vec<String> = Vec::new();
    let mut kind = Some(renderer::first());
    while let Some(k) = kind {
        renderer::attempting(k);
        match eframe::run_native(
            &title(),
            options(k),
            Box::new(|cc| Ok(Box::new(App::new(cc)))),
        ) {
            Ok(()) => return Ok(()),
            // No display to open a window on at all: no X server or Wayland
            // compositor, or one this user may not use (`sudo` — "Authorization
            // required"). Not a renderer's failure, so the next one would fail
            // the same way, and winit would refuse it anyway: an event loop
            // cannot be created twice in one process ("EventLoop can't be
            // recreated", which is all the second attempt used to report).
            Err(e @ eframe::Error::WinitEventLoop(_)) => {
                renderer::forget();
                return Err(format!(
                    "нет доступа к графическому дисплею: {}. \
                     Из терминала (Konsole) программа работает в текстовом режиме: \
                     bash launch.sh. Если это статическая musl-сборка, окно ей \
                     недоступно в принципе — нужен glibc-билд (BUILD_PORTABLE.md, п. 8).",
                    without_source_location(&e.to_string())
                ));
            }
            Err(e) => failures.push(format!("{}: {e}", k.label())),
        }
        kind = k.next();
    }
    // Nothing opened, and every renderer said why rather than crashing: that
    // says more about this start (a session with no desktop) than about the
    // machine, so the next start gets the whole chain again.
    renderer::forget();
    Err(format!("не удалось открыть окно ({})", failures.join("; ")))
}

/// winit's `os error at <file>.rs:<line>: <what>` is for its own developers;
/// the user gets `<what>`.
fn without_source_location(msg: &str) -> &str {
    msg.find(".rs:")
        .and_then(|i| msg[i..].find(": ").map(|j| &msg[i + j + 2..]))
        .unwrap_or(msg)
}

fn title() -> String {
    format!("Open Antigravity v{}", update::current_version())
}

pub(super) type ShortcutStatus = (std::time::Instant, Result<String, String>);
type ProfileTestUpdate = (String, Result<u64, String>, bool);

fn run_profile_batch(
    addrs: Vec<String>,
    tx: std::sync::mpsc::Sender<ProfileTestUpdate>,
    ctx: egui::Context,
) {
    let total = addrs.len();
    let mut done = 0usize;
    for chunk in addrs.chunks(4) {
        std::thread::scope(|s| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|addr| {
                    let a = addr.clone();
                    s.spawn(move || probe_profile_addr(a))
                })
                .collect();
            for h in handles {
                done += 1;
                if let Ok((a, res)) = h.join() {
                    let _ = tx.send((a, res, done >= total));
                    ctx.request_repaint();
                }
            }
        });
    }
    if done == 0 {
        let _ = tx.send((String::new(), Err("нет адресов".to_string()), true));
        ctx.request_repaint();
    }
}

impl App {
    fn render_update_failed_bar(&mut self, ui: &mut egui::Ui, rel: &update::UpdateInfo, err: &str) {
        let mut dismiss = false;
        ui.horizontal_wrapped(|ui| {
            widgets::show_icon(ui, widgets::Icon::Cross, theme::BAD, 13.0);
            ui.label(
                egui::RichText::new(format!("Ошибка обновления: {err}"))
                    .color(theme::BAD)
                    .size(11.5),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                dismiss = widgets::flat_btn(ui, None, "Скрыть", 11.5).clicked();
                if widgets::flat_btn(ui, None, "Открыть релиз", 11.5).clicked() {
                    open_landing_url(rel);
                }
            });
        });
        if dismiss {
            self.auto_update_progress = None;
        }
    }

    fn record_gate_latency(&mut self) {
        let Some(ms) = self
            .gate
            .relay
            .as_ref()
            .and_then(|r| r.routes.first())
            .and_then(|row| row.latency_ms)
        else {
            return;
        };
        self.last_rtt = Some(ms);
        self.latency_history.push(ms);
        if self.latency_history.len() > 30 {
            self.latency_history.remove(0);
        }
    }
}

fn open_landing_url(rel: &update::UpdateInfo) {
    if let Some(url) = rel.landing_url() {
        crate::utils::open_url(url);
    }
}

fn probe_profile_addr(addr: String) -> (String, Result<u64, String>) {
    let t0 = std::time::Instant::now();
    let res = crate::upstream::parse_multiple(&addr).and_then(|list| {
        let Some(up) = list.first() else {
            return Err("пустой адрес".to_string());
        };
        let _sock = crate::upstream::open(
            up,
            "daily-cloudcode-pa.googleapis.com",
            443,
            std::time::Duration::from_secs(4),
        )?;
        Ok(t0.elapsed().as_millis() as u64)
    });
    (addr, res)
}

fn run_proxy_test(input: &str) -> Result<(u128, Option<String>), String> {
    let start = std::time::Instant::now();
    let proxies = crate::upstream::parse_multiple(input)?;
    if proxies.is_empty() {
        return Err("прокси не указан".to_string());
    }
    if proxies.len() == 1 {
        let up = &proxies[0];
        let _sock = crate::upstream::open(
            up,
            "daily-cloudcode-pa.googleapis.com",
            443,
            std::time::Duration::from_secs(6),
        )?;
        let rtt = start.elapsed().as_millis();
        let loc = crate::upstream::exit_info(up)
            .map(|(ip, country)| format!("{ip} ({country})"));
        crate::upstream::record_upstream_result(up, Ok((rtt as u64, loc.clone())));
        return Ok((rtt, loc));
    }
    // Multi-proxy race: test all nodes and select the fastest responsive one.
    let race = crate::upstream::race_all_upstreams(std::time::Duration::from_secs(4));
    let best = race
        .iter()
        .filter_map(|(up, res)| match res {
            Ok((rtt, loc)) => Some((*rtt, loc.clone(), up.display())),
            Err(_) => None,
        })
        .min_by_key(|(rtt, _, _)| *rtt);
    let Some((best_rtt, loc, display)) = best else {
        return Err("все указанные узлы прокси не ответили".to_string());
    };
    let loc_text = match loc {
        Some(l) => format!("{l} · лучший узел: {display}"),
        None => format!("лучший узел: {display}"),
    };
    Ok((best_rtt as u128, Some(loc_text)))
}

#[cfg(test)]
mod tests {
    use super::without_source_location;

    #[test]
    fn a_winit_error_loses_the_build_machine_path_and_keeps_what_happened() {
        assert_eq!(
            without_source_location(
                "os error at /cargo/registry/src/index.crates.io-1949cf8c6b5b557f/winit-0.30.13/src/platform_impl/linux/mod.rs:788: Failed to open connection to X server"
            ),
            "Failed to open connection to X server"
        );
        assert_eq!(without_source_location("no display"), "no display");
    }
}
