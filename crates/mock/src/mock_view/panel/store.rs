//! 设计态的加载与静默落盘。
//!
//! # 为什么是「全量快照 + 指纹节拍」
//!
//! 面板的写路径有几十处（改表名、加列、换生成器、改参数、拖场景……）。让每处都喊一声
//! 「脏了」意味着几十个漏写的隐患；而全量快照本身很小（几十张表、几百列，几十 KB），
//! 指纹一致时不写。所以这里是一个**常驻节拍**：每 [`SAVE_TICK_MS`] 比一次指纹，变了就存。
//!
//! 代价是「最后一次编辑到落盘最多晚一拍」—— 换来做对几乎不可能漏。
//!
//! # 加载完成前不写
//!
//! `workset_loaded == false` 时既不写、也不许建表建场景：否则「空内存态」会把库里的
//! 真数据整体对账掉（全量对账的删除是「快照里没有就删」）。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use serde_json::Value;

use super::*;

/// 交给后台存储的一件活。
pub(crate) enum StoreTask {
    /// 读完整设计态
    Load,
    /// 整体覆盖设计态（`fingerprint` 用于回填时判定「这一份已存」）
    Save {
        snapshot: Box<WorksetSnapshot>,
        fingerprint: u64,
    },
}

/// 回填形态（与 [`StoreTask`] 一一对应）。
pub(crate) enum StoreReply {
    Loaded(Box<WorksetSnapshot>),
    Saved(u64),
}

/// 落盘节拍（毫秒）：编辑停下这么久之后的那一次落盘，就是「已经存好了」。
const SAVE_TICK_MS: u64 = 900;

impl MockPanel {
    /// 打开项目：读设计态。回填后才起节拍、才允许建表。
    pub(crate) fn spawn_workset_load(&mut self, cx: &mut Context<Self>) {
        self.spawn_store(StoreTask::Load, cx);
    }

