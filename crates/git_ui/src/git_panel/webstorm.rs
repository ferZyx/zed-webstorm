//! [zed-webstorm] Поведение git panel как окна Commit в WebStorm: превью диффа файла
//! по одиночному клику и постоянная вкладка по двойному, тулбар над деревом изменений
//! (Refresh, Rollback, Expand All, Collapse All) и действия для этого тулбара.

use collections::HashSet;
use futures::FutureExt as _;
use futures::future::Shared;
use git::{RestoreFile, repository::RepoPath};
use gpui::{Action, Entity, EntityId, Task, actions};
use project::git_store::GitStore;
use ui::{Tab, Tooltip, prelude::*};
use workspace::notifications::NotifyResultExt as _;

use super::{GitPanel, GitPanelSettings};
use crate::solo_diff_view::SoloDiffView;
use settings::Settings as _;

actions!(
    git_panel,
    [
        /// [zed-webstorm] Перечитывает статус git во всех репозиториях проекта
        /// (кнопка Refresh в окне Commit WebStorm).
        RefreshChanges,
        /// [zed-webstorm] Раскрывает все папки и группы дерева изменений.
        ExpandAllDirectories,
        /// [zed-webstorm] Сворачивает все папки дерева изменений.
        CollapseAllDirectories,
    ]
);

/// [zed-webstorm] Solo-дифф, который открывается по одиночному клику. Двойной клик
/// дожидается этой же задачи, а не открывает дифф заново: первый клик двойного
/// приходит раньше, и без этого получились бы две вкладки одного файла.
pub(super) struct PendingSoloDiffPreview {
    repo_path: RepoPath,
    task: Shared<Task<Option<Entity<SoloDiffView>>>>,
}

impl GitPanel {
    /// [zed-webstorm] Открывает solo-дифф выбранного файла по клику: одиночный клик —
    /// в превью-вкладке (фокус остаётся в панели), двойной — в постоянной вкладке
    /// с фокусом в диффе. Если дифф этого файла уже открыт, он просто активируется.
    pub(super) fn open_solo_diff_on_click(
        &mut self,
        permanent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Для веток и мультивыделения — штатное поведение upstream
        // (дифф ветки / по вкладке на каждый отмеченный файл).
        if self.is_branch_mode() {
            self.open_solo_diff(&Default::default(), window, cx);
            return;
        }
        let rows = self.effective_file_rows();
        let [(entry, section)] = rows.as_slice() else {
            self.open_solo_diff(&Default::default(), window, cx);
            return;
        };
        let Some(repository) = self.active_repository.clone() else {
            return;
        };
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };

        let pending = self
            .pending_solo_diff_preview
            .take()
            .filter(|pending| pending.repo_path == entry.repo_path);

        // Вкладки solo-диффа, открытые до клика: превью делаем только из новой вкладки,
        // уже открытую постоянную вкладку одиночный клик не превращает в превью.
        let mut existing_view_ids: Option<HashSet<EntityId>> = None;
        let opened = match pending {
            Some(pending) if permanent => pending.task,
            _ => {
                existing_view_ids = Some(
                    workspace
                        .read(cx)
                        .items_of_type::<SoloDiffView>(cx)
                        .map(|view| view.entity_id())
                        .collect(),
                );
                let open_task = SoloDiffView::open_or_focus(
                    entry.clone(),
                    repository,
                    Self::diff_base_for_section(*section),
                    self.workspace.clone(),
                    window,
                    cx,
                );
                let workspace = self.workspace.clone();
                cx.spawn(async move |_, cx| {
                    open_task.await.notify_workspace_async_err(workspace, cx)
                })
                .shared()
            }
        };

        if !permanent {
            self.pending_solo_diff_preview = Some(PendingSoloDiffPreview {
                repo_path: entry.repo_path.clone(),
                task: opened.clone(),
            });
        }

