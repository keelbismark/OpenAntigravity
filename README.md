<p>
  <img src="assets/readme-cover.svg" width="100%" alt="Open Antigravity — Windows, Linux, SteamOS">
</p>

**Google Antigravity через собственный прокси.** Портативная утилита на Rust для IDE и CLI: направляет запросы к моделям через локальный шлюз, оставляя остальной трафик системы на прямом соединении.

**[Скачать последнюю версию →](https://github.com/keelbismark/OpenAntigravity/releases/latest)** &nbsp; [Сайт проекта](https://keelbismark.github.io/OpenAntigravity/) · [Свой прокси](PROXY_SETUP.md) · [MIT](LICENSE)

Windows · Linux · Steam Deck / SteamOS · GUI / TUI / CLI

Редактор устанавливается отдельно: [скачать Google Antigravity](https://antigravity.google/download).

## Начать работу

1. Установите Google Antigravity и скачайте сборку Open Antigravity для своей системы.
2. Запустите утилиту и нажмите **«Подключить Antigravity»**.
3. На вкладке **«Прокси»** укажите свой сервер. Настройка сервера описана в [руководстве](PROXY_SETUP.md).
4. Откройте Antigravity и войдите в Google-аккаунт.

## Как устроено подключение

Локальный шлюз обслуживает запросы к моделям Google. Браузер, git и другие приложения сохраняют прямое подключение:

<p>
  <img src="assets/architecture.svg" width="100%" alt="Запросы Antigravity к моделям идут через локальный шлюз и прокси; остальные приложения подключаются напрямую.">
</p>

## В повседневной работе

- **Выбор узла по задержке.** Multi-Proxy Racing сравнивает доступные прокси и выбирает самый быстрый.
- **Терминал с готовым окружением.** Экспорт `HTTP_PROXY` для PowerShell, CMD и Bash и запуск настроенной консоли.
- **Диагностика под рукой.** Пинг в реальном времени и инспектор активности Language Server.
- **Восстановление после обновлений.** Watchdog следит за патчем редактора.
- **Настройки рядом с приложением.** Папка `data/` переносится вместе с бинарником.
- **Несколько способов запуска.** Windows, Linux, Steam Deck и терминальный TUI для SSH.

## Загрузка

| Система | Варианты |
| :--- | :--- |
| Windows | [Установщик `.exe` или портативный `.zip`](https://github.com/keelbismark/OpenAntigravity/releases/latest) |
| Linux / Steam Deck | [AppImage](https://github.com/keelbismark/OpenAntigravity/releases/latest/download/OpenAntigravity-x86_64.AppImage) или [архив `.tar.gz`](https://github.com/keelbismark/OpenAntigravity/releases/latest) |

Для AppImage разрешите запуск файла: `chmod +x *.AppImage`.

### TUI в 1 команду

```bash
# Linux & Steam Deck
curl -fsSL https://raw.githubusercontent.com/keelbismark/OpenAntigravity/main/tui.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/keelbismark/OpenAntigravity/main/tui.ps1 | iex
```

---

## CLI и автоматизация

Утилита поддерживает полноценное управление через терминал без открытия GUI:

```bash
# Проверка готовности системы и статуса разблокировки (JSON для скриптов)
open_antigravity --status --json

# Пакетная разблокировка всех обнаруженных копий Antigravity (IDE, CLI, Desktop)
open_antigravity --patch

# Откат изменений и возврат к оригинальным бинарникам из бэкапов
open_antigravity --unpatch

# Диагностика и автоисправление выявленных сетевых неполадок
open_antigravity --fix

# Комплексный селф-тест в формате JSON
open_antigravity --check --json
```

---

## Сборка из исходников

Требуется Rust (MSRV ≥ 1.95):

```bash
git clone https://github.com/keelbismark/OpenAntigravity.git
cd OpenAntigravity
cargo build --release
```

Для сборки портативного дистрибутива используйте `build.cmd` (Windows) или `bash build.sh` (Linux).

---

## Лицензия

Распространяется под свободной лицензией [MIT](LICENSE). Не аффилирован с Google LLC.

---

[Настройка прокси](PROXY_SETUP.md) · [Планы развития](ROADMAP.md) · [Разбор релизов v1.5.1–v1.5.9](docs/POSTMORTEM.md)

<sub>Open Antigravity · проект <a href="https://github.com/keelbismark">KeelBismarck</a></sub>
