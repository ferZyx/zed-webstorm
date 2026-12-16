//! [zed-webstorm] Окно «Push Commits to <repo>» как в WebStorm: перед push показывает,
//! что уйдёт на remote. Слева — узел «ветка → remote : ветка upstream» и исходящие коммиты,
//! справа — дерево изменённых файлов выбранных коммитов, снизу — «Push tags», Cancel и Push.
//! `git::Push` в форке открывает это окно, прямой push upstream — `git::PushWithoutDialog`.

use std::collections::BTreeMap;
use std::str::FromStr as _;
use std::time::Duration;

use collections::{BTreeSet, HashSet};
use file_icons::FileIcons;
use futures::channel::oneshot;
use git::Oid;
use git::repository::{CommitFileStatus, LogOrder, LogSource, RepoPath, UpstreamTracking};
use gpui::{
    AnyElement, App, AsyncApp, ClickEvent, DismissEvent, Entity, EventEmitter, FocusHandle,
    Focusable, Modifiers, Task, WeakEntity, actions,
};
use project::git_store::{GitGraphEvent, Repository, RepositoryEvent};
use ui::{Checkbox, ListItem, ListItemSpacing, ToggleState, Tooltip, prelude::*};
use workspace::{ModalView, Workspace};

use crate::commit_view::{CommitView, CommitViewOptions};
use crate::git_panel::GitPanel;
use crate::pull_notification::head_sha;

actions!(
    git,
    [
        /// [zed-webstorm] Push текущей ветки сразу, без окна «Push Commits»
        /// (поведение `git::Push` в upstream Zed).
        PushWithoutDialog,
    ]
);

/// [zed-webstorm] Больше коммитов в окне не показываем: у новой ветки без общего
/// предка с remote история может быть огромной.
const MAX_OUTGOING_COMMITS: usize = 200;

/// [zed-webstorm] Сколько ждать загрузки списка исходящих коммитов.
const COMMIT_LIST_TIMEOUT: Duration = Duration::from_secs(20);

/// [zed-webstorm] Отступ одного уровня дерева файлов.
const TREE_INDENT: f32 = 12.;

/// [zed-webstorm] Регистрирует `git::Push` (открывает окно) и `git::PushWithoutDialog`
/// (прямой push upstream через git panel).
pub(crate) fn register(workspace: &mut Workspace) {
    workspace.register_action(|workspace, _: &git::Push, window, cx| {
        open(workspace, window, cx);
    });
    workspace.register_action(|workspace, _: &PushWithoutDialog, window, cx| {
        let Some(panel) = workspace.panel::<GitPanel>(cx) else {
            return;
        };
        panel.update(cx, |panel, cx| {
            panel.push(false, false, window, cx);
        });
    });
}

/// [zed-webstorm] Открывает окно Push для активного репозитория git panel. Без ветки
/// (detached HEAD) показывать нечего — тогда поведение upstream.
fn open(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let Some(panel) = workspace.panel::<GitPanel>(cx) else {
        return;
    };
    let Some(repository) = panel.read(cx).active_repository.clone() else {
        return;
    };
    if repository.read(cx).branch.is_none() {
        panel.update(cx, |panel, cx| panel.push(false, false, window, cx));
        return;
    }
    let git_panel = panel.downgrade();
    let workspace_handle = cx.weak_entity();
    workspace.toggle_modal(window, cx, |_window, cx| {
        PushDialog::new(repository, git_panel, workspace_handle, cx)
    });
}

/// [zed-webstorm] Куда уходит push: «локальная ветка → remote : ветка на remote».
#[derive(Clone)]
struct PushTarget {
    local_branch: SharedString,
    remote: SharedString,
    remote_branch: SharedString,
    /// Upstream нет — ветка создастся на remote.
    is_new_branch: bool,
}

