use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::RwLock;

use shared::error::CoreError;
use shared::models::QueryResult;

/// 查询缓存配置
#[derive(Debug, Clone)]
pub struct QueryCacheConfig {
    /// 最大缓存条目数
    pub max_entries: usize,
    /// 缓存默认过期时间
    pub default_ttl: Duration,
    /// 启用缓存统计
    pub enable_stats: bool,
}

impl Default for QueryCacheConfig {
    fn default() -> Self {
        Self {
            max_entries: 1000,
            default_ttl: Duration::from_secs(600),
            enable_stats: true,
        }
    }
}

/// 缓存条目
#[derive(Debug, Clone)]
#[allow(dead_code)]
struct CacheEntry {
    /// 归属连接。
    ///
    /// 缓存键是 `hash(conn_id + sql)`（见 `generate_key`），**无法从键反查归属**，
    /// 所以条目自带连接 ID —— 这是 [`QueryCache::clear_by_connection`] 能定向清理的前提。
    connection_id: Arc<str>,
    /// 查询结果
    result: QueryResult,
    /// 创建时间
    created_at: Instant,
    /// 过期时间
    expires_at: Instant,
    /// 访问次数
    access_count: usize,
}

impl CacheEntry {
    /// 创建新的缓存条目
    fn new(connection_id: &str, result: QueryResult, ttl: Duration) -> Self {
        let now = Instant::now();
        Self {
            connection_id: Arc::from(connection_id),
            result,
            created_at: now,
            expires_at: now + ttl,
            access_count: 0,
        }
    }
    /// 检查缓存是否过期
    fn is_expired(&self) -> bool {
        Instant::now() > self.expires_at
    }

    /// 增加访问次数
    fn increment_access(&mut self) {
        self.access_count += 1;
    }
}

/// schema 归一：`None` 与空白串同义（都表示「用连接默认 schema」）。
fn normalize_schema(schema: Option<&str>) -> Option<&str> {
    schema.map(str::trim).filter(|s| !s.is_empty())
}

/// 查询缓存
pub struct QueryCache {
    /// 缓存存储
    cache: RwLock<lru::LruCache<u64, CacheEntry>>,
    /// 配置
    config: QueryCacheConfig,
    /// 缓存统计
    stats: RwLock<QueryCacheStats>,
}

impl QueryCache {
    /// 创建新的查询缓存
    pub fn new(config: Option<QueryCacheConfig>) -> Self {
        let config = config.unwrap_or_default();
        let max_entries =
            std::num::NonZero::new(config.max_entries).unwrap_or(std::num::NonZero::<usize>::MIN);
        Self {
            cache: RwLock::new(lru::LruCache::new(max_entries)),
            config,
            stats: RwLock::new(QueryCacheStats::new()),
        }
    }

    /// 生成缓存键
    ///
    /// 键必须覆盖**所有影响结果集的执行上下文**，否则同一条 SQL 会跨上下文串数据：
    /// - `connection_id`：不同库不同数据；
    /// - `schema`：同一条连接 `SET search_path` / `USE db` 之后，未限定表名指向
    ///   另一套表 —— 不把 schema 计入键，切库后会命中切库前的结果（A6 修的就是这条）；
    /// - `sql`：语句本身。
    ///
    /// 事务态不进键：事务内的读一律**不许**走缓存（读的是未提交快照），由调用方把关。
    /// schema 归一：`None` 与空串视为同一件事（都表示「用连接默认」）；不做大小写折叠——
    /// 宁可少命中，不可错命中（PG 未加引号的标识符折叠小写、加引号的保留原样）。
    fn generate_key(connection_id: &str, schema: Option<&str>, sql: &str) -> u64 {
        let mut hasher = DefaultHasher::new();
        connection_id.hash(&mut hasher);
        normalize_schema(schema).hash(&mut hasher);
        sql.hash(&mut hasher);
        hasher.finish()
    }

    /// 获取缓存的查询结果（无 schema 上下文）
    ///
    /// 便捷入口：等价于 [`Self::get_scoped`] 传 `schema = None`。
    pub async fn get(&self, connection_id: &str, sql: &str) -> Option<QueryResult> {
        self.get_scoped(connection_id, None, sql).await
    }

