//! [zed-webstorm] Навигация в диффах как в WebStorm: единый тулбар для solo diff
//! (текущие изменения файла) и commit view (коммит из лога).
//!
//! Слева направо: ↑ Previous Difference, ↓ Next Difference, ✎ Jump to Source,
//! ← Previous File, → Next File, переключатель split/unified; справа серый
//! счётчик «N differences».
//!
//! На последнем изменении ↓ не перескакивает по кругу: первое нажатие
//! показывает подсказку «Press again to go to the next file», второе
//! открывает следующий файл (то же для ↑ на первом изменении).

use crate::{
    commit_view::CommitView, git_panel::GitStatusEntry, solo_diff_view::SoloDiffView,
    working_tree_diff_view::WorkingTreeDiffView,
};
use editor::{
    DiffStyleControls, Direction, Editor, SelectionEffects, SplittableEditor, scroll::Autoscroll,
};
use git::{repository::RepoPath, status::FileStatus};
use gpui::{
    App, AppContext as _, Context, Entity, EntityId, EventEmitter, Focusable, Global, IntoElement,
    Render, Subscription, WeakEntity, Window, actions,
};
use language::{Bias, BufferId, Point, ToPoint as _};
use multi_buffer::{MultiBufferRow, MultiBufferSnapshot, ToPoint as _};
use project::{ProjectPath, git_store::diff_buffer_list::DiffBase};
use std::ops::Range;
use ui::{Divider, Tooltip, prelude::*};
use util::ResultExt as _;
use workspace::{
    ItemHandle, Toast, ToolbarItemEvent, ToolbarItemLocation, ToolbarItemView, Workspace,
    notifications::{NotificationId, NotifyTaskExt},
    pane::SaveIntent,
};

actions!(
    git,
    [
        /// [zed-webstorm] Перейти к следующему изменению в диффе (Next Difference).
        /// На последнем изменении повторное нажатие открывает следующий файл.
        NextDifference,
        /// [zed-webstorm] Перейти к предыдущему изменению в диффе (Previous Difference).
        /// На первом изменении повторное нажатие открывает предыдущий файл.
        PreviousDifference,
        /// [zed-webstorm] Открыть рабочий файл в обычном редакторе на строке курсора
        /// в диффе (Jump to Source, карандаш).
        JumpToSource,
        /// [zed-webstorm] Перейти к следующему файлу диффа (Compare Next File).
        NextDiffFile,
        /// [zed-webstorm] Перейти к предыдущему файлу диффа (Compare Previous File).
        PreviousDiffFile,
    ]
);

/// [zed-webstorm] Регистрирует обработчики действий навигации по диффу в каждом
/// рабочем пространстве. Действия срабатывают, когда активная вкладка — solo diff
/// или commit view; иначе пробрасываются дальше.
pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _window, _cx| {
        workspace.register_action(|workspace, _: &NextDifference, window, cx| {
            with_active_diff_view(workspace, window, cx, |view, window, cx| {
                go_to_difference(view, Direction::Next, window, cx);
            });
        });
        workspace.register_action(|workspace, _: &PreviousDifference, window, cx| {
            with_active_diff_view(workspace, window, cx, |view, window, cx| {
                go_to_difference(view, Direction::Prev, window, cx);
            });
        });
        workspace.register_action(|workspace, _: &JumpToSource, window, cx| {
            with_active_diff_view(workspace, window, cx, jump_to_source);
        });
        workspace.register_action(|workspace, _: &NextDiffFile, window, cx| {
            with_active_diff_view(workspace, window, cx, |view, window, cx| {
                go_to_adjacent_file(view, Direction::Next, FileLanding::FirstChange, window, cx);
            });
        });
        workspace.register_action(|workspace, _: &PreviousDiffFile, window, cx| {
            with_active_diff_view(workspace, window, cx, |view, window, cx| {
                go_to_adjacent_file(view, Direction::Prev, FileLanding::FirstChange, window, cx);
            });
        });
    })
    .detach();
}

/// [zed-webstorm] Вызывает `f` для активного диффа рабочего пространства.
/// Вызов откладывается, потому что обработчик работает внутри обновления
/// `Workspace`, а навигации нужно самой обновлять рабочее пространство
/// (открывать файлы, показывать подсказки).
fn with_active_diff_view(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
    f: impl FnOnce(DiffViewHandle, &mut Window, &mut App) + 'static,
) {
    let Some(view) = workspace
        .active_item(cx)
        .and_then(|item| DiffViewHandle::from_item(item.as_ref(), cx))
    else {
        cx.propagate();
        return;
    };
    window.defer(cx, move |window, cx| f(view, window, cx));
}

/// [zed-webstorm] Дифф, который поддерживает навигацию в стиле WebStorm.
#[derive(Clone)]
pub(crate) enum DiffViewHandle {
    /// Текущие изменения одного файла.
    Solo(Entity<SoloDiffView>),
    /// Коммит (или stash) из лога: несколько файлов в одном мультибуфере.
    Commit(Entity<CommitView>),
    /// Файл из панели «Changes Between <ветка> and Working Tree».
    WorkingTree(Entity<WorkingTreeDiffView>),
}

