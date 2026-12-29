//! 文件源 → SQL：**纯文本**，不碰连接。
//!
//! 三件事都在这里，且都可以单测：
//! - 命名（schema / 表名 / slug / 唯一化）；
//! - 计划（把 [`Draft`] 摊成完整 DDL；预览面板显示的就是它）；
//! - 校验（执行前把用户手改的 SQL 过一遍白名单，只放行 `CREATE SCHEMA/VIEW/TABLE`）。
//!
//! 安全口径见 `docs/architecture/layout/add-source-spec.md` §5：**不 DROP、不写项目外**。
//! 校验是"防呆"而不是沙箱——真正的兜底是"只连项目分析库 + 事务"，但把明显越界的语句挡在
//! 执行之前，用户能当场看到原因。

use super::model::{DataForm, Draft, GroupDraft, GroupKind, Issue, PlannedObject, PoolMode, Shape};

/// schema 统一前缀：`src_*`。面板按这个前缀认"用户文件源"。
pub const SCHEMA_PREFIX: &str = "src_";

/// 内置文件源的 schema 名（保留字）：项目文件资源 / 全局资产。
pub const BUILTIN_SCHEMAS: [&str; 2] = ["project", "global"];

/// 是不是用户文件源的 schema 名（`src` 或 `src_*`，全小写 ascii + 下划线）。
pub fn is_source_schema(name: &str) -> bool {
    if name.is_empty()
        || !name
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
    {
        return false;
    }
    name == "src" || name.starts_with(SCHEMA_PREFIX)
}

/// 是不是文件源模块管的 schema：用户源或内置源（`project` / `global`）。
///
/// 判据只给"能不能建 / 删 / 列"用；改名与移除资格由上层按内置/用户分开。
pub fn is_managed_schema(name: &str) -> bool {
    is_source_schema(name)
        || BUILTIN_SCHEMAS
            .iter()
            .any(|builtin| builtin.eq_ignore_ascii_case(name))
}

/// 是不是内置源的 schema（不可移除、不可被用户源抢名）。
pub fn is_builtin_schema(name: &str) -> bool {
    BUILTIN_SCHEMAS
        .iter()
        .any(|builtin| builtin.eq_ignore_ascii_case(name))
}

/// 标识符引用（双引号，内部双写）。
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// 字符串字面量（单引号，内部单写）。DuckDB 不把反斜杠当转义，Windows 路径原样可用。
pub fn quote_path(path: &str) -> String {
    format!("'{}'", path.replace('\'', "''"))
}

/// 把任意文本折成 ascii 小写标识符片段：非 ascii 字符直接丢掉（中文名不硬翻），
/// 标点与空白折成 `_`，连续 `_` 合并、首尾去掉。
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_ascii() && !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

