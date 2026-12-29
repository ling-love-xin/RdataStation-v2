// 责任: 补全的两半——① 数据源的缓存层（按连接保存目录快照，带 TTL / 代际丢弃 / 载入去重 /
//       联邦源合并 / 模板片段）；② 上下文判定与候选挑选（纯函数，`request_at` / `candidates`，
//       移植自旧栈 B9 `crates/editor/src/language/completion.rs`）。
//
// 不拆理由: 缓存与候选共用同一份目录类型（`Catalog` / `ColumnMeta`），候选的判据（限定名、子句
// 关键字）与缓存键（连接句柄 → 目录）在同一条问句里对读；拆开会把 `Catalog` 的三个消费口
// （`columns_of` / 全量列 / schema 前缀）散到两处，改一处必漏一处。等目录层另立 crate 时一起搬。
//
// 为什么不在编辑路径做 I/O（这是本文件唯一的口径）：
// - 补全在每次按键时被问一次，答案必须**同步 + 内存**；真正的拉取（连库、读导航缓存）由宿主在后台跑，
//   跑完通过 `commit` 写回来。没载好就返回 `Missing`——**宁可这次不补，也不给陈旧候选、不在按键里连库**。
//
// TTL 语义（沿用旧实现 #53，对齐引擎 `MetadataCache` 的 5 分钟）：
// - 过期 = 未命中：`lookup` 返回 `Expired`（不再交付旧目录），调用方随即 `begin_load` 重载；
// - 已过期但重载还没回来的这段时间，界面看到的是"暂无元数据"，而不是 5 分钟前的表清单。
//
// 代际（generation）为什么必要：重载与 DDL 后的失效可能交错，写回时发现"已有更高代"
// 就丢弃本次结果，否则旧快照会覆盖新快照。
//
// 联邦源为什么在这里合并：补全要能看见 `别名.表`（跨源查询写法），而别名与两段/三段名口径
// 只在引擎登记里有（`MountedSource`）；services 只做拼装，不建会话。

use std::collections::BTreeMap;

use engine::duckdb::federation::registry::MountedSource;
use rds_sql::MANUAL;

use super::metadata::{Catalog, ColumnMeta, TableMeta};

/// 默认缓存 TTL（毫秒）：5 分钟
pub const CACHE_TTL_MS: i64 = 300_000;

/// 一次查询的结果（借用快照，不克隆整份目录）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup<'a> {
    /// 新鲜：可直接交付
    Fresh(&'a Catalog),
    /// 有快照但已过期：当作未命中，安排重载
    Expired,
    /// 从没载过（或已失效）
    Missing,
}

impl Lookup<'_> {
    pub fn catalog(&self) -> Option<&Catalog> {
        match self {
            Lookup::Fresh(catalog) => Some(catalog),
            _ => None,
        }
    }

    pub fn needs_load(&self) -> bool {
        !matches!(self, Lookup::Fresh(_))
    }
}

/// 写回结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Commit {
    /// 已采纳（条目现在的代际就是本次的）
    Accepted,
    /// 期间被失效 / 被更高代重载过：丢弃本次结果
    Superseded,
}

#[derive(Debug, Clone)]
struct CacheEntry {
    generation: u64,
    loaded_at_ms: i64,
    catalog: Catalog,
}

/// 补全目录缓存（单线程持有即可；跨线程时由宿主加锁）
#[derive(Debug)]
pub struct CatalogCache {
    entries: BTreeMap<String, CacheEntry>,
    /// 正在载的连接 → 该次载入的代际（同一连接同时只载一次）
    in_flight: BTreeMap<String, u64>,
    seq: u64,
    ttl_ms: i64,
}

impl Default for CatalogCache {
    fn default() -> Self {
        Self::new()
    }
}

impl CatalogCache {
    pub fn new() -> Self {
        Self::with_ttl(CACHE_TTL_MS)
    }

    pub fn with_ttl(ttl_ms: i64) -> Self {
        Self {
            entries: BTreeMap::new(),
            in_flight: BTreeMap::new(),
            seq: 0,
            ttl_ms,
        }
    }

