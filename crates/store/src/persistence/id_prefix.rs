//! ID 前缀生成器
//!
//! 统一管理项目中的 ID 前缀约定：
//!   G_xxx = 全局表主键（global.db，所有项目可见）
//!   P_xxx = 项目表主键（本地创建，project.db）
//!
//! 用法：
//! ```ignore
//! let gid = generate_gid("env", "dev");   // → "G_env_dev"
//! let pid = generate_pid("env");           // → "P_env_a1b2c3d4"
//! ```

const GLOBAL_PREFIX: &str = "G_";
const PROJECT_PREFIX: &str = "P_";

/// 生成全局 ID
///
/// 格式：G_{entity}_{name}
/// 示例：G_env_dev, G_auth_001, G_net_ssh_main
pub fn generate_gid(entity: &str, name: &str) -> String {
    let safe_name = sanitize_name(name);
    format!("{}{}_{}", GLOBAL_PREFIX, entity, safe_name)
}

/// 生成项目本地 ID
///
/// 格式：P_{entity}_{random_suffix}
/// 示例：P_env_a1b2c3d4
pub fn generate_pid(entity: &str) -> String {
    let suffix = short_rand();
    format!("{}{}_{}", PROJECT_PREFIX, entity, suffix)
}

/// 判断 ID 是否为全局 ID
pub fn is_global(id: &str) -> bool {
    id.starts_with(GLOBAL_PREFIX)
}

/// 判断 ID 是否为项目本地 ID
pub fn is_project(id: &str) -> bool {
    id.starts_with(PROJECT_PREFIX)
}

/// 遗留全局连接前缀：v1 迁移数据用 `conn-xxx`，无 `G_` 前缀。
pub const LEGACY_GLOBAL_PREFIX: &str = "conn-";

/// 是否为**全局库**中的连接记录（`G_` 前缀，或遗留 `conn-` 前缀）。
///
/// 两侧必须用同一判定：服务层曾把遗留 ID 当全局，而导航侧自带的前缀推导把它当项目，
/// 导致同一连接在两个库之间错位（标签 / 导航状态写错库）。
pub fn is_global_connection(id: &str) -> bool {
    is_global(id) || id.starts_with(LEGACY_GLOBAL_PREFIX)
}

/// 连接记录是否存于**项目库**（`P_` 本地连接；其余在全局库）。
pub fn uses_project_storage(id: &str) -> bool {
    is_project(id)
}

/// 从 ID 提取来源类型
pub fn origin_from_id(id: &str) -> &'static str {
    if is_global(id) {
        "global"
    } else {
        "project"
    }
}

/// 生成项目级 ID（带指定后缀）
///
/// 格式：P_{entity}_{suffix}
/// 示例：gen_project_id("ep", "uuid") → P_ep_uuid
pub fn gen_project_id(entity: &str, suffix: &str) -> String {
    let safe_suffix = sanitize_name(suffix);
    format!("{}{}_{}", PROJECT_PREFIX, entity, safe_suffix)
}

/// 清理名称中的特殊字符，替换为下划线
fn sanitize_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// 生成 8 位随机十六进制后缀
fn short_rand() -> String {
    // rand 0.10：扩展 trait 改名为 RngExt，thread_rng() 改 rng()，gen() 改 random()
    use rand::RngExt;
    let mut rng = rand::rng();
    format!("{:08x}", rng.random::<u32>())
}

// ========== 测试 ==========
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_gid() {
        let id = generate_gid("env", "dev");
        assert!(id.starts_with("G_env_"));
        assert_eq!(id, "G_env_dev");
    }

    #[test]
    fn test_generate_pid() {
        let id = generate_pid("env");
        assert!(id.starts_with("P_env_"));
        assert_eq!(id.len(), "P_env_".len() + 8);
    }

    #[test]
    fn test_is_global() {
        assert!(is_global("G_env_dev"));
        assert!(!is_global("P_env_001"));
    }

    #[test]
    fn test_is_project() {
        assert!(is_project("P_env_001"));
        assert!(!is_project("G_env_dev"));
    }

    #[test]
    fn test_origin_from_id() {
        assert_eq!(origin_from_id("G_env_dev"), "global");
        assert_eq!(origin_from_id("P_env_001"), "project");
    }

    #[test]
    fn test_global_connection_and_project_storage() {
        // G_ 与遗留 conn- 均在全局库；P_ 在项目库。
        assert!(is_global_connection("G_conn_prod"));
        assert!(is_global_connection("conn-1699999999"));
        assert!(!is_global_connection("P_conn_a1b2c3d4"));

        assert!(uses_project_storage("P_conn_a1b2c3d4"));
        assert!(!uses_project_storage("G_conn_prod"));
        assert!(!uses_project_storage("conn-1699999999"));
    }

    #[test]
    fn test_gen_project_id() {
        let id = gen_project_id("ep", "suffix");
        assert!(id.starts_with("P_ep_"));
        assert!(id.ends_with("suffix"));
    }

    #[test]
    fn test_sanitize_name() {
        let id = generate_gid("env", "my env!");
        assert!(!id.contains(' '));
        assert!(!id.contains('!'));
    }
}
