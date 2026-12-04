//! 数据源导航的**存储门面**：按「连接 ID 前缀 + 项目根」路由到全局库 / 项目库。
//!
//! 真正的读写实现在 `engine::persistence`（`ConnectionOrgStore` / `NavigatorStateStore`），
//! 本模块只做两件事：
//!
//! 1. **路由**：`G_` / 遗留 `conn-` 前缀 → 全局库；`P_` → 项目库（须有项目根）；
//! 2. **容错**：读取类接口失败返回默认值（空表 / 默认状态），写出类接口返回 `Err(文案)`。
//!
//! 为什么住在 `database` 而不是 `workbench`：这些调用点全在导航视图里，视图现已归本 crate；
//! 而它们只依赖 `engine`，不需要宿主参与——故此**不走宿主 trait**，也就没有「分组存储 trait」
//! 这一层多余抽象。
//!
//! 落库语义见 `docs/architecture/database/database-navigator-prototype-design.md`：
//! 标签 / 分组 / 排序是连接域数据，导航状态是视图数据，两者都**不自动删除**。

use std::collections::HashMap;
use std::path::Path;

use engine::persistence::{
    ConnectionGroup, ConnectionOrgStore, NavState, NavigatorStateStore, PANEL_STATE_CONN_ID,
    UNGROUPED_SCOPE, id_prefix,
};

// ==================== 连接 → 库的路由 ====================

/// 打开导航状态存储（展开 / 选中 / 过滤）。
fn open_state_store(
    conn_id: &str,
    project_root: Option<&Path>,
) -> Result<NavigatorStateStore, String> {
    if id_prefix::uses_project_storage(conn_id) {
        let root = project_root.ok_or_else(|| "未打开项目，无法读写项目导航状态".to_string())?;
        NavigatorStateStore::open_project(root).map_err(|e| e.to_string())
    } else {
        NavigatorStateStore::open_global().map_err(|e| e.to_string())
    }
}

/// 打开**项目侧**组织存储（分组、连接标签关联只存在于项目库）。
fn open_org_project(project_root: Option<&Path>) -> Result<ConnectionOrgStore, String> {
    let root = project_root.ok_or_else(|| "未打开项目，无法读写分组与连接标签".to_string())?;
    ConnectionOrgStore::open_project(root).map_err(|e| e.to_string())
}

// ==================== 导航视图状态 ====================

/// 读取导航状态（缺失返回默认）。
pub fn load_nav_state(conn_id: &str, project_root: Option<&Path>) -> NavState {
    match open_state_store(conn_id, project_root) {
        Ok(store) => store.load_state(conn_id),
        Err(_) => NavState::default(),
    }
}

/// 保存导航状态。
pub fn save_nav_state(
    conn_id: &str,
    project_root: Option<&Path>,
    state: &NavState,
) -> Result<(), String> {
    let store = open_state_store(conn_id, project_root)?;
    let scope = if id_prefix::uses_project_storage(conn_id) {
        "project"
    } else {
        "global"
    };
    store
        .save_state(conn_id, scope, state)
        .map_err(|e| e.to_string())
}

// ==================== 导航面板级状态（选中 / 搜索词） ====================
//
// 与上面「按连接」的那对函数分开：展开态属于连接（一行一连接），而**选中与搜索框是面板级的**
// ——v5 把「来源标签页」合并成一棵分组树后，一个搜索框管所有连接、同一时刻只有一个选中行，
// 按连接存会互相覆盖。两者共用 `navigator_state` 表的**保留行**（`PANEL_STATE_CONN_ID`）。
//
// 路由：面板级状态是**项目隔离**的结构化状态（§6.4），所以有项目根落项目库；
// **没项目根就没有落点**（读回 `None` / 写为 no-op）——生产上应用启动即绑定当前项目（§2.1），
// 这条只在测试与异常态生效。

/// 读取面板级状态（无项目根 → `None`）。
pub fn load_panel_state(project_root: Option<&Path>) -> Option<NavState> {
    let root = project_root?;
    NavigatorStateStore::open_project(root)
        .ok()
        .map(|store| store.load_state(PANEL_STATE_CONN_ID))
}

