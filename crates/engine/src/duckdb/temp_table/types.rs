//! 驱动类型名 → DuckDB 列类型（落表 DDL 的唯一翻译处）
//!
//! ## 为什么需要这一层
//!
//! K5b 之后 `QueryResult.column_types` 报的是**驱动原话**（PG `int8` / `numeric` /
//! `timestamptz` / `jsonb`，MySQL `bigint unsigned` / `mediumint` / `longtext`，
//! SQLite `DECIMAL(10,2)`），而落表路径是**把类型名原样拼进 `CREATE TABLE`** 的。
//! 直接拼会死（2026-12-04 真机取证，`spill_ddl_accepts_driver_type_names` 用例覆盖）：
//!
//! | 驱动报的名字 | DuckDB 的反应 |
//! |---|---|
//! | `money` / `name` / `year` / `set` | `Catalog Error: Type with name … does not exist` |
//! | `jsonb` | 同上（DuckDB 只有 `JSON`） |
//! | `inet` | 触发扩展自动装载失败（`install inet`） |
//! | `mediumint` / `tinytext` / `longtext` / `mediumblob` … | 同上，MySQL 独有宽度名 |
//! | `bigint unsigned` / `int unsigned` | `Parser Error: syntax error at or near "unsigned"` |
//! | `enum` | `Binder Error: ENUM type requires at least one argument` |
//! | `null` / 空串 | `Parser Error: Column … must have a type` |
//!
//! ## 翻译口径：**只准变宽、不准变窄**
//!
//! 落表是"给分析引擎用的副本"，不是权威存储。所以翻译只允许"能装下驱动那一侧全部取值"的
//! 方向：`int2/int4/int8/int` 统一 `BIGINT`（无符号再抬到 `HUGEINT`，容下 `u64` 上限），
//! `float/double/real` 统一 `DOUBLE`，文本族统一 `VARCHAR`，二进制族统一 `BLOB`。
//! **没有任何一条规则会把值降级成更窄的类型**——宁可让分析侧少一个 `SUM`，也不许它算错。
//!
//! 唯一需要"知道值"才能翻准的是**没有精度声明的十进制**（PG `numeric` 不带 typmod、
//! MySQL `decimal`、SQLite `NUMERIC`）：`DECIMAL(p,s)` 的 `p`/`s` 不在元数据里。
//! 这一档由调用方（`result_panel::store::source::spill_rows`）按实际取值探出 `(p,s)` 再传
//! 一个成形声明下来；本模块只提供 [`decimal_decl`] 这个收口，保证"探不出来时"也不撒谎。

