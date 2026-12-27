---
name: fork-planned-changes
description: "Реестр правок форка zed-webstorm: что сделано и где код, что запланировано; правки в файлах без комментариев (чистый JSON) тоже здесь"
metadata:
  type: project
---
# Правки форка: реестр и план

Реестр всех наших правок поверх upstream. Сделанная правка = коммит в `<базовый тег>..main` + маркеры `[zed-webstorm]` в коде. Правка в файле, куда маркер не поставить (чистый JSON, бинарный ассет), записывается сюда с путём. При переносе на новый тег — сверять с этим списком ([[upstream-rebase-process]]).

## Сделано (состояние на 16.12.2026, база `v1.32.0`)

### Оранжевые неотслеживаемые файлы — коммит `feat(git): неотслеживаемые файлы оранжевым цветом…`

Как «Unversioned» в JetBrains. Новый вариант `Color::Untracked` в `crates/ui/src/styles/color.rs#Color`, цвет = `cx.theme().status().warning` (оранжевый в большинстве тем). Применяется в дереве проекта (`crates/project_panel/src/project_panel.rs`), git-панели (`crates/git_ui/src/git_panel.rs`, `crates/git_ui/src/git_ui.rs`), вкладках (`crates/editor/src/items.rs`) и заголовках файлов в диффе (`crates/editor/src/element/header.rs`).

- Инвариант: цвет берётся из темы, а не задан литералом — иначе сломается в светлых темах и в Dark Purple.
- Новый экран, где рисуется git-статус файла, должен тоже различать untracked → `Color::Untracked`.

### Боковые полоски кнопок панелей — коммит `feat(workspace): боковые полоски кнопок панелей…`

Как tool window stripes в JetBrains: слева сверху — кнопки левого дока, слева снизу — нижнего (терминал), справа — правого. Из строки состояния кнопки панелей убраны. Код: `crates/workspace/src/dock.rs#ToolWindowStripe`, вертикальный режим `crates/workspace/src/dock.rs#PanelButtons.new_vertical`, подключение в `crates/workspace/src/workspace.rs`.

### Run-конфигурации в заголовке — коммит `feat(title_bar): список run-конфигураций…`

Выпадающий список + кнопка ▶ на основе Zed tasks: конфигурации = пользовательские задачи из `.zed/tasks.json` проекта и глобального `tasks.json`; ▶ запускает выбранную, «All Tasks…» открывает модалку всех задач. Код целиком в `crates/tasks_ui/src/run_toolbar.rs#RunToolbar`, подключение — `crates/tasks_ui/src/tasks_ui.rs` и `crates/title_bar/src/title_bar.rs` (+ зависимость в `crates/title_bar/Cargo.toml`). Список собирается синхронно из всех видимых worktree через `Inventory::user_task_templates` (наш метод в `crates/project/src/task_inventory.rs`) и перечитывается при открытии меню; inventory при загрузке `.zed/tasks.json` не вызывает notify, поэтому есть периодический refresh первые 30 с и реакция на `project::Event::HideToast` «local-tasks-…». У пункта списка: клик — выбрать, ▶ справа или Alt-клик — запустить; запуск идёт через `schedule_task` с контекстом worktree задачи. Скрипты package.json (языковые задачи) в список не входят — они требуют открытого буфера.

### Git Log в нижней панели — коммит `feat(git_ui): панель Git Log в нижнем доке…`

