//! 编码为导出文本（纯函数）——自 export.rs 拆分（2026-10-29）
//!
//! CSV / JSON / INSERT / SQL Updates / WHERE 子句 的纯编码 + 值字面量与标识符引号
//! 启发式（[`quote_ident`] / [`cell_literal`] / [`is_null_cell`]）；DuckDB 两档本地不编码。

use std::borrow::Cow;
use std::io::{self, Write};

use super::{ExportFormat, RowKey};
use crate::store::{ResultEntry, Rows};
/// 一条 INSERT 语句最多带几行（SQLite 对多行 VALUES 有编译期上限，200 行对四库都稳）
const INSERT_ROWS_PER_STATEMENT: usize = 200;

/// 编码成导出文本（**直接读 typed 行**，不在边界先物化整份文本矩阵）
///
/// `table` 在 [`ExportFormat::Insert`] / [`ExportFormat::SqlUpdates`] 用（表名；调用方给
/// [`default_table_name`] 的结果）。没有网格（失败 / 写语句）时返回空串——调用方该先看
/// [`ResultEntry::has_grid`]。
pub fn encode(entry: &ResultEntry, format: ExportFormat, table: &str) -> String {
    encode_typed(entry, format, table, None)
}

/// 与 [`encode`] 同一条，但带「行定位依据」（`SQL Updates` 用）
pub fn encode_typed(
    entry: &ResultEntry,
    format: ExportFormat,
    table: &str,
    key: Option<&RowKey>,
) -> String {
    let mut buffer = Vec::new();
    encode_typed_to(entry, format, table, key, &mut buffer)
        .expect("写 Vec<u8> 不会失败");
    String::from_utf8(buffer).expect("编码器只写 UTF-8")
}

/// **流式**编码：边读 typed 行边写 `out`，正文不在内存里整份拼出来。
///
/// 大结果集导出（1M 行 CSV 正文几百 MB）走这条：`out` 直接是文件 / `BufWriter`。
/// 纯函数 [`encode`] / [`encode_typed`] 仍是“编码成 String”，内部也只是写到内存缓冲，
/// 与这里同一份逻辑（不再有两套编码器）。
pub fn encode_typed_to(
    entry: &ResultEntry,
    format: ExportFormat,
    table: &str,
    key: Option<&RowKey>,
    out: &mut dyn Write,
) -> io::Result<()> {
    let rows = RowSet::typed(&entry.rows, &entry.nulls, None);
    encode_with_to(entry, format, table, key, &rows, out)
}

/// [`encode_typed_to`] 的无键版本
pub fn encode_to(
    entry: &ResultEntry,
    format: ExportFormat,
    table: &str,
    out: &mut dyn Write,
) -> io::Result<()> {
    encode_typed_to(entry, format, table, None, out)
}

/// 编码指定的行集（**本地筛选后导出**走这里：原型 §5.5 的口径是“导出的是当前筛选后的行集”）
///
/// 列名 / 表名 / 空判定仍按 `entry`（筛选只动“哪些行”，不动“哪些列”）。
///
/// 【B7 切片三】`SQL Updates` 走这里会**回绝**（返回一行 `--` 注释）：它要键列，
/// 而这里拿不到——该调 [`encode_updates`]（没有键就把这一档从菜单里收起，见 [`menu_items_for`]）。
pub fn encode_rows(
    entry: &ResultEntry,
    format: ExportFormat,
    table: &str,
    rows: &[Vec<String>],
) -> String {
    encode_rows_at(entry, format, table, None, rows, None)
}

/// 【E】按**用户可见列序**编码（`order[i]` = 视图第 `i` 列对应的数据列下标）。
///
/// 口径（已拍板）：
/// - **只调列序，隐藏列仍导出**：隐藏只影响画不画，不影响导出内容；
/// - 顺序由网格给（`ResultGridDelegate::ordered_column_indices`），导出层不自己猜；
/// - 行文本 / NULL 位图一起按同一套 `order` 投影——位图不跟序，NULL 会算到别人头上。
///
/// `order` 为空或正好是数据序时退化为 [`encode_rows_at`]（不多做一次投影）。
pub fn encode_view(
    entry: &ResultEntry,
    format: ExportFormat,
    table: &str,
    key: Option<&RowKey>,
    order: &[usize],
) -> String {
    if !entry.has_grid() {
        return String::new();
    }
    // 只接受落在结果列范围内的下标；越界项丢弃（宁可比给错列，也不给错位）
    let order: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&column| column < entry.columns.len())
        .collect();
    let identity =
        order.len() == entry.columns.len() && order.iter().enumerate().all(|(ix, &data)| ix == data);
    if order.is_empty() || identity {
        return encode_rows_at(entry, format, table, key, &entry.rows.matrix_text(), None);
    }
    // 行文本按视图列序投影：**一次边界物化**（与 identity 档的整份文本同一量级）
    let rows: Vec<Vec<String>> = (0..entry.rows.len())
        .map(|row| {
            order
                .iter()
                .map(|&column| entry.rows.text_at(row, column).unwrap_or_default())
                .collect()
        })
        .collect();
    let mut view = entry.clone();
    view.columns = order
        .iter()
        .map(|&column| entry.columns[column].clone())
        .collect();
    view.nulls = entry.nulls.permute_columns(&order);
    encode_rows_at(&view, format, table, key, &rows, None)
}

/// 导出行的统一读口：typed `Rows`（主路径）或旧文本矩阵（筛选后导出 / 右键单行）。
///
/// 为什么要有这一层：主路径（整份导出）不该先把 `Rows` 物化成 `Vec<Vec<String>>`
/// （1M 行 × 20 列就是 480 MB 的 `String` 头），编码器只要逐格借出文本就够。
/// 文本口径与旧矩阵完全一致（`text_cow`：Text 借出、数值现格式化、NULL → 空串）。
#[derive(Clone, Copy)]
enum RowSet<'a> {
    Text {
        rows: &'a [Vec<String>],
        bits: &'a shared::nulls::NullBits,
        row_ixs: Option<&'a [usize]>,
    },
    Typed {
        rows: &'a Rows,
        /// NULL 位图：`CellValue` 只有五类、`Text("NULL")` 与真 NULL 在 typed 档仍然分得清，
        /// 但「文本矩阵 + 位图」建出来的 entry 里 NULL 也可能落在 `Text` 格上——所以非 `Null`
        /// 格还要问位图（`Exact` 直接读位，`Unknown` 退回文本判据）
        bits: &'a shared::nulls::NullBits,
        /// 可选的行下标映射（筛选后导出：导出序列第 i 行 = 整份结果第 `row_ixs[i]` 行）
        row_ixs: Option<&'a [usize]>,
    },
}

impl<'a> RowSet<'a> {
    fn text(rows: &'a [Vec<String>], bits: &'a shared::nulls::NullBits, row_ixs: Option<&'a [usize]>) -> Self {
        Self::Text { rows, bits, row_ixs }
    }

    fn typed(
        rows: &'a Rows,
        bits: &'a shared::nulls::NullBits,
        row_ixs: Option<&'a [usize]>,
    ) -> Self {
        Self::Typed { rows, bits, row_ixs }
    }

