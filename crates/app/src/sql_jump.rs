// 责任: SQL「跳转定义」在宿主侧的落地——把 `rds_sql::jump_at`（表/列引用 → 目标）包成内核认识的
//       `DefinitionProvider`，并把「跳过去」这一步接到工作台的导航定位口（`RevealObjectPort`）。
//
// 为什么是"两步"而不是"文档内跳转":
//   本产品的「定义」不是同一份文档里的另一处文本，而是**导航树里的对象节点**（`rds_sql::jump`
//   模块头写的就是这条口径：表 / 列引用 → 目录里的真实限定名）。所以 provider 只能交回
//   "目标是谁"，真正的落点必须由宿主做——内核给的通道正是 `Lsp::show_document`
//   （`window/showDocument` 钩子：宿主返回 `true` 表示已自己处理，内核不再按 URI 跳）。
//
// 链路:
//   悬停（内核 150ms）→ `DefinitionProvider::definitions` → `LocationLink`（`origin_selection_range`
//   给悬停下划线用，`target_uri` 编成 `rds://object/<table|column>/<限定名>[?column=…]`）
//   → 用户 `Ctrl+Click` / `F12` → 内核 `go_to_definition` → `show_document` 钩子 → 解析 URI
//   → `JumpSink`（网关给：查绑定连接 → 造 `ObjectRef` → 交给导航树入队）。
//
// 边界:
//   - 不查元数据：目录由调用方给（与补全同一份 `CatalogCache` 快照），本层只做形状转换；
//   - 不碰 GPUI 实体：`show_document` 的回调只调 sink，定位动作全在工作台；
//   - 解析不出目标（关键字 / 函数 / 裸列无目录 / 解析失败）一律交空 vec：内核据此不画下划线、
//     不跳——如实，不假装有定义。
//   - URI 自编自解（只有本文件的 `target_uri` 会产出这种 URI）：段内按百分号转义，不吃
//     `url` / `percent-encoding` 依赖，也不依赖 `lsp_types::Uri` 的解析细节。

use std::rc::Rc;

use editor_services::sql::metadata;
use gpui_kit::base::input::RopeExt;
use gpui_kit::component::input::{DefinitionProvider, Rope};
use gpui_kit::{App, Task, Window};
use lsp_types::{LocationLink, Range, ShowDocumentParams, Uri};
use rds_sql::{CatalogTable, JumpKind, SqlDialect};

use crate::sql_completion::CatalogSource;

/// 自编 URI 的前缀（`show_document` 只认这一种；别的 URI 一律交回内核）
const PREFIX: &str = "rds://object/";

/// 一个已经解析出来的跳转目标（URI 反解后的形状；与 `rds_sql::JumpTarget` 的差别是
/// **不带源区间**——落点在导航树，不在本文档里）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JumpObject {
    pub kind: JumpKind,
    /// 目标表限定名（目录真实名；无目录时 = 引用写的限定名）
    pub table: String,
    /// 目标列名（仅列引用）
    pub column: Option<String>,
}

/// 宿主落点：把目标交给导航树；返回 `true` = 已接管（内核不再按 URI 自己跳）
pub type JumpSink = Rc<dyn Fn(JumpObject) -> bool>;

/// SQL 跳转定义 provider
///
/// 目录来源是"每次请求现取"的闭包（与补全同一份）：文档挂着的时候连接可能被切、
/// 目录可能过期重载，provider 自己缓存一份就会跳去旧表。
pub struct SqlJump {
    dialect: SqlDialect,
    catalog: CatalogSource,
}

impl SqlJump {
    pub fn new(dialect: SqlDialect, catalog: CatalogSource) -> Self {
        Self { dialect, catalog }
    }

    /// 正文 + 光标偏移 → 目标链接（同步；provider 与用例共用这一份）
    ///
    /// 空 vec 是**正常答案**：关键字、函数、裸列、无目录、语法没解析出来都归这一档，
    /// 内核据此不画悬停下划线、按下不改光标。
    pub fn links(&self, text: &Rope, offset: usize) -> Vec<LocationLink> {
        // 整篇拷一次：跳转是低频动作（悬停一次 / 按键一次），换纯函数可测的输入
        let sql = text.to_string();
        let catalog = (self.catalog)().unwrap_or_default();
        let rows = metadata::jump_rows(&catalog);
        let tables = catalog_tables(&rows);
        let Some(target) = rds_sql::jump_at(&sql, self.dialect, &tables, offset) else {
            return Vec::new();
        };
        let range = Range {
            start: text.offset_to_position(target.start),
            end: text.offset_to_position(target.end),
        };
        let object = JumpObject {
            kind: target.kind,
            table: target.table,
            column: target.column,
        };
        let Ok(uri) = target_uri(&object).parse::<Uri>() else {
            return Vec::new();
        };
        vec![LocationLink {
            // 悬停下划线画在原文的引用段上（内核 `hover_definition_style` 读它）
            origin_selection_range: Some(range),
            target_uri: uri,
            // 目标区间对"文档外跳转"没有意义；填引用段，宿主若拒收也只是把光标留在原处
            target_range: range,
            target_selection_range: range,
        }]
    }
}

