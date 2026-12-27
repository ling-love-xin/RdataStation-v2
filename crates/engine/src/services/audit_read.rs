//! 审计读取端点（C6c）：把三条审计通道读成同一形状的事件流。
//!
//! 三条通道写在**同一张表**（`app_logs`），但写入路径不同、`fields` 形状也不同：
//!
//! | target        | 写入路径                     | `fields` 形状        |
//! |---------------|------------------------------|----------------------|
//! | `audit.sql`   | `LogStore::flush_records` 直写 | JSON 对象 `{"k":"v"}` |
//! | `audit.conn`  | `LogStore::flush_records` 直写 | JSON 对象 `{"k":"v"}` |
//! | `tunnel_audit`| `tracing::info!` → `DatabaseLogLayer` | JSON 数组 `[["k","v"],…]` |
//!
//! 所以读取侧必须先按形状归一（[`fields_lookup`] 同时吃两种），否则隧道事件
//! 会解析成"没有 event 的记录"。这一条是实测事实，不是防御性猜测。
//!
//! 纯解析（[`parse_audit_record`]）与查询（[`load_audit`]）分离：
//! 前者可在无数据库的单测里断言口径，后者只做 `LogQuery` 拼装与 IO。

use rds_store::logging::record::{LogPage, LogQuery, LogRecord};

/// 级别类型对外转发：UI 要构造 `AuditQuery.level_min`，但它不依赖 store crate。
/// 转发的是**同一个类型**（不是另立一套），所以不存在两套级别定义漂移。
pub use rds_store::logging::record::LogLevel;

/// 审计分桶：一条通道 = 一个桶；`All` 是三条通道的合并视图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditBucket {
    /// 三条通道合并（排障时"一个连接发生了什么"要一次看全）
    All,
    /// 语句审计（放行 / 拦截 / 待确认）
    Sql,
    /// 连接生命周期（建 / 重连 / 关闭 / 重连耗尽）
    Connection,
    /// SSH 隧道与共享会话（建 / 复用 / 释放 / 回收）
    Tunnel,
    /// 插件动宿主能力（取凭据 / 读写插件存储 / 弹通知 / 开关隧道）
    ///
    /// 这一桶不是"审计给插件看"，而是"审计给用户看"：插件一旦通过
    /// `host.secret.resolve` 取走凭据，明文离开宿主就收不回来，用户至少要能在
    /// 审计面板里看到"谁在什么时候取走了哪一条"。此前这些 `plugin_*` 只进
    /// `app_logs`，任何界面都读不到。
    Plugin,
}

/// 插件通道的全部 target（一个桶对多条，这是本模块里唯一的例外）。
pub const PLUGIN_TARGETS: [&str; 5] = [
    "plugin_credential",
    "plugin_secret",
    "plugin_storage",
    "plugin_notify",
    "plugin_tunnel",
];

impl AuditBucket {
    /// 该桶对应的 `app_logs.target`（固定字符串，读取侧唯一入口）。
    ///
    /// `All` 的这个值是**前缀**，不匹配任何一条真实记录的 target；
    /// 真实过滤走 [`AuditBucket::targets`]（精确 `IN`，不用 LIKE 前缀）。
    pub fn target(&self) -> &'static str {
        match self {
            Self::All => "audit",
            Self::Sql => "audit.sql",
            Self::Connection => "audit.conn",
            Self::Tunnel => "tunnel_audit",
            // 插件桶的第一条通道（只是 Canonical 名，过滤仍走 `targets()`）
            Self::Plugin => PLUGIN_TARGETS[0],
        }
    }

    /// 精确过滤用的 target 列表（单通道一条，`All` / `Plugin` 多条）
    pub fn targets(&self) -> Vec<&'static str> {
        match self {
            Self::All => Self::all()
                .into_iter()
                .flat_map(|bucket| bucket.targets())
                .collect(),
            Self::Plugin => PLUGIN_TARGETS.to_vec(),
            concrete => vec![concrete.target()],
        }
    }

    /// 人读名（面板筛选项）。
    pub fn label(&self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Sql => "语句",
            Self::Connection => "连接",
            Self::Tunnel => "隧道",
            Self::Plugin => "插件",
        }
    }

    pub fn from_target(target: &str) -> Option<Self> {
        match target {
            "audit.sql" => Some(Self::Sql),
            "audit.conn" => Some(Self::Connection),
            "tunnel_audit" => Some(Self::Tunnel),
            t if PLUGIN_TARGETS.contains(&t) => Some(Self::Plugin),
            // `All` 的 `target()` 是前缀，不是记录上真出现过的 target：不许回映成 All
            _ => None,
        }
    }

    /// 具体通道（`All` 不在这里：它不是一条记录能有的 target）
    pub fn all() -> [Self; 4] {
        [Self::Sql, Self::Connection, Self::Tunnel, Self::Plugin]
    }
}

