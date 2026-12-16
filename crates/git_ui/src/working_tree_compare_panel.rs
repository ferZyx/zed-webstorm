//! [zed-webstorm] Панель «Changes Between <ветка> and Working Tree» в левом доке, как
//! «Show Diff with Working Tree» в WebStorm: сверху текст «Difference between current
//! working tree on <текущая> and files in <ветка>» и ссылка «Swap branches», тулбар
//! (Refresh, Expand All, Collapse All), ниже дерево файлов, отличающихся между рабочим
//! каталогом и ВЕРШИНОЙ выбранной ветки (не merge-base), со счётчиками «N files» у папок.
//! Клик по файлу открывает side-by-side дифф во вкладке редактора
//! (`working_tree_diff_view::WorkingTreeDiffView`).
//!
//! Панель добавляется в док лениво, при первом сравнении, и кнопка на полоске дока
//! видна, только пока сравнение открыто (`icon()` возвращает `None` без сравнения).

use std::collections::BTreeMap;
use std::ops::Range;
use std::time::Duration;

use anyhow::Context as _;
use collections::{HashMap, HashSet};
use editor::Direction;
use file_icons::FileIcons;
use git::{
    repository::RepoPath,
    status::{DiffTreeType, FileStatus, StatusCode, TreeDiff, TreeDiffStatus},
};
use gpui::{
    Action, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Pixels,
    SharedString, Subscription, Task, UniformListScrollHandle, WeakEntity, Window, actions, px,
    uniform_list,
};
use project::git_store::{GitStoreEvent, Repository, RepositoryEvent};
use ui::{ListItem, ListItemSpacing, Tooltip, prelude::*};
use util::ResultExt as _;
use workspace::{
    Workspace,
    dock::{DockPosition, Panel, PanelEvent},
    notifications::NotifyTaskExt as _,
};

use crate::working_tree_diff_view::{CompareSource, WorkingTreeDiffView};

actions!(
    git,
    [
        /// [zed-webstorm] Show Diff with Working Tree: сравнить рабочий каталог с вершиной
        /// ветки по умолчанию (main/master). Из меню ветки в попапе веток сравнение
        /// открывается с выбранной веткой.
        ShowDiffWithWorkingTree,
    ]
);

actions!(
    working_tree_compare_panel,
    [
        /// [zed-webstorm] Открывает панель сравнения с рабочим деревом и переводит в неё фокус.
        ToggleFocus,
    ]
);

/// [zed-webstorm] Ключ панели для сохранения состояния дока.
const PANEL_KEY: &str = "WorkingTreeComparePanel";
/// [zed-webstorm] Шаг отступа вложенных узлов дерева.
const TREE_INDENT_STEP: Pixels = px(12.);
/// [zed-webstorm] Задержка перед пересчётом списка после изменений в репозитории:
/// статусы меняются пачками (сохранение, checkout), пересчитываем один раз.
const RELOAD_DEBOUNCE: Duration = Duration::from_millis(300);
/// [zed-webstorm] Ключ корневого узла дерева в наборе свёрнутых папок.
const ROOT_KEY: &str = "";

/// [zed-webstorm] Регистрирует действия панели в каждом новом workspace.
pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(|workspace, _: &ToggleFocus, window, cx| {
            workspace.toggle_panel_focus::<WorkingTreeComparePanel>(window, cx);
        });
        workspace.register_action(|workspace, _: &ShowDiffWithWorkingTree, window, cx| {
            compare_with_default_branch(workspace, window, cx);
        });
    })
    .detach();
}

/// [zed-webstorm] Действие из палитры: сравнение с веткой по умолчанию активного репозитория.
fn compare_with_default_branch(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(repository) = workspace
        .project()
        .read(cx)
        .git_store()
        .read(cx)
        .active_repository()
    else {
        return;
    };
    let default_branch = repository.update(cx, |repository, _| repository.default_branch(false));
    let task = cx.spawn_in(window, async move |workspace, cx| {
        let branch = default_branch
            .await??
            .context("the repository has no default branch")?;
        workspace.update_in(cx, |workspace, window, cx| {
            WorkingTreeComparePanel::deploy(workspace, repository, branch, window, cx);
        })?;
        anyhow::Ok(())
    });
    task.detach_and_notify_err(workspace.weak_handle(), window, cx);
}

