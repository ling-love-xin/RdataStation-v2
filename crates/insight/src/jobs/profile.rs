//! 洞察接缝 · 列画像请求（自 jobs.rs 拆分，纯位移）

use super::*;
/// 一次画像请求：后台执行所需的全部输入（均为所有权数据，因此可跨线程）。
///
/// 只派生 `PartialEq` 不派生 `Eq`：探查配置的 `Percent(f64)` 没有 `Eq`（f64 语义）。
#[derive(Debug, Clone, PartialEq)]
pub enum ProfileRequest {
    Column {
        temp_table: String,
        column: String,
    },
    Table {
        temp_table: String,
        table_name: String,
    },
    /// 源目标：先按探查配置取样成分析临时表，再走与临时表目标同一条路
    SourceColumn {
        source: crate::model::SampleSource,
        column: String,
        /// 探查配置（确认窗口产物）：数据量形态 / 采样方式 / 过滤 / 种子
        config: crate::model::ProbeConfig,
    },
    SourceTable {
        source: crate::model::SampleSource,
        table_name: String,
        /// 探查配置（确认窗口产物）：数据量形态 / 采样方式 / 过滤 / 种子
        config: crate::model::ProbeConfig,
    },
    /// 多源目标：**只给当前标签页那一份取样**（切页 = 再发一次，命中缓存则不重取）
    SourceTables {
        sources: Vec<crate::model::SampleSource>,
        active: usize,
        table_name: String,
        config: crate::model::ProbeConfig,
    },
}

impl ProfileRequest {
    /// 源目标的取样来源（临时表目标为 `None`）。
    pub fn source(&self) -> Option<&crate::model::SampleSource> {
        match self {
            ProfileRequest::SourceColumn { source, .. }
            | ProfileRequest::SourceTable { source, .. } => Some(source),
            ProfileRequest::SourceTables { sources, active, .. } => sources.get(*active),
            _ => None,
        }
    }

    /// 把自动档阈值盖到源目标请求上（临时表目标不取样，原样返回）。
    ///
    /// 为什么在提交入口盖而不是在确认窗口盖：设置是「下次取数生效」的全局口味，
    /// 而确认窗口可能开了很久才点确定；在 `request_profile` 统一盖章，`config: None`
    /// 的旁路（默认取样 / 全量切换）也一起覆盖到，不留第二种取法。
    pub fn with_sample_limits(self, limits: crate::model::SampleLimits) -> Self {
        match self {
            ProfileRequest::SourceColumn {
                source,
                column,
                config,
            } => ProfileRequest::SourceColumn {
                source,
                column,
                config: config.with_sample_limits(limits),
            },
            ProfileRequest::SourceTable {
                source,
                table_name,
                config,
            } => ProfileRequest::SourceTable {
                source,
                table_name,
                config: config.with_sample_limits(limits),
            },
            ProfileRequest::SourceTables {
                sources,
                active,
                table_name,
                config,
            } => ProfileRequest::SourceTables {
                sources,
                active,
                table_name,
                config: config.with_sample_limits(limits),
            },
            other => other,
        }
    }

    /// 探查配置（临时表目标为 `None`——临时表已是既定数据，配置不适用）。
    pub fn config(&self) -> Option<&crate::model::ProbeConfig> {
        match self {
            ProfileRequest::SourceColumn { config, .. }
            | ProfileRequest::SourceTable { config, .. }
            | ProfileRequest::SourceTables { config, .. } => Some(config),
            _ => None,
        }
    }

    /// 多源请求的当前下标（取样回填要知道落到哪个槽位）。
    pub fn active_index(&self) -> Option<usize> {
        match self {
            ProfileRequest::SourceTables { active, .. } => Some(*active),
            _ => None,
        }
    }

    /// 从面板目标解析出请求；**当前不支持的形态返回 `None`**。
    ///
    /// 列画像 / 表画像都走这里；多列（`MultiColumnRequested`）与结构
    /// （`SchemaReportRequested`）不经此路径，由各自事件分支处理。
    pub fn of(target: &InsightTarget) -> Option<Self> {
        Self::of_scope(target, crate::model::ProbeConfig::sample_default())
    }

