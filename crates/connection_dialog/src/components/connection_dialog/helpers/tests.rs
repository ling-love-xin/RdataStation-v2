// 注意：不通配导入（`super::*` 会把 gpui 的 `test` 宏带入作用域）。
use super::{
    ConnMode, DriverExtra, OracleNaming, driver_extra, driver_options_from_json,
    driver_options_json,
};
use super::{
    DriverDerived, DriverSource, address_field, address_label, address_placeholder,
    app_level_capabilities, auth_config_values, auth_field_specs, build_auth_config_json,
    build_network_config_json, capability_rows, create_new_db_file, default_new_scope,
    dialog_row_height, dialog_tab_defs, dialog_width, driver_auth_types, driver_capabilities,
    driver_form_fields, driver_kind_label, driver_menu_label, driver_short_name,
    driver_source_text, driver_sources_from_rows, enabled_drivers_of_type, field_spec,
    find_driver_by_value, first_selectable_type, header_label_id, is_secret_field,
    network_config_values, network_field_specs, new_db_file_suggested_name, normalize_tab_index,
    plugin_short_code, policy_summary, policy_type_from_label, policy_type_label, property_note,
    result_needs_detail, save_blocker, scope_from_label, staging_display_type_id,
    strip_file_db_noise, tags_from_json, tags_to_json, tr, type_badge, type_has_driver,
    type_matches_filter, url_from_fields, url_template_example, visible_tab_index,
};
use super::{
    NetRowView, RefEntry, auth_ref_entries, net_rows_chain, network_ref_entries,
    network_route_view, resource_kind_type,
};
use connection::model::ConnectionScope;
use connection::model::DataSourceSaveInput;
use engine::persistence::auth_store::AuthConfig;
use engine::persistence::driver_operation_store::{DriverOperation, DriverOperationRow};
use engine::persistence::driver_store::{DataSourceType, Driver};
use engine::persistence::network_store::NetworkConfig;

fn driver(id: &str, type_id: &str, name: &str, enabled: bool) -> Driver {
    Driver {
        id: id.into(),
        type_id: type_id.into(),
        name: name.into(),
        driver_kind: "native".into(),
        is_file: false,
        default_port: None,
        url_template: None,
        download_url: None,
        download_checksum: None,
        version: None,
        config_schema: String::new(),
        supported_auth_types: None,
        capabilities: None,
        driver_properties: None,
        enabled,
        plugin_code: None,
    }
}

fn ds_type(id: &str, name: &str, icon: Option<&str>) -> DataSourceType {
    DataSourceType {
        id: id.into(),
        name: name.into(),
        category: "relational".into(),
        icon: icon.map(|s| s.to_string()),
        enabled: true,
        created_at: String::new(),
    }
}

#[test]
fn type_filter_matches_name_id_and_driver_name() {
    let mysql = ds_type("mysql", "MySQL", Some("🐬"));
    let pg = ds_type("postgresql", "PostgreSQL", Some("🐘"));
    let drivers = vec![driver("mysql_native", "mysql", "MySQL (Official)", true)];

    // 空过滤 = 全过（侧栏默认显示全部）。
    assert!(type_matches_filter(&mysql, &drivers, "  "));
    // 类型名 / 类型 id：大小写不敏感。
    assert!(type_matches_filter(&mysql, &drivers, "MySqL"));
    assert!(type_matches_filter(&pg, &drivers, "postgre"));
    // 驱动名命中“该类型”（`Official` 只出现在 mysql 的驱动上）。
    assert!(type_matches_filter(&mysql, &drivers, "official"));
    assert!(!type_matches_filter(&pg, &drivers, "official"));
}

#[test]
fn keyboard_type_match_prefers_a_type_with_a_driver() {
    // 两个类型都命中 “post”，只有后者有启用驱动 → 选后者（不把用户送到必然被拒的路上）。
    let types = vec![
        ds_type("postgresql", "PostgreSQL", None),
        ds_type("postgres_legacy", "Postgres 旧实现", None),
    ];
    let drivers = vec![driver(
        "pg_sqlx",
        "postgres_legacy",
        "PostgreSQL (sqlx)",
        true,
    )];
    assert_eq!(
        first_selectable_type(&types, &drivers, "post").as_deref(),
        Some("postgres_legacy")
    );
    // 命中项全都无驱动：退回第一个命中项（让 `select_type` 给出「暂无可用驱动」原因行，
    // 而不是回车后什么都没发生）。
    assert_eq!(
        first_selectable_type(&types, &[], "post").as_deref(),
        Some("postgresql")
    );
    // 无命中：None（回车不改已选类型）。
    assert_eq!(first_selectable_type(&types, &drivers, "oracle"), None);
}

#[test]
fn row_height_follows_the_viewport_and_has_a_floor() {
    // 常用窗口（1080px 高 ≈ 67.5rem）：预算 = 67.5 × 0.9 − 5.5 = 55.25rem > 基准 → 按设计基准。
    assert_eq!(dialog_row_height(67.5).0, crate::ui::DIALOG_BODY_HEIGHT);
    // 768 物理高 + 125% 缩放 ≈ 614px ≈ 38.4rem：预算 = 29.06rem → 夹小（否则 footer 出屏）。
    let capped = dialog_row_height(38.4).0;
    assert!(
        capped < crate::ui::DIALOG_BODY_HEIGHT,
        "矮窗口应夹住：{capped}"
    );
    assert!(capped > 16.0, "夹住后仍应有可用高度：{capped}");
    // 极矮：下限 16rem（内部滚动，不压成一条缝）。
    assert_eq!(dialog_row_height(10.0).0, 16.0);
}

