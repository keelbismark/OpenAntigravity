//! Command-line interface actions: headless batch operations for automation, scripts and CI/CD.

use std::env;
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use serde_json::json;

use crate::diag::{self, DiagStatus};
use crate::patch_binary;
use crate::utils::mask_path;

/// Returns true if the argument matches any headless CLI flag or subcommand.
pub fn is_cli_flag(arg: &str) -> bool {
    let clean = arg.trim_start_matches('-').to_ascii_lowercase();
    matches!(
        clean.as_str(),
        "status"
            | "patch"
            | "unpatch"
            | "revert"
            | "fix"
            | "repair"
            | "check"
            | "diagnose"
            | "diag"
            | "shortcut"
            | "create-shortcut"
            | "launch"
            | "autostart"
            | "wsl-proxy"
            | "help"
            | "h"
            | "?"
            | "about"
            | "license"
            | "licence"
            | "version"
            | "v"
            | "relay-status"
    )
}

/// Runs CLI dispatch. Returns `Some(exit_code)` if a CLI command was processed,
/// or `None` if the application should proceed to normal GUI/TUI mode.
pub fn dispatch(args: &[String]) -> Option<i32> {
    if args.len() <= 1 {
        return None;
    }

    let has_json = args.iter().any(|a| a.trim_start_matches('-').eq_ignore_ascii_case("json"));
    let has_live = args.iter().any(|a| a.trim_start_matches('-').eq_ignore_ascii_case("live"));
    let replay_path = flag_value(args, "replay");

    let cmd = args.iter().skip(1).find_map(|a| {
        let clean = a.trim_start_matches('-').to_ascii_lowercase();
        if clean == "json"
            || clean == "live"
            || clean == "replay"
            || replay_path.as_deref() == Some(a.as_str())
        {
            None
        } else if is_cli_flag(a) {
            Some(clean)
        } else {
            None
        }
    })?;

    match cmd.as_str() {
        "status" => Some(handle_status(has_json)),
        "patch" => Some(handle_patch()),
        "unpatch" | "revert" => Some(handle_unpatch()),
        "fix" | "repair" => Some(handle_fix()),
        "check" | "diagnose" | "diag" => match replay_path.as_deref() {
            Some(path) => Some(handle_replay(path)),
            None => Some(handle_check(has_json, has_live)),
        },
        "shortcut" | "create-shortcut" => Some(handle_shortcut()),
        "launch" => Some(handle_launch(args)),
        "autostart" => Some(handle_autostart(args)),
        "wsl-proxy" => Some(handle_wsl_proxy(args)),
        "help" | "h" | "?" => {
            crate::print_help();
            Some(0)
        }
        "about" | "license" | "licence" | "version" | "v" => {
            println!("{}", crate::canary::about_banner());
            Some(0)
        }
        _ => None,
    }
}

/// Discovers all Antigravity installations and applies unlocking patches.
pub fn handle_patch() -> i32 {
    println!("════════════════════════════════════════════════════════════════");
    println!("    Open Antigravity v{} — Пакетная разблокировка", crate::update::current_version());
    println!("════════════════════════════════════════════════════════════════\n");

    let installs = crate::find_all_installs();
    if installs.is_empty() {
        eprintln!("[FAIL] Не найдено установленных копий Antigravity (IDE / CLI / Desktop).");
        eprintln!("       Укажите путь к установке вручную или установите Antigravity.");
        return 1;
    }

    let mut has_failure = false;
    let mut patched_count = 0usize;

    for inst in &installs {
        let label = crate::install_label(inst);
        let masked = mask_path(&inst.display().to_string());
        println!("▶ Обработка: {} ({})", label, masked);

        match crate::process_install(inst) {
            Ok(outcome) => {
                patched_count += 1;
                println!(
                    "  [OK]   {}: успешно (бинарников: {}, прокси: {})",
                    outcome.label, outcome.summary.ok, outcome.summary.proxy_var
                );
                for warn in outcome.warnings {
                    println!("         [WARN] {}", warn);
                }
            }
            Err(e) => {
                has_failure = true;
                eprintln!("  [FAIL] {}: ошибка — {}", label, e);
                if e.contains("locked") || e.contains("отказано в доступе") {
                    eprintln!("         Подсказка: закройте работающие процессы Antigravity и повторите запуск.");
                }
            }
        }
    }

    println!("\n▶ Сетевая маршрутизация (DNS)");
    match crate::dns::setup_dns_nrpt() {
        Ok(_) => println!("  [OK]   Правила перенаправления доменов Google активны."),
        Err(e) => {
            println!("  [WARN] Настройка DNS-маршрутизации: {}", e);
        }
    }

    println!("\n════════════════════════════════════════════════════════════════");
    if has_failure {
        eprintln!("  ИТОГ: Разблокировка завершена с ошибками (пропатчено: {}/{})", patched_count, installs.len());
        1
    } else {
        println!("  ИТОГ: Все найденные копии ({}) успешно разблокированы.", patched_count);
        0
    }
}