Панель «Git» нижнего дока, как вкладка Log в WebStorm (⌘9 вешает оркестратор на `git_log_panel::ToggleFocus`). Кнопка — внизу левой полоски (иконка `GitBranch`, тултип «Git»). Слева дерево веток: поиск «Branch or tag», HEAD (Current Branch), Local, Remote (по remote и папкам по `/`); клик по ветке → `LogSource::Branch(ref_name)`, HEAD → `LogSource::Branch("HEAD")`, узел «All Branches» → `LogSource::All`; заголовки Local/Remote и папки (шеврон или клик) только сворачивают/разворачивают узел; шеврон ▸/▾ виден всегда (`always_show_disclosure_icon`, иначе ListItem прячет раскрытый шеврон до наведения). Справа встроен `GitGraph` (поиск, колонки, детали и файлы коммита). Панель деталей коммита как в WebStorm: сверху дерево файлов (свой скролл), снизу информация о коммите (свой скролл), между ними тянущийся разделитель (двойной клик — 60/40); раскладка в `crates/git_ui/src/git_graph_details.rs#render_commit_details_split` (состояние в keyed state окна), в `render_commit_detail_panel` только перестановка на `files_section`/`info_section`. Клик по файлу открывает CommitView всего коммита с `reveal_file` (не `file_filter`), чтобы ←/→ и F7 ходили по всем файлам; второй клик двойного клика игнорируется. Код целиком в `crates/git_ui/src/git_log_panel.rs#GitLogPanel`; в upstream: `crates/git_ui/src/git_graph.rs#GitGraph.set_log_source` (новый метод), `crates/git_ui/src/git_ui.rs` (mod + init), `crates/zed/src/zed.rs#initialize_panels`.

- Список веток берётся из снапшота `Repository.branch_list` (обновляется по `RepositoryEvent::BranchListChanged`), граф переключается по `GitStoreEvent::ActiveRepositoryChanged`.
- Позиция панели хранится только в памяти (без настройки), размер по умолчанию 300 px.

### Уведомление после Update Project — коммит `feat(git_ui): уведомление после Update Project…`

Успешный pull показывает вместо тоста upstream уведомление «Project updated: N files updated in M commits» (без строки файлов при rebase — «M commits pulled») с кнопками View Commits и Show Output (прежняя вкладка «Output from git pull»); если HEAD не сдвинулся — тост «All files are up-to-date». View Commits открывает панель Git Log с `LogSource::Range { from, to }` (= `git log from..to`). Ошибки pull — штатный `show_error_toast`. Код целиком в `crates/git_ui/src/pull_notification.rs`; в upstream: `crates/git_ui/src/git_panel.rs#GitPanel.pull` (HEAD до pull + вызов вместо `show_remote_output`), `LogSource::Range` в `crates/git/src/repository.rs`, ветки match в `git_store.rs#log_source_to_proto` и `git_graph.rs` (сериализация), аксессор `GitLogPanel.graph`, `mod` в `git_ui.rs`.

- В proto и в сохранённом состоянии графа `Range` пишется как `Branch("from..to")` — git понимает ревизию-диапазон так же, proto не тронут.
- Число коммитов берётся из кэша графа репозитория (`Repository::graph_data` + событие `GitGraphEvent::FullyLoaded`), ждём до 10 с, иначе текст без числа. Выделение в дереве веток панели при этом не меняется.

### Ветки в заголовке и попап веток — коммит `feat(git_ui): ветки как в WebStorm…`

Как VCS-виджет WebStorm. В заголовке после имени ветки — синяя ↓ (behind) и зелёная ↑ (ahead) с тултипом «N incoming / N outgoing commits»: `crates/title_bar/src/branch_sync_indicator.rs`, подключение в `crates/title_bar/src/title_bar.rs#render_worktree_and_branch`. Попап веток (`git::Branch`, клик по ветке в заголовке): под поиском действия Update Project… (`git::Pull`), Commit… (`git_panel::FocusEditor`), Push… (`git::Push`), New Branch…; у локальных веток стрелки ahead/behind + upstream серым + «›»; «›» или правый клик — подменю ветки (Checkout, New Branch from, Compare, Show Diff, Rebase, Merge, Rename, Delete; для текущей — New Branch from Current, Update, Push, Rename). Правый клик только открывает подменю: Picker по mouse-up правой кнопки зовёт confirm (= checkout), поэтому строка гасит этот mouse-up (`stop_secondary_mouse_up`). Заголовки Local Branches / Remote Branches сворачиваются кликом (шеврон), Enter по свёрнутому — развернуть; свёрнутый раздел — `Entry::CollapsedSection` в matches; состояние — static AtomicBool в памяти процесса (переживает переоткрытие попапа); при непустом запросе и фильтре Local/Remote всё развёрнуто. Раздела Recent в попапе нет. Код целиком в `crates/git_ui/src/branch_picker/webstorm.rs` (дочерний модуль, видит приватные поля делегата); в `crates/git_ui/src/branch_picker.rs` только точки подключения с маркерами. Git-слой: `GitRepository::merge_branch`/`rebase_onto` (`crates/git/src/repository.rs`, по умолчанию ошибка — Fake не тронут), `Repository::merge_branch`/`rebase_onto` (`crates/project/src/git_store.rs`, для remote-проектов ошибка, proto не тронут).

