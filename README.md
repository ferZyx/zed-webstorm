<!-- [zed-webstorm] Блок форка. При rebase сохранять как есть; всё ниже — README upstream без изменений. -->
# Zed WebStorm — форк Zed с интерфейсом как в WebStorm

> A fork of [Zed](https://github.com/zed-industries/zed) that looks and behaves like JetBrains WebStorm (New UI, Dark Purple), with a JetBrains-style Git workflow. Unofficial, not affiliated with Zed Industries or JetBrains.

Быстрый нативный редактор на Rust (≈250 МБ ОЗУ против гигабайт у IntelliJ-платформы), но с привычным интерфейсом WebStorm.

## Что изменено относительно Zed

- **Боковые полоски кнопок панелей**, как в JetBrains: слева сверху Project и Commit, слева снизу Terminal и Git, справа — правые панели.
- **Project**: шапка с кнопками «Select Opened File» (прицел), Expand All, Collapse All.
- **Commit**: только текущие изменения (без History), дерево по папкам, клик по файлу — side-by-side дифф, двойной клик — постоянная вкладка; Refresh, Rollback.
- **Дифф** (текущие изменения и коммиты из лога): ↑/↓ по изменениям (F7/⇧F7, на последнем — переход к следующему файлу), ✎ Jump to Source — рабочий файл на той же строке (F4/⌘↓), ←/→ по файлам (⌃⇧←/⌃⇧→), счётчик «N differences».
- **Git (нижняя панель, ⌘9)**: дерево веток (HEAD / Local / Remote, поиск), граф коммитов, файлы и детали коммита.
- **Ветки в заголовке**: стрелки входящих (синяя) и исходящих (зелёная) коммитов; попап веток с Update Project, Commit, Push, New Branch и меню ветки (Checkout, Compare, Merge into Current, Rebase onto, Rename, Delete).
- **Run-конфигурации** в заголовке: список задач из `.zed/tasks.json` и кнопка ▶.
- Неотслеживаемые файлы — оранжевые, как Unversioned в JetBrains.
- AI-функции Zed выключены по умолчанию (`disable_ai`).

План и статус — [`PLAN.zed-webstorm.md`](./PLAN.zed-webstorm.md). Правила для агентов, которые пишут код форка, — [`AGENTS.zed-webstorm.md`](./AGENTS.zed-webstorm.md).

## Сборка (macOS)

```bash
xcodebuild -downloadComponent MetalToolchain   # если ещё нет
cargo build --release -p zed                   # первая сборка ~15 мин, target/ ~15–25 ГБ
```

Бинарник — `target/release/zed`. Рекомендуемые пользовательские настройки (тема Dark Purple, раскладка JetBrains, хоткеи диффа и панелей) — [`zed-webstorm/settings.json`](./zed-webstorm/settings.json) и [`zed-webstorm/keymap.json`](./zed-webstorm/keymap.json): скопировать в `~/.config/zed/`.

## Обновление на новую версию Zed

Наши правки — небольшой набор коммитов поверх стабильного тега upstream, места правок помечены `[zed-webstorm]`. Перенос — скилл `.claude/skills/zed-webstorm-rebase`.

Лицензии — как у Zed (GPL-3.0 для редактора, Apache-2.0 для GPUI), см. ниже.

<!-- [zed-webstorm] Конец блока форка. -->

---

# Zed

[![Zed](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/zed-industries/zed/main/assets/badge/v0.json)](https://zed.dev)
[![CI](https://github.com/zed-industries/zed/actions/workflows/run_tests.yml/badge.svg)](https://github.com/zed-industries/zed/actions/workflows/run_tests.yml)

Welcome to Zed, a high-performance, multiplayer code editor from the creators of [Atom](https://github.com/atom/atom) and [Tree-sitter](https://github.com/tree-sitter/tree-sitter).

---

### Installation

On macOS, Linux, and Windows you can [download Zed directly](https://zed.dev/download) or install Zed via your local package manager ([macOS](https://zed.dev/docs/installation#macos)/[Linux](https://zed.dev/docs/linux#installing-via-a-package-manager)/[Windows](https://zed.dev/docs/windows#package-managers)).

Other platforms are not yet available:

- Web ([tracking discussion](https://github.com/zed-industries/zed/discussions/26195))

### Developing Zed

- [Building Zed for macOS](./docs/src/development/macos.md)
- [Building Zed for Linux](./docs/src/development/linux.md)
- [Building Zed for Windows](./docs/src/development/windows.md)

### Contributing

See [CONTRIBUTING.md](./CONTRIBUTING.md) for ways you can contribute to Zed.

Also... we're hiring! Check out our [jobs](https://zed.dev/jobs) page for open roles.

### Licensing

Zed source code is licensed primarily under GPL-3.0-or-later, with Apache-2.0 components where marked.

License information for third party dependencies must be correctly provided for CI to pass.

We use [`cargo-about`](https://github.com/EmbarkStudios/cargo-about) to automatically comply with open source licenses. If CI is failing, check the following:

- Is it showing a `no license specified` error for a crate you've created? If so, add `publish = false` under `[package]` in your crate's Cargo.toml.
- Is the error `failed to satisfy license requirements` for a dependency? If so, first determine what license the project has and whether this system is sufficient to comply with this license's requirements. If you're unsure, ask a lawyer. Once you've verified that this system is acceptable add the license's SPDX identifier to the `accepted` array in `script/licenses/zed-licenses.toml`.
- Is `cargo-about` unable to find the license for a dependency? If so, add a clarification field at the end of `script/licenses/zed-licenses.toml`, as specified in the [cargo-about book](https://embarkstudios.github.io/cargo-about/cli/generate/config.html#crate-configuration).

## Sponsorship

Zed is developed by **Zed Industries, Inc.**, a for-profit company.

If you’d like to financially support the project, you can do so via GitHub Sponsors.
Sponsorships go directly to Zed Industries and are used as general company revenue.
There are no perks or entitlements associated with sponsorship.