    fn len(&self) -> usize {
        match self {
            Self::Text { rows, .. } => rows.len(),
            Self::Typed { rows, row_ixs, .. } => row_ixs.map_or(rows.len(), <[usize]>::len),
        }
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 第 `index` 个导出行、第 `column` 列的展示文本（与导出 / 复制同一口径）
    fn cell(&self, index: usize, column: usize) -> Option<Cow<'a, str>> {
        match self {
            Self::Text { rows, .. } => rows
                .get(index)
                .and_then(|row| row.get(column))
                .map(|cell| Cow::Borrowed(cell.as_str())),
            Self::Typed { rows, row_ixs, .. } => {
                let row = row_ixs.and_then(|ixs| ixs.get(index).copied()).unwrap_or(index);
                rows.text_cow(row, column)
            }
        }
    }

    /// 这一格是不是 NULL（typed 先认 `CellValue::Null`；非 Null 格再问位图，未知才退回文本判据）
    fn is_null(&self, index: usize, column: usize, cell: Option<&str>) -> bool {
        match self {
            Self::Typed { rows, bits, row_ixs } => {
                let row = row_ixs.and_then(|ixs| ixs.get(index).copied()).unwrap_or(index);
                match rows.cell(row, column) {
                    Some(::cell::CellValue::Null) => true,
                    // 行比列短（分段抓取的边界）：缺格确实没有值可写
                    None => true,
                    Some(value) => {
                        if bits.is_exact() {
                            bits.is_null(row, column, "")
                        } else {
                            bits.is_null(row, column, value.as_grid_text().as_str())
                        }
                    }
                }
            }
            Self::Text { bits, row_ixs, .. } => match cell {
                None => true,
                Some(text) => {
                    let row = row_ixs
                        .and_then(|ixs| ixs.get(index).copied())
                        .unwrap_or(index);
                    bits.is_null(row, column, text)
                }
            },
        }
    }
}

/// 编码指定的行集，并带上「这些行是结果里的第几行」
///
/// `row_ixs = None` 时按 `rows` 的顺序当 0、1、2…（整份导出与绝大多数调用都是这一档）。
/// 有真值位图时 NULL 判据读位图：字符串 `'NULL'` 会被写成 `'NULL'`（引号包着），
/// 不再被当成 SQL 的 NULL 关键字。
pub fn encode_rows_at(
    entry: &ResultEntry,
    format: ExportFormat,
    table: &str,
    key: Option<&RowKey>,
    rows: &[Vec<String>],
    row_ixs: Option<&[usize]>,
) -> String {
    let set = RowSet::text(rows, &entry.nulls, row_ixs);
    encode_with(entry, format, table, key, &set)
}

/// 编码分发（typed / 文本两条入口共用；NULL 判据随 `RowSet` 走）
fn encode_with(
    entry: &ResultEntry,
    format: ExportFormat,
    table: &str,
    key: Option<&RowKey>,
    rows: &RowSet<'_>,
) -> String {
    let mut buffer = Vec::new();
    encode_with_to(entry, format, table, key, rows, &mut buffer)
        .expect("写 Vec<u8> 不会失败");
    String::from_utf8(buffer).expect("编码器只写 UTF-8")
}

fn encode_with_to(
    entry: &ResultEntry,
    format: ExportFormat,
    table: &str,
    key: Option<&RowKey>,
    rows: &RowSet<'_>,
    out: &mut dyn Write,
) -> io::Result<()> {
    if !entry.has_grid() {
        return Ok(());
    }
    match format {
        ExportFormat::Csv => encode_csv_to(&entry.columns, rows, out),
        ExportFormat::Json => encode_json_to(&entry.columns, rows, out),
        ExportFormat::Insert => encode_insert_to(entry, rows, table, out),
        ExportFormat::SqlUpdates => match key {
            Some(key) => encode_updates_to(entry, table, key, rows, out),
            None => write_refusal(
                out,
                "UPDATE 需要键列（哪几列能唯一定位一行），这份导出没拿到键信息",
            ),
        },
        // WHERE 档不需要键：没键就按**全部列**拼谓词（它只是“把这几行挑出来”，
        // 挑多了（全列相同的重复行）不会改错数据，只会多带几行）。
        // 注意这里**故意不传 key**：菜单给的是 UPDATE 用的键，导出时仍按全列拼
        // （与 `encode_rows` 旧口径一致，C8b 只动 NULL 判据，不动这一条）
        ExportFormat::WhereClause => encode_where_to(entry, None, rows, out),
        // 走 DuckDB 的两档不在这里编码（空 = “本地没有可写的文本”，
        // 调用方应当先看 `is_duckdb_backed`；给空内容比给一份错的文本好）
        ExportFormat::Parquet | ExportFormat::Xlsx => Ok(()),
    }
}

/// 【B7 切片三】带「行定位依据」的编码分发（**接线用**）：菜单给了键，落盘这里要给同一份
///
/// `key = None` 时与 [`encode_rows`] 完全一致（所以 `WHERE 子句` 档用它不加参数也能用）；
/// `key = Some` 时 `SQL Updates` 走 [`encode_updates`]，其余档不受影响。
pub fn encode_rows_with_key(
    entry: &ResultEntry,
    format: ExportFormat,
    table: &str,
    key: Option<&RowKey>,
    rows: &[Vec<String>],
) -> String {
    encode_rows_at(entry, format, table, key, rows, None)
}

/// CSV：表头一行 + 每行一条，字段按 RFC 4180 转义（含 `,` `"` 换行时用双引号包裹）
///
/// 行分隔用 `\n`（Excel 与各类命令行工具都认；CRLF 只在某些老旧 Excel 上更保险，不值得
/// 让每次导出都多一批 `\r`）。
///
/// 【C8i】数据区按**真值**区分三件事（旧实现只看文本，三者挤成同一格文本）：
/// - SQL NULL → **裸空字段**（`,,` 之间什么都没有，这是 CSV 里事实上的"无值"写法）；
/// - 空字符串 → `""`（带引号的空字段，保住"这一格有值、值是空串"）；
/// - 字面字符串 `NULL` → 原样 `NULL`（不再与 SQL NULL 混为一谈）。
/// 表头没有真值概念，照旧走 [`csv_row`]。
fn encode_csv_to(columns: &[String], rows: &RowSet<'_>, out: &mut dyn Write) -> io::Result<()> {
    out.write_all(csv_row(columns).as_bytes())?;
    for index in 0..rows.len() {
        out.write_all(b"\n")?;
        for column in 0..columns.len() {
            if column > 0 {
                out.write_all(b",")?;
            }
            let cell = rows.cell(index, column);
            out.write_all(
                csv_field_with_truth(rows, index, column, cell.as_deref()).as_bytes(),
            )?;
        }
    }
    Ok(())
}

/// 数据区的一格：真 NULL 写裸空，空串加引号（见 [`encode_csv`] 的三分清），其余照 RFC 4180
fn csv_field_with_truth(
    rows: &RowSet<'_>,
    index: usize,
    column: usize,
    cell: Option<&str>,
) -> String {
    if rows.is_null(index, column, cell) {
        return String::new();
    }
    let text = cell.unwrap_or_default();
    if text.is_empty() {
        // 空串必须带引号，否则与上面那档（真 NULL）在 CSV 里长得一模一样
        "\"\"".to_string()
    } else {
        csv_field(text)
    }
}