impl DiffViewHandle {
    /// [zed-webstorm] Распознаёт дифф во вкладке.
    fn from_item(item: &dyn ItemHandle, cx: &App) -> Option<Self> {
        if let Some(solo) = item.act_as::<SoloDiffView>(cx) {
            Some(Self::Solo(solo))
        } else if let Some(working_tree) = item.act_as::<WorkingTreeDiffView>(cx) {
            Some(Self::WorkingTree(working_tree))
        } else {
            item.act_as::<CommitView>(cx).map(Self::Commit)
        }
    }

    /// [zed-webstorm] Идентификатор сущности диффа.
    fn entity_id(&self) -> EntityId {
        match self {
            Self::Solo(view) => view.entity_id(),
            Self::Commit(view) => view.entity_id(),
            Self::WorkingTree(view) => view.entity_id(),
        }
    }

    /// [zed-webstorm] Редактор диффа.
    fn splittable_editor(&self, cx: &App) -> Entity<SplittableEditor> {
        match self {
            Self::Solo(view) => view.read(cx).splittable_editor().clone(),
            Self::Commit(view) => view.read(cx).splittable_editor().clone(),
            Self::WorkingTree(view) => view.read(cx).splittable_editor().clone(),
        }
    }

    /// [zed-webstorm] Правая (новая) сторона диффа — по ней считаем позицию курсора.
    fn rhs_editor(&self, cx: &App) -> Entity<Editor> {
        self.splittable_editor(cx).read(cx).rhs_editor().clone()
    }

    /// [zed-webstorm] Рабочее пространство диффа.
    fn workspace(&self, cx: &App) -> WeakEntity<Workspace> {
        match self {
            Self::Solo(view) => view.read(cx).workspace_handle().clone(),
            Self::Commit(view) => view.read(cx).workspace_handle().clone(),
            Self::WorkingTree(view) => view.read(cx).workspace_handle().clone(),
        }
    }

    /// [zed-webstorm] Перерисовать дифф (и тулбары, которые за ним следят).
    fn notify(&self, cx: &mut App) {
        match self {
            Self::Solo(view) => view.update(cx, |_, cx| cx.notify()),
            Self::Commit(view) => view.update(cx, |_, cx| cx.notify()),
            Self::WorkingTree(view) => view.update(cx, |_, cx| cx.notify()),
        }
    }
}

/// [zed-webstorm] Куда ставить курсор после перехода к другому файлу.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FileLanding {
    /// На первое изменение файла (→, ⌃⇧→, повторное ↓).
    FirstChange,
    /// На последнее изменение файла (повторное ↑ на первом изменении).
    LastChange,
}

/// [zed-webstorm] «Взведённый» переход к соседнему файлу: курсор стоит на
/// крайнем изменении, подсказка «Press again…» показана. Повторное нажатие в
/// том же диффе, в том же направлении и с той же позицией курсора открывает файл.
#[derive(Clone, Copy, PartialEq, Eq)]
struct ArmedFileJump {
    view: EntityId,
    direction: Direction,
    cursor: Point,
}

/// [zed-webstorm] Глобальное состояние подсказки «Press again to go to the next file».
/// Подсказка одна на всё приложение, поэтому хранится глобально, а не в диффах.
#[derive(Default)]
struct DiffNavigationHint(Option<ArmedFileJump>);

impl Global for DiffNavigationHint {}

/// [zed-webstorm] Текст подсказки для направления перехода.
fn press_again_message(direction: Direction) -> &'static str {
    match direction {
        Direction::Next => "Press again to go to the next file",
        Direction::Prev => "Press again to go to the previous file",
    }
}

/// [zed-webstorm] Позиция курсора правой стороны диффа в координатах мультибуфера.
fn cursor_point(editor: &Editor, snapshot: &MultiBufferSnapshot) -> Point {
    editor.selections.newest_anchor().head().to_point(snapshot)
}

/// [zed-webstorm] Строка и буфер ближайшего изменения от курсора в заданном
/// направлении, без перескока по кругу. Логика совпадает с `editor::GoToHunk`
/// / `GoToPreviousHunk`, только без wrap-around.
fn adjacent_hunk(
    snapshot: &MultiBufferSnapshot,
    position: Point,
    direction: Direction,
) -> Option<(MultiBufferRow, BufferId)> {
    match direction {
        Direction::Next => snapshot
            .diff_hunks_in_range(position..snapshot.max_point())
            .find(|hunk| hunk.row_range.start.0 > position.row)
            .map(|hunk| (hunk.row_range.start, hunk.buffer_id)),
        Direction::Prev => {
            let row = snapshot.diff_hunk_before(position)?;
            let row_start = Point::new(row.0, 0);
            let buffer_id = snapshot
                .diff_hunks_in_range(row_start..row_start)
                .next()
                .map(|hunk| hunk.buffer_id)?;
            Some((row, buffer_id))
        }
    }
}