    /// 投一件后台存储任务。
    pub(crate) fn spawn_store(&mut self, task: StoreTask, cx: &mut Context<Self>) {
        let Some(root) = self.host.project_root() else {
            // 未打开项目：没有落点。把状态标成「已加载」，免得节拍泵对着空气重试；
            // 同时退回「本会话内存态」——给默认场景与一张待设计的空表，与没接项目库时一致。
            self.workset_loaded = true;
            self.store_error = Some("未打开项目：Mock 设计态随项目保存".to_string());
            self.ensure_default_scene();
            self.ensure_current_table();
            cx.notify();
            return;
        };
        let work = cx.background_executor().spawn(async move {
            // 项目库的打开与读写要 tokio 运行时（GPUI 后台线程不带）
            match task {
                StoreTask::Load => core_history::drive(core_history::load_workset(&root))
                    .map(|snapshot| StoreReply::Loaded(Box::new(snapshot))),
                StoreTask::Save {
                    snapshot,
                    fingerprint,
                } => core_history::drive(core_history::save_workset(&root, *snapshot))
                    .map(|()| StoreReply::Saved(fingerprint)),
            }
        });
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_this, cx| {
            let reply = work.await;
            // 面板可能已关闭：弱句柄升级失败就丢弃结果（不 panic）
            let _ = weak.update(cx, |panel, cx| panel.accept_store(reply, cx));
        })
        .detach();
        cx.notify();
    }

    /// 回填后台结果（`pub(crate)`：窗口测试直接喂它，不等真实后台）。
    pub(crate) fn accept_store(
        &mut self,
        reply: Result<StoreReply, String>,
        cx: &mut Context<Self>,
    ) {
        match reply {
            Ok(StoreReply::Loaded(snapshot)) => {
                self.apply_snapshot(*snapshot);
                self.workset_loaded = true;
                self.store_error = None;
                // 起点指纹 = 库里那一份：刚加载完不该立刻回写一遍
                self.saved_fingerprint = Some(fingerprint_of(&self.snapshot()));
                self.start_save_pump(cx);
                // 设计态到手才读运行日志：两件事互不依赖，但一前一后更好定位失败
                self.refresh_history(cx);
            }
            Ok(StoreReply::Saved(fingerprint)) => {
                self.save_inflight = false;
                self.saved_fingerprint = Some(fingerprint);
                self.store_error = None;
            }
            Err(reason) => {
                self.save_inflight = false;
                // 加载失败也要放行：否则面板永远停在「加载中」，用户连表都建不了
                self.workset_loaded = true;
                self.store_error = Some(reason);
                self.start_save_pump(cx);
            }
        }
        cx.notify();
    }

    /// 起落盘节拍泵（面板销毁时随 `_pump` 句柄一起停）。
    fn start_save_pump(&mut self, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        self._pump = Some(cx.spawn(async move |_this, cx| loop {
            executor
                .timer(std::time::Duration::from_millis(SAVE_TICK_MS))
                .await;
            // 面板已关闭：`update` 失败即退出循环
            if weak
                .update(cx, |panel, cx| panel.tick_save(cx))
                .is_err()
            {
                return;
            }
        }));
    }

    /// 一拍：指纹变了才写（`pub(crate)`：窗口测试直接调它，不依赖定时器）。
    pub(crate) fn tick_save(&mut self, cx: &mut Context<Self>) {
        if !self.workset_loaded || self.save_inflight {
            return;
        }
        let snapshot = self.snapshot();
        let fingerprint = fingerprint_of(&snapshot);
        if self.saved_fingerprint == Some(fingerprint) {
            return;
        }
        self.save_inflight = true;
        self.spawn_store(
            StoreTask::Save {
                snapshot: Box::new(snapshot),
                fingerprint,
            },
            cx,
        );
    }

    /// 内存态 → 快照（顺序即 `sort_order`）。
    pub(crate) fn snapshot(&self) -> WorksetSnapshot {
        WorksetSnapshot {
            tables: self
                .tables
                .iter()
                .enumerate()
                .map(|(order, table)| StoredTable {
                    id: table.id.to_string(),
                    table_name: table.config.table_name.clone(),
                    row_count: i64::from(table.config.options.rows),
                    seed: table.config.options.seed.map(i64::from),
                    locale: core_history::locale_token(&table.config.options.locale),
                    comment: blank_to_none(&table.config.table_comment),
                    sort_order: order as i64,
                    columns: table
                        .config
                        .columns
                        .iter()
                        .enumerate()
                        .map(|(index, spec)| {
                            // 目录里查不到的生成器（理论上不会）：保住列，生成器退默认
                            let (generator, params) = generator_parts(&spec.def.generator)
                                .unwrap_or_else(|| ("Constant".to_string(), None));
                            StoredTableColumn {
                                id: spec.id.to_string(),
                                table_id: table.id.to_string(),
                                column_name: spec.def.name.clone(),
                                column_type: spec.def.data_type.to_duckdb_type(),
                                generator,
                                generator_params: params,
                                user_generator: spec.user_generator.clone(),
                                null_ratio: spec.def.nullable_ratio,
                                is_unique: spec.def.unique,
                                ref_table: spec
                                    .def
                                    .dependency
                                    .as_ref()
                                    .map(|dep| dep.ref_table.clone()),
                                ref_column: spec
                                    .def
                                    .dependency
                                    .as_ref()
                                    .map(|dep| dep.ref_column.clone()),
                                confidence: blank_to_none(&spec.confidence),
                                sample_value: blank_to_none(&spec.sample_value),
                                comment: blank_to_none(&spec.comment),
                                sort_order: index as i64,
                            }
                        })
                        .collect(),
                })
                .collect(),
            scenes: self
                .scenes
                .iter()
                .enumerate()
                .map(|(order, scene)| StoredScene {
                    id: scene.id.to_string(),
                    name: scene.name.clone(),
                    is_default: scene.is_default,
                    seed: scene.seed.map(i64::from),
                    locale: core_history::locale_token(&scene.locale),
                    comment: blank_to_none(&scene.comment),
                    sort_order: order as i64,
                    tables: scene.tables.iter().map(|id| id.to_string()).collect(),
                })
                .collect(),
            generators: self
                .user_generators
                .iter()
                .enumerate()
                .map(|(order, generator)| StoredGenerator {
                    id: generator.id.clone(),
                    name: generator.name.clone(),
                    data_type: generator.data_type.to_duckdb_type(),
                    category: generator.category.and_then(|category| {
                        serde_json::to_value(category)
                            .ok()
                            .and_then(|value| value.as_str().map(str::to_string))
                    }),
                    base: generator_parts(&generator.base)
                        .map(|(name, _)| name)
                        .unwrap_or_else(|| "Constant".to_string()),
                    base_params: generator_parts(&generator.base).and_then(|(_, params)| params),
                    sort_order: order as i64,
                })
                .collect(),
        }
    }

    /// 快照 → 内存态（整体替换：加载是「换一个项目」的语义，不做增量合并）。
    fn apply_snapshot(&mut self, snapshot: WorksetSnapshot) {
        let mut next_table_id = 1;
        let mut next_column_id = 1;
        let mut next_scene_id = 1;
        self.tables = snapshot
            .tables
            .into_iter()
            .map(|stored| {
                let id = take_id(&stored.id, &mut next_table_id);
                let columns = stored
                    .columns
                    .into_iter()
                    .map(|column| {
                        let column_id = take_id(&column.id, &mut next_column_id);
                        // 先算生成器再拆字段：`config_from_column` 要整条列，拆完就借不到了
                        let generator = config_from_column(&column);
                        MockColumnSpec {
                            id: column_id,
                            def: ColumnDef {
                                name: column.column_name,
                                data_type: crate::parse_data_type(&column.column_type)
                                    .unwrap_or(ColumnDataType::Varchar { length: Some(255) }),
                                generator,
                                nullable_ratio: column.null_ratio,
                                unique: column.is_unique,
                                dependency: match (column.ref_table, column.ref_column) {
                                    (Some(ref_table), Some(ref_column)) => {
                                        Some(ColumnDependency {
                                            ref_table,
                                            ref_column,
                                        })
                                    }
                                    _ => None,
                                },
                            },
                            confidence: column.confidence.unwrap_or_else(|| "manual".to_string()),
                            sample_value: column.sample_value.unwrap_or_default(),
                            user_generator: column.user_generator,
                            comment: column.comment.unwrap_or_default(),
                        }
                    })
                    .collect();
                MockTable {
                    id,
                    config: MockTableConfig {
                        table_name: stored.table_name,
                        table_comment: stored.comment.unwrap_or_default(),
                        columns,
                        options: MockRunOptions {
                            rows: u32::try_from(stored.row_count).unwrap_or_default(),
                            seed: stored.seed.and_then(|raw| u32::try_from(raw).ok()),
                            locale: core_history::locale_of(&stored.locale).unwrap_or_default(),
                        },
                    },
                    run: None,
                    error: None,
                }
            })
            .collect();
        self.scenes = snapshot
            .scenes
            .into_iter()
            .map(|stored| MockScene {
                id: take_id(&stored.id, &mut next_scene_id),
                name: stored.name,
                tables: stored
                    .tables
                    .iter()
                    .filter_map(|raw| raw.parse::<u64>().ok())
                    .collect(),
                is_default: stored.is_default,
                seed: stored.seed.and_then(|raw| u32::try_from(raw).ok()),
                locale: core_history::locale_of(&stored.locale).unwrap_or_default(),
                comment: stored.comment.unwrap_or_default(),
            })
            .collect();
        self.user_generators = snapshot
            .generators
            .into_iter()
            .map(|stored| {
                let data_type = crate::parse_data_type(&stored.data_type)
                    .unwrap_or(ColumnDataType::Varchar { length: Some(255) });
                UserGenerator {
                    id: stored.id,
                    name: stored.name,
                    data_type: data_type.clone(),
                    category: stored.category.and_then(|raw| {
                        serde_json::from_value(serde_json::Value::String(raw)).ok()
                    }),
                    base: config_from_parts(&stored.base, stored.base_params.as_deref())
                        .unwrap_or_else(|| default_generator_for(&data_type)),
                }
            })
            .collect();
        self.next_table_id = next_table_id.max(1);
        self.next_id = next_column_id.max(1);
        self.next_scene_id = next_scene_id.max(1);
        // 场景引用里指向已删表的 id 丢掉（表被删了，引用就不成立）
        let alive: Vec<u64> = self.tables.iter().map(|table| table.id).collect();
        for scene in &mut self.scenes {
            scene.tables.retain(|id| alive.contains(id));
        }
        // 空库（第一次打开这个项目）：给默认场景与一张待设计的空表
        let fresh = self.tables.is_empty() && self.scenes.is_empty();
        self.ensure_default_scene();
        self.ensure_current_table();
        if fresh {
            // 用户模板退场后，示例改由「场景 + 表」承载：不替用户塞表，只指路
            // （示例一旦落进库就是普通设计态，被自动塞进来反而像「我没建过这些」）
            self.outcome = Some(
                "空工作集：可从「＋ 场景」里挑一套内置模板，表会一起加进来".to_string(),
            );
        }
        self.current = self.tables.first().map(|table| table.id);
        self.config_inputs.clear();
        self.column_filters.clear();
        // 设计态换了：上一套配置的生成结果（临时表）不再对应当前任何一张表
        self.landed = None;
        self.landed_tables.clear();
        self.preview_cache = None;
        self.focused_scene = None;
        self.picked_tables.clear();
        self.picked_scenes.clear();
        self.scenario_source = None;
    }
}