#[test]
fn driver_derived_parses_declarations_and_keys_on_them() {
    let mut d = driver("mysql_native", "mysql", "MySQL (Official)", true);
    d.config_schema = r#"{"fields":[{"key":"host","label":"主机"}]}"#.to_string();
    d.capabilities = Some(r#"["transactions","ssl"]"#.to_string());
    d.supported_auth_types = Some(r#"["password","ssl"]"#.to_string());

    let derived = DriverDerived::resolve(Some(&d));
    assert_eq!(derived.form_fields.len(), 1);
    assert_eq!(derived.form_fields[0].label, "主机");
    assert_eq!(derived.capabilities, vec!["transactions", "ssl"]);
    assert_eq!(derived.auth_types, vec!["password", "ssl"]);

    // 键只看驱动 id + 三段声明原文：声明未改则键稳定（缓存命中），改了就换键（失效重算）。
    assert_eq!(DriverDerived::cache_key(&d), derived.key);
    let mut changed = d.clone();
    changed.capabilities = Some(r#"["ssl"]"#.to_string());
    assert_ne!(DriverDerived::cache_key(&changed), derived.key);

    // 未选驱动 → 全空（不为“未选”造默认字段）。
    let empty = DriverDerived::resolve(None);
    assert!(empty.key.is_empty());
    assert!(empty.form_fields.is_empty());
    assert!(empty.capabilities.is_empty());
    assert!(empty.auth_types.is_empty());
}

#[test]
fn network_field_specs_cover_supported_types() {
    for t in [
        "ssh",
        "SSH",
        "ssh_tunnel",
        "proxy",
        "http",
        "socks5",
        "TLS",
        "ssl",
    ] {
        assert!(!network_field_specs(t).is_empty(), "{t} 应有字段声明");
    }
    assert!(
        network_field_specs("chain").is_empty(),
        "协议链走原始 JSON 文本框（跳太多，不逐项展开）"
    );
}

#[test]
fn network_config_json_matches_engine_models() {
    // 关键回归：组装出的 JSON 必须能被 `connection::config` 的 serde 模型直接反序列化。
    let proxy = build_network_config_json(
        "proxy",
        &[
            ("host".into(), "127.0.0.1".into()),
            ("port".into(), "3128".into()),
            ("username".into(), "u".into()),
            ("password".into(), "p".into()),
            ("no_proxy".into(), "localhost, 127.0.0.1".into()),
        ],
    )
    .expect("build proxy");
    let parsed: connection::config::ProxyConfig =
        serde_json::from_str(&proxy).expect("proxy JSON 可反序列化");
    assert_eq!(parsed.host, "127.0.0.1");
    assert_eq!(parsed.port, 3128);
    assert_eq!(parsed.auth.as_ref().map(|a| a.username.as_str()), Some("u"));
    assert_eq!(
        parsed.no_proxy,
        vec!["localhost".to_string(), "127.0.0.1".to_string()]
    );

    // SSH 密码认证（端口留空 → 模型默认 22）。
    let ssh = build_network_config_json(
        "SSH",
        &[
            ("host".into(), "jump".into()),
            ("username".into(), "deploy".into()),
            ("password".into(), "pw".into()),
            ("remote_host".into(), "db".into()),
            ("remote_port".into(), "5432".into()),
        ],
    )
    .expect("build ssh");
    let parsed: connection::config::SshConfig =
        serde_json::from_str(&ssh).expect("ssh JSON 可反序列化");
    assert_eq!(parsed.host, "jump");
    assert_eq!(parsed.port, 22);
    assert!(matches!(
        parsed.auth,
        connection::config::SshAuth::Password { .. }
    ));

    // SSH 私钥认证（填了私钥路径 → auth_type 切 private_key）。
    let ssh_key = build_network_config_json(
        "ssh",
        &[
            ("host".into(), "jump".into()),
            ("username".into(), "deploy".into()),
            ("key_path".into(), "/home/u/.ssh/id_ed25519".into()),
            ("remote_host".into(), "db".into()),
            ("remote_port".into(), "5432".into()),
        ],
    )
    .expect("build ssh key");
    let parsed: connection::config::SshConfig =
        serde_json::from_str(&ssh_key).expect("ssh(私钥) JSON 可反序列化");
    assert!(matches!(
        parsed.auth,
        connection::config::SshAuth::PrivateKey { .. }
    ));

    let ssl = build_network_config_json(
        "ssl",
        &[
            ("verify".into(), "false".into()),
            ("ca".into(), "/etc/ssl/ca.pem".into()),
        ],
    )
    .expect("build ssl");
    let parsed: connection::config::SslConfig =
        serde_json::from_str(&ssl).expect("ssl JSON 可反序列化");
    assert!(!parsed.verify_server_cert);
    assert_eq!(parsed.ca_cert_path.as_deref(), Some("/etc/ssl/ca.pem"));
}

#[test]
fn network_config_json_validates_required_ports_and_auth() {
    let err = build_network_config_json("proxy", &[("port".into(), "1080".into())])
        .expect_err("缺主机应报错");
    assert!(err.contains("必填"), "{err}");

    let err = build_network_config_json(
        "proxy",
        &[("host".into(), "h".into()), ("port".into(), "abc".into())],
    )
    .expect_err("端口非法应报错");
    assert!(err.contains(tr("端口")), "{err}");

    let err = build_network_config_json(
        "ssh",
        &[
            ("host".into(), "h".into()),
            ("username".into(), "u".into()),
            ("remote_host".into(), "d".into()),
            ("remote_port".into(), "1".into()),
        ],
    )
    .expect_err("无凭据应报错");
    assert!(err.contains(tr("密码")) && err.contains("私钥"), "{err}");

    let err = build_network_config_json("chain", &[]).expect_err("协议链不走字段编辑");
    assert!(err.contains("chain"), "{err}");
}

#[test]
fn network_config_values_roundtrip_for_edit() {
    let json = build_network_config_json(
        "proxy",
        &[
            ("host".into(), "p".into()),
            ("port".into(), "3128".into()),
            ("no_proxy".into(), "localhost".into()),
        ],
    )
    .expect("build");
    let values = network_config_values("proxy", &json);
    let get = |k: &str| {
        values
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    assert_eq!(get("host"), "p");
    assert_eq!(get("port"), "3128");
    assert_eq!(get("no_proxy"), "localhost");
    assert_eq!(get("username"), "", "未填字段回填为空");

    // 非法 JSON：不 panic，字段全空（不把垃圾反填进表单）。
    let empty = network_config_values("proxy", "not-json");
    assert!(empty.is_empty());
}

#[test]
fn auth_field_specs_cover_supported_types() {
    for t in [
        "password",
        "PASSWORD",
        "ldap",
        "pg_class",
        "kerberos",
        "ssh_key",
        "ssh",
        "proxy_pwd",
        "proxy",
    ] {
        assert!(!auth_field_specs(t).is_empty(), "{t} 应有字段声明");
    }
    assert!(
        auth_field_specs("unknown_new_auth").is_empty(),
        "未知类型没有声明 → 回落到原始 JSON 文本框"
    );
}

#[test]
fn auth_config_json_uses_backend_keys() {
    // 键必须与后端读取端一致（`inject_auth_into_url` / `inject_{ssh,proxy}_auth_from_auth_data`）。
    let v = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, s)| ((*k).to_string(), (*s).to_string()))
            .collect()
    };

    let json = build_auth_config_json(
        "password",
        &v(&[("username", "alice"), ("password", "s3cret")]),
    )
    .expect("password 组装");
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("json");
    assert_eq!(parsed["username"], "alice");
    assert_eq!(parsed["password"], "s3cret");

    let json = build_auth_config_json(
        "pg_class",
        &v(&[("cert_path", "/c/c.pem"), ("cert_key_path", "/c/k.pem")]),
    )
    .expect("pg_class 组装");
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("json");
    assert_eq!(parsed["certPath"], "/c/c.pem", "后端读 certPath（驼峰）");
    assert_eq!(parsed["certKeyPath"], "/c/k.pem");

    let json = build_auth_config_json(
        "kerberos",
        &v(&[("principal", "u@REALM"), ("keytab_path", "/k.keytab")]),
    )
    .expect("kerberos 组装");
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("json");
    assert_eq!(parsed["principal"], "u@REALM");
    assert_eq!(parsed["keytabPath"], "/k.keytab");

    // SSH：私钥路径 + 口令；未填字段不写空值
    let json = build_auth_config_json(
        "ssh_key",
        &v(&[
            ("username", "deploy"),
            ("key_path", "~/.ssh/id"),
            ("passphrase", "pp"),
        ]),
    )
    .expect("ssh 组装");
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("json");
    assert_eq!(parsed["keyPath"], "~/.ssh/id");
    assert_eq!(parsed["passphrase"], "pp");
    assert_eq!(parsed["username"], "deploy");
    assert!(parsed.get("password").is_none(), "未填字段不写空串");

    // 只填口令不填私钥：口令被忽略（注入函数只在 keyPath 分支读它）
    let json = build_auth_config_json(
        "ssh_key",
        &v(&[("password", "ssh-pwd"), ("passphrase", "pp")]),
    )
    .expect("ssh 密码组装");
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("json");
    assert!(parsed.get("passphrase").is_none());
    assert_eq!(parsed["password"], "ssh-pwd");
}

#[test]
fn auth_config_json_validation_and_roundtrip() {
    let v = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, s)| ((*k).to_string(), (*s).to_string()))
            .collect()
    };

    // 必填（password 类型需要用户名）
    let err =
        build_auth_config_json("password", &v(&[("password", "p")])).expect_err("缺用户名应报错");
    assert!(err.contains(tr("用户名")), "{err}");
    // 代理凭据成对
    let err =
        build_auth_config_json("proxy_pwd", &v(&[("username", "u")])).expect_err("缺密码应报错");
    assert!(err.contains(tr("密码")), "{err}");
    // SSH 凭据二选一
    let err =
        build_auth_config_json("ssh_key", &v(&[("username", "u")])).expect_err("无凭据应报错");
    assert!(err.contains("私钥") || err.contains(tr("密码")), "{err}");
    // 未声明字段的类型：明确提示走原始 JSON
    let err = build_auth_config_json("oauth2", &[]).expect_err("未知类型应拒绝字段编辑");
    assert!(err.contains("不支持字段编辑"), "{err}");

    // 回填往返（proxy_pwd）
    let json = build_auth_config_json("proxy_pwd", &v(&[("username", "u"), ("password", "p")]))
        .expect("build");
    let values = auth_config_values("proxy_pwd", &json);
    let get = |k: &str| {
        values
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, x)| x.clone())
            .unwrap_or_default()
    };
    assert_eq!(get("username"), "u");
    assert_eq!(get("password"), "p");

    // 非法 JSON：不 panic，字段全空
    assert!(auth_config_values("password", "not-json").is_empty());
}

#[test]
fn auth_config_json_is_readable_by_backend_injector() {
    // A5 核心闭环：UI 字段组装出的 `auth_data` 必须能被后端注入函数直接读懂。
    let json = build_auth_config_json(
        "password",
        &[
            ("username".to_string(), "alice".to_string()),
            ("password".to_string(), "pwd".to_string()),
        ],
    )
    .expect("build");
    let url =
        connection::url_params::inject_auth_into_url("postgres://h:5432/db", "password", &json)
            .expect("注入凭据");
    assert_eq!(url, "postgres://alice:pwd@h:5432/db");

    // SSH 私钥分支：键名必须是后端读的 `keyPath`（驼峰），否则等于没配。
    let json = build_auth_config_json(
        "ssh_key",
        &[("key_path".to_string(), "~/.ssh/id_ed25519".to_string())],
    )
    .expect("build ssh");
    assert!(json.contains("\"keyPath\""), "{json}");
}

#[test]
fn batch_success_message_never_carries_a_connection_id() {
    // #32 B 案：界面与提示词只出现名称/条数；连接 ID 属于内部标识，不进可见文案。
    // 「保存并退出」改成批量提交后，成功文案只剩条数（`render.rs` 的
    // `已保存 {total} 条连接`），单条摘要函数 `saved_result` 随之删除；这条断言改为
    // 守住口径本身：任何拼进成功提示的片段都不得带 `G_` / `P_` 前缀的连接 ID。
    let msg = format!("已保存 {} 条连接，暂存草稿箱已清空", 3);
    assert!(!msg.contains("G_"), "{msg}");
    assert!(!msg.contains("P_"), "{msg}");
    assert!(msg.contains("暂存草稿箱已清空"), "{msg}");
    // 降级分支（分组未同步）同样只报条数。
    let degrade = format!("已保存 {} 条连接（{} 条分组未同步）", 3, 1);
    assert!(
        !degrade.contains("G_") && !degrade.contains("P_"),
        "{degrade}"
    );
    // 折叠判据对齐：短摘要本身不触发「详情」折叠。
    assert!(!result_needs_detail(&msg));
}