/// [zed-webstorm] Ставит курсор правой стороны на начало строки `row` и
/// разворачивает файл, если он свёрнут (в commit view файлы бывают свёрнуты).
fn select_row(
    editor: &Entity<Editor>,
    row: MultiBufferRow,
    buffer_id: BufferId,
    window: &mut Window,
    cx: &mut App,
) {
    editor.update(cx, |editor, cx| {
        if editor.is_buffer_folded(buffer_id, cx) {
            editor.unfold_buffer(buffer_id, cx);
        }
        let destination = Point::new(row.0, 0);
        editor.unfold_ranges(&[destination..destination], false, false, cx);
        editor.change_selections(
            SelectionEffects::scroll(Autoscroll::center()),
            window,
            cx,
            |selections| selections.select_ranges([destination..destination]),
        );
    });
}

/// [zed-webstorm] ↑/↓: переход к предыдущему/следующему изменению. На крайнем
/// изменении первое нажатие показывает подсказку, второе — переходит к
/// соседнему файлу (если он есть); по кругу не перескакивает.
fn go_to_difference(view: DiffViewHandle, direction: Direction, window: &mut Window, cx: &mut App) {
    let editor = view.rhs_editor(cx);
    let (cursor, target) = {
        let editor = editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        let cursor = cursor_point(editor, &snapshot);
        (cursor, adjacent_hunk(&snapshot, cursor, direction))
    };

    if let Some((row, buffer_id)) = target {
        cx.default_global::<DiffNavigationHint>().0 = None;
        select_row(&editor, row, buffer_id, window, cx);
        focus_diff(&view, window, cx);
        view.notify(cx);
        return;
    }

    // Курсор на крайнем изменении: дальше только соседний файл.
    if !has_adjacent_file(&view, direction, cx) {
        return;
    }

    let armed = ArmedFileJump {
        view: view.entity_id(),
        direction,
        cursor,
    };
    let hint = cx.default_global::<DiffNavigationHint>();
    if hint.0 == Some(armed) {
        hint.0 = None;
        let landing = match direction {
            Direction::Next => FileLanding::FirstChange,
            Direction::Prev => FileLanding::LastChange,
        };
        go_to_adjacent_file(view, direction, landing, window, cx);
    } else {
        hint.0 = Some(armed);
        let message = press_again_message(direction);
        view.workspace(cx)
            .update(cx, |workspace, cx| {
                workspace.show_toast(
                    Toast::new(NotificationId::unique::<DiffNavigationHint>(), message).autohide(),
                    cx,
                );
            })
            .log_err();
        view.notify(cx);
    }
}

/// [zed-webstorm] Возвращает фокус в дифф (после клика по кнопке тулбара).
fn focus_diff(view: &DiffViewHandle, window: &mut Window, cx: &mut App) {
    let focus_handle = view.splittable_editor(cx).focus_handle(cx);
    focus_handle.focus(window, cx);
}

/// [zed-webstorm] Количество изменений (hunk-ов) в диффе — для счётчика.
fn difference_count(view: &DiffViewHandle, cx: &App) -> usize {
    view.rhs_editor(cx)
        .read(cx)
        .buffer()
        .read(cx)
        .snapshot(cx)
        .diff_hunks()
        .count()
}

/// [zed-webstorm] Текст счётчика, как в WebStorm.
fn difference_count_label(count: usize) -> SharedString {
    match count {
        0 => "No differences".into(),
        1 => "1 difference".into(),
        count => format!("{count} differences").into(),
    }
}

// ---------------------------------------------------------------------------
// Соседние файлы
// ---------------------------------------------------------------------------

/// [zed-webstorm] Есть ли соседний файл в заданном направлении.
fn has_adjacent_file(view: &DiffViewHandle, direction: Direction, cx: &App) -> bool {
    match view {
        DiffViewHandle::Solo(solo) => adjacent_solo_entry(solo, direction, cx).is_some(),
        DiffViewHandle::WorkingTree(view) => view.read(cx).adjacent_entry(direction, cx).is_some(),
        DiffViewHandle::Commit(_) => {
            let editor = view.rhs_editor(cx);
            let editor = editor.read(cx);
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let order = commit_buffer_order(&snapshot);
            let cursor = cursor_point(editor, &snapshot);
            adjacent_commit_buffer(&snapshot, &order, cursor, direction).is_some()
        }
    }
}

/// [zed-webstorm] Состояние кнопок ←/→: `None`, если в наборе один файл (кнопки
/// скрыты, как в WebStorm), иначе наличие предыдущего и следующего файла.
/// Список файлов строится один раз — тулбар перерисовывается часто.
fn file_buttons_state(view: &DiffViewHandle, cx: &App) -> Option<(bool, bool)> {
    match view {
        DiffViewHandle::Solo(solo) => {
            let entries = solo_navigable_entries(solo, cx);
            if entries.len() <= 1 {
                return None;
            }
            let current = solo.read(cx).repo_path();
            Some((
                adjacent_solo_index(&entries, current, Direction::Prev).is_some(),
                adjacent_solo_index(&entries, current, Direction::Next).is_some(),
            ))
        }
        DiffViewHandle::WorkingTree(view) => {
            let view = view.read(cx);
            if view.entry_count(cx) <= 1 {
                return None;
            }
            Some((
                view.adjacent_entry(Direction::Prev, cx).is_some(),
                view.adjacent_entry(Direction::Next, cx).is_some(),
            ))
        }
        DiffViewHandle::Commit(_) => {
            let editor = view.rhs_editor(cx);
            let editor = editor.read(cx);
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let order = commit_buffer_order(&snapshot);
            if order.len() <= 1 {
                return None;
            }
            let cursor = cursor_point(editor, &snapshot);
            Some((
                adjacent_commit_buffer(&snapshot, &order, cursor, Direction::Prev).is_some(),
                adjacent_commit_buffer(&snapshot, &order, cursor, Direction::Next).is_some(),
            ))
        }
    }
}

