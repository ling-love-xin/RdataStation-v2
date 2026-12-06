//! 设置页侧栏的**导航分组表**（纯静态数据，无 I/O）。
//!
//! 登记表（`entries/*.rs`）决定「有哪些节」，本表决定「这些节在侧栏里归到哪个
//! 组」。两者分开的理由：登记顺序同时牵着 `sections_are_contiguous` 契约与
//! 持久化 key，动它会波及 126 个 `SettingSpec`；而归组只是显示层的一件事，
//! 用一张表就能改完。
//!
//! ## 连续性约束（重要）
//!
//! gpui-kit `setting` 组件的侧栏按「**连续**同组名」聚合成组节点：一旦某个组的
//! 成员在页序里被别的组隔开，就会长出第二个同名组节点。所以：
//!
//! - `NAV_GROUPS` 的成员必须与 `ordered_sections()` 的产出顺序一致；
//! - skeleton 建页时必须用 `ordered_sections()`，不能用 `sections()` 的登记顺序。
//!
//! 登记顺序本身不受影响——`sections()` / 契约测试 / 持久化 key 全部照旧。

/// 侧栏组（显示名, 成员节 id）。
///
/// 组内顺序 = 侧栏顺序；组间顺序 = 组的先后。成员必须能在
/// `registry::sections()` 里找到，否则 `ordered_sections()` 会把它跳过
/// （由 `every_group_member_exists` 测试拦住）。
///
/// 覆盖的是**导航节**（`sections()` 的 14 个，即登记表里 `page_rows()` 非 `Module`
/// 的部分）。登记表另有 `scratchpad`，它是纯 Module 节（设置全在面板本地菜单 /
/// 拖拽 handle 上），不进导航，故不在本表——强行列进来会渲染一个空页面。
///
/// `resources` 归「结果与分析」而不是「数据源」：它管的是**归档模块**
/// （`crates/analytics_resource` 资产库：表型资产的版本保留、资产列表排序、
/// 分组折叠、归档时预选分组），是分析产物的存档策略，与连接 / 数据源无关。
/// 名字里的「资产」指归档出来的资产，不是数据源资源库。
pub const NAV_GROUPS: &[(&str, &[&str])] = &[
    ("界面", &["appearance", "layout"]),
    (
        "编辑器与 SQL",
        &["editor", "sql_analysis", "sql_format"],
    ),
    (
        "结果与分析",
        &["result_panel", "insight", "resources"],
    ),
    ("数据源", &["navigator", "connection", "projects"]),
    ("系统", &["notifications", "startup", "logging"]),
];

/// 资源域的组名（侧栏上排在「系统」之后）。
pub const RESOURCE_GROUP: &str = "资源";

/// 资源域的四个叶（节 id, 显示名）。
///
/// 四叶**没有 `SettingSpec`**：它们不是 `settings.json` 里的标量偏好，而是
/// `global.db` 里的表 CRUD（认证档案 / 网络链路 / 环境与策略）与加密档选择，
/// 所以不进 `sections()`（登记表管不了它们）；页内容由宿主注入面板，本表只提供侧栏位置与页号。
///
/// 第四叶「密钥来源」是**加密档入口**（机器绑定 / 系统凭据 / 主密码 + 切档重加密），
/// 不是第四类可复用资源：`docs/architecture/connection/scope-and-reuse-rules.md`
/// §9 U2 仍然成立——凭据只经认证档案解析（`kss://auth/<id>/<field>`），没有连接会
/// 引用「密钥来源」。它进侧栏的理由是它属于**全局设置**而不是档案 CRUD：用户改加密档
/// 时不该被要求跑去配置中心整页（2026-12-03 调整，原先「三叶」的口径作废）。
///
/// 同一份铁律 §9 U3 另拒的是「运行环境」（编辑器 LSP 信息），那是
/// `crates/app/src/editor_ports/env.rs`（`EnvPort`，装配槽 `Slot::Env`）与
/// `crates/editor/model` 的 `EnvInfo`，与本表这里的
/// 「连接环境」（`environments` + `environment_policies`）是两件事，别混。
///
/// 显示名：`domain_meta` 里叫「网络代理 / 环境策略」，这里用「网络链路 / 连接环境」——
/// 与设置页其余节的命名口径一致，且在 `skeleton::page_description` 里写清各域是什么，
/// 不靠名字猜。
pub const RESOURCE_SECTIONS: &[(&str, &str)] = &[
    ("auth", "认证档案"),
    ("network", "网络链路"),
    ("env", "连接环境"),
    ("vault", "密钥来源"),
];

