//! [zed-webstorm] Вкладка «Compare: <ветка> and <текущая>», как «Compare with Current» в
//! WebStorm: две половины по вертикали, каждая — лог коммитов с поиском, графом и панелью
//! деталей коммита (файлы сверху, информация снизу). Верхняя половина — коммиты, которые
//! есть в выбранной ветке и нет в текущей (`git log <текущая>..<ветка>`), нижняя — наоборот.

use std::rc::Rc;

use git::repository::{Branch, LogSource};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, SharedString,
    WeakEntity, Window, actions,
};
use project::git_store::{GitStore, Repository, RepositoryId};
use ui::prelude::*;
use workspace::{
    Workspace,
    item::{Item, ItemEvent},
};

use crate::git_graph::{GitGraph, GitGraphBannerRenderer};
use crate::picker_prompt;

actions!(
    git,
    [
        /// [zed-webstorm] Сравнить выбранную ветку с текущей: коммиты, которых нет в одной из них.
        CompareBranches,
    ]
);

/// [zed-webstorm] Ревизия текущей ветки, если HEAD отсоединён.
const HEAD_REVISION: &str = "HEAD";

/// [zed-webstorm] Регистрирует действие `git::CompareBranches` в каждом workspace.
pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(compare_branches);
    })
    .detach();
}

/// [zed-webstorm] Ветка, участвующая в сравнении: полное имя ссылки для git и короткое для подписей.
#[derive(Clone, PartialEq, Eq)]
struct ComparedRef {
    /// `refs/heads/…`, `refs/remotes/…` или `HEAD` — полное имя, чтобы не спутать ветку с тегом.
    revision: SharedString,
    /// Имя ветки, как его видит пользователь (`main`, `origin/main`).
    name: SharedString,
}

impl ComparedRef {
    /// [zed-webstorm] Ссылка из ветки git.
    fn from_branch(branch: &Branch) -> Self {
        Self {
            revision: branch.ref_name.clone(),
            name: SharedString::from(branch.name().to_string()),
        }
    }

    /// [zed-webstorm] Текущая ветка репозитория; при detached HEAD — сам `HEAD`.
    fn current(repository: &Repository) -> Self {
        repository
            .branch
            .as_ref()
            .map(Self::from_branch)
            .unwrap_or_else(|| Self {
                revision: SharedString::new_static(HEAD_REVISION),
                name: SharedString::new_static(HEAD_REVISION),
            })
    }
}

/// [zed-webstorm] Вкладка сравнения двух веток.
pub struct BranchCompareView {
    repo_id: RepositoryId,
    /// Выбранная в попапе ветка.
    branch: ComparedRef,
    /// Текущая ветка на момент открытия вкладки.
    current: ComparedRef,
    /// Коммиты, которые есть в `branch` и нет в `current`.
    incoming_graph: Entity<GitGraph>,
    /// Коммиты, которые есть в `current` и нет в `branch`.
    outgoing_graph: Entity<GitGraph>,
}

impl BranchCompareView {
    /// [zed-webstorm] Открывает вкладку сравнения `branch` с текущей веткой репозитория.
    /// Если такая вкладка уже открыта — активирует её.
    pub fn open(
        workspace: &mut Workspace,
        repository: Entity<Repository>,
        branch: &Branch,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let (repo_id, current) = {
            let repository = repository.read(cx);
            (repository.id, ComparedRef::current(repository))
        };
        let branch = ComparedRef::from_branch(branch);

        let existing = workspace
            .items_of_type::<BranchCompareView>(cx)
            .find(|view| {
                let view = view.read(cx);
                view.repo_id == repo_id && view.branch == branch && view.current == current
            });
        if let Some(existing) = existing {
            workspace.activate_item(&existing, true, true, window, cx);
            return;
        }

        let git_store = workspace.project().read(cx).git_store().clone();
        let workspace_handle = workspace.weak_handle();
        let view = cx.new(|cx| {
            Self::new(
                repo_id,
                git_store,
                workspace_handle,
                branch,
                current,
                window,
                cx,
            )
        });
        workspace.add_item_to_active_pane(Box::new(view), None, true, window, cx);
    }

    /// [zed-webstorm] Создаёт обе половины сравнения.
    fn new(
        repo_id: RepositoryId,
        git_store: Entity<GitStore>,
        workspace: WeakEntity<Workspace>,
        branch: ComparedRef,
        current: ComparedRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let incoming_graph = new_range_graph(
            repo_id,
            git_store.clone(),
            workspace.clone(),
            &current,
            &branch,
            window,
            cx,
        );
        let outgoing_graph =
            new_range_graph(repo_id, git_store, workspace, &branch, &current, window, cx);
        Self {
            repo_id,
            branch,
            current,
            incoming_graph,
            outgoing_graph,
        }
    }

