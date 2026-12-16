//! [zed-webstorm] Панель «Git» в нижнем доке, как вкладка Log в WebStorm (⌘9):
//! слева дерево веток (поиск, All, HEAD, Local, Remote), справа граф коммитов `GitGraph`
//! с поиском, колонками и деталями коммита. Клик по ветке фильтрует лог, клик по
//! заголовку Local/Remote или папке сворачивает/разворачивает узел.

use std::collections::BTreeMap;

use anyhow::Result;
use collections::HashSet;
use editor::{Editor, EditorEvent};
use git::repository::{Branch, LogSource};
use gpui::{
    Action, App, AsyncWindowContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels,
    SharedString, Subscription, Task, WeakEntity, Window, actions, px,
};
use project::git_store::{GitStore, GitStoreEvent, RepositoryEvent, RepositoryId};
use ui::{ListItem, ListItemSpacing, prelude::*};
use workspace::{
    Workspace,
    dock::{DockPosition, Panel, PanelEvent},
};

use crate::git_graph::GitGraph;

actions!(
    git_log_panel,
    [
        /// [zed-webstorm] Открывает панель Git Log (нижний док) и переводит в неё фокус.
        ToggleFocus,
    ]
);

/// [zed-webstorm] Ключ панели для сохранения состояния дока.
const GIT_LOG_PANEL_KEY: &str = "GitLogPanel";
/// [zed-webstorm] Ширина колонки веток слева, как в WebStorm (≈ 265 px).
const BRANCHES_COLUMN_WIDTH: Pixels = px(260.);
/// [zed-webstorm] Шаг отступа вложенных узлов дерева веток.
const TREE_INDENT_STEP: Pixels = px(12.);
/// [zed-webstorm] Ревизия «текущая ветка» для фильтра HEAD — работает и при detached HEAD.
const HEAD_REVISION: &str = "HEAD";

/// [zed-webstorm] Регистрирует действие открытия панели в каждом новом workspace.
pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(|workspace, _: &ToggleFocus, window, cx| {
            workspace.toggle_panel_focus::<GitLogPanel>(window, cx);
        });
    })
    .detach();
}

/// [zed-webstorm] Группа верхнего уровня в дереве веток.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum BranchGroup {
    Local,
    Remote,
}

impl BranchGroup {
    /// [zed-webstorm] Подпись группы в дереве.
    fn label(self) -> &'static str {
        match self {
            BranchGroup::Local => "Local",
            BranchGroup::Remote => "Remote",
        }
    }

    /// [zed-webstorm] Префикс ключей свёрнутых узлов этой группы.
    fn key_prefix(self) -> &'static str {
        match self {
            BranchGroup::Local => "local",
            BranchGroup::Remote => "remote",
        }
    }
}

/// [zed-webstorm] Что сейчас выбрано слева — определяет фильтр лога.
#[derive(Clone, PartialEq, Eq, Debug)]
enum BranchSelection {
    /// Все ветки (`LogSource::All`).
    All,
    /// Текущая ветка (`HEAD`).
    Head,
    /// Конкретная ветка по полному имени ссылки (`refs/heads/…`, `refs/remotes/…`).
    Branch(SharedString),
}

impl BranchSelection {
    /// [zed-webstorm] Источник лога для графа.
    fn log_source(&self) -> LogSource {
        match self {
            BranchSelection::All => LogSource::All,
            BranchSelection::Head => LogSource::Branch(SharedString::new_static(HEAD_REVISION)),
            BranchSelection::Branch(ref_name) => LogSource::Branch(ref_name.clone()),
        }
    }
}

/// [zed-webstorm] Папка в дереве веток: ветки с `/` раскладываются по папкам,
/// у remote первый сегмент — имя remote (`origin`).
#[derive(Default)]
struct BranchFolder {
    folders: BTreeMap<String, BranchFolder>,
    /// (последний сегмент имени, ветка)
    branches: Vec<(String, Branch)>,
}

