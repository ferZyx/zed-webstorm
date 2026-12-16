//! [zed-webstorm] Попап веток как в WebStorm: действия над списком (Update Project, Commit…,
//! Push…, New Branch…), стрелки ahead/behind и upstream у веток, подменю ветки
//! (Checkout, New Branch from…, Compare, Show Diff, Rebase, Merge, Update, Push, Rename, Delete),
//! сворачиваемые разделы Local / Remote.
//!
//! Модуль дочерний к `branch_picker`, поэтому видит приватные поля делегата и не требует
//! расширять его публичный API. В `branch_picker.rs` остаются только точки подключения.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use git::repository::Branch;
use git_ui_core::notifications::show_error_toast;
use gpui::{
    Action, Anchor, AnyElement, App, ClickEvent, Context, DismissEvent, Entity, Focusable,
    MouseButton, MouseDownEvent, Pixels, Point, PromptLevel, SharedString, Subscription,
    WeakEntity, Window, anchored, deferred,
};
use picker::{Picker, PickerDelegate};
use ui::{ContextMenu, KeyBinding, ListItem, ListItemSpacing, ListSubHeader, Tooltip, prelude::*};
use util::ResultExt;

use super::{BranchListDelegate, Entry, PickerState};
use crate::branch_compare_view::BranchCompareView;
use crate::branch_diff::BranchDiff;

/// [zed-webstorm] Состояние WebStorm-расширений в делегате списка веток.
#[derive(Default)]
pub(super) struct WebstormBranchState {
    /// Открытое подменю ветки (по «›» или правому клику по строке).
    branch_menu: Option<BranchMenu>,
    /// Режим ввода имени новой ветки («New Branch…» / «New Branch from '…'…»).
    new_branch: Option<NewBranchRequest>,
}

/// [zed-webstorm] Запрос на создание ветки из подменю: от какой ветки создавать.
struct NewBranchRequest {
    /// `None` — от текущей ветки (поведение `git switch -c <name>`).
    base: Option<SharedString>,
}

/// [zed-webstorm] Открытое подменю ветки и место, где его рисовать.
struct BranchMenu {
    menu: Entity<ContextMenu>,
    position: Point<Pixels>,
    _subscription: Subscription,
}

impl WebstormBranchState {
    /// [zed-webstorm] Открыто ли подменю ветки: пока оно открыто, попап не должен закрываться
    /// от клика мимо или потери фокуса редактором поиска.
    pub(super) fn is_menu_open(&self) -> bool {
        self.branch_menu.is_some()
    }

    /// [zed-webstorm] Включён ли режим ввода имени новой ветки.
    pub(super) fn is_new_branch_mode(&self) -> bool {
        self.new_branch.is_some()
    }

    /// [zed-webstorm] База для новой ветки, выбранная в подменю («New Branch from '…'…»).
    pub(super) fn new_branch_base(&self) -> Option<SharedString> {
        self.new_branch
            .as_ref()
            .and_then(|request| request.base.clone())
    }

    /// [zed-webstorm] Плейсхолдер поля поиска в режиме создания ветки.
    pub(super) fn new_branch_placeholder(&self) -> Option<Arc<str>> {
        let request = self.new_branch.as_ref()?;
        Some(match &request.base {
            Some(base) => format!("New branch name (from '{base}')…").into(),
            None => "New branch name…".into(),
        })
    }
}

/// [zed-webstorm] Действия верхнего уровня попапа, как в WebStorm.
#[derive(Clone, Copy)]
enum TopAction {
    UpdateProject,
    Commit,
    Push,
    NewBranch,
}

impl TopAction {
    const ALL: [TopAction; 4] = [
        TopAction::UpdateProject,
        TopAction::Commit,
        TopAction::Push,
        TopAction::NewBranch,
    ];

