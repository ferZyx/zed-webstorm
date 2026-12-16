//! [zed-webstorm] Стрелки входящих/исходящих коммитов рядом с именем ветки в заголовке, как в WebStorm.
//!
//! Синяя стрелка вниз — в upstream есть коммиты, которых нет локально (behind > 0).
//! Зелёная стрелка вверх — есть незапушенные локальные коммиты (ahead > 0).

use gpui::{AnyElement, Entity};
use project::git_store::Repository;
use ui::{Tooltip, prelude::*};

/// [zed-webstorm] Текст тултипа в формулировках WebStorm: «3 incoming commits», «2 outgoing commits»,
/// «3 incoming and 2 outgoing commits». Пустая строка, если расхождений нет.
pub(crate) fn sync_tooltip_text(ahead: u32, behind: u32) -> String {
    // Единственное/множественное число для последнего слова фразы.
    let commits_word = |count: u32| if count == 1 { "commit" } else { "commits" };
    match (behind > 0, ahead > 0) {
        (true, true) => format!(
            "{behind} incoming and {ahead} outgoing {}",
            commits_word(ahead)
        ),
        (true, false) => format!("{behind} incoming {}", commits_word(behind)),
        (false, true) => format!("{ahead} outgoing {}", commits_word(ahead)),
        (false, false) => String::new(),
    }
}

/// [zed-webstorm] Рисует стрелки ahead/behind для текущей ветки репозитория.
/// Возвращает `None`, если у ветки нет upstream, upstream «ушёл» (Gone) или расхождений нет.
pub(crate) fn render_branch_sync_indicator(
    repository: &Entity<Repository>,
    cx: &App,
) -> Option<AnyElement> {
    // Данные берём из уже просканированной модели: Repository.branch → upstream → tracking.
    let status = repository
        .read(cx)
        .branch
        .as_ref()?
        .upstream
        .as_ref()?
        .tracking
        .status()?;
    let (ahead, behind) = (status.ahead, status.behind);
    if ahead == 0 && behind == 0 {
        return None;
    }

    let tooltip_text: SharedString = sync_tooltip_text(ahead, behind).into();

    Some(
        h_flex()
            .id("title-bar-branch-sync-indicator")
            .gap_0p5()
            .when(behind > 0, |this| {
                this.child(
                    Icon::new(IconName::ArrowDown)
                        .size(IconSize::XSmall)
                        .color(Color::Accent),
                )
            })
            .when(ahead > 0, |this| {
                this.child(
                    Icon::new(IconName::ArrowUp)
                        .size(IconSize::XSmall)
                        .color(Color::Created),
                )
            })
            .tooltip(Tooltip::text(tooltip_text))
            .into_any_element(),
    )
}
