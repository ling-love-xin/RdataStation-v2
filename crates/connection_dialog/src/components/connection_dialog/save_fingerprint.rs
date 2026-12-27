//! 保存指纹（刀 9b）：把「要落盘的东西」压成一份可比较的规范文本。
//!
//! 用途只有一处：编辑态点「保存并退出」时，若当前指纹与**打开对话框时的基线**一致，
//! 就既不写库、也不动 `updated_at`、更不需要重连（用户只是点开看了一眼）。
//!
//! 这里唯一的硬要求是**不能漏字段**：漏一个字段意味着"用户改了它 → 指纹没变 → 判定没变 →
//! 不落盘"，那是**静默丢数据**，比多写一次严重得多。保证手段是 [`save_fingerprint`] 里的
//! **穷举解构**：`DataSourceSaveInput` 一旦加字段，这段代码直接编译失败，逼着作者补一行。
//! 配套单测 [`tests::fingerprint_covers_every_field`] 逐字段改一次、断言指纹必变。
//!
//! 口径说明：
//! - 指纹里含 `password` 明文（内存里本来就有一份在 `InputState` 里），**只用于比较**，
//!   不写日志、不落盘、不进错误信息。不用哈希是为了避免"不同输入撞成同一指纹 → 假 unchanged"。
//! - 每段都带长度前缀 + `\u{1}` 分隔，所以字段值里带分隔符也不会串位。

use super::*;

/// 一个字段的规范文本（`Debug` 对本期涉及的 `String` / `Option<_>` / 枚举是确定性的）。
fn piece<T: std::fmt::Debug>(value: &T) -> String {
    let s = format!("{value:?}");
    format!("{}:{s}", s.len())
}

/// `DataSourceSaveInput` 的规范文本。同一份输入 ⇒ 同一份文本；任何字段不同 ⇒ 文本不同。
pub(crate) fn save_fingerprint(input: &DataSourceSaveInput) -> String {
    // 穷举解构（不带 `..`）：上游给 `DataSourceSaveInput` 加字段时这里编译失败。
    let DataSourceSaveInput {
        name,
        db_type,
        url,
        username,
        password,
        scope,
        description,
        driver_id,
        environment_id,
        auth_config_id,
        auth_method,
        network_config_id,
        network_refs,
        driver_properties,
        advanced_options,
        options,
        tags,
        save_password,
        schema_name,
        metadata_path,
    } = input;
    [
        piece(name),
        piece(db_type),
        piece(url),
        piece(username),
        piece(password),
        piece(scope),
        piece(description),
        piece(driver_id),
        piece(environment_id),
        piece(auth_config_id),
        piece(auth_method),
        piece(network_config_id),
        piece(network_refs),
        piece(driver_properties),
        piece(advanced_options),
        piece(options),
        piece(tags),
        piece(save_password),
        piece(schema_name),
        piece(metadata_path),
    ]
    .join("\u{1}")
}

/// 当前指纹是否与基线一致（`None` 基线 = 还没建立 → 一律视为"有改动"，宁可多写一次）。
pub(crate) fn fingerprint_unchanged(baseline: Option<&str>, current: &str) -> bool {
    matches!(baseline, Some(b) if b == current)
}

#[cfg(test)]
mod tests {
    // `DataSourceSaveInput` / `ConnectionScope` 由 `super::*` 带进来（父模块的 `use` 对子模块可见）。
    use super::{ConnectionScope, DataSourceSaveInput, fingerprint_unchanged, save_fingerprint};

