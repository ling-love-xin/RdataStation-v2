// 责任: SQL 语义高亮的宿主落地——把「目录里确实存在的表名 / 列名」包成内核认识的
//       `DocumentRangeSemanticTokensProvider`，让词法层分不出的标识符也能按语义上色。
//
// 为什么需要这一层:
//   自研 SQL 词法器（`rds_sql::highlight`）只到词法：`orders`、`total` 这类标识符统一是
//   `TokenClass::Identifier`，视图层不认它（`crates/editor/ui/src/body/highlight.rs` 的
//   类别表里没有 Identifier）。于是"表名和列名同色、和别名同色、和写错的表名同色"。
//   语义层唯一的增量信息就是**目录**：这个名字在绑定连接里到底是不是表 / 列。
//
// 词汇与颜色（都取活跃主题里已有的 `highlight.syntax` 名，查不到内核静默跳过，不报错）:
//   - 表 → `type`（只对表名说"这是个对象类型"，与 VS Code Dark+ 把类名画成 #4EC9B0 同一档）
//   - 列 → `property`（字段/属性；#9CDCFE）
//   两个名字在 `assets/themes/rds-theme.json` 的两套主题里都存在且与正文色不同（已核对）。
//
// 边界:
//   - 只上色**目录确认过的**标识符；别名、拼错的表、CTE 名一律不动——语义高亮的价值就在这个
//     "认得出 / 认不出"的差别上，猜一个颜色等于把错误也画成正确。
//   - 不判上下文（不看 SELECT / FROM 位置），只看名字：同名跨表时按"表优先"（与跳转同一口径）。
//   - 目录来自调用方的快照（与补全 / 跳转共用），本层不读端口、不连库。

use std::collections::HashSet;
use std::ops::Range;

use editor_services::sql::metadata::{self, Catalog};
use gpui_kit::base::input::RopeExt;
use gpui_kit::component::input::{DocumentRangeSemanticTokensProvider, Rope};
use gpui_kit::{App, Task, Window};
use lsp_types::{SemanticToken, SemanticTokenType, SemanticTokens, SemanticTokensLegend};
use rds_sql::{TokenClass, highlight_spans};

use crate::sql_completion::CatalogSource;

/// 图例下标：`0 = 表`、`1 = 列`（`SemanticTokens.data[].token_type` 就是这里的下标）
const TABLE: u32 = 0;
const COLUMN: u32 = 1;

/// SQL 语义高亮 provider
///
/// 不带方言：词法层不区分方言（`rds_sql::highlight` 的已知限制：各方言关键字都能识别，
/// 少数方言特有 token 落入 `Keyword`），语义层只看"名字在不在目录里"，方言在这里没有判据。
pub struct SqlSemantic {
    catalog: CatalogSource,
}

impl SqlSemantic {
    pub fn new(catalog: CatalogSource) -> Self {
        Self { catalog }
    }

    /// 同步版本（provider 与用例共用）：正文 + 区间 → LSP 增量编码的 token 流
    ///
    /// 只输出**单行** token：标识符不可能跨行，跨行区间当真出现也只是数据异常，
    /// 交空处理（LSP 的 length 是"同一行内的长度"，跨行没法表达）。
    pub fn tokens(&self, text: &Rope, range: Range<usize>) -> SemanticTokens {
        let sql = text.to_string();
        let index = NameIndex::new(&(self.catalog)().unwrap_or_default());
        let mut data: Vec<SemanticToken> = Vec::new();
        // LSP 的 delta 编码：首条给绝对位置，之后给"相对上一条"的行差与列差
        let mut last_line = 0u32;
        let mut last_column = 0u32;
        for span in highlight_spans(&sql) {
            if span.class != TokenClass::Identifier {
                continue;
            }
            if span.start < range.start || span.end > range.end {
                continue;
            }
            let Some(token_type) = index.class_of(span.text(&sql)) else {
                continue;
            };
            let start = text.offset_to_position(span.start);
            let end = text.offset_to_position(span.end);
            if start.line != end.line || end.character <= start.character {
                continue;
            }
            let delta_line = start.line - last_line;
            let delta_start = if data.is_empty() || delta_line > 0 {
                start.character
            } else {
                start.character.saturating_sub(last_column)
            };
            data.push(SemanticToken {
                delta_line,
                delta_start,
                length: end.character - start.character,
                token_type,
                token_modifiers_bitset: 0,
            });
            last_line = start.line;
            last_column = start.character;
        }
        SemanticTokens {
            result_id: None,
            data,
        }
    }
}

