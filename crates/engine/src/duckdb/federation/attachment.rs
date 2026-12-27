//! 由登记行生成 `ATTACH` 语句（纯函数，唯一一处拼法）
//!
//! 口径见 `docs/architecture/layout/add-source-registry.md` §5：
//!
//! ```text
//! AS 后选项（attach_after） > AS 前连接串（attach_before） > SECRET（凭据） > 内置默认
//! ```
//!
//! 规则（§5.3）：
//! 1. `TYPE`：`duckdb` 不带；`oracle` → `oracle_scanner`；其余原值；
//! 2. `SECRET`：只有给了凭据 `cred_id` 才写，名字是运行时 `rds_<id8>`（**不落库**）；
//! 3. `READ_ONLY`：AS 后选项里没有时自动补；`oracle_scanner` 不补（它不支持）；
//! 4. `conn_kind = dbfile` → `attach_before` 必须是路径、不能有凭据；
//! 5. `:pwd` 只允许出现在 `attach_before`，且必须有凭据给口令。
//!
//! 与旧 `FederatedSource::attach_sql` 的关系：那支已经"按连接串/Secret 两分叉"，
//! 但**没有** AS 后任意选项、也没有 `:pwd` 替换。现在两支统一走本模块，
//! `FederatedSource::attach_sql` 退化成一次 [`AttachSpec::from_federated`] + [`build`]。

use std::collections::BTreeMap;

/// 生成一条 `ATTACH` 需要的全部输入（不含口令值以外的一切秘密）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachSpec {
    /// catalog 名（已校验过保留字与唯一性）。
    pub alias: String,
    /// `duckdb` / `sqlite` / `postgres` / `mysql` / `oracle`。
    pub data_type: String,
    /// `conn` / `dbfile`。
    pub conn_kind: String,
    /// AS 前原文（`''` / DSN / URI / 路径），可含 `password=:pwd`。
    pub attach_before: String,
    /// AS 后括号的键值（`TYPE` / `SECRET` 不在这里）。
    pub attach_after: BTreeMap<String, String>,
    /// 凭据的运行时 secret 名；`None` = 不写 `SECRET`。
    pub secret_name: Option<String>,
    /// 用于替换 `:pwd` 的口令；`None` = 不替换（此时连接串里不许出现 `:pwd`）。
    pub password: Option<String>,
}

impl AttachSpec {
    /// 从登记行的字段拼（store 的 `AttachSourceRow` 在这里解耦，单测不用造整张表）。
    pub fn new(
        alias: impl Into<String>,
        data_type: impl Into<String>,
        conn_kind: impl Into<String>,
        attach_before: impl Into<String>,
        attach_after_json: &str,
    ) -> Result<Self, String> {
        let map = parse_after(attach_after_json)?;
        Ok(Self {
            alias: alias.into(),
            data_type: data_type.into(),
            conn_kind: conn_kind.into(),
            attach_before: attach_before.into(),
            attach_after: map,
            secret_name: None,
            password: None,
        })
    }

    pub fn with_secret(mut self, secret_name: impl Into<String>) -> Self {
        self.secret_name = Some(secret_name.into());
        self
    }

    pub fn with_password(mut self, password: impl Into<String>) -> Self {
        self.password = Some(password.into());
        self
    }

    /// 从 store 的登记行构造（`cred` 给运行时 secret 名与口令）。
    pub fn from_row(
        row: &rds_store::persistence::attach_sources::AttachSourceRow,
        cred: Option<(String, Option<String>)>,
    ) -> Result<Self, String> {
        let mut spec = Self::new(
            row.alias.clone(),
            row.data_type.clone(),
            row.conn_kind.clone(),
            row.attach_before.clone(),
            &row.attach_after,
        )?;
        if let Some((name, pwd)) = cred {
            spec.secret_name = Some(name);
            spec.password = pwd;
        }
        Ok(spec)
    }
}

/// `AS` 后括号的 JSON → 键值表（值统一成 SQL 文本片段的可读形式）。
fn parse_after(json: &str) -> Result<BTreeMap<String, String>, String> {
    let trimmed = json.trim();
    if trimmed.is_empty() {
        return Ok(BTreeMap::new());
    }
    let value: serde_json::Value =
        serde_json::from_str(trimmed).map_err(|e| format!("AS 后选项不是合法 JSON：{e}"))?;
    let Some(obj) = value.as_object() else {
        return Err("AS 后选项必须是 JSON 对象".to_string());
    };
    let mut out = BTreeMap::new();
    for (k, v) in obj {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let upper = key.to_ascii_uppercase();
        let rendered = match v {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Bool(b) => {
                if *b {
                    "TRUE".to_string()
                } else {
                    "FALSE".to_string()
                }
            }
            serde_json::Value::Number(n) => n.to_string(),
            serde_json::Value::Null => continue,
            other => {
                return Err(format!(
                    "AS 后选项 {key} 只能是字符串 / 数字 / 布尔：{other}"
                ));
            }
        };
        out.insert(upper, rendered);
    }
    Ok(out)
}