fn csv_row(cells: &[String]) -> String {
    cells
        .iter()
        .map(|cell| csv_field(cell))
        .collect::<Vec<_>>()
        .join(",")
}

fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// JSON：对象数组，缩进两格（人也要读得动）
///
/// `NULL` 给 JSON 的 `null`（与网格把 `NULL` 画成斜体同一个判据）；其余值都是**字符串**
/// ——展示文本是什么就写什么，`1` 不会变数字（要类型化得有列类型，见模块说明）。
fn encode_json_to(columns: &[String], rows: &RowSet<'_>, out: &mut dyn Write) -> io::Result<()> {
    out.write_all(b"[")?;
    for index in 0..rows.len() {
        if index > 0 {
            out.write_all(b",")?;
        }
        out.write_all(b"\n  {")?;
        for (col_ix, column) in columns.iter().enumerate() {
            if col_ix > 0 {
                out.write_all(b",")?;
            }
            let cell = rows.cell(index, col_ix);
            write!(
                out,
                "\n    {}: {}",
                json_string(column),
                json_value(cell.as_deref(), rows.is_null(index, col_ix, cell.as_deref()))
            )?;
        }
        out.write_all(b"\n  }")?;
    }
    if rows.is_empty() {
        out.write_all(b"]")?;
    } else {
        out.write_all(b"\n]")?;
    }
    Ok(())
}

/// JSON 里的一个值：真 NULL → `null`；**字符串 `"NULL"`** → `"NULL"`；缺失 → `null`
///
/// 判据来自 [`RowTruth`]（有 validity 位图就只读位图，没有才退回文本判据）：
/// 库里真存着文本 `'NULL'` 时导出的 JSON 必须还是字符串，否则读回来的人
/// 拿到的是一格"没有值"。
fn json_value(value: Option<&str>, is_null: bool) -> String {
    if is_null {
        "null".to_string()
    } else {
        json_string(value.unwrap_or_default())
    }
}

/// 网格里的「这一格是 NULL」的**文本**判据（缺列的格子也算）
///
/// 这是**退化档**：只给拿不到 validity 位图的地方用（`NullBits::Unknown` 的调用方、
/// `row_to_json` / `row_to_insert` 还没拿到行真值时的历史口径）。有 [`RowTruth`]
/// 的地方一律走它，不要再用这个函数去猜——那正是「字符串 'NULL' 被当成 NULL」的源头。
pub(crate) fn is_null_cell(value: Option<&str>) -> bool {
    matches!(value, None | Some(shared::nulls::NULL_TEXT))
}

/// 【A9】单值 JSON：`NULL` → `null`，其余 → JSON 字符串（与 [`encode_json`] 同口径）
///
/// 右键「复制此值为 JSON」用它：一个值就是一份合法 JSON，贴进接口 / 配置直接可用。
pub(crate) fn value_to_json(value: &str) -> String {
    json_value(Some(value), is_null_cell(Some(value)))
}

/// 【A9】单行 JSON 对象（右键「复制整行为 JSON」）
///
/// 单元格口径与 [`encode_json`] 完全一致（真 NULL → `null`、其余字符串），
/// 只是不包数组：一行就是一个对象，贴给接口 / 存配置时不用再剥一层。
///
/// `is_null = None` 时按文本判据（历史行为 / CSV 一类没有真值来源的行）；
/// `Some(flags)` 时逐列按真值——`flags[i]` 对应 `columns[i]`，长度不足的列退回文本判据。
pub(crate) fn row_to_json(columns: &[String], row: &[String], is_null: Option<&[bool]>) -> String {
    let mut text = String::from("{");
    for (col_ix, column) in columns.iter().enumerate() {
        if col_ix > 0 {
            text.push(',');
        }
        let cell = row.get(col_ix).map(String::as_str);
        let null = is_null
            .and_then(|flags| flags.get(col_ix).copied())
            .unwrap_or_else(|| is_null_cell(cell));
        text.push_str(&format!(
            "\n  {}: {}",
            json_string(column),
            json_value(cell, null)
        ));
    }
    text.push_str("\n}");
    text
}

/// 【A9】单行 INSERT（右键「复制整行为 INSERT」）
///
/// 值字面量与标识符引号**与导出档同一套口径**（[`cell_literal`] / [`quote_ident`]）：
/// `NULL` 不加引号、数字布尔原样、其余单引号双写；表名 / 列名按需引号——
/// 同一个结果集里，右键拷走的行与导出的 INSERT 写法一致，不会两套。
pub(crate) fn row_to_insert(
    table: &str,
    columns: &[String],
    row: &[String],
    is_null: Option<&[bool]>,
) -> String {
    let columns = columns
        .iter()
        .map(|column| quote_ident(column))
        .collect::<Vec<_>>()
        .join(", ");
    let values = row
        .iter()
        .enumerate()
        .map(|(col_ix, value)| {
            let null = is_null
                .and_then(|flags| flags.get(col_ix).copied())
                .unwrap_or_else(|| is_null_cell(Some(value)));
            cell_literal(Some(value), null)
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "INSERT INTO {} ({columns}) VALUES ({values});",
        quote_ident(table)
    )
}

fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // 其余控制字符按 JSON 规矩转义（直接写进去是非法 JSON）
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// INSERT：每 [`INSERT_ROWS_PER_STATEMENT`] 行一条语句，多行 `VALUES` 一次插入
///
/// 值字面量按**能跑起来**的写法给：`NULL` 不加引号、看起来是数字/布尔的也不加引号
/// （展示文本来自数字列时就是数字的样子）、其余一律单引号并双写内部单引号。
/// 这条启发式与 DBeaver 的默认行为同类：**字符串列里存着 `123` 会被写成数字**——
/// 按展示文本导出就必然有这个取舍。
fn encode_insert_to(
    entry: &ResultEntry,
    rows: &RowSet<'_>,
    table: &str,
    out: &mut dyn Write,
) -> io::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let columns = entry
        .columns
        .iter()
        .map(|column| quote_ident(column))
        .collect::<Vec<_>>()
        .join(", ");
    let target = quote_ident(table);
    let total = rows.len();
    for chunk_start in (0..total).step_by(INSERT_ROWS_PER_STATEMENT) {
        let chunk_end = (chunk_start + INSERT_ROWS_PER_STATEMENT).min(total);
        if chunk_start > 0 {
            out.write_all(b"\n")?;
        }
        write!(out, "INSERT INTO {target} ({columns}) VALUES\n")?;
        for index in chunk_start..chunk_end {
            let values = (0..entry.columns.len())
                .map(|col_ix| {
                    let cell = rows.cell(index, col_ix);
                    cell_literal(cell.as_deref(), rows.is_null(index, col_ix, cell.as_deref()))
                })
                .collect::<Vec<_>>()
                .join(", ");
            if index > chunk_start {
                out.write_all(b",\n")?;
            }
            write!(out, "  ({values})")?;
        }
        out.write_all(b";\n")?;
    }
    Ok(())
}

