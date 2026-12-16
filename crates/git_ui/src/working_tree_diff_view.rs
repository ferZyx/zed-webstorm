//! [zed-webstorm] Вкладка side-by-side диффа одного файла из панели
//! «Changes Between <ветка> and Working Tree» (`working_tree_compare_panel`): слева версия
//! файла в вершине ветки (только чтение), справа рабочий файл (редактируется). При
//! «Swap branches» стороны меняются: слева рабочий файл, справа версия ветки (обе только
//! для чтения). Тулбар навигации (↑↓, ✎, ←/→ по файлам панели, «N differences») —
//! общий, из `diff_navigation`.
//!
//! Вкладка одна на панель: переход к другому файлу (клик в панели, ←/→, повторное ↓ на
//! последнем изменении) заменяет содержимое на месте, как в WebStorm.

use std::{
    any::{Any, TypeId},
    sync::Arc,
};

use anyhow::{Context as _, Result};
use buffer_diff::BufferDiff;
use editor::{
    Direction, Editor, EditorEvent, EditorSettings, HiddenDiffHunkRenderer, SplittableEditor,
};
use git::repository::RepoPath;
use gpui::{
    App, AppContext as _, AsyncApp, Context, Entity, EntityId, EventEmitter, FocusHandle,
    Focusable, IntoElement, Render, SharedString, Task, WeakEntity, Window,
};
use language::{Buffer, Capability, Point};
use multi_buffer::{MultiBuffer, PathKey};
use project::{Project, ProjectPath, git_store::Repository};
use settings::Settings as _;
use ui::prelude::*;
use util::paths::PathStyle;
use workspace::{
    Item, ItemHandle as _, ItemNavHistory, ToolbarItemLocation, Workspace,
    item::{ItemEvent, SaveOptions},
    searchable::SearchableItemHandle,
};

use crate::working_tree_compare_panel::{CompareEntry, CompareStatus, WorkingTreeComparePanel};

/// [zed-webstorm] Что сравниваем: репозиторий, ветка и направление.
#[derive(Clone)]
pub(crate) struct CompareSource {
    pub(crate) repository: Entity<Repository>,
    pub(crate) branch: SharedString,
    /// «Swap branches»: справа версия ветки, слева рабочий файл.
    pub(crate) swapped: bool,
}

/// [zed-webstorm] Загруженный дифф одного файла.
struct LoadedFileDiff {
    /// Рабочий буфер файла (держим, чтобы GitStore не сбросил состояние диффа).
    working_buffer: Entity<Buffer>,
    /// Буфер правой стороны: рабочий файл или (при «Swap branches») версия ветки.
    display_buffer: Entity<Buffer>,
    diff: Entity<BufferDiff>,
}

/// [zed-webstorm] Загружает дифф файла «вершина ветки ↔ рабочий каталог».
async fn load_file_diff(
    project: Entity<Project>,
    source: CompareSource,
    entry: CompareEntry,
    cx: &mut AsyncApp,
) -> Result<LoadedFileDiff> {
    let project_path = source
        .repository
        .read_with(cx, |repository, cx| {
            repository.repo_path_to_project_path(&entry.repo_path, cx)
        })
        .with_context(|| format!("could not resolve repository path {:?}", entry.repo_path))?;
    let working_buffer = project
        .update(cx, |project, cx| project.open_buffer(project_path, cx))
        .await?;
    let git_store = project.read_with(cx, |project, _| project.git_store().clone());
    let diff = match entry.branch_base {
        crate::working_tree_compare_panel::BranchBase::Head => {
            git_store
                .update(cx, |git_store, cx| {
                    git_store.open_uncommitted_diff(working_buffer.clone(), cx)
                })
                .await?
        }
        crate::working_tree_compare_panel::BranchBase::Blob(oid) => {
            git_store
                .update(cx, |git_store, cx| {
                    git_store.open_diff_since(
                        oid,
                        working_buffer.clone(),
                        source.repository.clone(),
                        cx,
                    )
                })
                .await?
        }
    };
    if !source.swapped {
        return Ok(LoadedFileDiff {
            display_buffer: working_buffer.clone(),
            working_buffer,
            diff,
        });
    }

    // Обратное направление: справа неизменяемая копия версии ветки, базой диффа служит
    // текст рабочего файла на момент открытия.
    let (branch_text, working_text, language, language_registry) = cx.update(|cx| {
        let branch_text = diff.read(cx).base_text_string(cx).unwrap_or_default();
        let buffer = working_buffer.read(cx);
        (
            branch_text,
            buffer.text(),
            buffer.language().cloned(),
            buffer.language_registry(),
        )
    });
    let branch_buffer = cx.new(|cx| {
        let mut buffer = Buffer::local(branch_text, cx);
        if let Some(language_registry) = language_registry.clone() {
            buffer.set_language_registry(language_registry);
        }
        buffer.set_language_async(language.clone(), cx);
        buffer.set_capability(Capability::ReadOnly, cx);
        buffer
    });
    let branch_snapshot = branch_buffer.read_with(cx, |buffer, _| buffer.snapshot());
    let working_exists = entry.status != CompareStatus::Deleted;
    let swapped_diff =
        cx.new(|cx| BufferDiff::new(&branch_snapshot, language, language_registry, cx));
    swapped_diff
        .update(cx, |diff, cx| {
            diff.set_base_text(
                working_exists.then(|| Arc::from(working_text)),
                branch_snapshot.text.clone(),
                cx,
            )
        })
        .await;
    Ok(LoadedFileDiff {
        working_buffer,
        display_buffer: branch_buffer,
        diff: swapped_diff,
    })
}

