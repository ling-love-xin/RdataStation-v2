//! 配方依赖（`analysis_table_sources.requires_json` 的模型与提取）。
//!
//! 为什么需要：表源 = 一张临时表的**配方**（`sql_text`）。要让这条配方在重启后还能重跑，
//! 必须知道它**依赖谁**——挂在分析实例上的哪个 catalog、`rds_tmp` 里的哪张别的表。
//! 重载前按这份清单把源挂回去；改名 / 删除前按它反查「影响 N 处」（只通知，不阻断）。
//!
//! 存储形态（JSON 数组，元素三种）：
//!
//! ```json
//! [{"kind":"catalog","catalog":"mysql_src"},
//!  {"kind":"file_source","schema":"src_sales"},
//!  {"kind":"temp","table":"orders_clean"}]
//! ```
//!
//! 提取是**文本级**的，不是 SQL 解析器：只认「标识符后面跟点」的限定用法（`<别名>.`）和
//! 「已知临时表名」的裸用法 / `rds_tmp.` 限定用法。理由——配方是用户自己写的 SQL，
//! 依赖要的是**可重挂的源**，不是完整血缘；猜错的方向是把字面量当依赖（会在重载时
//! 去挂一个不存在的源），所以字符串字面量与注释一律先剔除。已知别名 / 表名由调用方
//! 从 DuckDB 事实里取（[`crate::duckdb::catalog::attached_aliases`] /
//! [`crate::duckdb::catalog::temp_table_names`]），本模块不查库、可单测。

use std::fmt;

use serde::{Deserialize, Serialize};

/// 常驻 catalog：总是挂着，写进依赖只会让重载时白跑一趟，提取时直接跳过。
///
/// `analytics` 是项目分析库底座（`session::PROJECT_BASE_ALIAS`），另外三个是 DuckDB 内置库。
const ALWAYS_PRESENT: &[&str] = &["memory", "system", "temp", "analytics"];

/// 一条依赖。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecipeDep {
    /// 需要一个挂在实例上的 catalog（源库别名）。
    Catalog { catalog: String },
    /// 需要一个已登记的文件源 schema（`src_<slug>`；`memory` 里的 schema，重启后要重装）。
    FileSource { schema: String },
    /// 需要 `rds_tmp` 里的另一张临时表（表源链）。
    Temp { table: String },
}

impl RecipeDep {
    /// 用于提示文案的短名：`mysql_src` / `src_sales` / `orders_clean`。
    pub fn name(&self) -> &str {
        match self {
            Self::Catalog { catalog } => catalog,
            Self::FileSource { schema } => schema,
            Self::Temp { table } => table,
        }
    }

    /// 反查用：这条依赖指的是不是 `target`（不区分大小写，与 DuckDB 标识符同口径）。
    pub fn refers_to(&self, target: &str) -> bool {
        self.name().eq_ignore_ascii_case(target)
    }
}

impl fmt::Display for RecipeDep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Catalog { catalog } => write!(f, "源 {catalog}"),
            Self::FileSource { schema } => write!(f, "文件源 {schema}"),
            Self::Temp { table } => write!(f, "临时表 {table}"),
        }
    }
}

/// 解析 `requires_json`：空串 / `[]` / 坏 JSON 一律当「没有依赖」（不报错）。
///
/// 坏 JSON 只有一种来源：手改库或旧版本写入。面板属性窗要能照常打开，
/// 所以这里吞掉错误，把「读不出来」与「没有依赖」当成同一件事呈现。
pub fn parse(json: &str) -> Vec<RecipeDep> {
    let trimmed = json.trim();
    if trimmed.is_empty() || trimmed == "[]" {
        return Vec::new();
    }
    serde_json::from_str::<Vec<RecipeDep>>(trimmed).unwrap_or_default()
}

/// 序列化成 `requires_json`（去重 + 排序，保证同一份 SQL 写出的字节稳定）。
pub fn render(deps: &[RecipeDep]) -> String {
    let mut sorted: Vec<RecipeDep> = Vec::new();
    for dep in deps {
        if !sorted.contains(dep) {
            sorted.push(dep.clone());
        }
    }
    sorted.sort_by(|a, b| (kind_rank(a), a.name()).cmp(&(kind_rank(b), b.name())));
    serde_json::to_string(&sorted).unwrap_or_else(|_| "[]".to_string())
}

fn kind_rank(dep: &RecipeDep) -> u8 {
    match dep {
        RecipeDep::Catalog { .. } => 0,
        RecipeDep::FileSource { .. } => 1,
        RecipeDep::Temp { .. } => 2,
    }
}

