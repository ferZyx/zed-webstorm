//! [zed-webstorm] Уведомление после Update Project (git pull), как в WebStorm: вместо
//! тоста upstream с сырым выводом git показываем «Project updated: N commits pulled» со
//! ссылками «View Commits» (панель Git Log, отфильтрованная по пришедшим коммитам) и
//! «Show Output» (прежняя вкладка «Output from git pull»).

use std::str::FromStr as _;
use std::time::Duration;

use futures::channel::oneshot;
use git::Oid;
use git::repository::{LogOrder, LogSource, RemoteCommandOutput};
use git_ui_core::notifications::open_output;
use gpui::{App, AsyncApp, Entity, WeakEntity};
use notifications::status_toast::StatusToast;
use project::git_store::{GitGraphEvent, Repository, RepositoryEvent};
use ui::prelude::*;
use workspace::Workspace;
use workspace::notifications::NotificationId;
use workspace::notifications::simple_message_notification::MessageNotification;

use crate::git_log_panel::GitLogPanel;
use crate::remote_output::{self, RemoteAction};

/// [zed-webstorm] Сколько ждать подсчёта пришедших коммитов, прежде чем показать
/// уведомление без числа (большой pull или медленный удалённый репозиторий).
const COMMIT_COUNT_TIMEOUT: Duration = Duration::from_secs(10);

/// [zed-webstorm] Тип-метка для `NotificationId`: новое уведомление о pull заменяет старое.
struct PullNotification;

/// [zed-webstorm] Что принёс pull: сравнение HEAD до и после.
enum PullOutcome {
    /// HEAD не сдвинулся — обновлять было нечего.
    UpToDate,
    /// HEAD сдвинулся: пришли коммиты диапазона `from..to`.
    Updated {
        from: Oid,
        to: Oid,
        commit_count: Option<usize>,
    },
    /// HEAD определить не удалось — показываем текст upstream без «View Commits».
    Unknown,
}

/// [zed-webstorm] Текущий HEAD репозитория (`None`, если не удалось узнать: пустой
/// репозиторий, ошибка git). Задача ставится в общую очередь репозитория, поэтому вызов
/// после завершения pull гарантированно видит новый HEAD.
pub(crate) async fn head_sha(repository: &Entity<Repository>, cx: &mut AsyncApp) -> Option<Oid> {
    let sha = match repository.update(cx, |repository, _| repository.head_sha()).await {
        Ok(Ok(sha)) => sha?,
        Ok(Err(error)) => {
            log::warn!("failed to read HEAD for pull notification: {error:#}");
            return None;
        }
        Err(_canceled) => return None,
    };
    Oid::from_str(&sha).ok()
}

/// [zed-webstorm] Показывает уведомление об успешном pull. `head_before_pull` — HEAD,
/// снятый до запуска pull (`head_sha`). Ошибки pull сюда не попадают: их по-прежнему
/// показывает upstream (`show_error_toast`).
pub(crate) fn show_pull_notification(
    workspace: WeakEntity<Workspace>,
    repository: Entity<Repository>,
    head_before_pull: Option<Oid>,
    action: RemoteAction,
    output: RemoteCommandOutput,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let head_after_pull = head_sha(&repository, cx).await;
        let outcome = match (head_before_pull, head_after_pull) {
            (Some(from), Some(to)) if from == to => PullOutcome::UpToDate,
            (Some(from), Some(to)) => {
                let commit_count =
                    count_commits(&repository, LogSource::Range { from, to }, cx).await;
                PullOutcome::Updated {
                    from,
                    to,
                    commit_count,
                }
            }
            _ => PullOutcome::Unknown,
        };

        workspace
            .update(cx, |workspace, cx| {
                show_outcome(workspace, repository, outcome, action, output, cx)
            })
            .ok();
    })
    .detach();
}

/// [zed-webstorm] Считает коммиты источника лога через тот же кэш графа, которым пользуется
/// панель Git Log: после «View Commits» граф откроется уже загруженным.
async fn count_commits(
    repository: &Entity<Repository>,
    log_source: LogSource,
    cx: &mut AsyncApp,
) -> Option<usize> {
    let log_order = LogOrder::default();
    let graph_key = (log_source.clone(), log_order);
    let (loaded_sender, loaded_receiver) = oneshot::channel::<()>();
    let mut loaded_sender = Some(loaded_sender);
    // Подписка до запроса данных, чтобы не пропустить событие о завершении загрузки
    let _subscription = cx.subscribe(repository, move |_, event: &RepositoryEvent, _| {
        if let RepositoryEvent::GraphEvent(
            event_key,
            GitGraphEvent::FullyLoaded | GitGraphEvent::LoadingError,
        ) = event
            && *event_key == graph_key
            && let Some(sender) = loaded_sender.take()
            && sender.send(()).is_err()
        {
            log::debug!("pull notification stopped waiting for commit count");
        }
    });

    let is_loading = repository.update(cx, |repository, cx| {
        repository
            .graph_data(log_source.clone(), log_order, 0..0, cx)
            .is_loading
    });
    if is_loading {
        let timeout = cx.background_executor().timer(COMMIT_COUNT_TIMEOUT);
        if let futures::future::Either::Right(_) =
            futures::future::select(loaded_receiver, timeout).await
        {
            log::warn!("timed out counting pulled commits");
            return None;
        }
    }

    repository.read_with(cx, |repository, _| {
        let graph_data = repository.get_graph_data(log_source, log_order)?;
        graph_data
            .error
            .is_none()
            .then(|| graph_data.commit_data.len())
    })
}

