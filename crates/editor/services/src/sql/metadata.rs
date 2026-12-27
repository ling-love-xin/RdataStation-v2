// 责任: 连接元数据（方言 / schema / 表 / 列）的纯装配、上限口径与按 schema 过滤。
//
// 边界（为什么都在这里，而不在 model 或宿主）：
// - model 是零依赖层，拿不到 `MetadataPort` 之外的东西，也不该知道"表上限是 3000"这种容量口径；
// - 宿主（app）负责真的去连库、拉取、写导航缓存——那是 I/O，只在事件路径发生；
// - 本文件只做"把 `MetadataPort` 的内存快照装成一份目录"，以及方言名与 `SqlDialect` 的唯一映射：
//   补全（`completion.rs`）、列注释、写回主键探测三处共用这一份，避免各自再写一遍 match。
//
// 上限口径（沿用旧实现，超了只标 `truncated`，不截断后假装完整）：
// - 单连接最多 3,000 张表/视图、30,000 列；到顶后继续 push 直接忽略，`truncated = true`。

use std::collections::BTreeMap;

use rds_sql::SqlDialect;

use editor_model::contract::svc::{ColumnInfo, MetadataPort, TableInfo};

/// 单条连接最多装多少表 / 视图（含视图、外部表）
pub const MAX_OBJECTS: usize = 3_000;

/// 单条连接最多装多少列
pub const MAX_COLUMNS: usize = 30_000;

/// 一张表在目录里的身份：`schema = None` 表示"默认 schema 里的表"
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TableMeta {
    pub schema: Option<String>,
    pub name: String,
}

impl TableMeta {
    pub fn new(schema: Option<&str>, name: impl Into<String>) -> Self {
        Self {
            schema: schema.filter(|s| !s.is_empty()).map(str::to_string),
            name: name.into(),
        }
    }

    /// 展示名 / 目录键：有 schema 就 `schema.name`
    pub fn qualified(&self) -> String {
        match &self.schema {
            Some(schema) => format!("{schema}.{}", self.name),
            None => self.name.clone(),
        }
    }
}

impl From<&TableInfo> for TableMeta {
    fn from(info: &TableInfo) -> Self {
        TableMeta::new(info.schema.as_deref(), info.name.clone())
    }
}

/// 一列的元数据（补全候选只要名字与类型，主键/可空给写回与字段注释用）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnMeta {
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    pub primary_key: bool,
}

impl ColumnMeta {
    pub fn new(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            type_name: type_name.into(),
            nullable: true,
            primary_key: false,
        }
    }

    pub fn nullable(mut self, nullable: bool) -> Self {
        self.nullable = nullable;
        self
    }

    pub fn primary_key(mut self, primary_key: bool) -> Self {
        self.primary_key = primary_key;
        self
    }
}

impl From<&ColumnInfo> for ColumnMeta {
    fn from(info: &ColumnInfo) -> Self {
        ColumnMeta::new(info.name.clone(), info.type_name.clone())
            .nullable(info.nullable)
            .primary_key(info.primary_key)
    }
}

/// 一份目录：对象（表/视图）+ 按表键索引的列
///
/// 不变式：`columns` 的键一定出自 `objects`（`CatalogBuilder` 保证），
/// 但允许有对象**没有列**（列还没加载完 = 空 vec，而不是"整表不存在"）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    pub objects: Vec<TableMeta>,
    pub columns: BTreeMap<String, Vec<ColumnMeta>>,
    pub truncated: bool,
}

impl Catalog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    /// 某张表的列（键用 `TableMeta::qualified()`；裸名也认，取唯一匹配）
    pub fn columns_of(&self, table: &str) -> &[ColumnMeta] {
        if let Some(columns) = self.columns.get(table) {
            return columns;
        }
        // 裸名：目录里只有一张表叫这个名字时才认（同名跨 schema 不猜）
        let mut hit: Option<&Vec<ColumnMeta>> = None;
        for (key, columns) in &self.columns {
            let bare = key.rsplit('.').next().unwrap_or(key);
            if bare == table {
                if hit.is_some() {
                    return &[];
                }
                hit = Some(columns);
            }
        }
        hit.map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// 主键列（按表结构顺序）；认不出表 / 没有主键 → `None`（绝不编一个键）
    pub fn primary_key_of(&self, table: &str) -> Option<Vec<String>> {
        let columns = self.columns_of(table);
        let pk: Vec<String> = columns
            .iter()
            .filter(|c| c.primary_key)
            .map(|c| c.name.clone())
            .collect();
        (!pk.is_empty()).then_some(pk)
    }
}

/// 目录 → 跳转定义要的「表 + 列」形状（owned 中间态）
///
/// 为什么不直接给 `rds_sql::CatalogTable`：那个类型借走名字（`&'a str`），而限定名是
/// [`TableMeta::qualified`] 现算出来的 `String` —— 要返回借用，就得有一个与调用方同寿命的
/// owner，只能由调用方先持这一份中间态、再转成 `CatalogTable` 的借用视图。
///
/// 列取不到给空 vec（= 列还没载完）：跳转退化成"只认表名"，与"目录没载好"同一档，
/// 不编造列。
pub fn jump_rows(catalog: &Catalog) -> Vec<(String, Vec<String>)> {
    catalog
        .objects
        .iter()
        .map(|table| {
            let key = table.qualified();
            let columns = catalog
                .columns
                .get(&key)
                .map(|columns| columns.iter().map(|column| column.name.clone()).collect())
                .unwrap_or_default();
            (key, columns)
        })
        .collect()
}

/// 目录装配器：管上限与 `truncated`，不让调用方各自数
#[derive(Debug, Default)]
pub struct CatalogBuilder {
    catalog: Catalog,
    column_count: usize,
}