    /// 获取缓存的查询结果（带 schema 上下文）
    pub async fn get_scoped(
        &self,
        connection_id: &str,
        schema: Option<&str>,
        sql: &str,
    ) -> Option<QueryResult> {
        let key = Self::generate_key(connection_id, schema, sql);
        let mut cache = self.cache.write().await;

        // 检查缓存是否存在且未过期
        if let Some(entry) = cache.get_mut(&key) {
            if !entry.is_expired() {
                // 增加访问次数
                entry.increment_access();

                // 更新统计信息
                if self.config.enable_stats {
                    let mut stats = self.stats.write().await;
                    stats.hits += 1;
                }

                return Some(entry.result.clone());
            } else {
                // 移除过期缓存
                cache.pop(&key);

                // 更新统计信息
                if self.config.enable_stats {
                    let mut stats = self.stats.write().await;
                    stats.expired += 1;
                }
            }
        } else {
            // 更新统计信息
            if self.config.enable_stats {
                let mut stats = self.stats.write().await;
                stats.misses += 1;
            }
        }

        None
    }

    /// 存储查询结果到缓存
    /// 存储查询结果到缓存（无 schema 上下文）
    pub async fn set(
        &self,
        connection_id: &str,
        sql: &str,
        result: QueryResult,
        ttl: Option<Duration>,
    ) -> Result<(), CoreError> {
        self.set_scoped(connection_id, None, sql, result, ttl)
            .await
    }

    /// 存储查询结果到缓存（带 schema 上下文）
    pub async fn set_scoped(
        &self,
        connection_id: &str,
        schema: Option<&str>,
        sql: &str,
        result: QueryResult,
        ttl: Option<Duration>,
    ) -> Result<(), CoreError> {
        // 只缓存成功的查询结果
        let key = Self::generate_key(connection_id, schema, sql);
        let ttl = ttl.unwrap_or(self.config.default_ttl);
        let entry = CacheEntry::new(connection_id, result, ttl);

        let mut cache = self.cache.write().await;
        cache.put(key, entry);

        // 更新统计信息
        if self.config.enable_stats {
            let mut stats = self.stats.write().await;
            stats.stored += 1;
        }

        Ok(())
    }

