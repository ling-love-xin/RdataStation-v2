//! 内置文件源（`project` / `global`）的**纯 SQL 计划**：资产清单 → 一段 DDL。
//!
//! 口径（`docs/architecture/layout/add-source-spec.md` §4.1，v4）：
//! - 内置源和用户文件源**同一套机制**：对象建在会话实例 `memory` 的
//!   `project` / `global` schema 里，退出即失；只出视图（内置源不物化）。
//! - 默认**一个资产一张视图**、只取最新版；表名 = 前缀（`P_` / `G_`）+ 资产文件名 stem。
//! - 勾「全部版本」时把该资产的多份版本并进同一张表（`union all by name`），
//!   `filename` 列区分版本；「合并所有资产一张」是可选档，表名 `P_all` / `G_all`。
//!
//! 这里只管**文本**：资产从哪来、路径怎么解析是 workbench 的事
//! （`crates/workbench/src/services/builtin_sources.rs`），执行走 [`super::run_sql`]。

use std::collections::hash_map::Entry;

use super::model::GroupKind;
use super::sql::{is_builtin_schema, quote_ident, quote_path};

/// 内置源的视图范围（对应源定义里的 `options_json`，默认 [`Self::Latest`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BuiltinScope {
    /// 一个资产一张视图，只取最新版（默认）。
    #[default]
    Latest,
    /// 一个资产一张视图，纳入该资产的全部版本（同表 `union all by name`）。
    AllVersions,
    /// 所有资产合并成一张表（`P_all` / `G_all`），只取最新版。
    MergeAll,
}

impl BuiltinScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Latest => "latest",
            Self::AllVersions => "all_versions",
            Self::MergeAll => "merge_all",
        }
    }

    /// `options_json` → 范围；不在枚举里一律退回默认（不因为旧配置把源挂坏）。
    pub fn from_str(raw: &str) -> Self {
        match raw.trim() {
            "all_versions" => Self::AllVersions,
            "merge_all" => Self::MergeAll,
            _ => Self::Latest,
        }
    }
}

/// 一个资产在某个版本上的**一份物理文件**。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinFile {
    /// 本机绝对路径。
    pub path: String,
    /// 版本号（面板副标与 `filename` 列都用它）。
    pub version: i32,
}

/// 一个待建的内置源视图：资产名 + 该资产要并进来的文件（按版本升序）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinAsset {
    /// 资产显示名（取它的文件名 stem 当表名后缀）。
    pub name: String,
    /// 结构化文件的读取形态（csv / parquet / excel / json）。
    pub form: GroupKind,
    /// 要并进这张视图的文件；空 = 这个资产没有可读副本，跳过。
    pub files: Vec<BuiltinFile>,
}

impl BuiltinAsset {
    /// 资产名 → 表名后缀：stem 里能进标识符的字符留下（中文保留，因为一律加引号），
    /// 其余折成 `_`；折空了退回 `asset`。
    pub fn stem(&self) -> String {
        stem_of(&self.name)
    }
}

/// 视图名前缀：项目内置源 `P_`、全局内置源 `G_`。
pub fn prefix_for(schema: &str) -> Option<&'static str> {
    if schema.eq_ignore_ascii_case("project") {
        Some("P_")
    } else if schema.eq_ignore_ascii_case("global") {
        Some("G_")
    } else {
        None
    }
}

/// 合并所有资产时那张表的表名（`P_all` / `G_all`）。
pub fn merged_table(schema: &str) -> String {
    match prefix_for(schema) {
        Some(prefix) => format!("{prefix}all"),
        None => "all".to_string(),
    }
}

/// 资产名 → 标识符片段。保留字母数字与 CJK（引号包着，DuckDB 认得），其余折 `_`。
fn stem_of(name: &str) -> String {
    let stem = std::path::Path::new(name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| name.to_string());
    let mut out = String::new();
    for ch in stem.chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "asset".to_string()
    } else {
        trimmed
    }
}

/// 计划里的一条产物（表名 + 表达式），给调用方对账 / 写回执用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinPlanItem {
    pub table: String,
    pub expr: String,
    pub versions: Vec<i32>,
}