    fn label(self) -> &'static str {
        match self {
            TopAction::UpdateProject => "Update Project…",
            TopAction::Commit => "Commit…",
            TopAction::Push => "Push…",
            TopAction::NewBranch => "New Branch…",
        }
    }

    fn icon(self) -> (IconName, Color) {
        match self {
            // Цвета как у стрелок incoming/outgoing в заголовке.
            TopAction::UpdateProject => (IconName::ArrowDown, Color::Accent),
            TopAction::Commit => (IconName::Check, Color::Muted),
            TopAction::Push => (IconName::ArrowUp, Color::Created),
            TopAction::NewBranch => (IconName::Plus, Color::Muted),
        }
    }

    /// Action, который выполняется (и чей хоткей показывается справа).
    fn action(self) -> Option<Box<dyn Action>> {
        match self {
            TopAction::UpdateProject => Some(git::Pull.boxed_clone()),
            TopAction::Commit => Some(crate::git_panel::FocusEditor.boxed_clone()),
            TopAction::Push => Some(git::Push.boxed_clone()),
            TopAction::NewBranch => None,
        }
    }
}

/// [zed-webstorm] Рисует блок действий под полем поиска. Фильтруется тем же запросом, что и ветки.
/// Не показывается в режиме выбора ветки (select-only), при вводе имени новой ветки и без репозитория.
pub(super) fn render_top_actions(
    delegate: &BranchListDelegate,
    cx: &mut Context<Picker<BranchListDelegate>>,
) -> Option<AnyElement> {
    if delegate.is_select_only()
        || delegate.repo.is_none()
        || delegate.webstorm.is_new_branch_mode()
        || !matches!(delegate.state, PickerState::List | PickerState::NewBranch)
    {
        return None;
    }

    let query = delegate.last_query.trim().to_lowercase();
    let visible_actions: Vec<TopAction> = TopAction::ALL
        .into_iter()
        .filter(|action| query.is_empty() || action.label().to_lowercase().contains(&query))
        .collect();
    if visible_actions.is_empty() {
        return None;
    }

    let focus_handle = delegate.focus_handle.clone();
    let rows = visible_actions
        .into_iter()
        .enumerate()
        .map(|(row_ix, top_action)| {
            let (icon, icon_color) = top_action.icon();
            let key_binding = top_action.action().map(|action| {
                KeyBinding::for_action_in(action.as_ref(), &focus_handle, cx)
                    .size(rems_from_px(12_f32))
            });
            ListItem::new(("webstorm-branch-top-action", row_ix))
                .inset(true)
                .spacing(ListItemSpacing::Sparse)
                .start_slot(Icon::new(icon).size(IconSize::Small).color(icon_color))
                .child(Label::new(top_action.label()))
                .end_slot::<KeyBinding>(key_binding)
                .on_click(cx.listener(move |picker, _, window, cx| {
                    run_top_action(picker, top_action, window, cx);
                }))
                .into_any_element()
        })
        .collect::<Vec<_>>();

    Some(
        v_flex()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .children(rows)
            .into_any_element(),
    )
}

/// [zed-webstorm] Выполняет действие верхнего уровня. Pull/Push/Commit — существующие actions
/// git_ui (с их askpass, выбором remote и ошибками), New Branch — режим ввода имени в этом же попапе.
fn run_top_action(
    picker: &mut Picker<BranchListDelegate>,
    top_action: TopAction,
    window: &mut Window,
    cx: &mut Context<Picker<BranchListDelegate>>,
) {
    match top_action {
        TopAction::NewBranch => enter_new_branch_mode(picker, None, window, cx),
        TopAction::UpdateProject | TopAction::Commit | TopAction::Push => {
            if let Some(action) = top_action.action() {
                // Action уходит от текущего фокуса (попап внутри workspace) до обработчиков workspace.
                window.dispatch_action(action, cx);
            }
            cx.emit(DismissEvent);
        }
    }
}

/// [zed-webstorm] Переводит попап в режим ввода имени новой ветки: список веток скрывается,
/// остаётся только строка «Create Branch: …», Enter создаёт ветку от `base` (или от текущей).
fn enter_new_branch_mode(
    picker: &mut Picker<BranchListDelegate>,
    base: Option<SharedString>,
    window: &mut Window,
    cx: &mut Context<Picker<BranchListDelegate>>,
) {
    picker.delegate.webstorm.new_branch = Some(NewBranchRequest { base });
    picker.set_query("", window, cx);
    // set_query с тем же пустым текстом не вызывает пересчёт — запускаем его явно.
    picker.update_matches(String::new(), window, cx);
    picker.refresh_placeholder(window, cx);
    window.focus(&picker.focus_handle(cx), cx);
    cx.notify();
}