        let weak_workspace = self.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Some(view) = opened.await else {
                return;
            };
            weak_workspace
                .update_in(cx, |workspace, window, cx| {
                    let Some(pane) = workspace.pane_for(&view) else {
                        return;
                    };
                    let view_id = view.entity_id();
                    if permanent {
                        // Двойной клик: превью-вкладка становится обычной, фокус — в дифф.
                        pane.update(cx, |pane, _| pane.unpreview_item_if_preview(view_id));
                        workspace.activate_item(&view, true, true, window, cx);
                    } else if existing_view_ids
                        .as_ref()
                        .is_some_and(|ids| !ids.contains(&view_id))
                    {
                        // Новая вкладка по одиночному клику заменяет прежнее превью.
                        pane.update(cx, |pane, cx| {
                            pane.replace_preview_item_id(view_id, window, cx);
                        });
                    }
                })
                .ok();
            if !permanent {
                // Как в дереве Commit WebStorm: после одиночного клика фокус в списке,
                // стрелками можно идти дальше по файлам.
                this.update_in(cx, |this, window, cx| {
                    this.focus_handle.focus(window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// [zed-webstorm] Обработчик `RefreshChanges`: пересканировать репозитории проекта.
    pub(super) fn refresh_changes(
        &mut self,
        _: &RefreshChanges,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Публичного «rescan одного репозитория» в git-слое нет; этот вызов
        // ставит в очередь сканирование всех локальных репозиториев.
        GitStore::rescan_after_global_config_write(cx);
    }

    /// [zed-webstorm] Обработчик `ExpandAllDirectories`: раскрыть все папки и группы.
    pub(super) fn expand_all_directories(
        &mut self,
        _: &ExpandAllDirectories,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.collapsed_sections.clear();
        self.set_all_directories_expanded(true, window, cx);
    }

    /// [zed-webstorm] Обработчик `CollapseAllDirectories`: свернуть все папки
    /// (группы Changes / Unversioned остаются раскрытыми, видны папки верхнего уровня).
    pub(super) fn collapse_all_directories(
        &mut self,
        _: &CollapseAllDirectories,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_all_directories_expanded(false, window, cx);
    }

    /// [zed-webstorm] Ставит всем папкам дерева одно состояние раскрытия
    /// и перестраивает видимые строки. В плоском режиме только обновляет список.
    fn set_all_directories_expanded(
        &mut self,
        expanded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.view_mode.tree_state_mut() {
            for value in state.expanded_dirs.values_mut() {
                *value = expanded;
            }
            self.tree_expanded_dirs = state.expanded_dirs.clone();
        }
        self.update_visible_entries(window, cx);
    }

    /// [zed-webstorm] Тулбар над деревом изменений, как в окне Commit WebStorm:
    /// Refresh, Rollback (откат выбранного с подтверждением), справа Expand All / Collapse All.
    pub(super) fn render_webstorm_changes_toolbar(
        &self,
        can_rollback: bool,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        self.active_repository.as_ref()?;
        let focus_handle = self.focus_handle.clone();
        let button =
            |id: &'static str, icon: IconName, title: &'static str, action: Box<dyn Action>| {
                IconButton::new(id, icon)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::for_action_title_in(
                        title,
                        action.as_ref(),
                        &focus_handle,
                    ))
            };

        let is_tree_view = GitPanelSettings::get_global(cx).tree_view;
        let has_selection = self.selected_entry.is_some() || !self.marked_entries.is_empty();

        Some(
            h_flex()
                .id("git-panel-webstorm-toolbar")
                .flex_none()
                .w_full()
                .h(Tab::container_height(cx))
                .px_1()
                .gap_0p5()
                .justify_between()
                .border_b_1()
                .border_color(cx.theme().colors().border_variant)
                .child(
                    h_flex()
                        .gap_0p5()
                        .child(
                            button(
                                "git-panel-refresh",
                                IconName::RotateCw,
                                "Refresh",
                                Box::new(RefreshChanges),
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.refresh_changes(&RefreshChanges, window, cx);
                                },
                            )),
                        )
                        .when(can_rollback, |this| {
                            this.child(
                                button(
                                    "git-panel-rollback",
                                    IconName::Undo,
                                    "Rollback…",
                                    Box::new(RestoreFile::default()),
                                )
                                .disabled(!has_selection)
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        // Штатный откат upstream: со своим диалогом подтверждения.
                                        this.revert_selected(
                                            &RestoreFile { skip_prompt: false },
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                            )
                        }),
                )
                .when(is_tree_view, |this| {
                    this.child(
                        h_flex()
                            .gap_0p5()
                            .child(
                                button(
                                    "git-panel-expand-all",
                                    IconName::ExpandVertical,
                                    "Expand All",
                                    Box::new(ExpandAllDirectories),
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.expand_all_directories(
                                            &ExpandAllDirectories,
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .child(
                                button(
                                    "git-panel-collapse-all",
                                    IconName::FoldVertical,
                                    "Collapse All",
                                    Box::new(CollapseAllDirectories),
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.collapse_all_directories(
                                            &CollapseAllDirectories,
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                            ),
                    )
                }),
        )
    }
}
