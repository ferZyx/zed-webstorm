---
name: fork-planned-changes
description: "Реестр правок форка zed-webstorm: что сделано и где код, что запланировано; правки в файлах без комментариев (чистый JSON) тоже здесь"
metadata:
  type: project
---
# Правки форка: реестр и план

Реестр всех наших правок поверх upstream. Сделанная правка = коммит в `<базовый тег>..main` + маркеры `[zed-webstorm]` в коде. Правка в файле, куда маркер не поставить (чистый JSON, бинарный ассет), записывается сюда с путём. При переносе на новый тег — сверять с этим списком ([[upstream-rebase-process]]).

## Сделано (состояние на 15.12.2026, база `v1.32.0`)

### Оранжевые неотслеживаемые файлы — коммит `feat(git): неотслеживаемые файлы оранжевым цветом…`

Как «Unversioned» в JetBrains. Новый вариант `Color::Untracked` в `crates/ui/src/styles/color.rs#Color`, цвет = `cx.theme().status().warning` (оранжевый в большинстве тем). Применяется в дереве проекта (`crates/project_panel/src/project_panel.rs`), git-панели (`crates/git_ui/src/git_panel.rs`, `crates/git_ui/src/git_ui.rs`), вкладках (`crates/editor/src/items.rs`) и заголовках файлов в диффе (`crates/editor/src/element/header.rs`).

- Инвариант: цвет берётся из темы, а не задан литералом — иначе сломается в светлых темах и в Dark Purple.
- Новый экран, где рисуется git-статус файла, должен тоже различать untracked → `Color::Untracked`.

### Боковые полоски кнопок панелей — коммит `feat(workspace): боковые полоски кнопок панелей…`

Как tool window stripes в JetBrains: слева сверху — кнопки левого дока, слева снизу — нижнего (терминал), справа — правого. Из строки состояния кнопки панелей убраны. Код: `crates/workspace/src/dock.rs#ToolWindowStripe`, вертикальный режим `crates/workspace/src/dock.rs#PanelButtons.new_vertical`, подключение в `crates/workspace/src/workspace.rs`.

### Run-конфигурации в заголовке — коммит `feat(title_bar): список run-конфигураций…`

Выпадающий список + кнопка ▶ на основе Zed tasks: конфигурации = пользовательские задачи из `.zed/tasks.json` проекта и глобального `tasks.json`; ▶ запускает выбранную, «All Tasks…» открывает модалку всех задач. Код целиком в `crates/tasks_ui/src/run_toolbar.rs#RunToolbar`, подключение — `crates/tasks_ui/src/tasks_ui.rs` и `crates/title_bar/src/title_bar.rs` (+ зависимость в `crates/title_bar/Cargo.toml`).

## Запланировано

- **Тема Dark Purple.** В `assets/themes/` её нет (там `ayu`, `gruvbox`, `one`). Варианты: встроенная тема-ассет (чистый JSON → путь записать сюда) или пользовательская тема/расширение без правки кода; выбрать с пользователем.
- **Раскладка JetBrains.** Раскладка уже есть в upstream (`assets/keymaps/macos/jetbrains.json`), включается настройкой `"base_keymap": "JetBrains"`; правка кода нужна, только если пользователь захочет её дефолтом или нужны недостающие сочетания.
- **Интерфейс git как в JetBrains** сверх цвета untracked: панель коммита, история, диффы — объём согласовать с пользователем (`crates/git_ui`).

Связанные: [[project-overview]], [[upstream-rebase-process]].