/// Restores pristine original binaries and configuration from backups.
pub fn handle_unpatch() -> i32 {
    println!("════════════════════════════════════════════════════════════════");
    println!("    Open Antigravity v{} — Откат изменений (Unpatch)", crate::update::current_version());
    println!("════════════════════════════════════════════════════════════════\n");

    let installs = crate::find_all_installs();
    if installs.is_empty() {
        println!("Установленных копий Antigravity не обнаружено. Очистка глобальных настроек...");
    }

    for inst in &installs {
        let label = crate::install_label(inst);
        let masked = mask_path(&inst.display().to_string());
        println!("▶ Откат: {} ({})", label, masked);

        let mut reverted_files = 0usize;
        for (bin_label, res) in patch_binary::unpatch_all_binaries(inst) {
            match res {
                Ok(0) => {}
                Ok(n) => {
                    reverted_files += n;
                    println!("  [OK]   {}: восстановлен оригинал", bin_label);
                }
                Err(e) => eprintln!("  [WARN] {}: {}", bin_label, e),
            }
        }

        for (ide_label, res) in crate::patcher::ide::unpatch_ide_js(inst) {
            match res {
                Ok(true) => {
                    reverted_files += 1;
                    println!("  [OK]   {}: восстановлен из бэкапа", ide_label);
                }
                Ok(false) => println!("  [INFO] {}: бэкапа нет, маркер снят", ide_label),
                Err(e) => eprintln!("  [WARN] {}: {}", ide_label, e),
            }
        }

        let _ = crate::restore_pristine_asar(&inst.join("resources"));
        let _ = crate::endpoint::remove_ide(inst);
        println!("         Восстановлено компонентов: {}", reverted_files);
    }

    println!("\n▶ Снятие DNS-правил и переменных окружения");
    let _ = crate::endpoint::remove_cli();
    crate::dns::remove_dns_nrpt();
    println!("  [OK]   Правила DNS сняты, переменные окружения очищены.");

    println!("\n════════════════════════════════════════════════════════════════");
    println!("  ИТОГ: Исходное состояние компонентов успешно восстановлено.");
    0
}

