---
name: project-overview
description: "Что такое форк zed-webstorm: цель (Zed, который выглядит и ведёт себя как WebStorm), remotes, база на стабильном теге upstream, кто пишет код"
metadata:
  type: project
---
# Форк zed-webstorm

Приватный форк редактора Zed: `origin` = `ferZyx/zed-webstorm` (GitHub, приватный), `upstream` = `zed-industries/zed`. Ветка `main` = стабильный тег upstream + небольшой набор наших коммитов поверх. Базовый тег и процесс переноса — [[upstream-rebase-process]].

## Цель

Zed, который выглядит и ведёт себя как WebStorm (JetBrains):

- тема Dark Purple;
- раскладка клавиш JetBrains (`"base_keymap": "JetBrains"`, файл `assets/keymaps/macos/jetbrains.json`);
- интерфейс git как в JetBrains (цвета статусов файлов, панель коммита);
- левая вертикальная полоска кнопок панелей (tool window stripe);
- выпадающий список run-конфигураций с кнопкой ▶ в заголовке окна.

Полный список правок и их статус — [[fork-planned-changes]].

## Инварианты

- **Пользователь сам код не пишет, код пишут агенты.** Результат объяснять через то, что видно в интерфейсе; сборки и запуск — только по его слову.
- **Каждое место правки upstream-кода помечено `[zed-webstorm]`** (`// [zed-webstorm] …` или `/// [zed-webstorm] …`). Поиск всех правок: `git grep -n '\[zed-webstorm\]'`. Без маркера правка теряется при rebase.
- **Новый код — в новых файлах**, в upstream-файлах только точки подключения: чем меньше дифф в upstream-файлах, тем дешевле перенос на новый тег.
- **Upstream-часть `AGENTS.md` не редактируется.** Правила форка — в `AGENTS.zed-webstorm.md`; в `AGENTS.md` только блок-ссылка в начале. `CLAUDE.md`, `GEMINI.md`, `QWEN.md` — симлинки на `AGENTS.md`.

Связанные: [[fork-planned-changes]], [[upstream-rebase-process]], [[serena-setup]], [[memory-writing-rules]].