/// [zed-webstorm] Файл, изменённый коммитом (или набором коммитов).
#[derive(Clone)]
struct ChangedFile {
    path: RepoPath,
    status: CommitFileStatus,
}

/// [zed-webstorm] Исходящий коммит; `files` — `None`, пока дифф коммита грузится.
struct OutgoingCommit {
    sha: Oid,
    subject: SharedString,
    files: Option<Vec<ChangedFile>>,
}

/// [zed-webstorm] Состояние загрузки списка исходящих коммитов.
enum LoadState {
    Loading,
    Loaded,
    Failed(SharedString),
}

/// [zed-webstorm] Строка дерева файлов справа.
enum TreeRow {
    Directory {
        path: SharedString,
        name: SharedString,
        depth: usize,
        expanded: bool,
        file_count: usize,
    },
    File {
        file: ChangedFile,
        depth: usize,
    },
}

/// [zed-webstorm] Узел дерева файлов при построении (папка).
#[derive(Default)]
struct DirectoryNode {
    path: String,
    children: BTreeMap<String, DirectoryNode>,
    files: Vec<ChangedFile>,
}

impl DirectoryNode {
    /// [zed-webstorm] Число файлов в папке вместе со вложенными («N files»).
    fn file_count(&self) -> usize {
        self.files.len()
            + self
                .children
                .values()
                .map(DirectoryNode::file_count)
                .sum::<usize>()
    }
}

/// [zed-webstorm] Модальное окно «Push Commits».
pub(crate) struct PushDialog {
    focus_handle: FocusHandle,
    repository: Entity<Repository>,
    git_panel: WeakEntity<GitPanel>,
    workspace: WeakEntity<Workspace>,
    title: SharedString,
    target: Option<PushTarget>,
    commits: Vec<OutgoingCommit>,
    load_state: LoadState,
    /// Выбранные коммиты (индексы в `commits`); пусто — выбран узел ветки (все коммиты).
    selected_commits: BTreeSet<usize>,
    /// Опорный коммит для выделения диапазона по Shift.
    selection_anchor: Option<usize>,
    selected_file: Option<RepoPath>,
    collapsed_directories: HashSet<SharedString>,
    push_tags: bool,
    _load_task: Task<()>,
}

impl PushDialog {
    /// [zed-webstorm] Создаёт окно и запускает загрузку исходящих коммитов и их файлов.
    fn new(
        repository: Entity<Repository>,
        git_panel: WeakEntity<GitPanel>,
        workspace: WeakEntity<Workspace>,
        cx: &mut Context<Self>,
    ) -> Self {
        let repository_name = repository
            .read(cx)
            .work_directory_abs_path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let title = SharedString::from(format!("Push Commits to {repository_name}"));
        let load_task = cx.spawn({
            let repository = repository.clone();
            async move |this, cx| load_outgoing(this, repository, cx).await
        });
        Self {
            focus_handle: cx.focus_handle(),
            repository,
            git_panel,
            workspace,
            title,
            target: None,
            commits: Vec::new(),
            load_state: LoadState::Loading,
            selected_commits: BTreeSet::default(),
            selection_anchor: None,
            selected_file: None,
            collapsed_directories: HashSet::default(),
            push_tags: false,
            _load_task: load_task,
        }
    }

    /// [zed-webstorm] Есть ли что отправлять: коммиты, новая ветка или отмеченные теги.
    fn can_push(&self) -> bool {
        if !matches!(self.load_state, LoadState::Loaded) {
            return false;
        }
        let is_new_branch = self
            .target
            .as_ref()
            .is_some_and(|target| target.is_new_branch);
        !self.commits.is_empty() || is_new_branch || self.push_tags
    }