/// [zed-webstorm] ←/→: переход к соседнему файлу набора.
fn go_to_adjacent_file(
    view: DiffViewHandle,
    direction: Direction,
    landing: FileLanding,
    window: &mut Window,
    cx: &mut App,
) {
    cx.default_global::<DiffNavigationHint>().0 = None;
    match &view {
        DiffViewHandle::Solo(solo) => {
            open_adjacent_solo_diff(solo, direction, landing, window, cx);
        }
        DiffViewHandle::WorkingTree(working_tree) => {
            open_adjacent_working_tree_file(working_tree, direction, landing, window, cx);
        }
        DiffViewHandle::Commit(_) => {
            go_to_adjacent_commit_file(&view, direction, landing, window, cx);
            focus_diff(&view, window, cx);
            view.notify(cx);
        }
    }
}

/// [zed-webstorm] Файлы коммита в порядке отображения (буферы мультибуфера).
fn commit_buffer_order(snapshot: &MultiBufferSnapshot) -> Vec<BufferId> {
    let mut buffer_ids: Vec<BufferId> = Vec::new();
    for excerpt in snapshot.excerpts() {
        let buffer_id = excerpt.context.start.buffer_id;
        // Выдержки одного файла идут подряд, поэтому достаточно сравнить с последним.
        if buffer_ids.last() != Some(&buffer_id) {
            buffer_ids.push(buffer_id);
        }
    }
    buffer_ids
}

/// [zed-webstorm] Соседний файл коммита относительно файла под курсором.
fn adjacent_commit_buffer(
    snapshot: &MultiBufferSnapshot,
    order: &[BufferId],
    cursor: Point,
    direction: Direction,
) -> Option<BufferId> {
    let current = snapshot
        .excerpt_containing(cursor..cursor)
        .map(|(buffer, _)| buffer.remote_id());
    let index = current.and_then(|current| order.iter().position(|id| *id == current));
    match (direction, index) {
        (Direction::Next, Some(index)) => order.get(index + 1).copied(),
        (Direction::Prev, Some(index)) => index.checked_sub(1).and_then(|i| order.get(i)).copied(),
        // Курсор вне файлов (пустой мультибуфер) — начинаем с края.
        (Direction::Next, None) => order.first().copied(),
        (Direction::Prev, None) => None,
    }
}

/// [zed-webstorm] Переход к соседнему файлу внутри commit view: курсор на первое
/// (или последнее) изменение файла, а если изменений нет — на начало файла.
fn go_to_adjacent_commit_file(
    view: &DiffViewHandle,
    direction: Direction,
    landing: FileLanding,
    window: &mut Window,
    cx: &mut App,
) {
    let editor = view.rhs_editor(cx);
    let target = {
        let editor = editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        let cursor = cursor_point(editor, &snapshot);
        let order = commit_buffer_order(&snapshot);
        let Some(buffer_id) = adjacent_commit_buffer(&snapshot, &order, cursor, direction) else {
            return;
        };
        let mut hunks = snapshot
            .diff_hunks()
            .filter(|hunk| hunk.buffer_id == buffer_id)
            .map(|hunk| hunk.row_range.start);
        let row = match landing {
            FileLanding::FirstChange => hunks.next(),
            FileLanding::LastChange => hunks.last(),
        };
        let row = row.or_else(|| {
            // Файл без изменений (например, бинарный): начало первой выдержки.
            snapshot
                .excerpts()
                .find(|excerpt| excerpt.context.start.buffer_id == buffer_id)
                .and_then(|excerpt| snapshot.anchor_in_buffer(excerpt.context.start))
                .map(|anchor| MultiBufferRow(anchor.to_point(&snapshot).row))
        });
        row.map(|row| (row, buffer_id))
    };
    if let Some((row, buffer_id)) = target {
        select_row(&editor, row, buffer_id, window, cx);
    }
}

/// [zed-webstorm] Изменённые файлы репозитория, по которым ходит solo diff с
/// данной базой сравнения, в порядке путей. Удалённые файлы пропускаем: для них
/// нет рабочего буфера, solo diff их не откроет.
fn solo_navigable_entries(solo: &Entity<SoloDiffView>, cx: &App) -> Vec<GitStatusEntry> {
    let solo = solo.read(cx);
    let diff_base = solo.diff_base().clone();
    solo.repository_entity()
        .read(cx)
        .cached_status()
        .filter(|entry| {
            if matches!(entry.status, FileStatus::Ignored) || entry.status.is_deleted() {
                return false;
            }
            let staging = entry.status.staging();
            match diff_base {
                DiffBase::Head | DiffBase::Merge { .. } => true,
                DiffBase::Index => staging.has_unstaged(),
                DiffBase::Staged => staging.has_staged(),
            }
        })
        .map(|entry| GitStatusEntry {
            repo_path: entry.repo_path,
            status: entry.status,
            staging: entry.status.staging(),
            diff_stat: entry.diff_stat,
        })
        .collect()
}