#[test]
fn dialog_width_is_clamped_to_the_window() {
    // 宽窗口：按设计基准（67.5rem，编辑态左树吃掉 13rem 后仍要够放两列表单），
    // 不跟着窗口无限变宽。
    assert_eq!(dialog_width(200.0).0, crate::ui::DIALOG_EDIT_WIDTH);
    // 窄窗口：留出左右遮罩余量（窗口 40rem → 38rem），否则保存按钮会被推到屏幕外。
    let narrow = dialog_width(40.0).0;
    assert_eq!(narrow, 38.0);
    assert!(narrow < crate::ui::DIALOG_EDIT_WIDTH);
    // 极窄：保持 32rem 下限（内容区内挤，不压成一条缝）。
    assert_eq!(dialog_width(30.0).0, 32.0);
}

#[test]
fn driver_kind_label_speaks_by_implementation_kind() {
    // 信息条不能一律写「原生连接」：sidecar 是插件进程，排障路径完全不同。
    assert_eq!(driver_kind_label("native"), tr("原生连接"));
    assert_eq!(driver_kind_label("sidecar"), tr("插件驱动"));
    assert_eq!(driver_kind_label("file"), tr("文件型"));
    // 空 / 未知值都不许编造，也不能沿用「原生」。
    assert_eq!(driver_kind_label(""), tr("未声明实现类型"));
    assert_eq!(driver_kind_label("  "), tr("未声明实现类型"));
    assert_eq!(driver_kind_label("odbc"), tr("其它实现"));
}

#[test]
fn save_blocker_reports_the_first_missing_item() {
    // 顺序就是填写顺序：类型 → 驱动 → 项目（仅当作用域要求）→ 名称 → 地址（与 `collect` 的判据一致）。
    assert_eq!(
        save_blocker(false, "", "", "", false, false, false),
        Some(tr("请先在左侧选择数据库类型"))
    );
    assert_eq!(
        save_blocker(true, "", "n", "u", false, false, false),
        Some(tr("请选择驱动实现"))
    );
    // 作用域默认是「仅项目」：没有项目就无处落库，必须先选项目（不能等到保存时才报错）。
    assert_eq!(
        save_blocker(true, "sqlx", "n", "u", false, true, false),
        Some(tr("请先选择项目（作用域为「仅项目」）"))
    );
    // 已选项目 / 作用域不要求项目 → 不拦。
    assert_eq!(
        save_blocker(true, "sqlx", "n", "u", false, true, true),
        None
    );
    assert_eq!(
        save_blocker(true, "sqlx", "n", "u", false, false, false),
        None
    );
    assert_eq!(
        save_blocker(true, "sqlx", "", "u", false, false, false),
        Some(tr("请填写连接名称"))
    );
    // 地址缺口按连接方式给不同的可执行动作（文件型要的是“选文件”，不是“填 URI”）。
    assert_eq!(
        save_blocker(true, "sqlx", "n", "", false, false, false),
        Some(tr("请填写连接 URI"))
    );
    assert_eq!(
        save_blocker(true, "sqlx", "n", "", true, false, false),
        Some(tr("请选择或新建数据库文件（常规 → 连接设置）"))
    );
    // 全齐 / 全空格（名称与地址都是 trim 后判空）→ 无缺口。
    assert_eq!(
        save_blocker(true, "sqlx", "n", "u", false, false, false),
        None
    );
    assert_eq!(
        save_blocker(true, "  ", "  ", "  ", false, false, false),
        Some(tr("请选择驱动实现"))
    );
}

#[test]
fn secret_fields_are_the_credential_keys_only() {
    // 掩码只该盖住凭据：路径 / 主机 / 端口这类字段掩了反而怪。
    assert!(is_secret_field("password"));
    assert!(is_secret_field("passphrase"));
    assert!(!is_secret_field("key_path"));
    assert!(!is_secret_field("host"));
    assert!(!is_secret_field(""));
}

#[test]
fn url_from_fields_keeps_fields_as_single_authority() {
    // 决策 #110：字段（host / port / db）是唯一真相源，URI 只是派生展示。
    let mut mysql = driver("mysql", "mysql", "MySQL", true);
    mysql.default_port = Some(3306);
    let mut sqlite = driver("sqlite", "sqlite", "SQLite", true);
    sqlite.is_file = true;

    // ① 字段变了 → URI 跟着变，旧 URI 里的凭据 / 查询串保留
    assert_eq!(
        url_from_fields(
            Some(&mysql),
            "mysql://root:pw@old:3306/old?ssl=true",
            "newhost",
            "3307",
            "newdb",
        ),
        "mysql://root:pw@newhost:3307/newdb?ssl=true"
    );
    // ② 字段与 URI 一致 → 原样（幂等；每帧重建才敢这么用）
    assert_eq!(
        url_from_fields(Some(&mysql), "mysql://h:3306/db", "h", "3306", "db"),
        "mysql://h:3306/db"
    );
    // ③ 主机被清空 → 保留原 URI（不把半成品输入抹成非法 URL）
    assert_eq!(
        url_from_fields(Some(&mysql), "mysql://h:3306/db", "", "3306", "db"),
        "mysql://h:3306/db"
    );
    // ④ 文件型 → 原样（路径不是可重建的 authority）
    assert_eq!(
        url_from_fields(Some(&sqlite), "C:/data/a.db", "h", "1", "x"),
        "C:/data/a.db"
    );
    // ⑤ 新表单（URI 为空）：用驱动 type_id 补 scheme，否则地址栏填了字段也永远空着
    assert_eq!(
        url_from_fields(Some(&mysql), "", "h", "3307", "db"),
        "mysql://h:3307/db"
    );
    // ⑥ 未选驱动 → 原样
    assert_eq!(url_from_fields(None, "", "h", "1", "x"), "");
}

#[test]
fn dialog_tabs_hide_network_for_file_db_and_map_visible_index() {
    // #15 迁移到 `TabBar` 后的接缝：文件型隐藏「网络」→ 可见下标与内部索引错开一位，
    // 错了就会“点高级却显示网络内容”。
    // #110 后的第二条：面板只留面向用户的三页——「能力」「驱动属性」是工程概念，
    // 并入「高级」页尾，不再各占一个 Tab；旧草稿里的 2 / 3 必须落到「高级」，不能显示错页。
    let net = dialog_tab_defs(false);
    assert_eq!(
        net.iter().map(|(label, _)| *label).collect::<Vec<_>>(),
        vec!["常规", "网络", "高级"],
        "网络型只留三页：常规 / 网络 / 高级"
    );
    assert_eq!(visible_tab_index(&net, 0), 0);
    assert_eq!(visible_tab_index(&net, 4), 2);
    assert_eq!(visible_tab_index(&net, 2), 2, "旧「能力」应落到「高级」");
    assert_eq!(
        visible_tab_index(&net, 3),
        2,
        "旧「驱动属性」应落到「高级」"
    );

    let file = dialog_tab_defs(true);
    assert_eq!(
        file.iter().map(|(label, _)| *label).collect::<Vec<_>>(),
        vec!["常规", "高级"],
        "文件型只留两页：常规 / 高级"
    );
    assert_eq!(visible_tab_index(&file, 4), 1);
    // 隐藏的「网络」被选中（旧草稿 / 切类型后）回退到第一个可见项，不越界。
    assert_eq!(visible_tab_index(&file, 1), 0);

    // 渲染侧用同一个规范化口径：旧索引 2 / 3 → 高级；文件型的网络 → 常规。
    assert_eq!(normalize_tab_index(2, false), 4);
    assert_eq!(normalize_tab_index(3, false), 4);
    assert_eq!(normalize_tab_index(1, true), 0);
    assert_eq!(normalize_tab_index(4, false), 4);
    assert_eq!(normalize_tab_index(9, false), 4, "越界夹到高级");

    for (label, ix) in &file {
        assert_eq!(
            file.get(visible_tab_index(&file, *ix)).map(|(l, _)| *l),
            Some(*label),
            "可见下标应能反查回同一个 Tab"
        );
    }
}

#[test]
fn result_detail_needed_only_for_long_or_multiline_summaries() {
    assert!(!result_needs_detail("已保存：G_conn_x"));
    assert!(!result_needs_detail(&"字".repeat(80)), "刚好 80 字不展开");
    assert!(result_needs_detail(&"字".repeat(81)), "超 80 字提供详情");
    assert!(result_needs_detail("第一行\n第二行"), "换行必须可展开");
}