    /// [zed-webstorm] Push: без тегов — существующий `push` git panel (выбор remote,
    /// askpass, тост), с тегами — `push_with_tags` того же транспорта.
    fn confirm(&mut self, _: &menu::Confirm, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_push() {
            return;
        }
        let push_tags = self.push_tags;
        self.git_panel
            .update(cx, |panel, cx| {
                if push_tags {
                    panel.push_with_tags(window, cx);
                } else {
                    panel.push(false, false, window, cx);
                }
            })
            .ok();
        cx.emit(DismissEvent);
    }

    /// [zed-webstorm] Cancel / Escape.
    fn cancel(&mut self, _: &menu::Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// [zed-webstorm] ↓ — следующий узел слева (ветка → первый коммит → …).
    fn select_next(&mut self, _: &menu::SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let next = match self.selected_commits.last() {
            None => 0,
            Some(&last) => last + 1,
        };
        if next < self.commits.len() {
            self.select_single(Some(next), cx);
        }
    }

    /// [zed-webstorm] ↑ — предыдущий узел слева; выше первого коммита — узел ветки.
    fn select_previous(
        &mut self,
        _: &menu::SelectPrevious,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.selected_commits.first() {
            None => {}
            Some(0) => self.select_single(None, cx),
            Some(&first) => self.select_single(Some(first - 1), cx),
        }
    }

    /// [zed-webstorm] Выбирает один коммит (`None` — узел ветки).
    fn select_single(&mut self, commit_index: Option<usize>, cx: &mut Context<Self>) {
        self.selected_commits.clear();
        self.selected_commits.extend(commit_index);
        self.selection_anchor = commit_index;
        self.selected_file = None;
        cx.notify();
    }

    /// [zed-webstorm] Клик по коммиту: обычный — выбрать один, Cmd — добавить/убрать,
    /// Shift — диапазон от опорного коммита.
    fn click_commit(&mut self, index: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        if modifiers.shift
            && let Some(anchor) = self.selection_anchor
        {
            self.selected_commits = (anchor.min(index)..=anchor.max(index)).collect();
        } else if modifiers.secondary(cx) {
            if !self.selected_commits.remove(&index) {
                self.selected_commits.insert(index);
            }
            self.selection_anchor = Some(index);
        } else {
            self.select_single(Some(index), cx);
            return;
        }
        self.selected_file = None;
        cx.notify();
    }

    /// [zed-webstorm] Индексы коммитов, чьи файлы показываются справа (все, если выбран
    /// узел ветки), от старого к новому — список `commits` идёт от нового к старому.
    fn effective_commits(&self) -> Vec<usize> {
        if self.selected_commits.is_empty() {
            (0..self.commits.len()).rev().collect()
        } else {
            self.selected_commits.iter().rev().copied().collect()
        }
    }

    /// [zed-webstorm] Файлы выбранных коммитов с итоговым статусом по всему набору
    /// (`None`, пока дифф какого-то коммита не загружен).
    fn visible_files(&self) -> Option<Vec<ChangedFile>> {
        // Путь → (был ли файл до первого коммита набора, есть ли после последнего).
        let mut states: BTreeMap<RepoPath, (bool, bool)> = BTreeMap::new();
        for index in self.effective_commits() {
            let files = self.commits.get(index)?.files.as_ref()?;
            for file in files {
                let existed_before = file.status != CommitFileStatus::Added;
                let exists_after = file.status != CommitFileStatus::Deleted;
                states
                    .entry(file.path.clone())
                    .and_modify(|state| state.1 = exists_after)
                    .or_insert((existed_before, exists_after));
            }
        }
        Some(
            states
                .into_iter()
                .filter_map(|(path, state)| {
                    let status = match state {
                        (false, true) => CommitFileStatus::Added,
                        (true, false) => CommitFileStatus::Deleted,
                        (true, true) => CommitFileStatus::Modified,
                        // Файл создан и удалён внутри набора — на remote его не будет.
                        (false, false) => return None,
                    };
                    Some(ChangedFile { path, status })
                })
                .collect(),
        )
    }

    /// [zed-webstorm] Строит плоский список строк дерева: папки с цепочками из одной
    /// вложенной папки схлопываются в «a/b/c», как в WebStorm.
    fn tree_rows(&self, files: Vec<ChangedFile>) -> Vec<TreeRow> {
        let mut root = DirectoryNode::default();
        for file in files {
            let components: Vec<String> = file
                .path
                .components()
                .map(|component| component.to_string())
                .collect();
            let mut node = &mut root;
            if let Some((_, directories)) = components.split_last() {
                for directory in directories {
                    let path = if node.path.is_empty() {
                        directory.clone()
                    } else {
                        format!("{}/{directory}", node.path)
                    };
                    node = node
                        .children
                        .entry(directory.clone())
                        .or_insert_with(|| DirectoryNode {
                            path,
                            ..Default::default()
                        });
                }
            }
            node.files.push(file);
        }
        let mut rows = Vec::new();
        self.flatten_directory(&root, 0, &mut rows);
        rows
    }

    /// [zed-webstorm] Рекурсивно выкладывает папку в строки с учётом свёрнутых папок.
    fn flatten_directory(&self, node: &DirectoryNode, depth: usize, rows: &mut Vec<TreeRow>) {
        for (name, child) in &node.children {
            let mut terminal = child;
            let mut name_parts = vec![name.clone()];
            while terminal.files.is_empty() && terminal.children.len() == 1 {
                let Some((child_name, grandchild)) = terminal.children.iter().next() else {
                    break;
                };
                name_parts.push(child_name.clone());
                terminal = grandchild;
            }
            let path = SharedString::from(terminal.path.clone());
            let expanded = !self.collapsed_directories.contains(&path);
            rows.push(TreeRow::Directory {
                path,
                name: name_parts.join("/").into(),
                depth,
                expanded,
                file_count: terminal.file_count(),
            });
            if expanded {
                self.flatten_directory(terminal, depth + 1, rows);
            }
        }
        rows.extend(node.files.iter().map(|file| TreeRow::File {
            file: file.clone(),
            depth,
        }));
    }

    /// [zed-webstorm] Expand All: раскрыть все папки дерева файлов.
    fn expand_all(&mut self, cx: &mut Context<Self>) {
        self.collapsed_directories.clear();
        cx.notify();
    }

    /// [zed-webstorm] Collapse All: свернуть все папки дерева файлов.
    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        let Some(files) = self.visible_files() else {
            return;
        };
        for file in files {
            let mut path = String::new();
            let components: Vec<String> = file
                .path
                .components()
                .map(|component| component.to_string())
                .collect();
            if let Some((_, directories)) = components.split_last() {
                for directory in directories {
                    if !path.is_empty() {
                        path.push('/');
                    }
                    path.push_str(directory);
                    self.collapsed_directories.insert(path.clone().into());
                }
            }
        }
        cx.notify();
    }

