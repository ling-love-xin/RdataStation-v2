// 责任: 结果区「需要宿主 I/O 的几条」(M7-3-4b-2b-2)——导出落盘、引用页取外键、引用页定位目标表、
//       值另存文件、值在外部程序中打开。
//
// 为什么这三条不留在面板里：面板只向下依赖（`result_panel` 不认识 `engine` / `database`），
// 而这三件事各要一样面板拿不到的东西——
// - **导出落盘**要一个系统保存对话框（`rfd` 只在工作台那层）→ 经 `ExportPathPort` 注入；
// - **取外键**要连接身份与 `MetadataService`（`database` crate）→ 连接 id 只在宿主手里；
// - **定位目标表**要导航树的 `request_reveal` 队列（工作台那层）→ 经 `RevealObjectPort` 注入；
// - **值另存 / 外部打开**要保存对话框与系统默认程序（都只有宿主那层有）→ 前者复用
//   `ExportPathPort`，后者本模块自己起进程。
//
// 三条口径写死在这里：
// 1. **编码是纯函数、落盘走流式**：先给定路径，再边编码边写（正文不整份驻内存）；用户取消
//    就什么都不写（不产出半截文件）；写失败只报一句人话，不留残片处理。
// 2. **取数不在 UI 线程 await**：外键查询放 `background_executor`，回来经
//    `ResultPanel::set_references` 回填（与导航 M4 同一纪律）。
// 3. **驱动读不到外键时静默成「无引用」**（DBeaver `ReferencesResultsContainer.java:347-350`
//    原文即「References or FKs may be unsupported by current database」，那边只 `log.debug`）；
//    只有本仓自身原因（未绑定连接）才落 `Failed` 给用户看。

use editor_model::contract::exec::FetchDirective;
use result_panel::export::{self, ExportFormat, RowKey};
use std::io::Write;
use result_panel::references::{keys_from_constraints, ReferencesState};
use result_panel::store::{ColumnKind, ColumnType, ResultEntry, Rows};

use crate::editor_result_view::EditorResultHost;

/// 导出准备的纯结果：`(正文, 扩展名, 默认文件名 stem, 行数)`。
///
/// 单独成纯函数是为了能逐条断言：格式支持面、缺键时的回绝、表名猜不出时的回退，
/// 都在测试里钉死，不靠 UI 手点。
///
/// 生产路径已改成流式写盘（[`write_text_export`]，正文不整份驻内存）；这个“编成 String”
/// 的形态只给测试逐字断言用（`cfg(test)`），别再接线到导出。
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct ExportBody {
    /// 要写进文件的全部文本
    pub body: String,
    /// 扩展名（不含点）
    pub extension: &'static str,
    /// 默认文件名（不带扩展名；工作台拼 `<stem>.<extension>` 给对话框预填）
    pub stem: String,
    /// 正文覆盖多少行（提示文案用）
    pub rows: usize,
}

/// DuckDB 导出每批转多少行（峰值 ≈ 这批的 JSON 值，约 10k × 列数 × 几十字节）
const DUCK_EXPORT_BATCH: usize = 10_000;
/// 含 BLOB 列时的每批行数：一个 1 MiB 的内联字节转成十六进制就是 2 MiB，
/// 64 行封顶约 128 MiB 的临时 JSON，不把 10k 行的二进制一次摊在堆上。
const DUCK_EXPORT_BLOB_BATCH: usize = 64;

/// 默认文件名去掉扩展名（`default_file_name` 已带 `.csv` 之类）后的 stem。
pub(crate) fn export_stem(entry: &ResultEntry, index: usize, format: ExportFormat) -> String {
    let file_stem = export::default_file_name(Some(entry.sql.as_str()), index, format);
    file_stem
        .rsplit_once('.')
        .map(|(head, _)| head.to_string())
        .unwrap_or(file_stem)
}

/// 【G/M】DuckDB 导出计划：列名、列类型、列序、每列的 JSON 形态。
///
/// 为什么拆成计划 + 分块：整份 `duckdb_view_rows` 会把全部行转成 `Vec<Vec<serde_json::Value>>`
/// （1M 行 × 20 列全在堆上），而建造临时表只需要**列类型**、灌数只需要**一批行**。
/// 计划扫 typed 行两遍（只看非 NULL，不分配字符串），之后每批现转现灌。
pub(crate) struct DuckExportPlan {
    /// 数据列序（DuckDB 建表用；导出与渲染解耦，这里是 SQL 逻辑序）
    pub columns: Vec<String>,
    /// 每列在 DuckDB 里的声明类型（`BIGINT` / `DOUBLE` / `BOOLEAN` / `VARCHAR`）
    pub types: Vec<String>,
    /// `COPY` 前的投影：有类型保真目标时把 VARCHAR 列 `CAST` 成 DECIMAL / DATE / TIME / TIMESTAMP；
    /// `None` = 直接 `SELECT *`。
    pub select: Option<String>,
    order: Vec<usize>,
    shapes: Vec<DuckShape>,
    /// 这批计划里是否有 BLOB 列（有则降低每批行数，二进制内联字节 × 批量不能失控）
    binary: bool,
}

impl DuckExportPlan {
    /// 按计划选批量：普通列 10k，含 BLOB 降到 64（见 `DUCK_EXPORT_BLOB_BATCH`）。
    pub(crate) fn batch_rows(&self) -> usize {
        if self.binary {
            DUCK_EXPORT_BLOB_BATCH
        } else {
            DUCK_EXPORT_BATCH
        }
    }
}