/// [zed-webstorm] Соседний изменённый файл для solo diff.
fn adjacent_solo_entry(
    solo: &Entity<SoloDiffView>,
    direction: Direction,
    cx: &App,
) -> Option<GitStatusEntry> {
    let entries = solo_navigable_entries(solo, cx);
    let index = adjacent_solo_index(&entries, solo.read(cx).repo_path(), direction)?;
    entries.into_iter().nth(index)
}

/// [zed-webstorm] Индекс соседнего файла в отсортированном списке изменений.
fn adjacent_solo_index(
    entries: &[GitStatusEntry],
    current: &RepoPath,
    direction: Direction,
) -> Option<usize> {
    // Статусы отсортированы по пути; текущего файла в списке может уже не быть
    // (например, его только что закоммитили) — тогда ищем место по порядку.
    let index = entries.partition_point(|entry| &entry.repo_path < current);
    let is_current_listed = entries
        .get(index)
        .is_some_and(|entry| &entry.repo_path == current);
    let adjacent = match direction {
        Direction::Next => {
            if is_current_listed {
                index + 1
            } else {
                index
            }
        }
        Direction::Prev => index.checked_sub(1)?,
    };
    (adjacent < entries.len()).then_some(adjacent)
}

/// [zed-webstorm] Открывает solo diff соседнего изменённого файла на месте
/// текущей вкладки (текущая закрывается, если в ней нет несохранённых правок),
/// чтобы ↓/→ не плодили вкладки.
fn open_adjacent_solo_diff(
    solo: &Entity<SoloDiffView>,
    direction: Direction,
    landing: FileLanding,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(entry) = adjacent_solo_entry(solo, direction, cx) else {
        return;
    };
    let (repository, diff_base, workspace) = {
        let view = solo.read(cx);
        (
            view.repository_entity().clone(),
            view.diff_base().clone(),
            view.workspace_handle().clone(),
        )
    };
    let previous_view = solo.downgrade();
    let open_task =
        SoloDiffView::open_or_focus(entry, repository, diff_base, workspace.clone(), window, cx);
    let workspace_for_task = workspace.clone();
    let task = window.spawn(cx, async move |cx| {
        let new_view = open_task.await?;
        cx.update(|window, cx| {
            if landing == FileLanding::LastChange {
                let view = DiffViewHandle::Solo(new_view.clone());
                let editor = view.rhs_editor(cx);
                let last_hunk = editor
                    .read(cx)
                    .buffer()
                    .read(cx)
                    .snapshot(cx)
                    .diff_hunks()
                    .last()
                    .map(|hunk| (hunk.row_range.start, hunk.buffer_id));
                if let Some((row, buffer_id)) = last_hunk {
                    select_row(&editor, row, buffer_id, window, cx);
                }
            }
            close_replaced_solo_diff(&previous_view, &new_view, &workspace_for_task, window, cx);
        })?;
        anyhow::Ok(())
    });
    task.detach_and_notify_err(workspace, window, cx);
}

/// [zed-webstorm] Закрывает прежний solo diff после перехода к соседнему файлу,
/// если в нём нет несохранённых правок (иначе оставляем вкладку, чтобы не
/// спрашивать про сохранение посреди навигации).
fn close_replaced_solo_diff(
    previous_view: &WeakEntity<SoloDiffView>,
    new_view: &Entity<SoloDiffView>,
    workspace: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(previous_view) = previous_view.upgrade() else {
        return;
    };
    if previous_view.entity_id() == new_view.entity_id() || previous_view.is_dirty(cx) {
        return;
    }
    let Some(workspace) = workspace.upgrade() else {
        return;
    };
    let Some(pane) = workspace.read(cx).pane_for(&previous_view) else {
        return;
    };
    pane.update(cx, |pane, cx| {
        pane.close_item_by_id(previous_view.entity_id(), SaveIntent::Skip, window, cx)
            .detach_and_log_err(cx);
    });
}

/// [zed-webstorm] Открывает соседний файл панели «Changes Between … and Working Tree»
/// в той же вкладке; при переходе назад курсор ставится на последнее изменение.
fn open_adjacent_working_tree_file(
    working_tree: &Entity<WorkingTreeDiffView>,
    direction: Direction,
    landing: FileLanding,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(load) =
        working_tree.update(cx, |view, cx| view.open_adjacent(direction, window, cx))
    else {
        return;
    };
    let view = DiffViewHandle::WorkingTree(working_tree.clone());
    let workspace = view.workspace(cx);
    let task = window.spawn(cx, async move |cx| {
        load.await?;
        cx.update(|window, cx| {
            if landing == FileLanding::LastChange {
                let editor = view.rhs_editor(cx);
                let last_hunk = editor
                    .read(cx)
                    .buffer()
                    .read(cx)
                    .snapshot(cx)
                    .diff_hunks()
                    .last()
                    .map(|hunk| (hunk.row_range.start, hunk.buffer_id));
                if let Some((row, buffer_id)) = last_hunk {
                    select_row(&editor, row, buffer_id, window, cx);
                }
            }
            focus_diff(&view, window, cx);
        })?;
        anyhow::Ok(())
    });
    task.detach_and_notify_err(workspace, window, cx);
}