/// 驱动类型名 → DuckDB 列类型声明（`CREATE TABLE ("c" <这里>)` 的那一段）。
///
/// 认得出就翻，认不出**统一 `VARCHAR`**：这是唯一"什么值都装得下、不会建表失败"的档位。
/// 不认还硬拼，代价是整份结果集落表失败、被迫退回内存（结果集没错，但永远进不了分析引擎）。
pub fn duckdb_decl(driver_type: &str) -> String {
    let name = driver_type.trim();
    if name.is_empty() {
        return "VARCHAR".to_string();
    }
    let lower = name.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .filter(|word| !word.is_empty())
        .collect();
    let unsigned = words.contains(&"unsigned");

    // 带参数的精度声明先处理（`DECIMAL(10,2)` / `NUMERIC(38,10)` / `VARCHAR(40)`）：
    // 括号里的参数要原样带进 DuckDB，不能因为词级匹配就丢掉。
    if let Some(params) = paren_params(name) {
        if words.contains(&"decimal") || words.contains(&"numeric") {
            let (precision, scale) = params;
            return decimal_decl(precision, scale);
        }
        // `VARCHAR(40)` / `CHAR(10)` / `BINARY(4)` 这类：宽度对 DuckDB 无意义（它不按宽度截断），
        // 统一落不带宽度的字符串/二进制，避免"声明 40 位、实际 60 位"时报错。
        if words.iter().any(|word| is_text_word(word)) {
            return "VARCHAR".to_string();
        }
        if words.iter().any(|word| is_binary_word(word)) {
            return "BLOB".to_string();
        }
        if words.contains(&"timestamp") || words.contains(&"datetime") {
            return "TIMESTAMP".to_string();
        }
    }

    // 布尔
    if words.iter().any(|word| matches!(*word, "bool" | "boolean")) {
        return "BOOLEAN".to_string();
    }
    // 整数族：无符号抬 `HUGEINT`（`BIGINT UNSIGNED` 上限 1.8e19 装不进 i64；
    // DuckDB 的 `HUGEINT` 是 128 位，装得下）。
    if words.iter().any(|word| is_integer_word(word)) {
        return if unsigned { "HUGEINT" } else { "BIGINT" }.to_string();
    }
    // 浮点族
    if words.iter().any(|word| is_float_word(word)) {
        return "DOUBLE".to_string();
    }
    // 定点小数：没带参数时**不许编一个精度**（编错就是静默舍入）。
    if words.iter().any(|word| matches!(*word, "decimal" | "numeric")) {
        // `money` 除外（见下），这里只可能是裸 `numeric` / `decimal`。
        return "VARCHAR".to_string();
    }
    if words.contains(&"money") {
        // PG `money` 的语义就是"两位小数的定点数"（`numeric(38,2)`），这个精度是类型自带的。
        return decimal_decl(38, 2);
    }
    // 时间族
    if words.contains(&"timestamptz") || (words.contains(&"timestamp") && words.contains(&"zone")) {
        // DuckDB 的 `TIMESTAMP WITH TIME ZONE` 存的是同一瞬时；显示口径由下游按 UTC 处理。
        return "TIMESTAMP WITH TIME ZONE".to_string();
    }
    if words.contains(&"timestamp") || words.contains(&"datetime") {
        return "TIMESTAMP".to_string();
    }
    if words.contains(&"date") {
        return "DATE".to_string();
    }
    if words.contains(&"time") || words.contains(&"timetz") {
        // 带时区的 `time` 在 DuckDB 只有 `TIME`：时间点本身不丢，偏移由值文本携带。
        return "TIME".to_string();
    }
    if words.contains(&"interval") {
        return "INTERVAL".to_string();
    }
    if words.contains(&"year") {
        // MySQL `YEAR` 是 1901–2155 的整数，落 `SMALLINT` 足够且能参与比较/求和。
        return "SMALLINT".to_string();
    }
    // 二进制族（含位串：`bit` / `varbit` 在 DuckDB 有原生 `BIT`，但落表后要的是"原样字节"）
    if words.iter().any(|word| is_binary_word(word)) {
        return "BLOB".to_string();
    }
    if words.contains(&"bit") || words.contains(&"varbit") {
        return "BIT".to_string();
    }
    // 结构 / 文本族（`jsonb` → `JSON`，其余一律 `VARCHAR`：`enum` / `set` / `geometry` /
    // `inet` / `name` / `bpchar` / `uuid` / 数组 / 复合类型，文本形态都装得下）
    if words.contains(&"json") || words.contains(&"jsonb") {
        return "JSON".to_string();
    }
    if words.contains(&"uuid") {
        return "UUID".to_string();
    }
    "VARCHAR".to_string()
}

/// `(precision, scale)` → `DECIMAL(p,s)`，宽度越界时退回 `VARCHAR`（宁可存文本，不许截断）。
///
/// DuckDB 的 `DECIMAL` 上限是 38 位总宽。`p > 38` 的声明在 DuckDB 侧根本建不出来，
/// 而**截断成 38 位**就是静默改值——这正是"不失真"红线。所以这里退成文本。
pub fn decimal_decl(precision: u32, scale: u32) -> String {
    if precision == 0 || precision > 38 {
        return "VARCHAR".to_string();
    }
    let scale = scale.min(precision);
    format!("DECIMAL({precision},{scale})")
}

/// 没有精度声明的十进制：**按实际取值探出来的 `(p, s)`** 收口。
///
/// 调用方扫过一遍列里的文本值（`spill` 时行本来就在内存里），把「整数位最多几位」
/// 与「小数位最多几位」交进来。探不出来（列里没有可解析的十进制文本）时返回 `None`，
/// 由调用方决定退回什么——本函数不替它编一个精度。
pub fn decimal_decl_from_values(max_integer_digits: u32, max_scale: u32) -> Option<String> {
    if max_integer_digits == 0 && max_scale == 0 {
        return None;
    }
    let precision = max_integer_digits + max_scale;
    // 整数部分就超过 38 位（或总宽越界）：DuckDB 装不下，交给调用方退文本。
    if precision == 0 || precision > 38 {
        return None;
    }
    Some(format!("DECIMAL({precision},{max_scale})"))
}

