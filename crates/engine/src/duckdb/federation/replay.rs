//! 登记行 → 挂载计划（`ATTACH` 语句 + 指纹 + 界面状态）
//!
//! 口径见 `docs/architecture/layout/add-source-registry.md` §4 / §6：
//!
//! - **重放**：启动只放 `enabled = 1` 的行；顺序是 `acquire(凭据) → ATTACH → mount_state`；
//! - **指纹**：登记行可执行语义（别名 / 类型 / 接入形态 / AS 前 / AS 后）+ 凭据当前版本的哈希；
//!   与 `analysis_mount_state.fingerprint` 不等 = 界面标"需重挂"，不自动重挂；
//! - **状态**：界面要判的八种状态（缺别名 / 非法 / 保留名 / 撞名 / 缺类型 / 缺文件 / 缺凭据 / 需重挂）
//!   在这里一次判完，UI 只渲染，不各写一份规则。
//!
//! 口令不参与指纹的**存储**：指纹只进 `mount_state`，而口令改过 `updated_at` 就会变。

use rds_store::persistence::attach_sources::{AttachSourceRow, DATA_TYPES};
use rds_store::persistence::credentials::{CredentialRow, SecretKeys, decode_keys_for_root};
use rds_store::persistence::mount_state::MountStateRow;

use super::attachment::{AttachSpec, build};
use super::registry::validate_alias;

/// 一条登记行的挂载计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountPlan {
    pub alias: String,
    /// 已可执行（`:pwd` 已替换、`SECRET` 名已落）。
    pub sql: String,
    /// 要 `acquire` 的凭据（`None` = 不建 secret）。
    pub cred_id: Option<String>,
    pub fingerprint: String,
}

/// 指纹：FNV-1a 64（不需要密码学强度，只要**同输入同输出**且逐版本稳定）。
pub fn fingerprint(row: &AttachSourceRow, cred: Option<&CredentialRow>) -> String {
    let mut parts: Vec<String> = vec![
        row.alias.clone(),
        row.data_type.clone(),
        row.conn_kind.clone(),
        row.attach_before.clone(),
        row.attach_after.clone(),
    ];
    if let Some(cred) = cred {
        parts.push(cred.id.clone());
        parts.push(cred.secret_type.clone());
        parts.push(cred.scope.clone().unwrap_or_default());
        // 改口令 / 改身份键都刷新 updated_at，所以指纹跟着变
        parts.push(cred.updated_at.clone());
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in part.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        // 字段之间补一个分隔，避免 `ab`+`c` 与 `a`+`bc` 撞成同一串
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// 从 `SecretKeys` 里取口令（`password` / `pwd` 两种写法都认）。
fn password_of(keys: &SecretKeys) -> Option<String> {
    keys.fields
        .iter()
        .find(|(k, _)| {
            k.trim().eq_ignore_ascii_case("password") || k.trim().eq_ignore_ascii_case("pwd")
        })
        .map(|(_, v)| v.clone())
        .filter(|v| !v.is_empty())
}

/// 核心实现：凭据已经解好（单测不必造可解密的密文）。
pub fn plan_with_keys(
    row: &AttachSourceRow,
    cred: Option<(&CredentialRow, &SecretKeys)>,
) -> Result<MountPlan, String> {
    if row.cred_id.is_some() && cred.is_none() {
        return Err("引用的凭据不存在（可能已被删除）".to_string());
    }
    let mut spec = AttachSpec::new(
        row.alias.clone(),
        row.data_type.clone(),
        row.conn_kind.clone(),
        row.attach_before.clone(),
        &row.attach_after,
    )?;
    let mut cred_id = None;
    if let Some((cred, keys)) = cred {
        cred_id = Some(cred.id.clone());
        spec = spec
            .with_secret(cred.secret_name())
            .with_password(password_of(keys).unwrap_or_default());
    }
    // 网络型什么都不给：既没有 AS 前原文、也没有凭据 → 挂上去也是空串，当场拦住
    if spec.conn_kind == "conn"
        && spec.attach_before.trim().is_empty()
        && spec.secret_name.is_none()
    {
        return Err("既没有 AS 前连接串，也没有凭据".to_string());
    }
    let sql = build(&spec)?;
    let fp = fingerprint(row, cred.map(|(c, _)| c));
    Ok(MountPlan {
        alias: row.alias.clone(),
        sql,
        cred_id,
        fingerprint: fp,
    })
}

/// 从库里取到的行与凭据拼计划（`attachments` 侧唯一入口）。
///
/// `project_root` 决定凭据解密钥域：`Some` 走项目 DEK（旧全局钥回退），
/// `None` 走全局钥。运行时重放请优先用持有项目连接的
/// [`crate::duckdb::federation::bootstrap::replay_rows`]。
pub fn plan(
    project_root: Option<&std::path::Path>,
    row: &AttachSourceRow,
    cred: Option<&CredentialRow>,
) -> Result<MountPlan, String> {
    match cred {
        None => plan_with_keys(row, None),
        Some(cred) => {
            let keys = decode_keys_for_root(&cred.keys_enc, project_root)
                .map_err(|e| format!("凭据解不开（换机 / 换密钥档？）：{e}"))?;
            plan_with_keys(row, Some((cred, &keys)))
        }
    }
}

/// 重放一批：只挑 `enabled`，逐行独立成败（一行坏不影响别的行）。
pub fn plan_all(
    project_root: Option<&std::path::Path>,
    rows: &[AttachSourceRow],
    creds: &[CredentialRow],
) -> Vec<(String, Result<MountPlan, String>)> {
    rows.iter()
        .filter(|row| row.enabled)
        .map(|row| {
            let cred = row
                .cred_id
                .as_deref()
                .and_then(|id| creds.iter().find(|c| c.id == id));
            (row.id.clone(), plan(project_root, row, cred))
        })
        .collect()
}

/// 界面上的一行状态（八种，与原型 `add-source-prototype.html` 的判定一致）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowState {
    /// 能挂，且（若已挂过）指纹没变
    Ready,
    /// `enabled = 0`
    Disabled,
    /// 指纹变了：改过凭据或改过 ATTACH 原文，需要重挂
    NeedRemark,
    MissingAlias,
    /// 非法 / 保留字（原因原话透给界面）
    BadAlias(String),
    DuplicateAlias,
    MissingType,
    MissingFile,
    MissingCred,
    /// 参数不够：网络型既没 AS 前原文也没凭据
    NoParams,
}

impl RowState {
    /// 界面直接显示的一行字（`Ready` 空串）。
    pub fn label(&self) -> &'static str {
        match self {
            Self::Ready => "",
            Self::Disabled => "已停用",
            Self::NeedRemark => "需重挂",
            Self::MissingAlias => "缺别名",
            Self::BadAlias(_) => "别名非法",
            Self::DuplicateAlias => "别名重复",
            Self::MissingType => "缺类型",
            Self::MissingFile => "缺文件",
            Self::MissingCred => "缺凭据",
            Self::NoParams => "缺连接参数",
        }
    }
}

