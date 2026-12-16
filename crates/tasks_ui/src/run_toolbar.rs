//! [zed-webstorm] Тулбар запуска в заголовке окна, как в JetBrains IDE:
//! выпадающий список конфигураций (задачи Zed из `.zed/tasks.json` всех видимых worktree
//! и глобального `tasks.json`) и кнопка ▶, запускающая выбранную конфигурацию.

use gpui::{
    Action as _, App, Context, Entity, IntoElement, Render, Subscription, TaskExt as _,
    WeakEntity, Window,
};
use project::{Project, TaskSourceKind};
use task::{TaskContext, TaskTemplate};
use ui::{ContextMenu, PopoverMenu, Tooltip, prelude::*};
use workspace::Workspace;

use crate::{Spawn, task_contexts};

/// Одна run-конфигурация: задача из tasks.json вместе с источником (какой worktree/файл).
#[derive(Clone)]
struct RunConfiguration {
    kind: TaskSourceKind,
    template: TaskTemplate,
}

impl RunConfiguration {
    /// Имя конфигурации в списке.
    fn label(&self) -> SharedString {
        SharedString::from(self.template.label.clone())
    }

    /// Та же ли это конфигурация (источник и имя совпадают), даже если её тело в tasks.json поменялось.
    fn is_same(&self, other: &RunConfiguration) -> bool {
        self.kind == other.kind && self.template.label == other.template.label
    }
}

/// Тулбар запуска: список конфигураций + кнопка ▶.
pub struct RunToolbar {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    /// Доступные конфигурации (кеш; перечитывается при изменениях проекта и при открытии меню).
    configurations: Vec<RunConfiguration>,
    /// Выбранная конфигурация; `None` — ещё ничего не выбрано.
    selected: Option<RunConfiguration>,
    _subscriptions: Vec<Subscription>,
}