    pub fn ttl_ms(&self) -> i64 {
        self.ttl_ms
    }

    /// 查一次（`now_ms` 由调用方注入，测试才能钉住 TTL 边界）
    pub fn lookup(&self, conn_id: &str, now_ms: i64) -> Lookup<'_> {
        match self.entries.get(conn_id) {
            Some(entry) if self.fresh(entry, now_ms) => Lookup::Fresh(&entry.catalog),
            Some(_) => Lookup::Expired,
            None => Lookup::Missing,
        }
    }

    fn fresh(&self, entry: &CacheEntry, now_ms: i64) -> bool {
        now_ms.saturating_sub(entry.loaded_at_ms) <= self.ttl_ms
    }

    /// 某连接当前快照来自哪一代（`None` = 没有条目）
    ///
    /// 调用方拿它判断"我手里这份目录和缓存里的是不是同一次载入"：代际不同就不必重复
    /// 写回 / 重复刷新菜单，代际相同才说明两边看到的是同一份数据。
    pub fn generation_of(&self, conn_id: &str) -> Option<u64> {
        self.entries.get(conn_id).map(|entry| entry.generation)
    }

    /// 申请一次载入：返回本次代际；`None` = 不必载（新鲜，或同一连接已在载）
    pub fn begin_load(&mut self, conn_id: &str, now_ms: i64) -> Option<u64> {
        if matches!(self.lookup(conn_id, now_ms), Lookup::Fresh(_)) {
            return None;
        }
        if self.in_flight.contains_key(conn_id) {
            return None;
        }
        self.seq += 1;
        self.in_flight.insert(conn_id.to_string(), self.seq);
        Some(self.seq)
    }

    /// 写回一次载入结果（代际不符即丢弃）
    pub fn commit(
        &mut self,
        conn_id: &str,
        generation: u64,
        catalog: Catalog,
        now_ms: i64,
    ) -> Commit {
        match self.in_flight.get(conn_id) {
            Some(current) if *current == generation => {
                self.in_flight.remove(conn_id);
                self.entries.insert(
                    conn_id.to_string(),
                    CacheEntry {
                        generation,
                        loaded_at_ms: now_ms,
                        catalog,
                    },
                );
                Commit::Accepted
            }
            _ => Commit::Superseded,
        }
    }

    /// 载入失败：清掉在途标记，让下一次按键可以重试（不写任何快照）
    pub fn abort(&mut self, conn_id: &str, generation: u64) -> bool {
        match self.in_flight.get(conn_id) {
            Some(current) if *current == generation => {
                self.in_flight.remove(conn_id);
                true
            }
            _ => false,
        }
    }

    /// 失效（DDL 后 / 连接重建）：连同在途标记一起清，旧结果即使回来也会被判 `Superseded`
    pub fn invalidate(&mut self, conn_id: &str) {
        self.entries.remove(conn_id);
        self.in_flight.remove(conn_id);
    }

    /// 预热：对每个连接尝试开一次载入，返回真正开起来的 (连接, 代际)
    pub fn prewarm(&mut self, conn_ids: &[String], now_ms: i64) -> Vec<(String, u64)> {
        let mut started = Vec::new();
        for conn_id in conn_ids {
            if let Some(generation) = self.begin_load(conn_id, now_ms) {
                started.push((conn_id.clone(), generation));
            }
        }
        started
    }

    pub fn in_flight(&self) -> usize {
        self.in_flight.len()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 快照的载入时刻（诊断 / 界面上"5 分钟前"这类文案用）
    pub fn loaded_at_ms(&self, conn_id: &str) -> Option<i64> {
        self.entries.get(conn_id).map(|entry| entry.loaded_at_ms)
    }
}

