//! 编辑态左树的**节点模型**与旧页签索引的**双向映射**（刀 0：只建接缝，不改视觉）。
//!
//! 背景：现在编辑态是单层页签（`dialog_tab_defs`，内部索引 0 常规 / 1 网络 / 4 高级），
//! 目标是四顶层左树 + 三个子节点。换壳之前先把"页签索引 ↔ 树节点"这张对照表钉死，
//! 否则旧草稿里的 `active_tab`（2 能力 / 3 驱动属性 / 4 高级）会在换壳当天落到空白页。
//!
//! 与 `helpers::{dialog_tab_defs, visible_tab_index, normalize_tab_index}` 的关系：
//! 那三个函数管的是**页签的可见性**（文件型藏网络、2/3 并入 4）；本模块管的是
//! **位置的语义**（这个索引在树里对应哪个节点）。两者叠加使用：
//! `node_of_legacy_tab(normalize_tab_index(draft.active_tab, is_file_db))`。

/// 编辑态左树的节点。
///
/// 七个值对应原型 `data-bpage` 的七个面板；其中 [`EditorNode::Network`] /
/// [`EditorNode::DriverProps`] / [`EditorNode::SessionInit`] 是
/// [`EditorNode::Connection`] 的**子节点**（见 [`EditorNode::parent`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditorNode {
    /// 连接设置（连接参数 + 数据库认证 + 连接安全）
    Connection,
    /// 连接设置 › 网络通道（有序引用行）
    Network,
    /// 连接设置 › 驱动属性（kv 覆盖表）
    DriverProps,
    /// 连接设置 › 会话初始化（默认 schema / 保活）
    SessionInit,
    /// 常规（名称 / 归属 / 环境与策略 / 能力 / 过滤器）
    General,
    /// 元数据
    Metadata,
    /// 错误和超时
    Errors,
}

impl EditorNode {
    /// 所属顶层节点（顶层节点的 `parent` 是自己，便于"选中子节点时高亮父节点"）。
    pub(crate) fn parent(self) -> Self {
        match self {
            Self::Network | Self::DriverProps | Self::SessionInit => Self::Connection,
            other => other,
        }
    }

    /// 是否是子节点（渲染时缩进一级）。
    pub(crate) fn is_subnode(self) -> bool {
        self.parent() != self
    }
}

/// 旧页签索引 → 树节点。
///
/// 对照依据（`helpers::dialog_tab_defs` 的注释与 `#110` 决策）：
/// - `0` 常规 → 连接设置（旧"常规"页装的正是连接参数 / 认证 / SSL）；
/// - `1` 网络 → 网络通道；
/// - `2` 能力 → 常规（"能力（只读）"归"这条连接是什么"，不归"连不连得上"）；
/// - `3` 驱动属性 → 驱动属性；
/// - `4` 高级 → 驱动属性（旧高级页三组里，只有驱动属性是用户手填的 kv，
///   落到这里最不容易丢输入；环境与策略随后在刀 5 搬到常规页）；
/// - 越界 → 连接设置（与 `normalize_tab_index` 的"夹到最后一个真实页"同策略，
///   只是这里夹到第一个：越界索引没有任何语义，落到可编辑的首屏比落到驱动属性表更安全）。
pub(crate) fn node_of_legacy_tab(ix: usize) -> EditorNode {
    match ix {
        1 => EditorNode::Network,
        2 => EditorNode::General,
        3 | 4 => EditorNode::DriverProps,
        _ => EditorNode::Connection,
    }
}

