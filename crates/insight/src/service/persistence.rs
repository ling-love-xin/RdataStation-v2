use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};

use crate::model::types::ColumnInsightFull;
use crate::model::{ColumnProfileView, SampleSource, TableProfileView};
use crate::store::{InsightMetaStore, InsightStorage};
use crate::insight_engine;
use shared::error::{CommonError, CoreError};

/// 源取样的默认行数上限（`ProbeConfig::sample_default` 的 `RowCount` 基数）。
///
/// 只是**默认值来源**，不是硬上限：真实取多少由 `ProbeConfig`（确认窗口产物）决定；
/// 源库路径取到底的兜底是引擎的 `FetchAllBudget`（100 万行 ∧ 256 MiB），不是这里。
pub const SOURCE_SAMPLE_LIMIT: usize = 500;

/// 源取样统一口径：入口给的只读查询 → `tmp_i_` 分析临时表（建表即登记）。
///
/// 这是「凡能喂给 DuckDB 的数据都能洞察」的落点：导航树表 / 分析存档 / 草稿箱 /
/// 编辑器结果集都只提供「连接 + 一段只读查询 + 标签」，样本与后续分析在洞察这边完成。
///
/// **作用域**（`docs/architecture/insight/insight-fetch-budget-decision.md` A7）：
/// - 源库只做**扫描**：列投影 + `WHERE` 过滤，不带 `LIMIT`、不带 `COUNT(*)`；
/// - 数据量（全量 / 行数 / 百分比）、采样方式（顺序 / 随机）、种子一律**在引擎内**作用。
///
/// 落地顺序（同文档 A8）：源库扫描 → Arrow / JSON 进入引擎工作集 → 引擎内按口径采样
/// → 洞察表；工作集（扫描结果）随即收掉，不留在会话里。
/// 一次取数的结果：洞察表名 + 本次口径说明 + 采样身份（D6 / D7）。
#[derive(Debug, Clone, PartialEq)]
pub struct SampleOutcome {
    /// 洞察表名（已登记，TTL / 上限管辖）
    pub table: String,
    /// 口径说明：自动档判定、百分比下限兜底等；没触发就是 `None`
    pub notice: Option<String>,
    /// 采样身份（源行数 / 口径 / 种子 / 是否截断）：存快照时随元数据落库
    pub sampling: crate::store::SnapshotSampling,
}

impl SampleOutcome {
    /// 没有需要说明的事（全量 / 用户明确给的行数）时用。
    pub fn without_notice(table: String) -> Self {
        Self {
            table,
            notice: None,
            sampling: crate::store::SnapshotSampling::default(),
        }
    }
}

/// 采样身份的「口径」一栏（人话，与确认窗口、报告头同一套说法）。
fn sampling_mode_label(config: &crate::model::ProbeConfig) -> String {
    use crate::model::ProbeAmount;
    match &config.amount {
        ProbeAmount::Auto => "自动".to_string(),
        ProbeAmount::Full => "全量".to_string(),
        ProbeAmount::RowCount(n) => format!("前 {n} 行"),
        ProbeAmount::Percent(p) => format!("{p}%"),
    }
}

pub async fn sample_source_to_analysis_table(
    source: &SampleSource,
    config: &crate::model::ProbeConfig,
) -> Result<String, CoreError> {
    sample_source_to_analysis_table_awaiting(source, config, None)
        .await
        .map(|outcome| outcome.table)
}

/// 同 [`sample_source_to_analysis_table`]，但可把**取数任务**交进来。
///
/// 交任务后，源库扫描累计超过传输预算（`ProbeConfig::fetch_budget_mb`，`None` 时由
/// 调用方把设置值填进 config；两端都没有则 [`DEFAULT_FETCH_BUDGET_MB`]）时，任务停在
/// 「等待确认」，由界面回答「继续拉完 / 就到这里 / 取消」。
///
/// 不交任务（旧调用方 / 无 UI 路径）时超预算按「就到这里」处理：与改造前「引擎预算
/// 截断」的可见行为一致，只是会多一条 warn——**不静默**。
pub async fn sample_source_to_analysis_table_awaiting(
    source: &SampleSource,
    config: &crate::model::ProbeConfig,
    task: Option<&shared::task::TaskHandle>,
) -> Result<SampleOutcome, CoreError> {
    match source.conn_id() {
        Some(conn_id) => {
            // 源库侧只有投影 + 过滤（A7）：采样参数一个都不下推。
            let scan_sql =
                build_source_scan_sql(source, config.filter.as_deref(), config.column_subset());
            if source.uses_full_materialize_sink() {
                sample_from_editor_source(
                    source,
                    conn_id,
                    &scan_sql,
                    &source.label,
                    config,
                    task,
                )
                .await
            } else {
                sample_from_connection(conn_id, &scan_sql, &source.label, config, task).await
            }
        }
        None => {
            // 走分析内核的「执行面 + 物化」：今天落 `ProcessDuckDb`（进程内存单例），
            // 与手写 `get_or_create_duckdb()` 完全同一形态，但通道判定收进一处——
            // 将来洞察开联邦取样时，只要这里换 `from_toggle` 的通道即可，
            // 取数口径（ProbeConfig）与登记（`tmp_i_`）都不用动。
            let plan = engine::analysis::mount::plan_for(
                &engine::analysis::channel::AnalysisChannel::ProcessDuckDb,
                &[],
                None,
                &source.label,
            )?;
            let handle = engine::analysis::kernel::open(
                &plan,
                &engine::analysis::kernel::PreparedMounts::none(),
            )?;
            let scan_sql =
                build_source_scan_sql(source, config.filter.as_deref(), config.column_subset());
            // 先数行（D6）：DuckDB 读本地文件的 `count(*)` 是引擎内的廉价操作，
            // Parquet 直接走元数据；换来的是「自动档 / 百分比下限」不必猜大小。
            let rows = count_rows_in_session(&handle, &scan_sql)?;
            let (sql, notice) = engine_sample_select(&scan_sql_wrapped(&scan_sql), config, rows);
            let table = engine::analysis::materialize::materialize_sample(
                &handle,
                "source_sample",
                &sql,
            )?;
            // 文件 / 引擎内的数据本来就在本地，没有「传输截断」这回事（truncated = false）
            let sampling = crate::store::SnapshotSampling {
                source_rows: Some(rows),
                sampled_rows: None,
                bytes: None,
                mode: Some(sampling_mode_label(config)),
                seed: config.seed,
                truncated: false,
            };
            Ok(SampleOutcome {
                table,
                notice,
                sampling,
            })
        }
    }
}

/// 把扫描 SQL 包成子查询，好让计数与取样都对着同一份「已投影 + 已过滤」的输入。
fn scan_sql_wrapped(scan_sql: &str) -> String {
    format!("({}) AS rds_engine_scan", scan_sql.trim().trim_end_matches(';'))
}

/// 数「这条 SELECT 有多少行」（引擎内执行，不是回源库 `COUNT(*)`）。
fn count_rows_in_session(
    handle: &engine::analysis::kernel::SessionHandle,
    scan_sql: &str,
) -> Result<u64, CoreError> {
    let sql = format!("SELECT count(*) FROM {}", scan_sql_wrapped(scan_sql));
    let result = handle.run(&sql)?;
    let (_, rows) = crate::service::result_columns_and_rows(&result);
    Ok(rows
        .first()
        .and_then(|row| row.first())
        .and_then(|cell| match cell {
            serde_json::Value::Number(n) => n.as_u64(),
            serde_json::Value::String(s) => s.trim().parse::<u64>().ok(),
            _ => None,
        })
        .unwrap_or(0))
}