/// 把一个附加源的目录并进目标目录：对象加 `别名.` 前缀，列键同样加前缀
///
/// 两段还是三段由源的 `kind` 决定（Oracle 这类 L2 的表挂在 `main` 下，只能两段）：
/// `needs_secret()` 为真时取对象名的**最后一段**，否则保留原限定名。
///
/// 返回是否并入（源目录还没载好 → 不并，`false`——不拿半份数据冒充全量）。
pub fn merge_mounted(
    target: &mut Catalog,
    mounted: &MountedSource,
    source: Option<&Catalog>,
) -> bool {
    let Some(source) = source else {
        return false;
    };
    let alias = mounted.alias();
    let two_part = mounted.source.kind.needs_secret();

    for object in &source.objects {
        let tail = if two_part {
            object
                .qualified()
                .rsplit('.')
                .next()
                .unwrap_or(&object.name)
                .to_string()
        } else {
            object.qualified()
        };
        target
            .objects
            .push(TableMeta::new(None, format!("{alias}.{tail}")));
    }
    for (key, columns) in &source.columns {
        target
            .columns
            .insert(format!("{alias}.{key}"), columns.clone());
    }
    target.truncated |= source.truncated;
    true
}

/// 一条模板片段（补全菜单里的"插入模板"；`{table}` 占位符由编辑层选中）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateSnippet {
    pub id: String,
    pub name: String,
    pub content: String,
    pub description: Option<String>,
}

/// 模板集合：启动时一次性预载（菜单弹出时只读内存）
#[derive(Debug, Default, Clone)]
pub struct TemplateSet {
    items: Vec<TemplateSnippet>,
}

impl TemplateSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// 整体替换（宿主从模板库重读后调用）
    pub fn replace(&mut self, items: Vec<TemplateSnippet>) {
        self.items = items;
    }

    pub fn all(&self) -> &[TemplateSnippet] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }
}

// ─────────────────────────── 候选与上下文（纯函数） ───────────────────────────
//
// 这一段是 M7 刀 A 的语义核心：**光标处要补什么**（[`request_at`]）+ **在目录里挑哪些**
// （[`candidates`]）。移植自旧栈 `crates/editor/src/language/completion.rs`（B9，M6-3 随旧
// crate 整删）——同一套判据、同一套排序，没有新发明：
// - 前缀匹配 + 大小写不敏感就够；不做模糊匹配、不做语义分析（解析器那套留给格式化/诊断）；
// - 认不出上下文就退 [`Request::Any`]，不猜"你想写什么"；
// - 交叉源限定名（`别名.表`）由 [`merge_mounted`] 并进目录时已带前缀，这里只按段匹配。

/// 候选类别（决定图标与排序权重：列最常用，排最前）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CandidateKind {
    Column,
    Table,
    Function,
    Keyword,
}

impl CandidateKind {
    /// 人话（候选行右侧说明的另一层）
    pub fn label(self) -> &'static str {
        match self {
            Self::Column => "列",
            Self::Table => "表",
            Self::Function => "函数",
            Self::Keyword => "关键字",
        }
    }
}

/// 一条补全候选
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// 真正补进文本的东西（表的限定名 / 列名 / 函数名 / 关键字）
    pub label: String,
    pub kind: CandidateKind,
    /// 列表右侧说明（列类型 / 函数中文说明）；没有就不摆
    pub detail: Option<String>,
}

impl Candidate {
    pub fn new(label: impl Into<String>, kind: CandidateKind) -> Self {
        Self {
            label: label.into(),
            kind,
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        if !detail.is_empty() {
            self.detail = Some(detail);
        }
        self
    }
}

/// 光标处要补什么
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// 表 / 视图位（`FROM` / `JOIN` / `INTO` / `UPDATE` / `TABLE` 之后）
    Object { prefix: String },
    /// 列位（`SELECT` / `WHERE` / `ON` / `SET` / `BY` / `HAVING` 之后）
    Column { prefix: String },
    /// `限定名.` 之后：`o.` → 那张表的列；`别名.` → 交叉源的 schema / 表
    Qualified { qualifier: String, prefix: String },
    /// 认不出上下文（句首、运算符之后…）：关键字 + 全量候选
    Any { prefix: String },
}

