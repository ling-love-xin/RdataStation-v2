// 责任: 联邦源适配——把宿主的连接信息组装成「本次联邦挂什么、主源是谁、哪些没参与」，并把
//       挂载结果翻成结果区那行小字。
//
// 与引擎的分工（设计 §10.3，源 `ports/editor_exec/federation.rs`）：
//   - 本文件是**宿主侧组装**：读连接记录、生成别名、判主源、攒"没参与"的实话（引擎不读连接库）；
//   - 真正开会话（`ATTACH`、Secret、主源切换）仍在引擎 `analysis::kernel::open`，由 runtime 调
//     （services 不持会话、不做生命周期）；
//   - 别名与挂载态的判定复用引擎 `duckdb::federation::registry` 的纯函数，不另写一份
//     （`sanitize_alias` / `unique_alias` / `FederatedSource::new` / `MountState`）。
//
// 口径：
//   - 源清单 = 项目登记过的 ∪ 本文档绑定的连接（两源合一，2026-11-27 起没有"连接上的开关"）；
//   - 一条源组装失败**不拖垮整份清单**：跳过它、在 notes 里点名；
//   - 主源是**请求**不是结论：项目登记的主源优先；登记的那条不在清单里时保留原主源并说明，
//     不悄悄换（否则用户写的未限定名会落到他没选的库上）。

use engine::duckdb::accel::AccelKind;
use engine::duckdb::federation::registry::{
    unique_alias, FederatedSource, MountState, SessionSnapshot,
};

/// 组装用的源记录（宿主从连接库 / 运行态读来；`url` 已带凭据）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FedSourceRecord {
    pub conn_id: String,
    pub name: String,
    /// 项目登记里这条连接的别名；`None` = 没登记的会话级源（回退"连接名 sanitize"）
    pub alias: Option<String>,
    pub db_type: String,
    /// 运行时连接串（`FederatedSource::new` 认的那份）
    pub url: String,
}

impl FedSourceRecord {
    pub fn new(
        conn_id: impl Into<String>,
        name: impl Into<String>,
        db_type: impl Into<String>,
        url: impl Into<String>,
    ) -> Self {
        Self {
            conn_id: conn_id.into(),
            name: name.into(),
            alias: None,
            db_type: db_type.into(),
            url: url.into(),
        }
    }

    pub fn with_alias(mut self, alias: impl Into<String>) -> Self {
        self.alias = Some(alias.into());
        self
    }
}

/// 一次联邦组装的结论（源清单 + 主源请求 + 组装时的实话）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FederatedPlan {
    /// 本文档绑定的连接 id：只用来判主源与历史里的 conn_id，**不是会话身份**
    owner: String,
    /// 会话主人（文档 id）：两条文档绑同一连接时 owner 相同，会话必须各一条
    session_owner: String,
    sources: Vec<FederatedSource>,
    /// 请求的主源别名（`None` = 本文档的连接没参与，由引擎选第一个可用源）
    primary: Option<String>,
    /// 组装时的说明（跳过的连接 / 本文档连接未参与 / 只有一条源）
    notes: Vec<String>,
}

impl FederatedPlan {
    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn session_owner(&self) -> &str {
        &self.session_owner
    }

    pub fn sources(&self) -> &[FederatedSource] {
        &self.sources
    }

    pub fn primary(&self) -> Option<&str> {
        self.primary.as_deref()
    }

    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// 有几个源（只有一条源也照样联邦，数量不是区别）
    pub fn source_count(&self) -> usize {
        self.sources.len()
    }

    /// 主源那条的库类型（历史面板拼 `MYSQL·联邦` 用）；主源没参与时为 `None`
    pub fn primary_kind(&self) -> Option<AccelKind> {
        let primary = self.primary.as_deref()?;
        self.sources
            .iter()
            .find(|source| source.alias == primary)
            .map(|source| source.kind)
    }
}

