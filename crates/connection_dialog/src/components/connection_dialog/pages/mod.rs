//! 编辑态左树的**节点模型**、外壳判定与旧页签索引的**双向映射**；`pages/` 下的页面本体也在这里归拢。
//!
//! 刀 0 只建接缝；刀 1 起由 `render.rs` 消费 [`shell_for`] / [`nav_nodes`] / [`nav_label`]。
//! 刀 2 起本模块同时是**页面目录**：一个节点一页，页签壳与左树壳共用同一批页面函数
//! （用户 2026-12-07 裁定：不允许按 `editing` 分叉出两份表单）。
//!
//! 页面清单（随刀推进逐个落地）：
//! - [`connection_page_ui`] —— 连接设置（连接参数 / 数据库认证 / 连接安全），刀 2
//! - [`network_page_ui`] —— 连接设置 › 网络通道（有序引用行），刀 3
//! - [`driver_props_page_ui`] —— 连接设置 › 驱动属性（kv 覆盖表），刀 4
//! - [`session_page_ui`] —— 连接设置 › 会话初始化（默认 schema / 保活 / 三项禁用说明），刀 6
//! - [`general_page_ui`] —— 常规（环境与策略 / 过滤器 / 能力），刀 4–5
//! - [`filters_section_ui`] —— 常规 › 过滤器（四档摘要 + 面板级规则，刀 5）
//! - [`meta_page_ui`] —— 元数据（系统对象开关 / 六项未发布的书面理由），刀 7
//! - [`error_page_ui`] —— 错误和超时（建连超时 / 六项未发布的书面理由），刀 8
//!
//! 背景：编辑态曾是单层页签（`dialog_tab_defs`，内部索引 0 常规 / 1 网络 / 4 高级），
//! 目标是四顶层左树 + 三个子节点。换壳之前先把"页签索引 ↔ 树节点"这张对照表钉死，
//! 否则旧草稿里的 `active_tab`（2 能力 / 3 驱动属性 / 4 高级）会在换壳当天落到空白页。
//!
//! 与 `helpers::{dialog_tab_defs, visible_tab_index, normalize_tab_index}` 的关系：
//! 那三个函数管的是**页签的可见性**（文件型藏网络、2/3 并入 4）；本模块管的是
//! **位置的语义**（这个索引在树里对应哪个节点）。两者叠加使用：
//! `node_of_legacy_tab(normalize_tab_index(draft.active_tab, is_file_db))`。

mod connection_page;
mod driver_props_page;
mod error_page;
mod filters_section;
mod general_page;
mod identity;
mod meta_page;
mod network_page;
mod session_page;
mod validation;

pub(crate) use connection_page::*;
pub(crate) use driver_props_page::*;
pub(crate) use error_page::*;
pub(crate) use filters_section::*;
pub(crate) use general_page::*;
pub(crate) use identity::*;
pub(crate) use meta_page::*;
pub(crate) use network_page::*;
pub(crate) use session_page::*;
pub(crate) use validation::*;

use shared::i18n::{tr, tr_fmt};

/// 编辑态左树的节点。
///
/// 七个值对应原型 `data-bpage` 的七个面板；其中 [`EditorNode::Network`] /
/// [`EditorNode::DriverProps`] / [`EditorNode::SessionInit`] 是
/// [`EditorNode::Connection`] 的**子节点**（见 [`EditorNode::parent`]）。
///
/// `pub` 而非 `pub(crate)`：它出现在 `ConnectionDialogState::active_node` 这个 pub 字段上，
/// 类型比字段更私会让 rustc 报 `private_interfaces`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorNode {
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

    /// 是否是子节点（左树渲染时缩进一级）。
    pub(crate) fn is_subnode(self) -> bool {
        self.parent() != self
    }
}

/// 对话框外壳：新建态沿用页签，编辑态用左树（用户 2026-12-07 裁定，**长期双壳**）。
///
/// 两套壳只决定「导航怎么摆」，页面本体是同一批函数——不允许按 `editing` 分叉出两份表单。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DialogShell {
    /// 页签（新建态）：左栏仍是类型树 + 暂存列表，右列顶部是 `TabBar`。
    Tabs,
    /// 左树（编辑态）：左栏是导航树，右列顶部不再有 `TabBar`。
    LeftTree,
}

/// 当前该用哪套外壳（唯一判定点，别在渲染里再写一遍 `editing_id.is_some()`）。
pub(crate) fn shell_for(editing: bool) -> DialogShell {
    if editing {
        DialogShell::LeftTree
    } else {
        DialogShell::Tabs
    }
}