/// 归一后的一条审计事件（UI / 导出只看这个结构）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEventView {
    pub bucket: AuditBucket,
    pub timestamp: String,
    pub level: &'static str,
    /// 事件名：`denied` / `allowed` / `reopened` / `forward.reused` …
    pub event: String,
    /// 主体：连接 id、会话引用、转发标签（没有则为 None）。
    pub subject: Option<String>,
    /// **可定位的连接 id**（只有 `conn` / `connection` 字段算数）。
    ///
    /// 与 [`Self::subject`] 分开的理由：主体可能是会话引用（`sht://…`）或转发标签，
    /// 它们不在导航树里，拿去做"在导航中定位"必然失败。这里只收真正的连接 id。
    pub conn: Option<String>,
    /// 机器可读明细（隧道是 `detail=` 串，语句是 SQL 片段）。
    pub detail: String,
    /// 需要醒目提示（拦截 / 待确认 / 重连耗尽 / Warn 以上）。
    pub is_alert: bool,
}

/// 从 `fields` 里取一个键的值，**同时兼容两种形状**：
/// - JSON 对象：`{"conn":"P_x"}`
/// - JSON 数组（tracing 通道）：`[["conn","P_x"],["detail","…"]]`
pub fn fields_lookup(fields: Option<&str>, key: &str) -> Option<String> {
    let raw = fields?;
    let parsed: serde_json::Value = serde_json::from_str(raw).ok()?;
    match parsed {
        serde_json::Value::Object(map) => match map.get(key)? {
            serde_json::Value::String(s) => Some(s.clone()),
            other if other.is_null() => None,
            other => Some(other.to_string()),
        },
        serde_json::Value::Array(pairs) => pairs.iter().find_map(|pair| {
            let arr = pair.as_array()?;
            let k = arr.first()?.as_str()?;
            if k != key {
                return None;
            }
            let v = arr.get(1)?;
            match v {
                serde_json::Value::String(s) => Some(s.clone()),
                other if other.is_null() => None,
                other => Some(other.to_string()),
            }
        }),
        _ => None,
    }
}

/// 从 message 里抓 `event=<token>`（`audit.conn` 的 message 形如
/// `[P_x] event=reopened attempts=2 driver=…`）。
pub fn event_from_message(message: &str) -> Option<String> {
    let idx = message.find("event=")?;
    let tail = &message[idx + "event=".len()..];
    let token: String = tail
        .chars()
        .take_while(|c| !c.is_whitespace() && !matches!(c, ']' | '[' | ','))
        .collect();
    if token.is_empty() { None } else { Some(token) }
}

/// 抓 message 开头方括号里的第一段（`audit.sql` 的 `[denied] …`）。
pub fn bracket_head(message: &str) -> Option<String> {
    let rest = message.strip_prefix('[')?;
    let head = rest.split(']').next()?;
    let head = head.trim();
    if head.is_empty() {
        None
    } else {
        Some(head.to_string())
    }
}

/// 需要醒目的事件名（与 `AuditToggles` 的三档语义对齐：
/// 拦截 / 待确认属安全底线，重连耗尽属连接不可用）。
const ALERT_EVENTS: &[&str] = &["denied", "confirm_required", "connect_failed"];

/// 插件通道的明细：把"哪个引用 / 多大 / 哪个键 / 哪个方法"摊成 `k=v`。
///
/// 插件事件**没有** `detail` 字段（宿主刻意不拼字符串），只有结构化键；不摊开的话
/// 面板上只剩一句"插件通过 host.secret.resolve 取走凭据"，等于看不出取走了哪条。
fn plugin_detail(rec: &LogRecord) -> Option<String> {
    const KEYS: [&str; 7] = [
        "reference",
        "bytes",
        "namespace",
        "key",
        "method",
        "session_ref",
        "actions_dropped",
    ];
    let pairs: Vec<String> = KEYS
        .iter()
        .filter_map(|k| fields_lookup(rec.fields.as_deref(), k).map(|v| format!("{k}={v}")))
        .collect();
    (!pairs.is_empty()).then(|| pairs.join(" "))
}