/// 一组来源的取样：**每源各取一份样本，各出一张表**（多源 / 联邦场景的落点）。
///
/// 口径（已定）：取样是「取数据」，关联是「分析」。所以这里**不做跨源 join**，
/// 也不把多源塞进一条会话——每个源走它自己该走的那条路（源库连接 → 驱动取数；
/// DuckDB 可读 → 进程内存单例），各自建出登记版 `tmp_i_` 表。
///
/// 返回值按**输入顺序**逐项对应：`(label, table)`。中途失败整体失败（前面已经建好的表
/// 留给 TTL 去收——回滚多张已登记表会让错误路径更难懂，而 TTL 本来就是它们的归宿）。
///
/// 通道判定走 [`crate::model::SampleSet::channel`]（`from_toggle` 只升不降）：
/// 开关关 / 单源 / 无 owner 三种情况都仍是今天的行为。
pub async fn sample_set_to_analysis_tables(
    set: &crate::model::SampleSet,
    config: &crate::model::ProbeConfig,
) -> Result<Vec<(String, String)>, CoreError> {
    if set.sources.is_empty() {
        return Err(CoreError::common(CommonError::General(
            "这次分析没有来源：至少要有一个可取样来源".to_string(),
        )));
    }
    // 通道现在判定。联邦档需要**宿主**把连接记录组装成 `FederatedSource`（凭据只在宿主
    // 那一步出现，引擎不解密），所以这条通用入口无法自行建会话：明确指向
    // [`sample_federated_sources`]，而不是悄悄退回逐源——用户打开了开关，就不该看到
    // 他不知道的降级。
    let channel = set.channel();
    if matches!(channel, engine::analysis::channel::AnalysisChannel::Federated { .. }) {
        return Err(CoreError::common(CommonError::General(format!(
            "联邦档取样要先由宿主提供挂载清单（{} 个来源）：请走 sample_federated_sources；\
             这条逐源入口只适用于源库 / 内存库档",
            set.sources.len()
        ))));
    }
    let mut landed = Vec::with_capacity(set.sources.len());
    for source in &set.sources {
        let table = sample_source_to_analysis_table(source, config).await?;
        landed.push((source.label.clone(), table));
    }
    Ok(landed)
}

/// 联邦档取样的一条来源：宿主已组装的源 + 它在会话 SQL 里该用的名字。
///
/// 凭据与连接串只在这一层出现（引擎 `federation::registry` 的既有约定是**引擎不读连接库、
/// 不解密口令**），所以「连接 → 源」这一步永远留在宿主；本模块只负责开会话、取样、搬运。
pub struct FederatedSampleEntry {
    /// 计划里的挂载键（连接源要带别名：别名就是挂上后的 catalog 名）
    pub mount: engine::analysis::mount::MountSpec,
    /// 宿主组装出来的源
    pub source: engine::duckdb::federation::registry::FederatedSource,
    /// 会话内取样 SQL：必须按**别名**限定（`<别名>.<schema>.<表>`）
    pub sql: String,
    /// 人类可读标签（面板副标题 / 返回顺序对应）
    pub label: String,
}

/// 联邦档取样：一条会话里逐源取样，每源各出一张登记版 `tmp_i_`。
///
/// 为什么仍然「每源各取一份」而不是一条跨源 join：取样是取数据，关联是分析（用户口径）。
/// 联邦会话在这里的价值是**少开 N 条源库连接、同一批源一次挂上**，而不是替用户写 join。
///
/// 与会话内取样（加速 / 联邦）的既有口径一致：会话里建 `memory.tmp_i_*`（不登记），
/// 再 `move_sample_to_process_db` 搬进进程单例的登记版 `tmp_i_*`——下游（EDA / 图表 /
/// 导出）读的始终是单例，不需要知道这次取样跑在哪个通道上。
pub async fn sample_federated_sources(
    owner: &str,
    entries: Vec<FederatedSampleEntry>,
    config: &crate::model::ProbeConfig,
) -> Result<Vec<(String, String)>, CoreError> {
    if entries.is_empty() {
        return Err(CoreError::common(CommonError::General(
            "联邦取样没有来源：至少要有一条可挂的来源".to_string(),
        )));
    }
    // 同一个源挂两次 = 一次重复内省 + 一条多余只读副本；而两条源撞别名会让
    // 「SQL 里写哪个名字」变得不可判定——两类都在开会话之前拦掉。
    let mut seen_mounts: Vec<&engine::analysis::mount::MountSpec> = Vec::new();
    let mut seen_aliases: Vec<&str> = Vec::new();
    for entry in &entries {
        if seen_mounts.contains(&&entry.mount) {
            return Err(CoreError::common(CommonError::General(
                "联邦取样里有重复来源：同一个库/连接只能挂一次".to_string(),
            )));
        }
        seen_mounts.push(&entry.mount);
        let alias = entry.source.alias.trim();
        if alias.is_empty() {
            return Err(CoreError::common(CommonError::General(
                "联邦取样里的源缺别名：SQL 无法限定到哪个 catalog".to_string(),
            )));
        }
        if seen_aliases.contains(&alias) {
            return Err(CoreError::common(CommonError::General(format!(
                "联邦取样里别名 {alias} 撞名：两条源挂上去会是同一个 catalog"
            ))));
        }
        seen_aliases.push(alias);
    }

    let channel = engine::analysis::channel::AnalysisChannel::Federated {
        owner: owner.to_string(),
    };
    let mounts: Vec<engine::analysis::mount::MountSpec> =
        entries.iter().map(|e| e.mount.clone()).collect();
    let plan = engine::analysis::mount::plan_for(&channel, &mounts, None, owner)?;
    if plan.mounts.len() != entries.len() {
        return Err(CoreError::common(CommonError::General(format!(
            "计划里的源被去重成 {} 个，宿主给了 {} 个",
            plan.mounts.len(),
            entries.len()
        ))));
    }
    let prepared = engine::analysis::kernel::PreparedMounts::federated(
        entries
            .iter()
            .map(|e| (e.mount.clone(), e.source.clone()))
            .collect(),
    );
    let session = engine::analysis::kernel::open(&plan, &prepared)?;

    let mut landed = Vec::with_capacity(entries.len());
    for entry in &entries {
        // 复用单源那套取数口径（限 / 过滤 / 列投影 / 采样都在这里，不另写一份）
        let shape = SampleSource::on_duckdb(entry.sql.clone(), entry.label.clone());
        let scan_sql = build_source_scan_sql(&shape, config.filter.as_deref(), config.column_subset());
        // 联邦档同样要按真实行数定口径（D6）：这条计数会在**远端**跑一次，
        // 代价是每个源多一次扫描；换来的是「自动档 / 百分比下限」与单源一致。
        let rows = count_rows_in_session(&session, &scan_sql)?;
        let (sql, _notice) =
            engine_sample_select(&scan_sql_wrapped(&scan_sql), config, rows);
        let in_session = engine::analysis::materialize::materialize_sample(
            &session,
            &entry.label,
            &sql,
        )
        .map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "联邦会话里取样「{}」失败：{e}",
                entry.label
            )))
        })?;
        let table = engine::analysis::materialize::move_sample_to_process_db(
            &session,
            &in_session,
            &entry.label,
        )
        .map_err(|e| {
            CoreError::common(CommonError::General(format!(
                "把「{}」搬进分析库失败：{e}",
                entry.label
            )))
        })?;
        landed.push((entry.label.clone(), table));
    }
    Ok(landed)
}