    /// [zed-webstorm] Двойной клик по файлу: дифф файла в коммите (commit view с прокруткой
    /// к файлу, тулбар навигации ↑↓ ←/→ форка). Из нескольких коммитов берётся самый новый
    /// выбранный, который меняет файл.
    fn open_file_diff(&mut self, path: RepoPath, window: &mut Window, cx: &mut Context<Self>) {
        let commit = self
            .effective_commits()
            .into_iter()
            .rev()
            .filter_map(|index| self.commits.get(index))
            .find(|commit| {
                commit
                    .files
                    .as_ref()
                    .is_some_and(|files| files.iter().any(|file| file.path == path))
            });
        let Some(commit) = commit else {
            return;
        };
        CommitView::open(
            commit.sha.to_string(),
            self.repository.downgrade(),
            self.workspace.clone(),
            CommitViewOptions {
                reveal_file: Some(path),
                ..Default::default()
            },
            window,
            cx,
        );
        cx.emit(DismissEvent);
    }

    /// [zed-webstorm] Левая часть: узел ветки и исходящие коммиты.
    fn render_commits(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut list = v_flex()
            .id("push-dialog-commits")
            .size_full()
            .py_1()
            .overflow_y_scroll();

        if let Some(target) = &self.target {
            let branch_label = h_flex()
                .gap_1()
                .child(Label::new(target.local_branch.clone()).size(LabelSize::Small))
                .child(
                    Icon::new(IconName::ArrowRight)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                )
                .child(
                    Label::new(target.remote.clone())
                        .size(LabelSize::Small)
                        .color(Color::Accent),
                )
                .child(Label::new(":").size(LabelSize::Small).color(Color::Muted))
                .child(
                    Label::new(target.remote_branch.clone())
                        .size(LabelSize::Small)
                        .color(if target.is_new_branch {
                            Color::Created
                        } else {
                            Color::Accent
                        }),
                )
                .when(target.is_new_branch, |this| {
                    this.child(
                        Label::new("(new branch)")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                });
            list = list.child(
                ListItem::new("push-dialog-branch")
                    .spacing(ListItemSpacing::Sparse)
                    .toggle_state(self.selected_commits.is_empty())
                    .child(branch_label)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.select_single(None, cx);
                    })),
            );
        }

        match &self.load_state {
            LoadState::Loading => {
                list = list.child(
                    div().px_3().py_1().child(
                        Label::new("Loading commits…")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
                );
            }
            LoadState::Failed(error) => {
                list = list.child(
                    div().px_3().py_1().child(
                        Label::new(error.clone())
                            .size(LabelSize::Small)
                            .color(Color::Error),
                    ),
                );
            }
            LoadState::Loaded if self.commits.is_empty() => {
                list = list.child(
                    div().px_3().py_1().child(
                        Label::new("Nothing to push")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
                );
            }
            LoadState::Loaded => {}
        }

        list = list.children(self.commits.iter().enumerate().map(|(index, commit)| {
            let sha = commit.sha.display_short();
            ListItem::new(("push-dialog-commit", index))
                .spacing(ListItemSpacing::Sparse)
                .indent_level(1)
                .indent_step_size(px(TREE_INDENT))
                .toggle_state(self.selected_commits.contains(&index))
                .child(
                    Label::new(commit.subject.clone())
                        .size(LabelSize::Small)
                        .truncate(),
                )
                .tooltip(Tooltip::text(sha))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    this.click_commit(index, event.modifiers(), cx);
                }))
        }));
        list.into_any_element()
    }

    /// [zed-webstorm] Правая часть: тулбар Expand All / Collapse All и дерево файлов.
    fn render_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let toolbar = h_flex()
            .px_2()
            .py_1()
            .gap_0p5()
            .justify_end()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                IconButton::new("push-dialog-expand-all", IconName::ChevronUpDown)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Expand All"))
                    .on_click(cx.listener(|this, _, _, cx| this.expand_all(cx))),
            )
            .child(
                IconButton::new("push-dialog-collapse-all", IconName::ChevronDownUp)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Collapse All"))
                    .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
            );

        let mut list = v_flex()
            .id("push-dialog-files")
            .flex_1()
            .min_h_0()
            .py_1()
            .overflow_y_scroll();
        match self.visible_files() {
            None => {
                list = list.child(
                    div().px_3().py_1().child(
                        Label::new("Loading changes…")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
                );
            }
            Some(files) => {
                let rows = self.tree_rows(files);
                list = list.children(
                    rows.into_iter()
                        .enumerate()
                        .map(|(index, row)| self.render_tree_row(index, row, cx)),
                );
            }
        }

        v_flex()
            .size_full()
            .child(toolbar)
            .child(list)
            .into_any_element()
    }

    /// [zed-webstorm] Строка дерева: папка с «N files» или файл с git-цветом статуса.
    fn render_tree_row(&self, index: usize, row: TreeRow, cx: &mut Context<Self>) -> AnyElement {
        match row {
            TreeRow::Directory {
                path,
                name,
                depth,
                expanded,
                file_count,
            } => {
                let folder_icon = Icon::new(if expanded {
                    IconName::FolderOpen
                } else {
                    IconName::Folder
                })
                .size(IconSize::Small)
                .color(Color::Muted);
                let count_label = if file_count == 1 {
                    "1 file".to_string()
                } else {
                    format!("{file_count} files")
                };
                ListItem::new(("push-dialog-directory", index))
                    .spacing(ListItemSpacing::Sparse)
                    .indent_level(depth)
                    .indent_step_size(px(TREE_INDENT))
                    .start_slot(folder_icon)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Label::new(name).size(LabelSize::Small))
                            .child(
                                Label::new(count_label)
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            ),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !this.collapsed_directories.remove(&path) {
                            this.collapsed_directories.insert(path.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            }
            TreeRow::File { file, depth } => {
                let color = match file.status {
                    CommitFileStatus::Added => Color::Created,
                    CommitFileStatus::Modified => Color::Modified,
                    CommitFileStatus::Deleted => Color::Deleted,
                };
                let file_name = file
                    .path
                    .file_name()
                    .map(|name| name.to_string())
                    .unwrap_or_default();
                let icon = FileIcons::get_icon(file.path.as_std_path(), cx)
                    .map(|icon| Icon::from_path(icon).size(IconSize::Small))
                    .unwrap_or_else(|| Icon::new(IconName::File).size(IconSize::Small))
                    .color(Color::Muted);
                let is_selected = self.selected_file.as_ref() == Some(&file.path);
                let path = file.path.clone();
                ListItem::new(("push-dialog-file", index))
                    .spacing(ListItemSpacing::Sparse)
                    .indent_level(depth)
                    .indent_step_size(px(TREE_INDENT))
                    .toggle_state(is_selected)
                    .start_slot(icon)
                    .child(Label::new(file_name).size(LabelSize::Small).color(color))
                    .tooltip(Tooltip::text(file.path.as_unix_str().to_string()))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.click_count() >= 2 {
                            this.open_file_diff(path.clone(), window, cx);
                        } else {
                            this.selected_file = Some(path.clone());
                            cx.notify();
                        }
                    }))
                    .into_any_element()
            }
        }
    }
}