impl CatalogBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一张表；到上限后忽略（`truncated` 已置位）
    pub fn push_table(&mut self, table: TableMeta) {
        if self.catalog.truncated {
            return;
        }
        if self.catalog.objects.len() >= MAX_OBJECTS {
            self.catalog.truncated = true;
            return;
        }
        let key = table.qualified();
        self.catalog.columns.entry(key).or_default();
        self.catalog.objects.push(table);
    }

    /// 登记一列；列数到上限后忽略（`truncated` 已置位）
    pub fn push_column(&mut self, table: &TableMeta, column: ColumnMeta) {
        if self.column_count >= MAX_COLUMNS {
            self.catalog.truncated = true;
            return;
        }
        let key = table.qualified();
        let entry = self.catalog.columns.entry(key).or_default();
        entry.push(column);
        self.column_count += 1;
    }

    pub fn finish(self) -> Catalog {
        self.catalog
    }

    pub fn len(&self) -> usize {
        self.catalog.objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.catalog.objects.is_empty()
    }
}

/// 方言名（驱动的 `dialect()` 返回值 / `db_type`）→ `SqlDialect`；未知返回 `None`
///
/// 认法沿用旧实现的前缀匹配（`mariadb` 归 MySQL、`pg` 归 Postgres），
/// 不做模糊包含匹配：`duckdb` 里的 `db` 不该被当成 MySQL。
pub fn dialect_for_driver(driver: &str) -> Option<SqlDialect> {
    let d = driver.trim().to_ascii_lowercase();
    let head = d.split(['-', '_', ' ']).next()?;
    match head {
        "mysql" | "mariadb" => Some(SqlDialect::Mysql),
        "postgres" | "postgresql" | "pg" => Some(SqlDialect::Postgres),
        "sqlite" | "sqlite3" => Some(SqlDialect::Sqlite),
        "duckdb" => Some(SqlDialect::Duckdb),
        "mssql" | "sqlserver" | "sql-server" => Some(SqlDialect::MsSQL),
        "oracle" | "ora" => Some(SqlDialect::Oracle),
        "snowflake" => Some(SqlDialect::Snowflake),
        "bigquery" => Some(SqlDialect::BigQuery),
        "redshift" => Some(SqlDialect::Redshift),
        "ansi" | "standard" | "generic" => Some(SqlDialect::Ansi),
        _ => None,
    }
}

/// 方言的展示名（状态栏 / 下拉菜单用）
///
/// 薄委托：[`SqlDialect::label`] 是唯一实现，18 项口径与选择器同一份。
pub fn dialect_label(dialect: SqlDialect) -> &'static str {
    dialect.label()
}

/// 从 `MetadataPort` 的内存快照装一份目录（**同步 + 纯内存**，不触发加载）
///
/// `schema = None`：该连接默认 schema 下的表（旧行为）；`Some` 时按该 schema 装。
pub fn catalog_from_port(port: &dyn MetadataPort, conn_id: &str, schema: Option<&str>) -> Catalog {
    let mut builder = CatalogBuilder::new();
    for info in port.tables(conn_id, schema) {
        let table = TableMeta::from(&info);
        for column in port.columns(conn_id, &info) {
            builder.push_column(&table, ColumnMeta::from(&column));
        }
        builder.push_table(table);
    }
    builder.finish()
}

/// 会话目录即血缘目录：静态分析按需问列清单（`SELECT *` 展开也走这里）
///
/// 口径：
/// - **空列清单当"没加载"**：`CatalogBuilder` 先登记表再填列，列还没拉到时 `columns_of`
///   给空切片；这里返回 `None`，让血缘说"缺目录"而不是"这张表没有列"。
/// - **裸名只认唯一匹配**：沿用 [`Catalog::columns_of`] 的不猜口径（同名跨 schema 不给）。
/// - **限定名只要有 schema 的表**：裸名表给 `None`，调用方保留 SQL 里写的形式，不编 `default.`。
impl rds_sql::TableCatalog for Catalog {
    fn columns_of(&self, table: &str) -> Option<Vec<(String, String)>> {
        let columns = Catalog::columns_of(self, table);
        (!columns.is_empty()).then(|| {
            columns
                .iter()
                .map(|column| (column.name.clone(), column.type_name.clone()))
                .collect()
        })
    }

    fn qualified_name_of(&self, table: &str) -> Option<String> {
        if let Some(object) = self
            .objects
            .iter()
            .find(|object| object.qualified() == table)
        {
            return Some(object.qualified());
        }
        let mut hit: Option<&TableMeta> = None;
        for object in &self.objects {
            if object.name != table {
                continue;
            }
            // 跨 schema 同名：不猜，交回调用方保留原样
            if hit.is_some() {
                return None;
            }
            hit = Some(object);
        }
        hit.and_then(|object| object.schema.as_ref().map(|_| object.qualified()))
    }
}

/// 按 schema 过滤（文档选了 schema 时，候选不跨库漏；`None` 原样返回）
///
/// `schema` 取限定名**倒数第二段**（`catalog.schema.table` 与 `schema.table` 同一口径）。
pub fn filter_by_schema(catalog: Catalog, schema: Option<&str>) -> Catalog {
    let Some(schema) = schema.filter(|s| !s.is_empty()) else {
        return catalog;
    };
    let in_schema = |qualified: &str| {
        let segments: Vec<&str> = qualified.split('.').collect();
        segments.len() >= 2 && segments[segments.len() - 2] == schema
    };
    Catalog {
        objects: catalog
            .objects
            .into_iter()
            .filter(|object| in_schema(&object.qualified()))
            .collect(),
        columns: catalog
            .columns
            .into_iter()
            .filter(|(key, _)| in_schema(key))
            .collect(),
        truncated: catalog.truncated,
    }
}