/// 口径：
/// - **NULL → JSON null**（`CellValue::Null` 或位图判空，两条来源都认）；
/// - **整列同族才给真类型**：一列非 NULL 值全是 `Int` / 有限 `Float` → 数字，
///   全是 `Bool` → 布尔；其余（含 `Text` 混排 / `Bytes` / 非有限浮点）一律字符串 → `VARCHAR`；
/// - 数字列里出现过 `Float` 就声明 `DOUBLE`（`Int` 由 DuckDB 自动升宽，不丢值）；
/// - `order[i]` = 视图第 `i` 列对应的数据列下标（隐藏列也在内，只调序不删列）；
///   越界项丢弃，全部越界时退回数据序。
pub(crate) fn duckdb_export_plan(
    rows: &result_panel::store::Rows,
    names: &[String],
    order: &[usize],
    column_types: &[Option<ColumnType>],
    format: ExportFormat,
) -> DuckExportPlan {
    let allow_binary = matches!(format, ExportFormat::Parquet);
    let allow_json = matches!(format, ExportFormat::Parquet);
    let order: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&column| column < names.len())
        .collect();
    let order = if order.is_empty() {
        (0..names.len()).collect()
    } else {
        order
    };
    let columns: Vec<String> = order
        .iter()
        .map(|&column| names[column].clone())
        .collect();
    let shapes = column_shapes(rows, &order, allow_binary);
    let types: Vec<String> = order
        .iter()
        .zip(&shapes)
        .map(|(&column, shape)| column_type(rows, column, *shape))
        .collect();
    // 类型保真：驱动报的类型名（`numeric(38,10)` / `date` / `timestamptz`）已经在这里，
    // 但值在临时表里是 VARCHAR。COPY 时按类型名 CAST 一次，让 Parquet / XLSX 的 schema
    // 带上真实类型；值不是一个能无损落进该类型的规范文本时就不 CAST（宁可 VARCHAR，
    // 也不能让导出因为一格脏文本整单失败）。
    let targets: Vec<Option<String>> = order
        .iter()
        .map(|&column| {
            column_types
                .get(column)
                .and_then(|kind| kind.as_ref())
                .and_then(|kind| cast_target(rows, column, kind, allow_json))
        })
        .collect();
    let select = targets.iter().any(Option::is_some).then(|| {
        order
            .iter()
            .zip(columns.iter())
            .zip(targets.iter())
            .map(|((_column, name), target)| {
                let quoted = quote_ident(name);
                match target {
                    Some(target) => format!(
                        "CAST({quoted} AS {target}) AS {quoted}"
                    ),
                    None => quoted,
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    });
    let shapes_has_binary = shapes
        .iter()
        .any(|shape| matches!(shape, DuckShape::Binary));
    DuckExportPlan {
        columns,
        types,
        select,
        order,
        shapes,
        binary: shapes_has_binary,
    }
}

/// 一列能不能在导出时 CAST 到驱动声明的类型，以及 CAST 的具体目标。
///
/// 只对**驱动已声明语义类型、且值全是规范文本**的列给目标：
/// - `DECIMAL`：从类型名取精度/标度；每个值都必须是纯十进制文本，且整数位/小数位放得下
///   （放不下就不 CAST——宁可保留原样，也不让 DuckDB 静默舍入）；
/// - `DATE` / `TIME` / `TIMESTAMP`：每个值都要能被 chrono 解析（含时区的按 `TIMETZ` /
///   `TIMESTAMPTZ`）；`TIME` 的 MySQL 时长（`838:59:59`）解析不了，自然回落 VARCHAR；
/// - 其余类型（含 JSON / BINARY / 整数浮点）不在这里处理：整数浮点建表时已经是真类型。
fn cast_target(
    rows: &result_panel::store::Rows,
    column: usize,
    ty: &ColumnType,
    allow_json: bool,
) -> Option<String> {
    let name = ty.name.to_ascii_lowercase();
    match ty.kind {
        ColumnKind::Decimal => decimal_cast(rows, column, &name),
        ColumnKind::Date => {
            values_are_text(rows, column, is_iso_date).then(|| "DATE".to_string())
        }
        ColumnKind::Time => {
            let target = if name.contains("timetz") || name.contains("with time zone") {
                "TIMETZ"
            } else {
                "TIME"
            };
            values_are_text(rows, column, is_iso_time).then(|| target.to_string())
        }
        ColumnKind::Timestamp => {
            let target = if name.contains("timestamptz") || name.contains("with time zone") {
                "TIMESTAMPTZ"
            } else {
                "TIMESTAMP"
            };
            values_are_text(rows, column, is_iso_timestamp).then(|| target.to_string())
        }
        // JSON 只在 Parquet 档给逻辑类型：XLSX 没有 JSON 语义，仍是文本。
        // 每个非 NULL 值都必须能被 serde_json 解析，否则整列不 CAST。
        ColumnKind::Json => {
            (allow_json && values_are_text(rows, column, is_json_text))
                .then(|| "JSON".to_string())
        }
        _ => None,
    }
}

fn is_json_text(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text).is_ok()
}

/// 这一列的非 NULL 值是否**全是文本**且都满足 `pred`；全 NULL 的列返回 `false`
/// （没有值要保真，别为一个空列改 schema）。
fn values_are_text(
    rows: &result_panel::store::Rows,
    column: usize,
    pred: impl Fn(&str) -> bool,
) -> bool {
    use cell::CellValue;
    let mut seen = false;
    for row in 0..rows.len() {
        match rows.cell(row, column) {
            None | Some(CellValue::Null) => continue,
            Some(CellValue::Text(text)) => {
                if !pred(text) {
                    return false;
                }
                seen = true;
            }
            Some(_) => return false,
        }
    }
    seen
}

/// 定点小数列 → `DECIMAL(p,s)`；精度/标度优先用驱动给的，没给就按值的实际位数算。
///
/// 只在**所有值都能无损落进目标**时给 CAST：
/// - 有声明精度时，整数位 ≤ `p - s`、小数位 ≤ `s`（多一位就可能在 CAST 时静默舍入）；
/// - 没声明精度时，`整数位 + 小数位 ≤ 38`（DuckDB 上限），标度取实际最大小数位。
fn decimal_cast(
    rows: &result_panel::store::Rows,
    column: usize,
    type_name: &str,
) -> Option<String> {
    use cell::CellValue;
    let declared = precision_scale(type_name);
    let mut max_integer = 0usize;
    let mut max_fraction = 0usize;
    let mut seen = false;
    for row in 0..rows.len() {
        let text = match rows.cell(row, column) {
            None | Some(CellValue::Null) => continue,
            Some(CellValue::Text(text)) => text.as_str(),
            Some(_) => return None,
        };
        let (integer_digits, fraction_digits) = decimal_digits(text)?;
        max_integer = max_integer.max(integer_digits);
        max_fraction = max_fraction.max(fraction_digits);
        seen = true;
    }
    if !seen {
        return None;
    }
    let (precision, scale) = match declared {
        Some((precision, scale)) => {
            if max_integer > precision.saturating_sub(scale) || max_fraction > scale {
                return None;
            }
            (precision, scale)
        }
        None => {
            let precision = (max_integer + max_fraction).max(1);
            if precision > 38 {
                return None;
            }
            (precision, max_fraction.min(precision))
        }
    };
    Some(format!("DECIMAL({},{})", precision, scale))
}

/// 类型名里的 `(precision, scale)`（`numeric(38,10)` / `NUMBER(38,0)` / `decimal(10)`）。
/// 精度超过 DuckDB 上限 38 或标度大于精度时不返回，让调用方按实际位数另算。
fn precision_scale(type_name: &str) -> Option<(usize, usize)> {
    let open = type_name.find('(')?;
    let close = type_name[open..].find(')')? + open;
    let inner = &type_name[open + 1..close];
    let mut parts = inner.split(',');
    let precision: usize = parts.next()?.trim().parse().ok()?;
    let scale: usize = parts
        .next()
        .map(|part| part.trim().parse().ok())
        .unwrap_or(Some(0))?;
    (precision <= 38 && scale <= precision).then_some((precision, scale))
}

/// 纯十进制文本的（整数位, 小数位）：可选正负号、数字、至多一个小数点；不接受指数/千分位。
fn decimal_digits(text: &str) -> Option<(usize, usize)> {
    let body = text
        .strip_prefix('+')
        .or_else(|| text.strip_prefix('-'))
        .unwrap_or(text);
    if body.is_empty() {
        return None;
    }
    let (integer, fraction) = match body.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (body, None),
    };
    if !integer.chars().all(|ch| ch.is_ascii_digit())
        || fraction.is_some_and(|part| !part.chars().all(|ch| ch.is_ascii_digit()))
        || integer.is_empty() && fraction.is_none()
        || fraction.is_some_and(|part| part.is_empty() && integer.is_empty())
    {
        return None;
    }
    if integer.is_empty() && fraction.is_none() {
        return None;
    }
    let significant_integer = integer.trim_start_matches('0').len();
    Some((significant_integer, fraction.map(str::len).unwrap_or(0)))
}

/// `YYYY-MM-DD`（严格 10 位 + chrono 真日期校验）
fn is_iso_date(text: &str) -> bool {
    text.len() == 10 && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
}

/// `HH:MM:SS[.fraction][+HH[:MM]]`（时区后缀先剥掉再交给 chrono）
fn is_iso_time(text: &str) -> bool {
    let body = strip_timezone(text);
    chrono::NaiveTime::parse_from_str(body, "%H:%M:%S%.f").is_ok()
}