/// 树节点 → 旧页签索引（写草稿用）。
///
/// **刀 0 的已知上限**：旧的 `Draft::active_tab` 只有 0/1/2/3/4 五个槽位，
/// 表达不了 `SessionInit` / `Metadata` / `Errors` 三个新节点，一律退到 `4`（驱动属性）。
/// 刀 1 起草稿会额外写一个可选的 `editor_node` 键（缺省回退本函数），届时往返才真正闭合。
#[allow(dead_code)] // 刀 1 起由草稿序列化消费；此处先与反向映射成对给出，避免两处各写一份。
pub(crate) fn legacy_tab_of(node: EditorNode) -> usize {
    match node {
        EditorNode::Connection => 0,
        EditorNode::Network => 1,
        EditorNode::General => 2,
        EditorNode::DriverProps => 4,
        EditorNode::SessionInit | EditorNode::Metadata | EditorNode::Errors => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::{legacy_tab_of, node_of_legacy_tab, EditorNode};
    use crate::components::connection_dialog::helpers::{normalize_tab_index, visible_tab_index};

    #[test]
    fn legacy_tab_indices_map_to_nodes() {
        assert_eq!(node_of_legacy_tab(0), EditorNode::Connection, "常规 → 连接设置");
        assert_eq!(node_of_legacy_tab(1), EditorNode::Network, "网络 → 网络通道");
        assert_eq!(node_of_legacy_tab(2), EditorNode::General, "旧「能力」→ 常规");
        assert_eq!(node_of_legacy_tab(3), EditorNode::DriverProps, "驱动属性 → 驱动属性");
        assert_eq!(node_of_legacy_tab(4), EditorNode::DriverProps, "旧「高级」→ 驱动属性");
    }

    #[test]
    fn out_of_range_index_falls_back_to_connection() {
        assert_eq!(node_of_legacy_tab(9), EditorNode::Connection);
        assert_eq!(node_of_legacy_tab(usize::MAX), EditorNode::Connection);
    }

    #[test]
    fn four_legacy_pages_round_trip() {
        for node in [
            EditorNode::Connection,
            EditorNode::Network,
            EditorNode::General,
            EditorNode::DriverProps,
        ] {
            assert_eq!(
                node_of_legacy_tab(legacy_tab_of(node)),
                node,
                "{node:?} 在旧格式里应能往返"
            );
        }
    }

    #[test]
    fn new_nodes_degrade_to_driver_props_in_legacy_format() {
        // 旧格式表达不了这三个节点；退化到哪一页是有意选择（最不容易丢用户输入的那页），
        // 不是"随便落一个"——所以钉住它，改之前必须先改注释。
        for node in [
            EditorNode::SessionInit,
            EditorNode::Metadata,
            EditorNode::Errors,
        ] {
            assert_eq!(legacy_tab_of(node), 4);
            assert_eq!(node_of_legacy_tab(legacy_tab_of(node)), EditorNode::DriverProps);
        }
    }

    #[test]
    fn parent_and_subnode_flags() {
        assert_eq!(EditorNode::Connection.parent(), EditorNode::Connection);
        for sub in [
            EditorNode::Network,
            EditorNode::DriverProps,
            EditorNode::SessionInit,
        ] {
            assert_eq!(sub.parent(), EditorNode::Connection);
            assert!(sub.is_subnode());
        }
        for top in [EditorNode::General, EditorNode::Metadata, EditorNode::Errors] {
            assert_eq!(top.parent(), top);
            assert!(!top.is_subnode());
        }
    }

    #[test]
    fn composed_with_normalize_for_old_drafts() {
        // 旧草稿可能停在 2 / 3（已并入高级）；文件型的 1（网络）页根本不存在。
        // 组合式：先归一，再映射节点——两处口径必须能串起来用。
        assert_eq!(
            node_of_legacy_tab(normalize_tab_index(2, false)),
            EditorNode::DriverProps
        );
        assert_eq!(
            node_of_legacy_tab(normalize_tab_index(3, false)),
            EditorNode::DriverProps
        );
        assert_eq!(
            node_of_legacy_tab(normalize_tab_index(9, false)),
            EditorNode::DriverProps
        );
        assert_eq!(
            node_of_legacy_tab(normalize_tab_index(1, true)),
            EditorNode::Connection,
            "文件型没有网络页，应落到连接设置"
        );
        // 网络型的 1 仍是网络。
        assert_eq!(
            node_of_legacy_tab(normalize_tab_index(1, false)),
            EditorNode::Network
        );
        // 与页签可见性口径一致：网络型第 3 个可见页签（可见下标 2）= 高级。
        let defs = [("常规", 0usize), ("网络", 1usize), ("高级", 4usize)];
        let visible = defs
            .get(visible_tab_index(&defs, 4))
            .map(|(_, ix)| *ix)
            .unwrap_or(0);
        assert_eq!(node_of_legacy_tab(visible), EditorNode::DriverProps);
    }
}