/// Inspects and displays system readiness and patch status.
pub fn handle_status(json: bool) -> i32 {
    let installs = crate::discover_installs_fast();
    let dns_on = crate::dns::is_nrpt_applied();
    let proxy_port = crate::proxy::port();
    let proxy_addr = SocketAddr::from(([127, 0, 0, 1], proxy_port));
    let proxy_active = TcpStream::connect_timeout(&proxy_addr, Duration::from_millis(60)).is_ok();
    let service_active = crate::platform::service::is_running();

    let mut install_entries = Vec::new();
    let mut all_patched = !installs.is_empty();

    for inst in &installs {
        let label = crate::install_label(inst);
        let state = patch_binary::inspect_install(inst);
        let fully_patched = state.fully_patched();
        let partially_patched = state.partially_patched();

        if !fully_patched {
            all_patched = false;
        }

        install_entries.push((label, inst.clone(), fully_patched, partially_patched));
    }

    let ready = all_patched && dns_on;

    if json {
        let installs_json: Vec<serde_json::Value> = install_entries
            .iter()
            .map(|(label, path, fully, partial)| {
                json!({
                    "name": label,
                    "path": path.to_string_lossy(),
                    "fully_patched": fully,
                    "partially_patched": partial,
                })
            })
            .collect();

        let autostart_on = crate::platform::autostart::is_enabled();
        let autostart_admin = crate::platform::autostart::is_admin_enabled();
        let settings = crate::settings::Settings::load();

        let output = json!({
            "version": crate::update::current_version(),
            "platform": env::consts::OS,
            "architecture": env::consts::ARCH,
            "ready": ready,
            "dns_routing": dns_on,
            "local_proxy": {
                "port": proxy_port,
                "active": proxy_active,
            },
            "background_service": service_active,
            "autostart": {
                "enabled": autostart_on,
                "admin": autostart_admin,
            },
            "auto_launch": settings.auto_launch.label(),
            "installs": installs_json,
        });

        println!("{}", serde_json::to_string_pretty(&output).unwrap_or_else(|_| "{}".into()));
    } else {
        println!("════════════════════════════════════════════════════════════════");
        println!("    Open Antigravity v{} — Статус готовности", crate::update::current_version());
        println!("════════════════════════════════════════════════════════════════\n");

        println!("▶ Компоненты Antigravity");
        if install_entries.is_empty() {
            println!("  [WARN] Установки не найдены (запустите Antigravity или укажите путь)");
        } else {
            for (label, path, fully, partial) in &install_entries {
                let badge = if *fully {
                    "[OK]  "
                } else if *partial {
                    "[WARN]"
                } else {
                    "[FAIL]"
                };
                let status_str = if *fully {
                    "разблокирован"
                } else if *partial {
                    "частично пропатчен (требуется повтор)"
                } else {
                    "не разблокирован (требуется --patch)"
                };
                println!("  {} {}: {} ({})", badge, label, status_str, mask_path(&path.display().to_string()));
            }
        }

        println!("\n▶ Сетевая подсистема");
        let dns_badge = if dns_on { "[OK]  " } else { "[WARN]" };
        println!("  {} DNS-маршрутизация: {}", dns_badge, if dns_on { "активна" } else { "не активна (требуется --fix)" });

        let proxy_badge = if proxy_active { "[OK]  " } else { "[INFO]" };
        println!(
            "  {} Локальный прокси: порт {} ({})",
            proxy_badge,
            proxy_port,
            if proxy_active { "слушает входящие подключения" } else { "остановлен" }
        );

        let service_badge = if service_active { "[OK]  " } else { "[INFO]" };
        println!("  {} Фоновый релей: {}", service_badge, if service_active { "активен" } else { "остановлен" });

        println!("\n▶ Автозапуск и интеграция");
        let autostart_on = crate::platform::autostart::is_enabled();
        let autostart_admin = crate::platform::autostart::is_admin_enabled();
        let autostart_str = if autostart_on {
            if autostart_admin {
                "включён (от имени администратора, Планировщик Highest)"
            } else {
                "включён (обычный режим пользователя, HKCU Run)"
            }
        } else {
            "выключен"
        };
        let autostart_badge = if autostart_on { "[OK]  " } else { "[INFO]" };
        println!("  {} Автозапуск с системой: {}", autostart_badge, autostart_str);

        let settings = crate::settings::Settings::load();
        println!("  [INFO] Автозапуск Antigravity при старте: {}", settings.auto_launch.label());

        println!("\n════════════════════════════════════════════════════════════════");
        if ready {
            println!("  ИТОГ: Система готова к работе. Antigravity доступен.");
        } else {
            println!("  ИТОГ: Требуется настройка. Запустите: open_antigravity --patch");
        }
    }

    if ready { 0 } else { 1 }
}

/// Runs self-test diagnostics and automatically executes remediation actions for issues.
pub fn handle_fix() -> i32 {
    println!("════════════════════════════════════════════════════════════════");
    println!("    Open Antigravity v{} — Автоматическое исправление", crate::update::current_version());
    println!("════════════════════════════════════════════════════════════════\n");

    println!("Выполняется диагностика системы...");
    let report = diag::run_diagnostics();

    let mut actions: Vec<(String, diag::AutoFixAction)> = Vec::new();
    for item in &report.items {
        if let Some(fix) = item.fix {
            actions.push((item.name.clone(), fix));
        }
    }

    if actions.is_empty() {
        println!("\n[OK] Замечаний не обнаружено. Все компоненты системы работают штатно.");
        return 0;
    }

    println!("\nОбнаружено проблем, требующих исправления: {}", actions.len());
    let mut failed = false;

    for (name, action) in actions {
        println!("▶ Исправление для «{}»: {}...", name, action.label());
        match diag::execute_fix(action) {
            Ok(msg) => println!("  [OK]   {}", msg),
            Err(e) => {
                failed = true;
                eprintln!("  [FAIL] {}", e);
            }
        }
    }

    println!("\n════════════════════════════════════════════════════════════════");
    if failed {
        eprintln!("  ИТОГ: Часть исправлений завершилась с ошибкой. Проверьте права администратора.");
        1
    } else {
        println!("  ИТОГ: Все исправления успешно применены.");
        0
    }
}