/// 从源记录组装清单（**纯函数**：不碰连接库，便于逐条断言）
///
/// `doc_conn` = 本文档绑定的连接（判主源、判"本文档连接是否参与"）；
/// `session_owner` = 本文档 id（会话身份，与连接解耦）；
/// `notes` = 取记录时已攒下的实话，会一并带到结果区小字。
pub fn plan_from_records(
    records: &[FedSourceRecord],
    notes: &[String],
    doc_conn: &str,
    session_owner: &str,
) -> Result<FederatedPlan, String> {
    // 顺序不稳定（两张表合起来）：按连接 id 排序 → 同一份清单每次组装出同样的别名
    let mut ordered: Vec<&FedSourceRecord> = records.iter().collect();
    ordered.sort_by(|a, b| a.conn_id.cmp(&b.conn_id));

    let mut notes: Vec<String> = notes.to_vec();
    let mut taken: Vec<String> = Vec::new();
    let mut sources: Vec<FederatedSource> = Vec::new();
    let mut primary: Option<String> = None;
    let mut owner_seen = false;

    // 同一个 conn_id 只算一次（记录与运行态都出现时）
    let mut seen: Vec<&str> = Vec::new();
    for record in ordered {
        if record.conn_id == doc_conn {
            owner_seen = true;
        }
        if seen.contains(&record.conn_id.as_str()) {
            continue;
        }
        seen.push(&record.conn_id);
        if let Err(reason) = AccelKind::from_db_type(&record.db_type) {
            notes.push(format!("连接 {} 没参与：{reason}", record.name));
            continue;
        }
        // 别名优先取项目登记：面板、登记、SQL 三处同名，用户改别名后语句才跟得上
        let wanted = record
            .alias
            .as_deref()
            .map(engine::duckdb::federation::registry::sanitize_alias)
            .unwrap_or_else(|| engine::duckdb::federation::registry::sanitize_alias(&record.name));
        let alias = unique_alias(&wanted, &taken);
        taken.push(alias.clone());
        // 组装不出来的不阻断整份清单：一条连接缺件不该把其余源一起拖下水
        let source = match FederatedSource::new(&record.conn_id, &alias, &record.db_type, &record.url)
        {
            Ok(source) => source,
            Err(reason) => {
                notes.push(format!("连接 {} 没参与：{reason}", record.name));
                continue;
            }
        };
        if record.conn_id == doc_conn {
            primary = Some(alias);
        }
        sources.push(source);
    }

    if sources.is_empty() {
        return Err(
            "还没有可用作联邦源的连接：先绑定一条连接，或在项目里把它登记为分析源".to_string(),
        );
    }
    // 只有一个源也照样联邦：最常见的用法就是"把手上这条连接挂进 DuckDB 当主源，SQL 一字不改"
    if sources.len() == 1 {
        notes.push(format!(
            "只有一条源（{}）：联邦会话照跑，主源就是它",
            sources[0].alias
        ));
    }
    if !owner_seen {
        notes.push("本文档的连接没有作为联邦源参与（不在登记清单里）".to_string());
    } else if primary.is_none() {
        notes.push(format!(
            "本文档的连接（{doc_conn}）未能作为联邦源参与（见上一条说明）"
        ));
    }

    Ok(FederatedPlan {
        owner: doc_conn.to_string(),
        session_owner: session_owner.to_string(),
        sources,
        primary,
        notes,
    })
}

/// 把「项目登记的主源」应用到计划上（**纯函数**：三种情形逐条可断言）
///
/// - 没登记（`None` / 空串）：保持文档连接的派生结果；
/// - 登记的那条在本次清单里：主源改用它（用户设过就是设过，重启也一样）；
/// - 登记的那条不在：**保留原主源并留说明**——不能悄悄换成别的源。
pub fn apply_registered_primary(plan: &mut FederatedPlan, registered: Option<&str>) {
    let Some(alias) = registered.map(str::trim).filter(|alias| !alias.is_empty()) else {
        return;
    };
    if plan.sources.iter().any(|source| source.alias == alias) {
        if plan.primary.as_deref() != Some(alias) {
            plan.notes.push(format!("主源按项目登记：{alias}"));
            plan.primary = Some(alias.to_string());
        }
    } else {
        plan.notes.push(format!(
            "项目登记的主源 {alias} 不在本次清单里（没开直连 / 已卸 / 登记删了？），本次按文档连接解析"
        ));
    }
}

