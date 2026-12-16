//! [zed-webstorm] Колонка git blame «как в WebStorm» (Annotate with Git Blame): в строке только
//! «ДД.ММ.ГГГГ Фамилия», моноширинно, компактная ширина, фон строки раскрашен по возрасту коммита
//! палитрой аннотаций JetBrains.

use super::deploy_blame_entry_context_menu;
use crate::{
    commit_tooltip::CommitTooltip,
    commit_view::{CommitView, CommitViewOptions},
};
use editor::{Editor, GitBlame};
use git::{blame::BlameEntry, commit::ParsedCommitMessage, repository::RepoPath};
use gpui::{Entity, Hsla, MouseButton, Pixels, Rems, Rgba, TextStyle, WeakEntity, rgb};
use project::git_store::Repository;
use ui::prelude::*;
use workspace::Workspace;

/// [zed-webstorm] Включает вид колонки blame как в WebStorm. `false` возвращает вид upstream Zed
/// (хэш, аватар, полное имя, относительная дата).
pub(super) const WEBSTORM_BLAME_GUTTER: bool = true;

/// [zed-webstorm] Ширина даты «ДД.ММ.ГГГГ» в символах.
const DATE_CHARS: usize = 10;

/// [zed-webstorm] Горизонтальный отступ текста внутри строки аннотации.
const ENTRY_PADDING: Rems = rems(0.25);

/// [zed-webstorm] Отступ колонки от номеров строк.
const ENTRY_MARGIN_RIGHT: Rems = rems(0.5);

/// [zed-webstorm] Опорные цвета аннотаций VCS тёмной схемы — `VCS_ANNOTATIONS_COLOR_1…5`
/// из цветовой схемы «Dark purple» (плагин DarkPurpleTheme для WebStorm). От свежих к старым:
/// пурпурный, тёмно-синий, зелёный, коричнево-оливковый, бордовый.
const DARK_ANCHORS: [u32; 5] = [0x3d223d, 0x13223d, 0x123624, 0x3b301d, 0x3d2525];

/// [zed-webstorm] Те же ключи светлой схемы JetBrains «Default» (IntelliJ Light).
const LIGHT_ANCHORS: [u32; 5] = [0xeaffe2, 0xd1d1d1, 0xd9e4f9, 0xfffbcf, 0xffbfc3];

/// [zed-webstorm] Сколько промежуточных оттенков JetBrains вставляет между соседними опорными
/// цветами (`AnnotationsSettings.COLORS_BETWEEN_ANCHORS`): всего 5 + 4·4 = 21 цвет.
const COLORS_BETWEEN_ANCHORS: usize = 4;

/// [zed-webstorm] Сколько символов занимает дата под формулой ширины колонки в редакторе.
/// Редактор всегда прибавляет к ширине длину короткого хэша (`git::SHORT_SHA_LENGTH`), которого
/// в виде WebStorm нет, поэтому здесь возвращаем «дата + пробел» за вычетом этой длины.
pub(super) fn max_timestamp_width() -> usize {
    (DATE_CHARS + 1).saturating_sub(git::SHORT_SHA_LENGTH)
}

/// [zed-webstorm] Ширина нетекстовой части строки аннотации (отступы).
pub(super) fn blame_entry_non_text_width(window: &Window) -> Pixels {
    (ENTRY_PADDING * 2. + ENTRY_MARGIN_RIGHT).to_pixels(window.rem_size())
}

/// [zed-webstorm] Последовательность цветов палитры, как `ColorUtil.generateLinearColorSequence`
/// в JetBrains: опорные цвета с линейно интерполированными оттенками между ними.
fn ordered_colors(anchors: &[u32]) -> Vec<Rgba> {
    let anchors: Vec<Rgba> = anchors.iter().map(|color| rgb(*color)).collect();
    let mut colors = Vec::with_capacity(anchors.len() * (COLORS_BETWEEN_ANCHORS + 1));
    for pair in anchors.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        colors.push(from);
        for step in 1..=COLORS_BETWEEN_ANCHORS {
            let ratio = step as f32 / (COLORS_BETWEEN_ANCHORS + 1) as f32;
            colors.push(Rgba {
                r: from.r + (to.r - from.r) * ratio,
                g: from.g + (to.g - from.g) * ratio,
                b: from.b + (to.b - from.b) * ratio,
                a: 1.,
            });
        }
    }
    colors.extend(anchors.last().copied());
    colors
}