/// 一条原始日志 → 审计事件。非审计 target 返回 None（不外泄别的日志）。
pub fn parse_audit_record(rec: &LogRecord) -> Option<AuditEventView> {
    let bucket = AuditBucket::from_target(&rec.target)?;

    let event = fields_lookup(rec.fields.as_deref(), "event")
        .or_else(|| event_from_message(&rec.message))
        .or_else(|| bracket_head(&rec.message))
        .unwrap_or_else(|| rec.target.clone());

    let subject = [
        "conn",
        "connection",
        "session_ref",
        "session",
        "label",
        // 插件通道的主体是插件 id（`plugin = %self.plugin_id`），不是连接
        "plugin",
    ]
    .iter()
    .find_map(|k| fields_lookup(rec.fields.as_deref(), k))
    .or_else(|| {
        // 直写通道把主体放在 message 的方括号头（`[P_conn] event=…`）；
        // 但语句通道的方括号头是 outcome，所以只在「头不是已知事件名」时采用。
        bracket_head(&rec.message).filter(|h| !h.eq_ignore_ascii_case(&event))
    });

    let detail = if bucket == AuditBucket::Plugin {
        plugin_detail(rec).unwrap_or_else(|| rec.message.clone())
    } else {
        fields_lookup(rec.fields.as_deref(), "detail")
            .or_else(|| fields_lookup(rec.fields.as_deref(), "sql"))
            .unwrap_or_else(|| rec.message.clone())
    };

    // 可定位连接：只认 `conn` / `connection` 两个字段（主体那串兜底的
    // `session_ref` / `label` 不在导航树里，拿去定位只会"点了没反应"）。
    let conn = ["conn", "connection"]
        .iter()
        .find_map(|k| fields_lookup(rec.fields.as_deref(), k))
        .filter(|c| !c.trim().is_empty());

    let is_alert = matches!(rec.level, LogLevel::Warn | LogLevel::Error)
        || ALERT_EVENTS.iter().any(|e| e.eq_ignore_ascii_case(&event));

    Some(AuditEventView {
        bucket,
        timestamp: rec.timestamp.clone(),
        level: rec.level.as_str(),
        event,
        subject,
        conn,
        detail,
        is_alert,
    })
}

/// 审计查询参数（比 `LogQuery` 少暴露一档：target 由 bucket 决定，调用方不能乱指）。
#[derive(Debug, Clone)]
pub struct AuditQuery {
    pub bucket: AuditBucket,
    pub page: u32,
    pub page_size: u32,
    pub keyword: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    /// 等级下限（`>= level_min`）；`None` = 不按等级过滤。
    ///
    /// 类型直接沿用 store 的 `LogLevel`：多一层自制枚举就多一处"两套级别定义"
    /// 的漂移面，而这个字段最终就是喂给 `LogQuery.level_min` 的。
    pub level_min: Option<LogLevel>,
}

impl AuditQuery {
    pub fn new(bucket: AuditBucket) -> Self {
        Self {
            bucket,
            page: 1,
            page_size: 50,
            keyword: None,
            since: None,
            until: None,
            level_min: None,
        }
    }

    /// 转成底层 `LogQuery`：target 必填且**只能是该桶的固定值**；
    /// 分页夹取到 `[1, 500]`（与 `LogStore::query_logs` 的 clamp 一致）。
    ///
    /// 单通道桶走 `target`，多通道桶（`All`、`Plugin`）走 `targets`——两处都是
    /// **精确匹配**，不许退化成 LIKE 前缀（前缀会把未来新增的同类 target 悄悄捞进来）。
    pub fn to_log_query(&self) -> LogQuery {
        let targets = self.bucket.targets();
        let single = targets.len() == 1;
        LogQuery {
            page: Some(self.page.max(1)),
            page_size: Some(self.page_size.clamp(1, 500)),
            level: None,
            level_min: self.level_min,
            target: single.then(|| self.bucket.target().to_string()),
            targets: (!single).then(|| targets.into_iter().map(str::to_string).collect()),
            keyword: self.keyword.clone().filter(|k| !k.trim().is_empty()),
            start: self.since.clone(),
            end: self.until.clone(),
        }
    }
}

