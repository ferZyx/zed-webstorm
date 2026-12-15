---
name: serena-setup
description: "Serena в форке Zed: общий лаунчер, порты 9139/9141, имена MCP-серверов, rust-analyzer и его цена (cargo metadata, build-скрипты, target/), инварианты .serena/project.yml"
metadata:
  type: reference
---
# Serena в форке zed-webstorm

## Запуск

Общий лаунчер `.claude/mcp/start-shared-serena.sh` (копия лаунчера lombard-white с другими портами): один HTTP-процесс Serena на порт, каждая сессия поднимает лёгкий stdio-мост `mcp-remote`, через 30 минут без мостов Serena останавливается. Логи — `/tmp/shared-serena/<hash>/`.

| Клиент | Имя MCP-сервера | Порт | Контекст | Конфиг (локальный, не в git) | Шаблон (в git) |
|---|---|---|---|---|---|
| Claude Code | `zed-serena-mcp` | 9141 | `claude-code` | `.mcp.json` | `.mcp.json.example` |
| Codex | `zed_serena_mcp` | 9139 | `codex` | `.codex/config.toml` | `.codex/config.toml.example` |

Порты выбраны 15.12.2026 как свободные: на машине заняты 9121/9123 (lombard-white, VladiksLED), 9122 (sobes), 9124/9126 (invest), 9131/9133 (android-apps), 9135/9137 (tough-seasons). Новый проект — следующая свободная пара; проверять все `start-shared-serena.sh` в `~/Documents` и `lsof -iTCP -sTCP:LISTEN -P`.

`.claude/settings.json` запрещает `initial_instructions` и `onboarding` Serena (свои правила — в `AGENTS.zed-webstorm.md` и памятях) и выключает плагин `serena@claude-plugins-official`, чтобы не было второго инстанса.

## rust-analyzer: цена старта

- Единственный язык в `.serena/project.yml` — `rust`. Serena поднимает rust-analyzer из тулчейна (`rust-toolchain.toml` ставит компонент `rust-analyzer`).
- На первом старте rust-analyzer выполняет `cargo metadata` и build-скрипты / proc-macro всего workspace Zed (~250 крейтов): это частичная сборка — десятки минут, гигабайты в `target/` и в памяти. **Первый запуск Serena — по согласованию с пользователем**, как сборка. Свободного места на диске на 15.12.2026 около 50 ГБ.
- Пока rust-analyzer индексирует, символьные тулзы отвечают медленно или пусто: пустой `find_symbol` в первые минуты — не доказательство отсутствия символа, перепроверить `rg`.

## Инварианты `.serena/project.yml`

- `ignore_all_files_in_gitignore: true` — `target/` и прочее из `.gitignore` не индексируется; дополнительно в `ignored_paths` — `target/**`, `temp/**`, `.env*`, `**/PASSWORDS.md`.
- `initial_prompt` отправляет агента в `AGENTS.zed-webstorm.md` и индекс памятей.
- `.serena/.gitignore` исключает `cache`, `logs`, `project.local.yml` (локальные переопределения конфига).

Связанные: [[project-overview]], [[memory-writing-rules]].
