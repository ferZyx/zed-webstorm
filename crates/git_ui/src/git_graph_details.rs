//! [zed-webstorm] Раскладка панели деталей коммита в графе, как в WebStorm:
//! сверху дерево изменённых файлов, снизу информация о коммите, у каждой области
//! свой скролл, между ними перетаскиваемый горизонтальный разделитель.

use gpui::{
    AnyElement, App, ClickEvent, DefiniteLength, Div, DragMoveEvent, ElementId, Entity,
    ScrollHandle, Window, px,
};
use ui::{WithScrollbar, prelude::*};

/// [zed-webstorm] Доля высоты верхней области (файлы) по умолчанию — ~60/40.
const DEFAULT_FILES_RATIO: f32 = 0.6;
/// [zed-webstorm] Ограничения доли, чтобы ни одна область не схлопнулась целиком.
const MIN_FILES_RATIO: f32 = 0.15;
const MAX_FILES_RATIO: f32 = 0.85;
/// [zed-webstorm] Высота зоны захвата разделителя.
const SPLIT_HANDLE_HEIGHT: f32 = 8.0;

/// [zed-webstorm] Тип перетаскивания разделителя «файлы / информация о коммите».
pub(crate) struct DraggedDetailsSplitHandle;

/// [zed-webstorm] Состояние раскладки панели деталей: доля верхней области и
/// скролл нижней. Живёт в keyed state окна, чтобы не добавлять полей в `GitGraph`.
pub(crate) struct DetailsSplitState {
    files_ratio: f32,
    info_scroll_handle: ScrollHandle,
}

impl DetailsSplitState {
    /// [zed-webstorm] Состояние с пропорцией по умолчанию.
    fn new() -> Self {
        Self {
            files_ratio: DEFAULT_FILES_RATIO,
            info_scroll_handle: ScrollHandle::new(),
        }
    }

    /// [zed-webstorm] Пересчитывает долю по положению курсора внутри панели.
    fn on_drag_move(&mut self, event: &DragMoveEvent<DraggedDetailsSplitHandle>) {
        let bounds = event.bounds;
        let height = bounds.size.height;
        if height <= px(0.) {
            return;
        }
        let ratio = (event.event.position.y - bounds.top()) / height;
        self.files_ratio = ratio.clamp(MIN_FILES_RATIO, MAX_FILES_RATIO);
    }
}

/// [zed-webstorm] Собирает панель деталей: `files_section` сверху, `info_section`
/// снизу в собственном скролл-контейнере, между ними разделитель (двойной клик —
/// вернуть пропорцию по умолчанию). `width_ratio` — доля ширины графа под панель.
pub(crate) fn render_commit_details_split(
    files_section: Div,
    info_section: Div,
    width_ratio: f32,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    // Ключ с id текущего вида: граф может быть открыт и во вкладке, и в нижней панели
    let key = ElementId::NamedInteger(
        "git-graph-details-split".into(),
        window.current_view().as_u64(),
    );
    let state: Entity<DetailsSplitState> =
        window.use_keyed_state(key, cx, |_, _| DetailsSplitState::new());
    let (files_ratio, info_scroll_handle) = {
        let state = state.read(cx);
        (state.files_ratio, state.info_scroll_handle.clone())
    };
    let border_color = cx.theme().colors().border_variant;

    let handle = div()
        .id("commit-details-split-resize-container")
        .relative()
        .w_full()
        .flex_shrink_0()
        .h(px(1.))
        .bg(border_color)
        .child(
            div()
                .id("commit-details-split-resize-handle")
                .absolute()
                .top(px(-SPLIT_HANDLE_HEIGHT / 2.0))
                .h(px(SPLIT_HANDLE_HEIGHT))
                .w_full()
                .cursor_row_resize()
                .block_mouse_except_scroll()
                .on_click({
                    let state = state.clone();
                    move |event: &ClickEvent, _, cx| {
                        if event.click_count() >= 2 {
                            state.update(cx, |state, cx| {
                                state.files_ratio = DEFAULT_FILES_RATIO;
                                cx.notify();
                            });
                        }
                        cx.stop_propagation();
                    }
                })
                .on_drag(DraggedDetailsSplitHandle, |_, _, _, cx| {
                    cx.new(|_| gpui::Empty)
                }),
        );

    v_flex()
        .id("commit-details-panel")
        .min_w(px(300.))
        .h_full()
        .min_h_0()
        .bg(cx.theme().colors().editor_background)
        .flex_basis(DefiniteLength::Fraction(width_ratio))
        .on_drag_move::<DraggedDetailsSplitHandle>({
            let state = state.clone();
            move |event, _, cx| {
                state.update(cx, |state, cx| {
                    state.on_drag_move(event);
                    cx.notify();
                });
            }
        })
        // Цель сброса завершает перетаскивание; доля уже применена во время движения
        .on_drop::<DraggedDetailsSplitHandle>(|_, _, _| {})
        .child(
            files_section
                .w_full()
                .min_h_0()
                .overflow_hidden()
                .flex_basis(DefiniteLength::Fraction(files_ratio))
                .flex_shrink_0(),
        )
        .child(handle)
        .child(
            div()
                .relative()
                .w_full()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("commit-details-info-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&info_scroll_handle)
                        .child(info_section.w_full()),
                )
                .vertical_scrollbar_for(&info_scroll_handle, window, cx),
        )
        .into_any_element()
}