// ---------------------------------------------------------------------------
// Jump to Source
// ---------------------------------------------------------------------------

/// [zed-webstorm] Что открыть по карандашу: рабочий файл, позиция в показанной
/// версии и (если показанная версия не рабочая) её текст для пересчёта строки.
struct JumpTarget {
    project_path: ProjectPath,
    point: Point,
    /// Текст показанной версии файла, если она отличается от рабочей
    /// (коммит, staged). Строку пересчитываем через построчный дифф.
    shown_text: Option<String>,
}

/// [zed-webstorm] Буфер и позиция в нём под курсором правой стороны. Если курсор
/// на удалённых строках (они из старой версии), берём начало изменения в новой.
fn cursor_buffer_position(editor: &Editor, cx: &App) -> Option<(BufferId, Point)> {
    let snapshot = editor.buffer().read(cx).snapshot(cx);
    let cursor = cursor_point(editor, &snapshot);
    if let Some((buffer, point)) = snapshot.point_to_buffer_point(cursor)
        && snapshot.buffer_for_id(buffer.remote_id()).is_some()
    {
        return Some((buffer.remote_id(), point));
    }
    // Удалённые строки принадлежат базовому тексту — переходим к началу изменения.
    let row_start = Point::new(cursor.row, 0);
    let hunk = snapshot.diff_hunks_in_range(row_start..row_start).next()?;
    let buffer = snapshot.buffer_for_id(hunk.buffer_id)?;
    Some((hunk.buffer_id, hunk.buffer_range.start.to_point(buffer)))
}

/// [zed-webstorm] ✎ Jump to Source: открывает рабочий файл в обычном редакторе
/// на строке курсора в диффе. Для коммита строка пересчитывается через дифф
/// «версия коммита ↔ рабочая копия».
fn jump_to_source(view: DiffViewHandle, window: &mut Window, cx: &mut App) {
    let editor = view.rhs_editor(cx);
    let Some((buffer_id, point)) = cursor_buffer_position(editor.read(cx), cx) else {
        return;
    };
    let target = match &view {
        DiffViewHandle::Solo(solo) => solo_jump_target(solo, point, cx),
        DiffViewHandle::Commit(commit) => commit_jump_target(commit, &editor, buffer_id, point, cx),
        DiffViewHandle::WorkingTree(working_tree) => {
            let working_tree = working_tree.read(cx);
            working_tree
                .working_project_path(cx)
                .map(|project_path| JumpTarget {
                    project_path,
                    point,
                    shown_text: working_tree.shown_text_if_not_working(cx),
                })
        }
    };
    let Some(target) = target else {
        return;
    };
    open_working_file_at(view.workspace(cx), target, window, cx);
}

/// [zed-webstorm] Цель карандаша для solo diff: правая сторона — сам рабочий
/// файл; только для staged показан индекс, и строку нужно пересчитать.
fn solo_jump_target(solo: &Entity<SoloDiffView>, point: Point, cx: &App) -> Option<JumpTarget> {
    let solo = solo.read(cx);
    let (working_buffer, display_buffer) = solo.working_and_display_buffers();
    let shown_text = (working_buffer != display_buffer).then(|| display_buffer.read(cx).text());
    Some(JumpTarget {
        project_path: solo.working_project_path(cx)?,
        point,
        shown_text,
    })
}

/// [zed-webstorm] Цель карандаша для commit view: рабочая версия того же пути.
fn commit_jump_target(
    commit: &Entity<CommitView>,
    editor: &Entity<Editor>,
    buffer_id: BufferId,
    point: Point,
    cx: &App,
) -> Option<JumpTarget> {
    let buffer = editor.read(cx).buffer().read(cx).buffer(buffer_id)?;
    let buffer = buffer.read(cx);
    let repo_path = RepoPath::from_rel_path(buffer.file()?.path());
    let project_path = commit
        .read(cx)
        .repository()
        .read(cx)
        .repo_path_to_project_path(&repo_path, cx)?;
    Some(JumpTarget {
        project_path,
        point,
        shown_text: Some(buffer.text()),
    })
}

/// [zed-webstorm] Пересчитывает строку старого текста в строку нового по
/// построчному диффу. Внутри изменённого блока — то же смещение от начала
/// блока (с ограничением по его длине).
fn map_row_through_diff(edits: &[(Range<u32>, Range<u32>)], row: u32) -> u32 {
    let mut delta: i64 = 0;
    for (old_rows, new_rows) in edits {
        if row < old_rows.start {
            break;
        }
        if row < old_rows.end {
            let offset = row - old_rows.start;
            let new_len = new_rows.end.saturating_sub(new_rows.start);
            return new_rows.start + offset.min(new_len.saturating_sub(1));
        }
        delta = i64::from(new_rows.end) - i64::from(old_rows.end);
    }
    u32::try_from((i64::from(row) + delta).max(0)).unwrap_or(row)
}