/// [zed-webstorm] Стрелки ahead/behind: синяя вниз — входящие, зелёная вверх — исходящие.
fn render_sync_arrows(id: impl Into<ElementId>, ahead: u32, behind: u32) -> Option<AnyElement> {
    if ahead == 0 && behind == 0 {
        return None;
    }
    let tooltip_text: SharedString = match (behind > 0, ahead > 0) {
        (true, true) => format!("{behind} incoming, {ahead} outgoing"),
        (true, false) => format!("{behind} incoming"),
        _ => format!("{ahead} outgoing"),
    }
    .into();
    Some(
        h_flex()
            .id(id)
            .gap_0p5()
            .when(behind > 0, |this| {
                this.child(
                    Icon::new(IconName::ArrowDown)
                        .size(IconSize::XSmall)
                        .color(Color::Accent),
                )
            })
            .when(ahead > 0, |this| {
                this.child(
                    Icon::new(IconName::ArrowUp)
                        .size(IconSize::XSmall)
                        .color(Color::Created),
                )
            })
            .tooltip(Tooltip::text(tooltip_text))
            .into_any_element(),
    )
}

/// [zed-webstorm] Правая часть строки ветки: стрелки ahead/behind, имя upstream серым и «›»,
/// открывающая подменю ветки. Для удалённых веток стрелок и upstream нет (как в WebStorm).
pub(super) fn render_branch_row_extras(
    delegate: &BranchListDelegate,
    ix: usize,
    entry: &Entry,
    cx: &mut Context<Picker<BranchListDelegate>>,
) -> Option<AnyElement> {
    if delegate.is_select_only() {
        return None;
    }
    let branch = entry.as_branch()?;
    let upstream = branch.upstream.as_ref().filter(|_| !branch.is_remote());
    // Данные ahead/behind git отдаёт для всех локальных веток (%(upstream:track) в for-each-ref).
    let sync_arrows = upstream
        .and_then(|upstream| upstream.tracking.status())
        .and_then(|status| {
            render_sync_arrows(("webstorm-branch-sync", ix), status.ahead, status.behind)
        });
    let upstream_label = upstream
        .and_then(|upstream| upstream.ref_name.strip_prefix("refs/remotes/"))
        .map(|name| name.to_string());

    Some(
        h_flex()
            .flex_none()
            .gap_1()
            .children(sync_arrows)
            .when_some(upstream_label, |this, label| {
                this.child(
                    Label::new(label)
                        .size(LabelSize::Small)
                        .color(Color::Muted)
                        .single_line(),
                )
            })
            .child(
                IconButton::new(("webstorm-branch-menu", ix), IconName::ChevronRight)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Branch Actions"))
                    .on_click(cx.listener(move |picker, event: &ClickEvent, window, cx| {
                        deploy_branch_menu(picker, ix, event.position(), window, cx);
                    })),
            )
            .into_any_element(),
    )
}

/// [zed-webstorm] Обработчик правого клика по строке ветки — открывает то же подменю, что и «›».
pub(super) fn branch_row_secondary_click_handler(
    ix: usize,
    cx: &mut Context<Picker<BranchListDelegate>>,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |picker, event: &MouseDownEvent, window, cx| {
        deploy_branch_menu(picker, ix, event.position, window, cx);
    })
}

/// [zed-webstorm] Свёрнут ли раздел Local. Живёт в памяти процесса, поэтому переживает
/// закрытие и повторное открытие попапа (как в WebStorm), но не перезапуск Zed.
static LOCAL_SECTION_COLLAPSED: AtomicBool = AtomicBool::new(false);
/// [zed-webstorm] Свёрнут ли раздел Remote (см. `LOCAL_SECTION_COLLAPSED`).
static REMOTE_SECTION_COLLAPSED: AtomicBool = AtomicBool::new(false);