/// [zed-webstorm] Загружает цель push, список исходящих коммитов (`<upstream>..HEAD`),
/// их заголовки и затем изменённые файлы каждого коммита.
async fn load_outgoing(
    this: WeakEntity<PushDialog>,
    repository: Entity<Repository>,
    cx: &mut AsyncApp,
) {
    let result = load_outgoing_commits(&this, &repository, cx).await;
    let commit_shas = match result {
        Ok(commit_shas) => commit_shas,
        Err(error) => {
            log::error!("failed to load outgoing commits: {error:#}");
            this.update(cx, |this, cx| {
                this.load_state = LoadState::Failed(format!("{error:#}").into());
                cx.notify();
            })
            .ok();
            return;
        }
    };

    // Сначала заголовки — список слева появляется быстро, файлы догружаются следом.
    let mut commits = Vec::with_capacity(commit_shas.len());
    for sha in commit_shas {
        let details = repository
            .read_with(cx, |repository, cx| {
                repository.show_commit(sha.to_string(), cx)
            })
            .await;
        let subject = match details {
            Ok(details) => details
                .message
                .lines()
                .next()
                .unwrap_or_default()
                .to_string(),
            Err(error) => {
                log::warn!("failed to read commit {sha}: {error:#}");
                sha.display_short()
            }
        };
        commits.push(OutgoingCommit {
            sha,
            subject: subject.into(),
            files: None,
        });
    }
    let commit_shas: Vec<Oid> = commits.iter().map(|commit| commit.sha).collect();
    if this
        .update(cx, |this, cx| {
            this.commits = commits;
            this.load_state = LoadState::Loaded;
            cx.notify();
        })
        .is_err()
    {
        return;
    }

    for (index, sha) in commit_shas.into_iter().enumerate() {
        let diff = repository
            .read_with(cx, |repository, cx| {
                repository.load_commit_diff(sha.to_string(), false, cx)
            })
            .await;
        let files = match diff {
            Ok(diff) => diff
                .files
                .iter()
                .map(|file| ChangedFile {
                    path: file.path.clone(),
                    status: file.status(),
                })
                .collect(),
            Err(error) => {
                log::warn!("failed to load changes of commit {sha}: {error:#}");
                Vec::new()
            }
        };
        let updated = this.update(cx, |this, cx| {
            if let Some(commit) = this.commits.get_mut(index) {
                commit.files = Some(files);
            }
            cx.notify();
        });
        if updated.is_err() {
            return;
        }
    }
}