/// [zed-webstorm] Как файл отличается в направлении «ветка → рабочий каталог».
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompareStatus {
    /// Файла нет в ветке, есть в рабочем каталоге.
    Added,
    /// Файл есть и там, и там.
    Modified,
    /// Файл есть в ветке, в рабочем каталоге его нет.
    Deleted,
}

impl CompareStatus {
    /// [zed-webstorm] Статус при обратном направлении сравнения («Swap branches»).
    fn reversed(self) -> Self {
        match self {
            CompareStatus::Added => CompareStatus::Deleted,
            CompareStatus::Modified => CompareStatus::Modified,
            CompareStatus::Deleted => CompareStatus::Added,
        }
    }

    /// [zed-webstorm] Git-цвет имени файла в дереве.
    fn color(self) -> Color {
        match self {
            CompareStatus::Added => Color::Created,
            CompareStatus::Modified => Color::Modified,
            CompareStatus::Deleted => Color::Deleted,
        }
    }
}

/// [zed-webstorm] Откуда брать версию файла в ветке.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BranchBase {
    /// Коммиты между веткой и HEAD файл не меняли: версия в ветке совпадает с HEAD,
    /// дифф — обычный «незакоммиченные изменения».
    Head,
    /// Версия в ветке — конкретный blob (`None` — файла в ветке нет).
    Blob(Option<git::Oid>),
}

/// [zed-webstorm] Файл, отличающийся между рабочим каталогом и вершиной ветки.
#[derive(Clone, Debug)]
pub(crate) struct CompareEntry {
    pub(crate) repo_path: RepoPath,
    /// Статус в направлении «ветка → рабочий каталог» (без учёта «Swap branches»).
    pub(crate) status: CompareStatus,
    pub(crate) branch_base: BranchBase,
}

/// [zed-webstorm] Есть ли файл в HEAD, судя по статусу рабочего каталога относительно HEAD.
fn exists_in_head(status: FileStatus) -> bool {
    match status {
        FileStatus::Untracked | FileStatus::Ignored => false,
        FileStatus::Unmerged(_) => true,
        FileStatus::Tracked(tracked) => tracked.index_status != StatusCode::Added,
    }
}

/// [zed-webstorm] Есть ли файл на диске, судя по статусу относительно HEAD.
fn exists_in_worktree(status: FileStatus) -> bool {
    match status {
        FileStatus::Untracked | FileStatus::Unmerged(_) | FileStatus::Ignored => true,
        FileStatus::Tracked(tracked) => {
            tracked.worktree_status != StatusCode::Deleted
                && !(tracked.index_status == StatusCode::Deleted
                    && tracked.worktree_status == StatusCode::Unmodified)
        }
    }
}