/// 保存面板级状态（无项目根 → 静默不落，与读回 `None` 对称）。
pub fn save_panel_state(project_root: Option<&Path>, state: &NavState) -> Result<(), String> {
    let Some(root) = project_root else {
        return Ok(());
    };
    NavigatorStateStore::open_project(root)
        .map_err(|e| e.to_string())?
        .save_state(PANEL_STATE_CONN_ID, "project", state)
        .map_err(|e| e.to_string())
}

// ==================== 标签 ====================
//
// 标签**关联**是项目级：同一全局连接在项目 A 可以打「销售」、在项目 B 打「供应」。
// 所以不论连接 ID 前缀（`G_` / `P_`），关联与同名定义的落点都是 `{项目}/.RSmeta/project.db`
// ——与分组同库、同生命周期。全局库的 `connection_tags` 停写停读（旧关联按决定丢弃）。

/// 读取连接标签（多值）。无项目 → 空（标签没有无项目的落点）。
pub fn list_tags(conn_id: &str, project_root: Option<&Path>) -> Vec<String> {
    open_org_project(project_root)
        .map(|s| s.list_tags(conn_id))
        .unwrap_or_default()
}

/// 覆盖式设置连接标签（无项目 → 报错，不静默丢弃用户的编辑）。
pub fn set_tags(conn_id: &str, project_root: Option<&Path>, tags: &[String]) -> Result<(), String> {
    let store = open_org_project(project_root)?;
    store.set_tags(conn_id, tags).map_err(|e| e.to_string())
}

/// 读取当前项目全部连接 → 标签的映射。
///
/// 只读项目库的关联：全局库那份是旧口径（跨项目共享），按决定不再参与渲染。
/// 定义来自同库 `tags` 表（scope 由存储域派生，D4）；导航标签实体化后上层渲染
/// （chip 颜色 / facet 筛选）直接用 `tag::Tag`，不再拿裸字符串。
pub fn list_all_tags(project_root: Option<&Path>) -> HashMap<String, Vec<tag::Tag>> {
    let mut map: HashMap<String, Vec<tag::Tag>> = HashMap::new();
    let Some(root) = project_root else {
        return map;
    };
    let Ok(store) = ConnectionOrgStore::open_project(root) else {
        return map;
    };
    for (conn_id, row) in store.list_tag_rows() {
        map.entry(conn_id).or_default().push(tag::Tag {
            id: row.id,
            name: row.name,
            color: row.color,
            icon: row.icon,
            scope: tag::SCOPE_PROJECT.to_string(),
            created_at: String::new(),
            deleted_at: None,
        });
    }
    map
}

// ==================== 分组 ====================

/// 列出全部分组（项目级，按 `sort_order` 排序）。
pub fn list_groups(project_root: Option<&Path>) -> Vec<ConnectionGroup> {
    open_org_project(project_root)
        .map(|s| s.list_groups())
        .unwrap_or_default()
}

/// 新建分组（名称 + 描述），返回分组 ID。
pub fn create_group_with(
    project_root: Option<&Path>,
    name: &str,
    description: Option<&str>,
) -> Result<String, String> {
    let store = open_org_project(project_root)?;
    let id = id_prefix::generate_pid("grp");
    store
        .create_group(&id, name, description)
        .map_err(|e| e.to_string())?;
    Ok(id)
}

/// 更新分组（名称 + 描述），**排序保留库中现值**。
///
/// `update_group` 要求完整字段（名称 + 描述 + 排序），故先读回现值再写。
pub fn update_group(
    project_root: Option<&Path>,
    group_id: &str,
    name: &str,
    description: Option<&str>,
) -> Result<(), String> {
    let store = open_org_project(project_root)?;
    let sort_order = store
        .list_groups()
        .into_iter()
        .find(|g| g.id == group_id)
        .map(|g| g.sort_order)
        .unwrap_or(0);
    store
        .update_group(group_id, name, description, sort_order)
        .map_err(|e| e.to_string())
}