/// 编辑态左树当前可见的节点。
///
/// **只放已经有内容的页**（用户口径：无消费点的项不发布）。刀 8 起七行——
/// 「连接设置」带三个子节点（网络通道 / 驱动属性 / 会话初始化），后接常规 /
/// 元数据 / 错误和超时。
///
/// 文件型库没有网络页（与 `dialog_tab_defs` 同口径），这里同样不出现「网络通道」，
/// 否则点进去是一张空页。
pub(crate) fn nav_nodes(is_file_db: bool) -> &'static [EditorNode] {
    const NETWORK_DB: [EditorNode; 7] = [
        EditorNode::Connection,
        EditorNode::Network,
        EditorNode::DriverProps,
        EditorNode::SessionInit,
        EditorNode::General,
        EditorNode::Metadata,
        EditorNode::Errors,
    ];
    const FILE_DB: [EditorNode; 6] = [
        EditorNode::Connection,
        EditorNode::DriverProps,
        EditorNode::SessionInit,
        EditorNode::General,
        EditorNode::Metadata,
        EditorNode::Errors,
    ];
    if is_file_db { &FILE_DB } else { &NETWORK_DB }
}

/// 节点在树里显示的文案。
///
/// 刀 4 起 `DriverProps` 名副其实（kv 表已单独成页），不再借用旧页名「高级」。
///
/// 文案一律过 [`tr`]：`locales/en.json` 里没有对应键时会静默回退中文原文，
/// 所以新增节点的同时要补 `zh.json` + `en.json`（两份键集合由 `shared` 的单测对齐）。
pub(crate) fn nav_label(node: EditorNode) -> &'static str {
    match node {
        EditorNode::Connection => tr("连接设置"),
        EditorNode::Network => tr("网络通道"),
        EditorNode::DriverProps => tr("驱动属性"),
        EditorNode::SessionInit => tr("会话初始化"),
        EditorNode::General => tr("常规"),
        EditorNode::Metadata => tr("元数据"),
        EditorNode::Errors => tr("错误和超时"),
    }
}

/// 节点的稳定标识（`ElementId` 用；改文案不影响它）。
pub(crate) fn nav_key(node: EditorNode) -> &'static str {
    match node {
        EditorNode::Connection => "connection",
        EditorNode::Network => "network",
        EditorNode::DriverProps => "driver-props",
        EditorNode::SessionInit => "session-init",
        EditorNode::General => "general",
        EditorNode::Metadata => "metadata",
        EditorNode::Errors => "errors",
    }
}

/// 「网络通道」行右侧的副标题：启用链的跳数（0 跳 = 直连，断链优先报断）。
///
/// 数值来源是 `state.network_rows` 的**同一份**解析缓存（`helpers::net_rows_chain`），
/// 左树不再自己解析一遍网络 JSON。写成纯函数：调用方给数，这里只决定文案，
/// 于是"数从哪来"和"文案怎么写"各自可测。
pub(crate) fn network_nav_subtitle(hops: usize, broken: bool) -> String {
    if broken {
        tr("断链").to_string()
    } else if hops == 0 {
        tr("直连").to_string()
    } else {
        tr_fmt("{} 跳", &[&hops])
    }
}