/// SQL 单引号字面量。
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// `TYPE` 落值：`duckdb` 无、`oracle` 走 `oracle_scanner`、其余原值。
fn attach_type(data_type: &str) -> Option<&'static str> {
    match data_type {
        "duckdb" => None,
        "sqlite" => Some("sqlite"),
        "postgres" => Some("postgres"),
        "mysql" => Some("mysql"),
        "oracle" => Some("oracle_scanner"),
        _ => None,
    }
}

/// 生成语句。任何一条规则不满足都**报错**，不猜、不降级。
pub fn build(spec: &AttachSpec) -> Result<String, String> {
    let alias = spec.alias.trim();
    if alias.is_empty() {
        return Err("别名为空".to_string());
    }

    // 规则 4：库文件只认路径、不能挂凭据
    let before = if spec.conn_kind == "dbfile" {
        let path = spec.attach_before.trim();
        if path.is_empty() {
            return Err("库文件源缺少文件路径".to_string());
        }
        if spec.secret_name.is_some() {
            return Err("库文件源不能挂凭据".to_string());
        }
        if !matches!(spec.data_type.as_str(), "duckdb" | "sqlite") {
            return Err("库文件源只能是 duckdb / sqlite".to_string());
        }
        path.to_string()
    } else {
        if matches!(spec.data_type.as_str(), "duckdb" | "sqlite") {
            return Err("duckdb / sqlite 只能登记成库文件源".to_string());
        }
        spec.attach_before.trim().to_string()
    };

    // 规则 5：`:pwd` 只能出现在 AS 前，且必须能拿到口令
    let target = if before.contains(":pwd") {
        let Some(pwd) = spec.password.as_deref() else {
            return Err("连接串用了 :pwd，但没给口令".to_string());
        };
        before.replace(":pwd", pwd)
    } else {
        before
    };

    let mut opts: Vec<String> = Vec::new();
    if let Some(kind) = attach_type(&spec.data_type) {
        opts.push(format!("TYPE {kind}"));
    }
    if let Some(secret) = spec.secret_name.as_deref().map(str::trim)
        && !secret.is_empty()
    {
        opts.push(format!("SECRET {secret}"));
    }
    // AS 后的自定义选项（TYPE / SECRET 由上面两行唯一决定，READ_ONLY 单独判）
    for (key, value) in &spec.attach_after {
        if key == "TYPE" || key == "SECRET" || key == "READ_ONLY" {
            continue;
        }
        // 纯数字原样，其余按字符串字面量
        let numeric = !value.is_empty() && value.chars().all(|c| c.is_ascii_digit() || c == '.');
        if numeric {
            opts.push(format!("{key} {value}"));
        } else {
            opts.push(format!("{key} {}", quote(value)));
        }
    }
    // 规则 3：READ_ONLY 默认补；AS 后显式 `false` = 不补；oracle_scanner 永不补
    let read_only = match spec.attach_after.get("READ_ONLY") {
        Some(v) => !v.eq_ignore_ascii_case("false"),
        None => true,
    };
    if read_only && spec.data_type != "oracle" {
        opts.push("READ_ONLY".to_string());
    }

    Ok(format!(
        "ATTACH {} AS {} ({})",
        quote(&target),
        alias,
        opts.join(", ")
    ))
}

