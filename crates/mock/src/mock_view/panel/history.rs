//! 运行日志：读 / 删 / 记一次运行。
//!
//! 日志**不参与设计态**：表、列、场景的真身在 `mock_table_columns` 等表里（见
//! [`super::store`]），这里只记「跑过什么、结果如何」。所以本文件没有「重放整份配置」——
//! 重放只是把一条历史里的 `seed` / `locale` 重新填回当前对象，配置本身不动。

use super::*;

impl MockPanel {
    /// 读最近若干条（宿主在「切项目 / 打开面板」时推一把；用户在历史段里刷新时也走这里）。
    pub fn refresh_history(&mut self, cx: &mut Context<Self>) {
        self.spawn_history(HistoryTask::List, cx);
    }

    /// 删一条，并拿回删后的列表。
    pub(crate) fn delete_history(&mut self, run_id: String, cx: &mut Context<Self>) {
        self.spawn_history(HistoryTask::Delete(run_id), cx);
    }

    /// 重放：把这条历史的 `seed` / `locale` 填回对象，**配置不动**。
    ///
    /// 表运行 → 当前表；场景运行 → 同名场景（找不到就提示，不悄悄改到别的场景上）。
    pub(crate) fn replay_history(&mut self, run_id: &str, cx: &mut Context<Self>) {
        let Some(run) = self.runs.iter().find(|run| run.id == run_id).cloned() else {
            return;
        };
        let seed = run.seed.and_then(|raw| u32::try_from(raw).ok());
        let locale = run
            .locale
            .as_deref()
            .and_then(core_history::locale_of)
            .unwrap_or_default();
        let target = if run.kind == "scene" {
            let Some(name) = run.scene_name.as_deref() else {
                return;
            };
            match self.scenes.iter_mut().find(|scene| scene.name == name) {
                Some(scene) => {
                    scene.seed = seed;
                    scene.locale = locale.clone();
                    format!("场景「{name}」")
                }
                None => {
                    self.error = Some(format!("场景「{name}」已不在场景集里，无法重放"));
                    cx.notify();
                    return;
                }
            }
        } else {
            let rows = run.table_name.clone();
            let draft = self.draft_mut();
            draft.options.seed = seed;
            draft.options.locale = locale.clone();
            let name = draft.table_name.clone();
            // 旧结果作废：随机参数变了，临时表还是上一套的
            self.invalidate_run();
            format!(
                "表「{}」",
                if name.trim().is_empty() {
                    rows.unwrap_or_default()
                } else {
                    name
                }
            )
        };
        self.outcome = Some(match seed {
            Some(seed) => format!(
                "已按历史重放{target}：种子 {seed}，语言 {}",
                core_history::locale_token(&locale)
            ),
            None => format!(
                "已按历史重放{target}：种子随机，语言 {}",
                core_history::locale_token(&locale)
            ),
        });
        self.error = None;
        cx.notify();
    }

    /// 记一次运行（任务收尾时调用；没有产出的运行在 [`core_history::RunRecord::of`] 里被滤掉）。
    pub(crate) fn record_run(
        &mut self,
        kind: &MockJobKind,
        result: &Result<MockJobDone, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = core_history::RunRecord::of(self.draft(), kind, result) else {
            return;
        };
        // 场景任务在跑的时候当前表可能不是它 —— 但行数 / 种子 / 语言都从 `kind` 里取，
        // `draft` 只贡献单表任务的目标表名（出口类任务本来就不记）。
        self.spawn_history(HistoryTask::Record(run), cx);
    }

    /// 投一件后台事（未打开项目时只写一句可读的原因，不假装「本项目没有记录」）。
    ///
    /// `pub(crate)` 而不用私有：`HistoryTask` 是 `pub(crate)`，收私有类型的可见性
    /// 会触发 `private_interfaces`。
    pub(crate) fn spawn_history(&mut self, task: HistoryTask, cx: &mut Context<Self>) {
        let Some(root) = self.host.project_root() else {
            // 只有「重读列表」才清空：删记录失败时，已显示的列表比一片空白有用。
            if matches!(task, HistoryTask::List) {
                self.runs.clear();
                self.history_loaded = true;
            }
            self.history_loading = false;
            self.history_error = Some("未打开项目：运行日志随项目保存".to_string());
            cx.notify();
            return;
        };
        self.history_loading = true;
        self.history_error = None;
        let work = cx.background_executor().spawn(async move {
            // 项目库的打开与读写要 tokio 运行时（GPUI 后台线程不带）：`core_history::drive` 自己进一个
            match task {
                HistoryTask::List => core_history::drive(core_history::list(
                    &root,
                    core_history::HISTORY_LIMIT,
                ))
                .map(HistoryReply::Listed),
                HistoryTask::Delete(id) => core_history::drive(core_history::delete(
                    &root,
                    &id,
                    core_history::HISTORY_LIMIT,
                ))
                .map(HistoryReply::Listed),
                HistoryTask::Record(run) => core_history::drive(core_history::record(
                    &root,
                    &run,
                    core_history::HISTORY_LIMIT,
                ))
                .map(HistoryReply::Listed),
            }
        });
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_this, cx| {
            let reply = work.await;
            // 面板可能已关闭：弱句柄升级失败就丢弃结果（不 panic）
            let _ = weak.update(cx, |panel, cx| panel.accept_history(reply, cx));
        })
        .detach();
        cx.notify();
    }

    /// 回填后台结果（`pub(crate)`：窗口测试直接喂它，不等真实后台）。
    pub(crate) fn accept_history(
        &mut self,
        reply: Result<HistoryReply, String>,
        cx: &mut Context<Self>,
    ) {
        self.history_loading = false;
        match reply {
            Ok(HistoryReply::Listed(runs)) => {
                self.runs = runs;
                self.history_loaded = true;
                self.history_error = None;
            }
            // 失败不改列表：能看到的旧列表比一片空白有用
            Err(reason) => self.history_error = Some(reason),
        }
        cx.notify();
    }
}