    /// 带探查配置解析（确认窗口产物，C3）：`None` = 默认取样。
    pub fn of_with_config(
        target: &InsightTarget,
        config: Option<crate::model::ProbeConfig>,
    ) -> Option<Self> {
        Self::of_scope(target, config.unwrap_or_default())
    }

    /// 全量口径的请求（源目标手动切换为全量时用；临时表目标仍是取样语义）。
    pub fn of_full(target: &InsightTarget) -> Option<Self> {
        Self::of_scope(target, crate::model::ProbeConfig::full())
    }

    fn of_scope(target: &InsightTarget, config: crate::model::ProbeConfig) -> Option<Self> {
        match target {
            InsightTarget::Column {
                temp_table, column, ..
            } => Some(Self::Column {
                temp_table: temp_table.clone(),
                column: column.clone(),
            }),
            InsightTarget::Table {
                temp_table,
                table_name,
            } => Some(Self::Table {
                temp_table: temp_table.clone(),
                table_name: table_name.clone(),
            }),
            InsightTarget::SourceColumn { source, column, .. } => Some(Self::SourceColumn {
                source: source.clone(),
                column: column.clone(),
                config,
            }),
            InsightTarget::SourceTable { source, table_name } => Some(Self::SourceTable {
                source: source.clone(),
                table_name: table_name.clone(),
                config,
            }),
            // 多源：一次只取当前标签页那一份（切页再发一次；已取样过的页由面板先短路）
            InsightTarget::SourceTables {
                sources,
                active,
                table_name,
            } => Some(Self::SourceTables {
                sources: sources.clone(),
                active: *active,
                table_name: table_name.clone(),
                config,
            }),
            InsightTarget::MultiColumn { .. } | InsightTarget::Schema { .. } => None,
        }
    }
}

/// 提交一次画像请求：后台执行 → 回填面板。
///
/// 回填只走面板的公开方法（`set_profile` / `set_table_profile` / `set_error`），
/// 错误经 `describe_error` 转成「给人看的文案 + 是否可重试」——面板因此永远不接触 `CoreError`。
pub fn request_profile(
    view: &Entity<InsightView>,
    project_root: Option<PathBuf>,
    request: ProfileRequest,
    cx: &mut App,
) {
    request_profile_with_registrar(view, project_root, request, cx, None);
}