/// [zed-webstorm] Флаг свёрнутости раздела: `remote = true` — Remote, иначе Local.
fn section_collapsed_flag(remote: bool) -> &'static AtomicBool {
    if remote {
        &REMOTE_SECTION_COLLAPSED
    } else {
        &LOCAL_SECTION_COLLAPSED
    }
}

/// [zed-webstorm] Свёрнут ли раздел Local (`remote = false`) или Remote (`remote = true`).
fn is_section_collapsed(remote: bool) -> bool {
    section_collapsed_flag(remote).load(Ordering::Relaxed)
}

/// [zed-webstorm] Убирает из списка ветки свёрнутых разделов: на месте первой ветки раздела
/// остаётся одна строка-заголовок `Entry::CollapsedSection`. Вызывается только для пустого
/// запроса — при поиске все разделы развёрнуты.
pub(super) fn collapse_sections(matches: &mut Vec<Entry>) {
    let mut local_header_added = false;
    let mut remote_header_added = false;
    let entries = std::mem::take(matches);
    for entry in entries {
        let Some(remote) = entry.as_branch().map(|branch| branch.is_remote()) else {
            matches.push(entry);
            continue;
        };
        if !is_section_collapsed(remote) {
            matches.push(entry);
            continue;
        }
        let header_added = if remote {
            &mut remote_header_added
        } else {
            &mut local_header_added
        };
        if !*header_added {
            *header_added = true;
            matches.push(Entry::CollapsedSection { remote });
        }
    }
}

/// [zed-webstorm] Сворачивает или разворачивает раздел и пересчитывает список.
pub(super) fn toggle_section(
    picker: &mut Picker<BranchListDelegate>,
    remote: bool,
    window: &mut Window,
    cx: &mut Context<Picker<BranchListDelegate>>,
) {
    section_collapsed_flag(remote).fetch_xor(true, Ordering::Relaxed);
    picker.refresh(window, cx);
    cx.notify();
}

/// [zed-webstorm] Заголовок раздела «Local Branches» / «Remote Branches». Если `collapsible`,
/// слева шеврон, а клик сворачивает/разворачивает раздел.
pub(super) fn render_section_header(
    label: &'static str,
    remote: bool,
    collapsible: bool,
    cx: &mut Context<Picker<BranchListDelegate>>,
) -> AnyElement {
    let chevron = if is_section_collapsed(remote) {
        IconName::ChevronRight
    } else {
        IconName::ChevronDown
    };
    let header = ListSubHeader::new(label)
        .inset(true)
        .left_icon(collapsible.then_some(chevron));
    if !collapsible {
        return header.into_any_element();
    }
    div()
        .id(("webstorm-branch-section", usize::from(remote)))
        .cursor_pointer()
        .on_click(cx.listener(move |picker, _, window, cx| {
            // Клик по заголовку не должен дойти до Picker: иначе он выберет строку под ним
            // (первую ветку раздела) и сделает checkout.
            cx.stop_propagation();
            toggle_section(picker, remote, window, cx);
        }))
        .child(header)
        .into_any_element()
}

/// [zed-webstorm] Строка свёрнутого раздела: только заголовок с шевроном «›».
pub(super) fn render_collapsed_section(
    remote: bool,
    ix: usize,
    selected: bool,
    cx: &mut Context<Picker<BranchListDelegate>>,
) -> AnyElement {
    let label = if remote {
        "Remote Branches"
    } else {
        "Local Branches"
    };
    let colors = cx.theme().colors();
    let (border_color, selected_background) =
        (colors.border_variant, colors.ghost_element_selected);
    v_flex()
        .w_full()
        .pt_1p5()
        // Разделитель как у заголовков развёрнутых разделов: над всеми, кроме первого.
        .when(ix != 0, |this| {
            this.mt_1().border_t_1().border_color(border_color)
        })
        .when(selected, |this| this.bg(selected_background))
        .child(render_section_header(label, remote, true, cx))
        .into_any_element()
}

