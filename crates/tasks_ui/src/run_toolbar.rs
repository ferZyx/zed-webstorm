//! [zed-webstorm] Тулбар запуска в заголовке окна, как в JetBrains IDE:
//! выпадающий список конфигураций (задачи Zed из `.zed/tasks.json` и глобального
//! `tasks.json`) и кнопка ▶, запускающая выбранную конфигурацию.

use gpui::{
    App, Context, Entity, IntoElement, Render, Subscription, TaskExt as _, WeakEntity, Window,
};
use project::{Project, TaskSourceKind};
use ui::{ContextMenu, PopoverMenu, Tooltip, prelude::*};
use workspace::Workspace;

use crate::{Spawn, spawn_tasks_filtered};

/// Тулбар запуска: список конфигураций + кнопка ▶.
pub struct RunToolbar {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    /// Имена доступных конфигураций (кеш, обновляется при изменении tasks.json).
    labels: Vec<SharedString>,
    /// Выбранная конфигурация; `None` — ещё ничего не выбрано.
    selected: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl RunToolbar {
    /// Создаёт тулбар и подписывается на изменения списка задач проекта.
    pub fn new(workspace: &Workspace, cx: &mut Context<Self>) -> Self {
        let project = workspace.project().clone();
        let mut subscriptions = Vec::new();
        // Перечитываем список, когда меняется inventory задач (правка tasks.json и т.п.)
        if let Some(inventory) = project.read(cx).task_store().read(cx).task_inventory().cloned() {
            subscriptions.push(cx.observe(&inventory, |this, _, cx| this.refresh(cx)));
        }
        // Inventory задач не оповещает подписчиков, когда подгружает `.zed/tasks.json`
        // (обновляется без cx.notify), поэтому дополнительно перечитываем список
        // при изменениях файлов проекта и при добавлении worktree.
        subscriptions.push(cx.subscribe(&project, |this, _, event, cx| {
            if matches!(
                event,
                project::Event::WorktreeAdded(_) | project::Event::WorktreeUpdatedEntries(..)
            ) {
                this.refresh(cx);
            }
        }));
        let mut this = Self {
            workspace: workspace.weak_handle(),
            project,
            labels: Vec::new(),
            selected: None,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        // Задачи грузятся асинхронно после открытия проекта: пока список пуст,
        // перечитываем его несколько раз в первые секунды.
        cx.spawn(async move |this, cx| {
            for _ in 0..20 {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let is_empty = this
                    .update(cx, |this, cx| {
                        this.refresh(cx);
                        this.labels.is_empty()
                    })
                    .unwrap_or(false);
                if !is_empty {
                    break;
                }
            }
        })
        .detach();
        this
    }

    /// Асинхронно перечитывает список конфигураций из задач проекта и глобальных задач.
    ///
    /// Берём только задачи, заданные пользователем (tasks.json проекта и глобальный):
    /// языковые задачи зависят от открытого файла и в список конфигураций не попадают.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let project = self.project.read(cx);
        let Some(inventory) = project.task_store().read(cx).task_inventory().cloned() else {
            return;
        };
        let worktree = project.visible_worktrees(cx).next().map(|tree| tree.read(cx).id());
        let list = inventory.read(cx).list_tasks(None, None, worktree, cx);
        cx.spawn(async move |this, cx| {
            let tasks = list.await;
            this.update(cx, |this, cx| {
                let mut labels: Vec<SharedString> = Vec::new();
                for (kind, template) in tasks {
                    let is_user_task = matches!(
                        kind,
                        TaskSourceKind::Worktree { .. } | TaskSourceKind::AbsPath { .. }
                    );
                    let label = SharedString::from(template.label);
                    if is_user_task && !labels.contains(&label) {
                        labels.push(label);
                    }
                }
                // Сохраняем выбор, если такая конфигурация ещё есть; иначе — первая из списка
                if !this.selected.as_ref().is_some_and(|s| labels.contains(s)) {
                    this.selected = labels.first().cloned();
                }
                this.labels = labels;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Запускает конфигурацию с указанным именем; без имени — открывает список задач.
    fn run(
        workspace: &WeakEntity<Workspace>,
        label: Option<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) {
        workspace
            .update(cx, |workspace, cx| match label {
                Some(label) => spawn_tasks_filtered(
                    move |(_, template)| template.label == label.as_ref(),
                    None,
                    window,
                    cx,
                )
                .detach_and_log_err(cx),
                None => crate::spawn_task_or_modal(
                    workspace,
                    &Spawn::ViaModal {
                        reveal_target: None,
                    },
                    window,
                    cx,
                ),
            })
            .ok();
    }
}

impl Render for RunToolbar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let labels = self.labels.clone();
        let selected = self.selected.clone();
        let workspace = self.workspace.clone();

        // Выпадающий список конфигураций
        let picker = PopoverMenu::new("run-configurations-menu")
            .menu({
                let workspace = workspace.clone();
                move |window, cx| {
                    let labels = labels.clone();
                    let selected = selected.clone();
                    let this = this.clone();
                    let workspace = workspace.clone();
                    Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
                        for label in labels {
                            let is_selected = selected.as_ref() == Some(&label);
                            let this = this.clone();
                            menu = menu.toggleable_entry(
                                label.clone(),
                                is_selected,
                                IconPosition::Start,
                                None,
                                move |_, cx| {
                                    let label = label.clone();
                                    this.update(cx, |this, cx| {
                                        this.selected = Some(label);
                                        cx.notify();
                                    })
                                    .ok();
                                },
                            );
                        }
                        // Как «Edit Configurations…» в JetBrains: открыть список всех задач
                        menu.separator().entry("All Tasks…", None, move |window, cx| {
                            Self::run(&workspace, None, window, cx)
                        })
                    }))
                }
            })
            .trigger_with_tooltip(
                Button::new(
                    "run-configuration-trigger",
                    self.selected
                        .clone()
                        .unwrap_or_else(|| SharedString::from("Run…")),
                )
                .label_size(LabelSize::Small)
                .end_icon(
                    Icon::new(IconName::ChevronDown)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                ),
                Tooltip::text("Run Configurations"),
            )
            .anchor(gpui::Anchor::TopRight);

        // Кнопка ▶ — запуск выбранной конфигурации
        let selected = self.selected.clone();
        let run_button = IconButton::new("run-selected-configuration", IconName::PlayFilled)
            .icon_color(Color::Success)
            .icon_size(IconSize::Small)
            .tooltip(Tooltip::text(match &self.selected {
                Some(label) => format!("Run '{label}'"),
                None => "Run…".to_string(),
            }))
            .on_click(move |_, window, cx| Self::run(&workspace, selected.clone(), window, cx));

        h_flex().gap_0p5().child(picker).child(run_button)
    }
}