    /// 移除指定的缓存条目
    pub async fn remove(&self, connection_id: &str, sql: &str) -> Result<bool, CoreError> {
        let key = Self::generate_key(connection_id, None, sql);
        let mut cache = self.cache.write().await;

        if cache.pop(&key).is_some() {
            // 更新统计信息
            if self.config.enable_stats {
                let mut stats = self.stats.write().await;
                stats.removed += 1;
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// 清空所有缓存
    pub async fn clear(&self) -> Result<(), CoreError> {
        let mut cache = self.cache.write().await;
        let count = cache.len();
        cache.clear();

        // 更新统计信息
        if self.config.enable_stats {
            let mut stats = self.stats.write().await;
            stats.removed += count as u64;
        }

        Ok(())
    }

    /// 清空特定连接的所有缓存
    ///
    /// 历史上这个函数把全部条目原样拷进新 map（参数名 `_connection_id`），
    /// 结果 `removed` 恒为 0、一条都没清 —— 而调用链是活的
    /// （`ConnectionManager` 断开连接时调它），于是断连后旧连接的查询结果仍可被命中。
    pub async fn clear_by_connection(&self, connection_id: &str) -> Result<usize, CoreError> {
        let mut cache = self.cache.write().await;

        // 先收集待删键，再逐个 pop：避免“边遍历边改”的借用冲突。
        let keys: Vec<u64> = cache
            .iter()
            .filter(|(_, entry)| entry.connection_id.as_ref() == connection_id)
            .map(|(key, _)| *key)
            .collect();

        for key in &keys {
            cache.pop(key);
        }

        let removed = keys.len();

        // 更新统计信息
        if self.config.enable_stats && removed > 0 {
            let mut stats = self.stats.write().await;
            stats.removed += removed as u64;
        }

        Ok(removed)
    }

    /// 获取缓存统计信息
    pub async fn get_stats(&self) -> QueryCacheStats {
        self.stats.read().await.clone()
    }

    /// 获取缓存大小
    pub async fn size(&self) -> usize {
        self.cache.read().await.len()
    }

    /// 清理过期缓存
    pub async fn cleanup(&self) -> Result<usize, CoreError> {
        let mut cache = self.cache.write().await;
        let mut removed = 0;

        // 创建临时缓存，保留未过期的缓存
        let max_entries = std::num::NonZero::new(self.config.max_entries)
            .unwrap_or(std::num::NonZero::<usize>::MIN);
        let mut new_cache = lru::LruCache::new(max_entries);

        for (key, entry) in cache.iter() {
            if !entry.is_expired() {
                new_cache.put(*key, (*entry).clone());
            } else {
                removed += 1;
            }
        }

        // 替换旧缓存
        *cache = new_cache;

        // 更新统计信息
        if self.config.enable_stats {
            let mut stats = self.stats.write().await;
            stats.expired += removed as u64;
        }

        Ok(removed)
    }
}

/// 查询缓存统计信息
#[derive(Debug, Clone, Default)]
pub struct QueryCacheStats {
    /// 缓存命中次数
    pub hits: u64,
    /// 缓存未命中次数
    pub misses: u64,
    /// 存储的缓存条目数
    pub stored: u64,
    /// 过期的缓存条目数
    pub expired: u64,
    /// 手动移除的缓存条目数
    pub removed: u64,
}

impl QueryCacheStats {
    /// 创建新的统计信息
    pub fn new() -> Self {
        Self::default()
    }

    /// 获取命中率
    pub fn hit_rate(&self) -> f64 {
        let total = self.hits + self.misses;
        if total == 0 {
            0.0
        } else {
            self.hits as f64 / total as f64
        }
    }
}

/// 全局查询缓存实例
use std::sync::OnceLock;

static QUERY_CACHE: OnceLock<Arc<QueryCache>> = OnceLock::new();

/// 获取全局查询缓存实例
pub fn get_query_cache() -> &'static Arc<QueryCache> {
    QUERY_CACHE.get_or_init(|| Arc::new(QueryCache::new(None)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::{Int32Array, StringArray};
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use shared::error::CoreError;
    use shared::models::QueryResult;
    use std::sync::Arc;

    fn make_single_row_batch() -> (Vec<String>, RecordBatch) {
        let columns = vec!["id".to_string(), "name".to_string()];
        let schema = Arc::new(Schema::new(vec![
            Field::new("id", DataType::Int32, false),
            Field::new("name", DataType::Utf8, false),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Int32Array::from(vec![1])),
                Arc::new(StringArray::from(vec!["Alice"])),
            ],
        )
        .unwrap();
        (columns, batch)
    }

    fn make_id_only_batch() -> (Vec<String>, RecordBatch) {
        let columns = vec!["id".to_string()];
        let schema = Arc::new(Schema::new(vec![Field::new("id", DataType::Int32, false)]));
        let batch =
            RecordBatch::try_new(schema, vec![Arc::new(Int32Array::from(vec![1]))]).unwrap();
        (columns, batch)
    }

    #[tokio::test]
    async fn test_query_cache_basic() -> Result<(), CoreError> {
        let cache = QueryCache::new(None);
        let connection_id = "test-conn";
        let sql = "SELECT * FROM users";
        let (columns, batch) = make_single_row_batch();
        let result = QueryResult {
            columns,
            batches: vec![batch],
            ..Default::default()
        };

        // 测试存储和获取
        cache.set(connection_id, sql, result, None).await?;
        let cached_result = cache.get(connection_id, sql).await;
        assert!(cached_result.is_some());

        // 测试缓存大小
        assert_eq!(cache.size().await, 1);

        // 测试移除
        cache.remove(connection_id, sql).await?;
        assert_eq!(cache.size().await, 0);

        // 测试清空
        let (columns2, batch2) = make_single_row_batch();
        let result2 = QueryResult {
            columns: columns2,
            batches: vec![batch2],
            ..Default::default()
        };
        cache.set(connection_id, sql, result2, None).await?;
        assert_eq!(cache.size().await, 1);
        cache.clear().await?;
        assert_eq!(cache.size().await, 0);
        Ok(())
    }

    #[tokio::test]
    async fn test_query_cache_expiration() -> Result<(), CoreError> {
        let config = QueryCacheConfig {
            max_entries: 1000,
            default_ttl: Duration::from_millis(10),
            enable_stats: true,
        };
        let cache = QueryCache::new(Some(config));
        let connection_id = "test-conn";
        let sql = "SELECT * FROM users";
        let (columns, batch) = make_id_only_batch();
        let result = QueryResult {
            columns,
            batches: vec![batch],
            ..Default::default()
        };

        // 存储缓存
        cache.set(connection_id, sql, result, None).await?;
        assert_eq!(cache.size().await, 1);

        // 等待缓存过期
        tokio::time::sleep(Duration::from_millis(20)).await;

        // 测试缓存过期
        assert!(cache.get(connection_id, sql).await.is_none());
        assert_eq!(cache.size().await, 0);
        Ok(())
    }

    #[tokio::test]
    async fn test_query_cache_stats() -> Result<(), CoreError> {
        let cache = QueryCache::new(None);
        let connection_id = "test-conn";
        let sql = "SELECT * FROM users";
        let (columns, batch) = make_id_only_batch();
        let result = QueryResult {
            columns,
            batches: vec![batch],
            ..Default::default()
        };

        // 测试未命中
        assert!(cache.get(connection_id, sql).await.is_none());

        // 测试存储
        cache.set(connection_id, sql, result, None).await?;

        // 测试命中
        assert!(cache.get(connection_id, sql).await.is_some());

        // 测试统计信息
        let stats = cache.get_stats().await;
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.misses, 1);
        assert_eq!(stats.stored, 1);
        assert_eq!(stats.expired, 0);
        assert_eq!(stats.removed, 0);
        assert_eq!(stats.hit_rate(), 0.5);
        Ok(())
    }

    /// 定向清理：只清目标连接的条目，别的连接不受影响。
    ///
    /// 回归点：旧实现不按连接过滤（参数名 `_connection_id`），`removed` 恒为 0 ——
    /// 而调用链是活的（`ConnectionManager` 断开连接时调它）。
    #[tokio::test]
    async fn test_clear_by_connection_only_targets_its_connection() -> Result<(), CoreError> {
        let cache = QueryCache::new(None);
        let (columns, batch) = make_id_only_batch();
        let payload = || QueryResult {
            columns: columns.clone(),
            batches: vec![batch.clone()],
            ..Default::default()
        };

        cache.set("conn-a", "SELECT 1", payload(), None).await?;
        cache.set("conn-a", "SELECT 2", payload(), None).await?;
        cache.set("conn-b", "SELECT 1", payload(), None).await?;
        assert_eq!(cache.size().await, 3);

        let removed = cache.clear_by_connection("conn-a").await?;
        assert_eq!(removed, 2, "应只清掉 conn-a 的两条");
        assert_eq!(cache.size().await, 1, "conn-b 的条目必须留下");
        assert!(cache.get("conn-a", "SELECT 1").await.is_none());
        assert!(cache.get("conn-a", "SELECT 2").await.is_none());
        assert!(cache.get("conn-b", "SELECT 1").await.is_some());

        // 不存在的连接：不应报错，也不应误删
        assert_eq!(cache.clear_by_connection("conn-zzz").await?, 0);
        assert_eq!(cache.size().await, 1);
        Ok(())
    }

    /// A6：schema 是键的一部分 —— 同连接切库后不得命中切库前的结果。
    ///
    /// 回归点：旧键是 `hash(conn_id + sql)`，切库（`USE db` / `SET search_path`）之后
    /// 未限定表名的同一条 SQL 会跨库串数据，且界面上看不出来。
    #[tokio::test]
    async fn test_schema_is_part_of_the_key() -> Result<(), CoreError> {
        let cache = QueryCache::new(None);
        let (columns, batch) = make_id_only_batch();
        let payload = || QueryResult {
            columns: columns.clone(),
            batches: vec![batch.clone()],
            ..Default::default()
        };
        let sql = "SELECT * FROM t";

        cache
            .set_scoped("conn", Some("public"), sql, payload(), None)
            .await?;

        assert!(
            cache.get_scoped("conn", Some("public"), sql).await.is_some(),
            "同 schema 应命中"
        );
        assert!(
            cache.get_scoped("conn", Some("sales"), sql).await.is_none(),
            "换 schema 后不得命中另一套表的结果"
        );
        assert!(
            cache.get_scoped("conn", None, sql).await.is_none(),
            "schema 由有到无（表示用连接默认）也不得命中"
        );

        // 空白串与 None 归一：都表示「用连接默认 schema」
        cache
            .set_scoped("conn", Some("   "), "SELECT 1", payload(), None)
            .await?;
        assert!(
            cache.get_scoped("conn", None, "SELECT 1").await.is_some(),
            "空白 schema 与 None 必须是同一个键"
        );

        assert_eq!(cache.size().await, 2, "两条应各占一个键位");
        // 定向清连接不受 schema 影响
        assert_eq!(cache.clear_by_connection("conn").await?, 2);
        Ok(())
    }
}