    /// 一份"每个字段都非默认"的样本：只有全字段有值，改任一字段才都能看出来。
    fn base() -> DataSourceSaveInput {
        DataSourceSaveInput {
            name: "conn-a".to_string(),
            db_type: "postgres".to_string(),
            url: "postgres://h:5432/db".to_string(),
            username: Some("u".to_string()),
            password: Some("p".to_string()),
            scope: ConnectionScope::Global,
            description: Some("d".to_string()),
            driver_id: Some("drv".to_string()),
            environment_id: Some("env".to_string()),
            auth_config_id: Some("auth".to_string()),
            auth_method: Some("password".to_string()),
            network_config_id: Some("net-old".to_string()),
            network_refs: Some(r#"[{"node_id":"n1","enabled":true}]"#.to_string()),
            driver_properties: Some(r#"{"keepalives_idle":"30"}"#.to_string()),
            advanced_options: Some(r#"{"timeouts":{"connect_ms":3000}}"#.to_string()),
            options: Some(r#"{"k":"v"}"#.to_string()),
            tags: Some(r#"["t1"]"#.to_string()),
            save_password: Some(true),
            schema_name: Some("public".to_string()),
            metadata_path: Some("/tmp/meta".to_string()),
        }
    }

    #[test]
    fn fingerprint_is_stable_for_same_input() {
        let a = base();
        let b = base();
        assert_eq!(
            save_fingerprint(&a),
            save_fingerprint(&b),
            "同内容必须同指纹"
        );
    }

    /// 逐字段改一次，指纹必须变。这条测试就是"漏字段"的拦截网：
    /// 谁把某个字段从 `save_fingerprint` 里删了，这里立刻红。
    #[test]
    fn fingerprint_covers_every_field() {
        let base_input = base();
        let base_fp = save_fingerprint(&base_input);

        let mut cases: Vec<(&str, DataSourceSaveInput)> = Vec::new();
        let mut push = |label: &'static str, f: &dyn Fn(&mut DataSourceSaveInput)| {
            let mut m = base();
            f(&mut m);
            cases.push((label, m));
        };
        push("name", &|m| m.name.push('x'));
        push("db_type", &|m| m.db_type.push('x'));
        push("url", &|m| m.url.push('x'));
        push("username", &|m| m.username = Some("u2".to_string()));
        push("password", &|m| m.password = Some("p2".to_string()));
        push("scope", &|m| m.scope = ConnectionScope::Project);
        push("description", &|m| m.description = Some("d2".to_string()));
        push("driver_id", &|m| m.driver_id = Some("drv2".to_string()));
        push("environment_id", &|m| {
            m.environment_id = Some("env2".to_string())
        });
        push("auth_config_id", &|m| {
            m.auth_config_id = Some("auth2".to_string())
        });
        push("auth_method", &|m| {
            m.auth_method = Some("ssh_key".to_string())
        });
        push("network_config_id", &|m| m.network_config_id = None);
        push("network_refs", &|m| m.network_refs = None);
        push("driver_properties", &|m| {
            m.driver_properties = Some("{}".to_string())
        });
        push("advanced_options", &|m| m.advanced_options = None);
        push("options", &|m| m.options = None);
        push("tags", &|m| m.tags = None);
        push("save_password", &|m| m.save_password = Some(false));
        push("schema_name", &|m| m.schema_name = None);
        push("metadata_path", &|m| m.metadata_path = None);

        // 20 个字段各一条：条数也跟着涨，加字段忘补用例时这条会先失败。
        assert_eq!(cases.len(), 20, "字段数与用例数必须同步");
        for (label, mutated) in cases {
            assert_ne!(
                save_fingerprint(&mutated),
                base_fp,
                "改 `{label}` 后指纹没变 → 该字段没进指纹（会导致改了却不落盘）"
            );
        }
    }

    #[test]
    fn blank_vs_none_are_different() {
        // `Some("")` 与 `None` 落库后确实不同（前者写空串、后者写 NULL），指纹必须能区分。
        let mut a = base();
        a.description = Some(String::new());
        let mut b = base();
        b.description = None;
        assert_ne!(save_fingerprint(&a), save_fingerprint(&b));
    }

    #[test]
    fn baseline_absent_or_different_counts_as_changed() {
        assert!(fingerprint_unchanged(Some("abc"), "abc"));
        assert!(!fingerprint_unchanged(None, "abc"), "没基线时宁可多写一次");
        assert!(!fingerprint_unchanged(Some("abc"), "abd"));
    }
}
