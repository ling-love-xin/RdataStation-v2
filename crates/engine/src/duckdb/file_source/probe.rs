//! 映射设计器的探测层：**只读**，不建任何对象。
//!
//! 两层事实：
//! 1. 列与类型：对一组的"源形状"跑 `DESCRIBE`（不落盘、不建视图）；合并档再看抽样文件
//!    的覆盖度（某列在几份文件里出现、类型是否一致）——`union_by_name` 会补 NULL，
//!    用户得先看见"这列只有 3/8 的文件有"。
//! 2. 试查：跑 `SELECT * FROM (产物形状) LIMIT n`，只报行数 / 列数或内核的错。
//!    `CREATE VIEW` 不校验数据（懒执行），所以"能不能真读出来"只能靠真读一次。
//!
//! 全部走 `file_source` 会话（与安装同一把连接口径），因此扩展目录 / 项目库上下文一致。

use duckdb::Connection;

use super::install::with_memory_connection;
use super::model::{Draft, GroupDraft, GroupKind, ProbeColumn, ProbeTarget, Shape, TryReport};
use super::sql::{planned_objects, source_select, target_select};

/// 合并档抽样几份文件算覆盖度（再多也只是让面板更慢）。
const SAMPLE_FILES: usize = 8;

/// 试查的默认行数上限。
pub const TRY_LIMIT: usize = 100;

/// 给整个草稿做一次探测（每个生效组一条）：默认抽查 [`SAMPLE_FILES`] 份文件。
pub fn probe(draft: &Draft) -> Result<Vec<ProbeTarget>, String> {
    probe_with_limit(draft, SAMPLE_FILES)
}

/// 全量探测：合并档逐个文件 `DESCRIBE`（文件多时明显更慢，但冲突不漏）。
pub fn probe_all(draft: &Draft) -> Result<Vec<ProbeTarget>, String> {
    probe_with_limit(draft, usize::MAX)
}

fn probe_with_limit(draft: &Draft, sample: usize) -> Result<Vec<ProbeTarget>, String> {
    with_memory_connection(|conn| {
        ensure_excel(conn, draft);
        Ok(probe_with(conn, draft, sample))
    })
}

/// 试查一组：把前 `limit` 行搬回来（全列 `::VARCHAR`，面板照原样摆表格）。
pub fn try_read(draft: &Draft, kind: GroupKind, limit: usize) -> Result<TryReport, String> {
    let group = draft
        .group(kind)
        .ok_or_else(|| format!("草稿里没有 {} 组", kind.label()))?;
    if group.selected_count() == 0 {
        return Err(format!("{} 组一个文件都没勾选", kind.label()));
    }
    let files = group.selected_paths();
    let select = target_select(group, &files);
    let limit = limit.max(1);
    with_memory_connection(|conn| {
        ensure_excel(conn, draft);
        // 全列先转文本：混合类型 / DECIMAL / TIMESTAMP 都能原样带回，
        // 不用在 Rust 侧逐类型分支（也从根上避开 `FromSql` 的类型不匹配）。
        let sql = format!("SELECT COLUMNS(*)::VARCHAR FROM ({select}) LIMIT {limit}");
        let mut statement = conn.prepare(&sql).map_err(clean_error)?;
        let columns: Vec<String> = (0..statement.column_count())
            .map(|index| {
                statement
                    .column_name(index)
                    .map(|name| name.to_string())
                    .unwrap_or_default()
            })
            .collect();
        let mut rows = statement.query([]).map_err(clean_error)?;
        let mut out: Vec<Vec<String>> = Vec::new();
        while let Some(row) = rows.next().map_err(clean_error)? {
            let mut line = Vec::with_capacity(columns.len());
            for index in 0..columns.len() {
                let value: Option<String> = row.get(index).map_err(clean_error)?;
                line.push(value.unwrap_or_else(|| "NULL".to_string()));
            }
            out.push(line);
        }
        let note = format!(
            "读到 {} 行 · {} 列（上限 {limit}）",
            out.len(),
            columns.len()
        );
        Ok(TryReport {
            columns,
            rows: out,
            note,
        })
    })
}

// ---------------------------------------------------------------- 内部

pub(super) fn probe_with(conn: &Connection, draft: &Draft, sample: usize) -> Vec<ProbeTarget> {
    let planned = planned_objects(draft);
    draft
        .effective_groups()
        .map(|group| probe_group(conn, group, &planned, sample))
        .collect()
}