/// 某一节归属的组显示名；`None` = 不归组，直接挂在侧栏顶层。
pub fn group_of(section: &str) -> Option<&'static str> {
    NAV_GROUPS
        .iter()
        .find(|(_, members)| members.contains(&section))
        .map(|(label, _)| *label)
}

/// 按组顺序重排后的节清单（`(id, 显示名)`），供 skeleton 建页。
///
/// 组内保持登记顺序，组间按 `NAV_GROUPS` 先后；未归组的节排在最后（顶层）。
/// 返回的集合与 `sections()` **完全相同**，只改顺序，不增删。
pub fn ordered_sections() -> Vec<(&'static str, &'static str)> {
    let all = super::sections();
    let mut ordered = Vec::with_capacity(all.len());
    for (_, members) in NAV_GROUPS {
        for member in *members {
            if let Some(item) = all.iter().find(|(id, _)| id == member) {
                ordered.push(*item);
            }
        }
    }
    for (section, label) in all {
        if group_of(section).is_none() {
            ordered.push((section, label));
        }
    }
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry;

    /// 表里的每个成员都必须是真实存在的节（拼错的 id 会让该节悄悄掉出侧栏）。
    #[test]
    fn every_group_member_exists() {
        let known: Vec<&str> = registry::sections().into_iter().map(|(id, _)| id).collect();
        for (label, members) in NAV_GROUPS {
            for member in *members {
                assert!(
                    known.contains(member),
                    "组「{label}」引用了不存在的节 id：{member}"
                );
            }
        }
    }

    /// 排序不增删：`ordered_sections()` 与 `sections()` 必须是同一集合。
    #[test]
    fn ordering_keeps_the_same_section_set() {
        let mut before = registry::sections();
        let mut after = ordered_sections();
        before.sort_unstable();
        after.sort_unstable();
        assert_eq!(before, after, "重排改变了节的集合，只允许改顺序");
    }

    /// 每个节最多归一个组（重复归组会让同一节在两个组节点下各出现一次）。
    #[test]
    fn a_section_belongs_to_at_most_one_group() {
        for (id, _) in registry::sections() {
            let owners: Vec<&str> = NAV_GROUPS
                .iter()
                .filter(|(_, members)| members.contains(&id))
                .map(|(label, _)| *label)
                .collect();
            assert!(
                owners.len() <= 1,
                "节 {id} 同时出现在多个组：{owners:?}"
            );
        }
    }

    /// 组名必须连续：`ordered_sections()` 的产出里，同组节不得被别的组隔断。
    ///
    /// 侧栏按「连续同组」聚合，一旦隔断就会长出两个同名组节点。
    #[test]
    fn groups_are_contiguous_in_ordering() {
        let mut seen: Vec<&str> = Vec::new();
        let mut current: Option<&str> = None;
        for (id, _) in ordered_sections() {
            let group = group_of(id);
            if group != current {
                if let Some(g) = group {
                    assert!(
                        !seen.contains(&g),
                        "组「{g}」在排序里被隔断，会聚合成两个同名组节点"
                    );
                    seen.push(g);
                }
                current = group;
            }
        }
    }

    /// 资源域四叶不许和登记表节撞 id：撞了会让侧栏出现两页同名、页号互相串。
    #[test]
    fn resource_sections_do_not_collide_with_registry() {
        let known: Vec<&str> = registry::sections().into_iter().map(|(id, _)| id).collect();
        for (id, _) in RESOURCE_SECTIONS {
            assert!(
                !known.contains(id),
                "资源叶 {id} 与登记表某节 id 撞车"
            );
        }
    }
}