- Delete/Merge/Rebase — только после подтверждения, без force; ошибки git (конфликты) — штатный `show_error_toast`.
- «Compare with '<текущая>'» открывает вкладку сравнения веток (раздел ниже); «Show Diff with Working Tree» — панель сравнения с вершиной ветки (раздел «Show Diff with Working Tree» ниже). BranchDiff (merge-base) из подменю ветки больше не открывается.

### Сравнение веток (Compare with Current) — коммит `feat(git_ui): сравнение веток во вкладке как в WebStorm`

Вкладка «Compare: <ветка> and <текущая>» (иконка `GitBranch`): две половины по вертикали, каждая — встроенный `GitGraph` (поиск, колонки, панель деталей с файлами). Верхняя — `LogSource::Branch("<текущая>..<ветка>")` (диапазон отдаётся git как одна ревизия, полные `refs/…`, при detached HEAD — `HEAD`), нижняя — наоборот. Над списком жёлтая плашка ⚠ «Commits that exist in X but don't exist in Y», пустой список — «Y contains all commits from X». Открывается из подменю ветки попапа веток и действием `git::CompareBranches` (выбор ветки через `picker_prompt`, сравнение с текущей активного репозитория); повторное открытие той же пары активирует вкладку. Код целиком в `crates/git_ui/src/branch_compare_view.rs#BranchCompareView`; в upstream: `crates/git_ui/src/git_graph.rs#GitGraph.set_compare_decorations` (новый метод + поля `header_banner`, `empty_state_text`, 2 вставки в `render`), `git_ui.rs` (mod + init). Вкладка не сериализуется (после перезапуска не восстанавливается). Панель деталей появляется только после выбора коммита (заглушки «Select commit to view changes» нет).

### Show Diff with Working Tree — коммит `feat(git_ui): Show Diff with Working Tree как в WebStorm…`

Пункт «Show Diff with Working Tree» в подменю ветки (и действие `git::ShowDiffWithWorkingTree` в палитре — против ветки по умолчанию) открывает в левом доке панель «Changes Between <ветка> and Working Tree»: текст направления + ссылка «Swap branches», тулбар Refresh / Expand All / Collapse All, дерево файлов, отличающихся между рабочим каталогом и ВЕРШИНОЙ ветки, со счётчиками «N files» и git-цветами. Клик по файлу — вкладка «Changes: <файл>» (одна на панель, файл меняется на месте): слева версия ветки, справа рабочий файл (редактируется); при Swap — наоборот, обе стороны только чтение. Тулбар навигации — общий (`DiffViewHandle::WorkingTree`), ←/→ и повторное ↓ ходят по файлам панели в порядке дерева. Код: `crates/git_ui/src/working_tree_compare_panel.rs` (панель, список файлов), `crates/git_ui/src/working_tree_diff_view.rs` (вкладка); подключение — `git_ui.rs` (mod + init), `branch_picker/webstorm.rs` (`open_working_tree_compare`), `diff_navigation.rs`.

- Список = `git diff-tree <ветка> HEAD` (`DiffTreeType::Since`) + статус рабочего каталога относительно HEAD (`compute_entries`); git-слой и `DiffBase` не тронуты, работает и в remote-проектах. Неотслеживаемые файлы входят как Added.
- Панель добавляется в док лениво (`WorkingTreeComparePanel::deploy`), в `zed.rs` её нет; кнопка на полоске дока — только пока сравнение открыто (`icon()` = `None` без сравнения), крестик в шапке закрывает сравнение. `activation_priority` = 41.
- Swap: правая сторона — копия версии ветки в локальном read-only буфере, база диффа — текст рабочего файла на момент открытия (живые правки не отслеживаются).