/// 构造发给**源库连接**的扫描 SQL：只有「列投影 + `WHERE` 过滤」。
///
/// 按 A7，源库侧**不出现** `LIMIT`、`COUNT(*)`、采样语法——数据量与采样方式都是引擎侧
/// 参数（`docs/architecture/insight/insight-fetch-budget-decision.md`）。
///
/// `subset` = 确认窗口的列选择（C4：未选列不在 EDA 上存在——不投影就不进临时表）；
/// `None` / 空 = 全部列（确认窗口「全部列」默认口径）。
fn build_source_scan_sql(
    source: &SampleSource,
    filter: Option<&str>,
    subset: Option<&[String]>,
) -> String {
    let inner = source.sql.trim().trim_end_matches(';');
    // WHERE 过滤包进内层：先过滤再取数（R1，根源减资源的延伸）
    let inner = match filter {
        Some(f) if !f.trim().is_empty() => {
            format!("SELECT * FROM ({inner}) AS rds_where WHERE {f}")
        }
        _ => inner.to_string(),
    };
    let projection = column_projection(subset);
    format!("SELECT {projection} FROM ({inner}) AS rds_scan")
}

/// 自动档（D6）小表阈值的**出厂默认**（5 万行）。
///
/// 这是 `SampleLimits::default()` 的单一来源；用户可在设置页
/// （`insight.auto_full_max_rows`）覆盖，实际判定读 `config.sample_limits`。
pub const DEFAULT_AUTO_FULL_MAX_ROWS: u64 = 50_000;

/// 自动档（D6）在大表上取的行数的**出厂默认**（1 万行）。
///
/// 设置键：`insight.auto_sample_rows`。
pub const DEFAULT_AUTO_SAMPLE_ROWS: u64 = 10_000;

/// 百分比档的行数下限（D6 / P4）：折算结果不足这么多行时按这个行数取，并**明示**。
///
/// 100 行的理由：再少下去分位数与基数统计就没有意义，「10% 的 300 行表 = 30 行」
/// 只会得到一张看不出结论的样本；宁可多取一点，也不要给用户一个静默的垃圾样本。
pub const PERCENT_MIN_ROWS: u64 = 100;

/// 引擎侧采样计划：要拼到 SQL 上的片段 + 需要告知用户的事（没触发就是 `None`）。
#[derive(Debug, Clone, PartialEq)]
pub struct SamplePlan {
    /// 拼在 `SELECT * FROM <扫描表>` 后面的修饰（`LIMIT` / `USING SAMPLE`），可能为空
    pub clause: String,
    /// 口径被兜底 / 被自动判定时的说明，落进度区与快照（D6、D7）
    pub notice: Option<String>,
}

/// 按**引擎内真实行数**决定采样方式（D6：数据量、采样方式、种子都作用在引擎侧）。
///
/// 判定顺序（`rows` = 进入引擎那份数据的行数）：
/// - 全量：不修饰；
/// - 自动：`rows <= limits.full_max_rows` 全量，否则取 `limits.sample_rows` 行
///   （两个阈值来自 `config.sample_limits`，出厂 5 万 / 1 万，设置页可调）；
/// - 行数：`Head` 用 `LIMIT`，`Reservoir` 用 `USING SAMPLE`；请求行数已覆盖全表时不修饰；
/// - 百分比：折算行数不足 `PERCENT_MIN_ROWS` 时按 100 行取（**带提示**，不静默），
///   否则保持真比例 `reservoir(p PERCENT)`。
///
/// 「百分比档采样方式不适用、按 reservoir 执行」这一点在确认窗口的说明里讲清楚，
/// 而不是静默忽略（「前 p% 行」依赖总行数，且不是采样）。
fn plan_engine_sample(config: &crate::model::ProbeConfig, rows: u64) -> SamplePlan {
    use crate::model::{ProbeAmount, ProbeSampleMode};

    let limits = config.sample_limits;
    let reservoir = |n: u64| match config.seed {
        Some(seed) => format!(" USING SAMPLE {n} ROWS (SEED {seed})"),
        None => format!(" USING SAMPLE {n} ROWS"),
    };
    let plain = SamplePlan {
        clause: String::new(),
        notice: None,
    };

    match (&config.amount, config.sample_mode) {
        (ProbeAmount::Full, _) => plain,
        (ProbeAmount::Auto, mode) => {
            if rows <= limits.full_max_rows {
                plain
            } else {
                let n = limits.sample_rows.min(rows);
                // 自动档只决定「取多少行」，**采样方式仍归用户选的**（Head / Reservoir）
                SamplePlan {
                    clause: match mode {
                        ProbeSampleMode::Head => format!(" LIMIT {n}"),
                        ProbeSampleMode::Reservoir => reservoir(n),
                    },
                    notice: Some(format!(
                        "自动取样：{rows} 行超过 {} 行，已取 {n} 行",
                        limits.full_max_rows
                    )),
                }
            }
        }
        (ProbeAmount::RowCount(n), ProbeSampleMode::Head) => {
            let n = u64::from(*n);
            if n >= rows {
                plain
            } else {
                SamplePlan {
                    clause: format!(" LIMIT {n}"),
                    notice: None,
                }
            }
        }
        (ProbeAmount::RowCount(n), ProbeSampleMode::Reservoir) => {
            let n = u64::from(*n).min(rows);
            if n >= rows {
                plain
            } else {
                SamplePlan {
                    clause: reservoir(n),
                    notice: None,
                }
            }
        }
        (ProbeAmount::Percent(pct), _) => {
            let pct = pct.clamp(0.0, 100.0);
            let wanted = ((rows as f64) * pct / 100.0).round() as u64;
            if rows == 0 {
                return plain;
            }
            if wanted < PERCENT_MIN_ROWS && rows > PERCENT_MIN_ROWS {
                let n = PERCENT_MIN_ROWS.min(rows);
                SamplePlan {
                    clause: reservoir(n),
                    notice: Some(format!(
                        "{pct}% 折算不足 {PERCENT_MIN_ROWS} 行，已按 {n} 行下限取样"
                    )),
                }
            } else if rows <= PERCENT_MIN_ROWS {
                // 小表本身就不足下限：取全，免得「100 行表的 5% = 5 行」这种静默垃圾样本
                SamplePlan {
                    clause: String::new(),
                    notice: Some(format!(
                        "表只有 {rows} 行，不足 {PERCENT_MIN_ROWS} 行下限，已取全部 {rows} 行"
                    )),
                }
            } else {
                SamplePlan {
                    clause: match config.seed {
                        Some(seed) => {
                            format!(" USING SAMPLE reservoir({pct} PERCENT) (SEED {seed})")
                        }
                        None => format!(" USING SAMPLE reservoir({pct} PERCENT)"),
                    },
                    notice: None,
                }
            }
        }
    }
}

