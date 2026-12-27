---
name: build-and-install
description: "Сколько идёт сборка форка с нуля и сколько места занимает target/; как установить релизный бинарник в Zed WebStorm.app без bundle-mac"
metadata:
  type: reference
---
# Сборка и установка форка

## Время с нуля

Замер 27.12.2026, Mac mini M4, 24 ГБ, пустой `target/`, зависимости уже скачаны в `~/.cargo`:

| Команда | Время | `target/` |
|---|---|---|
| `cargo test -p project_panel --lib` (debug, часть крейтов) | 3 мин 9 с | 9,9 ГБ |
| `cargo build --release -p zed` (релизного кэша нет) | 13 мин 49 с | ещё около 16 ГБ, вместе 26 ГБ |

Полная отладочная сборка (`cargo run`) не замерялась.

`cargo` может не быть в PATH: он лежит в `/opt/homebrew/opt/rustup/bin`.

## Установка

Приложение — `~/Applications/Zed WebStorm.app`, собрано вручную, без `script/bundle-mac`: внутри бинарник `Contents/MacOS/zed`, две иконки и свой `Info.plist`.

- Готовить копию бандла в `./temp/`: заменить бинарник, внести в `Info.plist` ключ `CFBundleDocumentTypes` из `crates/zed/resources/info/DocumentTypes.plist`, подписать `codesign --force --sign -`, затем подменить бандл целиком через `mv`. Запущенный Zed закрывать не нужно, новая версия включится после перезапуска.
- После подмены обновить регистрацию: `lsregister -f <app>`. Старую копию не держать с расширением `.app`: у неё тот же bundle id, и macOS может открыть её.
- Bundle id `dev.zed.ZedWebStorm` не менять: на него назначены типы файлов.

Очистка `target/` после работы — `AGENTS.zed-webstorm.md`, раздел «Сборка и запуск». Связанные: [[fork-planned-changes]].
