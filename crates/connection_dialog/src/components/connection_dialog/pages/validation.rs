//! 保存前缺口（刀 9a）：一处缺口 = **哪一页** + **一句可执行的话**。
//!
//! 为什么要单开一个模块：刀 8 之前，拦截文案只有一句（「请填写名称、驱动与连接 URL」），
//! 用户看得到"缺东西"，但"去哪儿补"要靠自己在七个节点里找。本模块把缺口做成**可携带节点**的
//! 列表，于是同一份判据能同时驱动三处：
//!
//! 1. 结果行文案 —— `页面 › 缺什么`（`blocker_message`）；
//! 2. 左树跳转 —— 保存 / 测试被拦下时跳到第一处缺口所在节点（`render.rs` 的 `jump`）；
//! 3. 左树 `!` 标记 —— 被拦过之后，缺口的节点上打 `!`（`nav_tree.rs`）。
//!
//! **单一判据**：`helpers::save_blocker` 现在是本模块 [`missing_list`] 的「首项视图」，
//! 因此"拦截文案 / 树上标记 / 跳转目标"不可能各说各话——改判据只改这一个函数。
//!
//! 为什么不短路地收全部缺口：`save_blocker` 只需要第一句（一次只报一条更好读），
//! 但"这七个节点里哪几个有问题"要一次算全，否则树上只能标一处。

use super::super::*;

/// 一处缺口：属于哪个节点 + 一句面向用户的话。
///
/// `Copy`：列表每帧重算，存的是哈希/比较用的值语义，不做字符串持有。
///
/// `pub` 而非 `pub(crate)`：它出现在 `ConnectionDialogState::missing_nodes` 这个 pub 字段上，
/// 类型比字段更私会让 rustc 报 `private_interfaces`（与 `EditorNode` 同一个理由）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Missing {
    /// 缺口所在的左树节点（跳转目标 / `!` 标记位置）。
    pub node: EditorNode,
    /// 面向用户的一句话（已本地化）。
    pub message: &'static str,
}

/// 保存前的全部缺口（按填写顺序：类型 → 驱动 → 项目 → 名称 → 地址）。
///
/// 判据与 `ClonedDialogState::collect` 一致：`collect` 在「类型空 / 名称空 / 地址空」时返回
/// `None`，驱动与项目在建连/落库时才会炸，因此一并算作保存前缺口。
///
/// 顺序与 `save_blocker` 的历史顺序相同（类型 → 驱动 → 项目 → 名称 → 地址），
/// 于是 `missing_list(..).first().map(|m| m.message)` 与原 `save_blocker` **逐字等价**。
pub(crate) fn missing_list(
    has_type: bool,
    driver_value: &str,
    name: &str,
    url: &str,
    is_file_db: bool,
    needs_project: bool,
    has_project: bool,
) -> Vec<Missing> {
    let mut out = Vec::new();
    if !has_type {
        out.push(Missing {
            node: EditorNode::Connection,
            message: tr("请先在左侧选择数据库类型"),
        });
    }
    if driver_value.trim().is_empty() {
        out.push(Missing {
            node: EditorNode::Connection,
            message: tr("请选择驱动实现"),
        });
    }
    // 作用域「仅项目」（默认）却没有项目根 → 落库目标不存在，保存前要说清楚。
    if needs_project && !has_project {
        out.push(Missing {
            node: EditorNode::Connection,
            message: tr("请先选择项目（作用域为「仅项目」）"),
        });
    }
    if name.trim().is_empty() {
        out.push(Missing {
            node: EditorNode::Connection,
            message: tr("请填写连接名称"),
        });
    }
    if url.trim().is_empty() {
        out.push(Missing {
            node: EditorNode::Connection,
            message: if is_file_db {
                tr("请选择或新建数据库文件（常规 → 连接设置）")
            } else {
                tr("请填写连接 URI")
            },
        });
    }
    out
}

/// 结果行文案：`页面 › 缺什么`。
///
/// 带页名不是为了好看——缺口清单未来会跨页（例如「网络通道」的档案被删），
/// 那时用户需要先知道是**哪一页**，而不是只看到一句"请填写…"。
pub(crate) fn blocker_message(list: &[Missing]) -> Option<String> {
    let first = list.first()?;
    Some(format!("{} › {}", tr(nav_label(first.node)), first.message))
}

/// 缺口列表里是否包含某个节点（左树 `!` 标记用）。
pub(crate) fn has_missing_at(list: &[Missing], node: EditorNode) -> bool {
    list.iter().any(|m| m.node == node)
}

#[cfg(test)]
mod tests {
    use super::{EditorNode, blocker_message, has_missing_at, missing_list};

    #[test]
    fn missing_list_keeps_legacy_order_and_wording() {
        // 全空（网络型）：类型 → 驱动 → 名称 → 地址 四条，顺序与旧 `save_blocker` 一致。
        let all = missing_list(false, "", "", "", false, false, false);
        assert_eq!(all.len(), 4, "类型/驱动/名称/地址各一条：{all:?}");
        assert_eq!(all[0].message, "请先在左侧选择数据库类型");
        assert_eq!(all[1].message, "请选择驱动实现");
        assert_eq!(all[2].message, "请填写连接名称");
        assert_eq!(all[3].message, "请填写连接 URI");
    }

    #[test]
    fn missing_list_does_not_short_circuit() {
        // 类型没选时仍然把其余缺口收全（树上要一次标出全部），但首项仍是类型。
        let all = missing_list(false, "", "conn", "", true, false, false);
        assert_eq!(all.len(), 3, "类型 + 驱动 + 文件地址：{all:?}");
        assert_eq!(
            blocker_message(&all).as_deref(),
            Some("连接设置 › 请先在左侧选择数据库类型"),
            "首项 = 最该先修的那条"
        );
    }

    #[test]
    fn file_db_asks_for_file_not_uri() {
        let all = missing_list(true, "postgres", "conn", "", true, false, false);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].message, "请选择或新建数据库文件（常规 → 连接设置）");
        assert!(has_missing_at(&all, EditorNode::Connection));
        assert_eq!(
            blocker_message(&all).as_deref(),
            Some("连接设置 › 请选择或新建数据库文件（常规 → 连接设置）")
        );
    }

    #[test]
    fn project_scope_without_root_is_a_gap() {
        let all = missing_list(true, "postgres", "conn", "jdbc:x", false, true, false);
        assert!(
            all.iter().any(|m| m.message.contains("项目")),
            "仅项目作用域缺项目根必须拦下：{all:?}"
        );
        // 有项目根就不该出现这条。
        let ok = missing_list(true, "postgres", "conn", "jdbc:x", false, true, true);
        assert!(ok.is_empty(), "四项齐备应当无缺口：{ok:?}");
    }

    #[test]
    fn blank_inputs_count_as_missing() {
        // 只填空格不算填（与 `collect` 的 `trim()` 同口径）。
        let all = missing_list(true, "  ", "   ", "  ", false, false, false);
        assert_eq!(all.len(), 3, "驱动/名称/地址：{all:?}");
        assert!(blocker_message(&all).is_some());
    }

    #[test]
    fn has_missing_at_only_matches_listed_nodes() {
        let all = missing_list(true, "postgres", "", "jdbc:x", false, false, false);
        assert!(has_missing_at(&all, EditorNode::Connection));
        assert!(
            !has_missing_at(&all, EditorNode::Network),
            "网络通道没有缺口"
        );
        assert!(!has_missing_at(&all, EditorNode::Errors));
    }
}