impl BranchFolder {
    /// [zed-webstorm] Кладёт ветку в дерево по сегментам имени.
    fn insert(&mut self, segments: &[&str], branch: Branch) {
        match segments {
            [] => {}
            [leaf] => self.branches.push((leaf.to_string(), branch)),
            [folder, rest @ ..] => self
                .folders
                .entry(folder.to_string())
                .or_default()
                .insert(rest, branch),
        }
    }
}

/// [zed-webstorm] Строка плоского представления дерева веток.
enum BranchRow {
    /// Фильтр «все ветки».
    All,
    Head,
    Group {
        group: BranchGroup,
        expanded: bool,
    },
    Folder {
        key: SharedString,
        name: SharedString,
        depth: usize,
        expanded: bool,
    },
    Branch {
        ref_name: SharedString,
        name: SharedString,
        depth: usize,
        is_head: bool,
    },
}

/// [zed-webstorm] Панель Git Log: дерево веток слева и граф коммитов справа.
pub struct GitLogPanel {
    workspace: WeakEntity<Workspace>,
    git_store: Entity<GitStore>,
    focus_handle: FocusHandle,
    position: DockPosition,
    /// Граф коммитов активного репозитория (None — репозитория нет).
    graph: Option<Entity<GitGraph>>,
    graph_repo_id: Option<RepositoryId>,
    branch_filter_editor: Entity<Editor>,
    selection: BranchSelection,
    /// Ключи свёрнутых узлов (`local`, `remote`, `local/feature`, `remote/origin`…).
    collapsed: HashSet<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl GitLogPanel {
    /// [zed-webstorm] Асинхронно создаёт панель для `initialize_panels`.
    pub fn load(
        workspace: WeakEntity<Workspace>,
        cx: AsyncWindowContext,
    ) -> Task<Result<Entity<Self>>> {
        cx.spawn(async move |cx| {
            workspace.update_in(cx, |workspace, window, cx| {
                let workspace_handle = workspace.weak_handle();
                let git_store = workspace.project().read(cx).git_store().clone();
                cx.new(|cx| Self::new(workspace_handle, git_store, window, cx))
            })
        })
    }

    /// [zed-webstorm] Создаёт панель и подписывается на события git-хранилища.
    fn new(
        workspace: WeakEntity<Workspace>,
        git_store: Entity<GitStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let branch_filter_editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text("Branch or tag", window, cx);
            editor
        });

        let mut subscriptions = Vec::new();
        // Перерисовываем дерево при вводе в поле поиска веток
        subscriptions.push(
            cx.subscribe(&branch_filter_editor, |_, _, event: &EditorEvent, cx| {
                if let EditorEvent::BufferEdited = event {
                    cx.notify();
                }
            }),
        );
        subscriptions.push(cx.subscribe_in(
            &git_store,
            window,
            |this, _, event: &GitStoreEvent, window, cx| match event {
                // Сменился активный репозиторий — граф переключаем на него
                GitStoreEvent::ActiveRepositoryChanged(_)
                | GitStoreEvent::RepositoryAdded
                | GitStoreEvent::RepositoryRemoved(_) => {
                    this.sync_active_repository(window, cx);
                }
                // Список веток или HEAD изменились — перерисовываем дерево веток
                GitStoreEvent::RepositoryUpdated(
                    repo_id,
                    RepositoryEvent::BranchListChanged | RepositoryEvent::HeadChanged,
                    _,
                ) if Some(*repo_id) == this.graph_repo_id => {
                    cx.notify();
                }
                _ => {}
            },
        ));