/// [zed-webstorm] Правый клик открывает только подменю ветки. Picker по mouse-up правой кнопки
/// вызывает confirm (это сделано для ctrl-клика на macOS), что для строки ветки означает
/// checkout, — гасим событие на строке, до обработчика Picker оно не доходит.
pub(super) fn stop_secondary_mouse_up(row: Div) -> Div {
    row.on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
}

/// [zed-webstorm] Пункты подменю ветки.
#[derive(Clone, Copy)]
enum BranchMenuAction {
    Checkout,
    NewBranchFrom,
    CompareWithCurrent,
    ShowDiffWithWorkingTree,
    RebaseCurrentOntoSelected,
    MergeIntoCurrent,
    Update,
    Push,
    Rename,
    Delete,
}

/// [zed-webstorm] Строит и показывает подменю ветки в строке `ix`.
fn deploy_branch_menu(
    picker: &mut Picker<BranchListDelegate>,
    ix: usize,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<Picker<BranchListDelegate>>,
) {
    if picker.delegate.is_select_only() {
        return;
    }
    let Some(branch) = picker
        .delegate
        .matches
        .get(ix)
        .and_then(|entry| entry.as_branch())
        .cloned()
    else {
        return;
    };
    let current_branch_name = current_branch_name(&picker.delegate, cx);
    let picker_handle = cx.entity().downgrade();

    let menu = ContextMenu::build(window, cx, move |menu, _, _| {
        build_branch_menu(menu, &branch, current_branch_name, &picker_handle)
    });

    // Фокус в меню переносим после отрисовки: до неё его focus handle ещё не в дереве.
    let menu_focus_handle = menu.focus_handle(cx);
    window.defer(cx, move |window, cx| {
        window.focus(&menu_focus_handle, cx);
    });

    let subscription = cx.subscribe_in(&menu, window, |picker, _, _: &DismissEvent, window, cx| {
        // Меню закрыто без выбора пункта — возвращаем фокус в поле поиска попапа.
        if picker.delegate.webstorm.branch_menu.take().is_some() {
            window.focus(&picker.focus_handle(cx), cx);
        }
        cx.notify();
    });

    picker.delegate.webstorm.branch_menu = Some(BranchMenu {
        menu,
        position,
        _subscription: subscription,
    });
    cx.notify();
}

/// [zed-webstorm] Набор пунктов подменю в порядке WebStorm. Для текущей ветки набор короче.
fn build_branch_menu(
    mut menu: ContextMenu,
    branch: &Branch,
    current_branch_name: Option<SharedString>,
    picker: &WeakEntity<Picker<BranchListDelegate>>,
) -> ContextMenu {
    let branch_name = branch.name().to_string();
    let current_label: SharedString = current_branch_name
        .clone()
        .unwrap_or_else(|| SharedString::new_static("HEAD"));

    let add_entry = |menu: ContextMenu, label: String, action: BranchMenuAction| {
        let picker = picker.clone();
        let branch = branch.clone();
        menu.entry(label, None, move |window, cx| {
            run_branch_menu_action(&picker, action, &branch, window, cx);
        })
    };

    if branch.is_head {
        menu = add_entry(
            menu,
            "New Branch from Current…".to_string(),
            BranchMenuAction::NewBranchFrom,
        );
        menu = menu.separator();
        menu = add_entry(menu, "Update".to_string(), BranchMenuAction::Update);
        menu = add_entry(menu, "Push…".to_string(), BranchMenuAction::Push);
        menu = menu.separator();
        menu = add_entry(menu, "Rename…".to_string(), BranchMenuAction::Rename);
        return menu;
    }

    menu = add_entry(menu, "Checkout".to_string(), BranchMenuAction::Checkout);
    menu = add_entry(
        menu,
        format!("New Branch from '{branch_name}'…"),
        BranchMenuAction::NewBranchFrom,
    );
    menu = menu.separator();
    menu = add_entry(
        menu,
        format!("Compare with '{current_label}'"),
        BranchMenuAction::CompareWithCurrent,
    );
    menu = add_entry(
        menu,
        "Show Diff with Working Tree".to_string(),
        BranchMenuAction::ShowDiffWithWorkingTree,
    );
    menu = menu.separator();
    menu = add_entry(
        menu,
        format!("Rebase '{current_label}' onto '{branch_name}'"),
        BranchMenuAction::RebaseCurrentOntoSelected,
    );
    menu = add_entry(
        menu,
        format!("Merge '{branch_name}' into '{current_label}'"),
        BranchMenuAction::MergeIntoCurrent,
    );
    menu = menu.separator();
    if !branch.is_remote() {
        menu = add_entry(menu, "Rename…".to_string(), BranchMenuAction::Rename);
    }
    let delete_label = if branch.is_remote() {
        "Delete Local Tracking Branch"
    } else {
        "Delete"
    };
    add_entry(menu, delete_label.to_string(), BranchMenuAction::Delete)
}