/// 数一张**引擎内**表的行数（`count(*)`，DuckDB 对本地表是廉价操作）。
///
/// D6 需要真实行数才能决定「自动档是全量还是采样」「百分比折算有没有跌破下限」，
/// 所以两条取数路径都先数一次——这一点不违反 A7：数的是**已经进引擎**的那份数据，
/// 不是回头问源库 `COUNT(*)`。
fn count_rows_on(conn: &duckdb::Connection, table: &str) -> Result<u64, CoreError> {
    let sql = format!(
        "SELECT count(*) FROM {}",
        engine::duckdb::temp_schema::qualified(table)
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| CoreError::common(CommonError::General(format!("数取样表行数失败: {e}"))))?;
    let mut rows = stmt
        .query([])
        .map_err(|e| CoreError::common(CommonError::General(format!("数取样表行数失败: {e}"))))?;
    match rows.next() {
        Ok(Some(row)) => {
            let n: i64 = row.get(0).unwrap_or(0);
            Ok(n.max(0) as u64)
        }
        _ => Ok(0),
    }
}

/// 构造「从扫描表取样」的 SELECT：`SELECT * FROM <扫描表><采样修饰>`（D6 口径）。
fn engine_sample_select(qualified_scan: &str, config: &crate::model::ProbeConfig, rows: u64) -> (String, Option<String>) {
    let plan = plan_engine_sample(config, rows);
    (format!("SELECT * FROM {qualified_scan}{}", plan.clause), plan.notice)
}

/// 列投影片段（C4）：子集列转 `"a", "b"`（双引号内引号翻倍转义）；空 / None = `*`。
fn column_projection(subset: Option<&[String]>) -> String {
    match subset {
        Some(cols) if !cols.is_empty() => cols
            .iter()
            .map(|c| format!("\"{}\"", c.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(", "),
        _ => "*".to_string(),
    }
}

/// 源查询的列清单轻量内省（确认窗口「列」块的候选，C1）。
///
/// **不取数据**：源库连接走 `SELECT * FROM (…) LIMIT 0`（只拿列结构）；
/// DuckDB 内存库走 `DESCRIBE (…)`。失败不阻塞确认——列候选为空时默认「全部列」。
pub async fn probe_source_columns(source: &SampleSource) -> Result<Vec<String>, CoreError> {
    let inner = source.sql.trim().trim_end_matches(';');
    match source.conn_id() {
        Some(conn_id) => {
            use engine::SqlService;
            use engine::get_connection_manager;
            use engine::services::sql_service::SqlExecuteOptions;

            let service = SqlService::new(get_connection_manager().clone());
            let opts = SqlExecuteOptions {
                channel: None,
                record_history: false,
                use_transaction: false,
                timeout_ms: Some(15_000),
                use_cache: false,
                schema: source.schema().map(str::to_string),
                lineage: None,
                dml_confirmed: false,
                fetch_all: false,
                // 只要列名（`LIMIT 0`），没有「续取」可言
                after_row: None,
                // 结果集洞察复用文档会话；导航树等入口没有 session，仍走共享连接。
                session_id: source.session_id().map(str::to_string),
                // 列名内省不走分段预算
                fetch_budget: None,
                fetch_resume_at: None,
                // 内省语句自己拼好的文本，无绑定参数
                params: None,
            };
            let sql = format!("SELECT * FROM ({inner}) AS rds_cols LIMIT 0");
            let result = service
                .execute(Some(conn_id.to_string()), &sql, opts)
                .await?;
            // 源库 `LIMIT 0` 的列集合即列名（数据不过 Rust 打型，只读结构）
            Ok(crate::service::result_columns_and_rows(&result.result).0)
        }
        None => {
            let duckdb = insight_engine::get_or_create_duckdb()?;
            let conn = duckdb.lock().map_err(|e| {
                CoreError::common(CommonError::General(format!("DuckDB lock error: {e}")))
            })?;
            // DESCRIBE 子查询：列定义是 DuckDB 稳定契约，只取第 0 列（列名）
            let sql = format!("DESCRIBE (SELECT * FROM ({inner}) AS rds_cols)");
            let mut stmt = conn.prepare(&sql).map_err(|e| {
                CoreError::common(CommonError::General(format!(
                    "DuckDB describe prepare failed: {e}"
                )))
            })?;
            let names: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| {
                    CoreError::common(CommonError::General(format!(
                        "DuckDB describe query failed: {e}"
                    )))
                })?
                .filter_map(|r| r.ok())
                .collect();
            if names.is_empty() {
                return Err(CoreError::common(CommonError::General(
                    "源查询没有可读的列结构".into(),
                )));
            }
            Ok(names)
        }
    }
}

/// 洞察取数传输预算的兜底默认（MB）：设置读不到 / 无设置上下文时用它。
pub const DEFAULT_FETCH_BUDGET_MB: i64 = 50;

/// MB → 字节（取数预算口径；`<1 MB` 按 1 MB 计，避免 0 预算把取数卡死）。
fn fetch_budget_bytes(mb: i64) -> u64 {
    (mb.max(1) as u64).saturating_mul(1024 * 1024)
}

/// 从一条**源库连接**扫描数据、进引擎、按口径采样，返回洞察表名。
///
/// A8 的三步都收在这一个函数里（采样参数不再下推源库）：
/// 1. **扫描**：源库 SQL 只含投影 + 过滤；分段拉、撞预算问用户这些**取数循环本身**
///    已收敛到 `engine::analysis::source_fetch::fetch_source_segments`（D10），
///    洞察侧只拿回「累计结果 + 是否取全」；
/// 2. **进引擎**：单批 Arrow 直灌（类型保真），多批 / 行式载荷回退 JSON 打型；
///    这一步建出的是**扫描表**，只是采样的输入，不是会话工作集；
/// 3. **采样**：在引擎内按 `ProbeConfig` 取数建洞察表，然后收掉扫描表。
///
/// 取消发生在建表之前时，半成品只有内存里的累计结果，drop 即清——**不留临时表**，
/// 所以这里没有「取消后清理」分支。
async fn sample_from_connection(
    conn_id: &str,
    scan_sql: &str,
    label: &str,
    config: &crate::model::ProbeConfig,
    task: Option<&shared::task::TaskHandle>,
) -> Result<SampleOutcome, CoreError> {
    let threshold_mb = config.effective_fetch_budget_mb(DEFAULT_FETCH_BUDGET_MB);
    // 分段全量取数的唯一实现在引擎（`engine::analysis::source_fetch`，D10 收敛）：
    // 源库 SQL 原样跑、段间累计、撞预算可问「继续 / 就到这里 / 取消」。
    // 洞察侧只负责「拿到行之后怎么建表 / 采样」，不再自己维护取数循环。
    let fetched = engine::analysis::source_fetch::fetch_source_segments(
        conn_id,
        scan_sql,
        label,
        fetch_budget_bytes(threshold_mb),
        // 洞察取样没有编辑器归属，走共享连接
        None,
        task,
    )
    .await?;
    let truncated = fetched.truncated;
    let result = fetched.result;

    let duckdb = insight_engine::get_or_create_duckdb()?;
    let conn = duckdb
        .lock()
        .map_err(|e| CoreError::common(CommonError::General(format!("DuckDB lock error: {e}"))))?;

    // ② 进引擎：单批 Arrow 直灌优先（时间列等类型保真），否则 JSON 打型。
    // 多批只在多段累计 / 超过单批容量时出现，此时退 JSON 路径——正确性优先于类型精度。
    let single_batch = match &result.payload {
        shared::models::QueryPayload::Batches(batches) if batches.len() == 1 => {
            let batch = &batches[0];
            (!batch.schema().fields().is_empty()).then_some(batch)
        }
        _ => None,
    };
    let scan_table = match single_batch {
        Some(batch) => {
            engine::duckdb::analysis::create_analysis_temp_table_arrow(&conn, batch, "source_scan")?
        }
        None => {
            let (columns, rows) = crate::service::result_columns_and_rows(&result);
            if columns.is_empty() {
                return Err(CoreError::common(CommonError::General(format!(
                    "取样没有拿到列（来源：{label}）——查询可能没有结果集"
                ))));
            }
            engine::duckdb::analysis::create_analysis_temp_table(
                &conn,
                &columns,
                &rows,
                "source_scan",
            )?
        }
    };

    // ③ 引擎内采样建洞察表（D6：先按**真实行数**定口径）。
    let qualified = engine::duckdb::temp_schema::qualified(&scan_table);
    let rows = count_rows_on(&conn, &scan_table)?;
    let (sql, notice) = engine_sample_select(&qualified, config, rows);
    let sampled =
        engine::duckdb::analysis::create_analysis_temp_table_as(&conn, &sql, "source_sample");

    // 扫描表随即收掉：它只是采样的一次输入，留着就是白占容量与 TTL 名额。
    if let Err(e) = engine::duckdb::analysis::drop_analysis_temp_table(&conn, &scan_table) {
        tracing::warn!("[insight] 收扫描表 {scan_table} 失败：{e}");
    }

    sampled.map(|table| SampleOutcome {
        table,
        notice,
        sampling: crate::store::SnapshotSampling {
            source_rows: Some(rows),
            sampled_rows: None,
            bytes: None,
            mode: Some(sampling_mode_label(config)),
            seed: config.seed,
            truncated,
        },
    })
}

/// 编辑器洞察阶段 A 基础表的内存缓存条目。
#[derive(Debug, Clone)]
struct EditorBaseCacheEntry {
    /// 同一次结果集洞察打开的代次；字段/WHERE 换代时用于清理旧基础关系。
    generation: String,
    /// 已转为 `tmp_i_` 口径的基础表裸名。
    table: String,
    /// 过滤投影后的完整行数。
    rows: u64,
}

static EDITOR_BASE_CACHE: OnceLock<Mutex<HashMap<u64, EditorBaseCacheEntry>>> = OnceLock::new();

fn editor_base_cache() -> &'static Mutex<HashMap<u64, EditorBaseCacheEntry>> {
    EDITOR_BASE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 阶段 A 指纹：只包含源身份、会话/schema 和“过滤 + 列投影”后的扫描 SQL。
///
/// `ProbeConfig` 中的采样量、采样方式和种子刻意不参与：只改阶段 B 参数时必须复用
/// 同一份完整过滤基础关系。`materialization_key` 把复用范围限制在同一次洞察打开，
/// 避免同 SQL 重跑替换数据后仍按 SQL 文本命中旧表。
fn editor_base_fingerprint(source: &SampleSource, scan_sql: &str) -> Option<u64> {
    let generation = source.materialization_key()?;
    if !source.uses_full_materialize_sink() {
        return None;
    }

    let mut hasher = DefaultHasher::new();
    generation.hash(&mut hasher);
    source.conn_id().hash(&mut hasher);
    source.session_id().hash(&mut hasher);
    source.schema().hash(&mut hasher);
    scan_sql.hash(&mut hasher);
    Some(hasher.finish())
}

fn take_cached_editor_base(fingerprint: u64) -> Option<EditorBaseCacheEntry> {
    let cache = editor_base_cache();
    let guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.get(&fingerprint).cloned()
}

fn invalidate_cached_editor_base(fingerprint: u64) {
    let cache = editor_base_cache();
    let mut guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.remove(&fingerprint);
}

/// 登记新代次，并摘出同一打开代次下字段/WHERE 已变化的旧基础表名。
///
/// 只摘缓存和返回表名，真正 DROP 由持有 DuckDB 连接的调用方执行，避免在缓存锁内
/// 再拿 DuckDB 锁形成固定锁序。
fn remember_editor_base(
    fingerprint: u64,
    generation: &str,
    table: &str,
    rows: u64,
) -> Vec<String> {
    let cache = editor_base_cache();
    let mut guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let stale_fingerprints: Vec<u64> = guard
        .iter()
        .filter(|(existing_fp, entry)| {
            **existing_fp != fingerprint && entry.generation == generation
        })
        .map(|(fp, _)| *fp)
        .collect();

    let mut stale_tables = Vec::with_capacity(stale_fingerprints.len());
    for old_fp in stale_fingerprints {
        if let Some(old) = guard.remove(&old_fp) {
            stale_tables.push(old.table);
        }
    }

    guard.insert(
        fingerprint,
        EditorBaseCacheEntry {
            generation: generation.to_string(),
            table: table.to_string(),
            rows,
        },
    );
    stale_tables
}

fn insight_base_table_exists(
    conn: &duckdb::Connection,
    table: &str,
) -> Result<bool, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT count(*) FROM memory.information_schema.tables \
             WHERE table_schema = ?1 AND table_name = ?2",
        )
        .map_err(|error| {
            CoreError::common(CommonError::General(format!(
                "检查洞察基础表 {table} 失败: {error}"
            )))
        })?;
    let count: i64 = stmt
        .query_row(
            [
                engine::duckdb::temp_schema::SHARED_TEMP_SCHEMA,
                table,
            ],
            |row| row.get(0),
        )
        .map_err(|error| {
            CoreError::common(CommonError::General(format!(
                "检查洞察基础表 {table} 失败: {error}"
            )))
        })?;
    Ok(count > 0)
}