/// 同 [`request_profile`]，并在源取样任务创建时登记到宿主全局任务中心。
pub fn request_profile_with_registrar(
    view: &Entity<InsightView>,
    project_root: Option<PathBuf>,
    request: ProfileRequest,
    cx: &mut App,
    task_registrar: Option<&crate::jobs::TaskRegistrar>,
) {
    let weak = view.downgrade();
    // D6：自动档阈值以「此刻设置」为准（设置页可调、下次取数生效）
    let request = request.with_sample_limits(view.read(cx).sample_limits());
    let task_title = source_task_title(&request);
    // 源目标（要取样）：拆成「取样 → 画像」两段，中间把加载说明推进一档。
    //
    // 取样是慢的那一段：源库查询 + DuckDB 建分析临时表（大表 CTAS 可能较久，
    // 且 CTAS 在库内完成、拿不到真百分比）——所以分阶段给文字说明 + 不确定进度条，
    // 而不是让用户对着干骨架以为卡住了。
    if let Some(source) = request.source() {
        // 多源 = **一次全取**（方案 A）：N 个来源在同一个后台任务里依次采样、各落各的
        // 槽位，全部就位后才算「打开完成」。
        //
        // 不逐页惰性取的理由：多源洞察的用途是「同一套指标横向看几个来源」，
        // 一次看齐比一页页变出来更不容易误读（逐页取还会让切页凭空多等一次源库往返）。
        // 代价是首屏要等 N 份取样，加载说明里直接把 N 写出来。
        if let ProfileRequest::SourceTables {
            sources,
            active,
            table_name,
            config,
        } = &request
            && sources.len() > 1 {
                let sources = sources.clone();
                let active = *active;
                let table_name = table_name.clone();
                let config = config.clone();
                let total = sources.len();
                let root_owned = project_root.clone();
                // 任务句柄：多源取样天然有「第几份 / 共几份」，用 `total` 表达真进度
                // （文案仍走 loading_note，二者同一拍更新）。
                let task = shared::task::TaskHandle::new();
                task.set_running(shared::task::TaskProgress {
                    phase: "取样".into(),
                    done: 0,
                    total: Some(total as u64),
                    bytes: None,
                    note: Some(format!(
                        "正在取样 {total} 个来源（{}/{total}）…",
                        active + 1
                    )),
                });
                if let Some(register) = task_registrar {
                    register(&task_title, task.clone(), cx);
                }
                let _ = weak.update(cx, |panel, cx| {
                    panel.set_loading_note(
                        Some(format!(
                            "正在取样 {total} 个来源（{}/{total}）…",
                            active + 1
                        )
                        .into()),
                        cx,
                    );
                    panel.set_active_task(Some(task.clone()), cx);
                });
                cx.spawn(async move |cx| {
                    // 逐个取样：单个来源失败不拖死整组，失败的那页记文案，其余照常回填
                    let mut sampled: Vec<Option<String>> = Vec::with_capacity(total);
                    let mut failures: Vec<(String, String)> = Vec::new();
                    // 各来源的采样口径说明（D6）：多源时汇总成一行，别让提示互相盖掉
                    let mut notices: Vec<String> = Vec::new();
                    // 采样身份（D7）按来源对齐：面板只留「当前页那张表」的那份
                    let mut identities: Vec<Option<crate::store::SnapshotSampling>> = Vec::new();
                    let mut batch = Vec::with_capacity(total);
                    for one in sources {
                        batch.push(one);
                    }
                    for (index, one) in batch.into_iter().enumerate() {
                        if task.is_cancelled() {
                            break;
                        }
                        let label = one.label.clone();
                        let one_cfg = config.clone();
                        // 取数超预算要能停下来问用户：把任务句柄交给取数（D4）
                        let fetch_task = task.clone();
                        let outcome = cx
                            .background_executor()
                            .spawn(async move {
                                crate::service::block_on(
                                    crate::service::persistence::sample_source_to_analysis_table_awaiting(
                                        &one,
                                        &one_cfg,
                                        Some(&fetch_task),
                                    ),
                                )
                            })
                            .await;
                        match outcome {
                            Ok(outcome) => {
                                if let Some(notice) = outcome.notice {
                                    notices.push(format!("{label}：{notice}"));
                                }
                                identities.push(Some(outcome.sampling));
                                sampled.push(Some(outcome.table));
                            }
                            Err(_err) if task.is_cancelled() => {
                                // 取消竞争中驱动刚好返回错误时，按用户取消收尾，不把它汇总成来源失败。
                                identities.push(None);
                                sampled.push(None);
                            }
                            Err(err) => {
                                failures
                                    .push((label, InsightService::describe_error(&err).message));
                                identities.push(None);
                                sampled.push(None);
                            }
                        }
                        if task.is_cancelled() {
                            break;
                        }
                        let done = index + 1;
                        task.advance(|progress| {
                            progress.done = done as u64;
                            progress.note = Some(if done < total {
                                format!("正在取样 {total} 个来源（{done}/{total}）…")
                            } else {
                                "正在计算画像…".to_string()
                            });
                        });
                        let _ = weak.update(cx, |panel, cx| {
                            if done < total {
                                panel.set_loading_note(
                                    Some(
                                        format!("正在取样 {total} 个来源（{done}/{total}）…")
                                            .into(),
                                    ),
                                    cx,
                                );
                            } else {
                                panel.set_loading_note(Some("正在计算画像…".into()), cx);
                            }
                        });
                    }
                    // 先把所有成功的样本表落进各自槽位（切页即可见），再算当前页的画像
                    let notice_text = (!notices.is_empty()).then(|| notices.join("；"));
                    let _ = weak.update(cx, |panel, cx| {
                        panel.set_sample_notice(notice_text, cx);
                        // 当前页那张表的采样身份（其余来源切页时靠 notice 说明即可）
                        panel.set_sample_identity(identities.get(active).cloned().flatten(), cx);
                    });
                    let mut active_table = None;
                    for (index, table) in sampled.into_iter().enumerate() {
                        let Some(table) = table else { continue };
                        if index == active {
                            active_table = Some(table);
                        } else {
                            let _ = weak.update(cx, |panel, cx| {
                                panel.set_source_sample_at(index, table.clone(), cx)
                            });
                        }
                    }
                    if task.is_cancelled() {
                        if let Some(table) = active_table {
                            let _ = weak.update(cx, |panel, cx| {
                                panel.set_source_sample_at(active, table, cx)
                            });
                        }
                        let _ = weak.update(cx, |panel, cx| {
                            panel.mark_profile_cancelled(cx)
                        });
                        return;
                    }
                    if !failures.is_empty() {
                        let text = failures
                            .iter()
                            .map(|(label, msg)| format!("{label}：{msg}"))
                            .collect::<Vec<_>>()
                            .join("；");
                        let _ = weak.update(cx, |panel, cx| {
                            panel.set_error(text, true, cx);
                        });
                    }
                    let Some(table) = active_table else {
                        task.fail("当前来源取样失败（其余来源已各自回填）");
                        let _ = weak.update(cx, |panel, cx| panel.set_active_task(None, cx));
                        return;
                    };
                    let _ = weak.update(cx, |panel, cx| {
                        panel.set_source_sample_at(active, table.clone(), cx)
                    });
                    let profile_task = cx.background_executor().spawn(async move {
                        let root = root_owned.as_deref();
                        InsightService::profile_table_view(root, &table, &table_name)
                            .map(|view| ProfileOutcome::SourceTable { temp_table: table, view })
                    });
                    let result = profile_task.await;
                    if task.is_cancelled() {
                        let _ = weak.update(cx, |panel, cx| {
                            panel.mark_profile_cancelled(cx)
                        });
                        return;
                    }
                    match &result {
                        Ok(_) => task.finish(Some("洞察已就绪".into())),
                        Err(err) => task.fail(err.to_string()),
                    }
                    let _ = weak.update(cx, |panel, cx| {
                        panel.set_active_task(None, cx);
                        match result {
                            Ok(ProfileOutcome::SourceTable { temp_table, view }) => {
                                panel.set_source_sample_at(active, temp_table, cx);
                                panel.set_table_profile(view, cx);
                            }
                            Err(err) => {
                                let info = InsightService::describe_error(&err);
                                panel.set_error(info.message, info.retryable, cx);
                            }
                            _ => {}
                        }
                    });
                })
                .detach();
                return;
            }

        let source = source.clone();
        // 多源：样本表要落到「按来源下标对齐」的槽位（切标签页不串表）
        let slot = request.active_index();
        // 探查配置先取出（`request` 还要留给画像阶段用，不能 move 进取样闭包）
        let config = request
            .config()
            .expect("源目标必有探查配置（ProfileRequest::config）")
            .clone();
        // 任务句柄：取数是「一次源库扫描 + 一次 CTAS」，没有分批回调，所以只有
        // 「取样 → 画像」两拍；`total` 留 `None`（不做假总数）。
        let task = shared::task::TaskHandle::new();
        task.set_running(
            shared::task::TaskProgress::new("取样")
                .with_note("正在取样并建分析临时表（大表可能需要一些时间）…"),
        );
        if let Some(register) = task_registrar {
            register(&task_title, task.clone(), cx);
        }
        let _ = weak.update(cx, |panel, cx| {
            panel.set_loading_note(
                Some("正在取样并建分析临时表（大表可能需要一些时间）…".into()),
                cx,
            );
            panel.set_active_task(Some(task.clone()), cx);
        });
        let fetch_task = task.clone();
        let sample_task = cx.background_executor().spawn(async move {
            // gpui 的 background_executor 不是 Tokio：驱动层 `tokio::time`（PG 探活）在
            // 非 Tokio 上下文会 panic（`there is no reactor running`）。包一层进程级单例
            // runtime 的 block_on，把整条取样 async 链放回 Tokio 上下文再 await。
            crate::service::block_on(
                crate::service::persistence::sample_source_to_analysis_table_awaiting(
                    &source,
                    &config,
                    Some(&fetch_task),
                ),
            )
        });
        cx.spawn(async move |cx| {
            let outcome = match sample_task.await {
                Ok(outcome) => outcome,
                Err(err) => {
                    if task.is_cancelled() {
                        let _ = weak.update(cx, |panel, cx| {
                            panel.mark_profile_cancelled(cx)
                        });
                        return;
                    }
                    let info = InsightService::describe_error(&err);
                    task.fail(info.message.clone());
                    let _ = weak.update(cx, |panel, cx| {
                        panel.set_active_task(None, cx);
                        panel.set_error(info.message, info.retryable, cx)
                    });
                    return;
                }
            };
            if task.is_cancelled() {
                let _ = weak.update(cx, |panel, cx| panel.mark_profile_cancelled(cx));
                return;
            }
            // 本次采样口径的说明（D6）：自动档判定 / 百分比下限兜底，先在取数进度里挂住，
            // 报告头也会一直带着（不是一次性 toast——用户回头要能查到样本为什么是这些行）
            let sample_notice = outcome.notice.clone();
            let sample_identity = outcome.sampling.clone();
            let filtered_source_rows = outcome.sampling.source_rows;
            let _ = weak.update(cx, |panel, cx| {
                panel.set_sample_notice(sample_notice, cx);
                panel.set_sample_identity(Some(sample_identity), cx);
            });
            let temp_table = outcome.table;
            // 取样完成，进入画像阶段
            task.advance(|progress| {
                progress.phase = "画像".into();
                progress.note = Some("正在计算画像…".into());
            });
            let _ = weak.update(cx, |panel, cx| {
                panel.set_loading_note(Some("正在计算画像…".into()), cx);
            });
            let profile_task = cx.background_executor().spawn(async move {
                let root = project_root.as_deref();
                match request {
                    ProfileRequest::SourceColumn { column, .. } => {
                        InsightService::profile_column_view(root, &temp_table, &column)
                            .map(|view| ProfileOutcome::SourceColumn { temp_table, view })
                    }
                    ProfileRequest::SourceTable { table_name, .. } => {
                        InsightService::profile_table_view(root, &temp_table, &table_name)
                            .map(|view| ProfileOutcome::SourceTable { temp_table, view })
                    }
                    // 多源：与单源表目标完全同一段（区别只在回填的槽位）
                    ProfileRequest::SourceTables { table_name, .. } => {
                        InsightService::profile_table_view(root, &temp_table, &table_name)
                            .map(|view| ProfileOutcome::SourceTable { temp_table, view })
                    }
                    _ => unreachable!(),
                }
            });
            let mut result = profile_task.await;
            if task.is_cancelled() {
                let _ = weak.update(cx, |panel, cx| panel.mark_profile_cancelled(cx));
                return;
            }
            if let Ok(ProfileOutcome::SourceTable { view, .. }) = &mut result {
                view.apply_filtered_source_row_count(filtered_source_rows);
            }
            match &result {
                Ok(_) => task.finish(Some("洞察已就绪".into())),
                Err(err) => task.fail(err.to_string()),
            }
            let _ = weak.update(cx, |panel, cx| {
                panel.set_active_task(None, cx);
                match result {
                    Ok(ProfileOutcome::SourceColumn { temp_table, view }) => {
                        panel.set_source_sample(temp_table, cx);
                        panel.set_profile(view, cx);
                    }
                    Ok(ProfileOutcome::SourceTable { temp_table, view }) => {
                        match slot {
                            // 多源：只填当前槽位，其余来源各自的样本表原样留着
                            Some(index) => panel.set_source_sample_at(index, temp_table, cx),
                            None => panel.set_source_sample(temp_table, cx),
                        }
                        panel.set_table_profile(view, cx);
                    }
                    Err(err) => {
                        let info = InsightService::describe_error(&err);
                        panel.set_error(info.message, info.retryable, cx);
                    }
                    _ => {}
                }
            });
        })
        .detach();
        return;
    }

    let task = cx.background_executor().spawn(async move {
        let root = project_root.as_deref();
        match request {
            ProfileRequest::Column { temp_table, column } => {
                InsightService::profile_column_view(root, &temp_table, &column)
                    .map(ProfileOutcome::Column)
            }
            ProfileRequest::Table {
                temp_table,
                table_name,
            } => InsightService::profile_table_view(root, &temp_table, &table_name)
                .map(ProfileOutcome::Table),
            ProfileRequest::SourceColumn { .. }
            | ProfileRequest::SourceTable { .. }
            | ProfileRequest::SourceTables { .. } => {
                unreachable!("源目标已在上方两段式分支处理")
            }
        }
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        // 面板可能已关闭：弱句柄升级失败就丢弃结果（不 panic）
        let _ = weak.update(cx, |panel, cx| match result {
            Ok(ProfileOutcome::Column(profile)) => panel.set_profile(profile, cx),
            Ok(ProfileOutcome::Table(profile)) => panel.set_table_profile(profile, cx),
            Ok(ProfileOutcome::SourceColumn { temp_table, view }) => {
                panel.set_source_sample(temp_table, cx);
                panel.set_profile(view, cx);
            }
            Ok(ProfileOutcome::SourceTable { temp_table, view }) => {
                panel.set_source_sample(temp_table, cx);
                panel.set_table_profile(view, cx);
            }
            Err(err) => {
                let info = InsightService::describe_error(&err);
                panel.set_error(info.message, info.retryable, cx);
            }
        });
    })
    .detach();
}