/// 一页审计事件 + 分页信息（形状对齐 `LogPage`，但只留审计要的字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditPage {
    pub events: Vec<AuditEventView>,
    pub total: u32,
    pub page: u32,
    pub page_size: u32,
    pub total_pages: u32,
}

impl AuditPage {
    pub fn alerts(&self) -> impl Iterator<Item = &AuditEventView> {
        self.events.iter().filter(|e| e.is_alert)
    }
}

fn from_log_page(page: LogPage) -> AuditPage {
    AuditPage {
        events: page.records.iter().filter_map(parse_audit_record).collect(),
        total: page.total,
        page: page.page,
        page_size: page.page_size,
        total_pages: page.total_pages,
    }
}

/// 把"回看秒数"换成与落库**同源**的 UTC 串（`TIMESTAMP_FMT`）。
///
/// 为什么必须同源：库侧是 `timestamp >= ?` 的**字符串比较**，落库格式固定宽度
/// （`%Y-%m-%dT%H:%M:%S%.3fZ`），所以两边格式一致才比得对；换个格式就是静默错序。
/// 时钟只在这里取：UI 侧只表达"最近多久"，单测不跟墙上时钟赛跑。
pub fn since_ago(seconds: u64) -> String {
    let since = chrono::Utc::now() - chrono::Duration::seconds(seconds as i64);
    since
        .format(rds_store::logging::record::TIMESTAMP_FMT)
        .to_string()
}

/// 读一页审计事件。审计库未初始化 → Err（调用方显示"审计未启用"，
/// 不要静默返回空页，那和"确实没有事件"无法区分）。
pub async fn load_audit(query: &AuditQuery) -> Result<AuditPage, String> {
    let store = rds_store::logging::get_log_store().ok_or_else(|| "审计库未初始化".to_string())?;
    let page = store
        .query_logs(&query.to_log_query())
        .await
        .map_err(|e| format!("审计查询失败: {e}"))?;
    Ok(from_log_page(page))
}