fn create_sample_from_base(
    conn: &duckdb::Connection,
    base_table: &str,
    rows: u64,
    config: &crate::model::ProbeConfig,
) -> Result<(String, Option<String>), CoreError> {
    let qualified = engine::duckdb::temp_schema::qualified(base_table);
    let (sample_sql, notice) = engine_sample_select(&qualified, config, rows);
    let table = engine::duckdb::analysis::create_analysis_temp_table_as(
        conn,
        &sample_sql,
        "source_sample",
    )?;
    Ok((table, notice))
}

/// 编辑器结果集专用：复用文档会话，分段写入 DuckDB 后再在引擎内采样。
///
/// 与 [`sample_from_connection`] 的区别是不使用传输预算暂停，也不把各段累计成一份
/// 内存 `QueryResult`。sink 只有在驱动明确报告耗尽时才返回；环境行数闸门、不支持
/// offset 续取或提前停止都按失败处理，避免把截断数据当成完整洞察输入。
///
/// 阶段 A 的过滤投影基础表在同一物化代次内保留；只改采样量 / 采样方式 / 种子时直接
/// 从该表生成新的阶段 B 样本，不回源续取。字段或 WHERE 变化会形成新指纹并替换旧代次。
async fn sample_from_editor_source(
    source: &SampleSource,
    conn_id: &str,
    scan_sql: &str,
    label: &str,
    config: &crate::model::ProbeConfig,
    task: Option<&shared::task::TaskHandle>,
) -> Result<SampleOutcome, CoreError> {
    let fingerprint = editor_base_fingerprint(source, scan_sql);

    if let Some(fingerprint) = fingerprint {
        if let Some(base) = take_cached_editor_base(fingerprint) {
            let duckdb = insight_engine::get_or_create_duckdb()?;
            let conn = duckdb.lock().map_err(|e| {
                CoreError::common(CommonError::General(format!("DuckDB lock error: {e}")))
            })?;

            if insight_base_table_exists(&conn, &base.table)? {
                if let Some(task) = task {
                    task.set_running(
                        shared::task::TaskProgress::new("生成洞察样本").with_note(format!(
                            "复用过滤基础表 {}（{} 行），按新的取样参数生成样本…",
                            base.table, base.rows
                        )),
                    );
                }

                let (table, notice) =
                    create_sample_from_base(&conn, &base.table, base.rows, config)?;
                return Ok(SampleOutcome {
                    table,
                    notice,
                    sampling: crate::store::SnapshotSampling {
                        source_rows: Some(base.rows),
                        sampled_rows: None,
                        bytes: None,
                        mode: Some(sampling_mode_label(config)),
                        seed: config.seed,
                        truncated: false,
                    },
                });
            }

            // TTL / 手动清理可能已经删掉物理表；摘掉失效缓存后按新阶段重新续取。
            invalidate_cached_editor_base(fingerprint);
        }
    }

    if let Some(task) = task {
        task.set_running(
            shared::task::TaskProgress::new("全量取数并落表")
                .with_note(format!("正在从编辑器会话续取「{label}」…")),
        );
    }

    let materialized = engine::analysis::source_materialize::materialize_source_query(
        engine::analysis::source_materialize::SourceMaterializeRequest {
            conn_id,
            sql: scan_sql,
            label,
            session_id: source.session_id(),
            schema: source.schema(),
            task,
        },
    )
    .await?;
    let source_rows = materialized.rows;

    let duckdb = insight_engine::get_or_create_duckdb()?;
    let conn = duckdb
        .lock()
        .map_err(|e| CoreError::common(CommonError::General(format!("DuckDB lock error: {e}"))))?;

    let base_table = match engine::duckdb::analysis::rename_query_spill_to_insight_base(
        &conn,
        &materialized.table,
        "insight_base",
    ) {
        Ok(table) => table,
        Err(error) => {
            // 改名失败时物理表仍是 Query spill；消费句柄按 Query owner 删除半成品。
            if let Err(cleanup_error) = materialized.spill.drop_table() {
                tracing::warn!(
                    "[insight] 改名失败后清理结果集扫描表 {} 失败：{cleanup_error}",
                    materialized.table
                );
            }
            return Err(error);
        }
    };

    if let (Some(fingerprint), Some(generation)) =
        (fingerprint, source.materialization_key())
    {
        let stale_tables =
            remember_editor_base(fingerprint, generation, &base_table, source_rows);
        for old_table in stale_tables {
            if old_table == base_table {
                continue;
            }
            if let Err(error) =
                engine::duckdb::analysis::drop_analysis_temp_table(&conn, &old_table)
            {
                tracing::warn!("[insight] 清理旧过滤基础表 {old_table} 失败：{error}");
            }
        }
    }

    if let Some(task) = task {
        task.set_running(
            shared::task::TaskProgress::new("生成洞察样本")
                .with_note(format!("已落表 {source_rows} 行，正在按探查参数采样…")),
        );
    }

    let (table, notice) =
        create_sample_from_base(&conn, &base_table, source_rows, config)?;

    Ok(SampleOutcome {
        table,
        notice,
        sampling: crate::store::SnapshotSampling {
            source_rows: Some(source_rows),
            sampled_rows: None,
            bytes: None,
            mode: Some(sampling_mode_label(config)),
            seed: config.seed,
            // sink 对非耗尽提前停止直接报错；成功返回即完整取完。
            truncated: false,
        },
    })
}