/// 资产清单 + 范围 → 完整 DDL（`CREATE SCHEMA` + 每张视图 `CREATE OR REPLACE VIEW`）。
///
/// 返回的 `items` 与 DDL 一一对应：执行后用它核对「该建的都建出来了」。
pub fn plan_builtin(
    schema: &str,
    assets: &[BuiltinAsset],
    scope: BuiltinScope,
) -> Result<(String, Vec<BuiltinPlanItem>), String> {
    if !is_builtin_schema(schema) {
        return Err(format!(
            "内置源 schema 只有 `project` / `global`，收到 `{schema}`"
        ));
    }
    let prefix = prefix_for(schema).expect("刚校验过");

    let mut sql = format!("CREATE SCHEMA IF NOT EXISTS {};\n", quote_ident(schema));
    let mut items: Vec<BuiltinPlanItem> = Vec::new();
    let mut taken: Vec<String> = Vec::new();

    match scope {
        BuiltinScope::MergeAll => {
            // 一张表收全部资产：每份文件一条 read_*，跨资产也按名字对齐
            let mut exprs: Vec<(String, i32)> = Vec::new();
            let mut versions: Vec<i32> = Vec::new();
            let mut form: Option<GroupKind> = None;
            for asset in assets {
                if asset.files.is_empty() {
                    continue;
                }
                if form.is_none() {
                    form = Some(asset.form);
                }
                for file in &asset.files {
                    exprs.push((read_expr(asset.form, &file.path), file.version));
                    versions.push(file.version);
                }
            }
            if exprs.is_empty() {
                return Err(format!(
                    "没有可建的产物（`{schema}` 里没有读到结构化资产的最新副本）"
                ));
            }
            let table = merged_table(schema);
            let expr = union_expr(&exprs);
            push_view(&mut sql, schema, &table, &expr);
            items.push(BuiltinPlanItem {
                table,
                expr,
                versions,
            });
            let _ = form;
        }
        BuiltinScope::Latest | BuiltinScope::AllVersions => {
            for asset in assets {
                let files: &[BuiltinFile] = match scope {
                    BuiltinScope::Latest => match asset.files.last() {
                        Some(file) => std::slice::from_ref(file),
                        None => continue,
                    },
                    _ => &asset.files,
                };
                if files.is_empty() {
                    continue;
                }
                let base = format!("{prefix}{}", asset.stem());
                let table = super::sql::unique_name(&base, &taken);
                taken.push(table.clone());
                let exprs: Vec<(String, i32)> = files
                    .iter()
                    .map(|file| (read_expr(asset.form, &file.path), file.version))
                    .collect();
                let expr = union_expr(&exprs);
                push_view(&mut sql, schema, &table, &expr);
                items.push(BuiltinPlanItem {
                    table,
                    expr,
                    versions: files.iter().map(|file| file.version).collect(),
                });
            }
            if items.is_empty() {
                return Err(format!("没有可建的产物（`{schema}` 里没有读到结构化资产）"));
            }
        }
    }

    Ok((sql, items))
}

/// 一个读取表达式：按组的读取函数（`GroupKind::reader`，与加源侧同一口径）。
fn read_expr(form: GroupKind, path: &str) -> String {
    format!("{}({})", form.reader(), quote_path(path))
}
/// 多份文件并成一张：`union all by name` 对齐列名，并把**版本号**留成 `version` 列
/// （`read_*` 的 `filename` 参数各读取器支持不一，版本号是自己算的，稳）。
fn union_expr(files: &[(String, i32)]) -> String {
    if let [(expr, _)] = files {
        return expr.clone();
    }
    let inside = files
        .iter()
        .map(|(expr, version)| format!("SELECT *, {version} AS version FROM {expr}"))
        .collect::<Vec<_>>()
        .join(" UNION ALL BY NAME ");
    format!("({inside})")
}
fn push_view(sql: &mut String, schema: &str, table: &str, expr: &str) {
    sql.push_str(&format!(
        "CREATE OR REPLACE VIEW {}.{} AS SELECT * FROM {expr};\n",
        quote_ident(schema),
        quote_ident(table)
    ));
}