impl RunToolbar {
    /// Создаёт тулбар и подписывается на изменения списка задач проекта.
    pub fn new(workspace: &Workspace, cx: &mut Context<Self>) -> Self {
        let project = workspace.project().clone();
        let mut subscriptions = Vec::new();
        if let Some(inventory) = project.read(cx).task_store().read(cx).task_inventory().cloned() {
            subscriptions.push(cx.observe(&inventory, |this, _, cx| this.refresh(cx)));
        }
        // Inventory задач не оповещает подписчиков, когда подгружает `.zed/tasks.json`
        // (обновляется без cx.notify). Косвенный сигнал успешной загрузки локального
        // tasks.json — проект прячет тост «local-tasks-…»; плюс перечитываем список
        // при изменениях файлов и добавлении worktree.
        subscriptions.push(cx.subscribe(&project, |this, _, event, cx| match event {
            project::Event::WorktreeAdded(_)
            | project::Event::WorktreeRemoved(_)
            | project::Event::WorktreeUpdatedEntries(..) => this.refresh(cx),
            project::Event::HideToast { notification_id }
                if notification_id.starts_with("local-tasks-") =>
            {
                this.refresh(cx)
            }
            _ => {}
        }));
        let mut this = Self {
            workspace: workspace.weak_handle(),
            project,
            configurations: Vec::new(),
            selected: None,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        // Задачи (особенно глобальные и из нескольких worktree) грузятся асинхронно
        // и в разное время, поэтому первые полминуты перечитываем список периодически,
        // не останавливаясь на первом непустом результате: иначе задачи, загруженные
        // позже (например, `.zed/tasks.json` после глобального), в список не попадали.
        cx.spawn(async move |this, cx| {
            for _ in 0..15 {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        this
    }

    /// Перечитывает список конфигураций из tasks.json всех видимых worktree и глобального tasks.json.
    ///
    /// Языковые задачи (например, скрипты package.json) зависят от открытого файла
    /// и в список конфигураций не попадают.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let project = self.project.read(cx);
        let Some(inventory) = project.task_store().read(cx).task_inventory().cloned() else {
            return;
        };
        let worktrees = project
            .visible_worktrees(cx)
            .map(|worktree| worktree.read(cx).id())
            .collect::<Vec<_>>();
        let mut configurations: Vec<RunConfiguration> = Vec::new();
        for (kind, template) in inventory.read(cx).user_task_templates(worktrees) {
            let configuration = RunConfiguration { kind, template };
            if !configurations
                .iter()
                .any(|existing| existing.is_same(&configuration))
            {
                configurations.push(configuration);
            }
        }

        // Сохраняем выбор, если такая конфигурация ещё есть (берём её свежую версию);
        // иначе — первая из списка
        let selected = self
            .selected
            .as_ref()
            .and_then(|selected| {
                configurations
                    .iter()
                    .find(|configuration| configuration.is_same(selected))
            })
            .or_else(|| configurations.first())
            .cloned();

        let changed = configurations.len() != self.configurations.len()
            || configurations
                .iter()
                .zip(&self.configurations)
                .any(|(new, old)| !new.is_same(old) || new.template != old.template)
            || selected.as_ref().map(RunConfiguration::label)
                != self.selected.as_ref().map(RunConfiguration::label);
        self.configurations = configurations;
        self.selected = selected;
        if changed {
            cx.notify();
        }
    }

    /// Запускает конфигурацию с контекстом её worktree (переменные `$ZED_WORKTREE_ROOT` и т.п.).
    fn run_configuration(
        workspace: &WeakEntity<Workspace>,
        configuration: RunConfiguration,
        window: &mut Window,
        cx: &mut App,
    ) {
        workspace
            .update(cx, |workspace, cx| {
                let task_contexts = task_contexts(workspace, window, cx);
                cx.spawn_in(window, async move |workspace, cx| {
                    let task_contexts = task_contexts.await;
                    workspace.update_in(cx, |workspace, window, cx| {
                        let default_context = TaskContext::default();
                        let task_context = task_contexts
                            .context_for_task(&configuration.kind, &configuration.template)
                            .unwrap_or(&default_context);
                        workspace.schedule_task(
                            configuration.kind.clone(),
                            &configuration.template,
                            task_context,
                            false,
                            window,
                            cx,
                        );
                    })
                })
                .detach_and_log_err(cx);
            })
            .ok();
    }

    /// Открывает модалку со всеми задачами (аналог «Edit Configurations…» в JetBrains).
    fn open_all_tasks(workspace: &WeakEntity<Workspace>, window: &mut Window, cx: &mut App) {
        workspace
            .update(cx, |workspace, cx| {
                crate::spawn_task_or_modal(
                    workspace,
                    &Spawn::ViaModal {
                        reveal_target: None,
                    },
                    window,
                    cx,
                )
            })
            .ok();
    }

    /// Строит выпадающий список конфигураций, перечитав задачи в момент открытия.
    fn build_menu(
        this: WeakEntity<Self>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Entity<ContextMenu>> {
        // Перечитываем список при открытии, чтобы не показывать устаревший или пустой кеш
        let (configurations, selected) = this
            .update(cx, |this, cx| {
                this.refresh(cx);
                (this.configurations.clone(), this.selected.clone())
            })
            .ok()?;

        Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
            if configurations.is_empty() {
                menu = menu.label("No configurations in .zed/tasks.json");
            }
            for configuration in configurations {
                let label = configuration.label();
                let is_selected = selected
                    .as_ref()
                    .is_some_and(|selected| selected.is_same(&configuration));
                let render_entry = {
                    let workspace = workspace.clone();
                    let configuration = configuration.clone();
                    move |_: &mut Window, _: &mut App| {
                        let workspace = workspace.clone();
                        let configuration = configuration.clone();
                        h_flex()
                            .w_full()
                            .gap_1p5()
                            .justify_between()
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .child(Icon::new(IconName::Check).size(IconSize::Small).color(
                                        if is_selected {
                                            Color::Accent
                                        } else {
                                            Color::Hidden
                                        },
                                    ))
                                    .child(Label::new(label.clone()).truncate()),
                            )
                            // ▶ справа у пункта — запуск прямо из списка, без смены выбора
                            .child(
                                IconButton::new("run-configuration-from-menu", IconName::PlayFilled)
                                    .icon_color(Color::Success)
                                    .icon_size(IconSize::XSmall)
                                    .tooltip(Tooltip::text(format!("Run '{label}'")))
                                    .on_click(move |_, window, cx| {
                                        // Кнопка гасит клик, поэтому меню закрываем сами
                                        window.dispatch_action(menu::Cancel.boxed_clone(), cx);
                                        Self::run_configuration(
                                            &workspace,
                                            configuration.clone(),
                                            window,
                                            cx,
                                        );
                                    }),
                            )
                            .into_any_element()
                    }
                };
                let handler = {
                    let this = this.clone();
                    let workspace = workspace.clone();
                    move |window: &mut Window, cx: &mut App| {
                        // Alt-клик — сразу запустить; обычный клик — выбрать конфигурацию
                        if window.modifiers().alt {
                            Self::run_configuration(&workspace, configuration.clone(), window, cx);
                            return;
                        }
                        let configuration = configuration.clone();
                        this.update(cx, |this, cx| {
                            this.selected = Some(configuration);
                            cx.notify();
                        })
                        .ok();
                    }
                };
                menu = menu.custom_entry(render_entry, handler);
            }
            // Как «Edit Configurations…» в JetBrains: открыть список всех задач
            let workspace = workspace.clone();
            menu.separator().entry("All Tasks…", None, move |window, cx| {
                Self::open_all_tasks(&workspace, window, cx)
            })
        }))
    }
}

impl Render for RunToolbar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let workspace = self.workspace.clone();
        let selected_label = self.selected.as_ref().map(RunConfiguration::label);

        // Выпадающий список конфигураций
        let picker = PopoverMenu::new("run-configurations-menu")
            .menu({
                let workspace = workspace.clone();
                move |window, cx| Self::build_menu(this.clone(), workspace.clone(), window, cx)
            })
            .trigger_with_tooltip(
                Button::new(
                    "run-configuration-trigger",
                    selected_label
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

        // Кнопка ▶ — запуск выбранной конфигурации; без выбора — модалка со всеми задачами
        let selected = self.selected.clone();
        let run_button = IconButton::new("run-selected-configuration", IconName::PlayFilled)
            .icon_color(Color::Success)
            .icon_size(IconSize::Small)
            .tooltip(Tooltip::text(match &selected_label {
                Some(label) => format!("Run '{label}'"),
                None => "Run…".to_string(),
            }))
            .on_click(move |_, window, cx| match selected.clone() {
                Some(configuration) => {
                    Self::run_configuration(&workspace, configuration, window, cx)
                }
                None => Self::open_all_tasks(&workspace, window, cx),
            });

        h_flex().gap_0p5().child(picker).child(run_button)
    }
}