fn flag_value(args: &[String], name: &str) -> Option<String> {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg.trim_start_matches('-').eq_ignore_ascii_case(name) {
            return iter.next().cloned();
        }
    }
    None
}

/// Replays a saved diagnostic JSON report offline with no network probes.
pub fn handle_replay(path: &str) -> i32 {
    let text = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(e) => {
            eprintln!("[FAIL] Не удалось прочитать отчёт {path}: {e}");
            return 2;
        }
    };
    match diag::replay_json(&text, true) {
        Ok((rendered, status)) => {
            println!("{rendered}");
            if status == DiagStatus::Fail { 1 } else { 0 }
        }
        Err(e) => {
            eprintln!("[FAIL] {e}");
            2
        }
    }
}

/// Manages Antigravity-only `OAG_GATEWAY` proxy configuration inside WSL2.
pub fn handle_wsl_proxy(args: &[String]) -> i32 {
    let action = args
        .iter()
        .skip(2)
        .find(|a| !a.starts_with('-'))
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "status".to_owned());
    if !crate::platform::wsl_proxy::is_valid_action(&action) {
        eprintln!("[FAIL] Неизвестное действие: {action} (доступно: install | remove | status)");
        return 2;
    }
    let url = format!("http://127.0.0.1:{}", crate::proxy::port());
    match crate::platform::wsl_proxy::run_action(&action, &url) {
        Ok(rows) => {
            for (distro, msg) in rows {
                println!("  WSL {distro}: {msg}");
            }
            0
        }
        Err(e) => {
            eprintln!("[FAIL] {e}");
            1
        }
    }
}

/// Runs diagnostics and prints formatted report or JSON. When `live` is set,
/// also runs a real `agy models` request through the local proxy.
pub fn handle_check(json: bool, live: bool) -> i32 {
    let report = diag::run_diagnostics();
    let foreign_pins = crate::network::hosts::foreign_pins();
    let live_report = if live {
        let url = format!("http://127.0.0.1:{}", crate::proxy::port());
        Some(crate::core::live_check::probe_agy_models(&url))
    } else {
        None
    };

    if json {
        let mut value: serde_json::Value =
            serde_json::from_str(&report.to_json()).unwrap_or_else(|_| json!({}));
        if let Some(obj) = value.as_object_mut() {
            obj.insert("foreign_hosts_pins".to_owned(), json!(foreign_pins));
            if let Some(ref lr) = live_report {
                obj.insert("live_check".to_owned(), json!(lr));
            }
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| report.to_json())
        );
    } else {
        println!("{}", report.to_string_formatted(true));
        if !foreign_pins.is_empty() {
            println!(
                "  [WARN] Сторонние записи в hosts для доменов Antigravity: {}",
                foreign_pins.join(", ")
            );
        }
        if let Some(ref lr) = live_report {
            if lr.ok {
                println!("  [OK]   Живая проверка agy models: {}", lr.detail);
            } else {
                let kind = lr
                    .failure
                    .map_or("other", crate::core::live_check::FailureKind::label);
                println!("  [FAIL] Живая проверка agy models ({kind}): {}", lr.detail);
            }
        }
    }

    let live_failed = live_report.is_some_and(|lr| !lr.ok);
    if report.overall_status() == DiagStatus::Fail || live_failed {
        1
    } else {
        0
    }
}

/// Creates desktop and menu application shortcuts.
pub fn handle_shortcut() -> i32 {
    match crate::shortcut::create_shortcuts() {
        Ok(msg) => {
            println!("{}", msg);
            0
        }
        Err(err) => {
            eprintln!("Ошибка создания ярлыков: {}", err);
            1
        }
    }
}