/// [zed-webstorm] Вкладка диффа файла «вершина ветки ↔ рабочий каталог».
pub struct WorkingTreeDiffView {
    panel: WeakEntity<WorkingTreeComparePanel>,
    panel_entity_id: EntityId,
    source: CompareSource,
    entry: CompareEntry,
    loaded: LoadedFileDiff,
    editor: Entity<SplittableEditor>,
    workspace: WeakEntity<Workspace>,
    /// Номер последней загрузки: результат более старой загрузки не применяем.
    load_generation: usize,
}

impl WorkingTreeDiffView {
    /// [zed-webstorm] Показывает файл во вкладке диффа панели: переиспользует открытую
    /// вкладку или создаёт новую.
    pub(crate) fn open_or_update(
        workspace: WeakEntity<Workspace>,
        panel: Entity<WorkingTreeComparePanel>,
        source: CompareSource,
        entry: CompareEntry,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Entity<Self>>> {
        let Some(workspace_entity) = workspace.upgrade() else {
            return Task::ready(Err(anyhow::anyhow!("workspace was dropped")));
        };
        let panel_entity_id = panel.entity_id();
        let existing = workspace_entity
            .read(cx)
            .items_of_type::<Self>(cx)
            .find(|view| view.read(cx).panel_entity_id == panel_entity_id);
        if let Some(existing) = existing {
            workspace_entity.update(cx, |workspace, cx| {
                workspace.activate_item(&existing, true, false, window, cx);
            });
            let task = existing.update(cx, |view, cx| view.set_entry(source, entry, window, cx));
            return window.spawn(cx, async move |_| {
                task.await?;
                Ok(existing)
            });
        }

        let project = workspace_entity.read(cx).project().clone();
        let panel = panel.downgrade();
        window.spawn(cx, async move |cx| {
            let loaded = load_file_diff(project.clone(), source.clone(), entry.clone(), cx).await?;
            workspace_entity.update_in(cx, |workspace, window, cx| {
                let workspace_handle = cx.entity();
                let view = cx.new(|cx| {
                    Self::new(
                        project,
                        panel,
                        panel_entity_id,
                        source,
                        entry,
                        loaded,
                        workspace_handle,
                        window,
                        cx,
                    )
                });
                workspace.add_item_to_active_pane(Box::new(view.clone()), None, true, window, cx);
                view
            })
        })
    }

    /// [zed-webstorm] Создаёт вкладку с загруженным диффом.
    fn new(
        project: Entity<Project>,
        panel: WeakEntity<WorkingTreeComparePanel>,
        panel_entity_id: EntityId,
        source: CompareSource,
        entry: CompareEntry,
        loaded: LoadedFileDiff,
        workspace: Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let multibuffer = cx.new(|cx| {
            let mut multibuffer = MultiBuffer::without_headers(Capability::ReadWrite);
            let range = Point::zero()..loaded.display_buffer.read(cx).max_point();
            multibuffer.set_excerpts_for_buffer(loaded.display_buffer.clone(), [range], 0, cx);
            multibuffer.add_diff(loaded.diff.clone(), cx);
            multibuffer
        });
        let editor = cx.new(|cx| {
            let editor = SplittableEditor::new(
                EditorSettings::get_global(cx).diff_view_style,
                multibuffer,
                project,
                workspace.clone(),
                window,
                cx,
            );
            // Кнопки Stage/Restore у изменений для сравнения с веткой не имеют смысла.
            editor.set_diff_hunk_renderer(Some(Arc::new(HiddenDiffHunkRenderer)), cx);
            editor.rhs_editor().update(cx, |editor, cx| {
                editor.set_read_only(source.swapped);
                editor.set_should_serialize(false, cx);
                let snapshot = editor.snapshot(window, cx);
                editor.go_to_hunk_before_or_after_position(
                    &snapshot,
                    Point::new(0, 0),
                    Direction::Next,
                    true,
                    window,
                    cx,
                );
            });
            editor
        });
        Self {
            panel,
            panel_entity_id,
            source,
            entry,
            loaded,
            editor,
            workspace: workspace.downgrade(),
            load_generation: 0,
        }
    }

    /// [zed-webstorm] Загружает и показывает другой файл (или тот же в другом направлении).
    pub(crate) fn set_entry(
        &mut self,
        source: CompareSource,
        entry: CompareEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let Some(workspace) = self.workspace.upgrade() else {
            return Task::ready(Err(anyhow::anyhow!("workspace was dropped")));
        };
        let project = workspace.read(cx).project().clone();
        self.load_generation += 1;
        let generation = self.load_generation;
        cx.spawn_in(window, async move |this, cx| {
            let loaded = load_file_diff(project, source.clone(), entry.clone(), cx).await?;
            this.update_in(cx, |this, window, cx| {
                if this.load_generation == generation {
                    this.apply_loaded(source, entry, loaded, window, cx);
                }
            })
        })
    }

    /// [zed-webstorm] Заменяет содержимое вкладки загруженным диффом на месте, чтобы
    /// тулбары, подписанные на редактор, продолжали работать.
    fn apply_loaded(
        &mut self,
        source: CompareSource,
        entry: CompareEntry,
        loaded: LoadedFileDiff,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous_path = PathKey::for_buffer(&self.loaded.display_buffer, cx);
        let display_buffer = loaded.display_buffer.clone();
        let range = Point::zero()..display_buffer.read(cx).max_point();
        let diff = loaded.diff.clone();
        let read_only = source.swapped;
        self.editor.update(cx, |editor, cx| {
            editor.remove_excerpts_for_path(previous_path, cx);
            editor.update_excerpts_for_path(
                PathKey::for_buffer(&display_buffer, cx),
                display_buffer,
                vec![range],
                0,
                diff,
                cx,
            );
            editor.rhs_editor().update(cx, |editor, cx| {
                editor.set_read_only(read_only);
                let snapshot = editor.snapshot(window, cx);
                editor.go_to_hunk_before_or_after_position(
                    &snapshot,
                    Point::new(0, 0),
                    Direction::Next,
                    true,
                    window,
                    cx,
                );
            });
        });
        let repo_path = entry.repo_path.clone();
        self.source = source;
        self.entry = entry;
        self.loaded = loaded;
        self.panel
            .update(cx, |panel, cx| panel.set_selected_path(repo_path, cx))
            .ok();
        cx.emit(EditorEvent::TitleChanged);
        cx.notify();
    }

    /// [zed-webstorm] Соседний файл панели в порядке дерева.
    pub(crate) fn adjacent_entry(&self, direction: Direction, cx: &App) -> Option<CompareEntry> {
        self.panel
            .upgrade()?
            .read(cx)
            .adjacent_entry(&self.entry.repo_path, direction)
    }

    /// [zed-webstorm] Число файлов в сравнении (кнопки ←/→ скрыты, если файл один).
    pub(crate) fn entry_count(&self, cx: &App) -> usize {
        self.panel
            .upgrade()
            .map(|panel| panel.read(cx).navigation_entries().len())
            .unwrap_or(0)
    }

    /// [zed-webstorm] Открывает соседний файл панели в этой же вкладке. `None`, если
    /// соседнего файла нет.
    pub(crate) fn open_adjacent(
        &mut self,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<()>>> {
        let entry = self.adjacent_entry(direction, cx)?;
        let source = self
            .panel
            .upgrade()
            .and_then(|panel| panel.read(cx).source())
            .unwrap_or_else(|| self.source.clone());
        Some(self.set_entry(source, entry, window, cx))
    }

    /// [zed-webstorm] Редактор диффа.
    pub(crate) fn splittable_editor(&self) -> &Entity<SplittableEditor> {
        &self.editor
    }

    /// [zed-webstorm] Рабочее пространство вкладки.
    pub(crate) fn workspace_handle(&self) -> &WeakEntity<Workspace> {
        &self.workspace
    }

    /// [zed-webstorm] Путь показанного файла в репозитории.
    pub(crate) fn repo_path(&self) -> &RepoPath {
        &self.entry.repo_path
    }

    /// [zed-webstorm] Панель, которой принадлежит вкладка.
    pub(crate) fn panel_entity_id(&self) -> EntityId {
        self.panel_entity_id
    }

    /// [zed-webstorm] Путь рабочего файла в проекте — для ✎ Jump to Source.
    pub(crate) fn working_project_path(&self, cx: &App) -> Option<ProjectPath> {
        self.source
            .repository
            .read(cx)
            .repo_path_to_project_path(&self.entry.repo_path, cx)
    }

    /// [zed-webstorm] Текст правой стороны, если там не рабочий файл (при «Swap branches»
    /// справа версия ветки) — для пересчёта строки в ✎ Jump to Source.
    pub(crate) fn shown_text_if_not_working(&self, cx: &App) -> Option<String> {
        (self.loaded.display_buffer != self.loaded.working_buffer)
            .then(|| self.loaded.display_buffer.read(cx).text())
    }

    /// [zed-webstorm] Имя файла для заголовка вкладки.
    fn file_name(&self) -> String {
        self.entry
            .repo_path
            .file_name()
            .map(|name| name.to_string())
            .unwrap_or_else(|| {
                self.entry
                    .repo_path
                    .as_ref()
                    .display(PathStyle::local())
                    .into_owned()
            })
    }
}

impl EventEmitter<EditorEvent> for WorkingTreeDiffView {}

impl Focusable for WorkingTreeDiffView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Item for WorkingTreeDiffView {
    type Event = EditorEvent;

    fn tab_icon(&self, _window: &Window, _cx: &App) -> Option<Icon> {
        Some(Icon::new(IconName::Diff).color(Color::Muted))
    }

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        format!("Changes: {}", self.file_name()).into()
    }

    fn tab_tooltip_text(&self, _cx: &App) -> Option<SharedString> {
        let path = self
            .entry
            .repo_path
            .as_ref()
            .display(PathStyle::local())
            .into_owned();
        Some(format!("{path} ({} ↔ working tree)", self.source.branch).into())
    }

    fn to_item_events(event: &EditorEvent, f: &mut dyn FnMut(ItemEvent)) {
        Editor::to_item_events(event, f)
    }

    fn telemetry_event_text(&self) -> Option<&'static str> {
        None
    }

