//! 连接凭据预检：判断一条已保存的连接是不是「该有口令，但现在没有」。
//!
//! 为什么需要它：`build_connection_url` 在 `password_encrypted` 为空时**静默**拼出
//! `user@host`（见 [`crate::url::build_connection_url`]），服务器于是一句
//! `Access denied (using password: NO)` 回来——用户看到的是"连接失败: 1045"，
//! 而不是"这条连接还没有密码"。缺失的凭据是**待补的输入**，不是连接错误，
//! 所以在建连之前就要判出来。
//!
//! 本模块只做判定，不含任何 UI：拦下之后打开哪个对话框、说什么话由视图决定
//! （`database::nav_view` 走现有的「编辑连接…」入口）。

use crate::model::DataSource;

/// 不需要口令的驱动：连接串里只有路径，没有认证环节。
///
/// 与 [`crate::url::build_connection_url`] 的文件库分支同一份字典（那里直接
/// `matches!(driver, "sqlite" | "duckdb")`）；插件驱动落地后应改为读驱动目录
/// 的 `drivers.is_file`。
const FILE_DRIVERS: [&str; 2] = ["sqlite", "duckdb"];

/// 非口令认证方式：凭据由连接之外的东西提供（系统主体 / 配置档案 / 令牌 / 免密域）。
///
/// 这些方式下 `password_encrypted` 为空是**正常**的，不能当成"缺密码"。
/// 取值按 `DataSource::auth_method` 的字符串惯例（对话框写入的是小写标识）。
const NON_PASSWORD_AUTH: [&str; 6] = ["os", "os_auth", "trust", "kerberos", "iam", "none"];

/// 凭据是否齐全（判定本体）。
///
/// 与 [`missing_password_reason`] 是同一份规则，单独暴露是因为**有些调用方拿不到
/// `DataSource`**——连接对话框的「测试连接」只有表单快照（`DataSourceSaveInput`），
/// 不该为了复用一条规则去伪造一条记录。
///
/// 判定顺序（任一成立即齐全）：
/// 1. 文件型驱动（sqlite / duckdb）——没有认证环节；
/// 2. 已填密码——有凭据；
/// 3. 引用了认证配置档案（`auth_config_id`）——凭据来自档案而非本行；
/// 4. `auth_method` 是非口令认证方式。
pub fn credentials_complete(
    db_type: &str,
    has_password: bool,
    auth_config_id: Option<&str>,
    auth_method: Option<&str>,
) -> bool {
    if FILE_DRIVERS.contains(&db_type) {
        return true;
    }
    if has_password {
        return true;
    }
    if auth_config_id.is_some_and(|id| !id.trim().is_empty()) {
        return true;
    }
    if let Some(method) = auth_method {
        let method = method.trim().to_ascii_lowercase();
        if !method.is_empty() && NON_PASSWORD_AUTH.contains(&method.as_str()) {
            return true;
        }
    }
    false
}

/// 判断该连接是否缺口令。
///
/// 返回 `Some(提示文案)` 表示**不该拿空密码去连**；`None` 表示照常建连。
pub fn missing_password_reason(ds: &DataSource) -> Option<String> {
    let has_password = ds
        .password_encrypted
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty());
    if credentials_complete(
        &ds.db_type,
        has_password,
        ds.auth_config_id.as_deref(),
        ds.auth_method.as_deref(),
    ) {
        return None;
    }
    Some(format!(
        "「{}」还没有保存密码：已打开「编辑连接…」，填好密码保存后再连接",
        ds.name
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ds(db_type: &str) -> DataSource {
        DataSource {
            id: "P_conn_test".into(),
            name: "销售".into(),
            db_type: db_type.into(),
            host: Some("192.168.3.138".into()),
            port: Some(3306),
            database: Some("sales".into()),
            schema_name: None,
            username: Some("root".into()),
            password_encrypted: None,
            description: None,
            driver_id: None,
            environment_id: None,
            auth_config_id: None,
            auth_method: None,
            network_config_id: None,
            network_refs: None,
            driver_properties: None,
            advanced_options: None,
            options: None,
            tags: None,
            metadata_path: None,
            server_version: None,
            scope: crate::model::ConnectionScope::Project,
            is_active: true,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn server_driver_without_cipher_is_missing() {
        let reason = missing_password_reason(&ds("mysql")).expect("缺密码必须报出来");
        // 文案里要能看出是哪条连接（多条连接时不能只说"缺密码"）。
        assert!(reason.contains("销售"), "提示要带连接名: {reason}");
        assert!(reason.contains("编辑连接"), "提示要给出处置入口: {reason}");
    }

    #[test]
    fn stored_cipher_is_not_missing() {
        let mut d = ds("postgres");
        d.password_encrypted = Some("Y2lwaGVy".into());
        assert_eq!(missing_password_reason(&d), None);
    }

    #[test]
    fn file_drivers_need_no_password() {
        assert_eq!(missing_password_reason(&ds("sqlite")), None);
        assert_eq!(missing_password_reason(&ds("duckdb")), None);
    }

    #[test]
    fn auth_profile_and_non_password_method_pass_through() {
        let mut profile = ds("oracle");
        profile.auth_config_id = Some("auth_1".into());
        assert_eq!(missing_password_reason(&profile), None);

        let mut os_auth = ds("mssql");
        os_auth.auth_method = Some("OS_AUTH".into());
        assert_eq!(missing_password_reason(&os_auth), None);

        // 口令认证（或未标注）仍然要拦。
        let mut pwd = ds("mssql");
        pwd.auth_method = Some("password".into());
        assert!(missing_password_reason(&pwd).is_some());
    }

    #[test]
    fn parts_agree_with_source_verdict() {
        // 同一组条件，两条入口（DataSource / 表单快照）必须给出同一结论，
        // 否则「导航拦下了、测试连接却放过去」这类分叉会重新长出来。
        let d = ds("postgres");
        assert_eq!(
            missing_password_reason(&d).is_some(),
            !credentials_complete("postgres", false, None, None)
        );

        let mut with_pass = ds("postgres");
        with_pass.password_encrypted = Some("Y2lwaGVy".into());
        assert_eq!(
            missing_password_reason(&with_pass).is_some(),
            !credentials_complete("postgres", true, None, None)
        );

        assert!(credentials_complete("sqlite", false, None, None));
        assert!(credentials_complete("duckdb", false, None, None));
        assert!(credentials_complete("postgres", false, None, Some("trust")));
        assert!(credentials_complete(
            "postgres",
            false,
            Some("auth_1"),
            None
        ));
        assert!(!credentials_complete(
            "postgres",
            false,
            None,
            Some("password")
        ));
    }
}