/// [zed-webstorm] Имя текущей ветки репозитория попапа (None — detached HEAD или нет репозитория).
fn current_branch_name(delegate: &BranchListDelegate, cx: &App) -> Option<SharedString> {
    let repo = delegate.repo.as_ref()?;
    repo.read(cx)
        .branch
        .as_ref()
        .map(|branch| SharedString::from(branch.name().to_string()))
}

/// [zed-webstorm] Индекс строки ветки в текущем списке (список мог перестроиться, пока открыто меню).
fn branch_index(delegate: &BranchListDelegate, ref_name: &SharedString) -> Option<usize> {
    delegate.matches.iter().position(|entry| {
        entry
            .as_branch()
            .is_some_and(|branch| &branch.ref_name == ref_name)
    })
}

/// [zed-webstorm] Выполняет пункт подменю ветки.
fn run_branch_menu_action(
    picker: &WeakEntity<Picker<BranchListDelegate>>,
    action: BranchMenuAction,
    branch: &Branch,
    window: &mut Window,
    cx: &mut App,
) {
    picker
        .update(cx, |picker, cx| {
            // Меню закрывается само после выбора пункта; убираем его заранее, чтобы
            // подписка на DismissEvent не вернула фокус в попап, который мы сейчас закроем.
            picker.delegate.webstorm.branch_menu = None;
            apply_branch_menu_action(picker, action, branch, window, cx);
        })
        .log_err();
}

fn apply_branch_menu_action(
    picker: &mut Picker<BranchListDelegate>,
    action: BranchMenuAction,
    branch: &Branch,
    window: &mut Window,
    cx: &mut Context<Picker<BranchListDelegate>>,
) {
    match action {
        BranchMenuAction::Checkout => {
            // Переиспользуем штатный confirm: он же переключает ветку и показывает ошибки.
            if let Some(ix) = branch_index(&picker.delegate, &branch.ref_name) {
                picker.delegate.selected_index = ix;
                picker.delegate.confirm(false, window, cx);
            }
        }
        BranchMenuAction::NewBranchFrom => {
            let base = (!branch.is_head).then(|| SharedString::from(branch.name().to_string()));
            enter_new_branch_mode(picker, base, window, cx);
        }
        BranchMenuAction::CompareWithCurrent => {
            open_branch_compare(picker, branch, window, cx);
        }
        BranchMenuAction::ShowDiffWithWorkingTree => {
            open_branch_diff(picker, branch, window, cx);
        }
        BranchMenuAction::MergeIntoCurrent => {
            run_merge_or_rebase(picker, MergeKind::Merge, branch, window, cx);
        }
        BranchMenuAction::RebaseCurrentOntoSelected => {
            run_merge_or_rebase(picker, MergeKind::Rebase, branch, window, cx);
        }
        BranchMenuAction::Update => {
            // «Update» для текущей ветки = git pull через штатный action (askpass, выбор remote).
            window.dispatch_action(git::Pull.boxed_clone(), cx);
            cx.emit(DismissEvent);
        }
        BranchMenuAction::Push => {
            window.dispatch_action(git::Push.boxed_clone(), cx);
            cx.emit(DismissEvent);
        }
        BranchMenuAction::Rename => open_rename_modal(picker, branch, window, cx),
        BranchMenuAction::Delete => delete_with_confirmation(picker, branch, window, cx),
    }
}