/// 重命名分组（保留描述与排序）。
///
/// 不再传 `None` 描述：那会把已有描述洗掉（曾经的缺陷），改名时描述必须保留。
pub fn rename_group(project_root: Option<&Path>, group_id: &str, name: &str) -> Result<(), String> {
    let store = open_org_project(project_root)?;
    let current = store.list_groups().into_iter().find(|g| g.id == group_id);
    let (description, sort_order) = current
        .map(|g| (g.description, g.sort_order))
        .unwrap_or((None, 0));
    store
        .update_group(group_id, name, description.as_deref(), sort_order)
        .map_err(|e| e.to_string())
}

/// 删除分组（不删连接）。
pub fn delete_group(project_root: Option<&Path>, group_id: &str) -> Result<(), String> {
    let store = open_org_project(project_root)?;
    store.delete_group(group_id).map_err(|e| e.to_string())
}

// ==================== 分组 ↔ 连接 ====================

/// 分组成员连接 ID（按组内顺序）。
///
/// 未手动排序的成员排在最后，且**未按名称排**——名称不在组织存储里，
/// 要靠视图侧 [`list_group_members_detailed`] + `nav_order_members` 补齐。
pub fn list_group_members(project_root: Option<&Path>, group_id: &str) -> Vec<String> {
    open_org_project(project_root)
        .map(|s| s.list_group_members(group_id))
        .unwrap_or_default()
}

/// 分组成员 + 是否手动排序过（`None` = 未排；`Some(idx)` = 手动序号）。
pub fn list_group_members_detailed(
    project_root: Option<&Path>,
    group_id: &str,
) -> Vec<(String, Option<i64>)> {
    open_org_project(project_root)
        .map(|s| s.list_group_members_detailed(group_id))
        .unwrap_or_default()
}

/// 加入分组。
pub fn add_to_group(
    project_root: Option<&Path>,
    group_id: &str,
    conn_id: &str,
) -> Result<(), String> {
    let store = open_org_project(project_root)?;
    store
        .add_member(group_id, conn_id)
        .map_err(|e| e.to_string())
}

/// 移出分组。
pub fn remove_from_group(
    project_root: Option<&Path>,
    group_id: &str,
    conn_id: &str,
) -> Result<(), String> {
    let store = open_org_project(project_root)?;
    store
        .remove_member(group_id, conn_id)
        .map_err(|e| e.to_string())
}

/// 移出全部分组（连接回到「未分组」）。
///
/// 与分组内联编辑器的「全部取消勾选」同效果：先清关系，再写未分组顺序
/// （`set_container_order` 会把该连接追加到未分组末尾）。
pub fn remove_from_all_groups(project_root: Option<&Path>, conn_id: &str) -> Result<(), String> {
    let store = open_org_project(project_root)?;
    store
        .set_connection_groups(conn_id, &[])
        .map_err(|e| e.to_string())
}

// ==================== 排序 ====================

/// 「未分组」容器的显式顺序（连接 ID，未手动排序的不出现）。
pub fn list_ungrouped_order(project_root: Option<&Path>) -> Vec<String> {
    open_org_project(project_root)
        .map(|s| s.list_ungrouped_order())
        .unwrap_or_default()
}

/// 重写容器内成员顺序（`scope_id` = 分组 ID 或 [`UNGROUPED_SCOPE`]）。
///
/// 一次性 `0..n` 重写（不是相对插入），保证序号完整、与屏上顺序一致。
/// 未分组容器走单独的表（它不是真实分组，成员由推导得出）。
pub fn set_container_order(
    project_root: Option<&Path>,
    scope_id: &str,
    conn_ids: &[String],
) -> Result<(), String> {
    let store = open_org_project(project_root)?;
    let result = if scope_id == UNGROUPED_SCOPE {
        store.set_ungrouped_order(conn_ids)
    } else {
        store.set_member_order_all(scope_id, conn_ids)
    };
    result.map_err(|e| e.to_string())
}

/// 重写分组之间的顺序（序号 = 下标）。
pub fn set_group_order(project_root: Option<&Path>, group_ids: &[String]) -> Result<(), String> {
    let store = open_org_project(project_root)?;
    store.set_group_order(group_ids).map_err(|e| e.to_string())
}

// ==================== 主组 ====================