fn probe_group(
    conn: &Connection,
    group: &GroupDraft,
    planned: &[super::model::PlannedObject],
    sample: usize,
) -> ProbeTarget {
    let files = group.selected_paths();
    let names: Vec<&str> = planned
        .iter()
        .filter(|object| object.group == group.kind)
        .map(|object| object.name.as_str())
        .collect();
    let label = match (names.first(), names.len()) {
        (Some(first), 1) => (*first).to_string(),
        (Some(first), _) => format!("{first} …"),
        _ => group.kind.label().to_string(),
    };

    let base = if merged(group, &files) {
        describe(conn, &source_select(group, &files))
    } else {
        describe(conn, &source_select(group, &files[..1]))
    };

    match base {
        Ok(columns) => {
            let columns = coverage(conn, group, &files, columns, sample);
            let issues = conflicts(&columns);
            ProbeTarget {
                kind: group.kind,
                label,
                object_count: group.object_count(),
                form: group.form,
                columns,
                issues,
                error: None,
            }
        }
        Err(error) => ProbeTarget {
            kind: group.kind,
            label,
            object_count: group.object_count(),
            form: group.form,
            columns: Vec::new(),
            issues: Vec::new(),
            error: Some(error),
        },
    }
}

/// 从覆盖度反推"要人看一眼"的两类事实（原型 `.mapissues` 的文案口子）：
/// 有文件缺这一列、或同一列在不同文件里类型不一致。
fn conflicts(columns: &[ProbeColumn]) -> Vec<String> {
    let mut out = Vec::new();
    for column in columns {
        let Some((hit, total)) = column.coverage.split_once('/') else {
            continue;
        };
        let hit: usize = hit.parse().unwrap_or(0);
        let total: usize = total.parse().unwrap_or(0);
        if total > 1 && hit < total {
            out.push(format!(
                "`{}` 只在 {hit}/{total} 份抽样文件里出现，合并后缺的补 NULL",
                column.name
            ));
        } else if column.warn {
            out.push(format!(
                "`{}` 在抽样文件间类型不一致，合并后按首个文件的类型统一",
                column.name
            ));
        }
    }
    out
}

/// 这一组是不是"多文件合成一张"（只有它能算覆盖度）。
fn merged(group: &GroupDraft, files: &[String]) -> bool {
    group.kind.can_union() && files.len() > 1 && matches!(group.shape, Shape::Union | Shape::Units)
}

struct Col {
    name: String,
    ty: String,
}

fn describe(conn: &Connection, select: &str) -> Result<Vec<Col>, String> {
    let mut statement = conn
        .prepare(&format!("DESCRIBE {select}"))
        .map_err(clean_error)?;
    let mut rows = statement.query([]).map_err(clean_error)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(clean_error)? {
        let name: String = row.get(0).map_err(clean_error)?;
        let ty: String = row.get(1).map_err(clean_error)?;
        out.push(Col { name, ty });
    }
    Ok(out)
}

/// 覆盖度：单文件档一律 `1/1`；合并档对最多 [`SAMPLE_FILES`] 份文件逐个探测，
/// 统计"几份有这一列"，并把"某份没有 / 类型不同"标成 `warn`。
fn coverage(
    conn: &Connection,
    group: &GroupDraft,
    files: &[String],
    base: Vec<Col>,
    sample: usize,
) -> Vec<ProbeColumn> {
    if !merged(group, files) {
        return base
            .into_iter()
            .map(|column| ProbeColumn {
                name: column.name,
                ty: column.ty,
                coverage: "1/1".to_string(),
                warn: false,
            })
            .collect();
    }
    let sample: Vec<&String> = files.iter().take(sample.min(files.len())).collect();
    let probed: Vec<Vec<Col>> = sample
        .iter()
        .filter_map(|path| describe(conn, &source_select(group, &[(*path).clone()])).ok())
        .collect();
    let total = probed.len().max(1);
    base.into_iter()
        .map(|column| {
            let mut hit = 0usize;
            let mut warn = false;
            for columns in &probed {
                match columns
                    .iter()
                    .find(|other| other.name.eq_ignore_ascii_case(&column.name))
                {
                    Some(other) => {
                        hit += 1;
                        if !other.ty.eq_ignore_ascii_case(&column.ty) {
                            warn = true;
                        }
                    }
                    // 有的文件没这列：union_by_name 会给它补 NULL，这正是要看的事实
                    None => warn = true,
                }
            }
            ProbeColumn {
                name: column.name,
                ty: column.ty,
                coverage: format!("{hit}/{total}"),
                warn,
            }
        })
        .collect()
}

/// excel 组要先有扩展才能 `DESCRIBE`。**尽力而为**：装不上不在这里失败，
/// 让真正的 `read_xlsx` 报错带出内核原文（比这里编一句更像回事）。
fn ensure_excel(conn: &Connection, draft: &Draft) {
    if draft.group(GroupKind::Excel).is_some() {
        let _ = crate::duckdb::extensions::ensure(
            conn,
            crate::duckdb::extensions::ExtensionAbility::Excel,
        );
    }
    // 写了 `encoding`：探测这一步就要认码表，否则 DESCRIBE 直接 `Unsupported encoding`
    if draft.uses_encoding() {
        let _ = crate::duckdb::extensions::ensure(
            conn,
            crate::duckdb::extensions::ExtensionAbility::Encodings,
        );
    }
}

/// DuckDB 的错误串带一串 "Error: ..." 前缀与 IO 细节，面板只留第一行有效信息。
fn clean_error(error: impl std::fmt::Display) -> String {
    let text = error.to_string();
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("未知错误")
        .trim()
        .to_string()
}