/// 源目标的列画像：取样（或全量）→ 画像，返回**（样本表名, 视图）**。
///
/// 返回样本表名是必需的：面板保存快照 / 开多列 / 下钻都要接着用同一份样本
/// （否则会再抽一次，两次结果还不一样）。
pub async fn profile_source_column(
    project_root: Option<&std::path::Path>,
    source: &SampleSource,
    column_name: &str,
    config: &crate::model::ProbeConfig,
) -> Result<(String, ColumnProfileView), CoreError> {
    let temp_table = sample_source_to_analysis_table(source, config).await?;

    let duckdb = insight_engine::get_or_create_duckdb()?;
    let conn = duckdb
        .lock()
        .map_err(|e| CoreError::common(CommonError::General(format!("DuckDB lock error: {e}"))))?;
    // 与样表同一把锁：用 `*_on`（已持连接版本），避开 std `Mutex` 自重入
    let full = crate::with_rules(project_root, |registry| {
        insight_engine::get_column_insight_full_on(registry, &conn, &temp_table, column_name)
    })?;
    Ok((temp_table, ColumnProfileView::from_domain(&full)))
}

/// 源目标的表探查：取样（或全量）→ 内省，返回**（样本表名, 视图）**。
///
/// 表探查不跑规则（与临时表那一路同一口径）：逐列统计是「评估全表」的事。
pub async fn profile_source_table(
    source: &SampleSource,
    table_name: &str,
    config: &crate::model::ProbeConfig,
) -> Result<(String, TableProfileView), CoreError> {
    let outcome = sample_source_to_analysis_table_awaiting(source, config, None).await?;
    // 一次令牌 + 一次锁内取齐四段（与 profile_table_view 同一口径）
    let bundle = insight_engine::get_table_eda_bundle(&outcome.table)?;
    let mut view = TableProfileView::from_profile(&bundle.profile, table_name);
    if let Some(stats) = bundle.column_summary {
        view.fill_column_stats(&stats);
    }
    view.apply_filtered_source_row_count(outcome.sampling.source_rows);
    view.dup_rows = bundle.dup_rows;
    view.sample = bundle.sample;
    Ok((outcome.table, view))
}

pub async fn cleanup_old_insight_snapshots(
    days: i32,
    insight_store: &InsightStorage,
    meta_store: &InsightMetaStore,
) -> Result<(i32, usize), CoreError> {
    let duckdb_deleted = insight_store
        .columns
        .cleanup_older_than(days as i64)
        .await? as i32;
    let sqlite_deleted = meta_store.cleanup_older_than(days).await?;
    Ok((duckdb_deleted, sqlite_deleted))
}

pub async fn get_insight_storage_stats(
    insight_store: &InsightStorage,
) -> Result<crate::store::InsightStorageStats, CoreError> {
    insight_store.columns.get_storage_stats().await
}