impl DefinitionProvider for SqlJump {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<anyhow::Result<Vec<LocationLink>>> {
        Task::ready(Ok(self.links(text, offset)))
    }
}

/// 目录 → `rds_sql` 要的表形状（借用 `rows`，所以 `rows` 必须先活在调用方栈上）
fn catalog_tables(rows: &[(String, Vec<String>)]) -> Vec<CatalogTable<'_>> {
    rows.iter()
        .map(|(name, columns)| CatalogTable {
            qualified_name: name.as_str(),
            columns: columns.iter().map(String::as_str).collect(),
        })
        .collect()
}

/// 目标 → `rds://object/<table|column>/<限定名>[?column=…]`
///
/// 段内百分号转义：表名/列名可以带空格、引号、`%`、中文，直接拼会取不出原样。
pub fn target_uri(object: &JumpObject) -> String {
    let kind = match object.kind {
        JumpKind::Table => "table",
        JumpKind::Column => "column",
    };
    let mut uri = format!("{PREFIX}{kind}/{}", escape(&object.table));
    if let Some(column) = &object.column {
        uri.push_str("?column=");
        uri.push_str(&escape(column));
    }
    uri
}

/// URI 反解（`show_document` 钩子用；不是本产品编的 URI 一律 `None`）
pub fn parse_target(uri: &str) -> Option<JumpObject> {
    let rest = uri.strip_prefix(PREFIX)?;
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (rest, None),
    };
    let (kind, table) = path.split_once('/')?;
    let kind = match kind {
        "table" => JumpKind::Table,
        "column" => JumpKind::Column,
        _ => return None,
    };
    let column = match query {
        Some(query) => Some(unescape(query.strip_prefix("column=")?)?),
        None => None,
    };
    Some(JumpObject {
        kind,
        table: unescape(table)?,
        column,
    })
}

/// `show_document` 钩子的实现：本产品 URI 交给 sink，别的一律不接管
pub fn show_document(sink: &JumpSink, params: &ShowDocumentParams) -> bool {
    match parse_target(&params.uri.to_string()) {
        Some(object) => sink(object),
        None => false,
    }
}