/// `DETACH` 语句（别名已校验）。
pub fn detach_sql(alias: &str) -> String {
    format!("DETACH {}", alias.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(dtype: &str, kind: &str, before: &str, after: &str) -> AttachSpec {
        AttachSpec::new("shop", dtype, kind, before, after).expect("spec")
    }

    /// 矩阵：每一例对应 add-source-registry.md §5.2 / §5.3 的一条规则。
    #[test]
    fn attach_sql_matrix() {
        // 1. 全走凭据：AS 前空串 + SECRET + 自动 READ_ONLY
        let sql = build(&spec("postgres", "conn", "", "{}").with_secret("rds_ab12cd34")).unwrap();
        assert_eq!(
            sql,
            "ATTACH '' AS shop (TYPE postgres, SECRET rds_ab12cd34, READ_ONLY)"
        );

        // 2. 连接串单项覆盖（凭据仍来自 secret）
        let sql = build(
            &spec("postgres", "conn", "host=10.0.3.9 dbname=ops", "{}").with_secret("rds_ab12cd34"),
        )
        .unwrap();
        assert_eq!(
            sql,
            "ATTACH 'host=10.0.3.9 dbname=ops' AS shop (TYPE postgres, SECRET rds_ab12cd34, READ_ONLY)"
        );

        // 3. 无凭据：连接串自带（可带 user/password 明文或 :pwd 以外的内容）
        let sql = build(&spec(
            "mysql",
            "conn",
            "host=10.0.3.9 port=3306 dbname=ops user=rds",
            "{}",
        ))
        .unwrap();
        assert_eq!(
            sql,
            "ATTACH 'host=10.0.3.9 port=3306 dbname=ops user=rds' AS shop (TYPE mysql, READ_ONLY)"
        );

        // 4. `:pwd` 由凭据口令替换，语句里不留占位
        let sql = build(
            &spec(
                "mysql",
                "conn",
                "host=h port=3306 dbname=ops user=rds password=:pwd",
                "{}",
            )
            .with_secret("rds_ff00ff00")
            .with_password("p'w"),
        )
        .unwrap();
        assert_eq!(
            sql,
            "ATTACH 'host=h port=3306 dbname=ops user=rds password=p''w' AS shop \
             (TYPE mysql, SECRET rds_ff00ff00, READ_ONLY)"
        );

        // 5. duckdb 库文件：不带 TYPE
        let sql = build(&spec("duckdb", "dbfile", "D:/data/warehouse.duckdb", "{}")).unwrap();
        assert_eq!(sql, "ATTACH 'D:/data/warehouse.duckdb' AS shop (READ_ONLY)");

        // 6. sqlite 库文件：带 TYPE sqlite
        let sql = build(&spec("sqlite", "dbfile", "D:/data/a.sqlite", "{}")).unwrap();
        assert_eq!(
            sql,
            "ATTACH 'D:/data/a.sqlite' AS shop (TYPE sqlite, READ_ONLY)"
        );

        // 7. oracle：TYPE oracle_scanner，且不补 READ_ONLY
        let sql = build(&spec("oracle", "conn", "", "{}").with_secret("rds_deadbeef")).unwrap();
        assert_eq!(
            sql,
            "ATTACH '' AS shop (TYPE oracle_scanner, SECRET rds_deadbeef)"
        );

        // 8. AS 后 READ_ONLY=false = 不写这个标志（DuckDB 的 ATTACH 没有 `READ_ONLY FALSE` 写法）
        let sql = build(&spec("postgres", "conn", "", "{\"read_only\": false}")).unwrap();
        assert_eq!(sql, "ATTACH '' AS shop (TYPE postgres)");

        // 9. AS 后其它选项按字面量 quoting
        let sql = build(&spec(
            "postgres",
            "conn",
            "",
            "{\"connect_timeout\": 5, \"sslmode\": \"require\"}",
        ))
        .unwrap();
        assert_eq!(
            sql,
            "ATTACH '' AS shop (TYPE postgres, CONNECT_TIMEOUT 5, SSLMODE 'require', READ_ONLY)"
        );

        // 10. AS 后给了 TYPE / SECRET 也不重复（唯一真相在 data_type / cred_id）
        let sql = build(&spec(
            "postgres",
            "conn",
            "",
            "{\"TYPE\": \"mysql\", \"SECRET\": \"x\"}",
        ))
        .unwrap();
        assert_eq!(sql, "ATTACH '' AS shop (TYPE postgres, READ_ONLY)");
    }

    #[test]
    fn rejects_dirty_specs() {
        // 库文件挂凭据
        let mut s = spec("duckdb", "dbfile", "D:/a.duckdb", "{}");
        s.secret_name = Some("rds_x".to_string());
        assert!(build(&s).is_err());

        // 库文件缺路径
        assert!(build(&spec("duckdb", "dbfile", "  ", "{}")).is_err());

        // :pwd 没口令
        assert!(build(&spec("mysql", "conn", "password=:pwd", "{}")).is_err());

        // 网络型写成 duckdb
        assert!(build(&spec("duckdb", "conn", "host=h", "{}")).is_err());

        // AS 后不是对象
        assert!(AttachSpec::new("shop", "postgres", "conn", "", "[1,2]").is_err());
        assert!(AttachSpec::new("shop", "postgres", "conn", "", "{oops").is_err());
    }

    #[test]
    fn detach_is_plain_alias() {
        assert_eq!(detach_sql(" shop "), "DETACH shop");
    }
}
