//! 凭据档案（`SecretProfile`）：代码里的静态默认值，**不进库**
//!
//! 口径见 `docs/architecture/layout/add-source-registry.md` §3.2：
//!
//! - 一份 profile 只驱动**校验与表单**，不改存储形态：库里永远是
//!   `{ v, type, fields{...}, scope }` 这一份 JSON 的密文；
//! - `required` / `optional` 是**默认值**，不是白名单：DuckDB 加新类型、扩展加私有键，
//!   都不用改表，也不用改这里（未知类型退化成自由键值对，只校验非空）；
//! - `mask` 里的键在日志、错误、界面一律显示 `***`；
//! - 云类 `scope_required = true`：没有 `SCOPE` 的云 secret 会被 DuckDB 当成全局命中，
//!   等于把桶密钥借给了所有路径。

use std::collections::BTreeMap;

/// 一份类型档案。
#[derive(Debug, Clone, Copy)]
pub struct SecretProfile {
    /// `secret_type` 原值（`postgres` / `s3` / …）。
    pub kind: &'static str,
    /// 必填键（默认值，不是白名单）。
    pub required: &'static [&'static str],
    /// 常用可选键（给表单铺底）。
    pub optional: &'static [&'static str],
    /// 必须掩码的键。
    pub mask: &'static [&'static str],
    /// 是否必须有 `scope`（云类）。
    pub scope_required: bool,
    /// `scope` 的示例写法。
    pub scope_hint: &'static str,
    /// 没有 `scope` 时的后果（给界面当说明，不要写进 SQL）。
    pub note: &'static str,
}

/// 全部掩码键（日志层统一过一遍，profile 只是把默认值摊开）。
pub const MASK_KEYS: &[&str] = &[
    "password",
    "secret",
    "secret_key",
    "secret_access_key",
    "token",
    "bearer_token",
    "session_token",
    "account_key",
];

const PROFILES: &[SecretProfile] = &[
    SecretProfile {
        kind: "postgres",
        required: &["host", "port", "user", "password", "database"],
        optional: &["sslmode", "connect_timeout"],
        mask: &["password"],
        scope_required: false,
        scope_hint: "",
        note: "",
    },
    SecretProfile {
        kind: "mysql",
        required: &["host", "port", "user", "password", "database"],
        optional: &["ssl_mode"],
        mask: &["password"],
        scope_required: false,
        scope_hint: "",
        note: "",
    },
    SecretProfile {
        kind: "oracle",
        required: &["host", "port", "user", "password", "service_name"],
        optional: &[],
        mask: &["password"],
        scope_required: false,
        scope_hint: "",
        note: "",
    },
    SecretProfile {
        kind: "s3",
        required: &["key_id", "secret", "region"],
        optional: &["session_token", "endpoint", "url_style", "use_ssl"],
        mask: &["secret", "session_token"],
        scope_required: true,
        scope_hint: "s3://bucket/prefix/",
        note: "没有 SCOPE 的云 secret 会被所有同协议路径命中",
    },
    SecretProfile {
        kind: "r2",
        required: &["key_id", "secret", "account_id"],
        optional: &["endpoint", "region"],
        mask: &["secret"],
        scope_required: true,
        scope_hint: "s3://bucket/prefix/",
        note: "R2 走 S3 协议，scope 用 s3:// 前缀",
    },
    SecretProfile {
        kind: "gcs",
        required: &["key_id", "secret"],
        optional: &["region", "endpoint"],
        mask: &["secret"],
        scope_required: true,
        scope_hint: "gcs://bucket/prefix/ 或 gs://bucket/",
        note: "",
    },
    SecretProfile {
        kind: "azure",
        required: &["account_name", "account_key"],
        optional: &["endpoint"],
        mask: &["account_key"],
        scope_required: true,
        scope_hint: "az://container/prefix/",
        note: "",
    },
    SecretProfile {
        kind: "http",
        // 二选一：bearer_token 或 user+password，由 [`validate_fields`] 单独判
        required: &[],
        optional: &["bearer_token", "user", "password", "extra_http_headers"],
        mask: &["bearer_token", "password"],
        scope_required: true,
        scope_hint: "https://api.example.com/",
        note: "没有 SCOPE 的 http secret 会接管所有 http(s) 读取",
    },
    SecretProfile {
        kind: "huggingface",
        required: &["token"],
        optional: &[],
        mask: &["token"],
        scope_required: false,
        scope_hint: "",
        note: "",
    },
    SecretProfile {
        kind: "iceberg",
        required: &[],
        optional: &[],
        mask: &["secret", "token", "password"],
        scope_required: true,
        scope_hint: "s3://warehouse/ 或 http://catalog/",
        note: "按 iceberg 扩展文档补必填项；先只校验非空",
    },
    SecretProfile {
        kind: "ducklake",
        required: &[],
        optional: &[],
        mask: &["secret", "token", "password"],
        scope_required: false,
        scope_hint: "",
        note: "按 ducklake 扩展文档补必填项；先只校验非空",
    },
    SecretProfile {
        kind: "quack",
        required: &[],
        optional: &[],
        mask: &["token", "password"],
        scope_required: true,
        scope_hint: "quack://host/",
        note: "按 quack 扩展文档补必填项；先只校验非空",
    },
];