/// 结果区那行小字（联邦档专属）：挂了哪些源 + 写法提示 + 没挂上的原因
///
/// 传快照而不是会话：本层不持会话（生命周期在 runtime / 引擎）。快照是内存只读，
/// 渲染路径可以调。
pub fn federation_notice(plan: &FederatedPlan, snapshot: &SessionSnapshot) -> Option<String> {
    let ready: Vec<String> = snapshot
        .sources
        .iter()
        .filter(|entry| entry.is_ready())
        .map(|entry| entry.alias().to_string())
        .collect();
    // L2（凭据走 Secret，如 Oracle）的限定名是**两段**：`别名.表`（表挂在 main 上，三段会报错）
    let l2: Vec<String> = snapshot
        .sources
        .iter()
        .filter(|entry| entry.is_ready() && entry.source.kind.needs_secret())
        .map(|entry| entry.alias().to_string())
        .collect();

    let mut parts: Vec<String> = Vec::new();
    if !ready.is_empty() {
        parts.push(format!("联邦源 {}", ready.join("、")));
    }
    parts.push(match l2.is_empty() {
        true => "跨源请写 别名.schema.表".to_string(),
        false => format!(
            "跨源请写 别名.schema.表（{} 写两段：别名.表，不写 schema）",
            l2.join("、")
        ),
    });
    parts.extend(plan.notes.iter().cloned());
    for entry in &snapshot.sources {
        if let MountState::Failed(reason) = &entry.state {
            parts.push(format!("源 {} 未挂上：{reason}", entry.alias()));
        }
    }
    if let Some(note) = &snapshot.primary_note {
        parts.push(note.clone());
    }
    Some(parts.join(" · "))
}

/// 联邦档的失败原因：点得到源就点名源（错误归属）
///
/// 典型场景：写了 `mysql_src.…` 而它没挂上，DuckDB 只会说
/// “Catalog \"mysql_src\" does not exist”；把挂载失败的原因缀在后面，用户才知道去哪儿修。
///
/// 只认两种提法（引号里的 catalog 名 / `别名.` 限定引用）：纯子串匹配会在 `odbc` 里
/// 匹到别名 `db`——错误归属宁可少说也不能说错。
pub fn explain_federation_error(snapshot: &SessionSnapshot, error: String) -> String {
    for entry in &snapshot.sources {
        if let MountState::Failed(reason) = &entry.state {
            let quoted = format!("\"{}\"", entry.alias());
            let qualified = format!("{}.", entry.alias());
            if error.contains(&quoted) || error.contains(&qualified) {
                return format!("{error}（源 {} 未挂上：{reason}）", entry.alias());
            }
        }
    }
    error
}

/// 联邦执行要进历史的那几项（本层只算，不落库：落库由宿主/history 端口负责）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FederationHistory {
    /// 主源的库类型（历史面板拼 `MYSQL·联邦`）
    pub db_type: Option<String>,
    /// 本次真正挂上的源别名（用户重看历史要能对上是哪几个源）
    pub sources: Option<String>,
}

impl FederationHistory {
    pub fn capture(plan: &FederatedPlan, snapshot: &SessionSnapshot) -> Self {
        let ready: Vec<String> = snapshot
            .sources
            .iter()
            .filter(|entry| entry.is_ready())
            .map(|entry| entry.alias().to_string())
            .collect();
        Self {
            db_type: plan.primary_kind().map(|kind| kind.label().to_string()),
            sources: (!ready.is_empty()).then(|| ready.join(", ")),
        }
    }
}