        let mut this = Self {
            workspace,
            git_store,
            focus_handle: cx.focus_handle(),
            position: DockPosition::Bottom,
            graph: None,
            graph_repo_id: None,
            branch_filter_editor,
            selection: BranchSelection::All,
            collapsed: HashSet::default(),
            _subscriptions: subscriptions,
        };
        this.sync_active_repository(window, cx);
        this
    }

    /// [zed-webstorm] Приводит граф к активному репозиторию: создаёт его при первом
    /// появлении репозитория, переключает при смене, убирает, если репозитория нет.
    fn sync_active_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active_repo_id = self
            .git_store
            .read(cx)
            .active_repository()
            .map(|repo| repo.read(cx).id);

        if active_repo_id == self.graph_repo_id {
            return;
        }
        self.graph_repo_id = active_repo_id;
        // Ветки другого репозитория к новому не относятся — фильтр сбрасываем
        self.selection = BranchSelection::All;

        match (active_repo_id, self.graph.clone()) {
            (Some(repo_id), Some(graph)) => {
                graph.update(cx, |graph, cx| {
                    graph.set_repo_id(repo_id, cx);
                    graph.set_log_source(LogSource::All, cx);
                });
            }
            (Some(repo_id), None) => {
                let git_store = self.git_store.clone();
                let workspace = self.workspace.clone();
                self.graph = Some(cx.new(|cx| {
                    GitGraph::new(
                        repo_id,
                        git_store,
                        workspace,
                        Some(LogSource::All),
                        window,
                        cx,
                    )
                }));
            }
            (None, _) => {
                self.graph = None;
            }
        }
        cx.notify();
    }

    /// [zed-webstorm] Выбирает узел слева и фильтрует по нему граф.
    fn select(&mut self, selection: BranchSelection, cx: &mut Context<Self>) {
        if let Some(graph) = &self.graph {
            let log_source = selection.log_source();
            graph.update(cx, |graph, cx| graph.set_log_source(log_source, cx));
        }
        self.selection = selection;
        cx.notify();
    }

    /// [zed-webstorm] Граф панели — уведомление после pull фильтрует его по пришедшим коммитам.
    pub(crate) fn graph(&self) -> Option<Entity<GitGraph>> {
        self.graph.clone()
    }

    /// [zed-webstorm] Сворачивает/разворачивает узел дерева веток.
    fn toggle_collapsed(&mut self, key: SharedString, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        cx.notify();
    }

    /// [zed-webstorm] Строит плоский список строк дерева веток с учётом поиска и свёрнутых узлов.
    fn branch_rows(&self, cx: &App) -> Vec<BranchRow> {
        let Some(repository) = self
            .graph_repo_id
            .and_then(|repo_id| self.git_store.read(cx).repositories().get(&repo_id))
        else {
            return Vec::new();
        };

        let query = self.branch_filter_editor.read(cx).text(cx).to_lowercase();
        let query = query.trim();
        // При поиске показываем всё развёрнутым, иначе найденное было бы не видно
        let is_filtering = !query.is_empty();

        let mut local = BranchFolder::default();
        let mut remote = BranchFolder::default();
        for branch in repository.read(cx).branch_list.iter() {
            let name = branch.name().to_string();
            if is_filtering && !name.to_lowercase().contains(query) {
                continue;
            }
            let segments: Vec<&str> = name.split('/').filter(|s| !s.is_empty()).collect();
            if branch.is_remote() {
                remote.insert(&segments, branch.clone());
            } else {
                local.insert(&segments, branch.clone());
            }
        }

        let mut rows = Vec::new();
        if !is_filtering {
            rows.push(BranchRow::All);
            rows.push(BranchRow::Head);
        }
        for (group, folder) in [(BranchGroup::Local, local), (BranchGroup::Remote, remote)] {
            if is_filtering && folder.folders.is_empty() && folder.branches.is_empty() {
                continue;
            }
            let key = SharedString::new_static(group.key_prefix());
            let expanded = is_filtering || !self.collapsed.contains(&key);
            rows.push(BranchRow::Group { group, expanded });
            if expanded {
                self.flatten_folder(folder, group.key_prefix(), 1, is_filtering, &mut rows);
            }
        }
        rows
    }

    /// [zed-webstorm] Рекурсивно разворачивает папку в строки: сначала папки, потом ветки.
    fn flatten_folder(
        &self,
        folder: BranchFolder,
        key_prefix: &str,
        depth: usize,
        is_filtering: bool,
        rows: &mut Vec<BranchRow>,
    ) {
        for (name, child) in folder.folders {
            let key: SharedString = format!("{key_prefix}/{name}").into();
            let expanded = is_filtering || !self.collapsed.contains(&key);
            rows.push(BranchRow::Folder {
                key: key.clone(),
                name: name.into(),
                depth,
                expanded,
            });
            if expanded {
                self.flatten_folder(child, &key, depth + 1, is_filtering, rows);
            }
        }
        let mut branches = folder.branches;
        branches.sort_by(|(a, _), (b, _)| a.cmp(b));
        for (name, branch) in branches {
            rows.push(BranchRow::Branch {
                ref_name: branch.ref_name.clone(),
                name: name.into(),
                depth,
                is_head: branch.is_head,
            });
        }
    }

    /// [zed-webstorm] Рисует одну строку дерева веток.
    fn render_row(&self, ix: usize, row: BranchRow, cx: &mut Context<Self>) -> AnyElement {
        match row {
            BranchRow::All => ListItem::new(("git-log-all", ix))
                .spacing(ListItemSpacing::Sparse)
                .toggle_state(self.selection == BranchSelection::All)
                .start_slot(
                    Icon::new(IconName::ListTree)
                        .size(IconSize::Small)
                        .color(Color::Muted),
                )
                .child(Label::new("All Branches").size(LabelSize::Small))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.select(BranchSelection::All, cx);
                }))
                .into_any_element(),
            BranchRow::Head => {
                let current_branch = self
                    .graph_repo_id
                    .and_then(|repo_id| self.git_store.read(cx).repositories().get(&repo_id))
                    .and_then(|repo| repo.read(cx).branch.as_ref().map(|b| b.name().to_string()));
                ListItem::new(("git-log-head", ix))
                    .spacing(ListItemSpacing::Sparse)
                    .toggle_state(self.selection == BranchSelection::Head)
                    .start_slot(
                        Icon::new(IconName::GitBranch)
                            .size(IconSize::Small)
                            .color(Color::Muted),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(Label::new("HEAD (Current Branch)").size(LabelSize::Small))
                            .when_some(current_branch, |this, name| {
                                this.child(
                                    Label::new(name).size(LabelSize::Small).color(Color::Muted),
                                )
                            }),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select(BranchSelection::Head, cx);
                    }))
                    .into_any_element()
            }
            BranchRow::Group { group, expanded } => {
                let key = SharedString::new_static(group.key_prefix());
                ListItem::new(("git-log-group", ix))
                    .spacing(ListItemSpacing::Sparse)
                    .toggle(expanded)
                    // Шеврон ▸/▾ виден всегда, а не только при наведении, как в дереве WebStorm
                    .always_show_disclosure_icon(true)
                    .on_toggle(cx.listener({
                        let key = key.clone();
                        move |this, _, _, cx| this.toggle_collapsed(key.clone(), cx)
                    }))
                    .child(Label::new(group.label()).size(LabelSize::Small))
                    // Клик по заголовку группы, как в WebStorm, сворачивает/разворачивает её;
                    // фильтр «все ветки» — отдельный узел All Branches
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_collapsed(key.clone(), cx);
                    }))
                    .into_any_element()
            }
            BranchRow::Folder {
                key,
                name,
                depth,
                expanded,
            } => ListItem::new(("git-log-folder", ix))
                .spacing(ListItemSpacing::Sparse)
                .indent_level(depth)
                .indent_step_size(TREE_INDENT_STEP)
                .toggle(expanded)
                .always_show_disclosure_icon(true)
                .on_toggle(cx.listener({
                    let key = key.clone();
                    move |this, _, _, cx| this.toggle_collapsed(key.clone(), cx)
                }))
                .start_slot(
                    Icon::new(if expanded {
                        IconName::FolderOpen
                    } else {
                        IconName::Folder
                    })
                    .size(IconSize::Small)
                    .color(Color::Muted),
                )
                .child(Label::new(name).size(LabelSize::Small))
                // Клик по папке тоже сворачивает/разворачивает её
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_collapsed(key.clone(), cx);
                }))
                .into_any_element(),
            BranchRow::Branch {
                ref_name,
                name,
                depth,
                is_head,
            } => {
                let selection = BranchSelection::Branch(ref_name);
                let is_selected = self.selection == selection;
                ListItem::new(("git-log-branch", ix))
                    .spacing(ListItemSpacing::Sparse)
                    .indent_level(depth)
                    .indent_step_size(TREE_INDENT_STEP)
                    // Отступ под шеврон, чтобы ветки стояли ровно с папками
                    .toggle(None)
                    .toggle_state(is_selected)
                    .start_slot(
                        Icon::new(IconName::GitBranch)
                            .size(IconSize::Small)
                            .color(if is_head { Color::Accent } else { Color::Muted }),
                    )
                    .child(
                        Label::new(name)
                            .size(LabelSize::Small)
                            .when(is_head, |label| label.color(Color::Accent)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select(selection.clone(), cx);
                    }))
                    .into_any_element()
            }
        }
    }

    /// [zed-webstorm] Колонка веток: поле поиска и дерево.
    fn render_branches_column(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.branch_rows(cx);
        let elements: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(ix, row)| self.render_row(ix, row, cx))
            .collect();

        v_flex()
            .w(BRANCHES_COLUMN_WIDTH)
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(cx.theme().colors().border)
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .border_b_1()
                    .border_color(cx.theme().colors().border_variant)
                    .child(
                        Icon::new(IconName::MagnifyingGlass)
                            .size(IconSize::Small)
                            .color(Color::Muted),
                    )
                    .child(div().flex_1().child(self.branch_filter_editor.clone())),
            )
            .child(
                v_flex()
                    .id("git-log-branches")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py_1()
                    .children(elements),
            )
    }
}