/// Launches chosen Antigravity component.
pub fn handle_launch(args: &[String]) -> i32 {
    let target_arg = args.iter().skip(2).find(|a| !a.starts_with('-')).map(|s| s.to_lowercase());
    let auto_target = match target_arg.as_deref() {
        Some("ide") => crate::platform::launcher::AutoLaunchTarget::Ide,
        Some("cli") | Some("agy") => crate::platform::launcher::AutoLaunchTarget::Cli,
        Some("antigravity") | Some("desktop") | Some("2.0") => crate::platform::launcher::AutoLaunchTarget::Antigravity,
        _ => crate::platform::launcher::AutoLaunchTarget::Any,
    };

    println!("▶ Запуск компонента: {}", auto_target.label());
    let manual_paths = crate::settings::Settings::load().manual_paths;
    match crate::platform::launcher::launch_target(auto_target, &manual_paths) {
        Ok(msg) => {
            println!("  [OK] {}", msg);
            0
        }
        Err(err) => {
            eprintln!("  [FAIL] {}", err);
            1
        }
    }
}

/// Configures autostart on system boot (with or without administrator privileges).
pub fn handle_autostart(args: &[String]) -> i32 {
    let mode = args.iter().skip(2).find(|a| !a.starts_with('-')).map(|s| s.to_lowercase());
    let as_admin = args.iter().any(|a| a.trim_start_matches('-').eq_ignore_ascii_case("admin"))
        || mode.as_deref() == Some("admin");

    match mode.as_deref() {
        Some("off") | Some("disable") => {
            println!("▶ Отключение автозапуска...");
            match crate::platform::autostart::set_enabled(false) {
                Ok(()) => {
                    println!("  [OK] Автозапуск успешно отключён");
                    0
                }
                Err(err) => {
                    eprintln!("  [FAIL] Ошибка отключения автозапуска: {err}");
                    1
                }
            }
        }
        _ => {
            let admin_str = if as_admin { "от имени администратора" } else { "в обычном режиме" };
            println!("▶ Включение автозапуска ({})...", admin_str);
            match crate::platform::autostart::set_enabled_with_admin(true, as_admin) {
                Ok(()) => {
                    println!("  [OK] Автозапуск успешно настроен ({})", admin_str);
                    0
                }
                Err(err) => {
                    eprintln!("  [FAIL] Ошибка настройки автозапуска: {err}");
                    1
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_cli_flag() {
        assert!(is_cli_flag("--status"));
        assert!(is_cli_flag("status"));
        assert!(is_cli_flag("--patch"));
        assert!(is_cli_flag("--launch"));
        assert!(is_cli_flag("--autostart"));
        // --relay-status prints a report from a windows-subsystem binary; it
        // must attach the parent console like the other printing flags or its
        // output goes nowhere (found live on v1.6.2).
        assert!(is_cli_flag("--relay-status"));
        assert!(!is_cli_flag("--json"));
        assert!(!is_cli_flag("--unknown"));
    }

    #[test]
    fn test_dispatch_empty_returns_none() {
        let args = vec!["open_antigravity".to_string()];
        assert_eq!(dispatch(&args), None);
    }

    #[test]
    fn test_dispatch_help_flag() {
        let args = vec!["open_antigravity".to_string(), "--help".to_string()];
        assert_eq!(dispatch(&args), Some(0));
    }

    #[test]
    fn test_dispatch_version_flag() {
        let args = vec!["open_antigravity".to_string(), "-v".to_string()];
        assert_eq!(dispatch(&args), Some(0));
    }

    #[test]
    fn test_dispatch_unknown_flag_returns_none() {
        let args = vec!["open_antigravity".to_string(), "--unknown-flag-xyz".to_string()];
        assert_eq!(dispatch(&args), None);
    }

    #[test]
    fn replays_saved_diag_json_and_validates_wsl_proxy_flag() {
        assert!(is_cli_flag("--wsl-proxy"));
        assert!(!is_cli_flag("--exec"));
        let args = vec![
            "open_antigravity".into(),
            "--check".into(),
            "--replay".into(),
            "report.json".into(),
        ];
        assert_eq!(flag_value(&args, "replay").as_deref(), Some("report.json"));
        let sample = r#"{
            "timestamp": "2026-12-23T12:00:00Z",
            "items": [{
                "category": "DNS-обход",
                "name": "Конфликт fake-ip (198.18.0.0/15)",
                "status": "warn",
                "summary": "Обнаружен fake-ip",
                "details": ["198.18.0.1"]
            }]
        }"#;
        let (rendered, status) = diag::replay_json(sample, false).expect("valid report");
        assert_eq!(status, DiagStatus::Warn);
        assert!(rendered.contains("198.18.0.1"));
        assert!(rendered.contains("Совет:"));
        assert!(diag::replay_json("{}", false).is_err());
    }
}