/// [zed-webstorm] Открывает рабочий файл в обычном редакторе и ставит курсор
/// на нужную строку (пересчитанную, если показана другая версия файла).
fn open_working_file_at(
    workspace: WeakEntity<Workspace>,
    target: JumpTarget,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(workspace_entity) = workspace.upgrade() else {
        return;
    };
    let JumpTarget {
        project_path,
        point,
        shown_text,
    } = target;
    let open_task = workspace_entity.update(cx, |workspace, cx| {
        workspace.open_path_preview(project_path, None, true, false, true, window, cx)
    });
    let task = window.spawn(cx, async move |cx| {
        let item = open_task.await?;
        let Some(editor) = item.downcast::<Editor>() else {
            return anyhow::Ok(());
        };
        let working_text = editor.read_with(cx, |editor, cx| {
            editor
                .buffer()
                .read(cx)
                .as_singleton()
                .map(|buffer| buffer.read(cx).text())
        });
        // Построчный дифф может быть долгим на больших файлах — считаем в фоне.
        let row = match (shown_text, working_text) {
            (Some(shown_text), Some(working_text)) => {
                cx.background_spawn(async move {
                    let edits = language::line_diff(&shown_text, &working_text);
                    map_row_through_diff(&edits, point.row)
                })
                .await
            }
            _ => point.row,
        };
        editor.update_in(cx, |editor, window, cx| {
            let Some(buffer) = editor.buffer().read(cx).as_singleton() else {
                return;
            };
            let point = buffer
                .read(cx)
                .snapshot()
                .clip_point(Point::new(row, point.column), Bias::Left);
            editor.go_to_singleton_buffer_point(point, window, cx);
            editor.request_autoscroll(Autoscroll::center(), cx);
        })?;
        anyhow::Ok(())
    });
    task.detach_and_notify_err(workspace, window, cx);
}

// ---------------------------------------------------------------------------
// Тулбар
// ---------------------------------------------------------------------------

/// [zed-webstorm] Тулбар навигации слева: ↑ ↓ ✎ ← → и переключатель split/unified.
pub struct DiffNavigationToolbar {
    view: Option<DiffViewHandle>,
    _subscriptions: Vec<Subscription>,
}

impl DiffNavigationToolbar {
    /// [zed-webstorm] Создаёт пустой тулбар; дифф подхватывается при активации вкладки.
    pub fn new(_: &mut Context<Self>) -> Self {
        Self {
            view: None,
            _subscriptions: Vec::new(),
        }
    }
}

/// [zed-webstorm] Подписки тулбара на дифф и его редактор, чтобы перерисовываться
/// при движении курсора (состояние кнопок, подсказка, счётчик).
fn observe_diff_view<T: 'static>(view: &DiffViewHandle, cx: &mut Context<T>) -> Vec<Subscription> {
    let editor = view.rhs_editor(cx);
    let mut subscriptions = vec![cx.observe(&editor, |_, _, cx| cx.notify())];
    match view {
        DiffViewHandle::Solo(solo) => subscriptions.push(cx.observe(solo, |_, _, cx| cx.notify())),
        DiffViewHandle::Commit(commit) => {
            subscriptions.push(cx.observe(commit, |_, _, cx| cx.notify()))
        }
        DiffViewHandle::WorkingTree(working_tree) => {
            subscriptions.push(cx.observe(working_tree, |_, _, cx| cx.notify()))
        }
    }
    subscriptions
}

impl EventEmitter<ToolbarItemEvent> for DiffNavigationToolbar {}

impl ToolbarItemView for DiffNavigationToolbar {
    fn set_active_pane_item(
        &mut self,
        active_pane_item: Option<&dyn ItemHandle>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        self.view = active_pane_item.and_then(|item| DiffViewHandle::from_item(item, cx));
        self._subscriptions = match &self.view {
            Some(view) => observe_diff_view(view, cx),
            None => Vec::new(),
        };
        if self.view.is_some() {
            ToolbarItemLocation::PrimaryLeft
        } else {
            ToolbarItemLocation::Hidden
        }
    }
}