/// [zed-webstorm] Цвет фона строки аннотации по возрасту коммита. Как в JetBrains
/// (`AnnotateToggleAction.computeBgColors`): коммиты файла отсортированы от свежих к старым,
/// коммит с порядком `order` из `count` получает цвет `colors[colors.len() * order / count]`;
/// если коммит в файле один — без раскраски.
fn age_background(blame_entry: &BlameEntry, editor: &Entity<Editor>, cx: &App) -> Option<Hsla> {
    let blame = editor.read(cx).blame()?.read(cx);
    let (order, count) = blame.commit_age_order(blame_entry.sha)?;
    if count <= 1 {
        return None;
    }
    let anchors = if cx.theme().appearance().is_light() {
        &LIGHT_ANCHORS
    } else {
        &DARK_ANCHORS
    };
    let colors = ordered_colors(anchors);
    let index = (colors.len() * order / count).min(colors.len().saturating_sub(1));
    colors.get(index).map(|color| (*color).into())
}

/// [zed-webstorm] Дата коммита в формате WebStorm для русской локали: «ДД.ММ.ГГГГ».
fn format_date(blame_entry: &BlameEntry) -> String {
    match blame_entry.author_offset_date_time() {
        Ok(date) => format!(
            "{:02}.{:02}.{:04}",
            date.day(),
            u8::from(date.month()),
            date.year()
        ),
        Err(_) => " ".repeat(DATE_CHARS),
    }
}

/// [zed-webstorm] Строка колонки blame в виде WebStorm. Клик открывает коммит, правый клик —
/// контекстное меню, наведение — подсказка с деталями коммита (как в upstream).
pub(super) fn render_blame_entry(
    style: &TextStyle,
    blame_entry: BlameEntry,
    details: Option<ParsedCommitMessage>,
    tag_names: Vec<SharedString>,
    repository: Entity<Repository>,
    workspace: WeakEntity<Workspace>,
    editor: Entity<Editor>,
    ix: usize,
    max_author_chars: usize,
    cx: &mut App,
) -> Option<AnyElement> {
    let author = blame_entry.author.as_deref().unwrap_or("<no name>");
    let name = util::truncate_and_trailoff(GitBlame::short_author_name(author), max_author_chars);
    let text = format!("{} {}", format_date(&blame_entry), name);
    let background = age_background(&blame_entry, &editor, cx);
    let is_highlighted = editor
        .read(cx)
        .blame()
        .is_some_and(|blame| blame.read(cx).highlighted_sha() == Some(blame_entry.sha));

    Some(
        div()
            .mr(ENTRY_MARGIN_RIGHT)
            .child(
                h_flex()
                    .id(("blame", ix))
                    .w_full()
                    .px(ENTRY_PADDING)
                    .font(style.font())
                    .line_height(style.line_height)
                    .text_color(cx.theme().colors().text_muted)
                    .when_some(background, |this, background| this.bg(background))
                    .when(is_highlighted, |this| {
                        this.bg(cx.theme().colors().element_selected)
                    })
                    .child(text)
                    .hover(|style| style.bg(cx.theme().colors().element_hover))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Right, {
                        let blame_entry = blame_entry.clone();
                        let details = details.clone();
                        let editor = editor.clone();
                        let repository = repository.clone();
                        let workspace = workspace.clone();
                        move |event, window, cx| {
                            cx.stop_propagation();
                            deploy_blame_entry_context_menu(
                                &blame_entry,
                                details.as_ref(),
                                editor.clone(),
                                repository.clone(),
                                workspace.clone(),
                                event.position,
                                window,
                                cx,
                            );
                        }
                    })
                    .on_click({
                        let blame_entry = blame_entry.clone();
                        let repository = repository.clone();
                        let workspace = workspace.clone();
                        move |_, window, cx| {
                            CommitView::open(
                                blame_entry.sha.to_string(),
                                repository.downgrade(),
                                workspace.clone(),
                                CommitViewOptions {
                                    reveal_file: RepoPath::new(&blame_entry.filename).ok(),
                                    ..Default::default()
                                },
                                window,
                                cx,
                            )
                        }
                    })
                    .when(!editor.read(cx).has_mouse_context_menu(), |el| {
                        el.hoverable_tooltip(move |_window, cx| {
                            cx.new(|cx| {
                                CommitTooltip::blame_entry(
                                    &blame_entry,
                                    details.clone(),
                                    tag_names.clone(),
                                    repository.clone(),
                                    workspace.clone(),
                                    cx,
                                )
                            })
                            .into()
                        })
                    }),
            )
            .into_any(),
    )
}