/// 这一档要不要"按值探精度"：只有裸 `decimal` / `numeric` / `NUMERIC` 需要。
///
/// `money` 不要（它的 scale 是类型自带的 2），带参数的声明也不要（精度已经在名字里）。
pub fn needs_decimal_probe(driver_type: &str) -> bool {
    let lower = driver_type.trim().to_ascii_lowercase();
    if lower.contains('(') {
        return false;
    }
    let words: Vec<&str> = lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    words
        .iter()
        .any(|word| matches!(*word, "decimal" | "numeric"))
        && !words.contains(&"money")
}

/// 从十进制文本里量出 `(整数位数, 小数位数)`，供 [`decimal_decl_from_values`] 聚合。
///
/// 只认"纯十进制数"（可选正负号、可选小数点、至少一位数字）；`1e5` 这种科学计数法
/// 与空串 / 非数字一律返回 `None`（不是"当作 0"——那会把精度量小，进而静默舍入）。
pub fn measure_decimal_text(text: &str) -> Option<(u32, u32)> {
    let body = text.trim();
    let body = body.strip_prefix(['-', '+']).unwrap_or(body);
    if body.is_empty() {
        return None;
    }
    let mut integer_digits = 0u32;
    let mut scale = 0u32;
    let mut seen_dot = false;
    let mut seen_digit = false;
    for ch in body.chars() {
        match ch {
            '.' if !seen_dot => seen_dot = true,
            '0'..='9' => {
                seen_digit = true;
                if seen_dot {
                    scale += 1;
                } else {
                    integer_digits += 1;
                }
            }
            _ => return None,
        }
    }
    if !seen_digit {
        return None;
    }
    // 整数位至少记 1（`0.5` 的整数部分是 `0`，也要占一位）
    Some((integer_digits.max(1), scale))
}

fn paren_params(name: &str) -> Option<(u32, u32)> {
    let start = name.find('(')?;
    let end = name[start..].find(')')? + start;
    let inner = &name[start + 1..end];
    let mut parts = inner.split(',').map(|part| part.trim().parse::<u32>().ok());
    let first = parts.next()??;
    let second = parts.next().flatten().unwrap_or(0);
    Some((first, second))
}

fn is_integer_word(word: &str) -> bool {
    matches!(
        word,
        "tinyint"
            | "smallint"
            | "mediumint"
            | "int"
            | "integer"
            | "bigint"
            | "int2"
            | "int4"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "serial"
            | "bigserial"
            | "smallserial"
            | "hugeint"
            | "oid"
    )
}

fn is_float_word(word: &str) -> bool {
    matches!(
        word,
        "float" | "float4" | "float8" | "float32" | "float64" | "double" | "real" | "precision"
    )
}

fn is_text_word(word: &str) -> bool {
    matches!(
        word,
        "varchar"
            | "nvarchar"
            | "char"
            | "bpchar"
            | "text"
            | "tinytext"
            | "mediumtext"
            | "longtext"
            | "name"
            | "citext"
            | "string"
            | "enum"
            | "set"
            | "inet"
            | "cidr"
            | "macaddr"
            | "geometry"
            | "point"
            | "null"
    )
}