/// 审计库的版本号：已成功落库的批次数（`LogStore::flush_count`）。
///
/// 为什么需要它：日志消费是"每 100 条或每 1 秒"批量提交，界面上刚发生的动作
/// 要最多 1 秒才进得了库。面板靠它判断"要不要重读"（而不是每帧盲查 SQLite）。
/// 未初始化 → `None`（调用方按"无从判断"处理，不得当成 0——那会永远认为"没变化"）。
pub fn version() -> Option<usize> {
    rds_store::logging::get_log_store().map(|store| store.flush_count())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(target: &str, level: LogLevel, message: &str, fields: Option<&str>) -> LogRecord {
        LogRecord {
            id: 0,
            timestamp: "2026-11-29T00:00:00+00:00".into(),
            level,
            target: target.into(),
            message: message.into(),
            fields: fields.map(|s| s.to_string()),
            file: None,
            line: None,
            session_id: "s".into(),
        }
    }

    #[test]
    fn bucket_targets_roundtrip_and_reject_foreign_targets() {
        for b in AuditBucket::all() {
            assert_eq!(AuditBucket::from_target(b.target()), Some(b));
        }
        assert_eq!(AuditBucket::from_target("app"), None);
        assert_eq!(AuditBucket::from_target("audit"), None);
        assert_eq!(AuditBucket::Sql.target(), "audit.sql");
        assert_eq!(AuditBucket::Connection.target(), "audit.conn");
        assert_eq!(AuditBucket::Tunnel.target(), "tunnel_audit");
        // 插件桶是一桶多通道：canonical 名只用来占位，五条通道都要能回映到这一桶
        for target in PLUGIN_TARGETS {
            assert_eq!(AuditBucket::from_target(target), Some(AuditBucket::Plugin));
        }
    }

    /// 插件通道真的进得了审计流：主体是插件 id、明细摊出引用与字节数。
    #[test]
    fn plugin_secret_resolution_is_readable_as_an_audit_event() {
        let r = rec(
            "plugin_secret",
            LogLevel::Info,
            "插件通过 host.secret.resolve 取走凭据（一次）",
            Some(r#"{"plugin":"com.example.ext","reference":"kss://auth/a1/password","bytes":4}"#),
        );
        let ev = parse_audit_record(&r).expect("plugin_secret 应当算审计事件");
        assert_eq!(ev.bucket, AuditBucket::Plugin);
        assert_eq!(ev.event, "plugin_secret", "没有 event 字段时以通道名为事件");
        assert_eq!(ev.subject.as_deref(), Some("com.example.ext"));
        assert_eq!(
            ev.detail, "reference=kss://auth/a1/password bytes=4",
            "面板要能看出取走了哪一条、多大"
        );
        assert!(!ev.is_alert, "解析到凭据本身不是拦截事件");
    }

    /// 「全部」与「插件」桶都走精确 target 列表（8 条 / 5 条），不许 LIKE 前缀。
    #[test]
    fn plugin_channels_use_exact_target_lists() {
        let all = AuditBucket::All;
        assert_eq!(
            all.targets(),
            vec![
                "audit.sql",
                "audit.conn",
                "tunnel_audit",
                "plugin_credential",
                "plugin_secret",
                "plugin_storage",
                "plugin_notify",
                "plugin_tunnel",
            ]
        );
        assert_eq!(AuditBucket::Plugin.targets(), PLUGIN_TARGETS.to_vec());
        let q = AuditQuery::new(AuditBucket::Plugin).to_log_query();
        assert_eq!(q.target, None, "插件桶不能用单 target（会只读到一条通道）");
        assert_eq!(q.targets.as_ref().map(Vec::len), Some(5));
        let single = AuditQuery::new(AuditBucket::Connection).to_log_query();
        assert_eq!(single.target.as_deref(), Some("audit.conn"));
        assert_eq!(single.targets, None);
    }

    #[test]
    fn fields_lookup_reads_object_shape() {
        // audit.sql / audit.conn 直写通道
        let f = r#"{"conn":"P_a","outcome":"denied","detail":null}"#;
        assert_eq!(fields_lookup(Some(f), "conn").as_deref(), Some("P_a"));
        assert_eq!(fields_lookup(Some(f), "outcome").as_deref(), Some("denied"));
        assert_eq!(fields_lookup(Some(f), "detail"), None, "null 视为缺省");
        assert_eq!(fields_lookup(Some(f), "missing"), None);
        assert_eq!(fields_lookup(None, "conn"), None);
    }

    #[test]
    fn fields_lookup_reads_array_shape_from_tracing() {
        // tunnel_audit 走 tracing → DatabaseLogLayer，fields 是 [[k,v],…]
        let f = r#"[["event","forward.reused"],["detail","conn=P_a session=sht://x remote=127.0.0.1:5432 port=51234 holders=2"]]"#;
        assert_eq!(
            fields_lookup(Some(f), "event").as_deref(),
            Some("forward.reused")
        );
        assert!(
            fields_lookup(Some(f), "detail")
                .unwrap()
                .contains("holders=2")
        );
        assert_eq!(
            fields_lookup(Some(f), "event"),
            fields_lookup(Some(f), "event")
        );
    }

    #[test]
    fn event_and_subject_are_extracted_from_both_messages() {
        assert_eq!(
            event_from_message("[P_x] event=reopened attempts=2 driver=d").as_deref(),
            Some("reopened")
        );
        assert_eq!(event_from_message("[P_x] 没有事件").as_deref(), None);
        assert_eq!(
            bracket_head("[denied] env=prod SELECT 1").as_deref(),
            Some("denied")
        );
        assert_eq!(bracket_head("没有方括号").as_deref(), None);
    }

    #[test]
    fn parses_statement_audit_with_alert_flag() {
        let r = rec(
            "audit.sql",
            LogLevel::Warn,
            "[denied] env=prod DELETE FROM t",
            Some(r#"{"conn":"P_a","environment":"prod","outcome":"denied","detail":"策略禁止"}"#),
        );
        let v = parse_audit_record(&r).expect("audit.sql 应可解析");
        assert_eq!(v.bucket, AuditBucket::Sql);
        assert_eq!(v.event, "denied");
        assert_eq!(v.subject.as_deref(), Some("P_a"));
        assert_eq!(v.detail, "策略禁止");
        assert!(v.is_alert);
        assert_eq!(v.level, "WARN");
    }

    #[test]
    fn parses_connection_audit_without_treating_subject_as_event() {
        let r = rec(
            "audit.conn",
            LogLevel::Info,
            "[P_conn] event=reopened attempts=2 driver=postgres_native",
            Some(r#"{"conn":"P_conn","event":"reopened","attempts":2,"driver":"postgres_native"}"#),
        );
        let v = parse_audit_record(&r).expect("audit.conn 应可解析");
        assert_eq!(v.bucket, AuditBucket::Connection);
        assert_eq!(v.event, "reopened");
        assert_eq!(v.subject.as_deref(), Some("P_conn"));
        assert!(!v.is_alert, "重连成功不是告警");
    }

    #[test]
    fn parses_tunnel_audit_from_array_fields() {
        let r = rec(
            "tunnel_audit",
            LogLevel::Info,
            "隧道审计",
            Some(
                r#"[["event","forward.created"],["detail","conn=P_a session=sht://x remote=db:5432 port=51234"]]"#,
            ),
        );
        let v = parse_audit_record(&r).expect("tunnel_audit 应可解析");
        assert_eq!(v.bucket, AuditBucket::Tunnel);
        assert_eq!(v.event, "forward.created");
        assert!(v.detail.contains("session=sht://x"));
        assert!(!v.is_alert);
    }

    /// `subject` 与 `conn` 分开：主体可能是会话引用 / 转发标签，它们不在导航树里，
    /// 拿去做「在导航中定位」只会"点了没反应"。可定位判据只认 `conn` / `connection` 字段。
    #[test]
    fn locatable_conn_comes_only_from_the_conn_field() {
        // 语句审计：fields 里有结构化 conn → 可定位
        let stmt = rec(
            "audit.sql",
            LogLevel::Warn,
            "[denied] SELECT 1",
            Some(r#"{"conn":"P_a","outcome":"denied"}"#),
        );
        assert_eq!(
            parse_audit_record(&stmt).unwrap().conn.as_deref(),
            Some("P_a")
        );

        // 隧道事件：只有会话引用，没有结构化 conn → 主体能显示，但不可定位
        let tunnel = rec(
            "tunnel_audit",
            LogLevel::Info,
            "隧道审计",
            Some(r#"[["event","forward.released"],["session_ref","sht://x"]]"#),
        );
        let v = parse_audit_record(&tunnel).unwrap();
        assert_eq!(v.subject.as_deref(), Some("sht://x"), "主体仍要显示出来");
        assert_eq!(v.conn, None, "会话引用不是连接 id，不能拿去定位");

        // 只有可读标签的连接事件：同样不可定位
        let label = rec(
            "audit.conn",
            LogLevel::Info,
            "[报表连接] event=closed",
            Some(r#"{"label":"报表连接"}"#),
        );
        assert_eq!(parse_audit_record(&label).unwrap().conn, None);

        // 空白 conn 视同缺失（空白连接 id 定位必然失败）
        let blank = rec(
            "audit.sql",
            LogLevel::Info,
            "[allowed] SELECT 1",
            Some(r#"{"conn":"  ","outcome":"allowed"}"#),
        );
        assert_eq!(parse_audit_record(&blank).unwrap().conn, None);
    }

    #[test]
    fn foreign_target_is_not_an_audit_event() {
        let r = rec("rds_engine", LogLevel::Error, "boom", None);
        assert!(parse_audit_record(&r).is_none());
    }

    #[test]
    fn log_query_is_pinned_to_the_bucket_target() {
        let mut q = AuditQuery::new(AuditBucket::Tunnel);
        q.page = 0;
        q.page_size = 9999;
        q.keyword = Some("   ".into());
        let lq = q.to_log_query();
        assert_eq!(lq.target.as_deref(), Some("tunnel_audit"));
        assert_eq!(lq.page, Some(1));
        assert_eq!(lq.page_size, Some(500));
        assert_eq!(lq.keyword, None, "空白关键词不参与过滤");

        let mut q2 = AuditQuery::new(AuditBucket::Connection);
        q2.keyword = Some("reopened".into());
        let lq2 = q2.to_log_query();
        assert_eq!(lq2.target.as_deref(), Some("audit.conn"));
        assert_eq!(lq2.keyword.as_deref(), Some("reopened"));
    }

    #[test]
    fn page_collects_alerts_only_for_the_flag() {
        let page = from_log_page(LogPage {
            records: vec![
                rec(
                    "audit.sql",
                    LogLevel::Warn,
                    "[denied] SELECT 1",
                    Some(r#"{"conn":"a","outcome":"denied"}"#),
                ),
                rec(
                    "audit.sql",
                    LogLevel::Info,
                    "[allowed] SELECT 2",
                    Some(r#"{"conn":"a","outcome":"allowed"}"#),
                ),
            ],
            total: 2,
            page: 1,
            page_size: 50,
            total_pages: 1,
        });
        assert_eq!(page.events.len(), 2);
        assert_eq!(page.alerts().count(), 1);
        assert_eq!(page.alerts().next().unwrap().event, "denied");
    }

    #[test]
    fn all_bucket_lists_every_exact_channel_and_never_uses_a_prefix() {
        let all = AuditBucket::All;
        assert_eq!(all.label(), "全部");
        assert_eq!(
            all.targets(),
            vec![
                "audit.sql",
                "audit.conn",
                "tunnel_audit",
                "plugin_credential",
                "plugin_secret",
                "plugin_storage",
                "plugin_notify",
                "plugin_tunnel",
            ],
            "合并视图要精确列出全部通道（插件五条也在其中）"
        );
        // `All.target()` 是前缀，没有任何记录真的叫这个：不许从 target 回映出 All
        assert_eq!(AuditBucket::from_target(all.target()), None);

        let query = AuditQuery::new(AuditBucket::All).to_log_query();
        assert_eq!(query.target, None, "全部不许退化成 target LIKE 前缀");
        assert_eq!(query.targets.as_ref().map(Vec::len), Some(8));

        let single = AuditQuery::new(AuditBucket::Sql).to_log_query();
        assert_eq!(single.target.as_deref(), Some("audit.sql"));
        assert_eq!(single.targets, None);
    }

    /// 等级下限直通库侧（不在引擎里另立级别枚举），默认不过滤
    #[test]
    fn level_floor_is_forwarded_verbatim_and_defaults_to_no_filter() {
        let plain = AuditQuery::new(AuditBucket::All).to_log_query();
        assert_eq!(plain.level_min, None, "默认不按等级过滤");
        assert_eq!(plain.level, None, "精确点默认也不给");

        let mut q = AuditQuery::new(AuditBucket::All);
        q.level_min = Some(LogLevel::Warn);
        let query = q.to_log_query();
        assert_eq!(query.level_min, Some(LogLevel::Warn));
        assert_eq!(
            query.level, None,
            "下限不许被当成精确点下传（那会把 ERROR 排除）"
        );
        // 下限与「全部」的精确 IN 可以共存：两者是不同维度
        assert_eq!(query.targets.as_ref().map(Vec::len), Some(8));
        assert_eq!(LogLevel::Warn.at_least().len(), 2, "WARN 及其上 = 2 档");
        assert_eq!(LogLevel::Info.at_least().len(), 3);
        assert_eq!(LogLevel::Error.at_least().len(), 1, "最重的档位不再往上扩");
    }

    /// 时间窗串必须与落库同格式：固定宽度、UTC、`Z` 结尾，且**新旧可比**
    /// （库侧就是 `timestamp >= ?` 的字符串比较，格式不一致等于静默错序）。
    #[test]
    fn since_ago_matches_the_stored_timestamp_shape_and_orders_lexicographically() {
        let hour = since_ago(3_600);
        let week = since_ago(7 * 86_400);
        for stamp in [&hour, &week] {
            assert_eq!(stamp.len(), 24, "固定宽度才可比：{stamp}");
            assert!(stamp.ends_with('Z'), "UTC 口径要带 Z：{stamp}");
            assert!(
                chrono::NaiveDateTime::parse_from_str(
                    stamp,
                    rds_store::logging::record::TIMESTAMP_FMT
                )
                .is_ok(),
                "必须能被落库格式解析：{stamp}"
            );
        }
        assert!(
            week < hour,
            "更早的时间戳在字符串序上更小：{week} vs {hour}"
        );
    }

    /// 审计库没接线（单测进程就是这种状态）→ 版本无从判断，必须是 `None`
    /// 而不是 `Some(0)`：`Some(0)` 会让面板永远认为"没变化"，新事件永远不出现。
    #[test]
    fn version_is_unknown_when_the_audit_store_is_not_initialised() {
        assert!(
            version().is_none(),
            "未接线的审计库不能冒充「已有 0 批落库」"
        );
    }
}