/// SQL 值字面量（INSERT / UPDATE / WHERE 三档**共用一套口径**，见 [`encode_insert`]）
///
/// `NULL` → 字面 `NULL`；`true` / `TRUE` 这类布尔 → 大写；看起来是数字的 → 原样；
/// 其余一律单引号包裹并把内部单引号双写。
///
/// 启发式的取舍：**字符串列里存着 `123` 会被写成数字**——按展示文本导出就必然有这条，
/// 要精确得分得先有列类型（计划 B7 余项）。三档共用同一份判据，是为了同一个结果集
/// 在 INSERT / UPDATE / WHERE 里对同一个值给出同一种写法。
fn sql_literal(text: &str, is_null: bool) -> String {
    if is_null {
        return "NULL".to_string();
    }
    if text.eq_ignore_ascii_case("true") || text.eq_ignore_ascii_case("false") {
        return text.to_ascii_uppercase();
    }
    if is_numeric_literal(text) {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "''"))
}

/// 一个格子写成 SQL 值字面量（缺格 / 展示文本是 `NULL` → 字面 `NULL`，其余走 [`sql_literal`]）
///
/// 为什么要多这层：`sql_literal("")` 的空串是**合法值**（该写 `''`），而“缺格”是另一回事
/// （行比列短——分段抓取的边界），两者不能混。`NULL` 的判据仍只此一处（[`is_null_cell`]）。
pub(crate) fn cell_literal(cell: Option<&str>, is_null: bool) -> String {
    if is_null {
        "NULL".to_string()
    } else {
        sql_literal(cell.unwrap_or_default(), false)
    }
}

/// 【B7 切片三】`UPDATE <表> SET <非键列> = <值>, … WHERE <键列> = <值>;`（每行一条）
///
/// ## 口径
///
/// - **键列不进 `SET`**：它是定位用的，不是要改的值。
/// - **`SET` 里给全部非键列**（不管用户是不是只改了一格）：我们手里只有**一份快照**
///   （`ResultEntry` 不记“哪些格被改过”），于是“把这一行写成结果里的样子”是唯一说得清的语义。
/// - 值字面量用 [`sql_literal`]（与 INSERT 档同一套启发式）。
/// - 多列键（复合键）拼成 `k1 = v1 AND k2 = v2`，顺序就是 [`RowKey`] 给入的顺序。
///
/// ## 回绝（宁可回绝也不猜）
///
/// 返回文本以 `--` 开头（SQL 注释，贴进编辑器不会误跑）：
///
/// - **键列不在结果列里** / 结果只有键列（没有可 `SET` 的列）：整份回绝。
///   （不静默降级成“拿第一列当键”——那不是降级，是改错行。）
/// - **某一行的键值是 `NULL`**：`WHERE k = NULL` 永远不成立，而 `IS NULL` 又定位不到**一行**
///   ——那一行**跳过并在文首说明**，其它行照常给（全拒了用户还得自己找哪行有问题）。
pub fn encode_updates(
    entry: &ResultEntry,
    table: &str,
    key: &RowKey,
    rows: &[Vec<String>],
    bits: &shared::nulls::NullBits,
    row_ixs: Option<&[usize]>,
) -> String {
    let set = RowSet::text(rows, bits, row_ixs);
    let mut buffer = Vec::new();
    encode_updates_to(entry, table, key, &set, &mut buffer).expect("写 Vec<u8> 不会失败");
    String::from_utf8(buffer).expect("编码器只写 UTF-8")
}