impl DocumentRangeSemanticTokensProvider for SqlSemantic {
    fn legend(&self) -> SemanticTokensLegend {
        legend()
    }

    fn semantic_tokens(
        &self,
        text: &Rope,
        range: Range<usize>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<anyhow::Result<SemanticTokens>> {
        Task::ready(Ok(self.tokens(text, range)))
    }
}

/// 图例：名字即主题 `highlight.syntax` 的键，paint 时按名字现查（换主题不用重取）
pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: vec![SemanticTokenType::TYPE, SemanticTokenType::PROPERTY],
        token_modifiers: Vec::new(),
    }
}

/// 目录里的名字表（小写；只用来回答"这个名字是不是表 / 列"）
struct NameIndex {
    tables: HashSet<String>,
    columns: HashSet<String>,
}

impl NameIndex {
    fn new(catalog: &Catalog) -> Self {
        let mut tables = HashSet::new();
        let mut columns = HashSet::new();
        for (qualified, names) in metadata::jump_rows(catalog) {
            tables.insert(qualified.to_lowercase());
            // 裸名也收：SQL 里常写 `from orders`，目录里存的是 `public.orders`
            if let Some((_, bare)) = qualified.rsplit_once('.') {
                tables.insert(bare.to_lowercase());
            }
            for name in names {
                columns.insert(name.to_lowercase());
            }
        }
        Self { tables, columns }
    }

    /// 名字 → 图例下标；两边都不命中 = `None`（别名 / 拼错 / CTE，一律不猜）
    fn class_of(&self, word: &str) -> Option<u32> {
        let bare = strip_identifier_quotes(word).to_lowercase();
        if bare.is_empty() {
            return None;
        }
        if self.tables.contains(&bare) {
            return Some(TABLE);
        }
        if self.columns.contains(&bare) {
            return Some(COLUMN);
        }
        None
    }
}