/// 快照的指纹（落盘节拍的判定依据）。
fn fingerprint_of(snapshot: &WorksetSnapshot) -> u64 {
    let mut hasher = DefaultHasher::new();
    // 序列化失败给一个恒定值：宁可晚一拍重试，也不要在异常态下疯狂写库
    if let Ok(raw) = serde_json::to_vec(snapshot) {
        raw.hash(&mut hasher);
    }
    hasher.finish()
}

/// id 字符串 → `u64`；认不出（手改过库 / 旧版格式）就顺延分配一个，不撞现有值。
fn take_id(raw: &str, next: &mut u64) -> u64 {
    match raw.parse::<u64>() {
        Ok(id) => {
            *next = (*next).max(id + 1);
            id
        }
        Err(_) => {
            let id = *next;
            *next += 1;
            id
        }
    }
}

/// 空串 → `None`（库里 NULL 与 `''` 在语义上都是「没有」）。
fn blank_to_none(raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        None
    } else {
        Some(raw.to_string())
    }
}

/// 一列存下来的（目录名 + 参数）→ 生成器配置；认不出就按列类型给默认。
fn config_from_column(column: &StoredTableColumn) -> GeneratorConfig {
    config_from_parts(&column.generator, column.generator_params.as_deref()).unwrap_or_else(|| {
        let data_type = crate::parse_data_type(&column.column_type)
            .unwrap_or(ColumnDataType::Varchar { length: Some(255) });
        default_generator_for(&data_type)
    })
}