/// 取数产物（两种目标各自回填到对应的 setter）
enum ProfileOutcome {
    Column(ColumnProfileView),
    Table(TableProfileView),
    /// 源目标的列画像：带上取样得到的临时表（面板后续保存 / 下钻 / 多列都用它）
    SourceColumn {
        temp_table: String,
        view: ColumnProfileView,
    },
    SourceTable {
        temp_table: String,
        view: TableProfileView,
    },
}

/// 任务中心里展示的洞察取样标题；只放来源/对象名，进度细节仍走 `TaskProgress.note`。
fn source_task_title(request: &ProfileRequest) -> String {
    match request {
        ProfileRequest::SourceColumn { source, column, .. } => {
            format!("洞察取样 · {} · {column}", source.label())
        }
        ProfileRequest::SourceTable { source, .. } => {
            format!("洞察取样 · {}", source.label())
        }
        ProfileRequest::SourceTables { table_name, .. } => {
            format!("洞察多源取样 · {table_name}")
        }
        ProfileRequest::Column { .. } | ProfileRequest::Table { .. } => "洞察画像".to_string(),
    }
}

/// 探查确认窗口的列候选内省（C1）：后台轻量拿源查询列清单，回填面板。
///
/// 失败不阻塞确认——面板保持「全部列」默认；也不打扰用户（没有可展示的错误）。
pub fn request_probe_columns(
    view: &Entity<InsightView>,
    source: crate::model::SampleSource,
    cx: &mut App,
) {
    let weak = view.downgrade();
    let task = cx.background_executor().spawn(async move {
        crate::service::block_on(crate::service::persistence::probe_source_columns(&source))
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        let _ = weak.update(cx, |panel, cx| match result {
            Ok(columns) => panel.set_probe_columns(columns, cx),
            Err(err) => {
                tracing::debug!("探查确认窗口列候选内省失败（默认全部列）: {}", err);
            }
        });
    })
    .detach();
}

