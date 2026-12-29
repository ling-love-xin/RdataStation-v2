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
    if words
        .iter()
        .any(|word| matches!(*word, "decimal" | "numeric"))
    {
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

/// 驱动类型名拆词（小写、按非字母数字切；`decimal(10,2)` → `["decimal","10","2"]` 的前身）
///
/// `text_column_decl` 与 [`needs_value_probe`] 共用同一套拆法：两处判「是不是四族」必须口径一致，
/// 否则会出现「判定要预检、预检却认不出族」的静默错位。
fn type_words(name: &str) -> Vec<String> {
    name.to_ascii_lowercase()
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

/// 这一列的值要不要**按声明类型逐值预检**（DECIMAL / DATE / TIME / TIMESTAMP 四族）。
///
/// 为什么需要这个判定：这四个族的「声明类型」与「文本形态」不是一一对应——`2026-13-01`
/// 能存进 `VARCHAR`，却存不进 `DATE`；`1.239` 进 `DECIMAL(10,2)` 会**静默舍入**。
/// 落表侧（`spill_rows`）与桥接侧（`materialize_cells`）必须在建表前确认每个非空值都能
/// 按声明解析，否则一格脏文本会让整份 append 失败（落表白丢）或让值被改。
///
/// `money` 不算：它的值文本带货币符号（PG `$1,234.56`），交给 `duckdb_decl` 的声明 + 上游整形。
pub fn needs_value_probe(driver_type: &str) -> bool {
    let name = driver_type.trim();
    if name.is_empty() {
        return false;
    }
    let words = type_words(name);
    let has = |word: &str| words.iter().any(|candidate| candidate == word);
    if has("money") {
        return false;
    }
    let is_decimal = has("decimal") || has("numeric");
    let is_timestamp_tz = has("timestamptz") || (has("timestamp") && has("zone"));
    let is_timestamp = has("timestamp") || has("datetime");
    let is_date = has("date");
    let is_time = has("time") || has("timetz");
    is_decimal || is_timestamp_tz || is_timestamp || is_date || is_time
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

/// 一列**文本承载**的值能不能安全落成驱动声明的类型；能就给出成形的 DuckDB 声明。
///
/// 与 [`duckdb_decl`] 的分工：那条只看**类型名**（落表 DDL 用），这条还要看**值**
/// （桥接 / 导出这类「值已经是文本、要按声明类型重新解析」的场景用）。
/// 差别是真实的：`CREATE TABLE (c DATE)` 配上文本 `2026-13-01` 会让整条 append 失败；
/// `DECIMAL(10,2)` 收到 `1.239` 则是**静默舍入**——两种都不能接受。
///
/// 只处理四族（`DECIMAL` / `DATE` / `TIME` / `TIMESTAMP`），其余返回 `None`
/// （调用方按 Arrow 类型 / 值本身的形态处理）：
/// - 带参数的十进制：整数位 ≤ `p - s` 且小数位 ≤ `s` 才给；
/// - 裸 `numeric` / `decimal`：按值探 `(p, s)`（[`decimal_decl_from_values`]）；
/// - 日期 / 时间 / 时间戳：每个非空值都要能按 ISO 规则解析。
///
/// `values` 只该含**非 NULL 且是文本**的格（调用方已在形状判定里筛过）；
/// 一个值都不给（全空列）返回 `None`——没有值要保真，别为一个空列改 schema。
pub fn text_column_decl<'a>(
    driver_type: &str,
    values: impl Iterator<Item = &'a str>,
) -> Option<String> {
    let name = driver_type.trim();
    if name.is_empty() {
        return None;
    }
    // 拆词与族判定同 [`needs_value_probe`] 一套（判「要不要预检」和「怎么预检」必须同口径）
    let words = type_words(name);
    let has = |word: &str| words.iter().any(|candidate| candidate == word);
    // `money` 不进这条：它的值文本带货币符号（PG `$1,234.56`），要交给 `duckdb_decl` 的
    // 声明 + 上游值整形，这里的十进制校验会一律判脏。
    let is_decimal = (has("decimal") || has("numeric")) && !has("money");
    // `timestamptz` 不含 `timestamp` 这个词（拆出来是一整个词），顺序先判带时区的
    let is_timestamp_tz = has("timestamptz") || (has("timestamp") && has("zone"));
    let is_timestamp = has("timestamp") || has("datetime");
    let is_date = has("date");
    let is_time = has("time") || has("timetz");
    if !is_decimal && !is_timestamp_tz && !is_timestamp && !is_date && !is_time {
        return None;
    }

    let mut seen = false;
    let (mut max_integer, mut max_scale) = (0u32, 0u32);
    for text in values {
        seen = true;
        if is_decimal {
            let (integer, scale) = measure_decimal_text(text)?;
            max_integer = max_integer.max(integer);
            max_scale = max_scale.max(scale);
        } else if is_timestamp_tz || is_timestamp {
            if !is_iso_timestamp(text) {
                return None;
            }
        } else if is_date {
            if !is_iso_date(text) {
                return None;
            }
        } else if !is_iso_time(text) {
            return None;
        }
    }
    if !seen {
        return None;
    }

    if is_decimal {
        return match paren_params(name) {
            Some((precision, scale)) => {
                if max_integer > precision.saturating_sub(scale) || max_scale > scale {
                    return None;
                }
                // `decimal_decl` 在 `p > 38` 时退 `VARCHAR`：那等于「不给声明」，返回 `None`
                decimal_decl(precision, scale)
                    .starts_with("DECIMAL")
                    .then(|| decimal_decl(precision, scale))
            }
            None => decimal_decl_from_values(max_integer, max_scale),
        };
    }
    if is_timestamp_tz {
        return Some("TIMESTAMP WITH TIME ZONE".to_string());
    }
    if is_timestamp {
        return Some("TIMESTAMP".to_string());
    }
    if is_date {
        return Some("DATE".to_string());
    }
    Some("TIME".to_string())
}

/// `YYYY-MM-DD`（严格 10 位 + chrono 真日期校验）
///
/// 桥接与导出共用这一条（导出原先是 `app::editor_result_io` 里的私有副本，
/// 2026-12-22 K10b 起收敛到这里，避免两处判定各自演化）。
pub fn is_iso_date(text: &str) -> bool {
    text.len() == 10 && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
}

/// `HH:MM:SS[.fraction][+HH[:MM]]`（时区后缀先剥掉再交给 chrono）
pub fn is_iso_time(text: &str) -> bool {
    let body = strip_timezone(text);
    chrono::NaiveTime::parse_from_str(body, "%H:%M:%S%.f").is_ok()
}

/// `YYYY-MM-DD[ T]HH:MM:SS[.fraction][+HH[:MM]]`
pub fn is_iso_timestamp(text: &str) -> bool {
    let Some((date, time)) = text.split_once(' ').or_else(|| text.split_once('T')) else {
        return false;
    };
    is_iso_date(date) && is_iso_time(time)
}

/// 时间文本里的时区后缀（`+00` / `+08:00` / `-05:30`）；时间本身不可能以 `-` 开头，
/// 所以从后往前找符号是安全的。
fn strip_timezone(text: &str) -> &str {
    match text.rfind(['+', '-']) {
        Some(position) if position > 0 => &text[..position],
        _ => text,
    }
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

    /// 值预检只覆盖四族（DECIMAL / DATE / TIME / TIMESTAMP），其余不预检。
    ///
    /// 这条与 [`text_column_decl`] 的族判定共用 [`type_words`]：两处口径必须一致，
    /// 否则会出现「判定要预检、预检却认不出族」的静默错位（一格脏值就让整份落表失败）。
    #[test]
    fn value_probe_covers_exactly_the_four_families() {
        for driver in [
            "numeric",
            "DECIMAL",
            "numeric(10,2)",
            "date",
            "datetime",
            "timestamp",
            "timestamp with time zone",
            "timestamptz",
            "time",
            "timetz",
        ] {
            assert!(needs_value_probe(driver), "`{driver}` 必须按值预检");
        }
        for driver in [
            "money",
            "int8",
            "bigint",
            "double precision",
            "varchar",
            "text",
            "boolean",
            "",
        ] {
            assert!(
                !needs_value_probe(driver),
                "`{driver}` 不该预检（声明与文本一一对应）"
            );
        }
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
        assert_eq!(
            decimal_decl_from_values(30, 10),
            None,
            "总宽 40 位，DuckDB 装不下"
        );
        assert_eq!(decimal_decl_from_values(0, 0), None, "没有值可量，不编精度");
    }

    /// 文本列带声明类型：**值预检通过才给**，否则 `None`（调用方退 `VARCHAR`）。
    ///
    /// 这条是 K10b 的核心判据——桥接建表 `APPEND` 时 DuckDB 会逐值重解析，
    /// 一个脏值就整份失败（或静默舍入），所以宁可提前判"不给声明"。
    #[test]
    fn text_column_decl_only_when_every_value_fits_the_declaration() {
        // 带参数的十进制：放得下就给，放不下就不给
        assert_eq!(
            text_column_decl("numeric(10,2)", ["12.34", "-0.50"].iter().copied()),
            Some("DECIMAL(10,2)".to_string())
        );
        assert_eq!(
            text_column_decl("numeric(3,2)", ["12.34"].iter().copied()),
            None,
            "整数位 2 位 > p-s，硬建表会静默舍入"
        );
        // 裸 `numeric`：按值探精度，探不出（科学计数法）就不给
        assert_eq!(
            text_column_decl("numeric", ["12.34", "0.5"].iter().copied()),
            Some("DECIMAL(4,2)".to_string())
        );
        assert_eq!(text_column_decl("numeric", ["1e5"].iter().copied()), None);
        // 日期时间：每个非空值都要能解析
        assert_eq!(
            text_column_decl("date", ["2026-12-22"].iter().copied()),
            Some("DATE".to_string())
        );
        assert_eq!(
            text_column_decl("date", ["2026-13-01"].iter().copied()),
            None
        );
        assert_eq!(
            text_column_decl("timestamptz", ["2026-12-22 10:00:00+08"].iter().copied()),
            Some("TIMESTAMP WITH TIME ZONE".to_string())
        );
        assert_eq!(
            text_column_decl("timestamp", ["2026-12-22 10:00:00.123"].iter().copied()),
            Some("TIMESTAMP".to_string())
        );
        assert_eq!(
            text_column_decl("time", ["10:00:00"].iter().copied()),
            Some("TIME".to_string())
        );
        assert_eq!(
            text_column_decl("time", ["838:59:59"].iter().copied()),
            None,
            "MySQL 超长时长装不进 TIME"
        );
        // 全空列与无关类型：不给（没有值要保真，别为空列改 schema）
        assert_eq!(text_column_decl("date", std::iter::empty()), None);
        assert_eq!(text_column_decl("text", ["x"].iter().copied()), None);
        assert_eq!(text_column_decl("", ["x"].iter().copied()), None);
    }
}
