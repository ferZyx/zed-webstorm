//! [zed-webstorm] Данные blame для отображения «как в WebStorm»: короткие имена авторов,
//! порядок коммитов по возрасту (для раскраски колонки) и автор блока кода (Code Vision «Code Author»).

use super::GitBlame;
use collections::{HashMap, HashSet};
use git::Oid;
use gpui::{App, SharedString};
use std::ops::Range;
use sum_tree::Bias;
use text::BufferId;

impl GitBlame {
    /// [zed-webstorm] Короткое имя автора, как в колонке аннотаций WebStorm: последнее слово
    /// полного имени (обычно фамилия). «Mikhail Smirnov» → «Smirnov», «ferZyx» → «ferZyx».
    pub fn short_author_name(author: &str) -> &str {
        author.split_whitespace().last().unwrap_or(author)
    }

    /// [zed-webstorm] Максимальная длина короткого имени автора (в символах) по всем буферам —
    /// по ней считается ширина колонки blame, чтобы она была компактной, как в WebStorm.
    pub fn max_short_author_length(&mut self, cx: &mut App) -> usize {
        self.sync_all(cx);
        self.buffers
            .values()
            .flat_map(|buffer| buffer.entries.iter())
            .filter_map(|entry| entry.blame.as_ref()?.author.as_deref())
            .map(|author| Self::short_author_name(author).chars().count())
            .max()
            .unwrap_or_default()
    }

    /// [zed-webstorm] Порядок коммита по возрасту среди всех коммитов, встречающихся в blame:
    /// `(порядок, всего коммитов)`, где 0 — самый свежий. Так JetBrains выбирает цвет фона
    /// аннотации: коммиты сортируются по дате и раскладываются по палитре от свежих к старым.
    pub fn commit_age_order(&self, sha: Oid) -> Option<(usize, usize)> {
        if sha.is_zero() {
            return None;
        }
        let mut seen = HashSet::default();
        let mut commits = Vec::new();
        for entry in self
            .buffers
            .values()
            .flat_map(|buffer| buffer.entries.iter())
            .filter_map(|entry| entry.blame.as_ref())
        {
            if !entry.sha.is_zero() && seen.insert(entry.sha) {
                commits.push((entry.author_time.unwrap_or_default(), entry.sha));
            }
        }
        // Свежие коммиты первыми; сортировка стабильная, при равном времени порядок — как в файле.
        commits.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
        let order = commits.iter().position(|(_, commit)| *commit == sha)?;
        Some((order, commits.len()))
    }

    /// [zed-webstorm] Автор блока строк `rows` (номера строк буфера, конец включительно), как
    /// «Code Author» в JetBrains: автор, написавший больше всего строк блока, и число прочих авторов.
    /// Незакоммиченные строки не учитываются.
    pub fn code_author_for_rows(
        &mut self,
        buffer_id: BufferId,
        rows: Range<u32>,
        cx: &mut App,
    ) -> Option<(SharedString, usize)> {
        self.sync(cx, buffer_id);
        let buffer = self.buffers.get(&buffer_id)?;
        let mut cursor = buffer.entries.cursor::<u32>(());
        cursor.seek(&rows.start, Bias::Right);

        let mut lines_by_author: HashMap<&str, u32> = HashMap::default();
        while let Some(item) = cursor.item() {
            let item_start = *cursor.start();
            if item_start > rows.end {
                break;
            }
            let item_end = item_start + item.rows;
            // Пересечение записи blame [item_start, item_end) с блоком [rows.start, rows.end].
            let overlap = item_end
                .min(rows.end + 1)
                .saturating_sub(item_start.max(rows.start));
            if let Some(entry) = item.blame.as_ref()
                && !entry.sha.is_zero()
                && overlap > 0
                && let Some(author) = entry.author.as_deref()
            {
                *lines_by_author.entry(author).or_default() += overlap;
            }
            cursor.next();
        }

        let other_authors = lines_by_author.len().checked_sub(1)?;
        let (author, _) = lines_by_author.into_iter().max_by(
            |(left_author, left_lines), (right_author, right_lines)| {
                left_lines
                    .cmp(right_lines)
                    .then_with(|| right_author.cmp(left_author))
            },
        )?;
        Some((SharedString::from(author.to_string()), other_authors))
    }
}