/// 从一句 SQL 里提取依赖。
///
/// - `aliases`：此刻实例上挂着的 catalog 别名（含 `analytics` 等常驻库，内部会滤掉）；
/// - `temp_tables`：`rds_tmp` 里此刻存在的表名（裸名）；
/// - `file_sources`：已登记的文件源 schema（`src_<slug>` 等，按「标识符后跟点」认）。
///
/// 大小写按 DuckDB 的标识符口径忽略（未加引号的标识符不分大小写）。
pub fn extract(
    sql: &str,
    aliases: &[String],
    temp_tables: &[String],
    file_sources: &[String],
) -> Vec<RecipeDep> {
    let tokens = lex(sql);
    let mut deps: Vec<RecipeDep> = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        if !token.is_word {
            index += 1;
            continue;
        }
        let qualified = tokens
            .get(index + 1)
            .is_some_and(|next| next.text == "." && !next.is_word);
        if qualified {
            if let Some(alias) = match_alias(&token.text, aliases) {
                push(&mut deps, RecipeDep::Catalog { catalog: alias });
            } else if let Some(schema) = match_file_source(&token.text, file_sources) {
                // `<src_x>.<表>`（`memory.src_x.<表>` 同理：`memory` 那步已被常驻库滤掉）
                push(&mut deps, RecipeDep::FileSource { schema });
            } else if token
                .text
                .eq_ignore_ascii_case(crate::duckdb::temp_table::temp_schema::SHARED_TEMP_SCHEMA)
                && let Some(name) = tokens.get(index + 2)
                && name.is_word
                && let Some(table) = match_temp(&name.text, temp_tables)
            {
                // `rds_tmp.<表>`（以及 `memory.rds_tmp.<表>`：`memory` 那步已被常驻库滤掉）
                push(&mut deps, RecipeDep::Temp { table });
                index += 2;
            }
        } else if let Some(table) = match_temp(&token.text, temp_tables) {
            push(&mut deps, RecipeDep::Temp { table });
        }
        index += 1;
    }
    deps
}

fn push(deps: &mut Vec<RecipeDep>, dep: RecipeDep) {
    if !deps.contains(&dep) {
        deps.push(dep);
    }
}

fn match_alias(token: &str, aliases: &[String]) -> Option<String> {
    if ALWAYS_PRESENT
        .iter()
        .any(|name| name.eq_ignore_ascii_case(token))
    {
        return None;
    }
    aliases
        .iter()
        .find(|alias| alias.eq_ignore_ascii_case(token) && !alias.is_empty())
        .cloned()
}

fn match_temp(token: &str, temp_tables: &[String]) -> Option<String> {
    temp_tables
        .iter()
        .find(|table| table.eq_ignore_ascii_case(token) && !table.is_empty())
        .cloned()
}

fn match_file_source(token: &str, file_sources: &[String]) -> Option<String> {
    file_sources
        .iter()
        .find(|schema| schema.eq_ignore_ascii_case(token) && !schema.is_empty())
        .cloned()
}

/// 反查：哪些表源依赖 `target`（返回它们的表名，按名排序）。
///
/// `rows` 是 `(表名, requires_json)`。自己依赖自己不算（`SELECT ... FROM <同名>` 的自我引用
/// 在落表语义下没有意义），顺手排掉，免得改名提示里出现「影响 1 处：它自己」。
pub fn dependents(rows: &[(String, String)], target: &str) -> Vec<String> {
    collect(rows, target, |_| true)
}

/// 反查看「临时表」这一种依赖：改名 / 删除一张 `rds_tmp` 表只影响把**它**当原料的配方，
/// 与同名 catalog 无关（别名与表名可能撞字面）。
pub fn temp_dependents(rows: &[(String, String)], target: &str) -> Vec<String> {
    collect(rows, target, |dep| matches!(dep, RecipeDep::Temp { .. }))
}

/// 反查看「源（catalog）」这一种依赖：删源 / 改别名前通知。
pub fn catalog_dependents(rows: &[(String, String)], target: &str) -> Vec<String> {
    collect(rows, target, |dep| matches!(dep, RecipeDep::Catalog { .. }))
}

/// 反查看「文件源」这一种依赖：删文件源 / 改 schema 前通知。
pub fn file_source_dependents(rows: &[(String, String)], target: &str) -> Vec<String> {
    collect(rows, target, |dep| {
        matches!(dep, RecipeDep::FileSource { .. })
    })
}