/// 判定一行（`taken` 传**其它行**的别名）。
pub fn judge(
    row: &AttachSourceRow,
    cred: Option<&CredentialRow>,
    state: Option<&MountStateRow>,
    taken: &[String],
) -> RowState {
    let alias = row.alias.trim();
    if alias.is_empty() {
        return RowState::MissingAlias;
    }
    if let Err(reason) = validate_alias(alias) {
        return RowState::BadAlias(reason);
    }
    if taken.iter().any(|t| t == alias) {
        return RowState::DuplicateAlias;
    }
    if !DATA_TYPES.contains(&row.data_type.as_str()) {
        return RowState::MissingType;
    }
    if row.conn_kind == "dbfile" && row.attach_before.trim().is_empty() {
        return RowState::MissingFile;
    }
    if row.cred_id.is_some() && cred.is_none() {
        return RowState::MissingCred;
    }
    if row.conn_kind == "conn" && row.attach_before.trim().is_empty() && cred.is_none() {
        return RowState::NoParams;
    }
    if !row.enabled {
        return RowState::Disabled;
    }
    if let Some(state) = state {
        // 只对"挂过"的行判脏：没挂过的行保存后自然会被挂上，不该先标需重挂
        if state.mounted && !state.is_current(&fingerprint(row, cred)) {
            return RowState::NeedRemark;
        }
    }
    RowState::Ready
}

#[cfg(test)]
mod tests {
    use super::*;
    use rds_store::persistence::mount_state::OwnerKind;
    use std::collections::BTreeMap;

    fn row(alias: &str, dtype: &str, kind: &str, before: &str) -> AttachSourceRow {
        let mut row = AttachSourceRow::draft("src_1", alias);
        row.data_type = dtype.to_string();
        row.conn_kind = kind.to_string();
        row.attach_before = before.to_string();
        row
    }

    fn cred(updated: &str) -> CredentialRow {
        CredentialRow {
            id: "cred_ab12cd34ef".to_string(),
            display_name: "商城库只读".to_string(),
            secret_type: "postgres".to_string(),
            scope: None,
            keys_enc: String::new(),
            note: String::new(),
            created_at: "2026-12-01T00:00:00Z".to_string(),
            updated_at: updated.to_string(),
            last_used_at: None,
        }
    }

    fn keys() -> SecretKeys {
        let mut fields = BTreeMap::new();
        fields.insert("host".to_string(), "10.0.3.9".to_string());
        fields.insert("user".to_string(), "rds".to_string());
        fields.insert("password".to_string(), "p'w".to_string());
        SecretKeys::new("postgres", fields)
    }

    #[test]
    fn plan_carries_secret_and_substitutes_pwd() {
        let mut r = row(
            "shop",
            "postgres",
            "conn",
            "host=10.0.3.9 dbname=ops password=:pwd",
        );
        r.cred_id = Some("cred_ab12cd34ef".to_string());
        let c = cred("2026-12-01T00:00:00Z");
        let plan = plan_with_keys(&r, Some((&c, &keys()))).unwrap();
        assert_eq!(
            plan.sql,
            "ATTACH 'host=10.0.3.9 dbname=ops password=p''w' AS shop \
             (TYPE postgres, SECRET rds_ab12cd34, READ_ONLY)"
        );
        assert_eq!(plan.cred_id.as_deref(), Some("cred_ab12cd34ef"));
    }