/// 去掉标识符两侧的引号（`"orders"` / `` `orders` `` / `[orders]`）
///
/// 词法区间取原文（含引号），目录里存的是裸名；不去引号，带引号写的表名就永远认不出来。
fn strip_identifier_quotes(word: &str) -> &str {
    let trimmed = word.trim();
    for (open, close) in [('"', '"'), ('`', '`'), ('[', ']')] {
        if let Some(rest) = trimmed.strip_prefix(open)
            && let Some(inner) = rest.strip_suffix(close)
        {
            return inner;
        }
    }
    trimmed
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use editor_services::sql::metadata::{ColumnMeta, TableMeta};

    use super::*;

    fn catalog() -> Catalog {
        let mut catalog = Catalog::new();
        catalog
            .objects
            .push(TableMeta::new(Some("public"), "orders"));
        catalog.columns.insert(
            "public.orders".to_string(),
            vec![
                ColumnMeta::new("id", "int4"),
                ColumnMeta::new("total", "numeric"),
            ],
        );
        catalog
    }

    fn provider() -> SqlSemantic {
        let source: CatalogSource = Rc::new(|| Some(catalog()));
        SqlSemantic::new(source)
    }

    /// 把增量编码还原成 `(行, 起始列, 长度, 类型)`，用例好读
    fn decoded(text: &str) -> Vec<(u32, u32, u32, u32)> {
        let rope = Rope::from(text);
        let tokens = provider().tokens(&rope, 0..rope.len());
        let mut line = 0;
        let mut column = 0;
        tokens
            .data
            .iter()
            .map(|token| {
                if token.delta_line > 0 {
                    line += token.delta_line;
                    column = token.delta_start;
                } else {
                    column += token.delta_start;
                }
                (line, column, token.length, token.token_type)
            })
            .collect()
    }

    #[test]
    fn the_legend_names_are_theme_syntax_keys() {
        let legend = legend();
        let names: Vec<&str> = legend
            .token_types
            .iter()
            .map(|token| token.as_str())
            .collect();
        assert_eq!(names, vec!["type", "property"]);
    }

    #[test]
    fn a_catalog_table_is_colored_as_a_type() {
        // `orders` 在 14..20
        assert_eq!(decoded("select * from orders"), vec![(0, 14, 6, TABLE)]);
    }

    #[test]
    fn a_catalog_column_is_colored_as_a_property() {
        // `total` 在 7..12，`orders` 在 18..24
        assert_eq!(
            decoded("select total from orders"),
            vec![(0, 7, 5, COLUMN), (0, 18, 6, TABLE),]
        );
    }

    #[test]
    fn a_quoted_identifier_is_recognized() {
        // 带引号写的表名：区间含引号，名字要去引号才认得出；长度含引号（原文宽度）
        assert_eq!(decoded("select * from \"orders\""), vec![(0, 14, 8, TABLE)]);
    }

    #[test]
    fn unknown_identifiers_stay_uncolored() {
        // 别名 `o` 不命中；`id` 是目录里的列 → 命中（这就是语义高亮该有的样子）
        assert_eq!(
            decoded("select o.id from orders o"),
            vec![(0, 9, 2, COLUMN), (0, 17, 6, TABLE),]
        );
        // 拼错的表名 / CTE 名：目录里没有 → 一条 token 都不给，不猜
        assert!(decoded("select * from ordrs").is_empty());
        assert!(decoded("with recent as (select 1) select * from recent").is_empty());
    }

    #[test]
    fn the_payload_is_delta_encoded_across_lines() {
        let text = "select *\nfrom orders";
        // 第二行 `orders` 在 13..19：delta_line=1、delta_start=5
        assert_eq!(decoded(text), vec![(1, 5, 6, TABLE)]);
    }

    /// 图例里的两个名字必须能被活跃主题解析出来
    ///
    /// 内核在 paint 期按名字查 `HighlightTheme::style`，查不到就**静默跳过**（不报错、不退化），
    /// 名字写错的表现是"语义高亮完全不出现"。所以这里把内置主题与全部出厂包都过一遍。
    #[test]
    fn every_shipped_theme_resolves_the_legend_names() {
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/themes");
        let mut files = vec![assets.join("rds-theme.json")];
        let packs = assets.join("packs");
        for entry in std::fs::read_dir(&packs).expect("packs 目录要在仓库里") {
            let file = entry.expect("读目录项").path().join("theme.json");
            if file.exists() {
                files.push(file);
            }
        }
        assert!(files.len() > 1, "至少要有内置主题 + 出厂包");
        for file in files {
            let content = std::fs::read_to_string(&file).expect("主题文件可读");
            // 与 `main.rs` 的 `theme_pack` 同一份解析路径（`ThemeSet` → 逐套 `ThemeConfig`）；
            // 那个模块挂在二进制 target 上，lib 测试够不着，所以在用例里按同形状解一次
            let set: gpui_kit::component::ThemeSet =
                serde_json::from_str(&content).expect("主题包可解析");
            for config in &set.themes {
                let highlight = config
                    .highlight
                    .as_ref()
                    .unwrap_or_else(|| panic!("{} 缺 highlight 段", file.display()));
                for name in ["type", "property"] {
                    assert!(
                        highlight.syntax.style(name).is_some(),
                        "{} {} 解析不出语法名 {name}",
                        file.display(),
                        config.name
                    );
                }
            }
        }
    }
}