/// `YYYY-MM-DD[ T]HH:MM:SS[.fraction][+HH[:MM]]`
fn is_iso_timestamp(text: &str) -> bool {
    let Some((date, time)) = text
        .split_once(' ')
        .or_else(|| text.split_once('T'))
    else {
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

/// DuckDB 标识符（列名可能带引号 / 空格 / 中文）
fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// 一列的 DuckDB 声明类型（形态已定：混族一律 Text → VARCHAR）
fn column_type(
    rows: &result_panel::store::Rows,
    column: usize,
    shape: DuckShape,
) -> String {
    use cell::CellValue;
    match shape {
        DuckShape::Bool => "BOOLEAN".to_string(),
        DuckShape::Text => "VARCHAR".to_string(),
        DuckShape::Binary => "BLOB".to_string(),
        DuckShape::Number => {
            for row in 0..rows.len() {
                match rows.cell(row, column) {
                    Some(CellValue::Int(_)) => return "BIGINT".to_string(),
                    Some(CellValue::Float(_)) => return "DOUBLE".to_string(),
                    _ => {}
                }
            }
            "VARCHAR".to_string()
        }
    }
}

/// 计划里第 `start` 行起的 `len` 行转成 DuckDB 建表要的 JSON 行（**只物化这一批**）。
pub(crate) fn duckdb_rows_chunk(
    rows: &result_panel::store::Rows,
    nulls: &shared::NullBits,
    plan: &DuckExportPlan,
    start: usize,
    len: usize,
) -> Vec<Vec<serde_json::Value>> {
    let end = start.saturating_add(len).min(rows.len());
    (start..end)
        .map(|row| {
            plan.order
                .iter()
                .zip(&plan.shapes)
                .map(|(&column, shape)| json_cell(rows, nulls, row, column, *shape))
                .collect()
        })
        .collect()
}

/// 一列在 DuckDB 建表里的形态（**只看非 NULL 值**；混族一律退回文本）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DuckShape {
    Number,
    Bool,
    Text,
    /// 整列都是带内联字节的 BLOB（只有 Parquet 导出允许：XLSX 扩展不认 BLOB）
    Binary,
}

fn column_shapes(
    rows: &result_panel::store::Rows,
    order: &[usize],
    allow_binary: bool,
) -> Vec<DuckShape> {
    use cell::CellValue;
    order
        .iter()
        .map(|&column| {
            let mut shape = None;
            for row in 0..rows.len() {
                match rows.cell(row, column) {
                    None | Some(CellValue::Null) => continue,
                    Some(value) => {
                        let this = match value {
                            CellValue::Int(_) => DuckShape::Number,
                            CellValue::Float(float) if float.is_finite() => DuckShape::Number,
                            CellValue::Bool(_) => DuckShape::Bool,
                            CellValue::Bytes(blob)
                                if allow_binary && blob.inline().is_some() =>
                            {
                                DuckShape::Binary
                            }
                            _ => DuckShape::Text,
                        };
                        shape = match shape {
                            None => Some(this),
                            Some(previous) if previous == this => Some(previous),
                            // 混族（Text / 非有限浮点 / 超阈值 BLOB）→ 整列按文本，避免推断翻车
                            Some(_) => return DuckShape::Text,
                        };
                    }
                }
            }
            shape.unwrap_or(DuckShape::Text)
        })
        .collect()
}

fn json_cell(
    rows: &result_panel::store::Rows,
    nulls: &shared::NullBits,
    row: usize,
    column: usize,
    shape: DuckShape,
) -> serde_json::Value {
    use cell::CellValue;
    let text = rows.text_at(row, column).unwrap_or_default();
    let cell = rows.cell(row, column);
    let is_null = cell.map(|value| value.is_null()).unwrap_or(true)
        || nulls.is_null(row, column, &text);
    if is_null {
        return serde_json::Value::Null;
    }
    match (shape, cell) {
        (DuckShape::Number, Some(CellValue::Int(value))) => {
            serde_json::Value::Number(serde_json::Number::from(*value))
        }
        (DuckShape::Number, Some(CellValue::Float(value))) => serde_json::Number::from_f64(*value)
            .map(serde_json::Value::Number)
            .unwrap_or_else(|| serde_json::Value::String(text)),
        (DuckShape::Bool, Some(CellValue::Bool(value))) => serde_json::Value::Bool(*value),
        (DuckShape::Binary, Some(CellValue::Bytes(blob))) => match blob.inline() {
            Some(bytes) => serde_json::json!({ "$rds_blob_hex": hex_bytes(bytes) }),
            // 形态已保证内联；这里只防两遍扫描之间被换掉（退回文本，不造空 BLOB）
            None => serde_json::Value::String(text),
        },
        _ => serde_json::Value::String(text),
    }
}

/// 字节 → `0x…` 十六进制（BLOB 导出哨兵；与 `BlobRef` 的 wire 只传长度不同，
/// 这条路径本来就要把字节交给 DuckDB，绕不开一份十六进制文本）。
fn hex_bytes(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(2 + bytes.len() * 2);
    text.push_str("0x");
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(text, "{byte:02x}");
    }
    text
}
/// 把一份结果编码成**文本**导出正文（CSV / JSON / INSERT / SQL Updates / WHERE）。
///
/// 支持面（如实）：
/// - CSV / JSON / INSERT / WHERE 子句：纯文本，**本版可导出**；
/// - SQL Updates：要键列（`ResultEntry::key_columns`），没探测到就回绝——猜键列去 `UPDATE`
///   的代价是改错行，宁可不出文件；
/// - Parquet / XLSX 不在本函数：它们走 DuckDB 临时表 + `COPY`（见 `export_result` 的
///   DuckDB 分支），这里仍回绝，防止有人误调纯编码层拿到空正文。
///
/// **导出口径与渲染解耦**：列序取 SQL 结果的逻辑序（`entry.columns`），不看网格调序、
/// 隐藏列、滚动位置，也不看未提交的编辑 overlay——导出的是这份结果集本身。
#[cfg(test)]
pub(crate) fn export_body(
    entry: &ResultEntry,
    format: ExportFormat,
    index: usize,
) -> Result<ExportBody, String> {
    if !entry.has_grid() {
        return Err("这份结果没有可导出的网格（失败 / 写语句结果没有行）".to_string());
    }
    let stem = export::default_table_name(Some(entry.sql.as_str()), index);
    let stem_only = export_stem(entry, index, format);

    let body = match format {
        ExportFormat::Csv | ExportFormat::Json | ExportFormat::WhereClause => {
            export::encode(entry, format, "")
        }
        ExportFormat::Insert => export::encode(entry, format, &stem),
        ExportFormat::SqlUpdates => {
            let Some(key) = entry
                .key_columns
                .as_ref()
                .and_then(|columns| RowKey::new(columns.clone()))
            else {
                return Err(
                    "这份结果没拿到键列（哪几列能唯一定位一行），UPDATE 语句不知道 WHERE 什么；\
                     先刷新一次结果让行定位依据探测跑一遍"
                        .to_string(),
                );
            };
            export::encode_typed(entry, ExportFormat::SqlUpdates, &stem, Some(&key))
        }
        ExportFormat::Parquet | ExportFormat::Xlsx => {
            return Err(format!(
                "{} 导出要走 DuckDB 临时表 `COPY`（列式 / OOXML 拼不出来），结果区尚未接这条通道；\
                 可用 CSV / JSON / INSERT / SQL 文本几档",
                format.label()
            ));
        }
    };
    Ok(ExportBody {
        body,
        extension: format.extension(),
        stem: stem_only,
        rows: entry.row_count(),
    })
}

/// 「在树中定位」用的对象引用：目录层本仓暂不解析（与取外键同口径传空串）。
fn table_object(
    connection: &str,
    schema: &str,
    table: &str,
) -> engine::ObjectRef {
    engine::ObjectRef::table(connection, "" /* catalog */, schema, table)
}

/// 把面板给的建议文件名拆成 `(stem, 扩展名)`——保存对话框的预填按这两段拼。
///
/// 面板 [`result_panel::ports::ValuePayload::default_name`] 一定带扩展名（值形态决定的），
/// 但它是**只在面板层算得出**的事实，宿主不能假设：拆不出来时退回整名 + `txt` 过滤档，
/// 宁可多给一个过滤选项，也不给一个空字符串当扩展名（`add_filter("")` 在各平台行为不一）。
pub(crate) fn split_value_name(default_name: &str) -> (String, String) {
    match default_name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
            (stem.to_string(), extension.to_string())
        }
        _ => (default_name.to_string(), "txt".to_string()),
    }
}

/// 临时文件名清洗（对齐旧宿主 `host/results/export.rs:14-32`）：去掉目录分隔符与 Windows
/// 非法字符，剥掉开头的点（防 `../../etc/passwd` 这类穿越写成隐藏文件）。
pub(crate) fn external_file_name(default_name: &str) -> String {
    let cleaned: String = default_name
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(character, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_string();
    // 只剩分隔符替换出来的 `_`（如 `../` → `_`）也算没名字
    if cleaned.is_empty() || cleaned.trim_matches('_').is_empty() {
        "value.bin".to_string()
    } else {
        cleaned
    }
}

/// 用系统默认程序打开一个本地文件（宿主侧副作用，不进 render 路径）。
///
/// Windows 走 `cmd /C start "" <path>` 并用 `CREATE_NO_WINDOW` 藏掉控制台闪窗；
/// macOS `open`、Linux `xdg-open`——与旧宿主 `host/results/export.rs:38-76` 同一口径。
fn open_with_default_app(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let status = std::process::Command::new("cmd")
            .arg("/C")
            .arg("start")
            .arg("")
            .arg(path)
            .creation_flags(CREATE_NO_WINDOW)
            .status()?;
        return if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!("cmd start 退出码 {status}")))
        };
    }
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("open").arg(path).status()?;
        return if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!("open 退出码 {status}")))
        };
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let status = std::process::Command::new("xdg-open").arg(path).status()?;
        return if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!("xdg-open 退出码 {status}")))
        };
    }
    #[allow(unreachable_code)]
    Err(std::io::Error::other("当前平台不支持外部程序打开"))
}

/// 全量导出的取数事实：只读 SQL 重执行所需的最小一组。
struct FullFetch {
    document: editor_model::ids::DocumentId,
    connection: String,
    sql: String,
    key_columns: Option<Vec<String>>,
}