/// [zed-webstorm] Рисует итог pull: тост «All files are up-to-date» либо уведомление
/// с кнопками «View Commits» и «Show Output».
fn show_outcome(
    workspace: &mut Workspace,
    repository: Entity<Repository>,
    outcome: PullOutcome,
    action: RemoteAction,
    output: RemoteCommandOutput,
    cx: &mut Context<Workspace>,
) {
    let (message, commit_range) = match outcome {
        PullOutcome::UpToDate => {
            let status_toast = StatusToast::new("All files are up-to-date", cx, |this, _cx| {
                this.icon(
                    Icon::new(IconName::GitBranch)
                        .size(IconSize::Small)
                        .color(Color::Muted),
                )
                .dismiss_button(true)
            });
            workspace.toggle_status_toast(status_toast, cx);
            return;
        }
        PullOutcome::Updated {
            from,
            to,
            commit_count,
        } => {
            let files_changed = files_changed(&output);
            let message = match (commit_count, files_changed) {
                (Some(commits), Some(files)) => format!(
                    "Project updated: {files} {} updated in {commits} {}",
                    plural(files, "file", "files"),
                    plural(commits, "commit", "commits"),
                ),
                (Some(commits), None) => format!(
                    "Project updated: {commits} {} pulled",
                    plural(commits, "commit", "commits")
                ),
                (None, _) => "Project updated".to_string(),
            };
            (message, Some((from, to)))
        }
        PullOutcome::Unknown => (
            remote_output::format_output(&action, output.clone()).message,
            None,
        ),
    };

    let operation = action.name();
    let workspace_handle = cx.weak_entity();
    workspace.show_notification(NotificationId::unique::<PullNotification>(), cx, |cx| {
        cx.new(|cx| {
            let notification = MessageNotification::new(message, cx);
            let notification = match commit_range {
                Some((from, to)) => {
                    let workspace_handle = workspace_handle.clone();
                    notification
                        .primary_message("View Commits")
                        .primary_icon(IconName::GitBranch)
                        .primary_on_click(move |window, cx| {
                            workspace_handle
                                .update(cx, |workspace, cx| {
                                    view_commits(
                                        workspace,
                                        repository.clone(),
                                        LogSource::Range { from, to },
                                        window,
                                        cx,
                                    )
                                })
                                .ok();
                        })
                }
                None => notification,
            };
            notification
                .secondary_message("Show Output")
                .secondary_on_click(move |window, cx| {
                    let output = format!("stdout:\n{}\nstderr:\n{}", output.stdout, output.stderr);
                    workspace_handle
                        .update(cx, |workspace, cx| {
                            open_output(operation, workspace, &output, window, cx)
                        })
                        .ok();
                })
        })
    });
}

/// [zed-webstorm] Открывает нижнюю панель Git Log и фильтрует граф по пришедшим коммитам.
fn view_commits(
    workspace: &mut Workspace,
    repository: Entity<Repository>,
    log_source: LogSource,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(panel) = workspace.focus_panel::<GitLogPanel>(window, cx) else {
        return;
    };
    let Some(graph) = panel.read(cx).graph() else {
        return;
    };
    let repository_id = repository.read(cx).id;
    graph.update(cx, |graph, cx| {
        // Pull мог идти не в том репозитории, что сейчас открыт в панели
        graph.set_repo_id(repository_id, cx);
        graph.set_log_source(log_source, cx);
    });
}

/// [zed-webstorm] Число изменённых файлов из итоговой строки git pull
/// («3 files changed, 10 insertions(+)»); у rebase такой строки нет.
fn files_changed(output: &RemoteCommandOutput) -> Option<usize> {
    let summary_line = output
        .stdout
        .lines()
        .rev()
        .find(|line| line.contains("changed,") || line.ends_with("changed"))?;
    summary_line.split_whitespace().next()?.parse().ok()
}

/// [zed-webstorm] Единственное или множественное число английского существительного.
fn plural(count: usize, singular: &'static str, plural: &'static str) -> &'static str {
    if count == 1 { singular } else { plural }
}