pub async fn get_insight_version_detail(
    version_id: &str,
    insight_store: &InsightStorage,
) -> Result<Option<ColumnInsightFull>, CoreError> {
    insight_store
        .columns
        .get_snapshot_by_version(version_id)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ProbeAmount, ProbeColumns, ProbeConfig, ProbeSampleMode};

    fn config(
        amount: ProbeAmount,
        columns: ProbeColumns,
        filter: Option<&str>,
        seed: Option<u64>,
    ) -> ProbeConfig {
        ProbeConfig {
            amount,
            sample_mode: ProbeSampleMode::Head,
            columns,
            filter: filter.map(str::to_string),
            seed,
            fetch_budget_mb: None,
            sample_limits: crate::model::SampleLimits::default(),
        }
    }

    fn duckdb_source(sql: &str) -> SampleSource {
        SampleSource::on_duckdb(sql, "t_probe")
    }

    /// A7 铁律：**源库 SQL 里只有投影 + 过滤**，不含 `LIMIT` / `COUNT(*)` / 采样语法。
    ///
    /// 这是本轮重构的核心断言：早先源库路径把数据量档下推成 `LIMIT`，大表"全量"实际
    /// 只回了首屏 500 行，`Percent` 还额外发了一次 `COUNT(*)`。现在数据量归引擎管。
    #[test]
    fn source_scan_sql_carries_no_amount_or_sampling() {
        let source = duckdb_source("SELECT * FROM orders");
        let sql = build_source_scan_sql(&source, Some("status = 'ok'"), None);
        let upper = sql.to_uppercase();
        assert!(!upper.contains("LIMIT"), "源库 SQL 不得带 LIMIT：{sql}");
        assert!(!upper.contains("COUNT("), "源库 SQL 不得带 COUNT(*)：{sql}");
        assert!(!upper.contains("SAMPLE"), "源库 SQL 不得带采样语法：{sql}");
    }

    /// C4：未选列不进建表 SQL——列子集投影到 SELECT 列表（双引号内引号翻倍转义）。
    #[test]
    fn source_scan_sql_projects_selected_columns() {
        let source = duckdb_source("SELECT * FROM orders");
        let sql = build_source_scan_sql(&source, None, Some(&["id".into(), "note".into()]));
        assert_eq!(
            sql,
            "SELECT \"id\", \"note\" FROM (SELECT * FROM orders) AS rds_scan"
        );

        // 全列（默认口径）= SELECT *
        let sql = build_source_scan_sql(&source, None, None);
        assert!(sql.starts_with("SELECT * FROM"), "无子集应保持 SELECT *：{sql}");
    }

    /// C4：WHERE 过滤包内层先过滤，再投影（R1 的延伸）。
    #[test]
    fn source_scan_sql_keeps_where_inner_then_projects() {
        let source = duckdb_source("SELECT * FROM orders");
        let sql = build_source_scan_sql(
            &source,
            Some("status = 'ok'"),
            Some(&["id".into(), "note".into()]),
        );
        assert_eq!(
            sql,
            "SELECT \"id\", \"note\" FROM (SELECT * FROM (SELECT * FROM orders) AS rds_where WHERE status = 'ok') AS rds_scan"
        );
    }

    /// A7 / D6：数据量 + 采样方式 + 种子**只在引擎侧**生成修饰片段，且判定看真实行数。
    ///
    /// `RowCount + Reservoir` 以前被静默当成 `LIMIT`（`sample_mode` 是死字段），
    /// 现在必须真的走随机采样；`Percent` 保留比例随机语义，但跌破 100 行下限要**说**。
    #[test]
    fn sampling_mode_label_matches_what_the_dialog_says() {
        // 历史列表 / 快照元数据里的「口径」一栏必须与确认窗口同一套说法，
        // 否则同一个动作在两处叫两个名字，用户没法对上账。
        let label = |amount| sampling_mode_label(&config(amount, ProbeColumns::All, None, None));
        assert_eq!(label(ProbeAmount::Auto), "自动");
        assert_eq!(label(ProbeAmount::Full), "全量");
        assert_eq!(label(ProbeAmount::RowCount(500)), "前 500 行");
        assert_eq!(label(ProbeAmount::Percent(10.0)), "10%");
    }

    /// D6 进设置后：自动档判定读 `config.sample_limits`，不再读常量。
    #[test]
    fn auto_branch_reads_limits_from_config() {
        let mut c = config(ProbeAmount::Auto, ProbeColumns::All, None, None);
        c.sample_limits = crate::model::SampleLimits::from_settings(200, 50);

        // 150 行：在自定义「小表」200 行之内 → 全量
        assert_eq!(plan_engine_sample(&c, 150).clause, "");
        // 1000 行：超出 → 取自定义的 50 行，提示里报的是自定义阈值
        let plan = plan_engine_sample(&c, 1_000);
        assert_eq!(plan.clause, " LIMIT 50");
        let notice = plan.notice.expect("自动档采样必须给提示");
        assert!(notice.contains("200"), "提示要说出当时的阈值：{notice}");
    }

    #[test]
    fn plan_engine_sample_covers_amount_mode_and_rows() {
        let with = |amount: ProbeAmount, mode: ProbeSampleMode, seed: Option<u64>, rows: u64| {
            let mut c = config(amount, ProbeColumns::All, None, seed);
            c.sample_mode = mode;
            plan_engine_sample(&c, rows)
        };
        let clause = |p: SamplePlan| p.clause;

        assert_eq!(
            clause(with(ProbeAmount::Full, ProbeSampleMode::Head, None, 1_000)),
            "",
            "全量档不修饰"
        );
        assert_eq!(
            clause(with(ProbeAmount::Auto, ProbeSampleMode::Head, None, 1_000)),
            "",
            "自动档：小表全量（不修饰）"
        );
        let big = with(ProbeAmount::Auto, ProbeSampleMode::Head, None, 200_000);
        assert_eq!(big.clause, format!(" LIMIT {DEFAULT_AUTO_SAMPLE_ROWS}"));
        assert!(big.notice.is_some(), "自动档取了大表样本必须给提示");

        assert_eq!(
            clause(with(ProbeAmount::RowCount(5), ProbeSampleMode::Head, None, 1_000)),
            " LIMIT 5",
            "顺序档 = 确定的前 N 行"
        );
        assert_eq!(
            clause(with(ProbeAmount::RowCount(5), ProbeSampleMode::Head, None, 3)),
            "",
            "请求行数已覆盖全表：退化成全量，不留无意义的 LIMIT"
        );
        assert_eq!(
            clause(with(
                ProbeAmount::RowCount(5),
                ProbeSampleMode::Reservoir,
                None,
                1_000
            )),
            " USING SAMPLE 5 ROWS",
            "随机档必须真的随机（不再退化成 LIMIT）"
        );
        assert_eq!(
            clause(with(
                ProbeAmount::RowCount(5),
                ProbeSampleMode::Reservoir,
                Some(7),
                1_000
            )),
            " USING SAMPLE 5 ROWS (SEED 7)",
            "随机档带种子可复现"
        );
        assert_eq!(
            clause(with(
                ProbeAmount::Percent(2.5),
                ProbeSampleMode::Head,
                None,
                10_000
            )),
            " USING SAMPLE reservoir(2.5 PERCENT)",
            "百分比档 = 比例随机（Head 不适用于比例）"
        );
        assert_eq!(
            clause(with(
                ProbeAmount::Percent(2.5),
                ProbeSampleMode::Reservoir,
                Some(9),
                10_000
            )),
            " USING SAMPLE reservoir(2.5 PERCENT) (SEED 9)"
        );
    }

    /// D6 / P4：百分比折算跌破 100 行下限时按 100 行取，并且**必须带提示**。
    #[test]
    fn percent_floor_kicks_in_and_tells_the_user() {
        // 1,000 行的 5% = 50 行 < 100 → 按 100 行取
        let plan = plan_engine_sample(
            &config(ProbeAmount::Percent(5.0), ProbeColumns::All, None, None),
            1_000,
        );
        assert_eq!(plan.clause, format!(" USING SAMPLE {PERCENT_MIN_ROWS} ROWS"));
        assert!(
            plan.notice.as_deref().is_some_and(|n| n.contains("100 行")),
            "下限兜底必须明示，不能静默改样本大小：{plan:?}"
        );

        // 10,000 行的 5% = 500 行 ≥ 100 → 保持真比例，无提示
        let plan = plan_engine_sample(
            &config(ProbeAmount::Percent(5.0), ProbeColumns::All, None, None),
            10_000,
        );
        assert_eq!(plan.clause, " USING SAMPLE reservoir(5 PERCENT)");
        assert!(plan.notice.is_none(), "没触发下限就不加噪音");

        // 表本身不足 100 行：取全，并且说明「已取全部」
        let plan = plan_engine_sample(
            &config(ProbeAmount::Percent(5.0), ProbeColumns::All, None, None),
            40,
        );
        assert_eq!(plan.clause, "");
        assert!(plan.notice.as_deref().is_some_and(|n| n.contains("40")));
    }

    /// D10：两条路共用同一对构造器——DuckDB 路径 = 扫描 + 引擎修饰，与源库路径口径一致。
    #[test]
    fn duckdb_sample_select_is_scan_plus_engine_clause() {
        let source = duckdb_source("SELECT * FROM orders");
        let mut c = config(
            ProbeAmount::Percent(10.0),
            ProbeColumns::Subset(vec!["a b".into(), "q\"uote".into()]),
            None,
            Some(42),
        );
        c.sample_mode = ProbeSampleMode::Reservoir;
        let scan = build_source_scan_sql(&source, c.filter.as_deref(), c.column_subset());
        let (sql, _) = engine_sample_select(&scan_sql_wrapped(&scan), &c, 1_000);
        assert_eq!(
            sql,
            "SELECT * FROM (SELECT \"a b\", \"q\"\"uote\" FROM (SELECT * FROM orders) AS rds_scan) AS rds_engine_scan USING SAMPLE reservoir(10 PERCENT) (SEED 42)"
        );

        // 行数 + 顺序：同一套扫描体，只换后缀
        let c = config(
            ProbeAmount::RowCount(5),
            ProbeColumns::Subset(vec!["id".into()]),
            None,
            None,
        );
        let scan = build_source_scan_sql(&source, c.filter.as_deref(), c.column_subset());
        let (sql, _) = engine_sample_select(&scan_sql_wrapped(&scan), &c, 1_000);
        assert_eq!(
            sql,
            "SELECT * FROM (SELECT \"id\" FROM (SELECT * FROM orders) AS rds_scan) AS rds_engine_scan LIMIT 5"
        );
    }

    /// 多源取样（口径 = 每源各取一份）：两个来源 → 两张**不同**的登记版 `tmp_i_` 表，
    /// 顺序与标签严格对应输入。
    #[tokio::test]
    async fn a_sample_set_lands_one_registered_table_per_source() {
        let set = crate::model::SampleSet::new(
            "C_insight_multi",
            vec![
                SampleSource::on_duckdb("SELECT 1 AS a", "源一"),
                SampleSource::on_duckdb("SELECT 2 AS b", "源二"),
            ],
        );
        let landed = sample_set_to_analysis_tables(
            &set,
            &config(
                ProbeAmount::RowCount(10),
                ProbeColumns::All,
                None,
                None,
            ),
        )
        .await
        .expect("多源取样");

        assert_eq!(landed.len(), 2, "每源一份，不做合并：{landed:?}");
        assert_eq!(landed[0].0, "源一");
        assert_eq!(landed[1].0, "源二");
        assert!(landed[0].1.starts_with("tmp_i_"), "实际 {}", landed[0].1);
        assert!(landed[1].1.starts_with("tmp_i_"), "实际 {}", landed[1].1);
        assert_ne!(
            landed[0].1, landed[1].1,
            "两次取样必须各自建表（同描述也不撞名）"
        );
    }

    /// 空来源清单是可读错误，不是「静默成功返回空」。
    #[tokio::test]
    async fn an_empty_sample_set_is_rejected() {
        let set = crate::model::SampleSet::new("C_insight_multi", Vec::new());
        let err = sample_set_to_analysis_tables(
            &set,
            &config(ProbeAmount::RowCount(1), ProbeColumns::All, None, None),
        )
        .await
        .expect_err("空来源必须拒");
        assert!(err.to_string().contains("至少要有一个"), "{err}");
    }

    /// 打开多源开关（≥1 源 + 有 owner）→ 通道会升级成 `Federated`；这条**逐源入口**
    /// 必须明确指向 `sample_federated_sources`，不能让用户以为取样降级了。
    #[tokio::test]
    async fn federated_toggle_points_at_the_host_driven_path() {
        let set = crate::model::SampleSet::new(
            "C_insight_multi",
            vec![
                SampleSource::on_duckdb("SELECT 1 AS a", "源一"),
                SampleSource::on_duckdb("SELECT 2 AS b", "源二"),
            ],
        )
        .with_federated(true);
        // 通道判定先钉住：这组输入确实会升级
        assert!(matches!(
            set.channel(),
            engine::analysis::channel::AnalysisChannel::Federated { .. }
        ));
        let err = sample_set_to_analysis_tables(
            &set,
            &config(ProbeAmount::RowCount(1), ProbeColumns::All, None, None),
        )
        .await
        .expect_err("逐源入口不处理联邦档");
        assert!(err.to_string().contains("sample_federated_sources"), "{err}");

        // 单源 + 开关：刀11a（2026-11-27）起**也升级**——`from_toggle` 门槛由 ≥2 放到 ≥1，
        // 「点联邦就挂底座」不再看源数量；与 engine 侧
        // `toggle_on_with_one_source_upgrades_to_single_source_federation` 同口径。
        let single = crate::model::SampleSet::new(
            "C_insight_multi",
            vec![SampleSource::on_duckdb("SELECT 1 AS a", "源一")],
        )
        .with_federated(true);
        assert!(matches!(
            single.channel(),
            engine::analysis::channel::AnalysisChannel::Federated { .. }
        ));
    }

    #[tokio::test]
    async fn source_table_profile_row_count_comes_from_stage_a() {
        let source = SampleSource::on_duckdb("SELECT * FROM range(20)", "二十行源");
        let config = config(
            ProbeAmount::RowCount(3),
            ProbeColumns::All,
            None,
            Some(7),
        );

        let (_table, view) = profile_source_table(&source, "range", &config)
            .await
            .expect("源表画像应成功");

        assert_eq!(view.row_count, 20, "表级行数不能退化成阶段 B 样本行数");
        assert_eq!(view.columns.len(), 1);
    }

    #[test]
    fn editor_base_fingerprint_only_changes_on_stage_a_shape() {
        let source = || {
            SampleSource::new("conn", "SELECT * FROM orders", "结果集")
                .with_editor_session("doc-1", None)
        };
        let all_scan = build_source_scan_sql(&source(), None, None);
        let filtered_scan =
            build_source_scan_sql(&source(), Some("status = 'ok'"), None);
        let projected_scan = build_source_scan_sql(
            &source(),
            None,
            Some(&["id".to_string(), "total".to_string()]),
        );

        let first = source();
        // 比较同一次打开内的阶段 A 形状；重新打开会由 materialization_key 隔离。
        let first_fp = editor_base_fingerprint(&first, &all_scan);
        let repeated_fp = editor_base_fingerprint(&first, &all_scan);
        let filtered_fp = editor_base_fingerprint(&first, &filtered_scan);
        let projected_fp = editor_base_fingerprint(&first, &projected_scan);

        assert!(first_fp.is_some());
        assert_eq!(first_fp, repeated_fp, "同一过滤投影 SQL 应命中同一基础表");
        assert_ne!(first_fp, filtered_fp, "WHERE 变化必须重建阶段 A");
        assert_ne!(first_fp, projected_fp, "字段投影变化必须重建阶段 A");

        // 采样量 / 模式 / 种子只影响阶段 B，不进入阶段 A 的 scan SQL。
        let local = SampleSource::on_duckdb("SELECT * FROM orders", "本地结果");
        assert_eq!(editor_base_fingerprint(&local, &all_scan), None);
    }
}