/// 取样档迷你统计（Q2 / C7）：对**当前评估全表**做查询级过滤现算，回填列卡迷你图。
///
/// 列清单（名称 + 类型族）在接缝后台现读——与评估同口径，不持过期列名；
/// 现算失败不打断画像（迷你图缺席即可，保持 `None` 不编假值）。
pub fn request_sample_mini_stats(view: &Entity<InsightView>, temp_table: String, cx: &mut App) {
    let columns: Vec<(String, crate::model::ColumnKind)> = view
        .read(cx)
        .data()
        .table
        .as_ref()
        .map(|profile| {
            profile
                .columns
                .iter()
                .map(|c| (c.name.clone(), c.kind))
                .collect()
        })
        .unwrap_or_default();
    if columns.is_empty() {
        return;
    }
    let weak = view.downgrade();
    let task = cx.background_executor().spawn(async move {
        // 迷你统计是 DuckDB 同步查询（无 Tokio 链），直接同步调用即可
        crate::insight_engine::compute_sample_mini_stats(&temp_table, &columns)
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        let _ = weak.update(cx, |panel, cx| match result {
            Ok(stats) => panel.set_sample_mini_stats(stats, cx),
            Err(err) => {
                tracing::warn!(
                    "取样档迷你统计现算失败（迷你图缺席，工具栏「取样」可重试）: {}",
                    err
                );
            }
        });
    })
    .detach();
}