impl Request {
    /// 已经敲出来的那一段（比较与高亮都用它）
    pub fn prefix(&self) -> &str {
        match self {
            Self::Object { prefix }
            | Self::Column { prefix }
            | Self::Qualified { prefix, .. }
            | Self::Any { prefix } => prefix,
        }
    }
}

/// `FROM` 这类**后面跟表**的关键字（只看紧邻的那些词）
const OBJECT_KEYWORDS: [&str; 10] = [
    "from", "join", "into", "update", "table", "truncate", "describe", "desc", "use", "analyze",
];

/// `SELECT` 这类**后面跟列 / 表达式**的关键字
const COLUMN_KEYWORDS: [&str; 12] = [
    "select",
    "where",
    "on",
    "and",
    "or",
    "set",
    "by",
    "having",
    "using",
    "returning",
    "case",
    "when",
];

/// 常用关键字（`Any` 与句首用；短语按最常用的几条给）
///
/// 与旧栈 B9 的 48 条同一份——**不按方言分支**：方言差异是转译（`sql.translate`）的活，
/// 候选层给多了是噪音，给少了才是障碍。
pub const KEYWORDS: [&str; 48] = [
    "SELECT",
    "FROM",
    "WHERE",
    "GROUP BY",
    "ORDER BY",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "JOIN",
    "LEFT JOIN",
    "INNER JOIN",
    "RIGHT JOIN",
    "FULL JOIN",
    "CROSS JOIN",
    "ON",
    "AS",
    "AND",
    "OR",
    "NOT",
    "IN",
    "EXISTS",
    "BETWEEN",
    "LIKE",
    "IS NULL",
    "IS NOT NULL",
    "DISTINCT",
    "INSERT INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE FROM",
    "CREATE TABLE",
    "CREATE VIEW",
    "CREATE INDEX",
    "DROP TABLE",
    "ALTER TABLE",
    "TRUNCATE TABLE",
    "WITH",
    "UNION",
    "UNION ALL",
    "EXPLAIN",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
];

/// 光标前那段标识符的起点（手动触发 `Ctrl+Space` 的替换范围）
///
/// 只吃标识符字符（**不含 `.`**）：`public.ord` 上按快捷键该补的是 `ord`，
/// 替换掉 `ord` 而留住 `public.`。光标前不是标识符就给光标本身。
pub fn word_start(text: &str, offset: usize) -> usize {
    let offset = clamp_to_char_boundary(text, offset);
    let mut start = offset;
    while start > 0 {
        // `start > 0` 保证前半段非空，但取不到就停（不 panic：门禁 ⑤ 禁生产 expect）
        let Some(ch) = text[..start].chars().next_back() else {
            break;
        };
        if is_word_char(ch) {
            start -= ch.len_utf8();
        } else {
            break;
        }
    }
    start
}

/// 光标处要补什么（**纯函数**：只看 `text[..offset]`）
///
/// `offset` 是字节偏移（与内核一致）；越界或不在字符边界时就地钳制（不 panic）。
pub fn request_at(text: &str, offset: usize) -> Request {
    let before = &text[..clamp_to_char_boundary(text, offset)];

    // ① 正在敲的那个词（带引号的标识符把引号也吃进来，但标签不带引号）
    let start = word_start(before, before.len());
    let prefix = before[start..].trim_matches('"').to_string();

    // ② `限定名.` 之后？（带引号的限定名也认得）
    if let Some(dot) = before[..start].strip_suffix('.') {
        let trimmed_end = dot.trim_end_matches(['"', '`']).len();
        let qualifier_start = dot[..trimmed_end]
            .char_indices()
            .rev()
            .find(|(_, ch)| !is_word_char(*ch) && *ch != '"' && *ch != '`')
            .map(|(ix, ch)| ix + ch.len_utf8())
            .unwrap_or(0);
        let qualifier = dot[qualifier_start..trimmed_end]
            .trim_matches(['"', '`'])
            .to_string();
        if !qualifier.is_empty() {
            return Request::Qualified { qualifier, prefix };
        }
    }

    // ③ 往前找**最近的子句关键字**：`select id, nam` 里紧邻的是 `id`，但那明明是列位，
    //    所以沿分号切出当前语句，从后往前找第一个认识的子句关键字（最多看 12 个词）
    let head = before[..start].trim_end();
    let statement = head.rsplit(';').next().unwrap_or(head);
    let mut seen = 0usize;
    for word in statement
        .split(|ch: char| !is_word_char(ch))
        .filter(|word| !word.is_empty())
        .rev()
    {
        seen += 1;
        if seen > 12 {
            break;
        }
        let word = word.to_ascii_lowercase();
        if OBJECT_KEYWORDS.contains(&word.as_str()) {
            return Request::Object { prefix };
        }
        if COLUMN_KEYWORDS.contains(&word.as_str()) {
            return Request::Column { prefix };
        }
    }
    Request::Any { prefix }
}