    fn deactivated(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.deactivated(window, cx);
    }

    fn act_as_type<'a>(
        &'a self,
        type_id: TypeId,
        self_handle: &'a Entity<Self>,
        cx: &'a App,
    ) -> Option<gpui::AnyEntity> {
        if type_id == TypeId::of::<Self>() {
            Some(self_handle.clone().into())
        } else if type_id == TypeId::of::<SplittableEditor>() {
            None
        } else {
            self.editor.act_as_type(type_id, cx)
        }
    }

    fn as_searchable(&self, _: &Entity<Self>, _: &App) -> Option<Box<dyn SearchableItemHandle>> {
        Some(Box::new(self.editor.clone()))
    }

    fn for_each_project_item(
        &self,
        cx: &App,
        f: &mut dyn FnMut(gpui::EntityId, &dyn project::ProjectItem),
    ) {
        self.editor.for_each_project_item(cx, f)
    }

    fn active_project_path(&self, cx: &App) -> Option<ProjectPath> {
        self.working_project_path(cx)
    }

    fn set_nav_history(
        &mut self,
        nav_history: ItemNavHistory,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.update(cx, |editor, cx| {
            editor.rhs_editor().update(cx, |editor, _| {
                editor.set_nav_history(Some(nav_history));
            })
        });
    }

    fn navigate(
        &mut self,
        data: Arc<dyn Any + Send>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.editor.update(cx, |editor, cx| {
            editor
                .rhs_editor()
                .update(cx, |editor, cx| editor.navigate(data, window, cx))
        })
    }

    fn breadcrumb_location(&self, _: &App) -> ToolbarItemLocation {
        ToolbarItemLocation::Hidden
    }

    fn added_to_workspace(
        &mut self,
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.update(cx, |editor, cx| {
            editor.rhs_editor().update(cx, |editor, cx| {
                editor.added_to_workspace(workspace, window, cx)
            })
        });
    }

    fn can_save(&self, cx: &App) -> bool {
        self.editor.read(cx).rhs_editor().read(cx).can_save(cx)
    }

    fn save(
        &mut self,
        options: SaveOptions,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        self.editor.save(options, project, window, cx)
    }
}

impl Render for WorkingTreeDiffView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Тот же контекст клавиш, что у solo diff: F7/⇧F7 и т.п. работают одинаково.
        div()
            .key_context("SoloDiff")
            .size_full()
            .child(self.editor.clone())
    }
}