/// [zed-webstorm] Определяет цель push и возвращает исходящие коммиты от нового к старому.
async fn load_outgoing_commits(
    this: &WeakEntity<PushDialog>,
    repository: &Entity<Repository>,
    cx: &mut AsyncApp,
) -> anyhow::Result<Vec<Oid>> {
    let branch = repository
        .read_with(cx, |repository, _| repository.branch.clone())
        .ok_or_else(|| anyhow::anyhow!("No current branch"))?;
    let local_branch = SharedString::from(branch.name().to_string());

    // Как в `GitPanel::push`: отслеживаемый upstream задаёт remote и ветку на нём,
    // иначе ветка уйдёт новой с тем же именем.
    let tracked_upstream = branch
        .upstream
        .as_ref()
        .filter(|upstream| matches!(upstream.tracking, UpstreamTracking::Tracked(_)));
    let (target, base_ref) = match tracked_upstream.and_then(|upstream| {
        Some((
            upstream.remote_name()?.to_string(),
            upstream.branch_name()?.to_string(),
            upstream.ref_name.to_string(),
        ))
    }) {
        Some((remote, remote_branch, ref_name)) => (
            PushTarget {
                local_branch: local_branch.clone(),
                remote: remote.into(),
                remote_branch: remote_branch.into(),
                is_new_branch: false,
            },
            ref_name,
        ),
        None => {
            let remotes = repository
                .update(cx, |repository, _| {
                    repository.get_remotes(Some(local_branch.to_string()), true)
                })
                .await;
            let remote = match remotes {
                Ok(Ok(remotes)) => remotes.first().map(|remote| remote.name.to_string()),
                _ => None,
            }
            .unwrap_or_else(|| "origin".to_string());
            // Для новой ветки исходящие — то, чего нет в ветке по умолчанию remote.
            let base_ref = format!("refs/remotes/{remote}/HEAD");
            (
                PushTarget {
                    local_branch: local_branch.clone(),
                    remote: remote.into(),
                    remote_branch: local_branch.clone(),
                    is_new_branch: true,
                },
                base_ref,
            )
        }
    };
    let is_new_branch = target.is_new_branch;
    this.update(cx, |this, cx| {
        this.target = Some(target);
        cx.notify();
    })?;

    let Some(head) = head_sha(repository, cx).await else {
        return Ok(Vec::new());
    };
    let base = match repository
        .update(cx, |repository, _| repository.show(base_ref.clone()))
        .await
    {
        Ok(Ok(details)) => Oid::from_str(&details.sha).ok(),
        Ok(Err(error)) => {
            log::debug!("push dialog: cannot resolve {base_ref}: {error:#}");
            None
        }
        Err(_canceled) => None,
    };
    let Some(base) = base else {
        // Не с чем сравнить (новая ветка, у remote нет HEAD): показываем только HEAD.
        return Ok(if is_new_branch { vec![head] } else { Vec::new() });
    };
    if base == head {
        return Ok(Vec::new());
    }
    load_range(repository, LogSource::Range { from: base, to: head }, cx).await
}