impl EventEmitter<PanelEvent> for GitLogPanel {}

impl Focusable for GitLogPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for GitLogPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.graph.clone() {
            Some(graph) => h_flex()
                .size_full()
                .child(self.render_branches_column(cx))
                .child(div().flex_1().min_w_0().h_full().child(graph))
                .into_any_element(),
            None => h_flex()
                .size_full()
                .justify_center()
                .child(Label::new("No Git repository in this project").color(Color::Muted))
                .into_any_element(),
        };

        v_flex()
            .key_context("GitLogPanel")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().colors().panel_background)
            .child(content)
    }
}

impl Panel for GitLogPanel {
    fn persistent_name() -> &'static str {
        GIT_LOG_PANEL_KEY
    }

    fn panel_key() -> &'static str {
        GIT_LOG_PANEL_KEY
    }

    fn position(&self, _window: &Window, _cx: &App) -> DockPosition {
        self.position
    }

    fn position_is_valid(&self, _position: DockPosition) -> bool {
        true
    }

    fn set_position(
        &mut self,
        position: DockPosition,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.position = position;
        cx.notify();
    }

    fn default_size(&self, _window: &Window, _cx: &App) -> Pixels {
        // Нижняя панель ≈ треть окна, как в WebStorm
        match self.position {
            DockPosition::Bottom => px(300.),
            DockPosition::Left | DockPosition::Right => px(600.),
        }
    }

    fn icon(&self, _window: &Window, _cx: &App) -> Option<IconName> {
        Some(IconName::GitBranch)
    }

    fn icon_tooltip(&self, _window: &Window, _cx: &App) -> Option<&'static str> {
        Some("Git")
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleFocus)
    }

    fn activation_priority(&self) -> u32 {
        8
    }
}