/// 重名加 `_2` / `_3`…（DuckDB 标识符大小写不敏感，按不敏感比较）。
pub fn unique_name(base: &str, taken: &[String]) -> String {
    let base = if base.is_empty() { "t" } else { base };
    let hit = |candidate: &str| {
        taken
            .iter()
            .any(|used| used.eq_ignore_ascii_case(candidate))
    };
    if !hit(base) {
        return base.to_string();
    }
    let mut n = 2u32;
    loop {
        let candidate = format!("{base}_{n}");
        if !hit(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// 由显示名派生 schema 名（`src_<slug>`；中文名折不出东西时退回 `src`）。
pub fn schema_for(name: &str, taken: &[String]) -> String {
    let base = slug(name);
    let candidate = if base.is_empty() {
        SCHEMA_PREFIX.trim_end_matches('_').to_string()
    } else {
        format!("{SCHEMA_PREFIX}{base}")
    };
    let chosen = unique_name(&candidate, taken);
    // 唯一化可能把 `src` 变成 `src_2`，仍在 `src_*` 域内；这里不再二次加前缀。
    chosen
}

/// 路径按**两种分隔符**切段：文件源里既有 Windows 反斜杠也有 POSIX 正斜杠，且与宿主
/// 平台无关（Linux 上也可能登记一条 `D:\…` 的路径，或反过来）。用 `std::path::Path`
/// 会让「另一平台的路径」被当成单个文件名，表名从 `q1` 退化成 `d_a_q1`。
fn path_segments(path: &str) -> Vec<&str> {
    path.split(['\\', '/'])
        .filter(|seg| !seg.is_empty())
        .collect()
}

/// 文件名去扩展名（`q1.csv` → `q1`；`.hidden` 这类点开头的名字原样保留）。
fn file_stem_of(path: &str) -> String {
    let segments = path_segments(path);
    let Some(last) = segments.last() else {
        return String::new();
    };
    match last.rfind('.') {
        Some(dot) if dot > 0 => last[..dot].to_string(),
        _ => (*last).to_string(),
    }
}

/// 直接父目录名（`…/2024/q1.csv` → `2024`；没有父目录时为空）。
fn parent_name_of(path: &str) -> String {
    let segments = path_segments(path);
    if segments.len() < 2 {
        return String::new();
    }
    segments[segments.len() - 2].to_string()
}

/// 由文件路径派生表名（stem 折 slug；中文 stem 退回 `t`）。
pub fn table_name_for(path: &str, taken: &[String]) -> String {
    let base = slug(&file_stem_of(path));
    let base = if base.is_empty() {
        "t".to_string()
    } else {
        base
    };
    unique_name(&base, taken)
}

/// 合并档的表名：`<父目录名>_<组>`（父目录折不出东西时 `<组>_all`）。
pub fn union_table_name(group: &GroupDraft, taken: &[String]) -> String {
    let parent = group
        .selected()
        .next()
        .map(|file| slug(&parent_name_of(&file.path)))
        .unwrap_or_default();
    let base = if parent.is_empty() {
        format!("{}_all", group.kind.key())
    } else {
        format!("{parent}_{}", group.kind.key())
    };
    unique_name(&base, taken)
}

/// 「其他」池合并成一张时的表名：`<池里第一个文件的父目录>_rest`（折不出东西时 `<组>_rest`）。
pub fn pool_union_name(kind: GroupKind, first: Option<&str>, taken: &[String]) -> String {
    let parent = first
        .map(|path| slug(&parent_name_of(path)))
        .unwrap_or_default();
    let base = if parent.is_empty() {
        format!("{}_rest", kind.key())
    } else {
        format!("{parent}_rest")
    };
    unique_name(&base, taken)
}

struct ObjectPlan {
    name: String,
    sql: String,
}

fn make_object(schema: &str, form: DataForm, name: String, select: String) -> ObjectPlan {
    ObjectPlan {
        sql: format!(
            "CREATE OR REPLACE {} {}.{} AS\n{};",
            form.object_keyword(),
            quote_ident(schema),
            quote_ident(&name),
            select
        ),
        name,
    }
}

/// 把一个组摊成"对象清单"（名字 + 建对象语句），名字在 schema 内唯一。
fn layout_group(group: &GroupDraft, schema: &str, taken: &mut Vec<String>) -> Vec<ObjectPlan> {
    let mut out = Vec::new();
    let form = group.form;

    match group.shape {
        Shape::Union => {
            let name = union_table_name(group, taken);
            taken.push(name.clone());
            out.push(make_object(schema, form, name, union_select(group)));
        }
        Shape::PerFile => {
            for file in group.selected() {
                let name = table_name_for(&file.path, taken);
                taken.push(name.clone());
                out.push(make_object(
                    schema,
                    form,
                    name,
                    single_select(group, &file.path),
                ));
            }
        }
        Shape::Units => {
            for unit in group.units_with_files() {
                let base = slug(&unit.name);
                let base = if base.is_empty() {
                    "unit".to_string()
                } else {
                    base
                };
                let name = unique_name(&base, taken);
                taken.push(name.clone());
                out.push(make_object(
                    schema,
                    form,
                    name,
                    union_files(group, &group.unit_files(unit)),
                ));
            }
            // 「其他」池：一个文件都不许丢——每文件一张，或全并一张
            let pool: Vec<String> = group.pool().iter().map(|file| file.path.clone()).collect();
            match group.pool_mode {
                PoolMode::PerFile => {
                    for path in &pool {
                        let name = table_name_for(path, taken);
                        taken.push(name.clone());
                        out.push(make_object(schema, form, name, single_select(group, path)));
                    }
                }
                PoolMode::Union => {
                    if !pool.is_empty() {
                        let name =
                            pool_union_name(group.kind, pool.first().map(String::as_str), taken);
                        taken.push(name.clone());
                        out.push(make_object(schema, form, name, union_files(group, &pool)));
                    }
                }
            }
        }
        Shape::Lines => {
            let params = params_sql(GroupKind::Text, &group.params);
            for file in group.selected() {
                let name = table_name_for(&file.path, taken);
                taken.push(name.clone());
                out.push(make_object(
                    schema,
                    form,
                    name,
                    lines_select(&quote_path(&file.path), &params),
                ));
            }
        }
        Shape::Whole => {
            let params = params_sql(group.kind, &group.params);
            for file in group.selected() {
                let name = table_name_for(&file.path, taken);
                taken.push(name.clone());
                out.push(make_object(
                    schema,
                    form,
                    name,
                    whole_text_select(&quote_path(&file.path), &params),
                ));
            }
        }
    }
    out
}

/// 完整 DDL（配置映射）；预览面板显示的就是这段。
pub fn plan(draft: &Draft) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!(
        "-- 文件源：{}",
        if draft.name.is_empty() {
            &draft.schema
        } else {
            &draft.name
        }
    ));
    lines.push(format!(
        "-- 根路径：{}",
        draft.roots.join("；").if_empty("（未选）")
    ));
    lines.push(String::new());
    lines.push(format!(
        "CREATE SCHEMA IF NOT EXISTS {};",
        quote_ident(&draft.schema)
    ));

    let mut taken: Vec<String> = Vec::new();
    for group in draft.effective_groups() {
        lines.push(String::new());
        lines.push(format!(
            "-- {} · {} · {}",
            group.kind.label(),
            group.shape.label(),
            group.form.label()
        ));
        for object in layout_group(group, &draft.schema, &mut taken) {
            lines.push(object.sql);
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

/// 计划里的产物清单（不生成 SQL；预览计数与"发现"对账用）。
pub fn planned_objects(draft: &Draft) -> Vec<PlannedObject> {
    let mut taken: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for group in draft.effective_groups() {
        for object in layout_group(group, &draft.schema, &mut taken) {
            out.push(PlannedObject {
                schema: draft.schema.clone(),
                name: object.name,
                group: group.kind,
                form: group.form,
            });
        }
    }
    out
}

/// 校验一段 SQL 能不能按"文件源安装"执行。返回**所有**问题（有 `Error` 就不该执行）。
pub fn check(sql: &str, expected_schema: &str) -> Vec<Issue> {
    let mut issues = Vec::new();
    let statements = split_statements(sql);
    if statements.is_empty() {
        issues.push(Issue::error("没有任何语句"));
        return issues;
    }
    for statement in &statements {
        if let Err(issue) = check_statement(statement, expected_schema) {
            issues.push(issue);
        }
    }
    if issues
        .iter()
        .all(|issue| issue.level != super::model::IssueLevel::Error)
    {
        issues.push(Issue::info(format!(
            "{} 条语句，按顺序执行",
            statements.len()
        )));
    }
    issues
}

fn check_statement(statement: &str, expected_schema: &str) -> Result<(), Issue> {
    let tokens = tokenize(statement);
    let Some(first) = tokens.first() else {
        return Err(Issue::error("空语句"));
    };
    let head = first.text.to_ascii_lowercase();

    if head != "create" {
        let what = if first.text.is_empty() {
            "未知"
        } else {
            &first.text
        };
        return Err(Issue::error(format!(
            "只允许 CREATE SCHEMA / CREATE VIEW / CREATE TABLE（这一条以 `{what}` 开头）"
        )));
    }

    let mut index = 1usize;
    // CREATE OR REPLACE ...
    if word_is(&tokens, index, "or") && word_is(&tokens, index + 1, "replace") {
        index += 2;
    }
    // CREATE TEMP/TEMPORARY VIEW 不收：临时对象不在项目库里，重开就没了
    if word_is(&tokens, index, "temp") || word_is(&tokens, index, "temporary") {
        return Err(Issue::error(
            "不允许 CREATE TEMP：文件源必须是项目级的（重开项目还在）",
        ));
    }

    if word_is(&tokens, index, "schema") {
        let mut cursor = index + 1;
        if let Some(issue) = skip_if_not_exists(&tokens, &mut cursor) {
            return Err(issue);
        }
        let Some(name) = tokens.get(cursor) else {
            return Err(Issue::error("CREATE SCHEMA 少了 schema 名"));
        };
        if !name.text.eq_ignore_ascii_case(expected_schema) {
            return Err(Issue::error(format!(
                "只能建目标 schema `{expected_schema}`，不允许建 `{}`",
                name.text
            )));
        }
        if matches!(tokens.get(cursor + 1), Some(token) if token.is_dot()) {
            return Err(Issue::error("CREATE SCHEMA 不接受多级名字"));
        }
        return Ok(());
    }

    if word_is(&tokens, index, "view") || word_is(&tokens, index, "table") {
        let kind = tokens[index].text.to_ascii_lowercase();
        let mut cursor = index + 1;
        if let Some(issue) = skip_if_not_exists(&tokens, &mut cursor) {
            return Err(issue);
        }
        let Some(schema) = tokens.get(cursor) else {
            return Err(Issue::error(format!("CREATE {kind} 少了对象名")));
        };
        if !matches!(tokens.get(cursor + 1), Some(token) if token.is_dot()) {
            return Err(Issue::error(format!(
                "对象名必须写成 `{expected_schema}.<表名>`（不带 schema 会落进 main）"
            )));
        }
        let Some(object) = tokens.get(cursor + 2) else {
            return Err(Issue::error("`schema.` 后面少了表名"));
        };
        if object.is_dot() || object.text.is_empty() {
            return Err(Issue::error("表名为空"));
        }
        if !schema.text.eq_ignore_ascii_case(expected_schema) {
            return Err(Issue::error(format!(
                "只能写目标 schema `{expected_schema}`，不允许写 `{}`",
                schema.text
            )));
        }
        if matches!(tokens.get(cursor + 3), Some(token) if token.is_dot()) {
            return Err(Issue::error(format!(
                "对象名只允许两层 `{expected_schema}.表`，不接受三级名字"
            )));
        }
        return Ok(());
    }

    Err(Issue::error(match tokens.get(index) {
        Some(token) => format!(
            "只允许 CREATE SCHEMA / VIEW / TABLE（发现 `CREATE {}`）",
            token.text
        ),
        None => "CREATE 后面缺少对象类型".to_string(),
    }))
}

fn skip_if_not_exists(tokens: &[Token], cursor: &mut usize) -> Option<Issue> {
    if word_is(tokens, *cursor, "if") {
        if !word_is(tokens, *cursor + 1, "not") || !word_is(tokens, *cursor + 2, "exists") {
            return Some(Issue::error("`IF` 后面只接受 `NOT EXISTS`"));
        }
        *cursor += 3;
    }
    None
}

/// 大小写不敏感的词比较（SQL 关键字不区分大小写，这里不能只对第一个词转小写）。
fn word_is(tokens: &[Token], index: usize, expect: &str) -> bool {
    tokens
        .get(index)
        .is_some_and(|token| token.text.eq_ignore_ascii_case(expect))
}

// ---------------------------------------------------------------- SQL 片段

fn path_list(files: &[String]) -> String {
    match files {
        [one] => quote_path(one),
        many => {
            let inner = many
                .iter()
                .map(|path| quote_path(path))
                .collect::<Vec<_>>()
                .join(", ");
            format!("[{inner}]")
        }
    }
}

/// 读入参数拼进 reader 调用：**只放行该组 allowlist 里的键**，且等于默认值不写。
fn params_sql(kind: GroupKind, params: &[(String, String)]) -> String {
    let mut out = String::new();
    for (key, value) in params {
        let Some(spec) = kind
            .param_specs()
            .iter()
            .find(|spec| spec.key == key.as_str())
        else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() || value == spec.default {
            continue;
        }
        let literal = if spec.is_select() {
            // 下拉项是我们自己列的固定枚举，直接当标识符写（false / true / auto …）
            if !spec.options.contains(&value) {
                continue;
            }
            value.to_string()
        } else if value.chars().all(|ch| ch.is_ascii_digit()) {
            value.to_string()
        } else {
            // 其余自由文本（分隔符 / 编码 / 工作表 / 区域）一律当字符串字面量
            quote_path(value)
        };
        out.push_str(&format!(", {key} = {literal}"));
    }
    out
}

/// 一组的 reader 调用。`union` 只对能合并的组有意义（`union_by_name + filename`）。
fn call_for(group: &GroupDraft, files: &[String], union: bool) -> String {
    let list = path_list(files);
    let extra = if union {
        ", union_by_name = true, filename = true"
    } else {
        ""
    };
    let params = params_sql(group.kind, &group.params);
    match group.kind {
        GroupKind::Csv => format!("read_csv_auto({list}{extra}{params})"),
        GroupKind::Parquet => format!("read_parquet({list}{extra}{params})"),
        GroupKind::Json => format!("read_json_auto({list}{extra}{params})"),
        // excel 只能一个文件一个调用（`read_xlsx` 不收列表）
        GroupKind::Excel => format!("read_xlsx({list}{params})"),
        // read_text 收文件列表，但只有 allow_empty 一个参数
        GroupKind::Text | GroupKind::NonData => format!("read_text({list}{params})"),
    }
}

/// 表格组按映射投影：保留 / 改名 / `TRY_CAST`。映射为空（或全丢）→ `SELECT *`。
fn project(group: &GroupDraft, call: &str) -> String {
    if !group.mapping_active() {
        return format!("SELECT * FROM {call}");
    }
    let mut items: Vec<String> = Vec::new();
    for map in group.mapping.iter().filter(|map| map.keep) {
        let target = map.to.trim();
        if target.is_empty() {
            continue;
        }
        let mut expr = quote_ident(&map.src);
        if let Some(ty) = map.ty.as_deref().map(str::trim).filter(|ty| !ty.is_empty())
            && is_safe_type(ty)
        {
            expr = format!("TRY_CAST({expr} AS {ty})");
        }
        if !target.eq_ignore_ascii_case(&map.src) {
            expr = format!("{expr} AS {}", quote_ident(target));
        }
        items.push(expr);
    }
    if items.is_empty() {
        return format!("SELECT * FROM {call}");
    }
    format!("SELECT {} FROM {call}", items.join(", "))
}

/// 类型文本是拼进 SQL 的：只放过类型名里会出现的字符，`;` / 引号 / `--` 一律视为非法
/// （非法就退回原类型，不 CAST，也不报错打断整源）。
pub fn is_safe_type(ty: &str) -> bool {
    !ty.is_empty()
        && ty.len() <= 64
        && ty.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(ch, ' ' | ',' | '(' | ')' | '.' | '[' | ']' | '_')
        })
}

fn union_select(group: &GroupDraft) -> String {
    union_files(group, &group.selected_paths())
}

/// 合并成一表。
///
/// 表格组走 `union_by_name + filename`；**非表格组（excel / 文本）reader 不支持合并**，
/// 兜底是逐文件 `UNION ALL`——宁可让列不一致当场报错，也绝不静默只读第一个文件
/// （旧实现就是掉进 `single_select` 把其余文件吞掉的）。
fn union_files(group: &GroupDraft, files: &[String]) -> String {
    if group.kind.can_union() {
        return project(group, &call_for(group, files, true));
    }
    let parts: Vec<String> = files
        .iter()
        .map(|path| single_select(group, path))
        .collect();
    if parts.is_empty() {
        return "SELECT NULL WHERE false".to_string();
    }
    parts.join("\nUNION ALL\n")
}

fn single_select(group: &GroupDraft, path: &str) -> String {
    let quoted = quote_path(path);
    let kind = group.kind;
    match kind {
        GroupKind::Text => {
            let params = params_sql(GroupKind::Text, &group.params);
            match group.shape {
                Shape::Whole => whole_text_select(&quoted, &params),
                _ => lines_select(&quoted, &params),
            }
        }
        GroupKind::NonData => {
            let params = params_sql(GroupKind::NonData, &group.params);
            whole_text_select(&quoted, &params)
        }
        _ => project(group, &call_for(group, &[path.to_string()], false)),
    }
}

/// 文本按行展开。
///
/// `read_text` **只认 `allow_empty`**：旧写法 `read_text(p, columns = {...})` 在 2.0.1 上
/// 必报 `Binder Error: Invalid named parameter "columns"`。它自带的固定列就是
/// `filename / content / size / last_modified`，投影只能在 SELECT 层做。
/// 拆行用 `string_split_regex('\r?\n')`：Windows 的 CRLF 用 `chr(10)` 拆会留一个 `\r`。
fn lines_select(quoted: &str, params: &str) -> String {
    format!(
        "SELECT filename, unnest(string_split_regex(content, '\\r?\\n')) AS line\n\
         FROM read_text({quoted}{params})"
    )
}

fn whole_text_select(quoted: &str, params: &str) -> String {
    format!("SELECT * FROM read_text({quoted}{params})")
}

/// **源形状**（不含映射 / 不含 CAST）：探测（`DESCRIBE`）只看这个，
/// 列映射要能选到源里的原始列，不能被上一轮映射反过来影响。
pub fn source_select(group: &GroupDraft, files: &[String]) -> String {
    let list = path_list(files);
    match group.kind {
        GroupKind::Text => {
            let params = params_sql(GroupKind::Text, &group.params);
            match group.shape {
                Shape::Whole => whole_text_select(&list, &params),
                _ => lines_select(&list, &params),
            }
        }
        GroupKind::NonData => {
            whole_text_select(&list, &params_sql(GroupKind::NonData, &group.params))
        }
        _ => {
            let union = group.kind.can_union() && files.len() > 1;
            format!("SELECT * FROM {}", call_for(group, files, union))
        }
    }
}

/// **产物形状**（映射已生效）：试查 / 预览用，与 `layout_group` 产出的 SELECT 同形。
pub fn target_select(group: &GroupDraft, files: &[String]) -> String {
    match group.kind {
        GroupKind::Text | GroupKind::NonData => source_select(group, files),
        _ => {
            let union = group.kind.can_union() && files.len() > 1;
            project(group, &call_for(group, files, union))
        }
    }
}

// ---------------------------------------------------------------- 语句切分

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    Word,
    Dot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    text: String,
    kind: TokenKind,
    /// 带引号的标识符（大小写仍然不敏感，这里只用来判"这是不是一个整体名字"）。
    quoted: bool,
}

impl Token {
    fn is_dot(&self) -> bool {
        self.kind == TokenKind::Dot
    }
}

/// 切分语句：引号 / 行注释 / 块注释里的 `;` 不算分隔符。
fn split_statements(sql: &str) -> Vec<String> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut current = String::new();
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;

    while index < chars.len() {
        let ch = chars[index];
        let next = chars.get(index + 1).copied();

        if in_line_comment {
            if ch == '\n' {
                in_line_comment = false;
                current.push('\n');
            }
            index += 1;
            continue;
        }
        if in_block_comment {
            if ch == '*' && next == Some('/') {
                in_block_comment = false;
                index += 2;
                continue;
            }
            index += 1;
            continue;
        }
        if in_single {
            current.push(ch);
            if ch == '\'' {
                if next == Some('\'') {
                    current.push('\'');
                    index += 2;
                    continue;
                }
                in_single = false;
            }
            index += 1;
            continue;
        }
        if in_double {
            current.push(ch);
            if ch == '"' {
                if next == Some('"') {
                    current.push('"');
                    index += 2;
                    continue;
                }
                in_double = false;
            }
            index += 1;
            continue;
        }

        match ch {
            '\'' => {
                in_single = true;
                current.push(ch);
            }
            '"' => {
                in_double = true;
                current.push(ch);
            }
            '-' if next == Some('-') => {
                in_line_comment = true;
                index += 2;
                continue;
            }
            '/' if next == Some('*') => {
                in_block_comment = true;
                index += 2;
                continue;
            }
            ';' => {
                let trimmed = current.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
        index += 1;
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_string());
    }
    out
}

/// 极简分词：够用来判"这条语句在动谁"，不追求完整 SQL 语法。
fn tokenize(statement: &str) -> Vec<Token> {
    let chars: Vec<char> = statement.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch.is_whitespace() {
            index += 1;
            continue;
        }
        if ch == '.' {
            tokens.push(Token {
                text: ".".to_string(),
                kind: TokenKind::Dot,
                quoted: false,
            });
            index += 1;
            continue;
        }
        if ch == '"' {
            let mut text = String::new();
            index += 1;
            while index < chars.len() {
                let c = chars[index];
                if c == '"' {
                    if chars.get(index + 1) == Some(&'"') {
                        text.push('"');
                        index += 2;
                        continue;
                    }
                    index += 1;
                    break;
                }
                text.push(c);
                index += 1;
            }
            tokens.push(Token {
                text,
                kind: TokenKind::Word,
                quoted: true,
            });
            continue;
        }
        // 非标识符起始字符（`(`, `,` 等）：跳过，切分出词就够判目标了
        if !(ch.is_alphanumeric() || ch == '_') {
            index += 1;
            continue;
        }
        let mut text = String::new();
        while index < chars.len() {
            let c = chars[index];
            if c.is_alphanumeric() || c == '_' {
                text.push(c);
                index += 1;
            } else {
                break;
            }
        }
        tokens.push(Token {
            text,
            kind: TokenKind::Word,
            quoted: false,
        });
    }
    tokens
}