/// [zed-webstorm] Коммиты диапазона через кэш графа репозитория (тот же путь, что у
/// уведомления после pull), от нового к старому.
async fn load_range(
    repository: &Entity<Repository>,
    log_source: LogSource,
    cx: &mut AsyncApp,
) -> anyhow::Result<Vec<Oid>> {
    let log_order = LogOrder::default();
    let graph_key = (log_source.clone(), log_order);
    let (loaded_sender, loaded_receiver) = oneshot::channel::<()>();
    let mut loaded_sender = Some(loaded_sender);
    // Подписка до запроса данных, чтобы не пропустить событие о завершении загрузки
    let _subscription = cx.subscribe(repository, move |_, event: &RepositoryEvent, _| {
        if let RepositoryEvent::GraphEvent(
            event_key,
            GitGraphEvent::FullyLoaded | GitGraphEvent::LoadingError,
        ) = event
            && *event_key == graph_key
            && let Some(sender) = loaded_sender.take()
            && sender.send(()).is_err()
        {
            log::debug!("push dialog stopped waiting for outgoing commits");
        }
    });

    let is_loading = repository.update(cx, |repository, cx| {
        repository
            .graph_data(log_source.clone(), log_order, 0..0, cx)
            .is_loading
    });
    if is_loading {
        let timeout = cx.background_executor().timer(COMMIT_LIST_TIMEOUT);
        if let futures::future::Either::Right(_) =
            futures::future::select(loaded_receiver, timeout).await
        {
            anyhow::bail!("Timed out loading outgoing commits");
        }
    }

    repository.read_with(cx, |repository, _| {
        let graph_data = repository
            .get_graph_data(log_source, log_order)
            .ok_or_else(|| anyhow::anyhow!("Outgoing commits are not loaded"))?;
        if let Some(error) = &graph_data.error {
            anyhow::bail!("{error}");
        }
        Ok(graph_data
            .commit_data
            .iter()
            .take(MAX_OUTGOING_COMMITS)
            .map(|commit| commit.sha)
            .collect())
    })
}