### Навигация в диффах как в WebStorm — коммит `feat(git_ui): тулбар диффа как в WebStorm…`

Общий тулбар для solo diff (текущие изменения файла) и commit view (коммит из лога): слева ↑ Previous Difference, ↓ Next Difference, ✎ Jump to Source, ← / → файлы (видны, если файлов > 1), переключатель split/unified (`DiffStyleControls`); справа серый счётчик «N differences» (на месте счётчика — подсказка «Press again to go to the next file»). Действия `git::NextDifference`, `git::PreviousDifference`, `git::JumpToSource`, `git::NextDiffFile`, `git::PreviousDiffFile` (хоткеи F7/⇧F7/F4/⌃⇧→/⌃⇧← вешает оркестратор). Код целиком в `crates/git_ui/src/diff_navigation.rs` (`DiffNavigationToolbar` PrimaryLeft, `DiffDifferencesCounter` PrimaryRight, обработчики на `Workspace` по активной вкладке); в upstream: аксессоры в конце `solo_diff_view.rs` и перед `stash_matches_index` в `commit_view.rs`, из `SoloDiffStyleToolbar`/`SoloDiffGitToolbar` убраны дубли (↑↓, DiffStyleControls), `git_ui.rs` (mod + init), `zed.rs#initialize_pane` (2 тулбара).

- ↓ на последнем изменении: 1-е нажатие — тост + подсказка, 2-е (курсор не двигался) — следующий файл; по кругу не ходит. Состояние «взведено» — глобал `DiffNavigationHint`.
- Solo diff: соседний файл = соседний по пути в `Repository::cached_status` (фильтр по базе диффа, без удалённых и ignored); старая вкладка закрывается, если не dirty.
- Jump to Source: позиция курсора берётся с правой стороны; для коммита и staged строка пересчитывается `language::line_diff` (показанная версия ↔ рабочая копия).
- Split по умолчанию: уже обеспечен настройкой `diff_view_style: "split"` (commit view сам вызывает `split()`), правок не потребовалось.

### Цвета диффа как в WebStorm — коммит `feat(editor): синие изменённые блоки в side-by-side диффе…`

Цвета задаются `theme_overrides["Dark Purple"]` в `zed-webstorm/settings.json` (рекомендуемые настройки, пользователь копирует в свой settings.json): `editor.diff_hunk.added.background` #1E4723, `editor.diff_hunk.deleted.background` #474754, `modified.background` #135280, `version_control.word_added/word_deleted` #1F6FB0, `version_control.added/modified/deleted` #42A651/#3399FF/#BABAD9 (гуттер и полоса прокрутки). Отдельного ключа фона modified-строки в Zed нет: правка в `crates/editor/src/element.rs` (блок с `modified_diff_hunk_rows`) — в split-режиме строки modified-ханка на обеих сторонах получают `status().modified_background`; в unified остаются серый/зелёный (иначе не отличить старые строки от новых). Hollow-ханки (staged) не перекрашиваются. Побочный эффект: в других темах split-modified тоже берёт `modified.background` (у fallback-темы — жёлтый 25 %).

### Шапка панели проекта — коммит `feat(project_panel): шапка панели проекта…`

Над деревом строка «Project» с кнопками: прицел (`project_panel::SelectOpenedFile` — показать файл активной вкладки), Expand All, Collapse All. Код: `crates/project_panel/src/project_panel_header.rs`, подключение в `project_panel.rs` (обёртка результата `render`).

