//! DuckDB 方言 provider（B3 L3）：表 / 视图 / 序列改名与删除、清空表。
//!
//! 2026-11 订正：驱动侧已恢复**真实 schema 层**（`has_schema_level = true`，
//! `crates/driver/src/native/duckdb.rs`），所以 `main` 之外的对象（`s1.t`）在
//! 改名/删除/清空时必须带 schema 前缀——此前一律裸名，会静默打到 `main` 的同名
//! 对象（或直接报「表不存在」）。触发器 / 例程仍不支持。

use engine::ObjectKind;
use shared::error::CoreError;

use super::{DialectRegistry, DialectSpi, unsupported_err};

pub(crate) struct DuckdbDialect;

impl DialectSpi for DuckdbDialect {
    fn family(&self) -> &'static str {
        "duckdb"
    }

    fn rename_sql(
        &self,
        kind: ObjectKind,
        schema: Option<&str>,
        old: &str,
        _parent: Option<&str>,
        new: &str,
    ) -> Result<String, CoreError> {
        let new_ident = self.quote_ident(new);
        let old_ref = self.object_ref(schema, old);
        match kind {
            ObjectKind::Table => Ok(format!("ALTER TABLE {old_ref} RENAME TO {new_ident}")),
            // ⚠️ 视图改名运行时未真机复核（§10 :768）；代码沿用现状分支。
            ObjectKind::View => Ok(format!("ALTER VIEW {old_ref} RENAME TO {new_ident}")),
            ObjectKind::Sequence => Ok(format!("ALTER SEQUENCE {old_ref} RENAME TO {new_ident}")),
            ObjectKind::Trigger => Err(unsupported_err(
                self.family(),
                "rename_sql",
                "触发器重命名（DuckDB 不支持触发器改名）",
            )),
            ObjectKind::Routine => Err(unsupported_err(
                self.family(),
                "rename_sql",
                "例程重命名需函数签名，暂不支持",
            )),
            other => Err(unsupported_err(
                self.family(),
                "rename_sql",
                format!("该类型 {other:?} 暂不支持对象重命名"),
            )),
        }
    }

    fn drop_sql(
        &self,
        kind: ObjectKind,
        schema: Option<&str>,
        name: &str,
        _parent: Option<&str>,
    ) -> Result<String, CoreError> {
        let qualified = self.object_ref(schema, name);
        match kind {
            ObjectKind::Table => Ok(format!("DROP TABLE {qualified}")),
            ObjectKind::View => Ok(format!("DROP VIEW {qualified}")),
            ObjectKind::Sequence => Ok(format!("DROP SEQUENCE {qualified}")),
            other => Err(unsupported_err(
                self.family(),
                "drop_sql",
                format!("该类型 {other:?} 暂不支持删除"),
            )),
        }
    }

    fn truncate_table_sql(&self, schema: Option<&str>, name: &str) -> Result<String, CoreError> {
        Ok(format!("TRUNCATE TABLE {}", self.object_ref(schema, name)))
    }

    /// 目录级行估计：`duckdb_tables().estimated_size` 就是行数估计（memory / parquet
    /// 上通常精确，压缩列存上是估计）。`database_name` 必须限定到当前库：
    /// attached 库的同名 `schema.table` 否则会混进同一份名单。
    fn row_estimate_sql(&self, schema: &str) -> Option<String> {
        Some(Self::row_estimate_sql_for(schema, None))
    }

    /// catalog 版行估计：catalog = DuckDB database 名（树上一个 catalog = 一个库）。
    /// 空 catalog（元数据层"未指定"）落回 `current_database()`，与驱动内省同一口径。
    fn row_estimate_sql_in(&self, catalog: &str, schema: &str) -> Option<String> {
        let catalog = catalog.trim();
        Some(Self::row_estimate_sql_for(
            schema,
            (!catalog.is_empty()).then_some(catalog),
        ))
    }
    // 表数据段体积：None（DuckDB 目录没有字节统计，不编一个假数）。
}

impl DuckdbDialect {
    /// 行估计 SQL 本体：`catalog = None` → 当前库，否则用引号转义后的库名。
    fn row_estimate_sql_for(schema: &str, catalog: Option<&str>) -> String {
        let esc = schema.replace('\'', "''");
        let db = match catalog {
            Some(c) => format!("'{}'", c.replace('\'', "''")),
            None => "current_database()".to_string(),
        };
        format!(
            "SELECT table_name, estimated_size FROM duckdb_tables() \
             WHERE schema_name = '{esc}' AND database_name = {db}"
        )
    }
    /// 对象引用：`main`（或未给 schema）用裸名，其它 schema 带前缀。
    ///
    /// `RENAME TO` 之后的名字仍用裸名——DuckDB 只接受不带 schema 的新名。
    fn object_ref(&self, schema: Option<&str>, name: &str) -> String {
        match schema.map(str::trim) {
            Some(s) if !s.is_empty() && s != "main" => {
                format!("{}.{}", self.quote_ident(s), self.quote_ident(name))
            }
            _ => self.quote_ident(name),
        }
    }
}