impl Render for DiffNavigationToolbar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.view.clone() else {
            return gpui::Empty.into_any_element();
        };
        let splittable_editor = view.splittable_editor(cx);
        let focus_handle = splittable_editor.focus_handle(cx);
        let has_differences = difference_count(&view, cx) > 0;
        let file_buttons = file_buttons_state(&view, cx);
        let show_file_buttons = file_buttons.is_some();
        let (has_previous_file, has_next_file) = file_buttons.unwrap_or((false, false));

        h_flex()
            .gap_0p5()
            .child(
                IconButton::new("diff-nav-previous-difference", IconName::ArrowUp)
                    .icon_size(IconSize::Small)
                    .disabled(!has_differences)
                    .tooltip(Tooltip::for_action_title_in(
                        "Previous Difference",
                        &PreviousDifference,
                        &focus_handle,
                    ))
                    .on_click({
                        let view = view.clone();
                        move |_, window, cx| {
                            go_to_difference(view.clone(), Direction::Prev, window, cx)
                        }
                    }),
            )
            .child(
                IconButton::new("diff-nav-next-difference", IconName::ArrowDown)
                    .icon_size(IconSize::Small)
                    .disabled(!has_differences)
                    .tooltip(Tooltip::for_action_title_in(
                        "Next Difference",
                        &NextDifference,
                        &focus_handle,
                    ))
                    .on_click({
                        let view = view.clone();
                        move |_, window, cx| {
                            go_to_difference(view.clone(), Direction::Next, window, cx)
                        }
                    }),
            )
            .child(
                IconButton::new("diff-nav-jump-to-source", IconName::Pencil)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::for_action_title_in(
                        "Jump to Source",
                        &JumpToSource,
                        &focus_handle,
                    ))
                    .on_click({
                        let view = view.clone();
                        move |_, window, cx| jump_to_source(view.clone(), window, cx)
                    }),
            )
            .when(show_file_buttons, |this| {
                this.child(
                    IconButton::new("diff-nav-previous-file", IconName::ArrowLeft)
                        .icon_size(IconSize::Small)
                        .disabled(!has_previous_file)
                        .tooltip(Tooltip::for_action_title_in(
                            "Compare Previous File",
                            &PreviousDiffFile,
                            &focus_handle,
                        ))
                        .on_click({
                            let view = view.clone();
                            move |_, window, cx| {
                                go_to_adjacent_file(
                                    view.clone(),
                                    Direction::Prev,
                                    FileLanding::FirstChange,
                                    window,
                                    cx,
                                )
                            }
                        }),
                )
                .child(
                    IconButton::new("diff-nav-next-file", IconName::ArrowRight)
                        .icon_size(IconSize::Small)
                        .disabled(!has_next_file)
                        .tooltip(Tooltip::for_action_title_in(
                            "Compare Next File",
                            &NextDiffFile,
                            &focus_handle,
                        ))
                        .on_click({
                            let view = view.clone();
                            move |_, window, cx| {
                                go_to_adjacent_file(
                                    view.clone(),
                                    Direction::Next,
                                    FileLanding::FirstChange,
                                    window,
                                    cx,
                                )
                            }
                        }),
                )
            })
            .child(Divider::vertical().mx_1())
            .child(DiffStyleControls::new(splittable_editor))
            .into_any_element()
    }
}

/// [zed-webstorm] Серый счётчик «N differences» справа в тулбаре диффа. Пока
/// взведён переход к соседнему файлу, вместо счётчика показывает подсказку
/// «Press again to go to the next file».
pub struct DiffDifferencesCounter {
    view: Option<DiffViewHandle>,
    _subscriptions: Vec<Subscription>,
}

impl DiffDifferencesCounter {
    /// [zed-webstorm] Создаёт пустой счётчик; дифф подхватывается при активации вкладки.
    pub fn new(_: &mut Context<Self>) -> Self {
        Self {
            view: None,
            _subscriptions: Vec::new(),
        }
    }
}

impl EventEmitter<ToolbarItemEvent> for DiffDifferencesCounter {}

impl ToolbarItemView for DiffDifferencesCounter {
    fn set_active_pane_item(
        &mut self,
        active_pane_item: Option<&dyn ItemHandle>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        self.view = active_pane_item.and_then(|item| DiffViewHandle::from_item(item, cx));
        self._subscriptions = match &self.view {
            Some(view) => observe_diff_view(view, cx),
            None => Vec::new(),
        };
        if self.view.is_some() {
            ToolbarItemLocation::PrimaryRight
        } else {
            ToolbarItemLocation::Hidden
        }
    }
}

impl Render for DiffDifferencesCounter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.view.clone() else {
            return gpui::Empty.into_any_element();
        };

        // Подсказка актуальна, только пока курсор стоит там же, где её взвели.
        let armed_direction = cx
            .try_global::<DiffNavigationHint>()
            .and_then(|hint| hint.0)
            .filter(|armed| armed.view == view.entity_id())
            .filter(|armed| {
                let editor = view.rhs_editor(cx);
                let editor = editor.read(cx);
                let snapshot = editor.buffer().read(cx).snapshot(cx);
                cursor_point(editor, &snapshot) == armed.cursor
            })
            .map(|armed| armed.direction);

        let label = match armed_direction {
            Some(direction) => Label::new(press_again_message(direction))
                .size(LabelSize::Small)
                .color(Color::Accent),
            None => Label::new(difference_count_label(difference_count(&view, cx)))
                .size(LabelSize::Small)
                .color(Color::Muted),
        };

        h_flex().pl_1().child(label).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_map_row_through_diff() {
        // Старый текст: строки 0..10. Вставлены 2 строки перед строкой 3,
        // строка 6 заменена тремя строками.
        let edits = vec![(3..3, 3..5), (6..7, 8..11)];
        assert_eq!(map_row_through_diff(&edits, 0), 0);
        assert_eq!(map_row_through_diff(&edits, 2), 2);
        assert_eq!(map_row_through_diff(&edits, 3), 5);
        assert_eq!(map_row_through_diff(&edits, 5), 7);
        assert_eq!(map_row_through_diff(&edits, 6), 8);
        assert_eq!(map_row_through_diff(&edits, 7), 11);
        // Удалённый блок: строка уходит к началу места удаления.
        let deletion = vec![(2..4, 2..2)];
        assert_eq!(map_row_through_diff(&deletion, 3), 2);
        assert_eq!(map_row_through_diff(&deletion, 5), 3);
    }
}