impl EventEmitter<DismissEvent> for PushDialog {}
impl ModalView for PushDialog {}

impl Focusable for PushDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PushDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border_color = cx.theme().colors().border_variant;
        let can_push = self.can_push();
        let push_tags = self.push_tags;

        v_flex()
            .key_context("PushDialog")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_previous))
            .elevation_3(cx)
            .w(rems(56.))
            .h(rems(32.))
            .overflow_hidden()
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_1p5()
                    .border_b_1()
                    .border_color(border_color)
                    .child(
                        Icon::new(IconName::ArrowUp)
                            .size(IconSize::Small)
                            .color(Color::Muted),
                    )
                    .child(Headline::new(self.title.clone()).size(HeadlineSize::XSmall)),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(
                        div()
                            .w_1_2()
                            .h_full()
                            .border_r_1()
                            .border_color(border_color)
                            .child(self.render_commits(cx)),
                    )
                    .child(div().w_1_2().h_full().child(self.render_files(cx))),
            )
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .justify_between()
                    .border_t_1()
                    .border_color(border_color)
                    .child(
                        Checkbox::new("push-dialog-tags", ToggleState::from(push_tags))
                            .label("Push tags")
                            .on_click(cx.listener(|this, state: &ToggleState, _, cx| {
                                this.push_tags = state.selected();
                                cx.notify();
                            })),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("push-dialog-cancel", "Cancel")
                                    .style(ButtonStyle::Subtle)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel(&menu::Cancel, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("push-dialog-push", "Push")
                                    .style(ButtonStyle::Filled)
                                    .disabled(!can_push)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm(&menu::Confirm, window, cx);
                                    })),
                            ),
                    ),
            )
    }
}