/// 按类型取档案；未知类型返回 `None`（调用方退化成自由键值对）。
pub fn profile(secret_type: &str) -> Option<&'static SecretProfile> {
    let trimmed = secret_type.trim();
    PROFILES.iter().find(|p| p.kind.eq_ignore_ascii_case(trimmed))
}

/// 已知类型清单（表单下拉用；**不是**白名单，库里允许其它值）。
pub fn known_kinds() -> Vec<&'static str> {
    PROFILES.iter().map(|p| p.kind).collect()
}

/// 是不是云类（决定生命周期：数据库类随挂载、云类会话常驻）。
pub fn is_cloud(secret_type: &str) -> bool {
    match profile(secret_type) {
        Some(p) => p.scope_required || !has_password_identity(p.kind),
        None => true,
    }
}

fn has_password_identity(kind: &str) -> bool {
    matches!(kind, "postgres" | "mysql" | "oracle" | "duckdb" | "sqlite")
}

/// 这个键要不要掩码（未知类型也按名字兜一层：`password` / `token` 一律掩）。
pub fn mask_key(key: &str) -> bool {
    let lowered = key.trim().to_ascii_lowercase();
    MASK_KEYS.contains(&lowered.as_str())
}

/// 校验字段：已知类型按 profile 判必填，未知类型只要求非空。
///
/// 不做"自动补默认值"——缺就是缺，界面据此把该行标成"缺 host"，而不是悄悄猜一个。
pub fn validate_fields(
    secret_type: &str,
    fields: &BTreeMap<String, String>,
) -> Result<(), String> {
    let non_empty = |k: &str| -> bool {
        fields
            .get(k)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
    };

    let Some(p) = profile(secret_type) else {
        if fields.values().all(|v| v.trim().is_empty()) {
            return Err("凭据内容不能全空".to_string());
        }
        return Ok(());
    };

    if p.kind == "http" {
        let has_bearer = non_empty("bearer_token");
        let has_basic = non_empty("user") && non_empty("password");
        if !has_bearer && !has_basic {
            return Err("http 凭据要么填 bearer_token，要么填 user + password".to_string());
        }
        return Ok(());
    }

    let missing: Vec<&str> = p
        .required
        .iter()
        .copied()
        .filter(|k| !non_empty(k))
        .collect();
    if !missing.is_empty() {
        return Err(format!("{} 凭据缺：{}", p.kind, missing.join(" / ")));
    }
    Ok(())
}

/// 必填项是不是齐（界面做"状态点"用；`None` = 未知类型，无从判断）。
pub fn missing_required(secret_type: &str, fields: &BTreeMap<String, String>) -> Option<Vec<String>> {
    let p = profile(secret_type)?;
    let missing: Vec<String> = p
        .required
        .iter()
        .filter(|k| {
            fields
                .get(**k)
                .map(|v| v.trim().is_empty())
                .unwrap_or(true)
        })
        .map(|k| (*k).to_string())
        .collect();
    Some(missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn cloud_kinds_require_scope_and_db_kinds_do_not() {
        assert!(profile("s3").unwrap().scope_required);
        assert!(profile("azure").unwrap().scope_required);
        assert!(!profile("postgres").unwrap().scope_required);
        assert!(profile("nonsense").is_none(), "未知类型不猜");
    }

    #[test]
    fn required_fields_are_enforced() {
        let full = fields(&[
            ("host", "10.0.0.1"),
            ("port", "5432"),
            ("user", "rds"),
            ("password", "x"),
            ("database", "shop"),
        ]);
        assert!(validate_fields("postgres", &full).is_ok());

        let mut missing_db = full.clone();
        missing_db.remove("database");
        let err = validate_fields("postgres", &missing_db).unwrap_err();
        assert!(err.contains("database"), "报错要点名缺哪个键：{err}");
    }

    #[test]
    fn http_accepts_bearer_or_basic() {
        assert!(validate_fields("http", &fields(&[("bearer_token", "t")])).is_ok());
        assert!(validate_fields(
            "http",
            &fields(&[("user", "u"), ("password", "p")])
        )
        .is_ok());
        assert!(validate_fields("http", &fields(&[("user", "u")])).is_err());
    }

    #[test]
    fn unknown_kind_only_needs_something() {
        assert!(validate_fields("brand_new", &fields(&[("any", "v")])).is_ok());
        assert!(validate_fields("brand_new", &fields(&[])).is_err());
        assert!(is_cloud("brand_new"), "未知类型按云类保守处理");
    }

    #[test]
    fn masks_cover_the_obvious_keys() {
        for key in ["password", "PASSWORD", "secret", "token", "account_key"] {
            assert!(mask_key(key), "{key} 必须掩码");
        }
        assert!(!mask_key("host"));
    }
}