trait IfEmpty {
    fn if_empty(self, fallback: &str) -> String;
}

impl IfEmpty for String {
    fn if_empty(self, fallback: &str) -> String {
        if self.is_empty() {
            fallback.to_string()
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duckdb::file_source::model::{SourceFile, Unit};

    fn file(path: &str) -> SourceFile {
        SourceFile {
            path: path.to_string(),
            size: 1024,
        }
    }

    fn csv_draft(shape: Shape) -> Draft {
        let mut group = GroupDraft::new(
            GroupKind::Csv,
            vec![
                file(r"D:\data\sales\2024\q1.csv"),
                file(r"D:\data\sales\2024\q2.csv"),
            ],
        );
        group.shape = shape;
        let mut draft = Draft::empty();
        draft.name = "2024 销售月报".to_string();
        draft.schema = "src_2024".to_string();
        draft.roots = vec![r"D:\data\sales\2024".to_string()];
        draft.groups = vec![group];
        draft
    }

    #[test]
    fn slug_keeps_ascii_drops_cjk() {
        assert_eq!(slug("Sales Q1"), "sales_q1");
        assert_eq!(slug("2024 销售月报"), "2024");
        assert_eq!(slug("销售月报"), "");
        assert_eq!(slug("a__b"), "a_b");
    }

    #[test]
    fn source_schema_guard_accepts_only_src_names() {
        assert!(is_source_schema("src"));
        assert!(is_source_schema("src_sales_2024"));
        assert!(!is_source_schema(""));
        assert!(!is_source_schema("main"));
        assert!(!is_source_schema("rds_archive"));
        assert!(!is_source_schema("src-x"));
        assert!(!is_source_schema("SRC_x"));
        assert!(!is_source_schema("src_x; DROP SCHEMA main"));
    }

    #[test]
    fn schema_and_table_names_are_unique() {
        let taken = vec!["src".to_string()];
        assert_eq!(schema_for("销售月报", &taken), "src_2");
        assert_eq!(schema_for("sales", &[]), "src_sales");
        assert_eq!(table_name_for(r"D:\a\q1.csv", &[]), "q1");
        assert_eq!(table_name_for(r"D:\a\q1.csv", &["q1".to_string()]), "q1_2");
        assert_eq!(table_name_for(r"D:\a\销售.csv", &[]), "t");
    }

    #[test]
    fn union_plan_uses_union_by_name_and_filename() {
        let sql = plan(&csv_draft(Shape::Union));
        assert!(
            sql.contains(r#"CREATE SCHEMA IF NOT EXISTS "src_2024";"#),
            "{sql}"
        );
        assert!(
            sql.contains(r#"CREATE OR REPLACE VIEW "src_2024"."2024_csv" AS"#),
            "{sql}"
        );
        assert!(
            sql.contains("union_by_name = true, filename = true"),
            "{sql}"
        );
        assert!(sql.contains(r"'D:\data\sales\2024\q1.csv'"), "{sql}");
    }

    #[test]
    fn materialized_uses_create_table() {
        let mut draft = csv_draft(Shape::PerFile);
        draft.groups[0].form = DataForm::Materialized;
        let sql = plan(&draft);
        assert!(
            sql.contains(r#"CREATE OR REPLACE TABLE "src_2024"."q1" AS"#),
            "{sql}"
        );
        assert!(!sql.contains("CREATE OR REPLACE VIEW"), "{sql}");
    }

    #[test]
    fn units_are_authoritative() {
        let mut draft = csv_draft(Shape::Units);
        draft.groups[0].units = vec![
            Unit {
                name: "sales_q1".to_string(),
                files: vec![r"D:\data\sales\2024\q1.csv".to_string()],
            },
            Unit {
                name: "sales_rest".to_string(),
                files: vec![r"D:\data\sales\2024\q2.csv".to_string()],
            },
        ];
        let sql = plan(&draft);
        assert!(sql.contains(r#""src_2024"."sales_q1""#), "{sql}");
        assert!(sql.contains(r#""src_2024"."sales_rest""#), "{sql}");
        assert_eq!(planned_objects(&draft).len(), 2);
    }

    #[test]
    fn units_leave_no_file_behind() {
        // 只把 q1 编进单元，q2 留在「其他」池：默认每文件一表 → 1 单元 + 1 池表
        let mut draft = csv_draft(Shape::Units);
        draft.groups[0].units = vec![Unit {
            name: "sales_q1".to_string(),
            files: vec![r"D:\data\sales\2024\q1.csv".to_string()],
        }];
        let planned = planned_objects(&draft);
        assert_eq!(planned.len(), 2, "池里的文件不许丢");
        assert_eq!(planned[0].name, "sales_q1");
        assert_eq!(planned[1].name, "q2");
        assert_eq!(draft.groups[0].object_count(), planned.len());

        // 池改成「全并一张」→ 1 单元 + 1 张 `<父目录>_rest`
        draft.groups[0].pool_mode = PoolMode::Union;
        let sql = plan(&draft);
        assert!(
            sql.contains(r#"CREATE OR REPLACE VIEW "src_2024"."2024_rest" AS"#),
            "{sql}"
        );
        assert!(
            sql.contains("union_by_name = true, filename = true"),
            "{sql}"
        );
        assert_eq!(planned_objects(&draft).len(), 2);
        assert_eq!(draft.groups[0].object_count(), 2);
    }

    #[test]
    fn empty_pool_contributes_nothing() {
        let mut draft = csv_draft(Shape::Units);
        draft.groups[0].units = vec![Unit {
            name: "all".to_string(),
            files: vec![
                r"D:\data\sales\2024\q1.csv".to_string(),
                r"D:\data\sales\2024\q2.csv".to_string(),
            ],
        }];
        draft.groups[0].pool_mode = PoolMode::Union;
        assert!(draft.groups[0].pool().is_empty());
        assert_eq!(planned_objects(&draft).len(), 1);
        assert_eq!(draft.groups[0].object_count(), 1);
        assert!(!plan(&draft).contains("_rest"), "池空时不该多造一张表");
    }

    #[test]
    fn text_lines_expand() {
        let mut group = GroupDraft::new(GroupKind::Text, vec![file(r"D:\logs\app.log")]);
        group.shape = Shape::Lines;
        let mut draft = Draft::empty();
        draft.schema = "src_logs".to_string();
        draft.groups = vec![group];
        let sql = plan(&draft);
        assert!(sql.contains("read_text("), "{sql}");
        // CRLF：按 `\r?\n` 切，Windows 换行不会给每行尾巴留一个 `\r`
        assert!(
            sql.contains(r"unnest(string_split_regex(content, '\r?\n')) AS line"),
            "{sql}"
        );
    }

    #[test]
    fn non_data_is_skipped_until_enabled() {
        let mut group = GroupDraft::new(GroupKind::NonData, vec![file(r"D:\a\README.md")]);
        group.shape = Shape::Whole;
        let mut draft = Draft::empty();
        draft.schema = "src_docs".to_string();
        draft.groups = vec![group];
        assert!(plan(&draft).contains("CREATE SCHEMA"));
        assert_eq!(planned_objects(&draft).len(), 0);
        draft.read_non_data = true;
        assert_eq!(planned_objects(&draft).len(), 1);
    }

    #[test]
    fn path_with_apostrophe_is_escaped() {
        assert_eq!(quote_path(r"D:\o'brien\a.csv"), r"'D:\o''brien\a.csv'");
        assert_eq!(quote_ident(r#"weird"name"#), r#""weird""name""#);
    }

    #[test]
    fn generated_plan_passes_its_own_check() {
        for shape in [Shape::Union, Shape::PerFile] {
            let draft = csv_draft(shape);
            let issues = check(&plan(&draft), &draft.schema);
            assert!(
                issues
                    .iter()
                    .all(|issue| issue.level != super::super::model::IssueLevel::Error),
                "{shape:?}: {issues:?}"
            );
        }
    }

    #[test]
    fn check_rejects_destructive_and_foreign_statements() {
        let schema = "src_x";
        for (sql, needle) in [
            ("DROP TABLE \"src_x\".\"t\";", "只允许 CREATE"),
            ("INSERT INTO \"src_x\".\"t\" VALUES (1);", "只允许 CREATE"),
            ("ATTACH 'a.db' AS other;", "只允许 CREATE"),
            ("INSTALL httpfs;", "只允许 CREATE"),
            ("CREATE TABLE main.t AS SELECT 1;", "只能写目标 schema"),
            ("CREATE TABLE t AS SELECT 1;", "必须写成"),
            (
                "CREATE TABLE \"src_x\".\"a\".\"b\" AS SELECT 1;",
                "只允许两层",
            ),
            (
                "CREATE TEMP VIEW \"src_x\".\"t\" AS SELECT 1;",
                "不允许 CREATE TEMP",
            ),
            ("CREATE SCHEMA other;", "只能建目标 schema"),
            (
                "CREATE SCHEMA IF NOT EXIST \"src_x\";",
                "只接受 `NOT EXISTS`",
            ),
        ] {
            let issues = check(sql, schema);
            assert!(
                issues.iter().any(
                    |issue| issue.level == super::super::model::IssueLevel::Error
                        && issue.message.contains(needle)
                ),
                "{sql} → {issues:?}"
            );
        }
    }

    #[test]
    fn excluded_files_leave_the_plan() {
        // 组只是分类：扫到 2 个 csv，只勾 1 个 —— 计划里就只能有 1 张，且不出现被排除的路径
        let mut draft = csv_draft(Shape::PerFile);
        draft.groups[0].set_selected(r"D:\data\sales\2024\q2.csv", false);
        assert_eq!(draft.groups[0].selected_count(), 1);
        let sql = plan(&draft);
        assert!(!sql.contains("q2.csv"), "{sql}");
        assert_eq!(planned_objects(&draft).len(), 1);

        // 合并档同理：被排除的文件不进 read_csv([...]) 的列表
        let mut union = csv_draft(Shape::Union);
        union.groups[0].set_selected(r"D:\data\sales\2024\q2.csv", false);
        let sql = plan(&union);
        assert!(sql.contains("q1.csv"), "{sql}");
        assert!(!sql.contains("q2.csv"), "{sql}");
    }

    #[test]
    fn excluding_a_unit_file_drops_it_from_the_unit() {
        let mut draft = csv_draft(Shape::Units);
        draft.groups[0].units = vec![Unit {
            name: "sales_q1".to_string(),
            files: vec![
                r"D:\data\sales\2024\q1.csv".to_string(),
                r"D:\data\sales\2024\q2.csv".to_string(),
            ],
        }];
        draft.groups[0].set_selected(r"D:\data\sales\2024\q2.csv", false);
        // 取消勾选 = 不读 + 从单元移出；单元剩 1 个文件仍然建表
        assert_eq!(
            draft.groups[0].unit_files(&draft.groups[0].units[0]).len(),
            1
        );
        let sql = plan(&draft);
        assert!(!sql.contains("q2.csv"), "{sql}");
        assert_eq!(planned_objects(&draft).len(), 1);
    }

    #[test]
    fn excluded_everything_means_no_object() {
        let mut draft = csv_draft(Shape::Union);
        draft.groups[0].select_none();
        assert_eq!(draft.groups[0].object_count(), 0);
        assert!(planned_objects(&draft).is_empty());
    }

    #[test]
    fn reselect_keeps_exclusions_and_counts_vanished() {
        let mut group = GroupDraft::new(
            GroupKind::Csv,
            vec![file(r"D:\a\q1.csv"), file(r"D:\a\q2.csv")],
        );
        group.set_selected(r"D:\a\q2.csv", false);
        // 重扫：q2 还在（仍然不读）→ 排除项保留；q3 是新文件 → 默认纳入
        let gone = group.replace_files(vec![
            file(r"D:\a\q1.csv"),
            file(r"D:\a\q2.csv"),
            file(r"D:\a\q3.csv"),
        ]);
        assert_eq!(gone, 0);
        assert!(
            !group.is_selected(r"D:\a\q2.csv"),
            "用户排除过的文件不该被重扫复活"
        );
        assert!(group.is_selected(r"D:\a\q3.csv"), "新扫到的文件默认纳入");
        // 再把 q1 也扫丢：它是"已选"文件，必须报一条
        let gone = group.replace_files(vec![file(r"D:\a\q2.csv"), file(r"D:\a\q3.csv")]);
        assert_eq!(gone, 1);
        assert_eq!(group.selected_count(), 1);
    }

    #[test]
    fn check_ignores_semicolons_inside_strings_and_comments() {
        let sql = "CREATE OR REPLACE VIEW \"src_x\".\"t\" AS\n\
                   SELECT 'a;b' AS s FROM read_csv_auto('D:\\a;b.csv');\n\
                   -- 注释里的 ; 不算\n\
                   /* 块注释 ; 也不算 */\n\
                   CREATE OR REPLACE TABLE \"src_x\".\"u\" AS SELECT 1;";
        let issues = check(sql, "src_x");
        assert!(
            issues
                .iter()
                .all(|issue| issue.level != super::super::model::IssueLevel::Error),
            "{issues:?}"
        );
    }
}