/// 在目录里挑候选：前缀命中优先，其次包含命中；同类里按类别排；去重并截断到 `limit`
pub fn candidates(catalog: &Catalog, request: &Request, limit: usize) -> Vec<Candidate> {
    let prefix = request.prefix().to_ascii_lowercase();
    let mut out: Vec<(u8, Candidate)> = Vec::new();

    /// 前缀过滤 + 计分（前缀命中 = 0，包含命中 = 1，无前缀 = 2）；不命中的直接丢
    fn push(out: &mut Vec<(u8, Candidate)>, prefix: &str, candidate: Candidate, needle: &str) {
        let hay = needle.to_ascii_lowercase();
        let rank = if prefix.is_empty() {
            2
        } else if hay.starts_with(prefix) {
            0
        } else if hay.contains(prefix) {
            1
        } else {
            return;
        };
        out.push((rank, candidate));
    }

    let all_columns = |out: &mut Vec<(u8, Candidate)>, prefix: &str| {
        for columns in catalog.columns.values() {
            for column in columns {
                push(out, prefix, column_candidate(column), &column.name);
            }
        }
    };

    match request {
        // `o.` → 那个限定名下的列（限定名匹配表的全名或最后一段）
        Request::Qualified { qualifier, .. } => {
            let qualifier = qualifier.to_ascii_lowercase();
            for object in &catalog.objects {
                let qualified = object.qualified();
                if !table_matches(&qualified, &qualifier) {
                    continue;
                }
                for column in catalog.columns_of(&qualified) {
                    push(&mut out, &prefix, column_candidate(column), &column.name);
                }
            }
            // `别名.` 之后也可能是 schema / 表（交叉源档的 `mysql_src.`）
            let head = format!("{qualifier}.");
            for object in &catalog.objects {
                let qualified = object.qualified();
                if qualified.to_ascii_lowercase().starts_with(&head) {
                    let tail = &qualified[head.len()..];
                    push(
                        &mut out,
                        &prefix,
                        Candidate::new(tail, CandidateKind::Table),
                        &qualified,
                    );
                }
            }
            // 限定名认不出来（大概率是表别名 `o.`，我们不解析 SQL）→ 给全部列。
            // 宁可多给（用户自己认），也不给一个错的子集。
            if out.is_empty() {
                all_columns(&mut out, &prefix);
            }
        }
        Request::Object { .. } => {
            for object in &catalog.objects {
                let qualified = object.qualified();
                push(
                    &mut out,
                    &prefix,
                    Candidate::new(qualified.clone(), CandidateKind::Table),
                    last_segment(&qualified),
                );
            }
        }
        Request::Column { .. } => {
            all_columns(&mut out, &prefix);
            for entry in MANUAL {
                push(
                    &mut out,
                    &prefix,
                    Candidate::new(entry.name, CandidateKind::Function).with_detail(entry.zh),
                    entry.name,
                );
            }
        }
        Request::Any { .. } => {
            for object in &catalog.objects {
                let qualified = object.qualified();
                push(
                    &mut out,
                    &prefix,
                    Candidate::new(qualified.clone(), CandidateKind::Table),
                    last_segment(&qualified),
                );
            }
            all_columns(&mut out, &prefix);
            for entry in MANUAL {
                push(
                    &mut out,
                    &prefix,
                    Candidate::new(entry.name, CandidateKind::Function).with_detail(entry.zh),
                    entry.name,
                );
            }
            for keyword in KEYWORDS {
                push(
                    &mut out,
                    &prefix,
                    Candidate::new(keyword, CandidateKind::Keyword),
                    keyword,
                );
            }
        }
    }

    // 前缀命中 → 类别（列 / 表 / 函数 / 关键字）→ 短的在前（**只在真有前缀时**：
    // `ord` 命中时 `orders` 比 `order_items` 更像用户要的；无前缀的全量列表按字典序更好找）
    // → 字典序；同标签只留一条（大小写不敏感）
    out.sort_by(|(rank_a, a), (rank_b, b)| {
        rank_a
            .cmp(rank_b)
            .then(a.kind.cmp(&b.kind))
            .then_with(|| {
                if *rank_a == 0 {
                    a.label.len().cmp(&b.label.len())
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| a.label.cmp(&b.label))
    });
    let mut seen: Vec<String> = Vec::new();
    let mut result: Vec<Candidate> = Vec::new();
    for (_, candidate) in out {
        let key = candidate.label.to_ascii_lowercase();
        if seen.iter().any(|label| label == &key) {
            continue;
        }
        seen.push(key);
        result.push(candidate);
        if result.len() >= limit {
            break;
        }
    }
    result
}

/// 列候选（带类型说明；空类型不摆一行空 detail）
fn column_candidate(column: &ColumnMeta) -> Candidate {
    Candidate::new(column.name.clone(), CandidateKind::Column).with_detail(column.type_name.clone())
}

/// 表的限定名与用户敲的限定名对不对得上（全名或最后一段）
fn table_matches(table: &str, qualifier: &str) -> bool {
    let table = table.to_ascii_lowercase();
    table == qualifier
        || last_segment(&table) == qualifier
        || table.ends_with(&format!(".{qualifier}"))
}

/// 限定名的最后一段（`schema.表` → `表`；`别名.schema.表` → `表`）
fn last_segment(qualified: &str) -> &str {
    qualified.rsplit('.').next().unwrap_or(qualified)
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

/// 把字节偏移钳到字符边界并在越界时就地回退
fn clamp_to_char_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

#[cfg(test)]
mod tests {
    // 安全模式：**不通配导入**
    use super::{
        CandidateKind, Catalog, ColumnMeta, Request, TableMeta, candidates, request_at, word_start,
    };

    /// 光标放在句尾
    fn at(sql: &str) -> Request {
        request_at(sql, sql.len())
    }

    fn catalog() -> Catalog {
        let mut catalog = Catalog::new();
        catalog
            .objects
            .push(TableMeta::new(Some("public"), "orders"));
        catalog
            .objects
            .push(TableMeta::new(Some("public"), "order_items"));
        catalog
            .objects
            .push(TableMeta::new(Some("public"), "customers"));
        catalog.columns.insert(
            "public.orders".to_string(),
            vec![
                ColumnMeta::new("id", "int8"),
                ColumnMeta::new("total", "numeric"),
            ],
        );
        catalog.columns.insert(
            "public.order_items".to_string(),
            vec![
                ColumnMeta::new("order_id", "int8"),
                ColumnMeta::new("sku", "text"),
            ],
        );
        catalog
    }

    #[test]
    fn the_context_says_what_is_being_completed() {
        assert_eq!(
            at("select * from ord"),
            Request::Object {
                prefix: "ord".to_string()
            }
        );
        assert_eq!(
            at("SELECT * FROM orders o JOIN cus"),
            Request::Object {
                prefix: "cus".to_string()
            }
        );
        assert_eq!(
            at("select id, nam"),
            Request::Column {
                prefix: "nam".to_string()
            }
        );
        assert_eq!(
            at("select * from t where sta"),
            Request::Column {
                prefix: "sta".to_string()
            }
        );
        // 限定名之后（带引号 / 不带都认）
        assert_eq!(
            at("select o."),
            Request::Qualified {
                qualifier: "o".to_string(),
                prefix: String::new()
            }
        );
        assert_eq!(
            at("select \"orders\".to"),
            Request::Qualified {
                qualifier: "orders".to_string(),
                prefix: "to".to_string()
            }
        );
        // 逗号 / 括号之后仍按最近的子句关键字判：`select a,(` 还在选择列表里 → 列位
        assert_eq!(
            at("select a,("),
            Request::Column {
                prefix: String::new()
            }
        );
        // 一句里没有认识的关键字 → 不猜
        assert_eq!(
            at("with x as ("),
            Request::Any {
                prefix: String::new()
            }
        );
        assert_eq!(
            at("sel"),
            Request::Any {
                prefix: "sel".to_string()
            }
        );
    }

    #[test]
    fn offsets_are_clamped_to_char_boundaries() {
        // 中文 SQL：偏移落在汉字中间时不能 panic（就地回退到上一个边界）
        let sql = "select 名称";
        let request = request_at(sql, sql.len() - 1);
        assert!(matches!(
            request,
            Request::Column { .. } | Request::Any { .. }
        ));
        let _ = request_at(sql, 9999);
    }

    #[test]
    fn word_start_only_eats_identifier_characters() {
        assert_eq!(word_start("select public.ord", 17), 14);
        assert_eq!(word_start("select ", 7), 7);
        assert_eq!(word_start("abc", 99), 0);
    }

    #[test]
    fn table_position_offers_tables_matched_by_last_segment() {
        let found = candidates(&catalog(), &at("select * from ord"), 10);
        assert_eq!(found[0].label, "public.orders");
        assert_eq!(found[0].kind, CandidateKind::Table);
        // 包含命中排在后面，但也在
        assert!(found.iter().any(|c| c.label == "public.order_items"));
        assert!(!found.iter().any(|c| c.label == "public.customers"));
    }

    #[test]
    fn column_position_never_offers_tables() {
        let found = candidates(&catalog(), &at("select tot"), 10);
        assert_eq!(found[0].label, "total");
        assert_eq!(found[0].detail.as_deref(), Some("numeric"));
        assert!(!found.iter().any(|c| c.kind == CandidateKind::Table));
        // 函数也在列位里（手册里的 COUNT 大小写不敏感命中）
        assert!(
            candidates(&catalog(), &at("select COU"), 20)
                .iter()
                .any(|c| c.kind == CandidateKind::Function)
        );
    }

    #[test]
    fn a_qualified_name_narrows_to_that_tables_columns() {
        // 写全名（最后一段也认）：只给那张表的列
        let found = candidates(
            &catalog(),
            &at("select * from public.orders where public.orders."),
            10,
        );
        let labels: Vec<&str> = found.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, vec!["id", "total"]);
        // 语句里的表别名（`o.`）不解析 SQL → 退全量列，不给错子集
        let fallback = candidates(&catalog(), &at("select * from orders o where o."), 10);
        assert!(fallback.iter().any(|c| c.label == "sku"));
        assert!(fallback.iter().all(|c| c.kind == CandidateKind::Column));
    }

    #[test]
    fn candidates_are_deduped_short_first_and_capped() {
        let mut catalog = catalog();
        // 两张表都有 `id`：同标签只留一条
        catalog.columns.insert(
            "public.customers".to_string(),
            vec![ColumnMeta::new("id", "int8")],
        );
        let found = candidates(&catalog, &at("select id"), 10);
        assert_eq!(found.iter().filter(|c| c.label == "id").count(), 1);
        // 上限截断
        assert_eq!(candidates(&catalog, &at("select "), 3).len(), 3);
        // 前缀命中比包含命中靠前
        let found = candidates(&catalog, &at("select order"), 10);
        assert_eq!(found[0].label, "order_id");
    }
}