/// 段内转义：只留 RFC 3986 unreserved，其余按 UTF-8 字节写成 `%XX`
fn escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let keep = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
        if keep {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// 段内反转义；`%` 后不是两位十六进制、或拼不成合法 UTF-8 → `None`（当非法 URI）
fn unescape(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex_digit(*bytes.get(index + 1)?)?;
            let low = hex_digit(*bytes.get(index + 2)?)?;
            out.push(high * 16 + low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use editor_services::sql::metadata::{Catalog, ColumnMeta, TableMeta};

    use super::*;

    fn table(name: &str) -> JumpObject {
        JumpObject {
            kind: JumpKind::Table,
            table: name.to_string(),
            column: None,
        }
    }

    #[test]
    fn a_table_uri_round_trips() {
        let uri = target_uri(&table("public.orders"));
        assert_eq!(uri, "rds://object/table/public.orders");
        assert_eq!(parse_target(&uri), Some(table("public.orders")));
    }

    #[test]
    fn a_column_uri_keeps_the_column() {
        let object = JumpObject {
            kind: JumpKind::Column,
            table: "public.orders".to_string(),
            column: Some("total".to_string()),
        };
        let uri = target_uri(&object);
        assert_eq!(uri, "rds://object/column/public.orders?column=total");
        assert_eq!(parse_target(&uri), Some(object));
    }

    #[test]
    fn names_needing_escaping_round_trip() {
        // 带空格 / `%` / 中文的标识符：手拼字符串会在这类名字上打不开
        for name in ["我的 库.t 100%", "a/b", "weird?name", "quote\"d"] {
            let uri = target_uri(&table(name));
            assert!(
                !uri[PREFIX.len()..].contains(' ') && !uri[PREFIX.len()..].contains('?'),
                "转义之后不该再出现裸空格或查询符：{uri}"
            );
            assert_eq!(parse_target(&uri), Some(table(name)), "原文 {name}");
        }
    }

    #[test]
    fn the_uri_is_a_legal_lsp_uri() {
        // 内核要求 `LocationLink.target_uri` 是 `lsp_types::Uri`：转义后的形状必须能过它的语法
        let uri = target_uri(&table("我的 库.t 100%"));
        assert!(uri.parse::<Uri>().is_ok(), "{uri}");
    }

    #[test]
    fn foreign_uris_are_not_taken_over() {
        for raw in [
            "https://example.com/public.orders",
            "file:///tmp/query.sql",
            "rds://other/table/public.orders",
            "rds://object/table",         // 少了表名
            "rds://object/view/public.v", // 类别不在两种之内
            "rds://object/table/a%2",     // 转义残缺
        ] {
            assert!(parse_target(raw).is_none(), "不该接管 {raw}");
        }
    }

    #[test]
    fn show_document_only_calls_the_sink_for_our_uris() {
        let called: Rc<RefCell<Vec<JumpObject>>> = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&called);
        let sink: JumpSink = Rc::new(move |object| {
            log.borrow_mut().push(object);
            true
        });
        let ours = ShowDocumentParams {
            uri: target_uri(&table("public.orders")).parse().expect("可构造"),
            external: None,
            take_focus: None,
            selection: None,
        };
        assert!(show_document(&sink, &ours));
        let foreign = ShowDocumentParams {
            uri: "https://example.com/doc".parse().expect("合法"),
            external: None,
            take_focus: None,
            selection: None,
        };
        assert!(!show_document(&sink, &foreign));
        assert_eq!(called.borrow().len(), 1, "只该为自家 URI 调一次");
        assert_eq!(called.borrow()[0], table("public.orders"));
    }

    /// 一份最小目录：`public.orders(id, total)` + `public.users(email)`
    fn catalog() -> Catalog {
        let mut catalog = Catalog::new();
        catalog
            .objects
            .push(TableMeta::new(Some("public"), "orders"));
        catalog
            .objects
            .push(TableMeta::new(Some("public"), "users"));
        catalog.columns.insert(
            "public.orders".to_string(),
            vec![
                ColumnMeta::new("id", "int4"),
                ColumnMeta::new("total", "numeric"),
            ],
        );
        catalog.columns.insert(
            "public.users".to_string(),
            vec![ColumnMeta::new("email", "text")],
        );
        catalog
    }

    fn provider(catalog: Option<Catalog>) -> SqlJump {
        let source: CatalogSource = Rc::new(move || catalog.clone());
        SqlJump::new(SqlDialect::Postgres, source)
    }

    #[test]
    fn a_table_reference_jumps_to_its_qualified_name() {
        let sql = "select * from orders";
        let links = provider(Some(catalog())).links(&Rope::from(sql), 14);
        assert_eq!(links.len(), 1, "表引用给一条链接");
        assert_eq!(
            parse_target(&links[0].target_uri.to_string()),
            Some(table("public.orders")),
            "落点要目录里的真实限定名，不是原文的裸名"
        );
        let origin = links[0].origin_selection_range.expect("要给悬停下划线段");
        assert_eq!((origin.start.line, origin.start.character), (0, 14));
    }

    #[test]
    fn a_bare_column_reference_jumps_to_its_owning_table() {
        // 有目录才能把裸列归位到 `public.orders.total`
        let sql = "select total from orders";
        let links = provider(Some(catalog())).links(&Rope::from(sql), 7);
        assert_eq!(links.len(), 1);
        let target = parse_target(&links[0].target_uri.to_string()).expect("可反解");
        assert_eq!(target.kind, JumpKind::Column);
        assert_eq!(target.column.as_deref(), Some("total"));
        assert!(
            target.table.ends_with("orders"),
            "列要定位到所属表：{:?}",
            target.table
        );
    }

    #[test]
    fn a_bare_column_without_a_catalog_has_no_target() {
        // 无目录：裸列没有所属表 → 如实不给（内核不画下划线）
        let sql = "select total from orders";
        assert!(provider(None).links(&Rope::from(sql), 7).is_empty());
    }

    #[test]
    fn a_keyword_is_not_a_target() {
        let links = provider(Some(catalog())).links(&Rope::from("select * from orders"), 0);
        assert!(links.is_empty(), "`select` 不是对象，不该跳");
    }
}
