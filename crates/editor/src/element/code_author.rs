//! [zed-webstorm] Code Vision «Code Author», как в JetBrains: справа от строки, где начинается
//! объявление (класс, функция, метод — вместе с декораторами), серым выводится автор блока по
//! данным git blame. Клик по имени включает колонку blame для файла.

use std::ops::Range;

use collections::HashMap;
use gpui::{AnyElement, App, MouseButton, Pixels, Window, point};
use language::{BufferSnapshot, Point};
use multi_buffer::RowInfo;
use text::BufferId;
use ui::{Tooltip, prelude::*};

use super::{CreaseTrailerLayout, EditorElement, LineWithInvisibles};
use crate::{
    DisplayRow,
    scroll::{ScrollOffset, ScrollPixelOffset},
};

/// [zed-webstorm] На сколько строк ниже видимой области искать объявления: начало объявления с
/// декораторами может быть видно, а сама строка `class …` — ещё нет.
const DECLARATION_LOOKAHEAD_ROWS: u32 = 64;

/// [zed-webstorm] Отступ подсказки от конца строки, в ширинах символа.
const HINT_PADDING_COLUMNS: f32 = 3.;

/// [zed-webstorm] Объявление в буфере: строки от начала (с декораторами) до конца включительно.
struct Declaration {
    buffer_id: BufferId,
    rows: Range<u32>,
}

impl EditorElement {
    /// [zed-webstorm] Раскладывает подсказки «автор блока» для видимых строк и кладёт их в общую
    /// карту inline-элементов строк (её рисует `paint_inline_diagnostics`). Строки, где уже есть
    /// inline-диагностика, не трогаем.
    pub(super) fn layout_code_authors(
        &self,
        inline_elements: &mut HashMap<DisplayRow, AnyElement>,
        row_infos: &[RowInfo],
        line_layouts: &[LineWithInvisibles],
        crease_trailers: &[Option<CreaseTrailerLayout>],
        row_block_types: &HashMap<DisplayRow, bool>,
        content_origin: gpui::Point<Pixels>,
        scroll_position: gpui::Point<ScrollOffset>,
        scroll_pixel_position: gpui::Point<ScrollPixelOffset>,
        start_row: DisplayRow,
        line_height: Pixels,
        em_width: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) {
        let editor = self.editor.read(cx);
        if !editor.mode().is_full() || self.split_side.is_some() {
            return;
        }
        let Some(blame) = editor.blame().cloned() else {
            return;
        };
        if !blame.read(cx).has_generated_entries() {
            return;
        }

        // Видимый диапазон строк по каждому буферу мультибуфера (конец включительно).
        let mut visible_rows: HashMap<BufferId, Range<u32>> = HashMap::default();
        for row_info in row_infos {
            if let (Some(buffer_id), Some(buffer_row)) = (row_info.buffer_id, row_info.buffer_row) {
                let range = visible_rows
                    .entry(buffer_id)
                    .or_insert(buffer_row..buffer_row);
                range.start = range.start.min(buffer_row);
                range.end = range.end.max(buffer_row);
            }
        }
        if visible_rows.is_empty() {
            return;
        }

        let multi_buffer = editor.buffer().read(cx).snapshot(cx);
        let mut declarations: HashMap<(BufferId, u32), Declaration> = HashMap::default();
        for (buffer_id, rows) in visible_rows {
            let Some(buffer) = multi_buffer.buffer_for_id(buffer_id) else {
                continue;
            };
            let query_end = Point::new(
                (rows.end + DECLARATION_LOOKAHEAD_ROWS).min(buffer.max_point().row),
                0,
            );
            let query_start = Point::new(rows.start, 0);
            for item in
                buffer.outline_items_as_points_containing(query_start..query_end, false, None)
            {
                // Однострочные элементы (поля, константы) JetBrains автором не помечает.
                if item.range.end.row <= item.range.start.row {
                    continue;
                }
                let declaration_start = declaration_start_row(buffer, &item.range);
                if !(rows.start..=rows.end).contains(&declaration_start) {
                    continue;
                }
                declarations
                    .entry((buffer_id, declaration_start))
                    .and_modify(|declaration| {
                        declaration.rows.end = declaration.rows.end.max(item.range.end.row)
                    })
                    .or_insert(Declaration {
                        buffer_id,
                        rows: declaration_start..item.range.end.row,
                    });
            }
        }
        if declarations.is_empty() {
            return;
        }

        let editor_entity = self.editor.clone();
        let padding = em_width * HINT_PADDING_COLUMNS;
        for (ix, row_info) in row_infos.iter().enumerate() {
            let (Some(buffer_id), Some(buffer_row)) = (row_info.buffer_id, row_info.buffer_row)
            else {
                continue;
            };
            let Some(declaration) = declarations.remove(&(buffer_id, buffer_row)) else {
                continue;
            };
            let display_row = DisplayRow(start_row.0 + ix as u32);
            if row_block_types.contains_key(&display_row)
                || inline_elements.contains_key(&display_row)
            {
                continue;
            }
            let Some((author, other_authors)) = blame.update(cx, |blame, cx| {
                blame.code_author_for_rows(declaration.buffer_id, declaration.rows.clone(), cx)
            }) else {
                continue;
            };
            let (Some(line_layout), Some(crease_trailer)) =
                (line_layouts.get(ix), crease_trailers.get(ix))
            else {
                continue;
            };

            let line_end = if let Some(crease_trailer) = crease_trailer {
                crease_trailer.bounds.right()
            } else {
                Pixels::from(
                    ScrollPixelOffset::from(content_origin.x + line_layout.width)
                        - scroll_pixel_position.x,
                )
            };
            let pos_x = line_end + padding;
            let pos_y =
                content_origin.y + line_height * (display_row.0 as f64 - scroll_position.y) as f32;

            let label = if other_authors > 0 {
                format!("{author} +{other_authors}")
            } else {
                author.to_string()
            };

            let mut element = h_flex()
                .id(("code-author", display_row.0))
                .h(line_height)
                .gap_1()
                .text_sm()
                .text_color(cx.theme().status().hint)
                .child(
                    Icon::new(IconName::Person)
                        .size(IconSize::XSmall)
                        .color(Color::Hint),
                )
                .child(label)
                .cursor_pointer()
                .hover(|style| style.text_color(cx.theme().colors().text_muted))
                // Не даём редактору переставить курсор при клике по подсказке.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click({
                    let editor = editor_entity.clone();
                    move |_, window, cx| {
                        editor.update(cx, |editor, cx| {
                            editor.toggle_git_blame(&::git::Blame, window, cx);
                        });
                    }
                })
                .tooltip(Tooltip::text(
                    "Автор блока по git blame. Клик — показать blame",
                ))
                .into_any();