/// 资产清单按名字去重（同名资产只出一张视图，后面的版本并进来），供调用方收口。
pub fn merge_same_name(assets: Vec<BuiltinAsset>) -> Vec<BuiltinAsset> {
    let mut out: Vec<BuiltinAsset> = Vec::new();
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for asset in assets {
        match index.entry(asset.name.clone()) {
            Entry::Occupied(slot) => {
                let existing = &mut out[*slot.get()];
                existing.files.extend(asset.files);
                existing.files.sort_by_key(|file| file.version);
                existing.files.dedup_by(|left, right| {
                    left.version == right.version && left.path == right.path
                });
            }
            Entry::Vacant(slot) => {
                slot.insert(out.len());
                out.push(asset);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str, form: GroupKind, files: &[(&str, i32)]) -> BuiltinAsset {
        BuiltinAsset {
            name: name.to_string(),
            form,
            files: files
                .iter()
                .map(|(path, version)| BuiltinFile {
                    path: (*path).to_string(),
                    version: *version,
                })
                .collect(),
        }
    }

    #[test]
    fn only_builtin_schemas_are_allowed() {
        let error = plan_builtin("src_x", &[], BuiltinScope::Latest).expect_err("用户源不走这里");
        assert!(error.contains("project"), "{error}");
    }

    #[test]
    fn latest_takes_one_file_per_asset_and_prefixes_the_table() {
        let assets = vec![
            asset(
                "月度经营.xlsx",
                GroupKind::Excel,
                &[(r"D:\p\a_v1.xlsx", 1), (r"D:\p\a_v2.xlsx", 2)],
            ),
            asset("orders.csv", GroupKind::Csv, &[(r"D:\p\orders.csv", 3)]),
        ];
        let (sql, items) = plan_builtin("project", &assets, BuiltinScope::Latest).expect("计划");
        assert_eq!(
            items
                .iter()
                .map(|item| item.table.as_str())
                .collect::<Vec<_>>(),
            vec!["P_月度经营", "P_orders"]
        );
        // 只取最新版：v2 在 SQL 里，v1 不在
        assert!(sql.contains("a_v2.xlsx"), "{sql}");
        assert!(!sql.contains("a_v1.xlsx"), "{sql}");
        assert_eq!(items[0].versions, vec![2]);
        assert!(sql.contains("CREATE OR REPLACE VIEW \"project\".\"P_orders\""));
        assert!(sql.contains("read_csv_auto('D:\\p\\orders.csv')"), "{sql}");
    }

    #[test]
    fn all_versions_unions_by_name_and_keeps_filename() {
        let assets = vec![asset(
            "订单.csv",
            GroupKind::Csv,
            &[(r"D:\p\v1.csv", 1), (r"D:\p\v2.csv", 2)],
        )];
        let (sql, items) =
            plan_builtin("project", &assets, BuiltinScope::AllVersions).expect("计划");
        assert_eq!(items[0].versions, vec![1, 2]);
        assert!(sql.contains("UNION ALL BY NAME"), "{sql}");
        assert!(sql.contains("1 AS version"), "{sql}");
    }

    #[test]
    fn merge_all_makes_one_table_named_after_the_schema() {
        let assets = vec![
            asset("a.csv", GroupKind::Csv, &[(r"D:\p\a.csv", 1)]),
            asset("b.parquet", GroupKind::Parquet, &[(r"D:\p\b.parquet", 1)]),
        ];
        let seed = merge_same_name(assets);
        let (sql, items) = plan_builtin("global", &seed, BuiltinScope::MergeAll).expect("计划");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].table, "G_all");
        assert!(sql.contains("read_csv_auto"), "{sql}");
        assert!(sql.contains("read_parquet"), "{sql}");
    }

    #[test]
    fn empty_asset_list_is_an_error_not_an_empty_schema() {
        let error = plan_builtin("project", &[], BuiltinScope::Latest).expect_err("空清单");
        assert!(error.contains("没有可建的产物"), "{error}");
    }

    #[test]
    fn same_name_assets_are_merged_and_deduped_by_version() {
        let merged = merge_same_name(vec![
            asset("a.csv", GroupKind::Csv, &[(r"D:\p\a.csv", 2)]),
            asset(
                "a.csv",
                GroupKind::Csv,
                &[(r"D:\p\a_v1.csv", 1), (r"D:\p\a.csv", 2)],
            ),
        ]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].files.len(), 2);
        assert_eq!(merged[0].files[0].version, 1);
    }

    #[test]
    fn scope_round_trips_and_falls_back_to_latest() {
        assert_eq!(
            BuiltinScope::from_str("all_versions"),
            BuiltinScope::AllVersions
        );
        assert_eq!(BuiltinScope::from_str("merge_all"), BuiltinScope::MergeAll);
        assert_eq!(BuiltinScope::from_str("nonsense"), BuiltinScope::Latest);
        assert_eq!(BuiltinScope::default(), BuiltinScope::Latest);
    }
}