/// 显式主组映射（连接 ID → 主组 ID；仅显式指定过的连接）。
pub fn list_primary_groups(project_root: Option<&Path>) -> HashMap<String, String> {
    open_org_project(project_root)
        .map(|s| s.list_primary_group_pairs().into_iter().collect())
        .unwrap_or_default()
}

/// 设置连接的主组（同一连接同时只能有一个）。
pub fn set_primary_group(
    project_root: Option<&Path>,
    conn_id: &str,
    group_id: &str,
) -> Result<(), String> {
    let store = open_org_project(project_root)?;
    store
        .set_primary_group(conn_id, group_id)
        .map_err(|e| e.to_string())
}

/// 清除主组标记（回退到按分组排序推导）。
pub fn clear_primary_group(project_root: Option<&Path>, conn_id: &str) -> Result<(), String> {
    let store = open_org_project(project_root)?;
    store
        .clear_primary_group(conn_id)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 面板级状态落**项目库**（`{root}/.RSmeta/project.db`），与按连接的导航状态同表不同行。
    ///
    /// 为何单独铉：它是「有项目根才有落点」的那条口径——路由写错就会把全局连接的选中
    /// 写进全局库（跨项目串味），或者干脆静默不落。
    #[test]
    fn panel_state_roundtrips_in_the_project_db() {
        let root = std::env::temp_dir().join(format!("rds_navstore_panel_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("mkdir");

        // 无项目根：读回 None、写为 no-op（不是报错）
        assert!(load_panel_state(None).is_none(), "没项目根就没有落点");
        save_panel_state(None, &NavState::default()).expect("无项目根不报错");

        let state = NavState {
            selected_key: Some("P_1/shop/public/orders".into()),
            filter_text: "ord".into(),
            ..NavState::default()
        };
        save_panel_state(Some(&root), &state).expect("save");
        let loaded = load_panel_state(Some(&root)).expect("load");
        assert_eq!(loaded.selected_key, state.selected_key);
        assert_eq!(loaded.filter_text, state.filter_text);
        assert!(
            root.join(".RSmeta").join("project.db").exists(),
            "面板级状态应落在项目库"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 标签关联是**项目级**：同一个全局连接（`G_` 前缀）在两个项目可以打不同标签。
    ///
    /// 为什么单独钉：旧口径按连接 ID 前缀路由，`G_` 连接的关联写 `global.db` → 全项目
    /// 共享一份，改不动也没法在 A/B 各打各的。这条用例把"前缀不再决定标签落点"固定下来。
    #[test]
    fn a_global_connection_keeps_different_tags_per_project() {
        let nonce = std::process::id();
        let a = std::env::temp_dir().join(format!("rds_navstore_tags_a_{nonce}"));
        let b = std::env::temp_dir().join(format!("rds_navstore_tags_b_{nonce}"));
        for root in [&a, &b] {
            let _ = std::fs::remove_dir_all(root);
            std::fs::create_dir_all(root).expect("mkdir");
        }

        set_tags("G_shared", Some(&a), &["销售".to_string()]).expect("项目 A 贴标签");
        set_tags("G_shared", Some(&b), &["供应".to_string()]).expect("项目 B 贴标签");

        assert_eq!(list_tags("G_shared", Some(&a)), vec!["销售".to_string()]);
        assert_eq!(list_tags("G_shared", Some(&b)), vec!["供应".to_string()]);
        assert!(
            a.join(".RSmeta").join("project.db").is_file(),
            "全局连接的标签关联也要落在项目库"
        );

        let map = list_all_tags(Some(&a));
        let names: Vec<&str> = map
            .get("G_shared")
            .expect("项目 A 有标签")
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(names, vec!["销售"]);
        assert_eq!(
            map["G_shared"][0].scope,
            tag::SCOPE_PROJECT,
            "定义随关联同库，作用域是项目"
        );

        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    /// 没有项目就没有标签落点：写入报错（不静默吞掉用户编辑），读取为空。
    #[test]
    fn tags_need_an_open_project() {
        let error = set_tags("G_x", None, &["销售".to_string()]).expect_err("无项目必须报错");
        assert!(
            error.contains("未打开项目"),
            "报错要说清原因，实际：{error}"
        );
        assert!(list_tags("G_x", None).is_empty());
        assert!(list_all_tags(None).is_empty());
    }
}
