//! DuckDB 扩展名的「真名」归一。
//!
//! 同一个扩展有三个名字，用途不同，混用就会出错：
//!
//! 1. **别名**（`mysql` / `postgres` / `sqlite` / `http` / `s3` …）——只为了方便人写 SQL，
//!    内核在 `INSTALL` / `LOAD` 之前就用 [`ExtensionHelper::ApplyExtensionAlias`] 换掉了；
//! 2. **真名**（`mysql_scanner` / `postgres_scanner` / `sqlite_scanner` / `httpfs` …）——
//!    `duckdb_extensions()` 的 `extension_name`、磁盘文件名、`.info` 文件名都是它；
//! 3. **我们自己的登记表**里的名字——必须与真名一致，否则「登记行 vs 磁盘文件 vs 内核自报」
//!    三份事实永远对不上（这正是 2026-12-19 修掉的假报警：登记 `mysql`、磁盘 `mysql_scanner`，
//!    被判成「登记有、磁盘上没有文件」）。
//!
//! 表来自 DuckDB 2.0.1 的 `src/main/extension/extension_alias.cpp`（`internal_aliases`）。
//! 内核升级后若新增别名，这里要跟着补——但**只有别名需要抄**，真名一律以
//! `duckdb_extensions()` 为准，不在这里维护第二份扩展清单。
//!
//! 引用位置（2.0.1 源码）：`extension_alias.cpp:5-15`、`extension_install_dynamic.cpp:412`
//! （安装时就换成真名，所以磁盘文件名是真名）。

/// 别名 → 真名。与 DuckDB 2.0.1 的 `internal_aliases` 逐项对应。
pub const ALIASES: &[(&str, &str)] = &[
    ("http", "httpfs"),
    ("https", "httpfs"),
    ("md", "motherduck"),
    ("mysql", "mysql_scanner"),
    ("odbc", "odbc_scanner"),
    ("s3", "httpfs"),
    ("postgres", "postgres_scanner"),
    ("sqlite", "sqlite_scanner"),
    ("sqlite3", "sqlite_scanner"),
    ("uc_catalog", "unity_catalog"),
];

/// 把任意写法（别名或真名）换成真名；不认识的原样返回（小写化后）。
///
/// 为什么返回值而不是借用：调用点常常拿着 `String` 或临时切片，
/// 返回 `String` 省掉所有生命周期纠缠（扩展名最长也就二十几个字节）。
pub fn canonical(name: &str) -> String {
    let lowered = name.trim().to_ascii_lowercase();
    ALIASES
        .iter()
        .find(|(alias, _)| *alias == lowered)
        .map(|(_, real)| (*real).to_string())
        .unwrap_or(lowered)
}

/// 两个写法是否指同一个扩展（都归一到真名再比）。
pub fn same(a: &str, b: &str) -> bool {
    canonical(a) == canonical(b)
}

#[cfg(test)]
mod tests {
    use super::{canonical, same, ALIASES};

    #[test]
    fn aliases_map_to_real_names() {
        assert_eq!(canonical("mysql"), "mysql_scanner");
        assert_eq!(canonical("postgres"), "postgres_scanner");
        assert_eq!(canonical("sqlite"), "sqlite_scanner");
        assert_eq!(canonical("sqlite3"), "sqlite_scanner");
        assert_eq!(canonical("http"), "httpfs");
        assert_eq!(canonical("s3"), "httpfs");
        assert_eq!(canonical("uc_catalog"), "unity_catalog");
    }

    #[test]
    fn real_names_pass_through_unchanged() {
        assert_eq!(canonical("mysql_scanner"), "mysql_scanner");
        assert_eq!(canonical("excel"), "excel");
        assert_eq!(canonical("oracle_scanner"), "oracle_scanner");
    }

    #[test]
    fn trims_and_lowercases() {
        assert_eq!(canonical("  MySQL  "), "mysql_scanner");
        assert_eq!(canonical("Postgres"), "postgres_scanner");
    }

    #[test]
    fn unknown_names_are_not_invented() {
        // 不认识的扩展名不改写：社区扩展的名字由社区目录决定，我们无权猜
        assert_eq!(canonical("some_community_ext"), "some_community_ext");
    }

    #[test]
    fn same_compares_canonically() {
        assert!(same("mysql", "mysql_scanner"));
        assert!(same("sqlite", "sqlite3"));
        assert!(!same("mysql", "postgres"));
    }

    #[test]
    fn alias_targets_are_not_themselves_aliases() {
        // 防止写出 A→B→C 的链：真名必须不是别名
        for (_, real) in ALIASES {
            assert!(
                !ALIASES.iter().any(|(alias, _)| alias == real),
                "真名 {real} 不应该同时是别名（会形成链）"
            );
        }
    }
}