    /// [zed-webstorm] Заголовок вкладки, как в WebStorm.
    fn title(&self) -> SharedString {
        format!("Compare: {} and {}", self.branch.name, self.current.name).into()
    }
}

/// [zed-webstorm] Граф коммитов диапазона `excluded..included`: коммиты, которые есть в
/// `included` и нет в `excluded`, с жёлтой плашкой-пояснением и подписью для пустого списка.
fn new_range_graph(
    repo_id: RepositoryId,
    git_store: Entity<GitStore>,
    workspace: WeakEntity<Workspace>,
    excluded: &ComparedRef,
    included: &ComparedRef,
    window: &mut Window,
    cx: &mut App,
) -> Entity<GitGraph> {
    // Диапазон передаётся git как одна ревизия `a..b` — так же, как имя ветки
    let log_source =
        LogSource::Branch(format!("{}..{}", excluded.revision, included.revision).into());
    let banner = compare_banner(included.name.clone(), excluded.name.clone());
    let empty_state_text: SharedString = format!(
        "{} contains all commits from {}",
        excluded.name, included.name
    )
    .into();
    cx.new(|cx| {
        let mut graph = GitGraph::new(repo_id, git_store, workspace, Some(log_source), window, cx);
        graph.set_compare_decorations(Some(banner), Some(empty_state_text), cx);
        graph
    })
}

/// [zed-webstorm] Плашка «⚠ Commits that exist in <included> but don't exist in <excluded>».
fn compare_banner(included: SharedString, excluded: SharedString) -> GitGraphBannerRenderer {
    Rc::new(move |_window, cx| {
        let colors = cx.theme().colors();
        let status = cx.theme().status();
        h_flex()
            .w_full()
            .px_3()
            .py_2()
            .gap_2()
            .items_start()
            .bg(status.warning_background.opacity(0.25))
            .border_b_1()
            .border_color(colors.border_variant)
            .child(
                Icon::new(IconName::Warning)
                    .size(IconSize::Small)
                    .color(Color::Warning),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_1()
                    .child(Label::new("Commits that exist in"))
                    .child(Label::new(included.clone()).weight(FontWeight::BOLD))
                    .child(Label::new("but don't exist in"))
                    .child(Label::new(excluded.clone()).weight(FontWeight::BOLD)),
            )
            .into_any_element()
    })
}

/// [zed-webstorm] Обработчик `git::CompareBranches`: выбор ветки из списка и открытие сравнения
/// с текущей веткой активного репозитория.
fn compare_branches(
    workspace: &mut Workspace,
    _: &CompareBranches,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(repository) = workspace.project().read(cx).active_repository(cx) else {
        return;
    };
    let branches = repository.update(cx, |repository, _| repository.branches());
    let workspace_handle = workspace.weak_handle();
    cx.spawn_in(window, async move |_, cx| {
        let scan = branches.await??;
        // Текущую ветку сравнивать не с чем — убираем её из списка
        let candidates: Vec<Branch> = scan
            .branches
            .into_iter()
            .filter(|branch| !branch.is_head)
            .collect();
        let options = candidates
            .iter()
            .map(|branch| SharedString::from(branch.name().to_string()))
            .collect();
        let selection = workspace_handle.update_in(cx, |_, window, cx| {
            picker_prompt::prompt(
                "Compare with current branch",
                options,
                workspace_handle.clone(),
                window,
                cx,
            )
        })?;
        let Some(branch) = selection.await.and_then(|ix| candidates.get(ix)) else {
            return anyhow::Ok(());
        };
        workspace_handle.update_in(cx, |workspace, window, cx| {
            BranchCompareView::open(workspace, repository, branch, window, cx);
        })?;
        anyhow::Ok(())
    })
    .detach_and_log_err(cx);
}

impl EventEmitter<ItemEvent> for BranchCompareView {}

impl Focusable for BranchCompareView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.incoming_graph.focus_handle(cx)
    }
}

impl Item for BranchCompareView {
    type Event = ItemEvent;

    fn tab_icon(&self, _window: &Window, _cx: &App) -> Option<Icon> {
        Some(Icon::new(IconName::GitBranch))
    }

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        self.title()
    }

    fn tab_tooltip_text(&self, _cx: &App) -> Option<SharedString> {
        Some(self.title())
    }

    fn show_toolbar(&self) -> bool {
        false
    }

    fn to_item_events(event: &Self::Event, f: &mut dyn FnMut(ItemEvent)) {
        f(*event)
    }
}

impl Render for BranchCompareView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().colors().editor_background)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.incoming_graph.clone()),
            )
            .child(div().h_px().w_full().bg(cx.theme().colors().border))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.outgoing_graph.clone()),
            )
    }
}
