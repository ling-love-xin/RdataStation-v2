// 责任: `MetadataPort` 的工作台实现——把导航侧 L2 元数据缓存（`database::cache::NavCache`）接到编辑器补全与列注释。
//
// 口径（与旧 `editor::ports::editor_schema` / `editor_completion` 同一套）：
//   - **渲染路径不碰盘**：`tables()` / `columns()` 每帧都可能被补全与面包屑调用，只读内存快照；
//   - 未命中 → 起一次后台线程装该 `(conn, schema)` / `(conn, schema, table)`，本次先给空 vec
//     （契约原文就是"未加载返回空 vec，不阻塞"），载好后下一次调用即有真值；
//   - 去重：同一把钥匙同时只有一个后台任务（`loading` 集合），否则补全每敲一个字就重开一次；
//   - 缓存里没有的连接 / schema = 空清单，**不造项**（如实降级，与旧面包屑同口径）。
//
// 已知缺口：导航缓存**只存已内省过的层**（用户没有展开过的 schema 在缓存里是空的），
// 本端口不替导航去做内省——补全在冷缓存下会先空一拍，等导航把那一层装满即可。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use editor_model::contract::svc::{ColumnInfo, MetadataPort, TableInfo};
use workbench::panels::Shared;

/// 表清单的钥匙：`(conn, schema)`；`schema = None` 表示"该连接下全部 schema"
type TablesKey = (String, Option<String>);

/// 列清单的钥匙：`(conn, schema, table)`
type ColumnsKey = (String, Option<String>, String);

pub struct WorkbenchMetadata {
    shared: Shared,
    tables: Arc<Mutex<HashMap<TablesKey, Vec<TableInfo>>>>,
    columns: Arc<Mutex<HashMap<ColumnsKey, Vec<ColumnInfo>>>>,
    loading_tables: Arc<Mutex<HashSet<TablesKey>>>,
    loading_columns: Arc<Mutex<HashSet<ColumnsKey>>>,
}

impl WorkbenchMetadata {
    pub fn new(shared: Shared) -> Self {
        Self {
            shared,
            tables: Arc::new(Mutex::new(HashMap::new())),
            columns: Arc::new(Mutex::new(HashMap::new())),
            loading_tables: Arc::new(Mutex::new(HashSet::new())),
            loading_columns: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    fn project_root(&self) -> Option<String> {
        self.shared
            .project_root()
            .map(|path| path.to_string_lossy().to_string())
    }

    /// 起一次后台装表（同一把钥匙只起一次）
    fn schedule_tables(&self, key: TablesKey) {
        {
            let Ok(mut loading) = self.loading_tables.lock() else {
                return;
            };
            if !loading.insert(key.clone()) {
                return;
            }
        }
        let root = self.project_root();
        let cache = Arc::clone(&self.tables);
        let loading = Arc::clone(&self.loading_tables);
        std::thread::spawn(move || {
            let list = load_tables(&key, root.as_deref());
            if let Ok(mut slot) = cache.lock() {
                slot.insert(key.clone(), list);
            }
            if let Ok(mut slot) = loading.lock() {
                slot.remove(&key);
            }
        });
    }

    /// 起一次后台装列（同一把钥匙只起一次）
    fn schedule_columns(&self, key: ColumnsKey) {
        {
            let Ok(mut loading) = self.loading_columns.lock() else {
                return;
            };
            if !loading.insert(key.clone()) {
                return;
            }
        }
        let root = self.project_root();
        let cache = Arc::clone(&self.columns);
        let loading = Arc::clone(&self.loading_columns);
        std::thread::spawn(move || {
            let list = load_columns(&key, root.as_deref());
            if let Ok(mut slot) = cache.lock() {
                slot.insert(key.clone(), list);
            }
            if let Ok(mut slot) = loading.lock() {
                slot.remove(&key);
            }
        });
    }
}

impl MetadataPort for WorkbenchMetadata {
    fn tables(&self, conn_id: &str, schema: Option<&str>) -> Vec<TableInfo> {
        let key: TablesKey = (conn_id.to_string(), schema.map(str::to_string));
        if let Ok(slot) = self.tables.lock() {
            if let Some(list) = slot.get(&key) {
                return list.clone();
            }
        }
        self.schedule_tables(key);
        Vec::new()
    }

    fn columns(&self, conn_id: &str, table: &TableInfo) -> Vec<ColumnInfo> {
        let key: ColumnsKey = (
            conn_id.to_string(),
            table.schema.clone(),
            table.name.clone(),
        );
        if let Ok(slot) = self.columns.lock() {
            if let Some(list) = slot.get(&key) {
                return list.clone();
            }
        }
        self.schedule_columns(key);
        Vec::new()
    }
}

/// 后台线程里读导航缓存（**允许 I/O**）
fn load_tables(key: &TablesKey, project_root: Option<&str>) -> Vec<TableInfo> {
    let Some(cache) = database::cache::NavCache::open(&key.0, project_root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (_, schema, schema_id) in cache.all_schemas() {
        if let Some(want) = key.1.as_deref() {
            if schema != want {
                continue;
            }
        }
        let Some(objects) = cache.objects(schema_id, false) else {
            continue;
        };
        for (name, _, _, _) in objects {
            let info = TableInfo {
                schema: (!schema.is_empty()).then(|| schema.clone()),
                name,
            };
            if !out.contains(&info) {
                out.push(info);
            }
        }
    }
    out
}

/// 后台线程里读某表的列（**允许 I/O**）
fn load_columns(key: &ColumnsKey, project_root: Option<&str>) -> Vec<ColumnInfo> {
    let Some(cache) = database::cache::NavCache::open(&key.0, project_root) else {
        return Vec::new();
    };
    let schemas = cache.all_schemas();
    let schema_id = match key.1.as_deref() {
        Some(want) if !want.is_empty() => schemas
            .iter()
            .find(|(_, schema, _)| schema == want)
            .map(|(_, _, id)| *id),
        // 无 schema 段（MySQL 侧库即 schema）：用第一条（导航缓存只有这一层时的常态）
        _ => schemas.first().map(|(_, _, id)| *id),
    };
    let Some(schema_id) = schema_id else {
        return Vec::new();
    };
    let Some(details) = cache.columns(schema_id, &key.2) else {
        return Vec::new();
    };
    details
        .into_iter()
        .map(|column| ColumnInfo {
            name: column.name,
            type_name: column.data_type,
            nullable: column.nullable,
            primary_key: column.is_primary_key,
        })
        .collect()
}