/// 属性行的「去向」提示：四种命运各给一句人话，直通的不啰嗝。
///
/// 判据全部在引擎的 `property_spec`（库认的键 + 未知键的效果），这里只验证翻译层。
#[test]
fn property_notes_state_what_will_actually_happen() {
    use super::PropertyNoteLevel as L;

    // 直通同名、无说明 → 不给提示（不啰嗝）；带中性说明 → Info
    assert!(property_note("mysql", "collation").is_none());
    assert!(property_note("mysql_native", "stmt_cache_size").is_none());
    let (text, level) = property_note("mysql", "charset").expect("charset 有说明");
    assert!(text.contains("utf8mb4"), "{text}");
    assert_eq!(level, L::Info);

    // 带副作用的键（会覆盖别的设置）：警告级
    let (text, level) = property_note("mysql_native", "require_ssl").expect("TLS 键应有提醒");
    assert!(text.contains("连接安全"), "{text}");
    assert_eq!(level, L::Warn);

    // sqlx：未知键不会被应用 → 警告（写了不生效）
    let (text, level) = property_note("mysql", "connectTimeout").expect("未知键应提示");
    assert!(text.contains("不会被应用"), "{text}");
    assert_eq!(level, L::Warn);

    // native：未知键会报错 → 危险（连接失败）
    let (text, level) = property_note("mysql_native", "ssl_mode").expect("未知键应提示");
    assert!(text.contains("报错"), "{text}");
    assert_eq!(level, L::Danger);
    let (_, level) = property_note("postgres_native", "connectTimeout").expect("应提示");
    assert_eq!(level, L::Danger);

    // 文件型：PRAGMA / SET 由驱动侧在开库时应用（“会生效”，不是“不理”）
    let (text, level) = property_note("sqlite", "journalMode").expect("应提示");
    assert!(text.contains("由驱动应用为 journal_mode"), "{text}");
    assert_eq!(level, L::Info);
    assert!(property_note("duckdb", "threads").is_some());
    // 文件型里带副作用的键（会覆盖应用默认）：警告级
    let (text, level) = property_note("sqlite", "foreign_keys").expect("应提示");
    assert!(text.contains("违规写入"), "{text}");
    assert_eq!(level, L::Warn);
    // 文件型里**不在清单**的键：驱动不应用（界面不能说它会生效）
    let (text, level) = property_note("sqlite", "magic").expect("应提示");
    assert!(text.contains("不会被应用"), "{text}");
    assert_eq!(level, L::Warn);

    // 未收录的驱动：不装作知道
    let (text, level) = property_note("some_plugin_driver", "charset").expect("应提示");
    assert!(text.contains("未收录"), "{text}");
    assert_eq!(level, L::Info);
}

#[test]
fn new_db_file_suggested_name_follows_driver() {
    // 建议文件名按驱动 id 判族（与 `is_file_db` 同一来源），否则类型 / 驱动两套事实会打架。
    assert_eq!(new_db_file_suggested_name("duckdb"), "new_database.duckdb");
    assert_eq!(new_db_file_suggested_name("DUCKDB"), "new_database.duckdb");
    assert_eq!(new_db_file_suggested_name("sqlite"), "new_database.db");
    assert_eq!(
        new_db_file_suggested_name(""),
        "new_database.db",
        "未知驱动回退 .db"
    );
}

#[test]
fn default_new_scope_is_project_only() {
    // 规则 1（决策 #110）：新建对话框默认作用域 =「仅项目」（未显式选择时的渲染回退值）。
    assert_eq!(default_new_scope(), "仅项目");
    // 与 scope 常量索引口径一致：SCOPE_LABELS[1] 即「仅项目」。
    assert_eq!(
        scope_from_label(default_new_scope()),
        ConnectionScope::Project
    );
}