/// [zed-webstorm] Список файлов «вершина ветки ↔ рабочий каталог».
///
/// Отдельного `git diff <ветка>` с рабочим деревом в git-слое нет (есть только против
/// merge-base), поэтому складываем два известных диффа: коммиты «ветка → HEAD»
/// (`committed`, `git diff-tree <ветка> HEAD`) и статус рабочего каталога относительно
/// HEAD. Это работает и для удалённых проектов (оба запроса есть в proto).
fn compute_entries(committed: &TreeDiff, statuses: &HashMap<RepoPath, FileStatus>) -> Vec<CompareEntry> {
    let paths: HashSet<&RepoPath> = committed.entries.keys().chain(statuses.keys()).collect();
    let mut entries = Vec::with_capacity(paths.len());
    for path in paths {
        let status = statuses.get(path).copied();
        let (in_branch, branch_base) = match committed.entries.get(path) {
            Some(TreeDiffStatus::Added) => (false, BranchBase::Blob(None)),
            Some(TreeDiffStatus::Modified { old } | TreeDiffStatus::Deleted { old }) => {
                (true, BranchBase::Blob(Some(*old)))
            }
            // Коммиты файл не трогали: в ветке он такой же, как в HEAD.
            None => {
                if status.is_none_or(exists_in_head) {
                    (true, BranchBase::Head)
                } else {
                    (false, BranchBase::Blob(None))
                }
            }
        };
        let in_worktree = match status {
            Some(status) => exists_in_worktree(status),
            // Без статуса рабочий каталог совпадает с HEAD.
            None => !matches!(
                committed.entries.get(path),
                Some(TreeDiffStatus::Deleted { .. })
            ),
        };
        let status = match (in_branch, in_worktree) {
            (true, true) => CompareStatus::Modified,
            (false, true) => CompareStatus::Added,
            (true, false) => CompareStatus::Deleted,
            (false, false) => continue,
        };
        entries.push(CompareEntry {
            repo_path: path.clone(),
            status,
            branch_base,
        });
    }
    entries.sort_by(|left, right| left.repo_path.cmp(&right.repo_path));
    entries
}

/// [zed-webstorm] Открытое сравнение.
struct Comparison {
    repository: Entity<Repository>,
    branch: SharedString,
    /// «Swap branches»: обратное направление (ветка справа, рабочий каталог слева).
    swapped: bool,
    entries: Vec<CompareEntry>,
    /// Индексы `entries` в порядке дерева (папки раньше файлов) — по нему ходят ←/→.
    navigation_order: Vec<usize>,
}

/// [zed-webstorm] Папка при построении дерева.
#[derive(Default)]
struct FolderNode {
    folders: BTreeMap<String, FolderNode>,
    /// Индексы файлов в `Comparison::entries`.
    files: Vec<usize>,
    file_count: usize,
}

impl FolderNode {
    /// [zed-webstorm] Кладёт файл в дерево по сегментам пути.
    fn insert(&mut self, segments: &[&str], entry_ix: usize) {
        self.file_count += 1;
        match segments {
            [] | [_] => self.files.push(entry_ix),
            [folder, rest @ ..] => self
                .folders
                .entry(folder.to_string())
                .or_default()
                .insert(rest, entry_ix),
        }
    }
}

/// [zed-webstorm] Строка плоского представления дерева.
#[derive(Clone)]
enum TreeRow {
    /// Корень: общее число файлов.
    Root { count: usize, expanded: bool },
    Folder {
        key: SharedString,
        name: SharedString,
        depth: usize,
        count: usize,
        expanded: bool,
    },
    File {
        entry_ix: usize,
        name: SharedString,
        depth: usize,
    },
}

/// [zed-webstorm] Разворачивает дерево в строки. Цепочки папок без файлов, где у папки
/// одна вложенная папка, склеиваются в одну строку («a/b/c»), как в WebStorm.
fn flatten_folder(
    node: &FolderNode,
    prefix: &str,
    depth: usize,
    entries: &[CompareEntry],
    collapsed: &HashSet<SharedString>,
    rows: &mut Vec<TreeRow>,
) {
    for (name, child) in &node.folders {
        let mut display_name = name.clone();
        let mut key = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let mut child = child;
        while child.files.is_empty() && child.folders.len() == 1 {
            let Some((next_name, next_child)) = child.folders.iter().next() else {
                break;
            };
            display_name = format!("{display_name}/{next_name}");
            key = format!("{key}/{next_name}");
            child = next_child;
        }
        let key = SharedString::from(key);
        let expanded = !collapsed.contains(&key);
        rows.push(TreeRow::Folder {
            key: key.clone(),
            name: display_name.into(),
            depth,
            count: child.file_count,
            expanded,
        });
        if expanded {
            flatten_folder(child, &key, depth + 1, entries, collapsed, rows);
        }
    }
    for &entry_ix in &node.files {
        let name = entries
            .get(entry_ix)
            .and_then(|entry| entry.repo_path.file_name())
            .unwrap_or_default()
            .to_string();
        rows.push(TreeRow::File {
            entry_ix,
            name: name.into(),
            depth,
        });
    }
}