fn is_binary_word(word: &str) -> bool {
    matches!(
        word,
        "bytea" | "blob" | "tinyblob" | "mediumblob" | "longblob" | "varbinary" | "binary"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 四库真会报出来的名字，翻译结果必须**能建表**且**不比驱动侧窄**。
    #[test]
    fn translates_every_driver_name_into_something_duckdb_knows() {
        let cases: &[(&str, &str)] = &[
            // PG
            ("bool", "BOOLEAN"),
            ("int2", "BIGINT"),
            ("int4", "BIGINT"),
            ("int8", "BIGINT"),
            ("float4", "DOUBLE"),
            ("float8", "DOUBLE"),
            ("money", "DECIMAL(38,2)"),
            ("text", "VARCHAR"),
            ("bpchar", "VARCHAR"),
            ("name", "VARCHAR"),
            ("timetz", "TIME"),
            ("timestamp", "TIMESTAMP"),
            ("timestamptz", "TIMESTAMP WITH TIME ZONE"),
            ("interval", "INTERVAL"),
            ("uuid", "UUID"),
            ("json", "JSON"),
            ("jsonb", "JSON"),
            ("bytea", "BLOB"),
            ("inet", "VARCHAR"),
            ("bit", "BIT"),
            ("oid", "BIGINT"),
            // MySQL
            ("tinyint", "BIGINT"),
            ("mediumint", "BIGINT"),
            ("int", "BIGINT"),
            ("bigint unsigned", "HUGEINT"),
            ("int unsigned", "HUGEINT"),
            ("double", "DOUBLE"),
            ("char", "VARCHAR"),
            ("longtext", "VARCHAR"),
            ("tinytext", "VARCHAR"),
            ("varbinary", "BLOB"),
            ("tinyblob", "BLOB"),
            ("mediumblob", "BLOB"),
            ("longblob", "BLOB"),
            ("datetime", "TIMESTAMP"),
            ("year", "SMALLINT"),
            ("enum", "VARCHAR"),
            ("set", "VARCHAR"),
            ("geometry", "VARCHAR"),
            ("null", "VARCHAR"),
            // SQLite（含带参）
            ("INTEGER", "BIGINT"),
            ("TEXT", "VARCHAR"),
            ("REAL", "DOUBLE"),
            ("BLOB", "BLOB"),
            ("DECIMAL(10,2)", "DECIMAL(10,2)"),
            ("VARCHAR(40)", "VARCHAR"),
            ("DATE", "DATE"),
            ("", "VARCHAR"),
        ];
        for (driver, expected) in cases {
            assert_eq!(
                duckdb_decl(driver),
                *expected,
                "`{driver}` 的落表类型不对（变窄就是失真，认不出就该退 VARCHAR）"
            );
        }
    }

    /// 精度越界不许截断：`DECIMAL(40,x)` 装不下就退文本。
    #[test]
    fn oversized_precision_falls_back_to_text_instead_of_truncating() {
        assert_eq!(decimal_decl(40, 10), "VARCHAR");
        assert_eq!(decimal_decl(0, 0), "VARCHAR");
        assert_eq!(decimal_decl(38, 40), "DECIMAL(38,38)");
    }

    /// 只有"裸十进制"要按值探精度；带参数的、`money` 都不要。
    #[test]
    fn only_bare_decimals_need_a_value_probe() {
        assert!(needs_decimal_probe("numeric"));
        assert!(needs_decimal_probe("DECIMAL"));
        assert!(!needs_decimal_probe("DECIMAL(10,2)"));
        assert!(!needs_decimal_probe("money"));
        assert!(!needs_decimal_probe("int8"));
        assert!(!needs_decimal_probe(""));
    }

    /// 文本量精度：整数位 / 小数位分别量，符号不算位数，科学计数法不猜。
    #[test]
    fn decimal_text_is_measured_not_guessed() {
        assert_eq!(measure_decimal_text("123.4500"), Some((3, 4)));
        assert_eq!(measure_decimal_text("-0.5"), Some((1, 1)));
        assert_eq!(measure_decimal_text("42"), Some((2, 0)));
        assert_eq!(measure_decimal_text("1e5"), None, "科学计数法不许猜");
        assert_eq!(measure_decimal_text(""), None);
        assert_eq!(measure_decimal_text("abc"), None);
    }

    /// 按值定标：整数位 + 小数位 = 总宽，越界交回 `None`（调用方退文本）。
    #[test]
    fn decimal_width_comes_from_values_and_never_exceeds_38() {
        assert_eq!(
            decimal_decl_from_values(28, 10),
            Some("DECIMAL(38,10)".to_string())
        );
        assert_eq!(
            decimal_decl_from_values(3, 4),
            Some("DECIMAL(7,4)".to_string())
        );
        assert_eq!(decimal_decl_from_values(30, 10), None, "总宽 40 位，DuckDB 装不下");
        assert_eq!(decimal_decl_from_values(0, 0), None, "没有值可量，不编精度");
    }
}