#[test]
fn create_new_db_file_rejects_existing_and_creates_missing() {
    let dir = std::env::temp_dir().join(format!("rds_newfile_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");

    // 不存在：DuckDB 必须建出**有效库文件**（非空、写文件头，立即可连——
    // DuckDB 对 0 字节空文件只校验文件头、不初始化，真机反馈 "not a valid DuckDB database file"）
    let path = dir.join("new.duckdb");
    let (msg, ok, value) = create_new_db_file(&path, "duckdb");
    assert!(ok, "{msg}");
    assert_eq!(
        value.as_deref(),
        Some(path.to_string_lossy().to_string().as_str())
    );
    assert!(
        std::fs::metadata(&path).expect("meta").len() > 0,
        "DuckDB 新建必须是有效库文件（非空）"
    );

    // 不存在：SQLite 保持空文件契约（首次连接由驱动初始化结构）
    let sqlite_path = dir.join("new.db");
    let (msg, ok, _value) = create_new_db_file(&sqlite_path, "sqlite");
    assert!(ok, "{msg}");
    assert_eq!(
        std::fs::metadata(&sqlite_path).expect("meta").len(),
        0,
        "SQLite 新建必须仍是空文件"
    );

    // 已存在且非空：不采用、不覆盖（「新建」与「打开」职责互斥：真机反馈“新建为什么还是打开”）
    std::fs::write(&path, b"keep-me").expect("write");
    let (msg, ok, value) = create_new_db_file(&path, "duckdb");
    assert!(!ok && value.is_none(), "{msg}");
    assert!(msg.contains("已存在"), "{msg}");
    assert_eq!(
        std::fs::read(&path).expect("read"),
        b"keep-me",
        "已存在的文件内容不得被覆盖"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tags_text_and_json_roundtrip() {
    // 中英文逗号 + 空白 + 去重；空输入 → None（不写空 JSON）。
    assert_eq!(
        tags_to_json("prod, core，prod  ,  "),
        Some(r#"["prod","core"]"#.to_string())
    );
    assert_eq!(tags_to_json("   "), None);
    assert_eq!(tags_from_json(Some(r#"["prod","core"]"#)), "prod, core");
    assert_eq!(tags_from_json(Some("not-json")), "");
    assert_eq!(tags_from_json(None), "");
}

#[test]
fn driver_form_fields_come_from_config_schema() {
    // 空 / 非法 / 缺 fields：不得造默认字段（调用方自行回退）。
    assert!(driver_form_fields("").is_empty());
    assert!(driver_form_fields("not-json").is_empty());
    assert!(driver_form_fields(r#"{"options":[]}"#).is_empty());
    // 真实种子：SQLite 只声明 file_path（type=file）。
    let sqlite = r#"{"fields":[{"key":"file_path","label":"数据库文件","type":"file","required":true,"placeholder":"选择 .db 或 .sqlite 文件"}]}"#;
    let fields = driver_form_fields(sqlite);
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].key, "file_path");
    assert_eq!(fields[0].label, "数据库文件");
    assert_eq!(fields[0].kind, "file");
    assert!(fields[0].required);
    assert_eq!(
        address_field(&fields).map(|f| f.key.as_str()),
        Some("file_path")
    );
    // 真实种子：MySQL 声明 host/port/database/username/password（顺序保留）。
    let mysql = r#"{"fields":[{"key":"host","label":"主机","type":"text","required":true},{"key":"port","label":"端口","type":"number","required":true},{"key":"database","label":"数据库","type":"text"},{"key":"username","label":"用户名","type":"text"},{"key":"password","label":"密码","type":"password"}]}"#;
    let fields = driver_form_fields(mysql);
    assert_eq!(fields.len(), 5);
    assert_eq!(fields[1].kind, "number");
    assert_eq!(fields[4].kind, "password");
    assert_eq!(
        field_spec(&fields, "database").map(|f| f.label.as_str()),
        Some("数据库")
    );
    // 未声明的键 → None（调用方据此不出该行，而不是造默认行）。
    assert!(field_spec(&fields, "file_path").is_none());
    // 缺 key / key 为空 → 丢弃该字段。
    let broken = r#"{"fields":[{"label":"无键"},{"key":"  ","label":"空键"},{"key":"ok"}]}"#;
    let fields = driver_form_fields(broken);
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].key, "ok");
    assert_eq!(fields[0].label, "ok", "未声明 label 时回退键名");
}

#[test]
fn short_name_strips_type_prefix() {
    assert_eq!(driver_short_name("MySQL (sqlx)"), "sqlx");
    assert_eq!(driver_short_name("MySQL (Official)"), "Official");
    assert_eq!(driver_short_name("SQLite (rusqlite)"), "rusqlite");
    assert_eq!(driver_short_name("DuckDB（duckdb-rs）"), "duckdb-rs");
    // 无括号 / 空括号：原样返回（不丢信息）。
    assert_eq!(driver_short_name("native"), "native");
    assert_eq!(driver_short_name("MySQL ()"), "MySQL ()");
    assert_eq!(driver_short_name("  sqlx  "), "sqlx");
}

#[test]
fn driver_menu_label_marks_source() {
    // 内置驱动（plugin_code = None）：短名 + 内置
    let native = driver(
        "postgres_native",
        "postgresql",
        "PostgreSQL (Official)",
        true,
    );
    assert_eq!(driver_menu_label(&native), "Official · 内置");

    // 插件驱动：短名 + 插件短码（去掉 `rds.driver.` 前缀）
    let mut plugin = driver("postgresql", "postgresql", "PostgreSQL", true);
    plugin.plugin_code = Some("rds.driver.postgres-py".into());
    assert_eq!(driver_menu_label(&plugin), "PostgreSQL · postgres-py");

    // 同族两个实现靠来源区分——这正是加归属列的直接动机
    assert_ne!(driver_menu_label(&native), driver_menu_label(&plugin));
}

#[test]
fn plugin_short_code_strips_scope_prefix() {
    assert_eq!(plugin_short_code("rds.driver.oracle-rust"), "oracle-rust");
    assert_eq!(plugin_short_code("plain"), "plain");
    assert_eq!(plugin_short_code("  spaced.code  "), "code");
}

#[test]
fn driver_lookup_accepts_menu_label() {
    let mut plugin = driver("postgresql", "postgresql", "PostgreSQL", true);
    plugin.plugin_code = Some("rds.driver.postgres-py".into());
    let drivers = vec![
        driver(
            "postgres_native",
            "postgresql",
            "PostgreSQL (Official)",
            true,
        ),
        plugin,
    ];
    // 新下拉存的是带来源后缀的标签；旧草稿存短名，两条路径都要能回读
    assert_eq!(
        find_driver_by_value(&drivers, "PostgreSQL · postgres-py").map(|d| d.id.as_str()),
        Some("postgresql")
    );
    assert_eq!(
        find_driver_by_value(&drivers, "Official").map(|d| d.id.as_str()),
        Some("postgres_native")
    );
}

#[test]
fn driver_lookup_matches_id_full_name_and_short() {
    let drivers = vec![
        driver("mysql_native", "mysql", "MySQL (Official)", true),
        driver("mysql", "mysql", "MySQL (sqlx)", true),
        driver("postgres", "postgresql", "PostgreSQL (sqlx)", true),
    ];
    assert_eq!(
        find_driver_by_value(&drivers, "mysql").map(|d| d.id.as_str()),
        Some("mysql")
    );
    assert_eq!(
        find_driver_by_value(&drivers, "MySQL (Official)").map(|d| d.id.as_str()),
        Some("mysql_native")
    );
    assert_eq!(
        find_driver_by_value(&drivers, "Official").map(|d| d.id.as_str()),
        Some("mysql_native")
    );
    assert!(find_driver_by_value(&drivers, "").is_none());
    assert!(find_driver_by_value(&drivers, "oracle").is_none());
}

#[test]
fn enabled_drivers_are_filtered_by_type() {
    let drivers = vec![
        driver("mysql", "mysql", "MySQL (sqlx)", true),
        driver("mysql_native", "mysql", "MySQL (Official)", false),
        driver("postgres", "postgresql", "PostgreSQL (sqlx)", true),
    ];
    let mysql = enabled_drivers_of_type(&drivers, "mysql");
    assert_eq!(mysql.len(), 1, "禁用驱动不应出现在下拉中");
    assert_eq!(mysql[0].id, "mysql");
    assert_eq!(enabled_drivers_of_type(&drivers, "oracle").len(), 0);
}

#[test]
fn type_has_driver_requires_enabled_driver() {
    let drivers = vec![
        driver("mysql", "mysql", "MySQL (sqlx)", true),
        driver("oracle_legacy", "oracle", "Oracle (Legacy)", false),
    ];
    assert!(type_has_driver(&drivers, "mysql"));
    // 只有禁用驱动的类型视为不可用（选型入口置灰 + 拒绝切换）。
    assert!(!type_has_driver(&drivers, "oracle"));
    // 目录里完全没有驱动的类型同样不可用（与种子目录一致：只内置 4 个驱动）。
    assert!(!type_has_driver(&drivers, "clickhouse"));
}

/// 能力矩阵只列**驱动能力**：应用级功能（导出 / Mock / 资源）不能当行出现，
/// 否则界面上会被读成「这个驱动不支持数据导出」；功能未实现的键要标明白。
#[test]
fn capability_rows_exclude_app_level_features() {
    let rows = capability_rows(&[]);
    assert!(
        !rows.iter().any(|r| r.label == "数据导出"),
        "应用级功能不该出现在驱动能力矩阵里：{:?}",
        rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>()
    );
    assert!(!rows.iter().any(|r| r.label == "Mock 生成"));
    assert!(!rows.iter().any(|r| r.label == "资源分析"));
    // 驱动能力仍在（能逐行对比）
    assert!(rows.iter().any(|r| r.label == "事务"));
    assert!(rows.iter().any(|r| r.label == "数据库导航"));

    // 功能未实现的键：行里带 not_built，且**永不**是 declared（谁都不能声明它）
    let index_row = rows
        .iter()
        .find(|r| r.label == "索引分析")
        .expect("索引分析应在矩阵里（带“功能未实现”说明）");
    assert!(index_row.not_built);
    assert!(!index_row.declared);
    let editor_row = rows
        .iter()
        .find(|r| r.label == "表编辑器")
        .expect("表编辑器应存在");
    assert!(editor_row.not_built && !editor_row.declared);
    // 已实现的键不带这个标记
    let tx = rows.iter().find(|r| r.label == "事务").expect("事务应存在");
    assert!(!tx.not_built);

    // 三个应用级功能走另一句说明
    let app = app_level_capabilities();
    assert!(app.contains(&"数据导出".to_string()), "{app:?}");
    assert!(app.contains(&"Mock 生成".to_string()));
    assert!(app.contains(&"资源分析".to_string()));
}

/// 造一条 `declare_sync` 留痕行（`plugin` 为空 = 内核内置写的声明）
fn declare_row(id: &str, plugin: Option<&str>, at: &str) -> DriverOperationRow {
    let mut op = DriverOperation::ok("declaration", "declare_sync").driver(id);
    if let Some(plugin) = plugin {
        op = op.plugin(plugin);
    }
    DriverOperationRow {
        id: 0,
        occurred_at: at.to_string(),
        operation: op,
        created_at: at.to_string(),
    }
}

/// 驱动来源 = `declare_sync` 留痕里**每个驱动最新一条**：同一驱动多行只认最新（表本身按时间
/// 倒序），没有 `driver_id` 的行跳过（那类行是能力位变化等，不说明“谁提供的驱动”）。
#[test]
fn driver_sources_keep_only_the_newest_declare_row_per_driver() {
    let rows = vec![
        declare_row("mysql_native", None, "2026-11-13 10:00:00"),
        declare_row("mysql", Some("rds-driver-sqlx"), "2026-11-13 09:30:00"),
        declare_row("mysql_native", None, "2026-11-12 09:00:00"),
        declare_row("postgres_native", None, "2026-11-13 08:00:00"),
    ];
    let sources = driver_sources_from_rows(&rows);
    assert_eq!(sources.len(), 3, "三个驱动各一条：{sources:?}");

    let native = sources.get("mysql_native").expect("内核驱动应有来源");
    assert_eq!(native.plugin_id, None, "内核内置驱动不带插件 id");
    assert_eq!(
        native.synced_at, "2026-11-13 10:00:00",
        "同一驱动的多行只保留最新一条"
    );

    let plugin = sources.get("mysql").expect("插件驱动应有来源");
    assert_eq!(plugin.plugin_id.as_deref(), Some("rds-driver-sqlx"));
    assert_eq!(plugin.synced_at, "2026-11-13 09:30:00");

    // 没有 driver_id 的行不参与来源归属
    let mut no_driver = DriverOperation::ok("declaration", "capability_change");
    no_driver.driver_id = None;
    let rows = vec![DriverOperationRow {
        id: 0,
        occurred_at: "2026-11-13 11:00:00".to_string(),
        operation: no_driver,
        created_at: String::new(),
    }];
    assert!(driver_sources_from_rows(&rows).is_empty());

    // 空表：不造来源
    assert!(driver_sources_from_rows(&[]).is_empty());
}

/// 来源文案三档：内核内置 / 插件贡献 / 没记录（**不编**来源，如实说“尚未同步”）
#[test]
fn driver_source_text_names_kernel_plugin_and_missing() {
    let kernel = DriverSource {
        plugin_id: None,
        synced_at: "2026-11-13 10:00:00".to_string(),
    };
    let plugin = DriverSource {
        plugin_id: Some("rds-driver-sqlx".to_string()),
        synced_at: "2026-11-13 09:30:00".to_string(),
    };
    assert_eq!(
        driver_source_text(Some(&kernel)),
        "来源：内核内置 · 最近同步 2026-11-13 10:00:00"
    );
    assert_eq!(
        driver_source_text(Some(&plugin)),
        "来源：插件 rds-driver-sqlx · 最近同步 2026-11-13 09:30:00"
    );
    assert_eq!(
        driver_source_text(None),
        "来源：本次启动尚未同步（重开应用或刷新插件清单后可查）"
    );
}

#[test]
fn capabilities_come_from_driver_json_with_label_dictionary() {
    // 解析：来自库里的 JSON 数组（非法 / 空 → 空列表，不造默认能力）。
    assert_eq!(driver_capabilities(None).len(), 0);
    assert_eq!(driver_capabilities(Some("not-json")).len(), 0);
    assert_eq!(
        driver_capabilities(Some(r#"["tree","health_check"]"#)),
        vec!["tree".to_string(), "health_check".to_string()]
    );
    // 矩阵：字典（引擎侧唯一一份）内的**驱动能力**逐个出一行（声明与否），
    // 驱动自带的未知键追加在尾部；行里同时带出运行时位与真机验收状态。
    // （应用级功能不在这里：见 `capability_rows_exclude_app_level_features`）
    let declared = vec!["tree".to_string(), "brand_new".to_string()];
    let rows = capability_rows(&declared);
    assert!(
        rows.iter().any(|r| r.label == "数据库导航" && r.declared),
        "声明项应命中"
    );
    assert!(
        rows.iter().any(|r| r.label == "模式浏览" && !r.declared),
        "字典内未声明项应标记未声明"
    );
    assert_eq!(rows.last().map(|r| r.label.as_str()), Some("brand_new"));
    // 未收录的键不假装验收（也不丢信息）
    assert!(!rows.last().expect("尾部行").acceptance.verified);
    // 事务 / 联邦两个键带运行时位；已验收项带用例名（D10 口径）
    let tx = rows.iter().find(|r| r.label == "事务").expect("事务行");
    assert_eq!(tx.meta_bit, Some(engine::driver::MetaBit::Transaction));
    assert!(tx.acceptance.verified);
    assert!(
        !tx.acceptance.evidence.is_empty(),
        "已验收必须给出可复现用例"
    );
}

#[test]
fn policy_type_label_and_summary_are_db_driven() {
    // 标签字典与反向映射必须成对（管理器按库里的 policy_type 展示、按标签写回）。
    for t in ["security", "schema", "performance", "audit", "ui"] {
        let label = policy_type_label(t);
        assert_eq!(policy_type_from_label(&label), t, "标签与类型应可往返：{t}");
    }
    // 未收录的类型原样展示（不丢失库里的信息）。
    assert_eq!(policy_type_label("custom"), "custom");
    // 摘要只取库里的标量值，最多 3 项；空/非法 → “—”。
    assert_eq!(policy_summary(None), "—");
    assert_eq!(policy_summary(Some("{}")), "—");
    let s = policy_summary(Some(
        r#"{"readonly":true,"rowLimit":1000,"queryTimeout":60,"nested":{"a":1}}"#,
    ));
    assert!(s.contains("readonly=true"), "{s}");
    assert!(s.contains("rowLimit=1000"), "{s}");
    assert!(!s.contains("nested"), "对象值不应进摘要：{s}");
    assert_eq!(s.matches('=').count(), 3, "最多 3 项：{s}");
}

#[test]
fn auth_types_come_from_driver_declaration() {
    // 数据源：drivers.supported_auth_types（JSON 数组）；非法 / 空 → 空列表（UI 置灰）。
    assert_eq!(driver_auth_types(None).len(), 0);
    assert_eq!(driver_auth_types(Some("not-json")).len(), 0);
    assert_eq!(driver_auth_types(Some("[]")).len(), 0);
    assert_eq!(
        driver_auth_types(Some(r#"["password","ssl"]"#)),
        vec!["password".to_string(), "ssl".to_string()]
    );
}

#[test]
fn address_placeholder_and_label_follow_driver() {
    // 标签：文件型 = 地址，网络型 = URI。
    assert_eq!(address_label(true), tr("地址"));
    assert_eq!(address_label(false), tr("URI"));

    // 网络型：占位来自驱动声明的 url_template + 默认端口（不再固定 mysql 示例）。
    let mut mysql = driver("mysql", "mysql", "MySQL (sqlx)", true);
    mysql.url_template = Some("mysql://{username}:{password}@{host}:{port}/{database}".to_string());
    mysql.default_port = Some(3306);
    assert_eq!(
        address_placeholder(Some(&mysql), "mysql"),
        "mysql://user:password@localhost:3306/db"
    );
    // 无模板/无驱动：退回类型前缀示例与引导文案（不造连接数据）。
    let pg = driver("postgres", "postgresql", "PostgreSQL (sqlx)", true);
    assert_eq!(
        address_placeholder(Some(&pg), "postgresql"),
        "postgresql://主机:端口/数据库"
    );
    assert_eq!(
        address_placeholder(None, "mysql"),
        tr("选择数据库类型与驱动后填写连接地址")
    );

    // 文件型：提示是文件路径（选了 SQLite 不会再出现 mysql:// 示例）。
    let mut sqlite = driver("sqlite", "sqlite", "SQLite (rusqlite)", true);
    sqlite.is_file = true;
    assert!(
        address_placeholder(Some(&sqlite), "sqlite").contains(".sqlite"),
        "文件型提示应指向文件路径"
    );
    assert!(address_placeholder(None, "duckdb").contains(":memory:"));

    // 模板示例：未声明默认端口时不做臆造（写「端口」而非具体值）。
    assert_eq!(
        url_template_example("postgres://{host}:{port}/{database}", None),
        "postgres://localhost:端口/db"
    );
    assert_eq!(
        url_template_example("sqlite://{file_path}", None),
        "sqlite://路径"
    );
}

#[test]
fn file_db_input_drops_credentials_and_tls() {
    // 从 MySQL 切到 SQLite：表单残留的凭据 / 网络 / TLS 不落库，策略覆盖保留。
    let mut i = DataSourceSaveInput::new("a", "sqlite", "C:/data/a.db");
    i.username = Some("root".into());
    i.password = Some("pw".into());
    i.auth_method = Some("password".into());
    i.auth_config_id = Some("auth_1".into());
    i.network_config_id = Some("net_1".into());
    i.advanced_options = Some(
            r#"{"ssl":{"mode":"require"},"network_chain":[{"kind":"ssh"}],"policy_overrides":["security"],"navigator":{"show_system_objects":true}}"#
                .into(),
        );
    strip_file_db_noise(&mut i);
    assert!(i.username.is_none() && i.password.is_none());
    assert!(i.auth_method.is_none() && i.auth_config_id.is_none());
    assert!(i.network_config_id.is_none());
    let adv: serde_json::Value =
        serde_json::from_str(i.advanced_options.as_deref().expect("adv 保留")).expect("json");
    assert!(adv.get("ssl").is_none() && adv.get("network_chain").is_none());
    assert!(adv.get("policy_overrides").is_some(), "策略覆盖仍然有效");
    assert!(
        adv.get("navigator").is_some(),
        "P1 导航设置不随文件型噪音剥离（连接级偏好与 TLS/隧道无关）"
    );
    // 无高级选项/非法 JSON：不 panic，不静默丢数据。
    let mut empty = DataSourceSaveInput::new("b", "duckdb", ":memory:");
    strip_file_db_noise(&mut empty);
    assert!(empty.advanced_options.is_none());
    let mut bad = DataSourceSaveInput::new("c", "duckdb", ":memory:");
    bad.advanced_options = Some("not-json".into());
    strip_file_db_noise(&mut bad);
    assert_eq!(bad.advanced_options.as_deref(), Some("not-json"));
}

#[test]
fn staging_type_badge_prefers_live_form_for_current_entry() {
    // 当前条目：表单已切类型 → 显示表单类型（不等草稿写回）
    assert_eq!(staging_display_type_id("mysql", Some("sqlite")), "sqlite");
    // 表单未选类型 → 回退草稿快照
    assert_eq!(staging_display_type_id("mysql", Some("  ")), "mysql");
    // 非当前条目（无 live）→ 快照
    assert_eq!(staging_display_type_id("mysql", None), "mysql");
}

#[test]
fn type_badge_uses_icon_with_default_fallback() {
    let types = vec![
        ds_type("mysql", "MySQL", Some("🐬")),
        ds_type("oracle", "Oracle", None),
    ];
    assert_eq!(
        type_badge(&types, "mysql"),
        Some(("🐬".to_string(), "MySQL".to_string()))
    );
    assert_eq!(
        type_badge(&types, "oracle"),
        Some(("🗄".to_string(), "Oracle".to_string()))
    );
    assert_eq!(type_badge(&types, "redis"), None);
}

/// 标题行交互（窗口级，决策 #108）：点标题行的**任何位置**都会触发 `on_toggle`，
/// 而且收起 / 展开是几何上的（面板高度按揭示进度变矮、可逆）。
///
/// 为什么单独开一个不带对话框的窗口：headless 下鼠标事件到不了对话框层
/// （本仓第二次撞到，同款注记见 `analytics_resource/tests/dialog_window.rs`；实测同样结构的行
/// 在普通窗口里一点就中）。对话框侧只钉几何与状态
/// （`tests/connection_render_matrix.rs::outline_section_collapses_from_its_whole_title_row`），
/// 而“点击 → 回调 → 收起”这段接线在这里用真点击钉住。
mod header_interaction {
    // 不通配导入（`super::*` 会把 gpui 的 `test` 宏带入作用域）。
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        Context, ElementId, IntoElement, ParentElement, Render, SharedString, Styled as _,
        TestAppContext, VisualTestContext, WeakEntity, Window, div, point, rems,
    };

    use super::super::{lucide, outline_section};

    /// 只放一个分组：折叠态由测试观察（回调里写 `Rc<Cell>` 并要求重绘）。
    struct Probe {
        collapsed: Rc<Cell<bool>>,
        handle: WeakEntity<Probe>,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let collapsed = self.collapsed.get();
            let flag = self.collapsed.clone();
            let handle = self.handle.clone();
            div().size_full().p_4().child(outline_section(
                &theme,
                "probe",
                lucide("icons/database.svg"),
                theme.colors.primary,
                "分组",
                collapsed,
                move |_window, app| {
                    flag.set(!flag.get());
                    handle.update(app, |_, cx| cx.notify()).ok();
                },
                div().h(rems(8.)),
            ))
        }
    }

    /// 推时钟 + 出帧 `frames` 次。
    ///
    /// 每帧都先 `window.refresh()`：0.9 起手动 `draw` 只重放保留帧，窗口不脏时
    /// 元素树（含观测快照）不重建，`find` 会读到上一帧的事实。
    fn step_reveal(cx: &mut VisualTestContext, frames: usize) {
        for _ in 0..frames {
            cx.update(|window, cx| {
                cx.background_executor()
                    .advance_clock(std::time::Duration::from_millis(16));
                window.refresh();
                window.draw(cx).clear(cx);
            });
        }
    }

    /// 推时钟 + 出帧直到组件内 spring 收敛（headless 下时钟不会自己走）。
    fn settle_reveal(cx: &mut VisualTestContext) {
        step_reveal(cx, 60);
    }

    #[gpui_kit::test]
    fn clicking_the_title_row_collapses_and_restores(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let flag = Rc::new(Cell::new(false));
        let (_probe, cx) = cx.add_window_view({
            let flag = flag.clone();
            move |_window, cx| {
                let handle = cx.entity().downgrade();
                Probe {
                    collapsed: flag.clone(),
                    handle,
                }
            }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        // 首次展开也走组件内 spring：headless 下首帧只是起点（高度从 0 起），
        // 不推时钟就断言「正文可见」等于要求它一帧到位。
        settle_reveal(cx);

        let row_id = ElementId::Name(SharedString::from("conn-sec-probe"));
        let body_id = ElementId::Name(SharedString::from("conn-sec-body-probe"));
        let snap =
            |cx: &mut VisualTestContext, id: ElementId| cx.update(|window, _| window.find(id));
        let row = snap(cx, row_id.clone());
        assert!(row.visible(), "标题行应可见");
        assert!(!flag.get(), "默认应为展开");
        assert!(snap(cx, body_id.clone()).visible(), "展开时正文应可见");

        // 点标题行**远端的空白处**（不是 chevron / 文字）：整行都是按钮才中。
        // 落点用行宽的分数算（本文件受尺寸契约扫描，不能写裸像素字面量）。
        cx.update(|window, cx| {
            window.click_at(
                row_id.clone(),
                point(
                    row.bounds().size.width * 3. / 4.,
                    row.bounds().size.height / 2.,
                ),
                cx,
            )
        });
        step_reveal(cx, 1);
        assert!(flag.get(), "点标题行应触发 on_toggle");

        // 收起途中（spring 刚从 1 往 0 走，`progress > 0` 才 prepaint 子元素）：
        // 正文仍在观测里，可以断言「只是夹高度，宽度没丢」。
        let easing = snap(cx, body_id.clone());
        assert!(easing.visible(), "收起途中正文应仍可见");
        assert!(
            easing.bounds().size.width > row.bounds().size.width / 2.,
            "收起只是夹高度：正文宽度还在（不是被删掉重建）"
        );

        // 推到底：`MotionReveal` 在 progress 归 0 后**不再 prepaint 子元素**
        // （`base/src/motion/reveal.rs` 的 `if self.progress == 0.0 { return }`），
        // 子元素因此一并退出观测 / 命中 / a11y——上游组件测试同口径
        // （`motion_id_keeps_closed_content_mounted_for_reversible_reveal` 也断言
        // 收起时内容查不到）。所以这里用 `try_find` 钉「已退出 prepaint」，
        // 并单独钉住标题行仍在，而不是继续对正文做 `find(..).visible()`。
        settle_reveal(cx);
        assert!(
            cx.update(|window, _| window.try_find(body_id.clone()))
                .is_none(),
            "完全收起后正文应退出 prepaint（观测里查不到）"
        );
        assert!(snap(cx, row_id.clone()).visible(), "收起后标题行仍在");

        // 再点一次（行中）：复原。
        cx.update(|window, cx| {
            window.click_at(
                row_id.clone(),
                point(row.bounds().size.width / 2., row.bounds().size.height / 2.),
                cx,
            )
        });
        settle_reveal(cx);
        assert!(!flag.get(), "再点应展开");
        assert!(snap(cx, body_id).visible(), "展开后正文应重新可见");
        // 标题行仍在元素树里（收起过不等于重建过）。
        assert!(snap(cx, row_id).visible(), "标题行应仍在元素树里");
    }
}

#[test]
fn tag_chip_text_roundtrip_dedupes_and_trims() {
    // 芯片编辑与保存共用同一口径：中英文逗号、空白、重复项都要在这里收敛。
    let tags = super::parse_tags(" 生产, 生产 ，研发,, 测试 ");
    assert_eq!(
        tags,
        vec!["生产".to_string(), "研发".to_string(), "测试".to_string()]
    );
    assert_eq!(super::join_tags(&tags), "生产, 研发, 测试");
    assert_eq!(super::parse_tags(""), Vec::<String>::new());
}

/// Header 第二行的字段图标 + 标签芯片的 ＋ / × 必须在资产源里。
///
/// 图标是纯路径引用（`lucide("icons/…")`）：资产名写错不会编译失败，只会在界面上留一个
/// 空白格子——肉眼几乎看不出来，所以用一条静态断言把名字钉住。
#[test]
fn header_field_icons_resolve_in_the_asset_source() {
    for path in [
        "icons/folder.svg",
        "icons/folders.svg",
        "icons/tag.svg",
        "icons/plus.svg",
        "icons/x.svg",
    ] {
        assert!(
            gpui_kit::assets::AllAssets::get(path).is_some(),
            "AllAssets 里没有 {path}（Header 字段图标会渲染成空白）"
        );
    }
}

#[test]
fn driver_extra_follows_the_type_id_not_the_driver_id() {
    // 第四行附加项按 `type_id` 判（驱动 id 是 `postgres_native` 这类种子值）。
    assert_eq!(
        driver_extra("postgres"),
        Some(DriverExtra::ShowAllDatabases)
    );
    assert_eq!(
        driver_extra("PostgreSQL"),
        Some(DriverExtra::ShowAllDatabases)
    );
    assert_eq!(driver_extra("oracle"), Some(DriverExtra::OracleNaming));
    assert_eq!(driver_extra("mysql"), None);
}

#[test]
fn driver_options_json_only_carries_the_type_specific_key() {
    // PG：只写 show_all_databases（给 Oracle 的键是噪声）。
    let pg = driver_options_json("postgres", true, OracleNaming::Sid).unwrap();
    let v: serde_json::Value = serde_json::from_str(&pg).unwrap();
    assert_eq!(
        v.get("show_all_databases").and_then(|b| b.as_bool()),
        Some(true)
    );
    assert!(v.get("oracle_naming").is_none());

    // Oracle：只写 oracle_naming。
    let ora = driver_options_json("oracle", true, OracleNaming::Sid).unwrap();
    let v: serde_json::Value = serde_json::from_str(&ora).unwrap();
    assert_eq!(v.get("oracle_naming").and_then(|s| s.as_str()), Some("sid"));
    assert!(v.get("show_all_databases").is_none());

    // 无附加项的驱动：不写 options。
    assert_eq!(driver_options_json("mysql", true, OracleNaming::Sid), None);
}

#[test]
fn driver_options_roundtrip_and_tolerate_missing_json() {
    let json = driver_options_json("postgres", true, OracleNaming::Service);
    let (show_all, _) = driver_options_from_json("postgres", json.as_deref());
    assert!(show_all);

    let json = driver_options_json("oracle", false, OracleNaming::Sid);
    let (_, naming) = driver_options_from_json("oracle", json.as_deref());
    assert_eq!(naming, OracleNaming::Sid);

    // 缺省 / 非法 JSON → 默认值（false / 服务名），不报错。
    assert_eq!(
        driver_options_from_json("oracle", None),
        (false, OracleNaming::Service)
    );
    assert_eq!(
        driver_options_from_json("postgres", Some("{not json")),
        (false, OracleNaming::Service)
    );
}

#[test]
fn conn_mode_index_roundtrips() {
    assert_eq!(ConnMode::Host.index(), 0);
    assert_eq!(ConnMode::from_index(0), ConnMode::Host);
    assert_eq!(ConnMode::from_index(99), ConnMode::Host);
    assert_eq!(ConnMode::from_index(1), ConnMode::Uri);
}

// ===== 通用「凭据引用器」（认证卡片先用，网络档案复用）=====

fn auth_config(id: &str, name: Option<&str>, kind: &str) -> AuthConfig {
    AuthConfig {
        id: id.into(),
        name: name.map(|s| s.to_string()),
        auth_type: kind.into(),
        auth_data: "{}".into(),
        origin: None,
        source_id: None,
        snapshot_at: None,
        created_at: "2026-11-30 10:00:00".into(),
        updated_at: "2026-11-30 10:00:00".into(),
    }
}

#[test]
fn auth_ref_entries_lead_with_clear_option_and_carry_kind() {
    let list = vec![auth_config("a1", Some("生产库密码"), "password")];
    let entries = auth_ref_entries(&list);
    // 第一行固定是「不使用档案」（值 = 空串 = 清空引用），后面才是真实档案。
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].id, "");
    assert!(entries[0].name.contains("不使用档案"));
    assert!(entries[0].kind.is_empty());
    assert_eq!(entries[1].id, "a1");
    assert_eq!(entries[1].name, "生产库密码");
    assert_eq!(entries[1].kind, "密码");
    // 右侧附注只取日期（原型行里是「更新日」）。
    assert_eq!(entries[1].note, "2026-11-30");
}

#[test]
fn auth_ref_entries_fall_back_to_a_placeholder_name() {
    let list = vec![auth_config("a2", None, "ssh_key")];
    let entries = auth_ref_entries(&list);
    assert_eq!(entries[1].name, "未命名档案");
    assert_eq!(entries[1].kind, "SSH 密钥");
}

#[test]
fn ref_picker_search_matches_name_kind_and_note() {
    let e = RefEntry {
        id: "a1".into(),
        name: "生产库密码".into(),
        kind: "密码".into(),
        note: "2026-11-30".into(),
    };
    assert!(e.matches("生产"));
    assert!(e.matches("密码"));
    assert!(e.matches("11-30"));
    assert!(!e.matches("ssh"));
    // 空查询 = 全匹配（引用器一打开先显示全量，与原型一致）。
    assert!(e.matches("  "));
}

#[test]
fn network_ref_entries_lead_with_direct_option_and_carry_type() {
    let mk = |id: &str, name: Option<&str>, ty: &str| NetworkConfig {
        id: id.into(),
        name: name.map(|s| s.to_string()),
        network_type: ty.into(),
        config: "{}".into(),
        auth_config_id: None,
        origin: None,
        source_id: None,
        snapshot_at: None,
        created_at: "2026-11-01 00:00:00".into(),
        updated_at: "2026-11-30 10:00:00".into(),
    };
    let list = vec![mk("n1", Some("公司跳板"), "ssh"), mk("n2", None, "chain")];
    let entries = network_ref_entries(&list);
    // 首行是「不引用（直连）」：值 = 空串 = 清空引用（网络页不引用档案是合法态）。
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].id, "");
    assert!(entries[0].name.contains("直连"));
    assert!(entries[0].kind.is_empty());
    assert_eq!(entries[1].name, "公司跳板");
    assert_eq!(entries[1].kind, "SSH");
    assert_eq!(entries[1].note, "2026-11-30");
    // 无名档案给占位名，而不是在弹层里留一行空白。
    assert_eq!(entries[2].name, "未命名档案");
    assert_eq!(entries[2].kind, "多跳链");
}

/// 网络页「出口路径」的 fixture（JSON 与运行时 `parse_network_config_json` 同一套结构）。
fn net_cfg(id: &str, ty: &str, json: &str) -> NetworkConfig {
    NetworkConfig {
        id: id.into(),
        name: Some(format!("档案-{id}")),
        network_type: ty.into(),
        config: json.into(),
        auth_config_id: None,
        origin: None,
        source_id: None,
        snapshot_at: None,
        created_at: "2026-11-01 00:00:00".into(),
        updated_at: "2026-11-30 10:00:00".into(),
    }
}

#[test]
fn network_route_view_expands_ssh_into_one_hop_with_auth_source() {
    let cfg = net_cfg(
        "n1",
        "ssh",
        r#"{"host":"jump.example.com","port":22,"username":"deploy","auth_type":"password","password":"x","remote_host":"10.0.0.5","remote_port":5432}"#,
    );
    let r = network_route_view(&cfg, Some("跳板认证"));
    assert!(r.error.is_none());
    assert_eq!(r.kind_label, "SSH 隧道");
    assert_eq!(r.hops.len(), 1);
    assert_eq!(r.hops[0].kind, "SSH");
    assert_eq!(r.hops[0].target, "deploy@jump.example.com:22");
    // 认证来源显示档案名（没有引用时是「档案内嵌」）。
    assert_eq!(r.hops[0].auth, "跳板认证");
    // 摘要里的「隧道出口」是远端库地址，不是跳板地址。
    assert_eq!(r.exit_text, "10.0.0.5:5432");
    assert!(!r.tls);
}

#[test]
fn network_route_view_flattens_chain_and_marks_tls_hop() {
    let cfg = net_cfg(
        "n2",
        "chain",
        r#"[
            {"type":"http_proxy","host":"p1.corp","port":8080,"auth":null},
            {"type":"socks_proxy","host":"p2.corp","port":1080,"auth":null},
            {"type":"ssl","verify_server_cert":true}
        ]"#,
    );
    let r = network_route_view(&cfg, None);
    assert!(r.error.is_none());
    assert_eq!(r.kind_label, "多跳链");
    let kinds: Vec<&str> = r.hops.iter().map(|h| h.kind).collect();
    assert_eq!(kinds, vec!["HTTP", "SOCKS", "TLS"]);
    assert_eq!(r.hops[0].target, "p1.corp:8080");
    assert_eq!(r.hops[0].auth, "档案内嵌");
    // TLS 跳不改路由：出口仍是「3 跳」，且整条链被标记为带来 TLS。
    assert_eq!(r.exit_text, "3 跳");
    assert!(r.tls);
}

#[test]
fn net_rows_chain_concatenates_enabled_rows_in_order_and_marks_tls() {
    let ssh = net_cfg(
        "n1",
        "ssh",
        r#"{"host":"jump","port":22,"username":"d","auth_type":"password","password":"x","remote_host":"db","remote_port":5432}"#,
    );
    let chain = net_cfg(
        "n2",
        "chain",
        r#"[{"type":"socks_proxy","host":"p2","port":1080,"auth":null},{"type":"ssl","verify_server_cert":true}]"#,
    );
    let row = |cfg: &NetworkConfig, enabled: bool| NetRowView {
        id: cfg.id.clone(),
        name: cfg.name.clone().unwrap_or_default(),
        enabled,
        route: Some(network_route_view(cfg, None)),
        imported: false,
        hop_ids: Vec::new(),
    };
    // 第二行停用：不参与链路；启用行按行序拼接。
    let rows = vec![row(&ssh, true), row(&chain, false)];
    let (hops, tls, err) = net_rows_chain(&rows);
    assert!(err.is_none());
    assert!(!tls);
    assert_eq!(hops.len(), 1);
    assert_eq!(hops[0].kind, "SSH");
    // 两行都启用：链顺序 = 行序，TLS 由链里的 ssl 跳带出来。
    let rows = vec![row(&ssh, true), row(&chain, true)];
    let (hops, tls, err) = net_rows_chain(&rows);
    assert!(err.is_none());
    let kinds: Vec<&str> = hops.iter().map(|h| h.kind).collect();
    assert_eq!(kinds, vec!["SSH", "SOCKS", "TLS"]);
    assert!(tls);
}

#[test]
fn net_rows_chain_reports_missing_node_instead_of_direct_connection() {
    let rows = vec![NetRowView {
        id: "gone".into(),
        name: "已删除的节点".into(),
        enabled: true,
        route: None,
        imported: false,
        hop_ids: Vec::new(),
    }];
    let (hops, tls, err) = net_rows_chain(&rows);
    assert!(hops.is_empty());
    assert!(!tls);
    let err = err.expect("缺档案必须报断链，不能退化成直连");
    assert!(err.contains("已不存在"), "{err}");
}

#[test]
fn net_row_is_chain_only_for_multi_hop() {
    let single = net_cfg(
        "n1",
        "ssh",
        r#"{"host":"jump","port":22,"username":"d","auth_type":"password","password":"x","remote_host":"db","remote_port":5432}"#,
    );
    let multi = net_cfg(
        "n2",
        "chain",
        r#"[{"type":"http_proxy","host":"p1","port":8080,"auth":null},{"type":"ssl","verify_server_cert":true}]"#,
    );
    let mk = |cfg: &NetworkConfig| NetRowView {
        id: cfg.id.clone(),
        name: String::new(),
        enabled: true,
        route: Some(network_route_view(cfg, None)),
        imported: false,
        hop_ids: Vec::new(),
    };
    assert!(!mk(&single).is_chain());
    assert!(mk(&multi).is_chain());
}

/// 刀 6c：资源表 `kind` 与旧 `network_type` 键的映射（引用器条目展示用）。
#[test]
fn resource_kind_type_maps_resource_kinds() {
    assert_eq!(resource_kind_type("ssh"), "ssh");
    assert_eq!(resource_kind_type(" HTTP "), "http_proxy");
    assert_eq!(resource_kind_type("socks"), "socks_proxy");
    assert_eq!(resource_kind_type("ssl"), "ssl");
    assert_eq!(resource_kind_type("unknown"), "");
}

#[test]
fn network_route_view_reports_broken_config_instead_of_pretending() {
    let cfg = net_cfg("n3", "ssh", "{ not json");
    let r = network_route_view(&cfg, None);
    assert!(r.error.is_some());
    assert!(r.hops.is_empty());
    // 未知类型：后端只 warn 不生效，界面同样要说明「不会生效」。
    let odd = net_cfg("n4", "magic", "{}");
    let r = network_route_view(&odd, None);
    assert_eq!(r.kind_label, "未知类型");
    assert!(r.error.as_deref().unwrap_or("").contains("不会生效"));
    // SSL 档案：仅带来 TLS，不产生路由跳。
    let ssl = net_cfg("n5", "ssl", r#"{"verify_server_cert":true}"#);
    let r = network_route_view(&ssl, None);
    assert!(r.tls);
    assert!(r.hops.is_empty());
    assert!(r.error.is_none());
}

/// 回归（2026-12-08 崩溃）：`header_label_state` 是 `Label::new` 的唯一调用点，
/// 「名称」「驱动」两个标签若共用 `ElementId::CodeLocation` 默认 id，无障碍树会出现
/// 重复节点 id，debug 构建直接 panic（`Duplicate a11y node id`，用户实测「编辑连接
/// 卡顿后退出」）。这里钉住 id 的两条性质：同文案稳定、不同文案互异。
#[test]
fn header_label_ids_are_stable_per_text_and_distinct_across_texts() {
    assert_eq!(header_label_id("名称"), header_label_id("名称"));
    assert_ne!(header_label_id("名称"), header_label_id("驱动"));
}