/// 生成器配置 →（目录名，参数 JSON）。
///
/// 参数取自变体载荷：**没有参数的变体（`SafeEmail` 这类单元变体）返回 `None`**，
/// 空对象的载荷也不落成 `{}`。
pub fn generator_parts(config: &GeneratorConfig) -> Option<(String, Option<String>)> {
    let spec = generator_catalog::spec_of(config);
    let value = serde_json::to_value(config).ok()?;
    let params = match value {
        // 单元变体：载荷是变体名本身
        Value::String(_) => None,
        Value::Object(outer) => match outer.values().next() {
            Some(Value::Object(fields)) if fields.is_empty() => None,
            Some(payload) => Some(payload.to_string()),
            None => None,
        },
        _ => None,
    };
    Some((spec.name.to_string(), params))
}

/// （目录名，参数 JSON）→ 生成器配置；目录里没有这个名字、或参数不是对象时返回 `None`
/// （由调用方退到按类型给的默认生成器）。
///
/// 认不出的参数键**跳过**（不整列作废）：参数集是脚本按变体派生的，旧记录里多出的键
/// 只说明这个变体改过字段——守住能守的部分比拒绝整列有用。
pub fn config_from_parts(name: &str, params: Option<&str>) -> Option<GeneratorConfig> {
    let mut config = generator_catalog::default_of(name)?;
    let Some(raw) = params else {
        return Some(config);
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) else {
        return Some(config);
    };
    for (key, value) in map {
        if let Some(next) = crate::mock_view::patch_param_value(&config, &key, value) {
            config = next;
        }
    }
    Some(config)
}