/// [zed-webstorm] Открывает вкладку «Compare: <ветка> and <текущая>» — коммиты, которых
/// нет в одной из веток, как «Compare with Current» в WebStorm.
fn open_branch_compare(
    picker: &mut Picker<BranchListDelegate>,
    branch: &Branch,
    window: &mut Window,
    cx: &mut Context<Picker<BranchListDelegate>>,
) {
    let Some(repo) = picker.delegate.repo.clone() else {
        return;
    };
    let workspace = picker.delegate.workspace.clone();
    let branch = branch.clone();
    cx.emit(DismissEvent);
    // Откладываем, чтобы открыть вкладку уже вне обновления сущности пикера.
    window.defer(cx, move |window, cx| {
        workspace
            .update(cx, |workspace, cx| {
                BranchCompareView::open(workspace, repo, &branch, window, cx);
            })
            .log_err();
    });
}

/// [zed-webstorm] Открывает BranchDiff выбранной ветки («Show Diff with Working Tree»):
/// рабочий каталог против merge-base с выбранной веткой.
fn open_branch_diff(
    picker: &mut Picker<BranchListDelegate>,
    branch: &Branch,
    window: &mut Window,
    cx: &mut Context<Picker<BranchListDelegate>>,
) {
    let Some(repo) = picker.delegate.repo.clone() else {
        return;
    };
    let workspace = picker.delegate.workspace.clone();
    let base_ref: SharedString = branch.name().to_string().into();
    cx.emit(DismissEvent);
    // Откладываем, чтобы открыть вкладку уже вне обновления сущности пикера.
    window.defer(cx, move |window, cx| {
        workspace
            .update(cx, |workspace, cx| {
                let project = workspace.project().clone();
                BranchDiff::deploy_branch_diff_with_base_ref(
                    workspace, project, repo, base_ref, None, None, window, cx,
                );
            })
            .log_err();
    });
}

/// [zed-webstorm] Открывает существующий модал переименования ветки для выбранной ветки.
fn open_rename_modal(
    picker: &mut Picker<BranchListDelegate>,
    branch: &Branch,
    window: &mut Window,
    cx: &mut Context<Picker<BranchListDelegate>>,
) {
    let Some(repo) = picker.delegate.repo.clone() else {
        return;
    };
    let workspace = picker.delegate.workspace.clone();
    let branch_name = branch.name().to_string();
    cx.emit(DismissEvent);
    window.defer(cx, move |window, cx| {
        workspace
            .update(cx, |workspace, cx| {
                workspace.toggle_modal(window, cx, |window, cx| {
                    crate::RenameBranchModal::new(branch_name, repo, window, cx)
                });
            })
            .log_err();
    });
}

/// [zed-webstorm] Delete с подтверждением. Само удаление — штатный `delete_at`
/// (без force; при «not fully merged» он сам предложит Force Delete).
fn delete_with_confirmation(
    picker: &mut Picker<BranchListDelegate>,
    branch: &Branch,
    window: &mut Window,
    cx: &mut Context<Picker<BranchListDelegate>>,
) {
    if branch.is_head {
        return;
    }
    let Some(repo) = picker.delegate.repo.clone() else {
        return;
    };
    let workspace = picker.delegate.workspace.clone();
    let ref_name = branch.ref_name.clone();
    let branch_name = branch.name().to_string();
    let is_remote = branch.is_remote();
    let message = if branch.is_remote() {
        format!("Delete local tracking branch '{}'?", branch.name())
    } else {
        format!("Delete branch '{}'?", branch.name())
    };
    let detail = branch
        .is_remote()
        .then_some("The branch on the remote is not deleted.");

    cx.spawn_in(window, async move |picker, cx| {
        let answer = cx.update(|window, cx| {
            window.prompt(
                PromptLevel::Warning,
                &message,
                detail,
                &["Delete", "Cancel"],
                cx,
            )
        })?;
        if answer.await != Ok(0) {
            return anyhow::Ok(());
        }
        // Штатный delete_at умеет предложить Force Delete и убрать строку из списка.
        let deleted_in_picker = picker
            .update_in(cx, |picker, window, cx| {
                let ix = branch_index(&picker.delegate, &ref_name)?;
                picker.delegate.delete_at(ix, false, window, cx);
                Some(())
            })
            .ok()
            .flatten()
            .is_some();
        if deleted_in_picker {
            return anyhow::Ok(());
        }

        // Попап мог закрыться, пока был открыт диалог (например, модал потерял фокус),
        // тогда удаляем напрямую и показываем ошибку штатным git-тостом.
        let result = repo
            .update(cx, |repo, _| {
                repo.delete_branch(is_remote, branch_name.clone(), false)
            })
            .await?;
        if let Err(error) = result {
            log::error!("Failed to delete branch: {error}");
            if let Some(workspace) = workspace.upgrade() {
                let command = format!(
                    "branch {} {branch_name}",
                    git::repository::delete_branch_flag(is_remote, false)
                );
                cx.update(|_, cx| show_error_toast(workspace, command, error, cx))?;
            }
        }
        anyhow::Ok(())
    })
    .detach_and_log_err(cx);
}