/// 重执行只读 SQL，取回**全部**结果（引擎闸门 `FetchAllBudget` 仍生效）。
///
/// 导出与结果区的抓取是两条路：结果区那 500 行只是窗口；导出要的是 SQL 的完整结果。
/// 写语句不允许重执行（会二次写入），这条只对只读查询开放（调用方先判 `is_read_only`）。
fn refetch_full(fetch: FullFetch) -> Result<ResultEntry, String> {
    use editor_services::sql::executor::SqlGateway;

    let gateway = crate::editor_ports::WorkbenchSqlGateway::new()
        .map_err(|error| error.message().to_string())?;
    let outcome = gateway
        .query_directed(
            &fetch.connection,
            &fetch.sql,
            FetchDirective::everything(),
            // 【K5-②】主人给文档：超阈值的结果**取数时就直接落本地表**，导出走
            // `COPY (SELECT * FROM <表>)`——百万行不经过 Rust 堆，内存与结果集总量无关。
            // 小结果照旧留在内存档（落表有固定开销，不值得为几百行建表）。
            fetch.document.as_str(),
        )
        .map_err(|error| error.message().to_string())?;
    let (columns, rows, truncated, _fetch) = outcome.table.into_parts();
    let names: Vec<String> = columns.iter().map(|column| column.name().to_string()).collect();
    let types: Vec<String> = columns
        .iter()
        .map(|column| column.type_name().to_string())
        .collect();
    let buffer = Rows::from_matrix(rows);
    let nulls = buffer.null_bits();
    let mut entry = ResultEntry::success_cells(
        fetch.document,
        fetch.sql,
        0,
        truncated,
        names,
        buffer,
    )
    .with_nulls(nulls)
    .with_column_types(&types)
    .with_connection(Some(fetch.connection));
    // 取数时已落表：载荷是空的，结果集直接指向那张表（列序一致，见 `adopt_spill` 契约）
    if let Some(spill) = outcome.spill {
        entry.adopt_spill(spill.table, spill.rows);
    }
    entry.key_columns = fetch.key_columns;
    Ok(entry)
}

/// 文本档的流式写盘：边编码边写 `BufWriter`，正文不整份驻内存。
///
/// 与 [`export_body`] 同一份编码逻辑（那边是“编成 String”，这里写到文件）：
/// 表格名 / 键列口径一致，调用方只管给路径。
fn write_text_export(
    entry: &ResultEntry,
    format: ExportFormat,
    index: usize,
    path: &std::path::Path,
) -> Result<usize, String> {
    if !entry.has_grid() {
        return Err("这份结果没有可导出的网格（失败 / 写语句结果没有行）".to_string());
    }
    let table = export::default_table_name(Some(entry.sql.as_str()), index);
    let key = match format {
        ExportFormat::SqlUpdates => {
            let Some(key) = entry
                .key_columns
                .as_ref()
                .and_then(|columns| RowKey::new(columns.clone()))
            else {
                return Err(
                    "这份结果没拿到键列（哪几列能唯一定位一行），UPDATE 语句不知道 WHERE 什么；\
                     先刷新一次结果让行定位依据探测跑一遍"
                        .to_string(),
                );
            };
            Some(key)
        }
        _ => None,
    };
    let file = std::fs::File::create(path).map_err(|error| error.to_string())?;
    let mut out = std::io::BufWriter::new(file);
    export::encode_typed_to(entry, format, &table, key.as_ref(), &mut out)
        .map_err(|error| error.to_string())?;
    out.flush().map_err(|error| error.to_string())?;
    Ok(entry.row_count())
}

/// 把一份「无渲染关系」的条目写进目标格式：文本档流式写盘，文件格式走 DuckDB `COPY`。
fn write_full_export(
    entry: &ResultEntry,
    format: ExportFormat,
    index: usize,
    path: &std::path::Path,
    options: &result_panel::export::ExportSettings,
) -> Result<usize, String> {
    if format.is_duckdb_backed() {
        let duckdb_format = match format {
            ExportFormat::Csv => {
                engine::services::execution_service::DuckDbExportFormat::Csv
            }
            ExportFormat::Json => {
                engine::services::execution_service::DuckDbExportFormat::Json
            }
            ExportFormat::Parquet => {
                engine::services::execution_service::DuckDbExportFormat::Parquet
            }
            ExportFormat::Xlsx => engine::services::execution_service::DuckDbExportFormat::Xlsx,
            _ => return Err(format!("{} 不走 DuckDB 导出", format.label())),
        };
        let extra = options.copy_fragment();
        let extra = if extra.is_empty() { None } else { Some(extra.as_slice()) };
        // 【K5-②】结果已在本地表里（取数时超阈值落的）：直接 COPY 现成表，**零搬运**——
        // 不把表读回 Rust 堆再灌一遍临时表（那是同一份数据在大结果上搬两趟）
        if let Some(table) = entry.source().spill_table() {
            let stats =
                engine::services::execution_service::export_existing_table_via_duckdb_with(
                    table,
                    entry.row_count(),
                    path,
                    duckdb_format,
                    extra,
                )
                .map_err(|error| error.to_string())?;
            return Ok(stats.rows as usize);
        }
        // 【D1a-2c】边界物化：内存档页共享 clone（不搬字节）
        let rows = entry.materialized_rows().map_err(|error| error.to_string())?;
        let plan = duckdb_export_plan(
            &rows,
            &entry.columns,
            &[],
            &entry.column_types,
            format,
        );
        let stats = engine::services::execution_service::export_rows_via_duckdb_batched_with(
            &plan.columns,
            &plan.types,
            rows.len(),
            plan.batch_rows(),
            |start, len| duckdb_rows_chunk(&rows, &entry.nulls, &plan, start, len),
            path,
            duckdb_format,
            plan.select.as_deref(),
            extra,
        )
        .map_err(|error| error.to_string())?;
        return Ok(stats.rows as usize);
    }
    write_text_export(entry, format, index, path)
}

impl EditorResultHost {
    /// 导出当前结果集（`Export{format, all}`）：取全量 → 编码 → 选路径 → 一次写盘。
    ///
    /// 口径（2026-12-02 定稿）：**导出的是 SQL 的结果集本身，与渲染无关**——列序取 SQL 逻辑序，
    /// 隐藏列 / 列序调整 / 滚动 / 未提交编辑都不影响；结果区没抓到的行也要在文件里，
    /// 因此只读 SQL 且 `has_more` 时先重执行取全量（[`Self::spawn_full_export`]）。
    /// 写语句不能重跑（二次写入），那类结果只能以已抓行为界。
    pub(crate) fn export_result(
        &mut self,
        format: ExportFormat,
        all: bool,
        options: &result_panel::export::ExportSettings,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let document = self.document(cx);
        // 【I】导出口径再收紧：导出的是 **SQL 的结果集本身**，与结果区抓了多少行无关。
        // 结果区那 500 行只是窗口；只读 SQL 在这里重执行一次取全量（写语句不重跑，见下）。
        if self.spawn_full_export(document.clone(), format, options, window, cx) {
            return;
        }
        // 【H】导出口径与渲染解耦：不看网格列序 / 隐藏 / 滚动，列序取 SQL 结果逻辑序
        // 【G】CSV / JSON / Parquet / XLSX：结果行灌 DuckDB 临时表 → `COPY` 落盘（不在 UI 线程做）
        if format.is_duckdb_backed() {
            self.export_via_duckdb(document, format, all, options, window, cx);
            return;
        }
        let index = {
            let store = self.store.borrow();
            store.store().active_index(&document).unwrap_or(0)
        };
        let prepared: Result<(String, &'static str, bool, ResultEntry), String> = {
            let store = self.store.borrow();
            match crate::editor_result_exec::active_entry(&store, &document) {
                Some(entry) if entry.has_grid() => Ok((
                    export_stem(entry, index, format),
                    format.extension(),
                    entry.has_more,
                    entry.clone(),
                )),
                Some(entry) => {
                    // 与 `export_body` 的早期回绝同一套口径：没网格 / 没键列就别让用户选路径
                    if format == ExportFormat::SqlUpdates && entry.key_columns.is_none() {
                        Err(
                            "这份结果没拿到键列（哪几列能唯一定位一行），UPDATE 语句不知道 WHERE 什么；\
                             先刷新一次结果让行定位依据探测跑一遍"
                                .to_string(),
                        )
                    } else {
                        Err("这份结果没有可导出的网格（失败 / 写语句结果没有行）".to_string())
                    }
                }
                None => Err("这份文档还没有结果集".to_string()),
            }
        };
        let (stem, extension, has_more, entry) = match prepared {
            Ok(value) => value,
            Err(reason) => {
                self.panel.update(cx, |panel, cx| panel.set_notice(Some(reason), cx));
                return;
            }
        };
        if all && has_more {
            self.panel.update(cx, |panel, cx| {
                panel.set_notice(
                    Some(
                        "这份结果来自写语句（或没记连接），不能重执行取全量；导出只能以已抓取的行为界"
                            .to_string(),
                    ),
                    cx,
                );
            });
            return;
        }
        let Some(picker) = self.export_path.clone() else {
            self.panel.update(cx, |panel, cx| {
                panel.set_notice(Some("宿主未接入保存对话框，导出没落盘".to_string()), cx);
            });
            return;
        };
        // 用户在对话框里取消：`None` → 什么都不写，也不报错（取消不是失败）。
        let Some(path) = picker(&stem, extension, window, cx) else {
            return;
        };
        match write_text_export(&entry, format, index, &path) {
            Ok(rows) => {
                let shown = path.display().to_string();
                tracing::debug!(path = %shown, rows = %rows, format = format.label(), "editor: 结果集已导出");
                self.panel.update(cx, |panel, cx| {
                    panel.set_notice(
                        Some(format!("已导出 {} 行 → {shown}", rows)),
                        cx,
                    );
                });
            }
            Err(error) => {
                let shown = path.display().to_string();
                tracing::debug!(path = %shown, %error, "editor: 结果集写盘失败");
                self.panel.update(cx, |panel, cx| {
                    panel.set_notice(Some(format!("写文件失败（{shown}）：{error}")), cx);
                });
            }
        }
    }