    #[test]
    fn plan_refuses_incomplete_rows() {
        // 网络型：没有 AS 前原文、也没有凭据
        assert!(plan_with_keys(&row("shop", "postgres", "conn", ""), None).is_err());
        // 引用了不存在的凭据
        let mut r = row("shop", "postgres", "conn", "");
        r.cred_id = Some("cred_gone".to_string());
        assert!(plan_with_keys(&r, None).is_err());
        // 库文件挂凭据
        let mut r = row("lake", "duckdb", "dbfile", "D:/lake.duckdb");
        r.cred_id = Some("cred_ab12cd34ef".to_string());
        let c = cred("2026-12-01T00:00:00Z");
        assert!(plan_with_keys(&r, Some((&c, &keys()))).is_err());
        // 库文件（无凭据）是合法的
        assert!(plan_with_keys(&row("lake", "duckdb", "dbfile", "D:/lake.duckdb"), None).is_ok());
    }

    #[test]
    fn fingerprint_follows_credential_version() {
        let r = row("shop", "postgres", "conn", "host=h dbname=ops");
        let a = cred("2026-12-01T00:00:00Z");
        let b = cred("2026-12-19T00:00:00Z");
        assert_ne!(
            fingerprint(&r, Some(&a)),
            fingerprint(&r, Some(&b)),
            "改凭据要变指纹"
        );
        assert_eq!(fingerprint(&r, Some(&a)), fingerprint(&r, Some(&a)));
        // 改 ATTACH 原文同样要变
        let r2 = row("shop", "postgres", "conn", "host=h2 dbname=ops");
        assert_ne!(fingerprint(&r, Some(&a)), fingerprint(&r2, Some(&a)));
    }

    #[test]
    fn judge_covers_the_eight_states() {
        let c = cred("2026-12-01T00:00:00Z");
        let ready = row("shop", "postgres", "conn", "host=h dbname=ops");
        assert_eq!(judge(&ready, None, None, &[]), RowState::Ready);

        assert_eq!(
            judge(&row("", "postgres", "conn", "host=h"), None, None, &[]),
            RowState::MissingAlias
        );
        assert!(matches!(
            judge(&row("1shop", "postgres", "conn", "host=h"), None, None, &[]),
            RowState::BadAlias(_)
        ));
        assert!(matches!(
            judge(&row("order", "postgres", "conn", "host=h"), None, None, &[]),
            RowState::BadAlias(_)
        ));
        assert_eq!(
            judge(&ready, None, None, &["shop".to_string()]),
            RowState::DuplicateAlias
        );
        assert_eq!(
            judge(&row("shop", "mssql", "conn", "host=h"), None, None, &[]),
            RowState::MissingType
        );
        assert_eq!(
            judge(&row("lake", "duckdb", "dbfile", " "), None, None, &[]),
            RowState::MissingFile
        );
        let mut needs_cred = row("shop", "postgres", "conn", "");
        needs_cred.cred_id = Some("cred_gone".to_string());
        assert_eq!(judge(&needs_cred, None, None, &[]), RowState::MissingCred);
        assert_eq!(
            judge(&row("shop", "postgres", "conn", ""), None, None, &[]),
            RowState::NoParams
        );

        let mut off = ready.clone();
        off.enabled = false;
        assert_eq!(judge(&off, None, None, &[]), RowState::Disabled);

        let mut state = MountStateRow::empty(OwnerKind::Attach, "src_1");
        state.mounted = true;
        state.fingerprint = Some(fingerprint(&ready, None));
        assert_eq!(judge(&ready, None, Some(&state), &[]), RowState::Ready);
        state.fingerprint = Some("old".to_string());
        assert_eq!(
            judge(&ready, None, Some(&state), &[]),
            RowState::NeedRemark,
            "指纹不等 = 需重挂"
        );
        // 带凭据的行：凭据版本变了也判需重挂
        let mut with_cred = row("shop", "postgres", "conn", "host=h dbname=ops");
        with_cred.cred_id = Some(c.id.clone());
        state.fingerprint = Some(fingerprint(&with_cred, Some(&c)));
        assert_eq!(
            judge(&with_cred, Some(&c), Some(&state), &[]),
            RowState::Ready
        );
    }

    #[test]
    fn plan_all_skips_disabled_rows() {
        let mut off = row("old", "postgres", "conn", "host=h");
        off.id = "src_off".to_string();
        off.enabled = false;
        let rows = vec![row("shop", "postgres", "conn", "host=h"), off];
        let plans = plan_all(None, &rows, &[]);
        assert_eq!(plans.len(), 1, "停用的不重放");
        assert_eq!(plans[0].0, "src_1");
        assert!(plans[0].1.is_ok());
    }
}
