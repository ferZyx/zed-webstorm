//! [zed-webstorm] Шапка project panel как в WebStorm: заголовок «Project» слева и кнопки
//! «Select Opened File», «Expand All», «Collapse All» справа, плюс действие
//! `project_panel::SelectOpenedFile`.

use gpui::{Action, AnyElement, Div, FontWeight, Stateful, actions};
use ui::{Tab, Tooltip, prelude::*};
use util::ResultExt as _;
use workspace::Workspace;

use crate::{CollapseAllEntries, ExpandAllEntries, ProjectPanel};

actions!(
    project_panel,
    [
        /// [zed-webstorm] Выделяет в дереве проекта файл активной вкладки редактора:
        /// раскрывает родительские папки, прокручивает к нему и фокусирует панель.
        SelectOpenedFile,
    ]
);

/// [zed-webstorm] Регистрирует действие `SelectOpenedFile` на уровне workspace,
/// чтобы оно работало и из редактора, и когда фокус в самой панели.
pub(crate) fn register(workspace: &mut Workspace) {
    workspace.register_action(|workspace, _: &SelectOpenedFile, window, cx| {
        // Путь берём до смены фокуса: активная вкладка центра от фокуса панели не зависит.
        let Some(project_path) = workspace
            .active_item(cx)
            .and_then(|item| item.project_path(cx))
        else {
            return;
        };
        let Some(panel) = workspace.focus_panel::<ProjectPanel>(window, cx) else {
            return;
        };
        // Откладываем до конца текущего обновления: `reveal_entry` читает workspace,
        // а он здесь уже обновляется — повторный доступ к нему роняет приложение.
        panel.update(cx, |_, cx| {
            cx.defer_in(window, move |panel, window, cx| {
                panel.select_opened_file(&project_path, window, cx);
            });
        });
    });
}

impl ProjectPanel {
    /// [zed-webstorm] Находит запись дерева для `project_path` и выделяет её
    /// через штатный `reveal_entry` (раскрытие папок + прокрутка).
    fn select_opened_file(
        &mut self,
        project_path: &project::ProjectPath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry_id) = self
            .project
            .read(cx)
            .entry_for_path(project_path, cx)
            .map(|entry| entry.id)
        else {
            return;
        };
        // skip_ignored = false: как в WebStorm, показываем файл даже если он в .gitignore.
        self.reveal_entry(self.project.clone(), entry_id, false, window, cx)
            .log_err();
    }

    /// [zed-webstorm] Рисует строку шапки панели: заголовок и кнопки действий справа.
    fn render_webstorm_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let focus_handle = self.focus_handle.clone();
        // Кнопки отправляют действия через dispatch, а не вызывают методы панели напрямую:
        // обработчики на уровне workspace сами обновят панель (и фокусируют её для прицела).
        let button =
            |id: &'static str, icon: IconName, title: &'static str, action: Box<dyn Action>| {
                IconButton::new(id, icon)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::for_action_title_in(
                        title,
                        action.as_ref(),
                        &focus_handle,
                    ))
                    .on_click(move |_, window, cx| {
                        window.dispatch_action(action.boxed_clone(), cx);
                    })
            };

        h_flex()
            .id("project-panel-webstorm-header")
            .flex_none()
            .w_full()
            .h(Tab::container_height(cx))
            .px_2()
            .justify_between()
            .border_b_1()
            .border_color(cx.theme().colors().border)
            .child(Label::new("Project").weight(FontWeight::BOLD))
            .child(
                h_flex()
                    .gap_0p5()
                    .child(button(
                        "project-panel-select-opened-file",
                        IconName::Crosshair,
                        "Select Opened File",
                        Box::new(SelectOpenedFile),
                    ))
                    // Шевроны врозь / внутрь — как иконки expandAll / collapseAll в WebStorm.
                    .child(button(
                        "project-panel-expand-all",
                        IconName::ChevronUpDown,
                        "Expand All",
                        Box::new(ExpandAllEntries),
                    ))
                    .child(button(
                        "project-panel-collapse-all",
                        IconName::ChevronDownUp,
                        "Collapse All",
                        Box::new(CollapseAllEntries),
                    )),
            )
    }

    /// [zed-webstorm] Оборачивает содержимое панели: шапка сверху, под ней штатный
    /// контент. Шапку показываем только когда в проекте есть деревья (не в пустом состоянии).
    pub(crate) fn wrap_with_webstorm_header(
        &self,
        content: Stateful<Div>,
        has_worktree: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !has_worktree {
            return content.into_any_element();
        }
        v_flex()
            .id("project-panel-with-webstorm-header")
            .size_full()
            .child(self.render_webstorm_header(cx))
            // flex_1 + min_h_0 перекрывают size_full штатного контента,
            // чтобы список занимал остаток высоты под шапкой и не вылезал за панель.
            .child(content.flex_1().min_h_0())
            .into_any_element()
    }
}