- Обработчик `SelectOpenedFile` вызывает `reveal_entry` через `defer_in` панели: `reveal_entry` читает workspace, а внутри `register_action` он уже обновляется, прямой вызов роняет приложение. Тест — `project_panel_tests.rs#test_select_opened_file`.
- Иконки Expand All / Collapse All — `ChevronUpDown` / `ChevronDownUp` (шевроны врозь / внутрь, как в WebStorm); те же иконки в тулбаре вкладки Commit (`git_panel/webstorm.rs`).
- Шевроны ▸/▾ у папок: `folder_indicator: "both"` у `project_panel` и `git_panel` в `assets/settings/default.json` (upstream — `"icon"`, без шевронов). Outline panel не трогали.

### Типы файлов для macOS — коммит `feat(zed): типы файлов…`

`crates/zed/resources/info/DocumentTypes.plist`: отдельная запись «Zed WebStorm Text Document» с 38 расширениями (`conf`, `env`, `jsonc`, `kt`, `yml` и др.), которых нет в списке upstream. `LSHandlerRank` = `Alternate`: форк виден в «Открыть в программе», но чужие типы не перехватывает. В установленный `.app` список вносится при установке — [[build-and-install]].

### Вкладка Commit без History — коммит `feat(git_ui): вкладка Commit как в WebStorm…`

Настройка `git_panel.show_history_tab` (в форке `false`), `entry_primary_click_action: "file_diff"` (правка в `assets/settings/default.json`). Клик по файлу — solo diff в превью-вкладке, двойной — постоянная вкладка. Тулбар Refresh / Rollback… / Expand All / Collapse All. Логика — `crates/git_ui/src/git_panel/webstorm.rs`.

- Инвариант: upstream-тесты git_panel, переключающие History или ждущие project diff по двойному клику, при новых дефолтах могут падать — тестовые настройки не правились.

### Хоткеи диффа и панелей

Действия `git::NextDifference`/`PreviousDifference`/`JumpToSource`/`NextDiffFile`/`PreviousDiffFile` и `git_log_panel::ToggleFocus` сами по себе хоткеев в раскладках форка не имеют — привязки (F7/⇧F7, F4/⌘↓, ⌃⇧→/⌃⇧←, Cmd+9) лежат в пользовательском `~/.config/zed/keymap.json`, контексты `SoloDiff > Editor || CommitDiff > Editor || GitDiff > Editor`. Контекст `SoloDiff` добавлен в `SoloDiffView::render`.

### AI выключен — коммиты `feat(settings): AI-функции Zed выключены…` и `feat(onboarding): остатки AI скрыты при disable_ai`

`"disable_ai": true` в `assets/settings/default.json` (JSONC, маркер в файле). Upstream сам прячет по `DisableAiSettings`/`AgentSettings::enabled(cx)` почти всё: панель агента и её кнопку (в т.ч. в нашей боковой полоске), генерацию commit message и «Select a Model» в git-панели, кнопку edit predictions в статус-баре, inline assist (диагностика, терминал), «Add to Agent Thread» в меню, sidebar тредов, пункты меню/палитры/хоткеи, «Collaborate with Agents» на welcome, Panel Layout в меню пользователя, Resolve with Agent, Review Diff. Наши добивки: секция «Agent Setup» на странице онбординга (`crates/onboarding/src/basics_page.rs#render_basics_page`), баннеры «Claude/Codex/Gemini built-in» и фильтр «Context Servers» на странице расширений (`crates/extensions_ui/src/extensions_ui.rs`). Страница «AI» в настройках оставлена намеренно — на ней переключатель Disable AI.

### Git blame и автор кода как в WebStorm — коммит `feat(git_ui): git blame и автор кода как в WebStorm`