pub(crate) fn register(registry: &mut DialectRegistry) {
    registry.register(Box::new(DuckdbDialect));
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::ObjectKind;

    #[test]
    fn rename_keeps_main_and_none_unqualified() {
        let d = DuckdbDialect;
        // main / 未给 schema：裸名（等价现状口径）；非 main 见 non_main_schema_objects_are_qualified。
        assert_eq!(
            d.rename_sql(ObjectKind::Table, Some("main"), "t_user", None, "t_account")
                .unwrap(),
            "ALTER TABLE \"t_user\" RENAME TO \"t_account\""
        );
        assert_eq!(
            d.rename_sql(ObjectKind::Sequence, None, "seq_id", None, "seq_uid")
                .unwrap(),
            "ALTER SEQUENCE \"seq_id\" RENAME TO \"seq_uid\""
        );
    }

    #[test]
    fn rename_rejects_trigger_and_routine() {
        let d = DuckdbDialect;
        let trig = d
            .rename_sql(ObjectKind::Trigger, None, "trg", Some("t"), "trg2")
            .expect_err("DuckDB 触发器改名应拒绝");
        assert!(trig.to_string().contains("触发器重命名"), "{trig}");
        let routine = d
            .rename_sql(ObjectKind::Routine, None, "sp_do", None, "sp_run")
            .expect_err("例程需签名，应拒绝");
        assert!(routine.to_string().contains("暂不支持"), "{routine}");
    }

    /// 行估计已接上 `duckdb_tables().estimated_size`；表体积仍不支持（目录没有字节统计）。
    #[test]
    fn row_estimate_uses_duckdb_tables_and_size_stays_unsupported() {
        let sql = DuckdbDialect
            .row_estimate_sql("s1")
            .expect("DuckDB 有行估计");
        assert!(sql.contains("duckdb_tables()"), "{sql}");
        assert!(sql.contains("estimated_size"), "{sql}");
        assert!(sql.contains("schema_name = 's1'"), "{sql}");
        assert!(
            sql.contains("database_name = current_database()"),
            "attached 库的同名 schema.table 不能混进名单：{sql}"
        );
        assert!(DuckdbDialect.table_size_sql("main").is_none());
    }

    /// 非 `main` schema 的改名 / 删除 / 清空必须带 schema 前缀：裸名会静默打到
    /// `main` 里的同名对象（驱动侧 `has_schema_level = true` 之后这是真会发生的）。
    #[test]
    fn non_main_schema_objects_are_qualified() {
        let d = DuckdbDialect;
        assert_eq!(
            d.rename_sql(ObjectKind::Table, Some("s1"), "t", None, "t2")
                .unwrap(),
            "ALTER TABLE \"s1\".\"t\" RENAME TO \"t2\"",
            "新名不带 schema（DuckDB 只接受裸名）"
        );
        assert_eq!(
            d.drop_sql(ObjectKind::View, Some("s1"), "v", None).unwrap(),
            "DROP VIEW \"s1\".\"v\""
        );
        assert_eq!(
            d.truncate_table_sql(Some("s1"), "t").unwrap(),
            "TRUNCATE TABLE \"s1\".\"t\""
        );
        // main 与 None 保持裸名（现状口径不变）
        assert_eq!(
            d.drop_sql(ObjectKind::Table, Some("main"), "t", None)
                .unwrap(),
            "DROP TABLE \"t\""
        );
        assert_eq!(
            d.truncate_table_sql(None, "t").unwrap(),
            "TRUNCATE TABLE \"t\""
        );
    }

    #[test]
    fn drop_main_and_none_are_unqualified() {
        let d = DuckdbDialect;
        // main / 未给 schema：裸名（等价 rename 现状口径）；非 main 见 non_main_schema_objects_are_qualified。
        assert_eq!(
            d.drop_sql(ObjectKind::Table, Some("main"), "t_user", None)
                .unwrap(),
            "DROP TABLE \"t_user\""
        );
        assert_eq!(
            d.drop_sql(ObjectKind::View, None, "v_active", None)
                .unwrap(),
            "DROP VIEW \"v_active\""
        );
        assert_eq!(
            d.drop_sql(ObjectKind::Sequence, None, "seq_id", None)
                .unwrap(),
            "DROP SEQUENCE \"seq_id\""
        );
    }

    #[test]
    fn drop_rejects_non_drop_types() {
        let d = DuckdbDialect;
        for kind in [ObjectKind::Routine, ObjectKind::Trigger, ObjectKind::Schema] {
            assert!(
                d.drop_sql(kind, None, "x", None).is_err(),
                "{kind:?} 删除应拒绝"
            );
        }
    }

    #[test]
    fn truncate_table_omits_schema_prefix() {
        let d = DuckdbDialect;
        assert_eq!(
            d.truncate_table_sql(Some("main"), "t_user").unwrap(),
            "TRUNCATE TABLE \"t_user\""
        );
    }
}
