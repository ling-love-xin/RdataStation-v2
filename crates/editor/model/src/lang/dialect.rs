// 责任: SQL 方言在**着色**这一维的取值（`HighlightPlan::Sql` 的载荷）与"状态栏方言 slug →
// 词法口径"的唯一映射。
//
// 为什么要有这个类型，而不是继续拿 `&'static str` 当载荷：
//   - 状态栏的方言是宿主注入的 `String` slug（18 可选 + 12 社区，`rds_sql::SqlDialect` 的名字），
//     而词法只认三档书写习惯（`#` 行注释 / 反引号标识符）。字符串一旦当载荷，两边各留一份
//     拼写（`pgsql` vs `postgres` vs `PostgreSQL`），改一处永远不知道另一处是否跟上；
//   - 放枚举后，`HighlightPlan` 的 `Copy` 不变，拼错在编译期就红；词法层只按语义分支，不再解析名字。
//
// 边界：这里只回答"这种写法算哪种引号/注释习惯"，**不**承担解析语义（`rds-sql` 的 18 档方言是
// 另一件事，model 不依赖它——门禁 ②）。认不出的 slug 一律按标准 SQL（`Generic`）。

/// SQL 词法方言（三档，只影响 `#` 行注释与反引号标识符）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SqlDialect {
    /// 标准 SQL / PG 系：不认 `#` 行注释、不认反引号（`postgres` / `oracle` / `mssql` / `athena` …）
    #[default]
    Generic,
    /// MySQL 系：`#` 行注释 + 反引号标识符（`mysql` / `mariadb` / `tidb`）
    MySql,
    /// SQLite 系：反引号标识符、不认 `#`（`sqlite` / `duckdb`）
    Sqlite,
}

impl SqlDialect {
    /// 状态栏方言 slug → 词法档（唯一映射点；大小写与首尾空白都不敏感）
    pub fn from_slug(slug: &str) -> Self {
        match slug.trim().to_ascii_lowercase().as_str() {
            "mysql" | "mariadb" | "tidb" => Self::MySql,
            "sqlite" | "duckdb" => Self::Sqlite,
            _ => Self::Generic,
        }
    }

    /// `#` 开头算行注释（只有 MySQL 系）
    pub const fn hash_comment(self) -> bool {
        matches!(self, Self::MySql)
    }

    /// 反引号当标识符引号（MySQL / SQLite 系）
    pub const fn backtick_ident(self) -> bool {
        matches!(self, Self::MySql | Self::Sqlite)
    }
}

#[cfg(test)]
mod tests {
    use super::SqlDialect;

    #[test]
    fn slug_maps_to_the_three_lexical_buckets() {
        assert_eq!(SqlDialect::from_slug("mysql"), SqlDialect::MySql);
        assert_eq!(SqlDialect::from_slug("MariaDB"), SqlDialect::MySql);
        assert_eq!(SqlDialect::from_slug(" tidb "), SqlDialect::MySql);
        assert_eq!(SqlDialect::from_slug("duckdb"), SqlDialect::Sqlite);
        assert_eq!(SqlDialect::from_slug("sqlite"), SqlDialect::Sqlite);
        // 认不出按标准 SQL：PostgreSQL 的 `#` 不是注释，反引号也不是引号
        assert_eq!(SqlDialect::from_slug("postgres"), SqlDialect::Generic);
        assert_eq!(SqlDialect::from_slug("athena"), SqlDialect::Generic);
        assert_eq!(SqlDialect::from_slug(""), SqlDialect::Generic);
    }

    #[test]
    fn flavor_flags_follow_the_bucket() {
        assert!(SqlDialect::MySql.hash_comment());
        assert!(!SqlDialect::Sqlite.hash_comment());
        assert!(!SqlDialect::Generic.hash_comment());
        assert!(SqlDialect::MySql.backtick_ident());
        assert!(SqlDialect::Sqlite.backtick_ident());
        assert!(!SqlDialect::Generic.backtick_ident());
    }
}
