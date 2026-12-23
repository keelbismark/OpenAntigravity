//! Stable machine-readable diagnostic codes, owning layer, and remediation advice.
//!
//! One classification table guarantees every diagnostic row emitted in JSON or
//! replayed offline carries a stable `code`, `zone`, and actionable `advice`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagZone {
    Network,
    Environment,
    Setup,
}

impl DiagZone {
    pub fn as_str(&self) -> &'static str {
        match self {
            DiagZone::Network => "network",
            DiagZone::Environment => "environment",
            DiagZone::Setup => "setup",
        }
    }
}

pub fn classify(name: &str) -> (&'static str, DiagZone, Option<&'static str>) {
    match name {
        "Система" => ("os_environment", DiagZone::Environment, None),
        "Портативный режим" => ("portable_mode", DiagZone::Setup, None),
        "Конфликтующие записи в hosts" => (
            "hosts_foreign_pin",
            DiagZone::Environment,
            Some("Удалите сторонние записи для доменов Antigravity вне блока Open Antigravity"),
        ),
        "Активный TUN / VPN-интерфейс" => (
            "tun_route",
            DiagZone::Environment,
            Some("Если регион отклоняется, исключите Open Antigravity и домены Antigravity в split-tunnel VPN/TUN"),
        ),
        "Конфликт fake-ip (198.18.0.0/15)" => (
            "fake_ip_tun",
            DiagZone::Environment,
            Some("Исключите домены Antigravity из пула fake-ip (198.18.0.0/15) в клиенте TUN/Clash/Sing-box"),
        ),
        "Групповые политики NRPT (GPO)" => (
            "gpo_dns",
            DiagZone::Environment,
            Some("Групповая политика GPO NRPT перекрывает локальные правила DNS; проверьте исключения для доменов Antigravity"),
        ),
        "Системные прокси-переменные" => (
            "stale_proxy_env",
            DiagZone::Environment,
            Some("Удалите неработающие HTTP_PROXY/HTTPS_PROXY/ALL_PROXY из окружения или запустите указанный прокси"),
        ),
        "Сторонний прокси AG_LS_PROXY" => (
            "foreign_proxy_env",
            DiagZone::Environment,
            Some("Другой инструмент задаёт AG_LS_PROXY; оставьте только один способ маршрутизации"),
        ),
        "NRPT правила Windows" | "Пиннинг /etc/hosts (Linux)" => (
            "dns_rules",
            DiagZone::Environment,
            Some("Включите «Обход через DNS» или запустите восстановление правил"),
        ),
        "Апстрим-прокси" => (
            "upstream_proxy",
            DiagZone::Network,
            Some("Проверьте адрес, доступность и страну выхода настроенного прокси"),
        ),
        "DNS unblock-провайдеры" => (
            "dns_providers",
            DiagZone::Network,
            Some("Проверьте доступность сети или переключитесь на рабочий DNS/DoH-провайдер"),
        ),
        n if n.starts_with("Локальный прокси") || n.starts_with("Локальный сервис") => (
            "local_proxy",
            DiagZone::Setup,
            Some("Перезапустите фоновый релей или освободите занятый порт"),
        ),
        n if n.starts_with("Antigravity") || n.starts_with("Установка") => (
            "client_patch",
            DiagZone::Setup,
            Some("Выполните --patch или нажмите «Разблокировать IDE»"),
        ),
        _ => ("general_check", DiagZone::Environment, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_new_network_conflict_rows() {
        assert_eq!(classify("Конфликт fake-ip (198.18.0.0/15)").0, "fake_ip_tun");
        assert_eq!(classify("Активный TUN / VPN-интерфейс").1, DiagZone::Environment);
        assert_eq!(classify("Групповые политики NRPT (GPO)").0, "gpo_dns");
        assert_eq!(classify("Сторонний прокси AG_LS_PROXY").0, "foreign_proxy_env");
        assert_eq!(classify("Апстрим-прокси").1, DiagZone::Network);
        assert_eq!(classify("Локальный сервис").1, DiagZone::Setup);
    }
}
