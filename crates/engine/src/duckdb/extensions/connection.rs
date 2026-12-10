//! 用户连接侧的扩展策略（`connection_extensions.policy`）
//!
//! 与分析引擎那份 policy 是两个问题，只是住在同一个页面：
//!
//! | | 分析引擎（`engine_extensions.policy`） | 用户连接（本文件） |
//! | --- | --- | --- |
//! | 管谁 | 项目的分析库能不能把某个源挂上来 | 用户自己的 DuckDB 连接建连时自动 `LOAD` 什么 |
//! | 语义 | 能力是否被**本项目启用** | 允许 + **指纹已登记**才加载 |
//!
//! 默认全关（`auto_load = false`）是有意的：项目目录里的扩展字节可能是他人带进来的，
//! 「默认不装」是唯一站得住的默认值。界面上的开关就是这一份的唯一写入口——
//! 没有它，用户只能手改 TOML。

use std::path::Path;

use paths::ProjectPaths;
use rds_store::duckdb_policy::ConnectionExtensionsPolicy;

/// 一次读取的结果（`declared = false` 表示该策略文件还不存在，值是随包默认）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionPolicyView {
    /// 策略文件是否存在（不存在 = 未表态，展示默认值但不落盘）
    pub declared: bool,
    /// 建连时是否自动加载白名单内的扩展
    pub auto_load: bool,
    /// 白名单（扩展名）
    pub allow: Vec<String>,
    /// 加载前是否必须与已登记指纹一致
    pub require_sha256: bool,
    /// 已登记指纹的扩展数量（`files` 的条数）
    pub registered: usize,
}

impl ConnectionPolicyView {
    fn from_policy(policy: &ConnectionExtensionsPolicy, declared: bool) -> Self {
        let mut allow = policy.allow.clone();
        allow.sort();
        Self {
            declared,
            auto_load: policy.auto_load,
            allow,
            require_sha256: policy.require_sha256,
            registered: policy.files.len(),
        }
    }
}

/// 读本项目的用户连接扩展策略（只读，不落盘）
pub fn load_connection_policy(project: &Path) -> Result<ConnectionPolicyView, String> {
    let path = ProjectPaths::new(project).connection_extensions_policy();
    match rds_store::duckdb_policy::load_connection(&path) {
        Ok(Some(policy)) => Ok(ConnectionPolicyView::from_policy(&policy, true)),
        Ok(None) => Ok(ConnectionPolicyView::from_policy(
            &ConnectionExtensionsPolicy::default(),
            false,
        )),
        Err(error) => Err(format!(
            "读用户连接扩展策略失败（{}）：{error}（修好之前按「全关」处理）",
            path.display()
        )),
    }
}

/// 开关「建连时自动加载本项目白名单里的扩展」
///
/// 只动 `auto_load`：白名单与指纹登记不在这个开关里，避免「打开开关」被理解成
/// 「放行任意扩展」。返回写完之后重新读到的状态（界面据此刷新，不信自己的乐观值）。
pub fn set_connection_auto_load(
    project: &Path,
    auto_load: bool,
) -> Result<ConnectionPolicyView, String> {
    let path = ProjectPaths::new(project).connection_extensions_policy();
    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        return Err(format!("建策略目录失败（{}）：{error}", parent.display()));
    }
    // 没有文件时从默认值起步再改开关：这样写出来的永远是完整策略，不是半个文件
    let mut policy = match rds_store::duckdb_policy::load_connection(&path) {
        Ok(Some(policy)) => policy,
        Ok(None) => ConnectionExtensionsPolicy::default(),
        Err(error) => {
            return Err(format!(
                "读用户连接扩展策略失败（{}）：{error}（不覆盖读不懂的文件）",
                path.display()
            ));
        }
    };
    policy.auto_load = auto_load;
    rds_store::duckdb_policy::save_connection(&path, &policy).map_err(|error| {
        format!(
            "写用户连接扩展策略失败（{}）：{error}",
            path.display()
        )
    })?;
    Ok(ConnectionPolicyView::from_policy(&policy, true))
}

#[cfg(test)]
mod tests {
    use super::{load_connection_policy, set_connection_auto_load};
    use rds_store::duckdb_policy::ConnectionExtensionsPolicy;

    fn temp_project(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rds-conn-policy-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("建临时项目");
        dir
    }

    #[test]
    fn missing_file_reads_as_defaults_without_writing() {
        let dir = temp_project("default");
        let view = load_connection_policy(&dir).expect("读默认");
        assert!(!view.declared, "文件不存在时不该声称已表态");
        assert!(!view.auto_load, "默认不自动装：项目目录里的字节可能是他人带进来的");
        assert!(view.allow.is_empty() && view.registered == 0);

        let policy_path = paths::ProjectPaths::new(&dir).connection_extensions_policy();
        assert!(!policy_path.exists(), "只读不该顺手落盘");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn toggling_auto_load_keeps_allow_and_fingerprints() {
        let dir = temp_project("toggle");
        let policy_path = paths::ProjectPaths::new(&dir).connection_extensions_policy();
        std::fs::create_dir_all(policy_path.parent().expect("父目录")).expect("建目录");
        // 已经登记过一个扩展：开关切换不能把它冲掉
        let mut seeded = ConnectionExtensionsPolicy::default();
        seeded.allow = vec!["json".to_string()];
        seeded.files.insert("json".to_string(), "deadbeef".to_string());
        rds_store::duckdb_policy::save_connection(&policy_path, &seeded).expect("写种子");

        let view = set_connection_auto_load(&dir, true).expect("打开开关");
        assert!(view.auto_load && view.declared);
        assert_eq!(view.allow, vec!["json".to_string()], "白名单不该被开关冲掉");
        assert_eq!(view.registered, 1, "指纹登记不该被开关冲掉");
        assert!(view.require_sha256, "指纹校验的默认值要保留");

        // 关回去：仍然保留白名单与指纹
        let back = set_connection_auto_load(&dir, false).expect("关掉开关");
        assert!(!back.auto_load);
        assert_eq!(back.allow, vec!["json".to_string()]);
        assert_eq!(back.registered, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_file_is_not_overwritten() {
        let dir = temp_project("broken");
        let policy_path = paths::ProjectPaths::new(&dir).connection_extensions_policy();
        std::fs::create_dir_all(policy_path.parent().expect("父目录")).expect("建目录");
        std::fs::write(&policy_path, "auto_load = ").expect("写坏文件");

        assert!(
            load_connection_policy(&dir).is_err(),
            "读不懂的策略要报错，不能静默当成默认值"
        );
        assert!(
            set_connection_auto_load(&dir, true).is_err(),
            "读不懂的策略不许被覆盖"
        );
        assert_eq!(
            std::fs::read_to_string(&policy_path).expect("读回"),
            "auto_load = ",
            "失败路径不该改动原文件"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}