- **Колонка blame** (`git::Blame`): в строке только «ДД.ММ.ГГГГ Фамилия» (последнее слово имени), буферным моноширинным шрифтом, без хэша/аватара/относительной даты; ширина колонки — по самому длинному короткому имени. Фон строки — по возрасту коммита, алгоритм JetBrains: опорные цвета `VCS_ANNOTATIONS_COLOR_1…5` + по 4 интерполированных между ними (21 цвет), коммиты файла сортируются от свежих к старым, цвет = `colors[21·order/count]`; один коммит в файле — без фона. Палитра тёмной темы — из схемы «Dark purple» (3d223d, 13223d, 123624, 3b301d, 3d2525), светлой — из JetBrains Default. Клик/правый клик/подсказка — как в upstream. Код: `crates/git_ui/src/blame_ui/webstorm.rs` (флаг `WEBSTORM_BLAME_GUTTER`, `false` = вид upstream), ранние `return` в `blame_ui.rs`; данные — `crates/editor/src/git/blame/webstorm.rs` (`GitBlame::short_author_name`, `max_short_author_length`, `commit_age_order`, `code_author_for_rows`), в `editor.rs#snapshot` ширина считается по `max_short_author_length`.
- Инвариант: редактор всегда прибавляет к ширине колонки `git::SHORT_SHA_LENGTH`, поэтому `max_timestamp_width` форка = «дата + пробел − длина хэша».
- **Code Author** (Code Vision): справа от строки начала многострочного объявления из outline (класс/функция/метод; начало расширяется вверх до декораторов — родитель `export_statement` и соседние `decorator`/`attribute_item`) серым «👤 Имя» или «Имя +N» — автор, написавший больше всего строк блока по blame. Клик — toggle `git::Blame`. Код: `crates/editor/src/element/code_author.rs`, вызов в `element.rs` сразу после `layout_inline_diagnostics` (элементы кладутся в ту же карту `inline_diagnostics`, строки с диагностикой не перекрываются; на строке курсора inline blame вытесняет подсказку). Показывается, только когда у редактора есть данные blame (по умолчанию их грузит inline blame), «Show usages» не сделан.

### Окно Push Commits как в WebStorm — коммит `feat(git_ui): окно Push Commits как в WebStorm`

`git::Push` (⌘⇧K в JetBrains-раскладке, Push… в попапе веток и подменю ветки, кнопка push/publish в git panel и в заголовке) открывает модалку «Push Commits to <repo>»: слева узел «ветка → remote : ветка» (без отслеживаемого upstream — remote из `get_remotes`, ветка того же имени, пометка «(new branch)») и исходящие коммиты `<upstream>..HEAD` (`LogSource::Range` через кэш графа, до 200 шт.; для новой ветки база — `refs/remotes/<remote>/HEAD`, нет его — только HEAD); клик — один коммит, Cmd — добавить/убрать, Shift — диапазон, ↑↓ — по узлам. Справа Expand All / Collapse All и дерево файлов выбранных коммитов (узел ветки — все; статус итоговый по набору) с git-цветом и «N files», цепочки папок схлопнуты. Двойной клик по файлу — `CommitView` самого нового выбранного коммита с этим файлом с `reveal_file` (тулбар навигации форка), модалка закрывается. Снизу «Push tags», Cancel (Esc), Push (Enter; неактивна, если «Nothing to push» и теги не отмечены). Push без тегов — штатный `GitPanel::push(false, false)`; с тегами — `GitPanel::push_with_tags` (`crates/git_ui/src/git_panel/webstorm.rs`): копия логики upstream-push, затем тем же транспортом `refs/tags/*:refs/tags/*`. Прямой push без окна — новое действие `git::PushWithoutDialog`. Код в `crates/git_ui/src/push_dialog.rs`; в upstream только `crates/git_ui/src/git_ui.rs` (mod + замена обработчика `git::Push` на `push_dialog::register`).

## Запланировано

- **Тема Dark Purple.** В `assets/themes/` её нет (там `ayu`, `gruvbox`, `one`). Варианты: встроенная тема-ассет (чистый JSON → путь записать сюда) или пользовательская тема/расширение без правки кода; выбрать с пользователем.
- **Раскладка JetBrains.** Раскладка уже есть в upstream (`assets/keymaps/macos/jetbrains.json`), включается настройкой `"base_keymap": "JetBrains"`; правка кода нужна, только если пользователь захочет её дефолтом или нужны недостающие сочетания.
- **Интерфейс git как в JetBrains** сверх цвета untracked: панель коммита, история, диффы — объём согласовать с пользователем (`crates/git_ui`).

Связанные: [[project-overview]], [[upstream-rebase-process]].