/// [zed-webstorm] Дерево файлов сравнения.
fn build_tree(entries: &[CompareEntry]) -> FolderNode {
    let mut root = FolderNode::default();
    for (entry_ix, entry) in entries.iter().enumerate() {
        let path = entry.repo_path.as_unix_str();
        let segments = path.split('/').collect::<Vec<_>>();
        root.insert(&segments, entry_ix);
    }
    root
}

/// [zed-webstorm] Панель сравнения рабочего каталога с вершиной ветки.
pub struct WorkingTreeComparePanel {
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    position: DockPosition,
    comparison: Option<Comparison>,
    /// Ключи свёрнутых папок (путь от корня репозитория; корень — пустая строка).
    collapsed: HashSet<SharedString>,
    rows: Vec<TreeRow>,
    selected_path: Option<RepoPath>,
    scroll_handle: UniformListScrollHandle,
    loading: bool,
    error: Option<SharedString>,
    load_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl WorkingTreeComparePanel {
    /// [zed-webstorm] Создаёт пустую панель и подписывается на изменения репозиториев.
    fn new(workspace: &Workspace, cx: &mut Context<Self>) -> Self {
        let git_store = workspace.project().read(cx).git_store().clone();
        let subscription = cx.subscribe(&git_store, |this, _, event, cx| {
            let GitStoreEvent::RepositoryUpdated(
                repository_id,
                RepositoryEvent::StatusesChanged | RepositoryEvent::HeadChanged,
                _,
            ) = event
            else {
                return;
            };
            let is_compared_repository = this
                .comparison
                .as_ref()
                .is_some_and(|comparison| comparison.repository.read(cx).id == *repository_id);
            if is_compared_repository {
                this.reload(true, cx);
            }
        });
        Self {
            workspace: workspace.weak_handle(),
            focus_handle: cx.focus_handle(),
            position: DockPosition::Left,
            comparison: None,
            collapsed: HashSet::default(),
            rows: Vec::new(),
            selected_path: None,
            scroll_handle: UniformListScrollHandle::new(),
            loading: false,
            error: None,
            load_task: None,
            _subscriptions: vec![subscription],
        }
    }

    /// [zed-webstorm] Открывает сравнение рабочего каталога с вершиной `branch`: добавляет
    /// панель в док (если её ещё нет), запускает построение списка и фокусирует панель.
    pub fn deploy(
        workspace: &mut Workspace,
        repository: Entity<Repository>,
        branch: SharedString,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let panel = match workspace.panel::<Self>(cx) {
            Some(panel) => panel,
            None => {
                let panel = cx.new(|cx| Self::new(workspace, cx));
                workspace.add_panel(panel.clone(), window, cx);
                panel
            }
        };
        panel.update(cx, |panel, cx| panel.start_comparison(repository, branch, cx));
        workspace.focus_panel::<Self>(window, cx);
    }

    /// [zed-webstorm] Начинает новое сравнение (прежнее, если было, заменяется).
    fn start_comparison(
        &mut self,
        repository: Entity<Repository>,
        branch: SharedString,
        cx: &mut Context<Self>,
    ) {
        self.comparison = Some(Comparison {
            repository,
            branch,
            swapped: false,
            entries: Vec::new(),
            navigation_order: Vec::new(),
        });
        self.collapsed.clear();
        self.selected_path = None;
        self.error = None;
        self.rebuild_rows();
        self.reload(false, cx);
        // Иконка на полоске дока зависит от наличия сравнения.
        cx.emit(PanelEvent::Activate);
        cx.notify();
    }

    /// [zed-webstorm] Закрывает сравнение: панель пустеет, кнопка на полоске дока пропадает.
    fn close_comparison(&mut self, cx: &mut Context<Self>) {
        self.comparison = None;
        self.load_task = None;
        self.loading = false;
        self.error = None;
        self.rows.clear();
        self.selected_path = None;
        cx.emit(PanelEvent::Close);
        cx.notify();
    }

    /// [zed-webstorm] Пересчитывает список файлов. `debounce` — для автоматических
    /// пересчётов по событиям репозитория.
    fn reload(&mut self, debounce: bool, cx: &mut Context<Self>) {
        let Some(comparison) = self.comparison.as_ref() else {
            return;
        };
        let repository = comparison.repository.clone();
        let branch = comparison.branch.clone();
        self.loading = true;
        cx.notify();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            if debounce {
                cx.background_executor().timer(RELOAD_DEBOUNCE).await;
            }
            let committed = repository.update(cx, |repository, cx| {
                repository.diff_tree(
                    DiffTreeType::Since {
                        base: branch,
                        head: "HEAD".into(),
                    },
                    cx,
                )
            });
            let committed = match committed.await {
                Ok(result) => result,
                Err(canceled) => Err(canceled.into()),
            };
            this.update(cx, |this, cx| {
                this.loading = false;
                match committed {
                    Ok(committed) => {
                        let statuses = repository
                            .read(cx)
                            .cached_status()
                            .filter(|entry| entry.status != FileStatus::Ignored)
                            .map(|entry| (entry.repo_path, entry.status))
                            .collect::<HashMap<_, _>>();
                        let entries = compute_entries(&committed, &statuses);
                        if let Some(comparison) = this.comparison.as_mut() {
                            comparison.entries = entries;
                        }
                        this.error = None;
                        this.rebuild_rows();
                    }
                    Err(error) => {
                        log::error!("failed to compare working tree with branch: {error:#}");
                        this.error = Some(format!("{error:#}").into());
                    }
                }
                cx.notify();
            })
            .log_err();
        }));
    }

    /// [zed-webstorm] Перестраивает строки дерева и порядок навигации по файлам.
    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let Some(comparison) = self.comparison.as_mut() else {
            return;
        };
        let tree = build_tree(&comparison.entries);

        let mut navigation_rows = Vec::new();
        flatten_folder(
            &tree,
            "",
            1,
            &comparison.entries,
            &HashSet::default(),
            &mut navigation_rows,
        );
        comparison.navigation_order = navigation_rows
            .into_iter()
            .filter_map(|row| match row {
                TreeRow::File { entry_ix, .. } => Some(entry_ix),
                _ => None,
            })
            .collect();

        let root_expanded = !self.collapsed.contains(ROOT_KEY);
        self.rows.push(TreeRow::Root {
            count: comparison.entries.len(),
            expanded: root_expanded,
        });
        if root_expanded {
            flatten_folder(
                &tree,
                "",
                1,
                &comparison.entries,
                &self.collapsed,
                &mut self.rows,
            );
        }
    }

    /// [zed-webstorm] Сворачивает/разворачивает папку.
    fn toggle_folder(&mut self, key: SharedString, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        self.rebuild_rows();
        cx.notify();
    }

    /// [zed-webstorm] Expand All.
    fn expand_all(&mut self, cx: &mut Context<Self>) {
        self.collapsed.clear();
        self.rebuild_rows();
        cx.notify();
    }

    /// [zed-webstorm] Collapse All: сворачивает все папки, корень оставляет открытым.
    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        let Some(comparison) = self.comparison.as_ref() else {
            return;
        };
        let mut all_rows = Vec::new();
        flatten_folder(
            &build_tree(&comparison.entries),
            "",
            1,
            &comparison.entries,
            &HashSet::default(),
            &mut all_rows,
        );
        self.collapsed = all_rows
            .into_iter()
            .filter_map(|row| match row {
                TreeRow::Folder { key, .. } => Some(key),
                _ => None,
            })
            .collect();
        self.rebuild_rows();
        cx.notify();
    }

    /// [zed-webstorm] «Swap branches»: меняет направление сравнения и перезагружает
    /// открытый дифф в новом направлении.
    fn swap_branches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(comparison) = self.comparison.as_mut() else {
            return;
        };
        comparison.swapped = !comparison.swapped;
        let current = self.open_diff_view(cx).and_then(|view| {
            let repo_path = view.read(cx).repo_path().clone();
            self.entry_for_path(&repo_path).map(|entry| (view, entry))
        });
        if let (Some((view, entry)), Some(source)) = (current, self.source()) {
            let task = view.update(cx, |view, cx| view.set_entry(source, entry, window, cx));
            task.detach_and_notify_err(self.workspace.clone(), window, cx);
        }
        cx.notify();
    }

    /// [zed-webstorm] Параметры сравнения для вкладки диффа.
    pub(crate) fn source(&self) -> Option<CompareSource> {
        let comparison = self.comparison.as_ref()?;
        Some(CompareSource {
            repository: comparison.repository.clone(),
            branch: comparison.branch.clone(),
            swapped: comparison.swapped,
        })
    }

    /// [zed-webstorm] Вкладка диффа этой панели, если она открыта.
    fn open_diff_view(&self, cx: &Context<Self>) -> Option<Entity<WorkingTreeDiffView>> {
        let workspace = self.workspace.upgrade()?;
        let panel_id = cx.entity_id();
        workspace
            .read(cx)
            .items_of_type::<WorkingTreeDiffView>(cx)
            .find(|view| view.read(cx).panel_entity_id() == panel_id)
    }

    /// [zed-webstorm] Файл сравнения по пути.
    fn entry_for_path(&self, repo_path: &RepoPath) -> Option<CompareEntry> {
        self.comparison
            .as_ref()?
            .entries
            .iter()
            .find(|entry| &entry.repo_path == repo_path)
            .cloned()
    }

    /// [zed-webstorm] Файлы сравнения в порядке дерева — для ←/→ во вкладке диффа.
    pub(crate) fn navigation_entries(&self) -> Vec<CompareEntry> {
        let Some(comparison) = self.comparison.as_ref() else {
            return Vec::new();
        };
        comparison
            .navigation_order
            .iter()
            .filter_map(|&entry_ix| comparison.entries.get(entry_ix).cloned())
            .collect()
    }

    /// [zed-webstorm] Соседний файл относительно `current` в порядке дерева.
    pub(crate) fn adjacent_entry(
        &self,
        current: &RepoPath,
        direction: Direction,
    ) -> Option<CompareEntry> {
        let entries = self.navigation_entries();
        let index = entries
            .iter()
            .position(|entry| &entry.repo_path == current)?;
        let adjacent = match direction {
            Direction::Next => index + 1,
            Direction::Prev => index.checked_sub(1)?,
        };
        entries.into_iter().nth(adjacent)
    }

    /// [zed-webstorm] Подсвечивает файл, открытый во вкладке диффа.
    pub(crate) fn set_selected_path(&mut self, repo_path: RepoPath, cx: &mut Context<Self>) {
        self.selected_path = Some(repo_path);
        cx.notify();
    }

    /// [zed-webstorm] Клик по файлу: открывает (или переиспользует) вкладку диффа.
    fn open_entry(&mut self, entry_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self
            .comparison
            .as_ref()
            .and_then(|comparison| comparison.entries.get(entry_ix).cloned())
        else {
            return;
        };
        let Some(source) = self.source() else {
            return;
        };
        self.selected_path = Some(entry.repo_path.clone());
        let task = WorkingTreeDiffView::open_or_update(
            self.workspace.clone(),
            cx.entity(),
            source,
            entry,
            window,
            cx,
        );
        task.detach_and_notify_err(self.workspace.clone(), window, cx);
        cx.notify();
    }

    /// [zed-webstorm] Текст над деревом: направление сравнения и ссылка «Swap branches».
    fn render_header(&self, comparison: &Comparison, cx: &mut Context<Self>) -> impl IntoElement {
        let current_branch: SharedString = comparison
            .repository
            .read(cx)
            .branch
            .as_ref()
            .map(|branch| SharedString::from(branch.name().to_string()))
            .unwrap_or_else(|| "HEAD".into());
        let bold = |text: SharedString| Label::new(text).weight(FontWeight::BOLD);
        let swap_link = div()
            .id("swap-branches")
            .cursor_pointer()
            .child(Label::new("Swap branches").color(Color::Accent))
            .on_click(cx.listener(|this, _, window, cx| this.swap_branches(window, cx)));

        let parts = if comparison.swapped {
            vec![
                Label::new("Difference between files in").into_any_element(),
                bold(comparison.branch.clone()).into_any_element(),
                Label::new("and current working tree on").into_any_element(),
                bold(current_branch).into_any_element(),
            ]
        } else {
            vec![
                Label::new("Difference between current working tree on").into_any_element(),
                bold(current_branch).into_any_element(),
                Label::new("and files in").into_any_element(),
                bold(comparison.branch.clone()).into_any_element(),
            ]
        };

        h_flex()
            .flex_wrap()
            .gap_x_1()
            .px_2()
            .py_1()
            .children(parts)
            .child(swap_link)
    }

    /// [zed-webstorm] Тулбар: Refresh, Expand All, Collapse All.
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .px_1()
            .gap_0p5()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                IconButton::new("working-tree-compare-refresh", IconName::RotateCw)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Refresh"))
                    .on_click(cx.listener(|this, _, _, cx| this.reload(false, cx))),
            )
            .child(div().flex_1())
            .child(
                IconButton::new("working-tree-compare-expand-all", IconName::ExpandVertical)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Expand All"))
                    .on_click(cx.listener(|this, _, _, cx| this.expand_all(cx))),
            )
            .child(
                IconButton::new("working-tree-compare-collapse-all", IconName::ListCollapse)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Collapse All"))
                    .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
            )
    }

    /// [zed-webstorm] Строки дерева для видимого диапазона списка.
    fn render_rows(
        &mut self,
        range: Range<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(comparison) = self.comparison.as_ref() else {
            return Vec::new();
        };
        let swapped = comparison.swapped;
        range
            .filter_map(|ix| {
                let row = self.rows.get(ix)?.clone();
                Some(match row {
                    TreeRow::Root { count, expanded } => self
                        .render_folder_row(
                            ix,
                            ROOT_KEY.into(),
                            files_count_label(count),
                            None,
                            0,
                            expanded,
                            cx,
                        )
                        .into_any_element(),
                    TreeRow::Folder {
                        key,
                        name,
                        depth,
                        count,
                        expanded,
                    } => self
                        .render_folder_row(
                            ix,
                            key,
                            name,
                            Some(files_count_label(count)),
                            depth,
                            expanded,
                            cx,
                        )
                        .into_any_element(),
                    TreeRow::File {
                        entry_ix,
                        name,
                        depth,
                    } => {
                        let entry = comparison.entries.get(entry_ix)?;
                        let status = if swapped {
                            entry.status.reversed()
                        } else {
                            entry.status
                        };
                        let selected = self.selected_path.as_ref() == Some(&entry.repo_path);
                        let icon = FileIcons::get_icon(entry.repo_path.as_std_path(), cx)
                            .map(|path| Icon::from_path(path).color(Color::Muted))
                            .unwrap_or_else(|| Icon::new(IconName::File).color(Color::Muted));
                        ListItem::new(("working-tree-compare-file", ix))
                            .spacing(ListItemSpacing::Sparse)
                            .indent_level(depth)
                            .indent_step_size(TREE_INDENT_STEP)
                            .toggle_state(selected)
                            .start_slot(icon.size(IconSize::Small))
                            .child(Label::new(name).color(status.color()).single_line())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_entry(entry_ix, window, cx)
                            }))
                            .into_any_element()
                    }
                })
            })
            .collect()
    }

    /// [zed-webstorm] Строка папки (или корня): шеврон, иконка, имя и серый счётчик.
    fn render_folder_row(
        &self,
        ix: usize,
        key: SharedString,
        name: SharedString,
        count_label: Option<SharedString>,
        depth: usize,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> ListItem {
        let icon = FileIcons::get_folder_icon(expanded, key.as_ref().as_ref(), cx)
            .map(|path| Icon::from_path(path).color(Color::Muted))
            .unwrap_or_else(|| Icon::new(IconName::Folder).color(Color::Muted));
        ListItem::new(("working-tree-compare-folder", ix))
            .spacing(ListItemSpacing::Sparse)
            .indent_level(depth)
            .indent_step_size(TREE_INDENT_STEP)
            .toggle(Some(expanded))
            .on_toggle(cx.listener({
                let key = key.clone();
                move |this, _, _, cx| this.toggle_folder(key.clone(), cx)
            }))
            .start_slot(icon.size(IconSize::Small))
            .child(
                h_flex()
                    .gap_1()
                    .child(Label::new(name).single_line())
                    .when_some(count_label, |this, count_label| {
                        this.child(
                            Label::new(count_label)
                                .color(Color::Muted)
                                .single_line(),
                        )
                    }),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_folder(key.clone(), cx)))
    }
}