fn encode_updates_to(
    entry: &ResultEntry,
    table: &str,
    key: &RowKey,
    rows: &RowSet<'_>,
    out: &mut dyn Write,
) -> io::Result<()> {
    if !entry.has_grid() {
        return Ok(());
    }
    let Some(key_ix) = key.indices(&entry.columns) else {
        return write_refusal(
            out,
            &format!(
                "键列 {} 不在结果列里（列名要按结果集里的原样给）",
                key.columns().join(", ")
            ),
        );
    };
    let value_ix: Vec<usize> = (0..entry.columns.len())
        .filter(|ix| !key_ix.contains(ix))
        .collect();
    if value_ix.is_empty() {
        return write_refusal(out, "结果里只有键列，没有可 SET 的列");
    }

    let target = quote_ident(table);
    // 键值是 NULL 的行定位不到一行：先数一遍，好在正文开头写清“跳过了几行”
    // （流式写盘时不能再把全部行攒起来最后拼前缀）
    let skipped = (0..rows.len())
        .filter(|&index| {
            key_ix.iter().any(|ix| {
                let cell = rows.cell(index, *ix);
                rows.is_null(index, *ix, cell.as_deref())
            })
        })
        .count();
    if skipped > 0 {
        write_refusal(
            out,
            &format!("{skipped} 行的键值是 NULL（定位不到一行），已跳过"),
        )?;
    }

    let mut written = 0usize;
    for index in 0..rows.len() {
        let key_is_null = key_ix.iter().any(|ix| {
            let cell = rows.cell(index, *ix);
            rows.is_null(index, *ix, cell.as_deref())
        });
        if key_is_null {
            continue;
        }
        if written > 0 {
            out.write_all(b"\n")?;
        }
        let assignments = value_ix
            .iter()
            .map(|ix| {
                let cell = rows.cell(index, *ix);
                format!(
                    "{} = {}",
                    quote_ident(&entry.columns[*ix]),
                    cell_literal(cell.as_deref(), rows.is_null(index, *ix, cell.as_deref()))
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let predicate = key_ix
            .iter()
            .map(|ix| {
                let cell = rows.cell(index, *ix);
                format!(
                    "{} = {}",
                    quote_ident(&entry.columns[*ix]),
                    cell_literal(cell.as_deref(), rows.is_null(index, *ix, cell.as_deref()))
                )
            })
            .collect::<Vec<_>>()
            .join(" AND ");
        write!(out, "UPDATE {target} SET {assignments} WHERE {predicate};")?;
        written += 1;
    }
    if written == 0 && skipped == 0 {
        return write_refusal(out, "没有行可生成 UPDATE");
    }
    if written > 0 {
        out.write_all(b"\n")?;
    }
    Ok(())
}

/// 【B7 切片三】只出谓词：`WHERE\n  (… AND …)\n  OR (…)`;
///
/// ## 语义（口径定在这里，调用方不用再猜）
///
/// - **每组括号 = 一行**：括号内各列用 `AND` 串（全列相等），行与行用 `OR` 串。
///   所以它是“把这几行挑出来”的谓词，贴进 `DELETE … WHERE` / `UPDATE … SET … WHERE` /
///   带筛选的 `SELECT` 都对得上。
/// - **条件列**：`key` 给了就**只用键列**（短、能命中索引，且能区分全列相同的重复行）；
///   没给就**用全部列**（不需要表结构就能用）。两档不混用：一旦给了键列却发现它不在
///   结果列里，就回绝（一声不响地改成全列，语义变了却看不出来）。
/// - **`NULL` 写成 `IS NULL`**：`列 = NULL` 在 SQL 里永远不成立（三值逻辑），照那样生成就是
///   一份“看着对、跑起来一行也匹配不上”的谓词。
/// - **没有行**时给 `WHERE FALSE;`：空谓词等于“匹配所有行”，那是最危险的一种“差不多”。
pub fn encode_where(
    entry: &ResultEntry,
    key: Option<&RowKey>,
    rows: &[Vec<String>],
    bits: &shared::nulls::NullBits,
    row_ixs: Option<&[usize]>,
) -> String {
    let set = RowSet::text(rows, bits, row_ixs);
    let mut buffer = Vec::new();
    encode_where_to(entry, key, &set, &mut buffer).expect("写 Vec<u8> 不会失败");
    String::from_utf8(buffer).expect("编码器只写 UTF-8")
}

fn encode_where_to(
    entry: &ResultEntry,
    key: Option<&RowKey>,
    rows: &RowSet<'_>,
    out: &mut dyn Write,
) -> io::Result<()> {
    if !entry.has_grid() {
        return Ok(());
    }
    let columns_ix: Vec<usize> = match key {
        Some(key) => match key.indices(&entry.columns) {
            Some(ix) => ix,
            None => {
                return write_refusal(
                    out,
                    &format!(
                        "键列 {} 不在结果列里（列名要按结果集里的原样给）",
                        key.columns().join(", ")
                    ),
                );
            }
        },
        None => (0..entry.columns.len()).collect(),
    };
    if rows.is_empty() {
        return out.write_all(b"WHERE FALSE;\n");
    }

    out.write_all(b"WHERE\n  ")?;
    for index in 0..rows.len() {
        if index > 0 {
            out.write_all(b"\n  OR ")?;
        }
        out.write_all(b"(")?;
        for (position, ix) in columns_ix.iter().enumerate() {
            if position > 0 {
                out.write_all(b" AND ")?;
            }
            let column = quote_ident(&entry.columns[*ix]);
            let cell = rows.cell(index, *ix);
            if rows.is_null(index, *ix, cell.as_deref()) {
                write!(out, "{column} IS NULL")?;
            } else {
                write!(out, "{column} = {}", cell_literal(cell.as_deref(), false))?;
            }
        }
        out.write_all(b")")?;
    }
    out.write_all(b";\n")
}

/// 回绝：宁可给一段说清「为什么不给」的注释，也不给一份猜出来的 SQL
///
/// `--` 前缀是形状的一部分：SQL 里它就是注释，用户把导出的文件当脚本跑也不会跑错东西。
fn write_refusal(out: &mut dyn Write, reason: &str) -> io::Result<()> {
    write!(out, "-- 无法生成：{reason}\n")
}

/// 是不是一个能直接当数字字面量用的文本
///
/// 只认**能原样嵌进 SQL 的数字形态**：`123` / `-1.5` / `1e9`。`007` 也算数字（前导零在
/// 数值字面量里合法），但科学计数法要排除掉逗号与下划线这类只在显示里出现的写法。
fn is_numeric_literal(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let mut chars = text.chars().peekable();
    if matches!(chars.peek(), Some('-') | Some('+')) {
        chars.next();
    }
    let mut digits = false;
    let mut dot = false;
    let mut exponent = false;
    while let Some(ch) = chars.next() {
        match ch {
            '0'..='9' => digits = true,
            '.' if !dot && !exponent => dot = true,
            'e' | 'E' if digits && !exponent => {
                exponent = true;
                // 指数部分允许带符号（`1e-9`）
                if matches!(chars.peek(), Some('-') | Some('+')) {
                    chars.next();
                }
            }
            _ => return false,
        }
    }
    digits
}

/// 标识符：简单名字原样，其余用双引号包裹（内部引号双写）
///
/// MySQL 默认不把双引号当标识符引号——那是方言的事，这里不猜；含特殊字符的列名本来就该
/// 让用户看到引号（比默默生成一条跑不了的 INSERT 好）。
pub(crate) fn quote_ident(name: &str) -> String {
    let simple = !name.is_empty()
        && name.chars().enumerate().all(|(ix, ch)| {
            ch == '_' || ch.is_ascii_alphanumeric() && !(ix == 0 && ch.is_ascii_digit())
        });
    if simple {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

#[cfg(test)]
mod tests {
    // 安全模式：显式列举（避免与 gpui-kit 测试宏冲突）
    use super::{ExportFormat, RowKey, encode, encode_rows_with_key, encode_updates, encode_where};
    use crate::export::default_file_name;
    use crate::store::ResultEntry;

    /// 结果集（`sql` 决定默认表名，`rows` 就是网格里那些字符串）
    fn entry(columns: &[&str], rows: &[&[&str]]) -> ResultEntry {
        ResultEntry::success(
            workbench_shell::model::DocumentId::new("doc-1"),
            "SELECT * FROM orders".to_string(),
            12,
            false,
            columns.iter().map(|c| c.to_string()).collect(),
            rows.iter()
                .map(|row| row.iter().map(|v| v.to_string()).collect())
                .collect(),
        )
    }
    #[test]
    fn csv_escapes_rfc4180_fields() {
        let entry = entry(
            &["id", "name", "note"],
            &[&["1", "a,b", "say \"hi\""], &["2", "line\nbreak", "NULL"]],
        );
        let text = encode(&entry, ExportFormat::Csv, "orders");
        assert_eq!(
            text, "id,name,note\n1,\"a,b\",\"say \"\"hi\"\"\"\n2,\"line\nbreak\",",
            "逗号 / 引号 / 换行按 RFC 4180 转义；无位图时文本 NULL 仍判空 → 裸空字段（C8i）"
        );
    }

    /// 【E】按视图列序导出：列名 / 值 / NULL 位图同一套置换；隐藏列只是不画，不影响导出
    #[test]
    fn encode_view_reorders_columns_and_keeps_null_alignment() {
        use ::shared::Value;
        let entry = entry(
            &["id", "name", "note"],
            &[&["1", "a", "NULL"], &["2", "b", "note"]],
        )
        .with_nulls(::shared::NullBits::from_values(&[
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
        // 视图序：note, id, name（三列全在，隐藏列不排除）
        let text = crate::export::encode_view(&entry, ExportFormat::Csv, "orders", None, &[2, 0, 1]);
        assert_eq!(
            text, "note,id,name\n,1,a\nnote,2,b",
            "列名 / 值按同一置换；note 的真 NULL 置换后仍落在第一格（裸空）"
        );
        // 空序 / 数据序 = 与旧口径一致（不多做投影）
        let same = crate::export::encode_view(&entry, ExportFormat::Csv, "orders", None, &[]);
        assert_eq!(same, encode(&entry, ExportFormat::Csv, "orders"));
    }

    /// 【C8i】CSV 数据区按真值三分清：真 NULL → 裸空；空串 → `""`；字面 `NULL` → `NULL`
    #[test]
    fn csv_separates_null_blank_string_and_literal_null() {
        use ::shared::Value;
        let entry = entry(
            &["id", "v"],
            &[
                &["1", "NULL"], // 真 NULL（位图说空，展示文本与字面 NULL 一样）
                &["2", "NULL"], // 字面字符串 "NULL"
                &["3", ""],     // 空字符串
            ],
        )
        .with_nulls(::shared::NullBits::from_values(&[
            vec![Value::Text("1".to_string()), Value::Null],
            vec![Value::Text("2".to_string()), Value::Text("NULL".to_string())],
            vec![Value::Text("3".to_string()), Value::Text(String::new())],
        ]));
        let text = encode(&entry, ExportFormat::Csv, "orders");
        assert_eq!(
            text, "id,v\n1,\n2,NULL\n3,\"\"",
            "真 NULL 是裸空字段；字面 NULL 原样；空串必须带引号（否则与真 NULL 撞脸）"
        );

        // 筛选后导出：行下标要跟着走（第 2 行是结果里的第 2 行，不是导出序列的第 0 行）
        let subset = vec![vec!["2".to_string(), "NULL".to_string()]];
        let text = crate::export::encode_rows_at(
            &entry,
            ExportFormat::Csv,
            "orders",
            None,
            &subset,
            Some(&[1]),
        );
        assert_eq!(text, "id,v\n2,NULL", "按 row_ixs 取真值，不错位");
    }

    #[test]
    fn json_gives_null_for_null_and_escapes_strings() {
        let entry = entry(&["id", "note"], &[&["1", "NULL"], &["2", "a\"b\\c\td"]]);
        let text = encode(&entry, ExportFormat::Json, "orders");
        assert_eq!(
            text,
            "[\n  {\n    \"id\": \"1\",\n    \"note\": null\n  },\n  {\n    \"id\": \"2\",\n    \"note\": \"a\\\"b\\\\c\\td\"\n  }\n]",
            "NULL 是 JSON 的 null；引号 / 反斜杠 / 制表符要转义（值本身是字符串）"
        );
    }

    #[test]
    fn json_empty_result_is_an_empty_array() {
        let entry = entry(&["id"], &[]);
        assert_eq!(encode(&entry, ExportFormat::Json, "orders"), "[]");
    }

    /// C8b 核心：位图说「这一格是字符串」时，文本 `'NULL'` **不许**编码成 SQL NULL
    ///
    /// 同一份结果里两行第 2 列展示文本完全一样（都是 `NULL`），真值一个是
    /// `Value::Null`、一个是 `Value::Text("NULL")`——编码器必须按位图分开写，
    /// 否则 INSERT 重放会把字符串烧成 NULL（数据失真）。
    #[test]
    fn literal_null_text_survives_export_when_the_bitmap_says_it_is_a_string() {
        use super::encode_rows_at;
        use shared::nulls::NullBits;
        use shared::Value;

        let entry = entry(&["id", "note"], &[&["1", "NULL"], &["2", "NULL"]]).with_nulls(
            NullBits::from_values(&[
                vec![Value::Text("1".to_string()), Value::Null],
                vec![
                    Value::Text("2".to_string()),
                    Value::Text("NULL".to_string()),
                ],
            ]),
        );
        assert!(
            entry.nulls.is_exact(),
            "夹具必须是真值档，否则这条测试什么都没证明"
        );

        // JSON：真 NULL → null；字符串 "NULL" → "NULL"
        assert_eq!(
            encode(&entry, ExportFormat::Json, "orders"),
            "[\n  {\n    \"id\": \"1\",\n    \"note\": null\n  },\n  \
             {\n    \"id\": \"2\",\n    \"note\": \"NULL\"\n  }\n]"
        );
        // INSERT：NULL 关键字 vs 引号包着的 'NULL'
        assert_eq!(
            encode(&entry, ExportFormat::Insert, "orders"),
            "INSERT INTO orders (id, note) VALUES\n  (1, NULL),\n  (2, 'NULL');\n"
        );
        // UPDATE（键 = id）：SET 侧同样分开
        assert_eq!(
            encode_updates(
                &entry,
                "orders",
                &RowKey::single("id"),
                &entry.rows.matrix_text(),
                &entry.nulls,
                None
            ),
            "UPDATE orders SET note = NULL WHERE id = 1;\n\
             UPDATE orders SET note = 'NULL' WHERE id = 2;\n"
        );
        // WHERE（全列）：`IS NULL` 只给真 NULL，字符串走 `= 'NULL'`
        assert_eq!(
            encode_where(&entry, None, &entry.rows.matrix_text(), &entry.nulls, None),
            "WHERE\n  (id = 1 AND note IS NULL)\n  OR (id = 2 AND note = 'NULL');\n"
        );

        // 子集导出：只导第 2 行时，行下标必须跟着走（否则位图错位，字符串又变 NULL）
        let subset = vec![entry.rows.row_text(1).expect("row 1")];
        assert_eq!(
            encode_rows_at(
                &entry,
                ExportFormat::Json,
                "orders",
                None,
                &subset,
                Some(&[1])
            ),
            "[\n  {\n    \"id\": \"2\",\n    \"note\": \"NULL\"\n  }\n]",
            "子集里的行下标缺省会让位图错位"
        );
        // 不传行下标时按导出序列的位序查位图（整份导出就是这一档）
        assert_eq!(
            encode(&entry, ExportFormat::Json, "orders"),
            encode_rows_at(
                &entry,
                ExportFormat::Json,
                "orders",
                None,
                &entry.rows.matrix_text(),
                None
            )
        );
    }

    /// 位图未知（`Unknown`，如 JSON 往返 / 手工构造）时退回文本判据——与改动前完全一致
    #[test]
    fn unknown_bitmap_keeps_the_old_text_rule() {
        let entry = entry(&["id", "note"], &[&["1", "NULL"]]);
        assert!(!entry.nulls.is_exact(), "`entry()` 不该凭空造出真值");
        assert_eq!(
            encode(&entry, ExportFormat::Insert, "orders"),
            "INSERT INTO orders (id, note) VALUES\n  (1, NULL);\n",
            "位图未知时 `NULL` 仍按文本判据当 NULL（保守档，不是回归）"
        );
    }

    #[test]
    fn insert_literals_keep_numbers_and_quote_strings() {
        let entry = entry(
            &["id", "name", "ok", "note"],
            &[
                &["1", "o'brien", "true", "NULL"],
                &["2.5", "中文", "FALSE", "-1e3"],
            ],
        );
        let text = encode(&entry, ExportFormat::Insert, "orders");
        assert_eq!(
            text,
            "INSERT INTO orders (id, name, ok, note) VALUES\n  (1, 'o''brien', TRUE, NULL),\n  (2.5, '中文', FALSE, -1e3);\n",
            "数字与布尔不加引号、NULL 是字面量、字符串单引号包裹并把内部单引号双写"
        );
    }

    #[test]
    fn insert_splits_into_multiple_statements() {
        // 201 行 → 两条语句（200 + 1）：SQLite 的多行 VALUES 有编译期上限
        let rows: Vec<Vec<String>> = (1..=201).map(|n| vec![n.to_string()]).collect();
        let entry = ResultEntry::success(
            workbench_shell::model::DocumentId::new("doc-1"),
            "SELECT n FROM t".to_string(),
            10,
            false,
            vec!["n".to_string()],
            rows,
        );
        let text = encode(&entry, ExportFormat::Insert, "t");
        assert_eq!(
            text.matches("INSERT INTO t (n) VALUES").count(),
            2,
            "201 行要分两条语句"
        );
        assert!(text.ends_with(";\n"), "每条语句以分号结束");
    }

    #[test]
    fn insert_quotes_awkward_identifiers_only() {
        let mut entry = entry(&["weird name", "ok"], &[&["1", "2"]]);
        entry.columns = vec!["weird name".to_string(), "ok".to_string()];
        let text = encode(&entry, ExportFormat::Insert, "my table");
        assert!(
            text.starts_with("INSERT INTO \"my table\" (\"weird name\", ok) VALUES"),
            "含空格的标识符才加引号：{text}"
        );
    }

    #[test]
    fn failed_or_write_only_results_encode_to_nothing() {
        let failed = ResultEntry::failure(
            workbench_shell::model::DocumentId::new("doc-1"),
            "SELECT nope".to_string(),
            "no such column: nope".to_string(),
            5,
        );
        assert_eq!(encode(&failed, ExportFormat::Csv, "t"), "");
        assert_eq!(encode(&failed, ExportFormat::Json, "t"), "");
        assert_eq!(encode(&failed, ExportFormat::Insert, "t"), "");
        assert_eq!(encode(&failed, ExportFormat::SqlUpdates, "t"), "");
        assert_eq!(encode(&failed, ExportFormat::WhereClause, "t"), "");
        assert_eq!(
            encode_updates(&failed, "t", &RowKey::single("id"), &[], &failed.nulls, None),
            ""
        );
        assert_eq!(encode_where(&failed, None, &[], &failed.nulls, None), "");
    }

    #[test]
    fn row_json_matches_export_cell_rules() {
        use super::{row_to_json, value_to_json};
        // 单值：NULL → null，其余 JSON 字符串（引号 / 换行转义）
        assert_eq!(value_to_json("NULL"), "null");
        assert_eq!(value_to_json("abc"), "\"abc\"");
        assert_eq!(value_to_json("a\"b"), "\"a\\\"b\"");
        assert_eq!(value_to_json("a\nb"), "\"a\\nb\"");
        // 行对象：列名与值同口径（NULL → null，字符串照写）
        let columns = vec!["id".to_string(), "name".to_string(), "note".to_string()];
        let row = vec!["1".to_string(), "a\"b".to_string(), "NULL".to_string()];
        assert_eq!(
            row_to_json(&columns, &row, None),
            "{\n  \"id\": \"1\",\n  \"name\": \"a\\\"b\",\n  \"note\": null\n}"
        );
        // 缺列（分段抓取边界）：按缺失处理
        let short = vec!["1".to_string()];
        assert_eq!(
            row_to_json(&columns, &short, None),
            "{\n  \"id\": \"1\",\n  \"name\": null,\n  \"note\": null\n}"
        );
    }

    #[test]
    fn row_insert_shares_export_literal_rules() {
        use super::row_to_insert;
        let columns = vec!["id".to_string(), "name".to_string(), "qty".to_string()];
        // NULL 不加引号、数字原样、字符串单引号双写
        let row = vec!["1".to_string(), "O'Brien".to_string(), "NULL".to_string()];
        assert_eq!(
            row_to_insert("orders", &columns, &row, None),
            "INSERT INTO orders (id, name, qty) VALUES (1, 'O''Brien', NULL);"
        );
        // 标识符按需引号（只有含特殊字符的才包）
        let quoted = vec!["select".to_string(), "Order Details".to_string()];
        assert_eq!(
            row_to_insert("orders", &quoted, &["x".to_string(), "y".to_string()], None),
            "INSERT INTO orders (select, \"Order Details\") VALUES ('x', 'y');"
        );
        // 表名同样按需引号
        let plain = vec!["id".to_string()];
        assert_eq!(
            row_to_insert("Order Details", &plain, &["7".to_string()], None),
            "INSERT INTO \"Order Details\" (id) VALUES (7);"
        );
    }

    /// 三档 SQL 文本**共用一套**字面量口径：转义、数字 / 布尔不加引号、NULL 是字面量
    #[test]
    fn sql_text_formats_share_one_literal_rule() {
        let entry = entry(
            &["id", "name", "ok", "note"],
            &[
                &["1", "o'brien", "TRUE", "NULL"],
                &["2.5", "中文", "false", "-1e3"],
            ],
        );
        // UPDATE：键列不进 SET，其余列全给
        assert_eq!(
            encode_updates(
                &entry,
                "orders",
                &RowKey::single("id"),
                &entry.rows.matrix_text(),
                &entry.nulls,
                None
            ),
            "UPDATE orders SET name = 'o''brien', ok = TRUE, note = NULL WHERE id = 1;\n\
             UPDATE orders SET name = '中文', ok = FALSE, note = -1e3 WHERE id = 2.5;\n",
            "与 INSERT 档同一套字面量；`o'brien` 的单引号要双写"
        );
        // 无键的 WHERE：条件列 = **全部列**，每行一个括号
        assert_eq!(
            encode_where(&entry, None, &entry.rows.matrix_text(), &entry.nulls, None),
            "WHERE\n  (id = 1 AND name = 'o''brien' AND ok = TRUE AND note IS NULL)\n  \
             OR (id = 2.5 AND name = '中文' AND ok = FALSE AND note = -1e3);\n",
            "`= NULL` 永远不成立，要写 `IS NULL`"
        );
        // 有键的 WHERE：只用键列（短、能命中索引）
        assert_eq!(
            encode_where(
                &entry,
                Some(&RowKey::single("id")),
                &entry.rows.matrix_text(),
                &entry.nulls,
                None
            ),
            "WHERE\n  (id = 1)\n  OR (id = 2.5);\n",
            "给了键列就只用它，不混用全列"
        );
    }

    /// 复合键：顺序就是调用方给入的顺序；键值是 NULL 的行**跳过并在文首说明**
    #[test]
    fn updates_use_a_composite_key_and_skip_null_keys() {
        let entry = entry(
            &["id", "tenant", "name"],
            &[
                &["1", "a", "x"],
                &["NULL", "a", "该行没有键"],
                &["3", "b", "z"],
            ],
        );
        let key = RowKey::new(["tenant", "id"]).expect("两列复合键");
        assert_eq!(
            encode_updates(&entry, "orders", &key, &entry.rows.matrix_text(), &entry.nulls, None),
            "-- 无法生成：1 行的键值是 NULL（定位不到一行），已跳过\n\
             UPDATE orders SET name = 'x' WHERE tenant = 'a' AND id = 1;\n\
             UPDATE orders SET name = 'z' WHERE tenant = 'b' AND id = 3;\n",
            "`WHERE k = NULL` 永远不成立，而 `IS NULL` 可能匹配多行：只能跳过"
        );
    }

    /// 回绝口径（宁可回绝也不猜）：每种“拿不准”都有自己的说法
    #[test]
    fn sql_text_format_refusals_say_why() {
        let grid = entry(&["id", "name"], &[&["1", "x"]]);
        assert_eq!(
            encode_updates(&grid, "orders", &RowKey::single("oid"), &grid.rows.matrix_text(), &grid.nulls, None),
            "-- 无法生成：键列 oid 不在结果列里（列名要按结果集里的原样给）\n",
            "键列不在结果里：不静默降级成“拿第一列当键”"
        );
        assert_eq!(
            encode_where(
                &grid,
                Some(&RowKey::single("oid")),
                &grid.rows.matrix_text(),
                &grid.nulls,
                None
            ),
            "-- 无法生成：键列 oid 不在结果列里（列名要按结果集里的原样给）\n"
        );
        let only_key = entry(&["id"], &[&["1"]]);
        assert_eq!(
            encode_updates(
                &only_key,
                "orders",
                &RowKey::single("id"),
                &only_key.rows.matrix_text(),
                &only_key.nulls,
                None
            ),
            "-- 无法生成：结果里只有键列，没有可 SET 的列\n",
            "没有可改的列：不生成一句空 SET 的 UPDATE"
        );
        let no_rows = entry(&["id", "name"], &[]);
        assert_eq!(
            encode_updates(
                &no_rows,
                "orders",
                &RowKey::single("id"),
                &[],
                &no_rows.nulls,
                None
            ),
            "-- 无法生成：没有行可生成 UPDATE\n"
        );
        let all_null_keys = entry(&["id", "name"], &[&["NULL", "x"]]);
        assert_eq!(
            encode_updates(
                &all_null_keys,
                "orders",
                &RowKey::single("id"),
                &all_null_keys.rows.matrix_text(),
                &all_null_keys.nulls,
                None
            ),
            "-- 无法生成：1 行的键值是 NULL（定位不到一行），已跳过\n",
            "全被跳过时给的就是一行说明（不静默给空文件）"
        );
        // 编码层直调（没有键信息）：回绝，不给一份猜的 UPDATE
        assert_eq!(
            encode(&grid, ExportFormat::SqlUpdates, "orders"),
            "-- 无法生成：UPDATE 需要键列（哪几列能唯一定位一行），这份导出没拿到键信息\n"
        );
        // WHERE 档：没有行时给 `WHERE FALSE`（空谓词 = 匹配所有行，那是最危险的一种“差不多”）
        assert_eq!(
            encode(&no_rows, ExportFormat::WhereClause, "orders"),
            "WHERE FALSE;\n"
        );
    }

    /// 行比列短（抓取中的边界）：缺的格子按 NULL 算，与 JSON / INSERT 档同一条判据
    #[test]
    fn short_rows_treat_missing_cells_as_null() {
        let entry = entry(&["id", "note"], &[&["1"]]);
        assert_eq!(
            encode(&entry, ExportFormat::WhereClause, "orders"),
            "WHERE\n  (id = 1 AND note IS NULL);\n"
        );
        assert_eq!(
            encode_updates(
                &entry,
                "orders",
                &RowKey::single("id"),
                &entry.rows.matrix_text(),
                &entry.nulls,
                None
            ),
            "UPDATE orders SET note = NULL WHERE id = 1;\n"
        );
    }

    /// `RowKey`：空列表不是键；列名大小写敏感（结果集里叫什么就给什么）
    #[test]
    fn row_key_is_not_guessed() {
        assert!(RowKey::new(Vec::<String>::new()).is_none(), "空列表不是键");
        assert_eq!(RowKey::single("id").columns(), ["id".to_string()]);
        assert_eq!(
            RowKey::new(["tenant", "id"]).unwrap().columns(),
            ["tenant".to_string(), "id".to_string()]
        );
        let entry = entry(&["ID", "name"], &[&["1", "x"]]);
        assert!(
            encode_updates(
                &entry,
                "orders",
                &RowKey::single("id"),
                &entry.rows.matrix_text(),
                &entry.nulls,
                None
            )
            .starts_with("-- 无法生成："),
            "`id` 与结果里的 `ID` 不是同一列（大小写敏感，不给就回绝）"
        );
        assert_eq!(
            encode_updates(
                &entry,
                "orders",
                &RowKey::single("ID"),
                &entry.rows.matrix_text(),
                &entry.nulls,
                None
            ),
            "UPDATE orders SET name = 'x' WHERE ID = 1;\n"
        );
    }

    /// 接线用的分发：同一个 `key` 同时给菜单与落盘；没键时与 `encode_rows` 一致
    #[test]
    fn encode_rows_with_key_dispatches_only_for_updates() {
        let grid = entry(&["id", "name"], &[&["1", "x"]]);
        let key = RowKey::single("id");
        assert_eq!(
            encode_rows_with_key(
                &grid,
                ExportFormat::SqlUpdates,
                "orders",
                Some(&key),
                &grid.rows.matrix_text()
            ),
            "UPDATE orders SET name = 'x' WHERE id = 1;\n",
            "有键时 SQL Updates 真的出得来"
        );
        assert_eq!(
            encode_rows_with_key(&grid, ExportFormat::SqlUpdates, "orders", None, &grid.rows.matrix_text()),
            encode(&grid, ExportFormat::SqlUpdates, "orders"),
            "没键时回绝的口径与 `encode_rows` 一致"
        );
        for format in [
            ExportFormat::Csv,
            ExportFormat::Json,
            ExportFormat::Insert,
            ExportFormat::WhereClause,
        ] {
            assert_eq!(
                encode_rows_with_key(&grid, format, "orders", Some(&key), &grid.rows.matrix_text()),
                encode(&grid, format, "orders"),
                "{} 不受键影响",
                format.label()
            );
        }
    }

    /// 两档的元数据：与 INSERT 档共用 `.sql` 扩展名；哪一档要键由数据（不是调用点）说
    #[test]
    fn sql_text_format_metadata_is_complete() {
        let labels: Vec<&str> = ExportFormat::SQL_TEXT.iter().map(|f| f.label()).collect();
        assert_eq!(labels, ["SQL Updates", "WHERE 子句"]);
        let extensions: Vec<&str> = ExportFormat::SQL_TEXT
            .iter()
            .map(|f| f.extension())
            .collect();
        assert_eq!(extensions, ["sql", "sql"], "三档 SQL 文本共用一个扩展名");
        for format in ExportFormat::SQL_TEXT {
            assert!(!format.is_duckdb_backed(), "{} 在本地编码", format.label());
            assert!(!format.detail().is_empty(), "文件对话框说明不能空着");
            assert_eq!(
                default_file_name(Some("SELECT * FROM orders"), 1, format),
                "orders.sql",
                "默认文件名跟 INSERT 档同口径"
            );
        }
        assert_eq!(
            default_file_name(None, 2, ExportFormat::WhereClause),
            "result_2.sql"
        );
        assert!(ExportFormat::SqlUpdates.requires_row_key(), "UPDATE 要键列");
        assert!(
            !ExportFormat::WhereClause.requires_row_key(),
            "WHERE 子句不要键列"
        );
        // `ALL` 是“有网格就能给”的那几档：新两档不塞进去（塞了所有调用方的菜单都会变）
        assert!(!ExportFormat::ALL.contains(&ExportFormat::SqlUpdates));
        assert!(!ExportFormat::ALL.contains(&ExportFormat::WhereClause));
    }
}