fn collect(
    rows: &[(String, String)],
    target: &str,
    want: impl Fn(&RecipeDep) -> bool,
) -> Vec<String> {
    let mut names: Vec<String> = rows
        .iter()
        .filter(|(name, json)| {
            if name.eq_ignore_ascii_case(target) {
                return false;
            }
            parse(json)
                .iter()
                .any(|dep| want(dep) && dep.refers_to(target))
        })
        .map(|(name, _)| name.clone())
        .collect();
    names.sort();
    names
}

/// 词法扫描结果的一枚记号：一个标识符，或一个标点。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    text: String,
    /// 标识符 / 引号标识符 = true；标点与运算符 = false。
    is_word: bool,
}

/// 把 SQL 切成「标识符 + 标点」，顺路剔除字符串字面量与注释。
///
/// 只保留看懂「谁.谁」所需的信息，不追求完整 lexer：配方提取要的是可靠地
/// **不把字面量当标识符**，这一点字符串 / 注释跳过后就成立。
fn lex(sql: &str) -> Vec<Token> {
    let chars: Vec<char> = sql.chars().collect();
    let mut tokens: Vec<Token> = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        match ch {
            // 字符串字面量：跳过（`'...'`，`''` 转义）
            '\'' => {
                index += 1;
                while index < chars.len() {
                    if chars[index] == '\'' {
                        if chars.get(index + 1) == Some(&'\'') {
                            index += 2;
                            continue;
                        }
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            // 引号标识符：`"..."` 里的内容是标识符，保留
            '"' => {
                index += 1;
                let mut text = String::new();
                while index < chars.len() {
                    if chars[index] == '"' {
                        if chars.get(index + 1) == Some(&'"') {
                            text.push('"');
                            index += 2;
                            continue;
                        }
                        index += 1;
                        break;
                    }
                    text.push(chars[index]);
                    index += 1;
                }
                tokens.push(Token {
                    text,
                    is_word: true,
                });
            }
            '-' if chars.get(index + 1) == Some(&'-') => {
                while index < chars.len() && chars[index] != '\n' {
                    index += 1;
                }
            }
            '/' if chars.get(index + 1) == Some(&'*') => {
                index += 2;
                while index + 1 < chars.len() && !(chars[index] == '*' && chars[index + 1] == '/') {
                    index += 1;
                }
                index = (index + 2).min(chars.len());
            }
            _ if is_word_char(ch) => {
                let mut text = String::new();
                while index < chars.len() && is_word_char(chars[index]) {
                    text.push(chars[index]);
                    index += 1;
                }
                tokens.push(Token {
                    text,
                    is_word: true,
                });
            }
            _ => {
                tokens.push(Token {
                    text: ch.to_string(),
                    is_word: false,
                });
                index += 1;
            }
        }
    }
    tokens
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aliases() -> Vec<String> {
        vec![
            "analytics".to_string(),
            "memory".to_string(),
            "mysql_src".to_string(),
            "rds_src_2".to_string(),
        ]
    }

    fn temps() -> Vec<String> {
        vec!["orders_clean".to_string(), "rds_tmp_x".to_string()]
    }

    fn files() -> Vec<String> {
        vec!["src_sales".to_string(), "project".to_string()]
    }

    #[test]
    fn reads_file_source_schema() {
        // 文件源是 `memory` 里的 schema：`src_sales.orders` 与 `memory.src_sales.orders` 都算依赖
        let deps = extract(
            "SELECT * FROM src_sales.orders",
            &aliases(),
            &temps(),
            &files(),
        );
        assert_eq!(
            deps,
            vec![RecipeDep::FileSource {
                schema: "src_sales".into()
            }]
        );
        let deps = extract(
            "SELECT * FROM memory.src_sales.orders",
            &aliases(),
            &temps(),
            &files(),
        );
        assert_eq!(
            deps,
            vec![RecipeDep::FileSource {
                schema: "src_sales".into()
            }]
        );
    }

    #[test]
    fn file_source_and_temp_with_same_word_stay_apart() {
        // 字面撞名：`src_x` 当限定符 = 文件源依赖；裸名才是表源依赖
        let deps = extract(
            "SELECT * FROM src_sales.orders JOIN orders_clean USING (id)",
            &aliases(),
            &temps(),
            &files(),
        );
        assert_eq!(
            deps,
            vec![
                RecipeDep::FileSource {
                    schema: "src_sales".into()
                },
                RecipeDep::Temp {
                    table: "orders_clean".into()
                },
            ]
        );
    }

    #[test]
    fn reads_qualified_source_alias() {
        let deps = extract(
            "SELECT * FROM mysql_src.shop.orders",
            &aliases(),
            &temps(),
            &files(),
        );
        assert_eq!(
            deps,
            vec![RecipeDep::Catalog {
                catalog: "mysql_src".into()
            }]
        );
    }

    #[test]
    fn reads_quoted_alias_and_bare_temp() {
        let deps = extract(
            "SELECT * FROM \"rds_src_2\".main.t JOIN orders_clean USING (id)",
            &aliases(),
            &temps(),
            &files(),
        );
        assert_eq!(
            deps,
            vec![
                RecipeDep::Catalog {
                    catalog: "rds_src_2".into()
                },
                RecipeDep::Temp {
                    table: "orders_clean".into()
                },
            ]
        );
    }

    #[test]
    fn reads_rds_tmp_qualified_temp() {
        let deps = extract(
            "SELECT * FROM memory.rds_tmp.\"orders_clean\"",
            &aliases(),
            &temps(),
            &files(),
        );
        assert_eq!(
            deps,
            vec![RecipeDep::Temp {
                table: "orders_clean".into()
            }]
        );
    }

    #[test]
    fn ignores_literals_and_comments() {
        let sql = "SELECT 'mysql_src.shop.orders' AS note -- mysql_src.shop.x\n\
                   /* orders_clean */ FROM analytics.main.t";
        assert!(extract(sql, &aliases(), &temps(), &files()).is_empty());
    }

    #[test]
    fn ignores_always_present_catalogs() {
        assert!(
            extract(
                "SELECT * FROM analytics.main.t",
                &aliases(),
                &temps(),
                &files()
            )
            .is_empty()
        );
        assert!(
            extract(
                "SELECT * FROM memory.main.t",
                &aliases(),
                &temps(),
                &files()
            )
            .is_empty()
        );
    }

    #[test]
    fn unknown_names_are_not_deps() {
        // 源段里没挂上的别名 / 不在 rds_tmp 的名字：不猜、不写
        assert!(
            extract(
                "SELECT * FROM oracle_src.a.b JOIN sone_other USING (id)",
                &aliases(),
                &temps(),
                &files()
            )
            .is_empty()
        );
    }

    #[test]
    fn render_round_trips_and_sorts() {
        let deps = vec![
            RecipeDep::Temp { table: "b".into() },
            RecipeDep::Catalog {
                catalog: "z".into(),
            },
            RecipeDep::Temp { table: "b".into() },
            RecipeDep::Catalog {
                catalog: "a".into(),
            },
        ];
        let json = render(&deps);
        assert_eq!(
            json,
            r#"[{"kind":"catalog","catalog":"a"},{"kind":"catalog","catalog":"z"},{"kind":"temp","table":"b"}]"#
        );
        assert_eq!(parse(&json).len(), 3);
    }

    #[test]
    fn bad_json_reads_as_empty() {
        assert!(parse("not json").is_empty());
        assert!(parse("[]").is_empty());
        assert!(parse("").is_empty());
    }

    #[test]
    fn dependents_skip_self_and_sort() {
        let rows = vec![
            (
                "b_table".to_string(),
                r#"[{"kind":"temp","table":"target"}]"#.to_string(),
            ),
            (
                "a_table".to_string(),
                r#"[{"kind":"temp","table":"TARGET"}]"#.to_string(),
            ),
            (
                "target".to_string(),
                r#"[{"kind":"temp","table":"target"}]"#.to_string(),
            ),
            (
                "c_table".to_string(),
                r#"[{"kind":"catalog","catalog":"mysql_src"}]"#.to_string(),
            ),
        ];
        assert_eq!(
            dependents(&rows, "target"),
            vec!["a_table".to_string(), "b_table".to_string()]
        );
        assert_eq!(dependents(&rows, "mysql_src"), vec!["c_table".to_string()]);
        // 只认临时表依赖：catalog 同字面不算「以这张表为原料」
        assert!(temp_dependents(&rows, "mysql_src").is_empty());
    }

    #[test]
    fn dependents_are_partitioned_by_kind() {
        let rows = vec![
            (
                "a".to_string(),
                r#"[{"kind":"catalog","catalog":"proj"}]"#.to_string(),
            ),
            (
                "b".to_string(),
                r#"[{"kind":"file_source","schema":"proj"}]"#.to_string(),
            ),
            (
                "c".to_string(),
                r#"[{"kind":"temp","table":"proj"}]"#.to_string(),
            ),
        ];
        // 同一个字面 `proj` 在三种依赖里，反查要各归各的
        assert_eq!(catalog_dependents(&rows, "proj"), vec!["a".to_string()]);
        assert_eq!(file_source_dependents(&rows, "proj"), vec!["b".to_string()]);
        assert_eq!(temp_dependents(&rows, "proj"), vec!["c".to_string()]);
        assert_eq!(dependents(&rows, "proj").len(), 3);
    }
}