/// [zed-webstorm] Счётчик файлов, как в WebStorm: «1 file», «5 files».
fn files_count_label(count: usize) -> SharedString {
    if count == 1 {
        "1 file".into()
    } else {
        format!("{count} files").into()
    }
}

impl EventEmitter<PanelEvent> for WorkingTreeComparePanel {}

impl Focusable for WorkingTreeComparePanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for WorkingTreeComparePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.comparison.as_ref() {
            None => v_flex()
                .size_full()
                .justify_center()
                .items_center()
                .child(Label::new("No comparison is open").color(Color::Muted))
                .into_any_element(),
            Some(comparison) => {
                let title: SharedString =
                    format!("Changes Between {} and Working Tree", comparison.branch).into();
                let header = self.render_header(comparison, cx).into_any_element();
                let toolbar = self.render_toolbar(cx).into_any_element();
                let body = if let Some(error) = self.error.clone() {
                    div()
                        .p_2()
                        .child(Label::new(error).color(Color::Error))
                        .into_any_element()
                } else if self.loading && self.rows.len() <= 1 {
                    div()
                        .p_2()
                        .child(Label::new("Loading…").color(Color::Muted))
                        .into_any_element()
                } else {
                    uniform_list(
                        "working-tree-compare-rows",
                        self.rows.len(),
                        cx.processor(Self::render_rows),
                    )
                    .track_scroll(&self.scroll_handle)
                    .flex_1()
                    .size_full()
                    .into_any_element()
                };
                v_flex()
                    .size_full()
                    .child(
                        h_flex()
                            .px_2()
                            .py_1()
                            .gap_1()
                            .border_b_1()
                            .border_color(cx.theme().colors().border_variant)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Label::new(title).single_line().truncate()),
                            )
                            .child(
                                IconButton::new("working-tree-compare-close", IconName::Close)
                                    .icon_size(IconSize::Small)
                                    .tooltip(Tooltip::text("Close Comparison"))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.close_comparison(cx)),
                                    ),
                            ),
                    )
                    .child(header)
                    .child(toolbar)
                    .child(div().flex_1().min_h_0().child(body))
                    .into_any_element()
            }
        };

        v_flex()
            .key_context("WorkingTreeComparePanel")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().colors().panel_background)
            .child(content)
    }
}

impl Panel for WorkingTreeComparePanel {
    fn persistent_name() -> &'static str {
        PANEL_KEY
    }

    fn panel_key() -> &'static str {
        PANEL_KEY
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
        px(360.)
    }

    fn icon(&self, _window: &Window, _cx: &App) -> Option<IconName> {
        // Кнопка на полоске дока — только пока сравнение открыто.
        self.comparison.as_ref().map(|_| IconName::Diff)
    }

    fn icon_tooltip(&self, _window: &Window, _cx: &App) -> Option<&'static str> {
        Some("Changes Between Branch and Working Tree")
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleFocus)
    }

    fn activation_priority(&self) -> u32 {
        41
    }
}