/// 「驱动属性」行右侧的副标题：已填键的条数（空表给「未设置」）。
///
/// 只数**键非空**的行：空键行是用户点「＋」还没输入的半成品，它既不会落库也不该算进条数。
pub(crate) fn driver_props_nav_subtitle(rows: &[(String, String)]) -> String {
    let n = rows.iter().filter(|(k, _)| !k.trim().is_empty()).count();
    if n == 0 {
        tr("未设置").to_string()
    } else {
        tr_fmt("{} 项", &[&n])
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

/// 树节点 → 旧页签索引（内容派发用）。
///
/// **已知上限**：旧的 `Draft::active_tab` 只有 0/1/2/3/4 五个槽位，表达不了
/// `SessionInit` / `Metadata` / `Errors` 三个新节点，一律退到 `4`（高级页）。
/// 这三个节点在刀 5–8 才有真页面，届时再决定是否给草稿加可选的 `editor_node` 键。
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
    use super::{
        DialogShell, EditorNode, legacy_tab_of, nav_label, nav_nodes, node_of_legacy_tab, shell_for,
    };
    use crate::components::connection_dialog::helpers::{normalize_tab_index, visible_tab_index};

    /// 静态守卫：`pages/` 里每个 `tr("…")` / `tr_fmt("…")` 字面量都必须进词表。
    ///
    /// 为什么要在测试里扫源码：`tr` 未登记时**静默回退中文原文**，英文界面里露一句中文
    /// 既不报错也不崩，只能靠人眼看。2026-12-08 实测过这个洞——`pages/` 的 211 条字面量里
    /// 有 139 条从没进过 `en.json`，而当时的用例只钉了 20 来个抽样键。
    ///
    /// 用 `is_registered` 而不是切 `set_locale(En)`：全局语言是进程级状态，测试并行时切换会串味。
    /// 跳过行首是 `//` 的注释（文档里出现的 `tr("…")` 不是调用）。
    #[test]
    fn pages_have_no_untranslated_tr_literals() {
        use shared::i18n::is_registered;
        use std::path::PathBuf;

        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src/components/connection_dialog/pages");
        assert!(dir.is_dir(), "扫描目录不存在：{}", dir.display());

        let mut missing: Vec<String> = Vec::new();
        let mut total = 0usize;
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .expect("读 pages/ 目录")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().map(|e| e == "rs").unwrap_or(false))
            .collect();
        files.sort();

        for path in files {
            let text = std::fs::read_to_string(&path).expect("读源文件");
            for (ix, line) in text.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                for call in ["tr(\"", "tr_fmt(\""] {
                    let mut from = 0usize;
                    while let Some(at) = line[from..].find(call) {
                        let abs = from + at;
                        let start = abs + call.len();
                        let Some(len) = line[start..].find('"') else {
                            break;
                        };
                        // 前一个字符必须是边界：`push_str("…")` 里也含 `str("`，
                        // 不判边界就会把普通分隔符当成待翻译文案。
                        let prev = line[..abs].chars().next_back();
                        let bounded = !matches!(prev, Some(c) if c.is_alphanumeric() || c == '_');
                        if bounded {
                            let key = &line[start..start + len];
                            total += 1;
                            if !is_registered(key) {
                                missing.push(format!(
                                    "{}:{} 「{}」",
                                    path.file_name().unwrap().to_string_lossy(),
                                    ix + 1,
                                    key
                                ));
                            }
                        }
                        from = start + len;
                    }
                }
            }
        }

        assert!(total > 150, "扫描到的字面量太少（{total}），守卫可能失效了");
        assert!(
            missing.is_empty(),
            "这些文案包了 tr 但没进词表，英文模式下会原样显示中文：\n{}",
            missing.join("\n")
        );
    }

    #[test]
    fn shell_follows_editing_state() {
        assert_eq!(shell_for(true), DialogShell::LeftTree, "编辑态用左树");
        assert_eq!(
            shell_for(false),
            DialogShell::Tabs,
            "新建态保持页签（用户 2026-12-07 裁定）"
        );
    }

    #[test]
    fn nav_shows_only_pages_that_exist() {
        // 节点集合 = 已有页；加节点必须同时有页面，否则点进去是空页。
        // 刀 6 补了「会话初始化」页、刀 7 补了「元数据」页与树上两行、刀 8 补了
        // 「错误和超时」页与第七行。
        let net = nav_nodes(false);
        assert_eq!(
            net,
            &[
                EditorNode::Connection,
                EditorNode::Network,
                EditorNode::DriverProps,
                EditorNode::SessionInit,
                EditorNode::General,
                EditorNode::Metadata,
                EditorNode::Errors,
            ]
        );
        // 文件型没有网络页（与 `dialog_tab_defs` 同口径）。
        let file = nav_nodes(true);
        assert_eq!(
            file,
            &[
                EditorNode::Connection,
                EditorNode::DriverProps,
                EditorNode::SessionInit,
                EditorNode::General,
                EditorNode::Metadata,
                EditorNode::Errors,
            ]
        );
        // 「连接设置」恒为首行：它是唯一能落名称与驱动的页（缺口提示会让人回到这里）。
        assert_eq!(net[0], EditorNode::Connection);
        assert_eq!(file[0], EditorNode::Connection);
        // 三个子节点紧跟父节点之后（树的层级顺序，不是显式折叠结构）。
        assert_eq!(net[1].parent(), EditorNode::Connection);
        assert_eq!(net[2].parent(), EditorNode::Connection);
        assert_eq!(net[3].parent(), EditorNode::Connection);
        // 「错误和超时」是最后一个顶层页（与 DBeaver 四顶层页的收尾位置一致）。
        assert_eq!(*net.last().unwrap(), EditorNode::Errors);
        assert!(!net.last().unwrap().is_subnode());
        // 顶层页按 常规 → 元数据 → 错误和超时 的顺序收尾。
        assert_eq!(net[4], EditorNode::General);
        assert_eq!(net[5], EditorNode::Metadata);
    }

    #[test]
    fn every_visible_node_maps_to_a_visible_legacy_tab() {
        // 防止「树上有节点、页签里没有对应页」导致的白页：网络型三页、文件型两页都在
        // `dialog_tab_defs` 的可见集合里。
        for is_file in [false, true] {
            for node in nav_nodes(is_file) {
                let tab = legacy_tab_of(*node);
                // 「常规」是唯一允许落在旧索引 2 的节点：2 曾是「能力」页，收敛后已被
                // `normalize_tab_index` 夹到 4；左树按节点派发，不读这个索引，
                // 它只用于草稿里 `active_tab` 的兼容读写。
                if *node != EditorNode::General {
                    assert_ne!(tab, 2, "{node:?} 落到了已收敛的旧「能力」页");
                }
                assert_ne!(tab, 3, "{node:?} 落到了已收敛的旧「驱动属性」页");
                if is_file {
                    assert_ne!(tab, 1, "文件型不该有网络页");
                }
            }
        }
    }

    #[test]
    fn nav_labels_are_non_empty_and_distinct() {
        let all = [
            EditorNode::Connection,
            EditorNode::Network,
            EditorNode::DriverProps,
            EditorNode::SessionInit,
            EditorNode::General,
            EditorNode::Metadata,
            EditorNode::Errors,
        ];
        for (i, a) in all.iter().enumerate() {
            assert!(!nav_label(*a).is_empty());
            for b in &all[i + 1..] {
                assert_ne!(nav_label(*a), nav_label(*b), "{a:?} 与 {b:?} 文案重复");
            }
        }
        // 刀 4 起 kv 表单独成页，文案必须叫「驱动属性」——旧页名「高级」会重新变成名不副实。
        assert_eq!(nav_label(EditorNode::DriverProps), "驱动属性");
        assert_eq!(nav_label(EditorNode::Connection), "连接设置");
        // 「高级」这个旧页名不该再出现在树上（环境与能力已归「常规」）。
        for node in [
            EditorNode::Connection,
            EditorNode::Network,
            EditorNode::DriverProps,
            EditorNode::General,
        ] {
            assert_ne!(nav_label(node), "高级", "旧合并页名不得回到左树");
        }
    }

    #[test]
    fn legacy_tab_indices_map_to_nodes() {
        assert_eq!(
            node_of_legacy_tab(0),
            EditorNode::Connection,
            "常规 → 连接设置"
        );
        assert_eq!(
            node_of_legacy_tab(1),
            EditorNode::Network,
            "网络 → 网络通道"
        );
        assert_eq!(
            node_of_legacy_tab(2),
            EditorNode::General,
            "旧「能力」→ 常规"
        );
        assert_eq!(
            node_of_legacy_tab(3),
            EditorNode::DriverProps,
            "驱动属性 → 驱动属性"
        );
        assert_eq!(
            node_of_legacy_tab(4),
            EditorNode::DriverProps,
            "旧「高级」→ 驱动属性"
        );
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
            assert_eq!(
                node_of_legacy_tab(legacy_tab_of(node)),
                EditorNode::DriverProps
            );
        }
    }

    #[test]
    fn network_nav_subtitle_reports_hops_direct_and_broken() {
        // 0 跳 = 直连（不写成「0 跳」，那会被读成"有链路但没节点"）。
        assert_eq!(super::network_nav_subtitle(0, false), "直连");
        assert_eq!(super::network_nav_subtitle(1, false), "1 跳");
        assert_eq!(super::network_nav_subtitle(4, false), "4 跳");
        // 断链优先：此时跳数为 0 也不能说"直连"——那会把失效的连接说成没配代理。
        assert_eq!(super::network_nav_subtitle(0, true), "断链");
        assert_eq!(super::network_nav_subtitle(3, true), "断链");
    }

    #[test]
    fn driver_props_nav_subtitle_counts_only_filled_keys() {
        assert_eq!(super::driver_props_nav_subtitle(&[]), "未设置");
        // 点「＋」后还没填键的空行不算（它既不会落库，也不该让树上报「1 项」）。
        assert_eq!(
            super::driver_props_nav_subtitle(&[("   ".to_string(), "x".to_string())]),
            "未设置"
        );
        assert_eq!(
            super::driver_props_nav_subtitle(&[
                ("user".to_string(), "u".to_string()),
                ("timeout".to_string(), "5".to_string()),
            ]),
            "2 项"
        );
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
        for top in [
            EditorNode::General,
            EditorNode::Metadata,
            EditorNode::Errors,
        ] {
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