    /// 按导出形态挑对话框（K5d-3）：目录形态（分区 / 多文件）走文件夹选择，其余走保存文件。
    ///
    /// 返回 `Ok(None)` = 用户取消（不是错误）；`Err` = 端口未装配（调用方转成面板提示，不假装写完）。
    ///
    /// **目录形态把路径补成以 `/` 结尾**：DuckDB 的 `COPY … TO` 靠末尾分隔符认「这是目录」，
    /// 不补就会把目录名当文件名、写成一个同名文件（`PARTITION_BY` 也随之失效）。
    fn export_target_path(
        &self,
        stem: &str,
        format: ExportFormat,
        options: &result_panel::export::ExportSettings,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::App,
    ) -> Result<Option<std::path::PathBuf>, &'static str> {
        if options.writes_multiple_files() {
            let Some(picker) = self.export_dir.clone() else {
                return Err("宿主未接入目录选择，多文件导出没落盘");
            };
            Ok(picker(stem, window, cx).map(|dir| {
                let mut text = dir.display().to_string().replace('\\', "/");
                if !text.ends_with('/') {
                    text.push('/');
                }
                std::path::PathBuf::from(text)
            }))
        } else {
            let Some(picker) = self.export_path.clone() else {
                return Err("宿主未接入保存对话框，导出没落盘");
            };
            Ok(picker(stem, format.extension(), window, cx))
        }
    }

    /// 【I】只读 SQL 且结果区还有未抓取的段：重执行一次取全量再导出。
    ///
    /// 返回 `true` = 这条导出已由这里接管（成功 / 失败都不再走「已抓行」路径）；
    /// 返回 `false` = 不适用（已抓全 / 写语句 / 没连接），交给原路径。
    ///
    /// 为什么写语句不重跑：`INSERT ... RETURNING`、`UPDATE ... RETURNING` 再执行一次会二次写入，
    /// 用户要的是「这份结果」，不是「再跑一遍」；那类结果只能以已抓行为界，并在提示里说清楚。
    fn spawn_full_export(
        &mut self,
        document: editor_model::ids::DocumentId,
        format: ExportFormat,
        options: &result_panel::export::ExportSettings,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> bool {
        let prepared = {
            let store = self.store.borrow();
            let index = store.store().active_index(&document).unwrap_or(0);
            match crate::editor_result_exec::active_entry(&store, &document) {
                Some(entry)
                    if entry.has_more
                        && entry.is_read_only()
                        && entry.has_grid()
                        && entry.connection.is_some() =>
                {
                    Some((
                        FullFetch {
                            document: document.clone(),
                            connection: entry.connection.clone().unwrap_or_default(),
                            sql: entry.sql.clone(),
                            key_columns: entry.key_columns.clone(),
                        },
                        export_stem(entry, index, format),
                        index,
                    ))
                }
                _ => None,
            }
        };
        let Some((fetch, stem, index)) = prepared else {
            return false;
        };
        let path = match self.export_target_path(&stem, format, options, window, cx) {
            Ok(Some(path)) => path,
            // 用户取消：不是错误，不弹提示
            Ok(None) => return true,
            Err(reason) => {
                self.panel.update(cx, |panel, cx| {
                    panel.set_notice(Some(reason.to_string()), cx);
                });
                return true;
            }
        };
        let shown = path.display().to_string();
        tracing::debug!(path = %shown, sql = %fetch.sql, format = format.label(), "editor: 结果集导出改为重执行取全量");
        let panel = self.panel.clone();
        let executor = cx.background_executor().clone();
        let format_for_log = format;
        let options_for_job = options.clone();
        cx.spawn(async move |_this, cx| {
            let job = executor.spawn(async move {
                let entry = refetch_full(fetch)?;
                let rows = write_full_export(&entry, format, index, &path, &options_for_job)?;
                Ok::<_, String>((rows, entry.truncated))
            });
            let message = match job.await {
                Ok((rows, truncated)) => {
                    let tail = if truncated {
                        "（达到引擎取数上限，结果已截断）"
                    } else {
                        ""
                    };
                    format!(
                        "已导出 {rows} 行（SQL 全量，{}） → {shown}{tail}",
                        format_for_log.label()
                    )
                }
                Err(error) => format!("导出失败（{shown}）：{error}"),
            };
            panel.update(cx, |panel, cx| panel.set_notice(Some(message), cx));
        })
        .detach();
        true
    }

    /// 【G】文件格式（CSV / JSON / Parquet / XLSX）：结果行 → DuckDB 临时表 → `COPY` 落盘
    /// （后台线程，不在 UI 线程）。
    ///
    /// 与文本档的分工：文本档在 UI 线程纯编码 + 一次写；这几档要建表 + 扩展（XLSX），
    /// 走 `engine` 的 `export_rows_via_duckdb`（临时表成败都收、不静默联网装扩展）。
    /// **导出口径与渲染解耦**：列序取 SQL 结果逻辑序（不正序过滤），行值 NULL 走 JSON
    /// `null`；整列同族才给真类型（见 [`duckdb_export_plan`]）；行按批现转现灌，不整份物化。
    /// `options` 是用户在导出参数窗里改出来的 `COPY` 附加项。
    fn export_via_duckdb(
        &mut self,
        document: editor_model::ids::DocumentId,
        format: ExportFormat,
        all: bool,
        options: &result_panel::export::ExportSettings,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let prepared = {
            let store = self.store.borrow();
            let index = store.store().active_index(&document).unwrap_or(0);
            match crate::editor_result_exec::active_entry(&store, &document) {
                Some(entry) if entry.has_grid() => Some((
                    // 【D1a-2c】只搬来源句柄（内存档 O(1) 引用计数；落表档是表句柄）；
                    // 整表读回放到后台任务里，不占 UI 线程
                    entry.source().clone(),
                    entry.nulls.clone(),
                    entry.columns.clone(),
                    entry.column_types.clone(),
                    entry.has_more,
                    export_stem(entry, index, format),
                    entry.row_count(),
                    // 【K5-②】落表档的现成表名：有它就直接 `COPY`，不把表读回 Rust 堆
                    entry.source().spill_table().map(|table| table.to_string()),
                )),
                _ => None,
            }
        };
        let Some((
            source,
            nulls,
            columns,
            column_types,
            has_more,
            stem,
            row_count,
            spill_table,
        )) = prepared
        else {
            self.panel.update(cx, |panel, cx| {
                panel.set_notice(
                    Some("这份结果没有可导出的网格（失败 / 写语句结果没有行）".to_string()),
                    cx,
                );
            });
            return;
        };
        if all && has_more {
            self.panel.update(cx, |panel, cx| {
                panel.set_notice(
                    Some(
                        "这份结果来自写语句（或没记连接），不能重执行取全量；导出只能以已抓取的行为界"
                            .to_string(),
                    ),
                    cx,
                );
            });
            return;
        }
        let path = match self.export_target_path(&stem, format, options, window, cx) {
            Ok(Some(path)) => path,
            // 用户取消：不是错误，不弹提示
            Ok(None) => return,
            Err(reason) => {
                self.panel.update(cx, |panel, cx| {
                    panel.set_notice(Some(reason.to_string()), cx);
                });
                return;
            }
        };
        let duckdb_format = match format {
            ExportFormat::Csv => engine::services::execution_service::DuckDbExportFormat::Csv,
            ExportFormat::Json => engine::services::execution_service::DuckDbExportFormat::Json,
            ExportFormat::Parquet => engine::services::execution_service::DuckDbExportFormat::Parquet,
            ExportFormat::Xlsx => engine::services::execution_service::DuckDbExportFormat::Xlsx,
            // 调用方只在 `is_duckdb_backed` 为真时进来；其余档是编码 bug，不是数据问题
            _ => {
                self.panel.update(cx, |panel, cx| {
                    panel.set_notice(Some(format!("{} 不走 DuckDB 导出", format.label())), cx);
                });
                return;
            }
        };
        let shown = path.display().to_string();
        let shown_for_log = shown.clone();
        let panel = self.panel.clone();
        let executor = cx.background_executor().clone();
        let extra = options.copy_fragment();
        cx.spawn(async move |_this, cx| {
            // 建 JSON 行 + 建表 + COPY 全在后台线程：大结果集不该卡 UI
            let job = executor.spawn(async move {
                let extra = if extra.is_empty() { None } else { Some(extra.as_slice()) };
                // 【K5-②】落表档：表本来就在本地 DuckDB 里，直接 `COPY` 走
                // （边扫边写，不把百万行读回 Rust 堆）
                if let Some(table) = spill_table {
                    return engine::services::execution_service::export_existing_table_via_duckdb_with(
                        &table,
                        row_count,
                        &path,
                        duckdb_format,
                        extra,
                    );
                }
                // 内存档：整份行只是引用计数 clone，按批喂 DuckDB
                let rows = source.materialize()?;
                let plan = duckdb_export_plan(
                    &rows,
                    &columns,
                    &[],
                    &column_types,
                    format,
                );
                let row_count = rows.len();
                engine::services::execution_service::export_rows_via_duckdb_batched_with(
                    &plan.columns,
                    &plan.types,
                    row_count,
                    plan.batch_rows(),
                    |start, len| duckdb_rows_chunk(&rows, &nulls, &plan, start, len),
                    &path,
                    duckdb_format,
                    plan.select.as_deref(),
                    extra,
                )
            });
            let outcome = job.await;
            let message = match outcome {
                Ok(stats) => format!(
                    "已导出 {} 行 → {shown}（{}，{} ms）",
                    stats.rows,
                    format.label(),
                    stats.elapsed_ms
                ),
                Err(error) => format!("导出失败（{shown}）：{error}"),
            };
            panel.update(cx, |panel, cx| panel.set_notice(Some(message), cx));
        })
        .detach();
        tracing::debug!(path = %shown_for_log, rows = row_count, format = format.label(), "editor: 结果集导出已交给 DuckDB");
    }

    /// 取当前结果来源表的外键清单（`LoadReferences`），后台跑、回来回填面板。
    ///
    /// 面板已经把状态置成 `Loading`（`begin_references_load`），这里只负责把结果落到
    /// `Loaded` / `Failed`；两种失败处理口径见文件头第 3 条。
    pub(crate) fn load_references(
        &mut self,
        schema: String,
        table: String,
        visible_columns: Vec<String>,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let document = self.document(cx);
        let connection = {
            let store = self.store.borrow();
            crate::editor_result_exec::active_entry(&store, &document)
                .and_then(|entry| entry.connection.clone())
        };
        let Some(connection) = connection else {
            // 本仓自身原因（不是驱动不支持）：给用户一句能去修的话
            self.panel.update(cx, |panel, cx| {
                panel.set_references(
                    ReferencesState::Failed("未绑定连接，读不到外键".to_string()),
                    cx,
                );
            });
            return;
        };

        let panel = self.panel.clone();
        let executor = cx.background_executor().clone();
        let metadata = database::metadata_service::MetadataService::new(
            engine::get_connection_manager().clone(),
        );
        let table_for_log = table.clone();
        cx.spawn(async move |_this, cx| {
            // 连接身份 / schema / 表都在后台任务里用，不占 UI 线程
            let query = executor.spawn(async move {
                metadata
                    .list_constraints(&connection, "", &schema, &table)
                    .await
            });
            let state = match query.await {
                Ok(constraints) => {
                    ReferencesState::Loaded(keys_from_constraints(&constraints, &visible_columns))
                }
                Err(error) => {
                    // 驱动不支持外键 → 按 DBeaver 口径静默成「无引用」，只记 debug
                    tracing::debug!(
                        table = %table_for_log,
                        "【引用页】读外键失败，按 DBeaver 口径当作无引用：{error}"
                    );
                    ReferencesState::Loaded(Vec::new())
                }
            };
            panel.update(cx, |panel, cx| panel.set_references(state, cx));
        })
        .detach();
    }

    /// 把引用目标表在导航树里定位出来（`OpenReferenceTarget`）。
    ///
    /// 与 Quick Open 的「在树中定位」同一条端口：只入队 `request_reveal`，
    /// 导航面板下一帧消费；本次宿主不直接操作导航实体。
    pub(crate) fn open_reference_target(
        &mut self,
        schema: String,
        table: String,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let document = self.document(cx);
        let connection = {
            let store = self.store.borrow();
            crate::editor_result_exec::active_entry(&store, &document)
                .and_then(|entry| entry.connection.clone())
        };
        let Some(connection) = connection else {
            self.panel.update(cx, |panel, cx| {
                panel.set_notice(Some("未绑定连接，无法定位目标表".to_string()), cx);
            });
            return;
        };
        let Some(port) = self.reveal_object.clone() else {
            self.panel.update(cx, |panel, cx| {
                panel.set_notice(Some("宿主未接入导航定位".to_string()), cx);
            });
            return;
        };
        port(table_object(&connection, &schema, &table));
    }

    /// 值详情页「保存至文件…」（`SaveValue`）：字节与建议名由面板按值形态算好
    /// （`ResultPanel::selected_value_payload`），宿主只选路径 + 写盘。
    ///
    /// 与导出同一口径：先拿到载荷再问路径（用户取消就什么都不写，不产出半截文件）。
    pub(crate) fn save_selected_value(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let payload = {
            let panel = self.panel.read(cx);
            panel.selected_value_payload(cx)
        };
        let Some(payload) = payload else {
            self.panel.update(cx, |panel, cx| {
                panel.set_notice(
                    Some("先选中一个有值的单元格再保存值（NULL / 行号槽没有内容）".to_string()),
                    cx,
                );
            });
            return;
        };
        let Some(picker) = self.export_path.clone() else {
            self.panel.update(cx, |panel, cx| {
                panel.set_notice(Some("保存值未接入（宿主未注入路径选择器）".to_string()), cx);
            });
            return;
        };
        let (stem, extension) = split_value_name(&payload.default_name);
        let Some(path) = picker(&stem, &extension, window, cx) else {
            // 用户取消：不是错误，不弹提示（与导出 / 另存为同口径）
            return;
        };
        match std::fs::write(&path, &payload.bytes) {
            Ok(()) => {
                let shown = path.display().to_string();
                self.panel.update(cx, |panel, cx| {
                    panel.set_notice(Some(format!("已保存值到 {shown}")), cx);
                });
            }
            Err(error) => {
                self.panel.update(cx, |panel, cx| {
                    panel.set_notice(Some(format!("保存值失败：{error}")), cx);
                });
            }
        }
    }

    /// 值详情页「在外部程序中打开」（`OpenValueExternally`）：落临时文件 → 唤起系统默认程序。
    ///
    /// 与「保存至文件」的区别是**不选路径**：写进会话临时目录，不打扰用户；
    /// 失败（写盘 / 唤起）只提示，不改任何结果集状态。
    pub(crate) fn open_selected_value_externally(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let payload = {
            let panel = self.panel.read(cx);
            panel.selected_value_payload(cx)
        };
        let Some(payload) = payload else {
            self.panel.update(cx, |panel, cx| {
                panel.set_notice(
                    Some(
                        "先选中一个有值的单元格再在外部程序打开（NULL / 行号槽没有内容）"
                            .to_string(),
                    ),
                    cx,
                );
            });
            return;
        };
        let dir = std::env::temp_dir().join("rds-value-preview");
        if let Err(error) = std::fs::create_dir_all(&dir) {
            self.panel.update(cx, |panel, cx| {
                panel.set_notice(Some(format!("创建临时目录失败：{error}")), cx);
            });
            return;
        }
        let path = dir.join(external_file_name(&payload.default_name));
        if let Err(error) = std::fs::write(&path, &payload.bytes) {
            self.panel.update(cx, |panel, cx| {
                panel.set_notice(Some(format!("写临时文件失败：{error}")), cx);
            });
            return;
        }
        match open_with_default_app(&path) {
            Ok(()) => {
                let shown = path.display().to_string();
                self.panel.update(cx, |panel, cx| {
                    panel.set_notice(Some(format!("已在外部程序中打开 {shown}")), cx);
                });
            }
            Err(error) => {
                self.panel.update(cx, |panel, cx| {
                    panel.set_notice(Some(format!("打开外部程序失败：{error}")), cx);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // 安全模式：显式列举（避免与 gpui-kit 测试宏冲突）
    use super::{
        duckdb_export_plan, duckdb_rows_chunk, export_body, external_file_name, split_value_name,
        table_object, write_text_export,
    };
    use editor_model::ids::DocumentId;
    use result_panel::export::ExportFormat;
    use result_panel::store::ResultEntry;

    fn entry(sql: &str, columns: &[&str], rows: Vec<Vec<&str>>) -> ResultEntry {
        ResultEntry::success(
            DocumentId::new("d1"),
            sql.to_string(),
            3,
            false,
            columns.iter().map(|column| column.to_string()).collect(),
            rows.into_iter()
                .map(|row| row.into_iter().map(str::to_string).collect())
                .collect(),
        )
    }

    /// 【N】流式写盘与「编成 String」逐字节一致：导出正文不再整份驻内存，但内容不能变
    #[test]
    fn stream_export_writes_the_same_bytes_as_encode() {
        let entry = entry(
            "SELECT * FROM orders",
            &["id", "name", "note"],
            vec![
                vec!["1", "a", ""],
                vec!["2", "b", "x,y"],
                vec!["3", "c", "NULL"],
            ],
        );
        let body = export_body(&entry, ExportFormat::Csv, 1).expect("CSV 应当能导出");
        let path = std::env::temp_dir().join(format!(
            "rds_stream_export_{}_{}.csv",
            std::process::id(),
            std::line!()
        ));
        let rows = write_text_export(&entry, ExportFormat::Csv, 1, &path)
            .expect("流式写盘应当成功");
        let written = std::fs::read_to_string(&path).expect("读回刚写的文件");
        std::fs::remove_file(&path).ok();
        assert_eq!(rows, body.rows, "行数口径一致");
        assert_eq!(written, body.body, "流式写出的字节与编码器完全一致");
    }

    /// CSV 导出：表名从 SQL 里猜、扩展名按格式给、正文按展示文本逐行
    #[test]
    fn csv_export_uses_table_name_and_rows() {
        let entry = entry(
            "SELECT * FROM orders",
            &["id", "name"],
            vec![vec!["1", "a"], vec!["2", "b"]],
        );
        let body = export_body(&entry, ExportFormat::Csv, 1).expect("CSV 应当能导出");
        assert_eq!(body.stem, "orders");
        assert_eq!(body.extension, "csv");
        assert_eq!(body.rows, 2);
        assert!(body.body.contains("id,name"), "表头在正文里：{}", body.body);
        assert!(body.body.contains("1,a"));
    }

    /// 【G】DuckDB 导出的行：按显示列序、NULL 走 JSON null、整列同族给真类型
    #[test]
    fn duckdb_rows_follow_view_order_and_keep_nulls() {
        use cell::CellValue;
        use result_panel::store::Rows;
        use shared::Value;
        // 文本入口（历史回执）：值全按 Text 收 → 数值列也是 VARCHAR
        let entry = entry(
            "SELECT * FROM orders",
            &["id", "name", "note"],
            vec![vec!["1", "a", "NULL"], vec!["2", "b", "note"]],
        )
        .with_nulls(shared::NullBits::from_values(&[
            vec![
                Value::Text("1".to_string()),
                Value::Text("a".to_string()),
                Value::Null,
            ],
            vec![
                Value::Text("2".to_string()),
                Value::Text("b".to_string()),
                Value::Text("note".to_string()),
            ],
        ]));
        let plan = duckdb_export_plan(
            &entry.memory_rows().cloned().expect("内存档"),
            &entry.columns,
            &[2, 0, 1],
            &[],
            ExportFormat::Csv,
        );
        let rows = duckdb_rows_chunk(&entry.memory_rows().cloned().expect("内存档"), &entry.nulls, &plan, 0, entry.row_count());
        assert_eq!(plan.columns, vec!["note", "id", "name"], "列名按显示序");
        assert_eq!(plan.types, vec!["VARCHAR", "VARCHAR", "VARCHAR"], "全文本列不给假类型");
        assert_eq!(rows[0][0], serde_json::Value::Null, "真 NULL → JSON null");
        assert_eq!(rows[0][1], serde_json::Value::String("1".to_string()));
        assert_eq!(rows[1][0], serde_json::Value::String("note".to_string()));
        assert_eq!(rows[1][2], serde_json::Value::String("b".to_string()));

        // typed 入口：整列 Int → JSON number（Parquet / XLSX 里是真数值）
        let typed = ResultEntry::success_cells(
            DocumentId::new("d2"),
            "SELECT * FROM t".to_string(),
            3,
            false,
            vec!["n".to_string(), "s".to_string()],
            Rows::from_matrix(vec![
                vec![CellValue::Int(10), CellValue::Text("x".to_string())],
                vec![CellValue::Int(9), CellValue::Null],
            ]),
        );
        let plan = duckdb_export_plan(&typed.memory_rows().cloned().expect("内存档"), &typed.columns, &[], &[], ExportFormat::Csv);
        let rows = duckdb_rows_chunk(&typed.memory_rows().cloned().expect("内存档"), &typed.nulls, &plan, 0, typed.row_count());
        assert_eq!(plan.types, vec!["BIGINT", "VARCHAR"], "Int 列真类型");
        assert_eq!(rows[0][0], serde_json::json!(10), "Int 落 JSON number");
        assert_eq!(rows[1][1], serde_json::Value::Null, "typed NULL 也是 null");
        assert_eq!(rows[0][1], serde_json::Value::String("x".to_string()));
    }

    /// 类型保真：驱动声明了 DECIMAL / 时间类型、值又是规范文本 → COPY 前按类型 CAST；
    /// 值不规矩（千分位）就整列回落 VARCHAR，不让导出失败、也不让 DuckDB 静默舍入。
    #[test]
    fn duckdb_plan_casts_declared_types_only_when_values_fit() {
        use cell::CellValue;
        use result_panel::store::Rows;

        let typed = ResultEntry::success_cells(
            DocumentId::new("d3"),
            "SELECT amount, d, t, ts FROM t".to_string(),
            4,
            false,
            vec![
                "amount".to_string(),
                "d".to_string(),
                "t".to_string(),
                "ts".to_string(),
            ],
            Rows::from_matrix(vec![
                vec![
                    CellValue::Text("12.34".to_string()),
                    CellValue::Text("2026-07-02".to_string()),
                    CellValue::Text("10:00:00".to_string()),
                    CellValue::Text("2026-07-02 10:00:00+00".to_string()),
                ],
                vec![
                    CellValue::Text("0.50".to_string()),
                    CellValue::Null,
                    CellValue::Null,
                    CellValue::Text("2026-07-02 11:30:00.123+00".to_string()),
                ],
            ]),
        )
        .with_column_types(&[
            "numeric(10,2)".to_string(),
            "date".to_string(),
            "time".to_string(),
            "timestamptz".to_string(),
        ]);
        let plan = duckdb_export_plan(&typed.memory_rows().cloned().expect("内存档"), &typed.columns, &[], &typed.column_types, ExportFormat::Parquet);
        let select = plan.select.as_deref().expect("四列都能无损 CAST");
        assert!(select.contains("CAST(\"amount\" AS DECIMAL(10,2)) AS \"amount\""));
        assert!(select.contains("CAST(\"d\" AS DATE) AS \"d\""));
        assert!(select.contains("CAST(\"t\" AS TIME) AS \"t\""));
        assert!(select.contains("CAST(\"ts\" AS TIMESTAMPTZ) AS \"ts\""));
        assert_eq!(
            plan.types,
            vec!["VARCHAR", "VARCHAR", "VARCHAR", "VARCHAR"],
            "临时表仍是文本，CAST 只发生在 COPY 的投影里"
        );

        // 千分位（PG money / 本地化文本）不是规范十进制 → 整列不 CAST
        let dirty = ResultEntry::success_cells(
            DocumentId::new("d4"),
            "SELECT amount FROM t".to_string(),
            1,
            false,
            vec!["amount".to_string()],
            Rows::from_matrix(vec![vec![CellValue::Text("1,234.00".to_string())]]),
        )
        .with_column_types(&["numeric(10,2)".to_string()]);
        let plan = duckdb_export_plan(&dirty.memory_rows().cloned().expect("内存档"), &dirty.columns, &[], &dirty.column_types, ExportFormat::Parquet);
        assert!(plan.select.is_none(), "值放不进 DECIMAL 就保留 VARCHAR");

        // 整数位超过声明精度也不能 CAST（否则 123456789.00 会在 DECIMAL(10,2) 静默舍入）
        let overflow = ResultEntry::success_cells(
            DocumentId::new("d5"),
            "SELECT amount FROM t".to_string(),
            1,
            false,
            vec!["amount".to_string()],
            Rows::from_matrix(vec![vec![CellValue::Text("123456789.00".to_string())]]),
        )
        .with_column_types(&["numeric(10,2)".to_string()]);
        let plan = duckdb_export_plan(&overflow.memory_rows().cloned().expect("内存档"), &overflow.columns, &[], &overflow.column_types, ExportFormat::Parquet);
        assert!(plan.select.is_none(), "放不下就不 CAST");
    }

    /// 【Z】JSON 列只在 Parquet 档 CAST 成 JSON：值必须逐个能被 serde_json 解析；
    /// XLSX 没有 JSON 语义，仍是文本；有一格脏文本就整列不 CAST。
    #[test]
    fn json_columns_cast_only_for_parquet_and_valid_values() {
        use cell::CellValue;
        use result_panel::store::Rows;

        let entry = ResultEntry::success_cells(
            DocumentId::new("d8"),
            "SELECT doc FROM t".to_string(),
            1,
            false,
            vec!["doc".to_string()],
            Rows::from_matrix(vec![
                vec![CellValue::Text("{\"a\":1}".to_string())],
                vec![CellValue::Text("[1,2]".to_string())],
                vec![CellValue::Null],
            ]),
        )
        .with_column_types(&["json".to_string()]);
        let plan = duckdb_export_plan(
            &entry.memory_rows().cloned().expect("内存档"),
            &entry.columns,
            &[],
            &entry.column_types,
            ExportFormat::Parquet,
        );
        assert!(plan
            .select
            .as_deref()
            .is_some_and(|select| select.contains("CAST(\"doc\" AS JSON) AS \"doc\"")));

        let xlsx = duckdb_export_plan(
            &entry.memory_rows().cloned().expect("内存档"),
            &entry.columns,
            &[],
            &entry.column_types,
            ExportFormat::Xlsx,
        );
        assert!(xlsx.select.is_none(), "XLSX 不给 JSON 逻辑类型");

        let dirty = ResultEntry::success_cells(
            DocumentId::new("d9"),
            "SELECT doc FROM t".to_string(),
            1,
            false,
            vec!["doc".to_string()],
            Rows::from_matrix(vec![
                vec![CellValue::Text("{\"a\":1}".to_string())],
                vec![CellValue::Text("{bad".to_string())],
            ]),
        )
        .with_column_types(&["json".to_string()]);
        let plan = duckdb_export_plan(
            &dirty.memory_rows().cloned().expect("内存档"),
            &dirty.columns,
            &[],
            &dirty.column_types,
            ExportFormat::Parquet,
        );
        assert!(plan.select.is_none(), "一格脏 JSON 就让整列保留 VARCHAR");
    }

    /// 【W2】BLOB 只在 Parquet 档按真二进制导出：临时表声明 `BLOB`、行值走十六进制哨兵；
    /// XLSX 档仍按文本（扩展不认 BLOB），混族列也退回文本。
    #[test]
    fn blob_columns_export_as_binary_only_for_parquet() {
        use cell::{BlobRef, CellValue};
        use result_panel::store::Rows;

        let entry = ResultEntry::success_cells(
            DocumentId::new("d6"),
            "SELECT payload FROM t".to_string(),
            1,
            false,
            vec!["payload".to_string()],
            Rows::from_matrix(vec![
                vec![CellValue::Bytes(BlobRef::new(vec![1, 2, 3]))],
                vec![CellValue::Null],
            ]),
        );
        let binary = duckdb_export_plan(&entry.memory_rows().cloned().expect("内存档"), &entry.columns, &[], &[], ExportFormat::Parquet);
        assert_eq!(binary.types, vec!["BLOB"]);
        assert!(binary.binary, "含 BLOB 的计划要降批量");
        assert_eq!(binary.batch_rows(), 64);
        let rows = duckdb_rows_chunk(&entry.memory_rows().cloned().expect("内存档"), &entry.nulls, &binary, 0, entry.row_count());
        assert_eq!(
            rows[0][0],
            serde_json::json!({ "$rds_blob_hex": "0x010203" }),
            "字节按十六进制过桥，不落成「(3 字节)」"
        );
        assert_eq!(rows[1][0], serde_json::Value::Null);

        // XLSX 档不允许 BLOB：同一份值声明 VARCHAR，走文本口径
        let text = duckdb_export_plan(&entry.memory_rows().cloned().expect("内存档"), &entry.columns, &[], &[], ExportFormat::Xlsx);
        assert_eq!(text.types, vec!["VARCHAR"]);
        assert!(!text.binary);
        assert_eq!(text.batch_rows(), 10_000);

        // BLOB 与文本混排 → 不是纯二进制列，整列退回文本
        let mixed = ResultEntry::success_cells(
            DocumentId::new("d7"),
            "SELECT payload FROM t".to_string(),
            1,
            false,
            vec!["payload".to_string()],
            Rows::from_matrix(vec![
                vec![CellValue::Bytes(BlobRef::new(vec![1]))],
                vec![CellValue::Text("x".to_string())],
            ]),
        );
        let plan = duckdb_export_plan(&mixed.memory_rows().cloned().expect("内存档"), &mixed.columns, &[], &[], ExportFormat::Parquet);
        assert_eq!(plan.types, vec!["VARCHAR"], "混族不硬塞 BLOB");
        assert!(!plan.binary);
    }


    /// INSERT 用源表名（猜不出时回退 `result_N`），不产出空文件
    #[test]
    fn insert_falls_back_to_result_index_name() {
        let entry = entry("SELECT 1", &["a"], vec![vec!["1"]]);
        let body = export_body(&entry, ExportFormat::Insert, 3).expect("INSERT 应当能导出");
        assert_eq!(body.stem, "result_3");
        assert!(
            body.body.contains("INSERT INTO result_3"),
            "表名回退不带 schema：{}",
            body.body
        );
    }

    /// SQL Updates 没有键列 → 回绝（不猜 WHERE 列），有键列才出 UPDATE
    #[test]
    fn sql_updates_requires_key_columns() {
        let mut entry = entry("SELECT * FROM orders", &["id", "name"], vec![vec!["1", "a"]]);
        let refused = export_body(&entry, ExportFormat::SqlUpdates, 1)
            .expect_err("缺键必须回绝");
        assert!(refused.contains("键列"), "回绝理由要说清缺什么：{refused}");
        entry.key_columns = Some(vec!["id".to_string()]);
        let body = export_body(&entry, ExportFormat::SqlUpdates, 1).expect("有键就能出");
        assert!(body.body.contains("UPDATE orders SET"), "{}", body.body);
        assert!(body.body.contains("WHERE id = 1"), "{}", body.body);
    }

    /// Parquet / XLSX 不在本版支持面内：回绝并指出可用档，绝不返回空串当成功
    #[test]
    fn duckdb_formats_are_refused_honestly() {
        let entry = entry("SELECT * FROM orders", &["id"], vec![vec!["1"]]);
        for format in [ExportFormat::Parquet, ExportFormat::Xlsx] {
            let refused = export_body(&entry, format, 1).expect_err("DuckDB 两档必须回绝");
            assert!(refused.contains("DuckDB"), "{}：{refused}", format.label());
        }
    }

    /// 没有网格（失败 / 写语句结果）→ 回绝，不能导出一个空文件冒充成功
    #[test]
    fn failed_entry_is_refused() {
        let failed = ResultEntry::failure(
            DocumentId::new("d1"),
            "SELECT * FROM nope".to_string(),
            "表不存在".to_string(),
            3,
        );
        let refused = export_body(&failed, ExportFormat::Csv, 0).expect_err("失败结果不该导出");
        assert!(refused.contains("网格"), "{refused}");
    }

    /// 定位对象与取外键同口径：目录层留空，表在 schema 内定位
    #[test]
    fn table_object_keeps_catalog_empty() {
        let object = table_object("conn-1", "public", "orders");
        assert_eq!(object.conn_id, "conn-1");
        assert_eq!(object.catalog, "");
        assert_eq!(object.schema, "public");
        assert_eq!(object.name, "orders");
    }

    /// 建议名拆成 (stem, 扩展名)：面板给的是带扩展名的，拆不出来时退回整名 + `txt` 过滤档
    #[test]
    fn value_name_splits_into_stem_and_extension() {
        assert_eq!(
            split_value_name("value-3-2.png"),
            ("value-3-2".to_string(), "png".to_string())
        );
        // 面板若给了不带扩展名的名：整名当 stem，过滤档退回 txt（不给空扩展名）
        assert_eq!(
            split_value_name("value-3-2"),
            ("value-3-2".to_string(), "txt".to_string())
        );
        // 只有个点（`.txt`）：剥出来是空 stem，按拆不出来处理，不产出空文件名
        assert_eq!(
            split_value_name(".txt"),
            (".txt".to_string(), "txt".to_string())
        );
    }

    /// 临时文件名清洗：目录穿越与 Windows 非法字符都要被换掉，空名有兜底
    #[test]
    fn external_file_name_is_path_safe() {
        assert_eq!(external_file_name("value-1-2.txt"), "value-1-2.txt");
        let sanitized = external_file_name("../../etc/passwd");
        assert!(!sanitized.contains('/'), "{sanitized}");
        assert!(!sanitized.contains('\\'), "{sanitized}");
        assert!(!sanitized.starts_with('.'), "{sanitized}");
        let sanitized = external_file_name("a<b>c:d*e?f\"g|h.png");
        for bad in ['<', '>', ':', '*', '?', '"', '|'] {
            assert!(!sanitized.contains(bad), "{sanitized} 仍含 {bad}");
        }
        assert_eq!(external_file_name(""), "value.bin");
        assert_eq!(external_file_name("   "), "value.bin");
        assert_eq!(external_file_name("../"), "value.bin");
    }
}