            element.prepaint_as_root(
                point(pos_x, pos_y),
                gpui::AvailableSpace::min_size(),
                window,
                cx,
            );
            inline_elements.insert(display_row, element);
        }
    }
}

/// [zed-webstorm] Строка, с которой начинается объявление вместе с декораторами/атрибутами.
/// Outline даёт узел самого объявления (`class …`), а JetBrains считает блоком и декораторы над
/// ним: в TypeScript `@Module(...) export class X` декораторы лежат в родительском
/// `export_statement`, у методов — в соседних узлах `decorator`.
fn declaration_start_row(buffer: &BufferSnapshot, range: &Range<Point>) -> u32 {
    let start = buffer.point_to_offset(range.start);
    let end = buffer.point_to_offset(range.end);
    let Some(layer) = buffer.syntax_layer_at(start) else {
        return range.start.row;
    };
    let Some(mut node) = layer.node().descendant_for_byte_range(start, end) else {
        return range.start.row;
    };

    // Поднимаемся к обёрткам, заканчивающимся там же (export_statement и т.п.), но не до корня.
    while let Some(parent) = node.parent() {
        if parent.parent().is_some() && parent.end_byte() == node.end_byte() {
            node = parent;
        } else {
            break;
        }
    }

    let mut start_byte = node.start_byte();
    let mut sibling = node.prev_named_sibling();
    while let Some(previous) = sibling {
        if previous.kind().contains("decorator") || previous.kind() == "attribute_item" {
            start_byte = previous.start_byte();
            sibling = previous.prev_named_sibling();
        } else {
            break;
        }
    }
    buffer.offset_to_point(start_byte).row.min(range.start.row)
}
