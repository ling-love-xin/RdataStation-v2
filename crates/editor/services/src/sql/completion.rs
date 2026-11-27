// 责任: 补全数据源的缓存层——按连接保存目录快照，带 TTL / 代际丢弃 / 载入去重 / 联邦源合并 / 模板片段。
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

use super::metadata::{Catalog, TableMeta};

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
    pub fn commit(&mut self, conn_id: &str, generation: u64, catalog: Catalog, now_ms: i64) -> Commit {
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
pub fn merge_mounted(target: &mut Catalog, mounted: &MountedSource, source: Option<&Catalog>) -> bool {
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
        target.objects.push(TableMeta::new(None, format!("{alias}.{tail}")));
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