/// [zed-webstorm] Вид операции слияния для подменю ветки.
#[derive(Clone, Copy)]
enum MergeKind {
    Merge,
    Rebase,
}

/// [zed-webstorm] Merge / Rebase с подтверждением. Ошибки git (в т.ч. конфликты) показываются
/// штатным git-тостом; при конфликтах git оставляет merge/rebase незавершённым — разрешение
/// конфликтов идёт через существующий интерфейс конфликтов Zed.
fn run_merge_or_rebase(
    picker: &mut Picker<BranchListDelegate>,
    kind: MergeKind,
    branch: &Branch,
    window: &mut Window,
    cx: &mut Context<Picker<BranchListDelegate>>,
) {
    let Some(repo) = picker.delegate.repo.clone() else {
        return;
    };
    let workspace = picker.delegate.workspace.clone();
    let branch_name = branch.name().to_string();
    let current_label = current_branch_name(&picker.delegate, cx)
        .unwrap_or_else(|| SharedString::new_static("HEAD"));
    let (message, confirm_label, command) = match kind {
        MergeKind::Merge => (
            format!("Merge '{branch_name}' into '{current_label}'?"),
            "Merge",
            format!("merge {branch_name}"),
        ),
        MergeKind::Rebase => (
            format!("Rebase '{current_label}' onto '{branch_name}'?"),
            "Rebase",
            format!("rebase {branch_name}"),
        ),
    };

    // Попап закрываем сразу: подтверждение и сама операция живут в задаче окна,
    // а не в сущности пикера, которая после закрытия будет удалена.
    cx.emit(DismissEvent);
    window
        .spawn(cx, async move |cx| {
            let answer = cx.update(|window, cx| {
                window.prompt(
                    PromptLevel::Warning,
                    &message,
                    None,
                    &[confirm_label, "Cancel"],
                    cx,
                )
            })?;
            if answer.await != Ok(0) {
                return anyhow::Ok(());
            }
            let receiver = repo.update(cx, |repo, _| match kind {
                MergeKind::Merge => repo.merge_branch(branch_name),
                MergeKind::Rebase => repo.rebase_onto(branch_name),
            });
            if let Err(error) = receiver.await? {
                log::error!("git {command} failed: {error}");
                if let Some(workspace) = workspace.upgrade() {
                    cx.update(|_, cx| show_error_toast(workspace, command, error, cx))?;
                }
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
}

/// [zed-webstorm] Рисует открытое подменю ветки поверх попапа.
pub(super) fn render_branch_menu(
    picker: &Entity<Picker<BranchListDelegate>>,
    cx: &App,
) -> Option<AnyElement> {
    let branch_menu = picker.read(cx).delegate.webstorm.branch_menu.as_ref()?;
    Some(
        deferred(
            anchored()
                .position(branch_menu.position)
                .anchor(Anchor::TopLeft)
                .child(branch_menu.menu.clone()),
        )
        // Попап веток сам рисуется отложенно (PopoverMenu) — меню должно быть выше него.
        .with_priority(2)
        .into_any_element(),
    )
}
